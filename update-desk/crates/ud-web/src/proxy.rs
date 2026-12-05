//! Trusted-proxy authentication (DESIGN 9.5): a single-sign-on reverse
//! proxy proves who the owner is with a boundary secret and an identity
//! header. Every name and value it depends on is configuration, filled in
//! at deployment.
//!
//! A request passes these checks in order, and the first that fails
//! answers (review P92-C3):
//! 1. an exact `GET` or `HEAD` of a fixed asset is served;
//! 2. proxy authentication: the peer, the boundary header and the identity
//!    header, then `Host` (401, `proxy_unauthenticated`);
//! 3. and 4. `Origin` and `Sec-Fetch-Site` on mutating requests, in
//!    [`crate::csrf::guard`];
//! 5. the session and the CSRF token, as without a proxy.

use std::fs::File;
use std::io::Read;
use std::net::{IpAddr, SocketAddr};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use zeroize::Zeroizing;

use crate::{AppState, WebConfig};

/// The response header naming which check refused a request.
pub const REFUSAL_HEADER: &str = "x-ud-refusal";

/// Served without any check (step 1): compiled into the binary, no data.
pub(crate) const FIXED_ASSETS: [&str; 4] = [
    "/static/app.css",
    "/static/app.js",
    "/static/panel.js",
    "/static/discovery.js",
];

/// The longest secret file accepted, in bytes.
pub const SECRET_MAX: usize = 4096;
/// The shortest secret accepted, in characters.
pub const SECRET_MIN: usize = 32;
/// The longest owner name accepted.
const OWNER_MAX: usize = 256;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ProxyConfigError {
    #[error("proxy secret file: {0}")]
    Secret(String),
    #[error("{flag}: {reason}")]
    HeaderName { flag: &'static str, reason: String },
    #[error("--owner: {0}")]
    Owner(String),
    #[error("--expected-origin: {0}")]
    ExpectedOrigin(String),
    #[error("proxy authentication: {0}")]
    Other(String),
}

/// Reads the boundary secret (DESIGN 9.5). The value is never printed or
/// logged, and no error message quotes it.
pub fn load_secret(path: &Path) -> Result<Zeroizing<String>, ProxyConfigError> {
    let bad = |m: &str| ProxyConfigError::Secret(m.to_owned());
    // 1. A FIFO would block a plain open; a symlink could point anywhere.
    let f = File::options()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK | nix::libc::O_CLOEXEC)
        .open(path)
        .map_err(|e| {
            if e.raw_os_error() == Some(nix::libc::ELOOP) {
                bad("must not be a symbolic link")
            } else {
                ProxyConfigError::Secret(format!("cannot open it ({})", e.kind()))
            }
        })?;
    // 2. Checked on the descriptor that is read.
    let m = f
        .metadata()
        .map_err(|e| ProxyConfigError::Secret(format!("cannot inspect it ({})", e.kind())))?;
    if !m.file_type().is_file() {
        return Err(bad("must be a regular file"));
    }
    if m.uid() != nix::unistd::geteuid().as_raw() {
        return Err(bad("must be owned by the user running Update Desk"));
    }
    if m.mode() & 0o077 != 0 {
        return Err(bad(
            "must not be readable or writable by group or others (0600)",
        ));
    }
    // 3. One byte more than the limit refuses the file; never truncated.
    let mut buf = Zeroizing::new(Vec::with_capacity(SECRET_MAX + 1));
    f.take(SECRET_MAX as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|e| ProxyConfigError::Secret(format!("cannot read it ({})", e.kind())))?;
    if buf.len() > SECRET_MAX {
        return Err(bad("is larger than 4096 bytes"));
    }
    // 4. Only trailing line endings are trimmed.
    let mut end = buf.len();
    while end > 0 && matches!(buf[end - 1], b'\r' | b'\n') {
        end -= 1;
    }
    let value = std::str::from_utf8(&buf[..end]).map_err(|_| bad("is not text"))?;
    check_secret(value)?;
    Ok(Zeroizing::new(value.to_owned()))
}

/// 5. 32 to 4096 characters, each printable and not a space.
fn check_secret(value: &str) -> Result<(), ProxyConfigError> {
    let n = value.chars().count();
    if !(SECRET_MIN..=SECRET_MAX).contains(&n) {
        return Err(ProxyConfigError::Secret(
            "must be 32 to 4096 characters".into(),
        ));
    }
    if !value.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(ProxyConfigError::Secret(
            "may contain only printable characters, without spaces".into(),
        ));
    }
    Ok(())
}

/// Names the desk or the browser gives another meaning (review P91-C5).
const RESERVED: [&str; 18] = [
    "origin",
    "host",
    "cookie",
    "authorization",
    "proxy-authorization",
    "content-type",
    "content-length",
    "content-encoding",
    "transfer-encoding",
    "connection",
    "keep-alive",
    "upgrade",
    "te",
    "trailer",
    "forwarded",
    "x-ud-csrf",
    "last-event-id",
    "accept",
];

/// A configured header name: a valid token, not reserved.
pub fn header_name(flag: &'static str, name: &str) -> Result<HeaderName, ProxyConfigError> {
    let bad = |reason: &str| ProxyConfigError::HeaderName {
        flag,
        reason: reason.to_owned(),
    };
    // `HeaderName` accepts exactly the HTTP token characters, lower-cased.
    let h = HeaderName::from_bytes(name.as_bytes())
        .map_err(|_| bad("must be a valid HTTP header name"))?;
    let lower = h.as_str();
    if RESERVED.contains(&lower)
        || lower.starts_with("sec-")
        || lower.starts_with("x-forwarded-")
        || lower == REFUSAL_HEADER
    {
        return Err(bad(
            "names a header Update Desk or the browser already uses",
        ));
    }
    Ok(h)
}

/// Proxy authentication, configured (DESIGN 9.5).
#[derive(Clone)]
pub struct ProxyAuth {
    pub(crate) peers: Vec<IpAddr>,
    owner: String,
    secret: Zeroizing<String>,
    secret_header: HeaderName,
    identity_header: HeaderName,
    /// What mutating requests' `Origin` must equal: the public origin, or
    /// the loopback origin an exact-rewrite proxy substitutes.
    pub(crate) expected_origin: String,
    /// Exact rewrite: `Sec-Fetch-Site: same-origin` is required.
    pub(crate) exact_rewrite: bool,
    /// Accepted `Host` values: the bind address and the public host.
    hosts: Vec<String>,
}

impl std::fmt::Debug for ProxyAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProxyAuth")
            .field("peers", &self.peers)
            .field("owner", &self.owner)
            .field("secret", &"<hidden>")
            .field("secret_header", &self.secret_header)
            .field("identity_header", &self.identity_header)
            .field("expected_origin", &self.expected_origin)
            .field("exact_rewrite", &self.exact_rewrite)
            .finish()
    }
}

/// What `--auth proxy` is given.
pub struct ProxyAuthConfig<'a> {
    /// `--trusted-proxy`, repeatable; empty means loopback.
    pub peers: Vec<IpAddr>,
    pub owner: &'a str,
    pub secret: Zeroizing<String>,
    /// `--proxy-secret-header`; required.
    pub secret_header: Option<&'a str>,
    /// `--identity-header`; defaults to `Remote-User`.
    pub identity_header: Option<&'a str>,
    /// `--expected-origin`; defaults to the public origin.
    pub expected_origin: Option<&'a str>,
}

/// The default identity header, a common single-sign-on convention.
pub const DEFAULT_IDENTITY_HEADER: &str = "Remote-User";

/// A serialized origin exactly as browsers send it, or `None`.
pub(crate) fn canonical_origin(value: &str) -> Option<String> {
    let u = url::Url::parse(value).ok()?;
    if !matches!(u.scheme(), "http" | "https") {
        return None;
    }
    let o = u.origin().ascii_serialization();
    (o == value).then_some(o)
}

impl ProxyAuth {
    pub fn new(
        c: ProxyAuthConfig<'_>,
        public: &WebConfig,
        bind: SocketAddr,
    ) -> Result<ProxyAuth, ProxyConfigError> {
        if !bind.ip().is_loopback() {
            return Err(ProxyConfigError::Other(
                "--bind must be a loopback address; the proxy connects to it".into(),
            ));
        }
        if !public.origin.starts_with("https://") {
            return Err(ProxyConfigError::Other(
                "the public --origin must be https".into(),
            ));
        }
        let owner = c.owner;
        if owner.is_empty()
            || owner.len() > OWNER_MAX
            || !owner.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err(ProxyConfigError::Owner(
                "must be 1 to 256 printable characters without spaces".into(),
            ));
        }
        check_secret(&c.secret)?;
        let Some(sh) = c.secret_header else {
            return Err(ProxyConfigError::HeaderName {
                flag: "--proxy-secret-header",
                reason: "is required with --auth proxy".into(),
            });
        };
        let secret_header = header_name("--proxy-secret-header", sh)?;
        let identity_header = header_name(
            "--identity-header",
            c.identity_header.unwrap_or(DEFAULT_IDENTITY_HEADER),
        )?;
        if secret_header == identity_header {
            return Err(ProxyConfigError::HeaderName {
                flag: "--identity-header",
                reason: "must differ from --proxy-secret-header".into(),
            });
        }
        let expected_origin = match c.expected_origin {
            None => public.origin.clone(),
            Some(o) => canonical_origin(o).ok_or_else(|| {
                ProxyConfigError::ExpectedOrigin(
                    "must be scheme://host[:port], exactly as browsers send it".into(),
                )
            })?,
        };
        let exact_rewrite = expected_origin != public.origin;
        let public_host = origin_authority(&public.origin)
            .ok_or_else(|| ProxyConfigError::Other("the public origin has no host".into()))?;
        let peers = if c.peers.is_empty() {
            vec![
                IpAddr::from([127, 0, 0, 1]),
                IpAddr::from(std::net::Ipv6Addr::LOCALHOST),
            ]
        } else {
            c.peers
        };
        Ok(ProxyAuth {
            peers,
            owner: owner.to_owned(),
            secret: c.secret,
            secret_header,
            identity_header,
            expected_origin,
            exact_rewrite,
            hosts: vec![bind.to_string(), public_host],
        })
    }

    /// The session realm (`Store::bind_session_realm`): sessions made for
    /// another owner, or by password, are never reused.
    pub fn realm(&self) -> String {
        format!("proxy:{}", crate::auth::sha256_hex(&self.owner))
    }

    /// Step 2, without the session.
    fn authenticates(&self, peer: Option<IpAddr>, headers: &HeaderMap) -> bool {
        let Some(peer) = peer else { return false };
        if !self.peers.contains(&peer) {
            return false;
        }
        let Some(secret) = single(headers, &self.secret_header) else {
            return false;
        };
        if !same_bytes(secret.as_bytes(), self.secret.as_bytes()) {
            return false;
        }
        if single(headers, &self.identity_header).map(HeaderValue::as_bytes)
            != Some(self.owner.as_bytes())
        {
            return false;
        }
        // The proxy may rewrite `Host`, to the address it connects to or
        // the public host; anything else did not come through it.
        single(headers, &header::HOST)
            .and_then(|h| h.to_str().ok())
            .is_some_and(|h| self.hosts.iter().any(|a| a.eq_ignore_ascii_case(h)))
    }
}

/// The `Host` a browser sends for `origin`: its host, with the port only
/// when it is not the scheme's default.
pub(crate) fn origin_authority(origin: &str) -> Option<String> {
    let u = url::Url::parse(origin).ok()?;
    let host = u.host_str()?.to_owned();
    Some(match u.port() {
        Some(p) => format!("{host}:{p}"),
        None => host,
    })
}

const HOST_REFUSED: &str =
    "This desk is not served under that name. Open it at the address it printed at start.";

/// Audit A-M1 (owner decision 52): without `--auth proxy`, a request is
/// served only when the name it was sent to is one of the desk's own: the
/// configured origin's host, or the bound address (DESIGN 14.13 *As built
/// (owner decision 52)*). That stops DNS rebinding, where another site's
/// page reaches the desk under the attacker's own name. Both the request
/// URI's authority (HTTP/2, or an absolute-form request) and the `Host`
/// header are checked when present, at least one must be, and `Host` must
/// appear once; names compare case-insensitively. Refused with 403, class
/// `host_rejected`. The fixed assets are exempt, as in proxy mode, and in
/// `--auth proxy` the proxy gate checks `Host` itself (DESIGN 9.5 step 2).
pub(crate) async fn host_gate(State(state): State<AppState>, req: Request, next: Next) -> Response {
    if state.0.proxy.is_some()
        || (matches!(*req.method(), Method::GET | Method::HEAD)
            && FIXED_ASSETS.contains(&req.uri().path()))
        || host_ok(&state.0.hosts, &req)
    {
        return next.run(req).await;
    }
    refused(StatusCode::FORBIDDEN, HOST_REFUSED, "host_rejected")
}

fn host_ok(hosts: &[String], req: &Request) -> bool {
    let accepted = |h: &str| hosts.iter().any(|a| a.eq_ignore_ascii_case(h));
    let from_uri = req.uri().authority().map(|a| a.as_str());
    if from_uri.is_some_and(|a| !accepted(a)) {
        return false;
    }
    match req.headers().get_all(header::HOST).iter().count() {
        0 => from_uri.is_some(),
        1 => single(req.headers(), &header::HOST)
            .and_then(|h| h.to_str().ok())
            .is_some_and(accepted),
        _ => false,
    }
}

/// The header's value if it appears exactly once.
pub(crate) fn single<'a>(headers: &'a HeaderMap, name: &HeaderName) -> Option<&'a HeaderValue> {
    let mut all = headers.get_all(name).iter();
    let first = all.next()?;
    all.next().is_none().then_some(first)
}

/// Comparison whose time depends only on the lengths.
fn same_bytes(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// A refusal naming its check in [`REFUSAL_HEADER`].
pub(crate) fn refused(status: StatusCode, body: &'static str, class: &'static str) -> Response {
    let mut r = (status, body).into_response();
    r.headers_mut()
        .insert(REFUSAL_HEADER, HeaderValue::from_static(class));
    r
}

fn unauthenticated() -> Response {
    // Never a redirect to a login page: the proxy owns sign-in.
    refused(
        StatusCode::UNAUTHORIZED,
        "Authentication required",
        "proxy_unauthenticated",
    )
}

/// Steps 1 and 2, and the session a proxy-authenticated request uses.
pub(crate) async fn gate(State(state): State<AppState>, mut req: Request, next: Next) -> Response {
    let Some(p) = state.0.proxy.clone() else {
        return unauthenticated();
    };
    let path = req.uri().path();
    if matches!(*req.method(), Method::GET | Method::HEAD) && FIXED_ASSETS.contains(&path) {
        return next.run(req).await;
    }
    let peer = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip());
    if !p.authenticates(peer, req.headers()) {
        return unauthenticated();
    }
    if crate::auth::session_from_headers(&state, req.headers()).is_some() {
        return next.run(req).await;
    }
    // A cookieless request gets a session; the response sets its cookie,
    // and this request already uses it.
    let cookie = match crate::auth::start_proxy_session(&state) {
        Ok(c) => c,
        Err(e) => return e.into_response(),
    };
    crate::auth::use_session_cookie(&mut req, &cookie);
    let mut res = next.run(req).await;
    res.headers_mut().append(header::SET_COOKIE, cookie);
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_origin_is_exact() {
        assert_eq!(
            canonical_origin("https://desk.example").as_deref(),
            Some("https://desk.example")
        );
        for bad in [
            "",
            "null",
            "https://desk.example/",
            "https://desk.example:443",
            "HTTPS://desk.example",
            "https://desk.example/x",
            "ftp://desk.example",
            "https://desk.example, https://other.example",
        ] {
            assert_eq!(canonical_origin(bad), None, "{bad:?}");
        }
    }
}
