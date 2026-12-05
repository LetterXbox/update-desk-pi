//! DESIGN 9.3: every mutating request needs an `Origin` equal to the
//! configured origin, `Sec-Fetch-Site: same-origin` when the browser sends
//! it, and (with a session) the synchronizer token in `X-UD-CSRF` or a
//! `csrf` form field. JSON routes require `Content-Type: application/json`.
//!
//! These are steps 3 to 5 of DESIGN 9.5, in that order; each refusal
//! names its check in [`crate::proxy::REFUSAL_HEADER`]. Behind an
//! exact-rewrite proxy the expected `Origin` is the loopback origin it
//! substitutes, and `Sec-Fetch-Site` is required.

use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::http::{Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::AppState;
use crate::auth::session_from_headers;
use crate::proxy::{canonical_origin, refused, single};

fn rejected(class: &'static str) -> Response {
    refused(StatusCode::FORBIDDEN, "Request rejected", class)
}

/// Exactly one `Origin`, one serialized origin, equal to `expected`.
fn origin_ok(req: &Request, expected: &str) -> bool {
    single(req.headers(), &header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .and_then(canonical_origin)
        .is_some_and(|o| o == expected)
}

/// `Sec-Fetch-Site`: when present, exactly once and `same-origin`; when
/// `required`, present.
fn fetch_site_ok(req: &Request, required: bool) -> bool {
    let name = header::HeaderName::from_static("sec-fetch-site");
    match req.headers().get_all(&name).iter().count() {
        0 => !required,
        _ => single(req.headers(), &name).is_some_and(|v| v.as_bytes() == b"same-origin"),
    }
}

const MAX_FORM_BYTES: usize = 64 * 1024;

fn mutating(m: &Method) -> bool {
    !matches!(*m, Method::GET | Method::HEAD | Method::OPTIONS)
}

/// Routes whose bodies are JSON.
pub(crate) fn json_route(path: &str) -> bool {
    path.starts_with("/api/")
}

/// Routes used before a session exists.
fn sessionless(path: &str) -> bool {
    path == "/login"
}

fn content_type(req: &Request) -> &str {
    req.headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
}

fn media_type_is(ct: &str, want: &str) -> bool {
    ct.split(';')
        .next()
        .is_some_and(|m| m.trim().eq_ignore_ascii_case(want))
}

/// Constant-time comparison for equal-length tokens.
fn same_token(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && !a.is_empty()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

fn form_field(body: &[u8], name: &str) -> Option<String> {
    let s = std::str::from_utf8(body).ok()?;
    s.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        (k == name).then(|| v.to_owned())
    })
}

pub(crate) async fn guard(State(state): State<AppState>, req: Request, next: Next) -> Response {
    if !mutating(req.method()) {
        return next.run(req).await;
    }
    let (expected, required) = match &state.0.proxy {
        Some(p) => (p.expected_origin.as_str(), p.exact_rewrite),
        None => (state.0.config.origin.as_str(), false),
    };
    if !origin_ok(&req, expected) {
        return rejected("origin_rejected");
    }
    if !fetch_site_ok(&req, required) {
        return rejected("fetch_site_rejected");
    }
    let path = req.uri().path().to_owned();
    if json_route(&path) && !media_type_is(content_type(&req), "application/json") {
        return (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Expected application/json",
        )
            .into_response();
    }
    if sessionless(&path) {
        return next.run(req).await;
    }
    let Some((_, session)) = session_from_headers(&state, req.headers()) else {
        return rejected("session_missing");
    };
    let header_token = req
        .headers()
        .get("x-ud-csrf")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let (req, token) = match header_token {
        Some(t) => (req, Some(t)),
        None if media_type_is(content_type(&req), "application/x-www-form-urlencoded") => {
            let (parts, body) = req.into_parts();
            let Ok(bytes) = to_bytes(body, MAX_FORM_BYTES).await else {
                return rejected("csrf_rejected");
            };
            let token = form_field(&bytes, "csrf");
            (Request::from_parts(parts, Body::from(bytes)), token)
        }
        None => (req, None),
    };
    if !token.is_some_and(|t| same_token(&t, &session.csrf_token)) {
        return rejected("csrf_rejected");
    }
    next.run(req).await
}
