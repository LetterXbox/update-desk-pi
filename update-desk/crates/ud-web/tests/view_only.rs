//! web: owner decision 52 (audit A-H1) with decision 62's setup code, and
//! the `Host` check (audit A-M1). Without a password, and without `--auth
//! proxy`, the desk is for viewing: every change but a short list is
//! refused, nothing counts as recent authentication, and the first
//! password needs the one-time setup code from the startup output.

mod common;

use std::collections::BTreeSet;
use std::net::SocketAddr;

use common::*;
use reqwest::Method;
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderValue};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use ud_web::{Gates, PanelOptions, REFUSAL_HEADER};

/// The changes a session without a password may still make (owner
/// decision 52): sign-in, the first password, read-only checks and Stop.
const ALLOWED: [(&str, &str); 15] = [
    ("POST", "/login"),
    ("POST", "/api/auth/password"),
    ("POST", "/api/checks/run"),
    ("POST", "/api/records/{id}/recheck"),
    ("POST", "/api/holds/{hold}/check"),
    ("POST", "/api/hosts/{id}/identity"),
    ("POST", "/api/hosts/{id}/capability"),
    ("POST", "/api/settings/assistant/check"),
    ("POST", "/api/batches/{id}/stop"),
    ("POST", "/batches/{id}/items/{item}/stop"),
    ("POST", "/batches/{id}/stop"),
    ("POST", "/api/assistant/stop"),
    ("POST", "/api/assistant/end"),
    ("POST", "/api/discovery/sessions/{id}/end"),
    // Last: it ends the session.
    ("POST", "/logout"),
];

/// Every other change: refused without a password.
const REFUSED: [(&str, &str); 57] = [
    // Update, and what starts, resumes or accepts a run.
    ("POST", "/updates"),
    ("POST", "/updates/system"),
    ("POST", "/api/batches/{id}/start"),
    ("POST", "/api/batches/{id}/supervise"),
    ("POST", "/api/batches/{id}/items/{item}/accept"),
    ("POST", "/api/holds/{hold}/lift"),
    // PLAN Task 33 Batch 2: the owner's recovery decisions.
    ("POST", "/api/holds/{hold}/restore"),
    ("POST", "/api/holds/{hold}/accept"),
    // PLAN Task 33 Batch 3: the Restore from a Not working row.
    ("POST", "/api/records/{id}/restore"),
    ("POST", "/api/review"),
    ("POST", "/api/drafts/{id}/review"),
    ("POST", "/api/drafts/{id}/dismiss"),
    ("POST", "/api/review/{plan_id}/approve"),
    ("POST", "/api/records/{id}/accept-major"),
    // Host settings that widen an update, and their key material.
    ("POST", "/hosts/{id}/install"),
    ("POST", "/hosts/{id}/user-storage"),
    ("POST", "/api/hosts"),
    ("POST", "/api/hosts/{id}/delete"),
    ("POST", "/api/hosts/{id}/enroll"),
    ("POST", "/api/hosts/{id}/enroll/confirm"),
    ("POST", "/api/hosts/{id}/read-helper"),
    ("POST", "/api/hosts/{id}/reset-notice/dismiss"),
    ("POST", "/api/scope"),
    ("POST", "/api/schedule"),
    // Discovery and exploration.
    ("PUT", "/api/discovery/hosts/{id}"),
    ("POST", "/api/discovery/sessions"),
    ("POST", "/api/discovery/sessions/{id}/consents"),
    ("POST", "/api/discovery/sessions/{id}/resources"),
    ("POST", "/api/hosts/{id}/discover"),
    // Record cards.
    ("POST", "/api/records"),
    ("POST", "/api/records/{id}/delete"),
    ("POST", "/api/records/{id}/retire"),
    ("POST", "/api/records/{id}/custom-command"),
    ("POST", "/api/records/{id}/approvals"),
    ("POST", "/api/records/{id}/approvals/withdraw"),
    ("POST", "/api/records/{id}/steps/{sid}/attest"),
    ("POST", "/api/suggestions/{id}/accept"),
    ("POST", "/api/suggestions/{id}/dismiss"),
    ("POST", "/api/suggestions/{id}/commands/{cid}/trust"),
    // The assistant's settings, its key, and the assistant itself.
    ("PUT", "/api/settings/assistant"),
    ("POST", "/api/settings/assistant/configure"),
    ("PUT", "/api/settings/assistant/key"),
    ("DELETE", "/api/settings/assistant/key"),
    ("POST", "/api/settings/assistant/key/retry"),
    ("POST", "/api/settings/assistant/test"),
    ("POST", "/api/assistant/message"),
    // Authentication.
    ("POST", "/api/reauth"),
    ("POST", "/api/auth/password/remove"),
    // Methods a route does not have are refused too, not only answered
    // 405 by the router.
    ("PATCH", "/updates"),
    ("DELETE", "/api/records"),
    ("PUT", "/api/hosts"),
    ("POST", "/api/discovery/hosts/{id}"),
    ("POST", "/api/settings/assistant"),
    ("POST", "/"),
    ("POST", "/settings"),
    ("POST", "/no-such-route"),
    ("POST", "/hosts/{id}/install/script"),
];

/// The mutating routes `owner_router` declares, read from its source, so
/// a new route cannot be left out of the tables above.
fn declared_changes() -> BTreeSet<(String, String)> {
    let src = include_str!("../src/lib.rs");
    let body = &src[src.find("pub fn owner_router").unwrap()..];
    let body = &body[..body.find(".route_layer").unwrap()];
    let mut out = BTreeSet::new();
    for chunk in body.split(".route(").skip(1) {
        let path = chunk.split('"').nth(1).unwrap();
        let handlers = &chunk[chunk.find(',').unwrap()..];
        for (needle, method) in [
            ("post(", "POST"),
            ("put(", "PUT"),
            ("delete(", "DELETE"),
            ("patch(", "PATCH"),
        ] {
            if handlers.contains(needle) {
                out.insert((method.to_owned(), path.to_owned()));
            }
        }
    }
    out
}

/// `path` with each `{…}` parameter filled in.
fn concrete(path: &str) -> String {
    path.split('/')
        .map(|s| if s.starts_with('{') { "x" } else { s })
        .collect::<Vec<_>>()
        .join("/")
}

fn class(r: &reqwest::Response) -> Option<String> {
    r.headers()
        .get(REFUSAL_HEADER)
        .map(|v| v.to_str().unwrap().to_owned())
}

/// Sends `method path` as a same-origin change with the session's token:
/// JSON for `/api/` routes, a form otherwise.
async fn change(
    app: &App,
    c: &reqwest::Client,
    csrf: &str,
    method: &str,
    path: &str,
) -> reqwest::Response {
    let path = concrete(path);
    let (ct, body) = if path.starts_with("/api/") {
        ("application/json", "{}".to_owned())
    } else {
        ("application/x-www-form-urlencoded", format!("csrf={csrf}"))
    };
    c.request(
        Method::from_bytes(method.as_bytes()).unwrap(),
        format!("{}{path}", app.base),
    )
    .headers(same_origin(app))
    .header("x-ud-csrf", csrf)
    .header(CONTENT_TYPE, ct)
    .body(body)
    .send()
    .await
    .unwrap()
}

async fn viewer(app: &App) -> (reqwest::Client, String) {
    let c = open_client(app).await;
    let (_, html) = page(app, &c, "/").await;
    (c, csrf_of(&html))
}

/// Every mutating route `owner_router` declares is in exactly one table.
#[test]
fn every_declared_change_is_classified() {
    let classified: BTreeSet<(String, String)> = ALLOWED
        .iter()
        .chain(REFUSED.iter())
        .map(|(m, p)| ((*m).to_owned(), (*p).to_owned()))
        .collect();
    assert_eq!(
        classified.len(),
        ALLOWED.len() + REFUSED.len(),
        "a route is in both tables"
    );
    let missing: Vec<_> = declared_changes()
        .difference(&classified)
        .cloned()
        .collect();
    assert!(missing.is_empty(), "unclassified changes: {missing:?}");
}

/// Owner decision 52: without a password, every change in [`REFUSED`] is
/// refused with the view-only message and class `password_required`, even
/// with a valid session, CSRF token and `Origin`; nothing in [`ALLOWED`]
/// is. With a password, none of them is refused that way.
#[tokio::test]
async fn changes_refused_without_a_password_by_table() {
    let app = start(Options {
        catalog: true,
        ..Options::default()
    })
    .await;
    let (c, csrf) = viewer(&app).await;
    for (method, path) in REFUSED {
        let r = change(&app, &c, &csrf, method, path).await;
        assert_eq!(
            (r.status().as_u16(), class(&r).as_deref()),
            (403, Some("password_required")),
            "{method} {path}"
        );
        let text = r.text().await.unwrap();
        assert!(text.contains("for viewing only"), "{method} {path}: {text}");
        assert!(text.contains("setup code"), "{method} {path}: {text}");
    }
    for (method, path) in ALLOWED {
        let r = change(&app, &c, &csrf, method, path).await;
        assert_ne!(
            class(&r).as_deref(),
            Some("password_required"),
            "{method} {path}: {}",
            r.status()
        );
    }
    assert!(!app.store.owner_exists().unwrap(), "still no password");

    // With a password the same changes reach their handlers.
    let app = start(Options {
        catalog: true,
        ..Options::default()
    })
    .await;
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/").await;
    let csrf = csrf_of(&html);
    for (method, path) in REFUSED {
        if path == "/api/auth/password/remove" {
            continue;
        }
        let r = change(&app, &c, &csrf, method, path).await;
        assert_ne!(
            class(&r).as_deref(),
            Some("password_required"),
            "{method} {path}: {}",
            r.status()
        );
    }
    assert!(app.store.owner_exists().unwrap());
}

/// The CSRF guard still answers first: without a password, a change with
/// a missing token or a foreign `Origin` is refused under its own class,
/// before the view-only gate.
#[tokio::test]
async fn csrf_guard_answers_before_the_view_only_gate() {
    let app = start(Options::default()).await;
    let (c, csrf) = viewer(&app).await;
    for (method, path) in [("POST", "/updates"), ("POST", "/api/records")] {
        let r = c
            .request(
                Method::from_bytes(method.as_bytes()).unwrap(),
                format!("{}{path}", app.base),
            )
            .headers(same_origin(&app))
            .header(CONTENT_TYPE, "application/json")
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(class(&r).as_deref(), Some("csrf_rejected"), "{path}");
        let r = c
            .request(
                Method::from_bytes(method.as_bytes()).unwrap(),
                format!("{}{path}", app.base),
            )
            .header("origin", "http://attacker.example")
            .header("x-ud-csrf", &csrf)
            .header(CONTENT_TYPE, "application/json")
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(class(&r).as_deref(), Some("origin_rejected"), "{path}");
    }
}

/// Audit gap: CSRF on every mutating route `owner_router` declares, in
/// both modes, read from its source. Each is refused without the
/// session's token (`csrf_rejected`; `/login`, which has no session yet,
/// excepted), with a foreign `Origin` (`origin_rejected`) and as another
/// site's request (`fetch_site_rejected`), whatever its route.
#[tokio::test]
async fn csrf_checked_on_every_declared_change_in_both_modes() {
    let open = start(Options::default()).await;
    let (oc, ocsrf) = viewer(&open).await;
    let owner = start(Options::default()).await;
    let pc = owner_client(&owner).await;
    let pcsrf = csrf_of(&page(&owner, &pc, "/").await.1);
    let declared = declared_changes();
    // 56 when this was written: the parser found them all.
    assert!(declared.len() >= 56, "{}", declared.len());
    for (app, c, csrf) in [(&open, &oc, &ocsrf), (&owner, &pc, &pcsrf)] {
        for (method, path) in &declared {
            let path = concrete(path);
            let ct = if path.starts_with("/api/") {
                "application/json"
            } else {
                "application/x-www-form-urlencoded"
            };
            let send = |headers: HeaderMap, token: Option<&str>| {
                let mut r = c
                    .request(
                        Method::from_bytes(method.as_bytes()).unwrap(),
                        format!("{}{path}", app.base),
                    )
                    .headers(headers)
                    .header(CONTENT_TYPE, ct)
                    .body(if ct == "application/json" { "{}" } else { "" });
                if let Some(t) = token {
                    r = r.header("x-ud-csrf", t);
                }
                r.send()
            };
            if path != "/login" {
                let r = send(same_origin(app), None).await.unwrap();
                assert_eq!(
                    class(&r).as_deref(),
                    Some("csrf_rejected"),
                    "{method} {path}: no token"
                );
            }
            let mut foreign = HeaderMap::new();
            foreign.insert(
                "origin",
                HeaderValue::from_static("http://attacker.example"),
            );
            let r = send(foreign, Some(csrf)).await.unwrap();
            assert_eq!(
                class(&r).as_deref(),
                Some("origin_rejected"),
                "{method} {path}: foreign origin"
            );
            let mut cross = same_origin(app);
            cross.insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
            let r = send(cross, Some(csrf)).await.unwrap();
            assert_eq!(
                class(&r).as_deref(),
                Some("fetch_site_rejected"),
                "{method} {path}: cross-site"
            );
        }
    }
    assert!(!open.store.owner_exists().unwrap());
    assert!(owner.store.owner_exists().unwrap());
}

/// Viewing works without a password: every page, with the view-only
/// notice, and Settings asks for the setup code.
#[tokio::test]
async fn viewing_works_without_a_password() {
    let app = start(Options {
        catalog: true,
        ..Options::default()
    })
    .await;
    let (c, _) = viewer(&app).await;
    for path in ["/", "/batches", "/monitoring", "/settings"] {
        let (s, html) = page(&app, &c, path).await;
        assert_eq!(s, 200, "{path}");
        assert!(html.contains(r#"id="view-only""#), "{path}");
    }
    let (_, html) = page(&app, &c, "/settings").await;
    assert!(html.contains(r#"id="s-code""#));
    assert!(html.contains("startup output"));
    let (s, _) = page(&app, &c, "/api/status").await;
    assert_eq!(s, 200);
    // A read-only check runs.
    let (_, html) = page(&app, &c, "/").await;
    let r = change(&app, &c, &csrf_of(&html), "POST", "/api/checks/run").await;
    assert_eq!(r.status(), 202);
    // With a password the notice goes.
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/").await;
    assert!(!html.contains(r#"id="view-only""#));
}

/// Without a password nothing counts as recent authentication, so a
/// route that needs it is refused even by `GET`: the install script, which
/// holds the host's request key.
#[tokio::test]
async fn recent_auth_routes_refused_without_a_password() {
    let app = start(Options {
        catalog: true,
        pi_updates: true,
        ..Options::default()
    })
    .await;
    let (c, _) = viewer(&app).await;
    let r = c
        .get(format!("{}/hosts/x/install/script", app.base))
        .send()
        .await
        .unwrap();
    assert_eq!(
        (r.status().as_u16(), class(&r).as_deref()),
        (403, Some("password_required"))
    );
}

async fn post_password(app: &App, c: &reqwest::Client, body: serde_json::Value) -> (u16, String) {
    let (_, html) = page(app, c, "/").await;
    let r = c
        .post(format!("{}/api/auth/password", app.base))
        .headers(same_origin(app))
        .header("x-ud-csrf", csrf_of(&html))
        .header(CONTENT_TYPE, "application/json")
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    (r.status().as_u16(), r.text().await.unwrap())
}

/// Owner decision 62: a web request alone never sets the first password.
/// Without the setup code, or with a wrong one, nothing changes; with the
/// code it is set, and this browser stays signed in.
#[tokio::test]
async fn first_password_needs_the_setup_code() {
    let app = start(Options::default()).await;
    let (c, _) = viewer(&app).await;
    let code = setup_code(&app);
    assert_eq!(code.len(), 32, "128 bits as hex");
    let (s, text) = post_password(
        &app,
        &c,
        serde_json::json!({ "password": PASSWORD, "confirm": PASSWORD }),
    )
    .await;
    assert_eq!(s, 403, "{text}");
    assert!(text.contains("setup code"), "{text}");
    let wrong = "0".repeat(32);
    let r = set_password_with_code(&app, &c, &wrong, PASSWORD, PASSWORD).await;
    assert_eq!(r.status(), 403);
    assert!(!app.store.owner_exists().unwrap());
    // Surrounding white space, as pasted from a terminal, is fine.
    let r = set_password_with_code(&app, &c, &format!("  {code}\n"), PASSWORD, PASSWORD).await;
    assert_eq!(r.status(), 200);
    assert!(app.store.owner_exists().unwrap());
    let (s, _) = page(&app, &c, "/settings").await;
    assert_eq!(s, 200, "still signed in");
    // With a password there is no setup code.
    assert_eq!(app.state.issue_setup_code().unwrap(), None);
}

/// The setup code works once, and a new one replaces the last; turning
/// the password off leaves none until the next start issues one.
#[tokio::test]
async fn setup_code_works_once_and_is_replaced() {
    let app = start(Options::default()).await;
    let (c, _) = viewer(&app).await;
    let first = setup_code(&app);
    let second = setup_code(&app);
    assert_ne!(first, second);
    let r = set_password_with_code(&app, &c, &first, PASSWORD, PASSWORD).await;
    assert_eq!(r.status(), 403, "replaced");
    let r = set_password_with_code(&app, &c, &second, PASSWORD, PASSWORD).await;
    assert_eq!(r.status(), 200);
    assert!(app.store.disable_password().unwrap());
    let (c, _) = viewer(&app).await;
    let r = set_password_with_code(&app, &c, &second, PASSWORD, PASSWORD).await;
    assert_eq!(r.status(), 403, "used up");
    assert!(!app.store.owner_exists().unwrap());
    let third = setup_code(&app);
    let r = set_password_with_code(&app, &c, &third, PASSWORD, PASSWORD).await;
    assert_eq!(r.status(), 200);
}

/// The setup code lasts 30 minutes.
#[tokio::test]
async fn setup_code_expires_after_30_minutes() {
    let app = start(Options::default()).await;
    let code = setup_code(&app);
    app.clock.advance(std::time::Duration::from_secs(29 * 60));
    let (c, _) = viewer(&app).await;
    app.clock.advance(std::time::Duration::from_secs(60));
    let r = set_password_with_code(&app, &c, &code, PASSWORD, PASSWORD).await;
    assert_eq!(r.status(), 403, "expired at 30 minutes");
    let code = setup_code(&app);
    let r = set_password_with_code(&app, &c, &code, PASSWORD, PASSWORD).await;
    assert_eq!(r.status(), 200);
}

/// A wrong setup code counts as a failed attempt in the login throttle,
/// so codes cannot be guessed quickly.
#[tokio::test]
async fn wrong_setup_codes_are_throttled() {
    let app = start(Options::default()).await;
    let (c, _) = viewer(&app).await;
    let code = setup_code(&app);
    let wrong = "f".repeat(32);
    for _ in 0..ud_web::auth::FREE_LOGIN_FAILURES {
        let r = set_password_with_code(&app, &c, &wrong, PASSWORD, PASSWORD).await;
        assert_eq!(r.status(), 403);
    }
    let r = set_password_with_code(&app, &c, &code, PASSWORD, PASSWORD).await;
    assert_eq!(r.status(), 429, "locked, even with the right code");
    app.clock.advance(std::time::Duration::from_secs(2));
    let r = set_password_with_code(&app, &c, &code, PASSWORD, PASSWORD).await;
    assert_eq!(r.status(), 200);
}

// --- Host (audit A-M1) -------------------------------------------------------

/// `GET /` with `host`, and the response.
async fn get_with_host(app: &App, path: &str, host: &str) -> reqwest::Response {
    client()
        .get(format!("{}{path}", app.base))
        .header("host", host)
        .send()
        .await
        .unwrap()
}

/// Audit A-M1: a request sent to another name (a DNS-rebinding page under
/// the attacker's own name) is refused before any session is made; the
/// desk's own names pass, case-insensitively.
#[tokio::test]
async fn host_must_be_the_desks_own_name() {
    let app = start(Options::default()).await;
    let port = app.base.rsplit(':').next().unwrap().to_owned();
    for host in [
        format!("attacker.example:{port}"),
        "attacker.example".to_owned(),
        format!("localhost:{port}"),
        format!("127.0.0.1:{}", port.parse::<u16>().unwrap() + 1),
    ] {
        let r = get_with_host(&app, "/", &host).await;
        assert_eq!(
            (r.status().as_u16(), class(&r).as_deref()),
            (403, Some("host_rejected")),
            "{host}"
        );
        assert!(r.headers().get("set-cookie").is_none(), "{host}");
    }
    let own = app.base.trim_start_matches("http://").to_owned();
    for host in [own.clone(), own.to_uppercase()] {
        let r = get_with_host(&app, "/", &host).await;
        assert_eq!(r.status(), 200, "{host}");
    }
    // The fixed assets carry no data and are served whatever the name.
    let r = get_with_host(&app, "/static/app.css", "attacker.example").await;
    assert_eq!(r.status(), 200);
    // A change sent to another name is refused before the CSRF guard.
    let (c, csrf) = viewer(&app).await;
    let r = c
        .post(format!("{}/api/checks/run", app.base))
        .header("host", "attacker.example")
        .headers(same_origin(&app))
        .header("x-ud-csrf", csrf)
        .header(CONTENT_TYPE, "application/json")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(class(&r).as_deref(), Some("host_rejected"));
}

/// With a configured origin (a LAN name), its host and the bound address
/// both pass; anything else is refused.
#[tokio::test]
async fn host_may_be_the_origin_or_the_bound_address() {
    let app = start(Options {
        origin: Some("http://desk.example.lan:7465".into()),
        ..Options::default()
    })
    .await;
    let bound = app.base.trim_start_matches("http://").to_owned();
    for (host, ok) in [
        ("desk.example.lan:7465", true),
        ("DESK.EXAMPLE.LAN:7465", true),
        (bound.as_str(), true),
        ("desk.example.lan", false),
        ("desk.example.lan:7466", false),
        ("other.example.lan:7465", false),
    ] {
        let r = get_with_host(&app, "/", host).await;
        assert_eq!(r.status() == 200, ok, "{host}: {}", r.status());
    }
}

/// A raw HTTP/1 request, and the status code of its answer.
async fn raw_status(app: &App, request: &str) -> u16 {
    let addr = app.base.trim_start_matches("http://");
    let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
    s.write_all(request.as_bytes()).await.unwrap();
    let mut out = Vec::new();
    s.read_to_end(&mut out).await.unwrap();
    let text = String::from_utf8_lossy(&out);
    text.split(' ').nth(1).unwrap().parse().unwrap()
}

/// A repeated or missing `Host` is refused, and so is an absolute-form
/// request whose authority is another name, whatever `Host` says.
#[tokio::test]
async fn host_repeated_missing_or_contradicted_refused() {
    let app = start(Options::default()).await;
    let own = app.base.trim_start_matches("http://").to_owned();
    let ok = format!("GET / HTTP/1.1\r\nHost: {own}\r\nConnection: close\r\n\r\n");
    assert_eq!(raw_status(&app, &ok).await, 200);
    // A repeated `Host` may be refused by the HTTP layer itself (400).
    let repeated =
        format!("GET / HTTP/1.1\r\nHost: {own}\r\nHost: {own}\r\nConnection: close\r\n\r\n");
    assert!(matches!(raw_status(&app, &repeated).await, 400 | 403));
    for request in [
        "GET / HTTP/1.0\r\n\r\n".to_owned(),
        format!(
            "GET http://attacker.example/ HTTP/1.1\r\nHost: {own}\r\nConnection: close\r\n\r\n"
        ),
    ] {
        assert_eq!(raw_status(&app, &request).await, 403, "{request:?}");
    }
    let absolute =
        format!("GET http://{own}/ HTTP/1.1\r\nHost: {own}\r\nConnection: close\r\n\r\n");
    assert_eq!(raw_status(&app, &absolute).await, 200);
}

// --- HTTP/2 and competing setup codes (review P257-C2) ----------------------

/// The desk's port.
fn port_of(app: &App) -> u16 {
    app.base.rsplit(':').next().unwrap().parse().unwrap()
}

/// A cookie-keeping client that speaks HTTP/2 from its first byte (prior
/// knowledge, cleartext), each of `names` resolved to the desk's own
/// address, so a request to `http://<name>:<port>/` reaches the desk with
/// `<name>:<port>` as its `:authority`.
fn h2_client(app: &App, names: &[&str]) -> reqwest::Client {
    let addr: SocketAddr = app.base.trim_start_matches("http://").parse().unwrap();
    let mut b = reqwest::Client::builder()
        .cookie_store(true)
        .redirect(reqwest::redirect::Policy::none())
        .http2_prior_knowledge();
    for name in names {
        b = b.resolve(name, addr);
    }
    b.build().unwrap()
}

/// `GET path` on `url_base` through `c`, with `host` when given; the
/// answer, which must have come over HTTP/2.
async fn h2_get(c: &reqwest::Client, url_base: &str, host: Option<&str>) -> reqwest::Response {
    let mut req = c.get(format!("{url_base}/"));
    if let Some(h) = host {
        req = req.header("host", h);
    }
    let r = req.send().await.unwrap();
    assert_eq!(r.version(), reqwest::Version::HTTP_2, "not HTTP/2");
    r
}

/// Review P257-C2 (audit A-M1 over real HTTP/2): `GET /` sent with the
/// desk's own `:authority` is served, and makes a session; a foreign
/// `:authority` is refused before any session is made; and a `host`
/// header that contradicts the `:authority` is refused whichever of the
/// two is the desk's own name.
#[tokio::test]
async fn p257_c2_http2_authority_is_checked_on_the_page() {
    let app = start(Options::default()).await;
    let port = port_of(&app);
    let own = app.base.trim_start_matches("http://").to_owned();
    let foreign = format!("http://attacker.example:{port}");
    let r = h2_get(&h2_client(&app, &[]), &app.base, None).await;
    assert_eq!(r.status(), 200);
    assert!(r.headers().get("set-cookie").is_some(), "a session is made");
    for (base, host) in [
        (foreign.as_str(), None),
        (app.base.as_str(), Some(format!("attacker.example:{port}"))),
        (foreign.as_str(), Some(own.clone())),
    ] {
        let r = h2_get(
            &h2_client(&app, &["attacker.example"]),
            base,
            host.as_deref(),
        )
        .await;
        assert_eq!(
            (r.status().as_u16(), class(&r).as_deref()),
            (403, Some("host_rejected")),
            "{base} {host:?}"
        );
        assert!(r.headers().get("set-cookie").is_none(), "{base} {host:?}");
    }
}

/// Review P257-C2: `POST /api/auth/password` over real HTTP/2. Sent to a
/// foreign `:authority`, with a valid session, its token and the setup
/// code, it is refused by the `Host` check and changes nothing: the code
/// is not used up and no attempt is counted. Sent to the desk's own, the
/// same code sets the password.
#[tokio::test]
async fn p257_c2_http2_first_password_needs_the_desks_authority() {
    let app = start(Options::default()).await;
    let port = port_of(&app);
    let code = setup_code(&app);
    let c = h2_client(&app, &[]);
    let r = h2_get(&c, &app.base, None).await;
    assert_eq!(r.status(), 200);
    let cookie = r.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let csrf = csrf_of(&r.text().await.unwrap());
    let body = serde_json::json!({ "setup_code": code, "password": PASSWORD, "confirm": PASSWORD })
        .to_string();
    let post = |c: &reqwest::Client, url: String| {
        c.post(url)
            .headers(same_origin(&app))
            .header("cookie", &cookie)
            .header("x-ud-csrf", &csrf)
            .header(CONTENT_TYPE, "application/json")
            .body(body.clone())
            .send()
    };
    let foreign = h2_client(&app, &["attacker.example"]);
    for _ in 0..=ud_web::auth::FREE_LOGIN_FAILURES {
        let r = post(
            &foreign,
            format!("http://attacker.example:{port}/api/auth/password"),
        )
        .await
        .unwrap();
        assert_eq!(r.version(), reqwest::Version::HTTP_2);
        assert_eq!(
            (r.status().as_u16(), class(&r).as_deref()),
            (403, Some("host_rejected"))
        );
    }
    assert!(!app.store.owner_exists().unwrap());
    let r = post(&c, format!("{}/api/auth/password", app.base))
        .await
        .unwrap();
    assert_eq!(r.version(), reqwest::Version::HTTP_2);
    assert_eq!(
        r.status(),
        200,
        "the code is still current, nothing throttled"
    );
    assert!(app.store.owner_exists().unwrap());
}

/// Review P257-C2: three browsers submit the same setup code, each with
/// its own password. Each passes the code's check and has its password
/// hashed, and all three wait together just before the store (the
/// throttle admits one attempt in flight, so they are let through to
/// that point one at a time); then they compete. Exactly one sets the
/// password; the others are told a password was set meanwhile, and only
/// the winner's password signs in.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p257_c2_competing_submissions_of_one_setup_code_set_one_password() {
    const AT: &str = Gates::ENABLE_BEFORE_STORE;
    let gates = Gates::default();
    let app = start(Options {
        panel: Some(PanelOptions {
            gates: gates.clone(),
            ..PanelOptions::default()
        }),
        ..Options::default()
    })
    .await;
    let code = setup_code(&app);
    let passwords: Vec<String> = (0..3).map(|i| format!("{PASSWORD} {i}")).collect();
    let mut browsers = Vec::new();
    for _ in 0..3 {
        browsers.push(viewer(&app).await.0);
    }
    let (a, b, c, p) = (&app, &browsers, &code, &passwords);
    let submit = move |i: usize| async move {
        let r = set_password_with_code(a, &b[i], c, &p[i], &p[i]).await;
        (r.status().as_u16(), r.text().await.unwrap())
    };
    gates.close(AT);
    let raced = tokio::time::timeout(std::time::Duration::from_secs(60), async {
        tokio::join!(
            submit(0),
            async {
                gates.reached_by(AT, 1).await;
                submit(1).await
            },
            async {
                gates.reached_by(AT, 2).await;
                submit(2).await
            },
            async {
                gates.reached_by(AT, 3).await;
                gates.open(AT);
            },
        )
    })
    .await
    .expect("all three submissions reached the store");
    let answers = [raced.0, raced.1, raced.2];
    let won: Vec<usize> = (0..3).filter(|i| answers[*i].0 == 200).collect();
    assert_eq!(won.len(), 1, "{answers:?}");
    for (i, (status, text)) in answers.iter().enumerate() {
        if i != won[0] {
            assert_eq!(*status, 409, "{text}");
            assert!(text.contains("set meanwhile"), "{text}");
        }
    }
    assert!(app.store.owner_exists().unwrap());
    for (i, password) in passwords.iter().enumerate() {
        let want = if i == won[0] { 303 } else { 401 };
        assert_eq!(login(&app, &client(), password).await.status(), want, "{i}");
    }
}

// --- --trusted-proxy without --auth proxy (audit A-M2) -----------------------

/// Audit A-M2 (designer's call): `--trusted-proxy` without `--auth proxy`
/// signs no one in. Without a password it is no-password mode: everyone
/// the proxy forwards only views, and a change is refused; the first
/// password still needs the setup code, after which visitors must sign in.
#[tokio::test]
async fn trusted_proxy_without_proxy_auth_only_views() {
    let app = start(Options {
        catalog: true,
        ..Options::default()
    })
    .await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxied = format!("http://{}", listener.local_addr().unwrap());
    let served = ud_web::app(
        app.state.clone(),
        Some(ud_web::TrustedProxy::one([127, 0, 0, 1].into())),
    );
    tokio::spawn(async move {
        axum::serve(
            listener,
            served.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap()
    });
    // The proxy forwards the public name.
    let own = app.base.trim_start_matches("http://").to_owned();
    let mut forwarded = HeaderMap::new();
    forwarded.insert("host", HeaderValue::from_str(&own).unwrap());
    let c = client();
    let r = c
        .get(format!("{proxied}/"))
        .headers(forwarded.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let html = r.text().await.unwrap();
    assert!(html.contains(r#"id="view-only""#));
    let csrf = csrf_of(&html);
    for (path, ct, body) in [
        (
            "/updates",
            "application/x-www-form-urlencoded",
            format!("csrf={csrf}"),
        ),
        ("/api/records", "application/json", "{}".to_owned()),
        (
            "/hosts/x/user-storage",
            "application/x-www-form-urlencoded",
            format!("csrf={csrf}"),
        ),
    ] {
        let r = c
            .post(format!("{proxied}{path}"))
            .headers(forwarded.clone())
            .headers(same_origin(&app))
            .header(CONTENT_TYPE, ct)
            .header("x-ud-csrf", &csrf)
            .body(body)
            .send()
            .await
            .unwrap();
        assert_eq!(class(&r).as_deref(), Some("password_required"), "{path}");
    }
    // The owner sets the password with the code; then a proxied visitor
    // without a session is sent to sign in.
    let code = setup_code(&app);
    let r = c
        .post(format!("{proxied}/api/auth/password"))
        .headers(forwarded.clone())
        .headers(same_origin(&app))
        .header(CONTENT_TYPE, "application/json")
        .header("x-ud-csrf", &csrf)
        .body(
            serde_json::json!({ "setup_code": code, "password": PASSWORD, "confirm": PASSWORD })
                .to_string(),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let r = client()
        .get(format!("{proxied}/"))
        .headers(forwarded)
        .send()
        .await
        .unwrap();
    assert_eq!(
        r.headers().get("location").map(|v| v.to_str().unwrap()),
        Some("/login")
    );
}
