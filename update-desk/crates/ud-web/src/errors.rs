//! Error responses and cross-cutting middleware. Errors shown to the owner
//! are a class and a scrubbed message; details go to the log only
//! (DESIGN 9.4).

use std::net::{IpAddr, SocketAddr};

use axum::extract::{ConnectInfo, Request};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

#[derive(Debug, thiserror::Error)]
pub enum WebError {
    #[error("storage error")]
    Store(#[from] ud_store::StoreError),
    #[error("could not render the page")]
    Render(#[from] askama::Error),
    #[error("internal error")]
    Internal(String),
}

impl IntoResponse for WebError {
    fn into_response(self) -> Response {
        // The detail goes to the log; the owner sees the class only.
        tracing::error!(error = ?self, "request failed");
        (StatusCode::INTERNAL_SERVER_ERROR, self.to_string()).into_response()
    }
}

/// A 403 with the fixed body DESIGN 9.3 prescribes.
pub(crate) fn rejected() -> Response {
    (StatusCode::FORBIDDEN, "Request rejected").into_response()
}

pub(crate) const DEFAULT_CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; \
    img-src 'self'; connect-src 'self'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'";

/// Security headers on every response; a handler may set its own CSP (the
/// setup page adds a script nonce).
pub(crate) async fn security_headers(req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    h.entry(header::CONTENT_SECURITY_POLICY)
        .or_insert(HeaderValue::from_static(DEFAULT_CSP));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    // `same-origin`, not `no-referrer`: with `no-referrer` browsers send
    // `Origin: null` on form submissions, which the Origin check (DESIGN
    // 9.3) must reject. Nothing is sent to other origins either way.
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

/// The route a request matched, carried out on its response.
#[derive(Clone)]
pub(crate) struct Route(String);

/// Notes the matched route template (`/api/hosts/{id}/enroll`), never the
/// path as sent.
pub(crate) async fn note_route(req: Request, next: Next) -> Response {
    let route = req
        .extensions()
        .get::<axum::extract::MatchedPath>()
        .map(|m| m.as_str().to_owned());
    let mut res = next.run(req).await;
    if let Some(r) = route {
        res.extensions_mut().insert(Route(r));
    }
    res
}

/// Logs method, route and status. Never the path as sent, the query
/// string, headers or body: anything typed into a URL by mistake stays out
/// of the log (review P32-C6). Requests refused before routing log as
/// `(not routed)`.
pub(crate) async fn log_request(req: Request, next: Next) -> Response {
    // Extension methods are arbitrary text: only standard names are
    // logged (review P33-C3).
    let method = match *req.method() {
        Method::GET => "GET",
        Method::HEAD => "HEAD",
        Method::POST => "POST",
        Method::PUT => "PUT",
        Method::DELETE => "DELETE",
        Method::PATCH => "PATCH",
        Method::OPTIONS => "OPTIONS",
        _ => "OTHER",
    };
    let res = next.run(req).await;
    let route = res
        .extensions()
        .get::<Route>()
        .map_or("(not routed)", |r| r.0.as_str())
        .to_owned();
    tracing::info!(%method, %route, status = res.status().as_u16(), "request");
    res
}

/// Trusted-proxy mode: refuse connections from anywhere but the proxy.
pub(crate) async fn only_from(proxies: Vec<IpAddr>, req: Request, next: Next) -> Response {
    let peer = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip());
    if !peer.is_some_and(|p| proxies.contains(&p)) {
        return rejected();
    }
    next.run(req).await
}

/// The most an error response body may be for [`redact_error_messages`].
const MAX_ERROR_BODY: usize = 64 * 1024;

/// Error messages are an exit (DESIGN 9.4), and some quote what the owner
/// submitted or what a library reported about it. For a JSON error
/// response (4xx or 5xx), the `error` message string is parsed out and
/// passed through the shared redactor's saved keys, which also finds keys
/// a handler's quoting escaped; nothing else in the response is touched,
/// and pages never are (review P34). A body too large to be an error
/// message or not JSON is answered with a fixed message.
pub(crate) async fn redact_error_messages(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
    req: Request,
    next: Next,
) -> Response {
    let res = next.run(req).await;
    let json = res
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("application/json"));
    if !(res.status().is_client_error() || res.status().is_server_error()) || !json {
        return res;
    }
    let (mut parts, body) = res.into_parts();
    let fixed = |status: StatusCode| {
        (
            status,
            axum::Json(serde_json::json!({ "error": "The request could not be completed" })),
        )
            .into_response()
    };
    let Ok(bytes) = axum::body::to_bytes(body, MAX_ERROR_BODY).await else {
        return fixed(parts.status);
    };
    let Ok(mut v) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return fixed(parts.status);
    };
    let Some(serde_json::Value::String(m)) = v.get_mut("error") else {
        return Response::from_parts(parts, axum::body::Body::from(bytes));
    };
    let r = state.redactor();
    let holds = |t: &str| r.contains_secret(t) || r.contains_secret(&debug_unescaped(t));
    if !holds(m) {
        return Response::from_parts(parts, axum::body::Body::from(bytes));
    }
    // Keys as written are replaced; a key only Rust's Debug quoting hides
    // (`\u{200b}`) cannot be mapped back, so that message is replaced whole
    // (review P35-C1).
    let redacted = r.redact_keys(m);
    *m = if holds(&redacted) {
        "The request could not be completed".to_owned()
    } else {
        redacted
    };
    parts.headers.remove(header::CONTENT_LENGTH);
    Response::from_parts(parts, axum::body::Body::from(v.to_string()))
}

/// Text as Rust's `{:?}` quoting wrote it, decoded: `\u{..}`, `\n`,
/// `\t`, `\r`, `\0`, `\'`, `\"` and `\\`. Anything else is kept as is.
pub(crate) fn debug_unescaped(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.peek().copied() {
            Some('n') => {
                chars.next();
                out.push('\n');
            }
            Some('t') => {
                chars.next();
                out.push('\t');
            }
            Some('r') => {
                chars.next();
                out.push('\r');
            }
            Some('0') => {
                chars.next();
                out.push('\0');
            }
            Some(q @ ('\'' | '"' | '\\')) => {
                chars.next();
                out.push(q);
            }
            Some('u') => {
                let rest: String = chars.clone().skip(1).take(9).collect();
                let decoded = rest
                    .strip_prefix('{')
                    .and_then(|r| r.split_once('}'))
                    .and_then(|(hex, _)| u32::from_str_radix(hex, 16).ok().map(|n| (hex.len(), n)))
                    .and_then(|(len, n)| char::from_u32(n).map(|ch| (len, ch)));
                match decoded {
                    Some((len, ch)) => {
                        // `u`, `{`, the digits and `}`.
                        for _ in 0..len + 3 {
                            chars.next();
                        }
                        out.push(ch);
                    }
                    None => out.push('\\'),
                }
            }
            _ => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn debug_unescaped_reverses_debug_quoting() {
        for s in [
            "plain",
            "zero\u{200b}width",
            "q\"uote",
            "back\\slash",
            "nl\nx",
            "\u{1F600}!",
            "tab\t'",
        ] {
            let quoted = format!("{s:?}");
            assert_eq!(
                super::debug_unescaped(&quoted[1..quoted.len() - 1]),
                s,
                "{quoted}"
            );
        }
        assert_eq!(super::debug_unescaped("\\u{zz}"), "\\u{zz}");
    }
}
