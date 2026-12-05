//! Trusted-proxy authentication (DESIGN 9.5, PLAN Task 21b), through the
//! served application with the peer address of each connection.

mod common;

use std::net::{IpAddr, SocketAddr};
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

use common::{csrf_of, t0};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use ud_core::clock::{Clock, TestClock};
use ud_store::Store;
use ud_web::{
    AppState, ProxyAuth, ProxyAuthConfig, ProxyConfigError, REFUSAL_HEADER, TrustedProxy,
    WebConfig, load_secret,
};
use zeroize::Zeroizing;

const PUBLIC: &str = "https://desk.example";
const OWNER: &str = "demo-owner";
const SECRET: &str = "synthetic-boundary-secret-0123456789abcdef";
const SECRET_HEADER: &str = "X-Demo-Boundary";
const IDENTITY_HEADER: &str = "Remote-User";

struct Proxied {
    base: String,
    loopback: String,
    store: Arc<Store>,
    clock: Arc<TestClock>,
    _dir: tempfile::TempDir,
}

#[derive(Clone, Copy, PartialEq)]
enum Shape {
    PassThrough,
    ExactRewrite,
}

async fn start(shape: Shape, peers: Vec<IpAddr>) -> Proxied {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let store = Arc::new(Store::open(&dir.path().join("state")).unwrap());
    let clock = Arc::new(TestClock::new(t0()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bind = listener.local_addr().unwrap();
    let loopback = format!("http://{bind}");
    let config = WebConfig {
        origin: PUBLIC.into(),
        secure_cookies: true,
    };
    let auth = ProxyAuth::new(
        ProxyAuthConfig {
            peers: peers.clone(),
            owner: OWNER,
            secret: Zeroizing::new(SECRET.into()),
            secret_header: Some(SECRET_HEADER),
            identity_header: None,
            expected_origin: (shape == Shape::ExactRewrite).then_some(loopback.as_str()),
        },
        &config,
        bind,
    )
    .unwrap();
    let state = AppState::new(store.clone(), clock.clone(), config, None)
        .with_proxy(auth)
        .unwrap();
    let app = ud_web::app(state, Some(TrustedProxy { peers }));
    tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap()
    });
    Proxied {
        base: loopback.clone(),
        loopback,
        store,
        clock,
        _dir: dir,
    }
}

fn loopback_peers() -> Vec<IpAddr> {
    Vec::new()
}

/// What the proxy adds to every request it forwards.
fn proxy_headers() -> HeaderMap {
    let mut h = HeaderMap::new();
    h.insert(
        HeaderName::from_static("x-demo-boundary"),
        HeaderValue::from_static(SECRET),
    );
    h.insert(
        HeaderName::from_static("remote-user"),
        HeaderValue::from_static(OWNER),
    );
    h
}

fn client() -> reqwest::Client {
    // Cookies are `Secure` for the public https origin, so they are
    // carried by hand over this plain loopback connection.
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
}

fn class(r: &reqwest::Response) -> Option<String> {
    r.headers()
        .get(REFUSAL_HEADER)
        .map(|v| v.to_str().unwrap().to_owned())
}

/// A proxied browser session: its cookie and CSRF token.
struct Session {
    cookie: String,
    csrf: String,
}

async fn session(p: &Proxied) -> Session {
    let r = client()
        .get(format!("{}/", p.base))
        .headers(proxy_headers())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let set = r
        .headers()
        .get("set-cookie")
        .expect("a proxied request gets a session")
        .to_str()
        .unwrap()
        .to_owned();
    assert!(set.contains("; Secure"), "{set}");
    assert!(set.starts_with("__Host-ud_session="), "{set}");
    let cookie = set.split(';').next().unwrap().to_owned();
    let html = r.text().await.unwrap();
    Session {
        cookie,
        csrf: csrf_of(&html),
    }
}

/// A mutating request through the proxy with a valid session and token.
async fn post(p: &Proxied, s: &Session, extra: HeaderMap) -> reqwest::Response {
    send(p, s, reqwest::Method::POST, "/api/checks/run", "{}", extra).await
}

/// Any JSON request through the proxy with a valid session and token.
async fn send(
    p: &Proxied,
    s: &Session,
    method: reqwest::Method,
    path: &str,
    body: &'static str,
    extra: HeaderMap,
) -> reqwest::Response {
    let mut h = proxy_headers();
    h.insert("cookie", HeaderValue::from_str(&s.cookie).unwrap());
    h.insert("x-ud-csrf", HeaderValue::from_str(&s.csrf).unwrap());
    h.insert("content-type", HeaderValue::from_static("application/json"));
    for (k, v) in extra.iter() {
        h.append(k.clone(), v.clone());
    }
    client()
        .request(method, format!("{}{path}", p.base))
        .headers(h)
        .body(body)
        .send()
        .await
        .unwrap()
}

/// A proxied page with the session's cookie.
async fn proxied_page(p: &Proxied, s: &Session, path: &str) -> reqwest::Response {
    let mut h = proxy_headers();
    h.insert("cookie", HeaderValue::from_str(&s.cookie).unwrap());
    client()
        .get(format!("{}{path}", p.base))
        .headers(h)
        .send()
        .await
        .unwrap()
}

fn session_hash(s: &Session) -> String {
    use sha2::{Digest, Sha256};
    let id = s.cookie.split_once('=').unwrap().1;
    Sha256::digest(id.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn browser(origin: &str, site: Option<&str>) -> HeaderMap {
    let mut h = HeaderMap::new();
    h.insert("origin", HeaderValue::from_str(origin).unwrap());
    if let Some(s) = site {
        h.insert("sec-fetch-site", HeaderValue::from_str(s).unwrap());
    }
    h
}

/// What the browser sends, as the proxy forwards it in `shape`.
fn public_browser(p: &Proxied, shape: Shape) -> HeaderMap {
    match shape {
        Shape::PassThrough => browser(PUBLIC, Some("same-origin")),
        Shape::ExactRewrite => browser(&p.loopback, Some("same-origin")),
    }
}

fn accepted(r: &reqwest::Response) -> bool {
    class(r).is_none() && r.status() != 401 && r.status() != 403
}

#[tokio::test]
async fn proxy_request_needs_peer_boundary_and_identity() {
    let p = start(Shape::PassThrough, loopback_peers()).await;
    let get = |h: HeaderMap| {
        let url = format!("{}/", p.base);
        async move { client().get(url).headers(h).send().await.unwrap() }
    };
    let ok = get(proxy_headers()).await;
    assert_eq!(ok.status(), 200);
    // No headers, a wrong user, a wrong or missing secret.
    let mut wrong_user = proxy_headers();
    wrong_user.insert("remote-user", HeaderValue::from_static("someone-else"));
    let mut wrong_secret = proxy_headers();
    wrong_secret.insert(
        "x-demo-boundary",
        HeaderValue::from_static("synthetic-boundary-secret-0123456789abcdeX"),
    );
    let mut no_secret = proxy_headers();
    no_secret.remove("x-demo-boundary");
    let mut no_user = proxy_headers();
    no_user.remove("remote-user");
    for h in [
        HeaderMap::new(),
        wrong_user,
        wrong_secret,
        no_secret,
        no_user,
    ] {
        let r = get(h.clone()).await;
        assert_eq!(r.status(), 401, "{h:?}");
        assert_eq!(class(&r).as_deref(), Some("proxy_unauthenticated"));
        assert!(r.headers().get("location").is_none(), "never a redirect");
        assert!(r.headers().get("set-cookie").is_none());
    }
    // A peer that is not the proxy.
    let other = start(Shape::PassThrough, vec!["127.0.0.2".parse().unwrap()]).await;
    let r = client()
        .get(format!("{}/", other.base))
        .headers(proxy_headers())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
}

#[tokio::test]
async fn forwarded_address_never_trusted() {
    let p = start(Shape::PassThrough, vec!["127.0.0.2".parse().unwrap()]).await;
    for (name, value) in [
        ("x-forwarded-for", "127.0.0.2"),
        ("x-real-ip", "127.0.0.2"),
        ("forwarded", "for=127.0.0.2"),
    ] {
        let mut h = proxy_headers();
        h.insert(
            HeaderName::from_static(name),
            HeaderValue::from_static(value),
        );
        let r = client()
            .get(format!("{}/", p.base))
            .headers(h)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 401, "{name}");
    }
}

#[tokio::test]
async fn duplicate_boundary_or_identity_header_refused() {
    let p = start(Shape::PassThrough, loopback_peers()).await;
    for name in ["x-demo-boundary", "remote-user"] {
        let mut h = proxy_headers();
        let v = h.get(name).unwrap().clone();
        // Even with equal values.
        h.append(HeaderName::from_static(name), v);
        let r = client()
            .get(format!("{}/", p.base))
            .headers(h)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 401, "{name}");
    }
}

#[tokio::test]
async fn proxy_host_must_be_the_bind_or_public_host() {
    let p = start(Shape::PassThrough, loopback_peers()).await;
    for (host, ok) in [
        ("desk.example", true),
        ("DESK.example", true),
        ("attacker.example", false),
    ] {
        let mut h = proxy_headers();
        h.insert("host", HeaderValue::from_static(host));
        let r = client()
            .get(format!("{}/", p.base))
            .headers(h)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status() == 200, ok, "{host}: {}", r.status());
    }
}

#[tokio::test]
async fn unauthenticated_request_is_401_whatever_its_origin() {
    let p = start(Shape::ExactRewrite, loopback_peers()).await;
    for method in [
        reqwest::Method::GET,
        reqwest::Method::POST,
        reqwest::Method::PUT,
        reqwest::Method::DELETE,
    ] {
        for origin in [
            None,
            Some(PUBLIC),
            Some("https://foreign.example"),
            Some("null"),
        ] {
            let mut req = client().request(method.clone(), format!("{}/api/checks/run", p.base));
            if let Some(o) = origin {
                req = req.header("origin", o);
            }
            let r = req.send().await.unwrap();
            assert_eq!(r.status(), 401, "{method} {origin:?}");
            assert_eq!(class(&r).as_deref(), Some("proxy_unauthenticated"));
        }
    }
    // The fixed asset routes are still served by GET and HEAD.
    for path in [
        "/static/app.css",
        "/static/app.js",
        "/static/panel.js",
        "/static/discovery.js",
    ] {
        for method in [reqwest::Method::GET, reqwest::Method::HEAD] {
            let r = client()
                .request(method.clone(), format!("{}{path}", p.base))
                .send()
                .await
                .unwrap();
            assert_eq!(r.status(), 200, "{method} {path}");
        }
    }
}

#[tokio::test]
async fn static_assets_served_without_proxy_headers() {
    let p = start(Shape::PassThrough, loopback_peers()).await;
    let r = client()
        .get(format!("{}/static/app.css", p.base))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert!(r.headers().get("set-cookie").is_none());
    let csp = r.headers()["content-security-policy"].to_str().unwrap();
    assert!(
        csp.contains("default-src 'none'") && csp.contains("frame-ancestors 'none'"),
        "{csp}"
    );
    assert!(!r.text().await.unwrap().is_empty());
}

/// The status of a `GET` sent exactly as written: an HTTP client would
/// resolve `..` and `%2e%2e` before sending.
async fn raw_get_status(base: &str, path: &str) -> u16 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let host = base.trim_start_matches("http://");
    let mut s = tokio::net::TcpStream::connect(host).await.unwrap();
    s.write_all(
        format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").as_bytes(),
    )
    .await
    .unwrap();
    let mut out = Vec::new();
    s.read_to_end(&mut out).await.unwrap();
    let head = String::from_utf8_lossy(&out);
    head.split(' ').nth(1).unwrap().parse().unwrap()
}

#[tokio::test]
async fn unknown_static_traversal_and_post_need_proxy_headers() {
    let p = start(Shape::PassThrough, loopback_peers()).await;
    for path in [
        "/static/other.css",
        "/static/",
        "/static/app.css/",
        "/static/../static/app.css",
        "/static/%2e%2e/static/app.css",
        "/static//app.css",
        "/STATIC/app.css",
        "/favicon.ico",
    ] {
        assert_eq!(raw_get_status(&p.base, path).await, 401, "{path}");
    }
    for method in [
        reqwest::Method::POST,
        reqwest::Method::PUT,
        reqwest::Method::OPTIONS,
    ] {
        let r = client()
            .request(method.clone(), format!("{}/static/app.css", p.base))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 401, "{method}");
    }
}

#[tokio::test]
async fn error_pages_need_proxy_headers() {
    let p = start(Shape::PassThrough, loopback_peers()).await;
    let r = client()
        .get(format!("{}/no-such-page", p.base))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    let r = client()
        .get(format!("{}/no-such-page", p.base))
        .headers(proxy_headers())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404);
}

#[tokio::test]
async fn proxy_foreign_or_missing_origin_refused_with_valid_session_and_csrf() {
    for shape in [Shape::PassThrough, Shape::ExactRewrite] {
        let p = start(shape, loopback_peers()).await;
        let s = session(&p).await;
        let ok = post(&p, &s, public_browser(&p, shape)).await;
        assert!(accepted(&ok), "{:?} {:?}", ok.status(), class(&ok));
        let mut missing = HeaderMap::new();
        missing.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
        for h in [
            browser("https://foreign.example", Some("same-origin")),
            missing,
        ] {
            let r = post(&p, &s, h.clone()).await;
            assert_eq!(r.status(), 403, "{h:?}");
            assert_eq!(class(&r).as_deref(), Some("origin_rejected"), "{h:?}");
        }
    }
}

#[tokio::test]
async fn null_duplicate_or_malformed_origin_refused() {
    for shape in [Shape::PassThrough, Shape::ExactRewrite] {
        let p = start(shape, loopback_peers()).await;
        let s = session(&p).await;
        let good = match shape {
            Shape::PassThrough => PUBLIC.to_owned(),
            Shape::ExactRewrite => p.loopback.clone(),
        };
        let mut duplicate = browser(&good, Some("same-origin"));
        duplicate.append("origin", HeaderValue::from_str(&good).unwrap());
        let cases = [
            browser("null", Some("same-origin")),
            browser("", Some("same-origin")),
            browser(&format!("{good}/"), Some("same-origin")),
            browser(&format!("{good}/path"), Some("same-origin")),
            browser(&good.to_uppercase(), Some("same-origin")),
            browser(&format!("{good}, {good}"), Some("same-origin")),
            duplicate,
        ];
        for h in cases {
            let r = post(&p, &s, h.clone()).await;
            assert_eq!(class(&r).as_deref(), Some("origin_rejected"), "{h:?}");
        }
    }
}

#[tokio::test]
async fn loopback_origin_refused_by_shape() {
    // Pass-through: the loopback origin is foreign.
    let p = start(Shape::PassThrough, loopback_peers()).await;
    let s = session(&p).await;
    let r = post(&p, &s, browser(&p.loopback, Some("cross-site"))).await;
    assert_eq!(class(&r).as_deref(), Some("origin_rejected"));
    // Exact rewrite: it equals the expected value, and fetch metadata
    // refuses it.
    let p = start(Shape::ExactRewrite, loopback_peers()).await;
    let s = session(&p).await;
    let r = post(&p, &s, browser(&p.loopback, Some("cross-site"))).await;
    assert_eq!(r.status(), 403);
    assert_eq!(class(&r).as_deref(), Some("fetch_site_rejected"));
}

#[tokio::test]
async fn sec_fetch_site_missing_repeated_or_other_refused_in_exact_rewrite() {
    let p = start(Shape::ExactRewrite, loopback_peers()).await;
    let s = session(&p).await;
    let mut repeated = browser(&p.loopback, Some("same-origin"));
    repeated.append("sec-fetch-site", HeaderValue::from_static("same-origin"));
    for h in [
        browser(&p.loopback, None),
        repeated,
        browser(&p.loopback, Some("same-site")),
        browser(&p.loopback, Some("none")),
        browser(&p.loopback, Some("cross-site")),
    ] {
        let r = post(&p, &s, h.clone()).await;
        assert_eq!(class(&r).as_deref(), Some("fetch_site_rejected"), "{h:?}");
    }
}

#[tokio::test]
async fn pass_through_sec_fetch_site_optional_but_checked() {
    let p = start(Shape::PassThrough, loopback_peers()).await;
    let s = session(&p).await;
    let r = post(&p, &s, browser(PUBLIC, None)).await;
    assert!(accepted(&r), "{:?} {:?}", r.status(), class(&r));
    let r = post(&p, &s, browser(PUBLIC, Some("cross-site"))).await;
    assert_eq!(class(&r).as_deref(), Some("fetch_site_rejected"));
}

#[tokio::test]
async fn csrf_still_checked_after_origin_and_fetch_site() {
    let p = start(Shape::PassThrough, loopback_peers()).await;
    let s = session(&p).await;
    let wrong = Session {
        cookie: s.cookie.clone(),
        csrf: "0".repeat(64),
    };
    let r = post(&p, &wrong, browser(PUBLIC, Some("same-origin"))).await;
    assert_eq!(class(&r).as_deref(), Some("csrf_rejected"));
}

#[tokio::test]
async fn expected_origin_changes_only_the_origin_check() {
    let p = start(Shape::ExactRewrite, loopback_peers()).await;
    // Cookies stay `Secure` with the `__Host-` prefix (asserted in
    // `session`).
    let s = session(&p).await;
    assert!(!s.csrf.is_empty());
    // The public origin itself is refused in exact-rewrite mode, since the
    // proxy always rewrites it.
    let r = post(&p, &s, browser(PUBLIC, Some("same-origin"))).await;
    assert_eq!(class(&r).as_deref(), Some("origin_rejected"));
}

#[tokio::test]
async fn sign_out_hidden_in_proxy_mode() {
    let p = start(Shape::PassThrough, loopback_peers()).await;
    let mut h = proxy_headers();
    let s = session(&p).await;
    h.insert("cookie", HeaderValue::from_str(&s.cookie).unwrap());
    let html = client()
        .get(format!("{}/", p.base))
        .headers(h)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(html.contains("Run check now"));
    assert!(
        !html.contains("Sign out"),
        "sign-out shown behind the proxy"
    );
    assert!(!html.contains(r#"action="/logout""#));
}

/// The stored session never records a password entry; proxy mode itself
/// counts as recent authentication (`recent_auth_satisfied_in_proxy_mode`).
#[tokio::test]
async fn proxy_session_reused_with_epoch_auth_at() {
    let p = start(Shape::PassThrough, loopback_peers()).await;
    let s = session(&p).await;
    let mut h = proxy_headers();
    h.insert("cookie", HeaderValue::from_str(&s.cookie).unwrap());
    let r = client()
        .get(format!("{}/", p.base))
        .headers(h)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert!(
        r.headers().get("set-cookie").is_none(),
        "the session was reused"
    );
    // The proxy proves who the owner is, never a recent password.
    let stored = p.store.session(&session_hash(&s)).unwrap().unwrap();
    assert_eq!(stored.auth_at, chrono::DateTime::UNIX_EPOCH);
}

/// DESIGN 14.7 (designer's addition 5, confirmed by the owner): the proxy
/// session counts as recent authentication, however long ago it began.
#[tokio::test]
async fn recent_auth_satisfied_in_proxy_mode() {
    let p = start(Shape::PassThrough, loopback_peers()).await;
    let s = session(&p).await;
    p.clock.advance(std::time::Duration::from_secs(3600));
    let r = send(
        &p,
        &s,
        reqwest::Method::DELETE,
        "/api/settings/assistant/key",
        r#"{"expected_rev":0}"#,
        browser(PUBLIC, Some("same-origin")),
    )
    .await;
    assert_eq!(r.status(), 422, "past the recent-auth check");
    assert!(r.text().await.unwrap().contains("No key is saved"));
    let r = send(
        &p,
        &s,
        reqwest::Method::POST,
        "/api/reauth",
        "{}",
        browser(PUBLIC, Some("same-origin")),
    )
    .await;
    assert_eq!(r.status(), 200);
    // Nothing was recorded as a password entry.
    let stored = p.store.session(&session_hash(&s)).unwrap().unwrap();
    assert_eq!(stored.auth_at, chrono::DateTime::UNIX_EPOCH);
}

/// Settings does not offer a password behind the proxy (DESIGN 14.13).
#[tokio::test]
async fn settings_offers_no_password_in_proxy_mode() {
    let p = start(Shape::PassThrough, loopback_peers()).await;
    let s = session(&p).await;
    let r = proxied_page(&p, &s, "/settings").await;
    assert_eq!(r.status(), 200);
    let html = r.text().await.unwrap();
    assert!(html.contains("Your reverse proxy signs you in."), "{html}");
    assert!(!html.contains("Require a password"));
    assert!(!html.contains("Turn off the password"));
    let new =
        r#"{"password":"correct horse battery staple","confirm":"correct horse battery staple"}"#;
    for (path, body) in [
        ("/api/auth/password", new),
        ("/api/auth/password/remove", "{}"),
    ] {
        let h = browser(PUBLIC, Some("same-origin"));
        let r = send(&p, &s, reqwest::Method::POST, path, body, h).await;
        assert_eq!(r.status(), 409, "{path}");
        assert_eq!(
            r.text().await.unwrap(),
            "In proxy mode your proxy signs you in."
        );
    }
    assert!(!p.store.owner_exists().unwrap());
}

/// No password by default changes nothing behind the proxy: an
/// unauthenticated request gets no session, a proxied one does, and a
/// password stored from an earlier start is not asked for.
#[tokio::test]
async fn proxy_mode_unchanged() {
    let p = start(Shape::PassThrough, loopback_peers()).await;
    let r = client().get(format!("{}/", p.base)).send().await.unwrap();
    assert_eq!(r.status(), 401);
    assert!(r.headers().get("set-cookie").is_none());
    assert_eq!(class(&r).as_deref(), Some("proxy_unauthenticated"));
    let s = session(&p).await;
    // A password hash in the state does not bring back the sign-in page.
    assert!(
        p.store
            .enable_password("$argon2id$synthetic", "other", "t", p.clock.now_utc())
            .unwrap()
    );
    // That ended every session; the proxy starts a new one as before.
    assert!(p.store.session(&session_hash(&s)).unwrap().is_none());
    let s = session(&p).await;
    let r = proxied_page(&p, &s, "/").await;
    assert_eq!(r.status(), 200);
    let html = r.text().await.unwrap();
    assert!(!html.contains("Sign out"));
    let r = proxied_page(&p, &s, "/settings").await;
    assert!(
        r.text()
            .await
            .unwrap()
            .contains("Your reverse proxy signs you in.")
    );
    // Changes still need the token, and recent authentication is the
    // proxy session's.
    let wrong = Session {
        cookie: s.cookie.clone(),
        csrf: "0".repeat(64),
    };
    let r = post(&p, &wrong, browser(PUBLIC, Some("same-origin"))).await;
    assert_eq!(class(&r).as_deref(), Some("csrf_rejected"));
    p.clock.advance(std::time::Duration::from_secs(3600));
    let r = send(
        &p,
        &s,
        reqwest::Method::DELETE,
        "/api/settings/assistant/key",
        r#"{"expected_rev":0}"#,
        browser(PUBLIC, Some("same-origin")),
    )
    .await;
    assert_eq!(r.status(), 422);
}

#[tokio::test]
async fn expired_sessions_swept_on_create() {
    let p = start(Shape::PassThrough, loopback_peers()).await;
    let first = session(&p).await;
    p.clock.advance(std::time::Duration::from_secs(13 * 3600));
    let _second = session(&p).await;
    assert!(
        p.store.session(&session_hash(&first)).unwrap().is_none(),
        "the idle session was swept when the new one was made"
    );
}

#[test]
fn session_realm_change_deletes_sessions() {
    let d = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let store = Store::open(&d.path().join("state")).unwrap();
    assert!(!store.bind_session_realm("password").unwrap());
    store.create_session("a", "t", t0()).unwrap();
    assert!(!store.bind_session_realm("password").unwrap());
    assert!(store.session("a").unwrap().is_some());
    assert!(store.bind_session_realm("proxy:x").unwrap());
    assert!(store.session("a").unwrap().is_none());
}

fn config_with(
    secret_header: Option<&str>,
    identity_header: Option<&str>,
) -> Result<ProxyAuth, ProxyConfigError> {
    ProxyAuth::new(
        ProxyAuthConfig {
            peers: Vec::new(),
            owner: OWNER,
            secret: Zeroizing::new(SECRET.into()),
            secret_header,
            identity_header,
            expected_origin: None,
        },
        &WebConfig {
            origin: PUBLIC.into(),
            secure_cookies: true,
        },
        "127.0.0.1:7465".parse().unwrap(),
    )
}

#[test]
fn proxy_header_names_configurable_secret_header_required() {
    assert!(matches!(
        config_with(None, None),
        Err(ProxyConfigError::HeaderName {
            flag: "--proxy-secret-header",
            ..
        })
    ));
    config_with(Some(SECRET_HEADER), None).unwrap();
    config_with(Some(SECRET_HEADER), Some(IDENTITY_HEADER)).unwrap();
    config_with(Some("X-Other-Boundary"), Some("X-Demo-User")).unwrap();
}

#[test]
fn header_names_invalid_equal_or_reserved_refused() {
    for bad in [
        "",
        "Bad Header",
        "Bad:Header",
        "Origin",
        "HOST",
        "cookie",
        "Authorization",
        "Content-Type",
        "Content-Length",
        "Transfer-Encoding",
        "Connection",
        "Forwarded",
        "X-UD-CSRF",
        "Sec-Fetch-Site",
        "sec-anything",
        "X-Forwarded-For",
        "x-forwarded-user",
        "X-UD-Refusal",
    ] {
        assert!(
            config_with(Some(bad), None).is_err(),
            "secret header {bad:?}"
        );
        assert!(
            config_with(Some(SECRET_HEADER), Some(bad)).is_err(),
            "identity header {bad:?}"
        );
    }
    // Equal, compared case-insensitively.
    assert!(config_with(Some("X-Demo-Boundary"), Some("x-demo-BOUNDARY")).is_err());
}

#[test]
fn proxy_config_refuses_non_loopback_bind_and_bad_owner() {
    let mk = |owner: &str, bind: &str, expected: Option<&str>| {
        ProxyAuth::new(
            ProxyAuthConfig {
                peers: Vec::new(),
                owner,
                secret: Zeroizing::new(SECRET.into()),
                secret_header: Some(SECRET_HEADER),
                identity_header: None,
                expected_origin: expected,
            },
            &WebConfig {
                origin: PUBLIC.into(),
                secure_cookies: true,
            },
            bind.parse().unwrap(),
        )
    };
    assert!(mk(OWNER, "192.0.2.10:7465", None).is_err());
    for owner in ["", "two words", &"x".repeat(257)] {
        assert!(mk(owner, "127.0.0.1:7465", None).is_err(), "{owner:?}");
    }
    for bad in ["http://127.0.0.1:7465/", "null", "127.0.0.1:7465"] {
        assert!(mk(OWNER, "127.0.0.1:7465", Some(bad)).is_err(), "{bad}");
    }
    mk(OWNER, "127.0.0.1:7465", Some("http://127.0.0.1:7465")).unwrap();
    // The Debug form never shows the secret.
    let a = mk(OWNER, "127.0.0.1:7465", None).unwrap();
    assert!(!format!("{a:?}").contains(SECRET));
}

#[test]
fn proxy_secret_file_rules() {
    let d = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let path = d.path().join("secret");
    let write = |bytes: &[u8], mode: u32| {
        let _ = std::fs::remove_file(&path);
        std::fs::write(&path, bytes).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    // Accepted, with trailing line endings trimmed.
    for (bytes, want) in [
        (format!("{SECRET}\n"), SECRET),
        (format!("{SECRET}\r\n"), SECRET),
        (SECRET.to_owned(), SECRET),
    ] {
        write(bytes.as_bytes(), 0o600);
        assert_eq!(load_secret(&path).unwrap().as_str(), want);
    }
    write(SECRET.as_bytes(), 0o400);
    load_secret(&path).unwrap();
    // Mode.
    for mode in [0o640, 0o604, 0o660, 0o644] {
        write(SECRET.as_bytes(), mode);
        assert!(load_secret(&path).is_err(), "{mode:o}");
    }
    // Size: 4096 bytes accepted, one more refused, never truncated.
    write("a".repeat(4096).as_bytes(), 0o600);
    assert_eq!(load_secret(&path).unwrap().len(), 4096);
    write("a".repeat(4097).as_bytes(), 0o600);
    assert!(load_secret(&path).is_err());
    // Characters: too short, spaces, control characters, inner newline.
    for bad in [
        "a".repeat(31),
        format!("{SECRET} x"),
        format!("{SECRET}\tx"),
        format!("{SECRET}\nx"),
        format!(" {SECRET}"),
        "é".repeat(40),
    ] {
        write(bad.as_bytes(), 0o600);
        let e = load_secret(&path).unwrap_err();
        assert!(!e.to_string().contains(SECRET), "the value is never quoted");
    }
    // A symlink, even to a good file.
    write(SECRET.as_bytes(), 0o600);
    let link = d.path().join("link");
    std::os::unix::fs::symlink(&path, &link).unwrap();
    assert!(load_secret(&link).is_err());
    // A directory, and a FIFO, which must not hang startup.
    assert!(load_secret(d.path()).is_err());
    let fifo = d.path().join("fifo");
    nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::from_bits(0o600).unwrap()).unwrap();
    assert!(load_secret(&fifo).is_err());
    assert!(load_secret(&d.path().join("missing")).is_err());
    // Another owner: needs privileges to set up, so it is checked on the VM
    // (PLAN VM stage A); the rule is `fstat` uid against the effective uid.
}
