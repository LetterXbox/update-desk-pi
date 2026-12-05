//! web: owner authentication over a real loopback socket: no password by
//! default, a password turned on in Settings (DESIGN 9.1, 14.13).

mod common;

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use common::*;
use reqwest::header::CONTENT_TYPE;
use ud_core::clock::Clock;
use ud_web::auth::{MAX_LIVE_SESSIONS, NEW_SESSIONS_PER_MINUTE};
use ud_web::{Gates, PanelOptions, ServeError, Tls, TrustedProxy, public_config};

fn set_cookie(r: &reqwest::Response) -> String {
    r.headers()
        .get("set-cookie")
        .expect("set-cookie")
        .to_str()
        .unwrap()
        .to_owned()
}

/// The stored hash of the session a `Set-Cookie` value names.
fn id_hash(set_cookie: &str) -> String {
    use sha2::{Digest, Sha256};
    let id = set_cookie
        .split(';')
        .next()
        .and_then(|kv| kv.split_once('='))
        .unwrap()
        .1;
    Sha256::digest(id.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A browser's first visit: its client and its session's stored hash.
async fn first_visit(app: &App) -> (reqwest::Client, String) {
    let c = client();
    let r = c.get(format!("{}/", app.base)).send().await.unwrap();
    assert_eq!(r.status(), 200);
    let hash = id_hash(&set_cookie(&r));
    (c, hash)
}

async fn csrf(app: &App, c: &reqwest::Client) -> String {
    let (s, html) = page(app, c, "/").await;
    assert_eq!(s, 200, "{html}");
    csrf_of(&html)
}

/// Settings, *Turn off the password*.
async fn remove_password(app: &App, c: &reqwest::Client) -> (u16, String) {
    let token = csrf(app, c).await;
    let (s, _, text) = call(
        app,
        c,
        &token,
        reqwest::Method::POST,
        "/api/auth/password/remove",
        serde_json::json!({}),
    )
    .await;
    (s, text)
}

/// Turns the password on from `c`; the stored hash of the new session the
/// response gives it.
async fn enable(app: &App, c: &reqwest::Client) -> String {
    let r = set_password(app, c, PASSWORD, PASSWORD).await;
    assert_eq!(r.status(), 200);
    id_hash(&set_cookie(&r))
}

/// A cookieless `GET /` with these Fetch Metadata headers.
async fn cookieless(app: &App, fetch: &[(&str, &str)]) -> reqwest::Response {
    let mut r = client().get(format!("{}/", app.base));
    for (k, v) in fetch {
        r = r.header(*k, *v);
    }
    r.send().await.unwrap()
}

async fn with_gates() -> (App, Gates) {
    let gates = Gates::default();
    let app = start(Options {
        panel: Some(PanelOptions {
            gates: gates.clone(),
            ..PanelOptions::default()
        }),
        ..Options::default()
    })
    .await;
    (app, gates)
}

#[tokio::test]
async fn first_visit_gets_session_without_password() {
    let app = start(Options::default()).await;
    let c = client();
    let r = c.get(format!("{}/", app.base)).send().await.unwrap();
    assert_eq!(r.status(), 200);
    let cookie = set_cookie(&r);
    assert!(cookie.starts_with("ud_session="), "{cookie}");
    let html = r.text().await.unwrap();
    assert!(html.contains("Run check now"));
    assert!(!html.contains("Sign out"), "nothing to sign out of");
    assert!(app.store.session(&id_hash(&cookie)).unwrap().is_some());
    // The session is reused, and serves the API too.
    let r = c
        .get(format!("{}/settings", app.base))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert!(r.headers().get("set-cookie").is_none(), "reused");
    let r = c
        .get(format!("{}/api/status", app.base))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    // The fixed assets and changes never make a session.
    let r = client()
        .get(format!("{}/static/app.js", app.base))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert!(r.headers().get("set-cookie").is_none());
    let r = client()
        .post(format!("{}/api/checks/run", app.base))
        .headers(same_origin(&app))
        .header(CONTENT_TYPE, "application/json")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    assert!(r.headers().get("set-cookie").is_none());
    // The sign-in page leads back to the desk.
    let (s, _) = page(&app, &client(), "/login").await;
    assert_eq!(s, 303);
    assert!(!app.store.owner_exists().unwrap());
}

/// DESIGN 9.3 is unchanged without a password: every change needs the
/// session's token and the configured `Origin`, and `Sec-Fetch-Site`
/// when sent.
#[tokio::test]
async fn change_without_csrf_or_origin_refused_without_password() {
    let app = start(Options::default()).await;
    let c = open_client(&app).await;
    let token = csrf(&app, &c).await;
    let run = || {
        c.post(format!("{}/api/checks/run", app.base))
            .header(CONTENT_TYPE, "application/json")
            .body("{}")
    };
    // No token.
    let r = run().headers(same_origin(&app)).send().await.unwrap();
    assert_eq!(r.status(), 403);
    // A wrong token.
    let r = run()
        .headers(same_origin(&app))
        .header("x-ud-csrf", "0".repeat(64))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    // No Origin, or another website's.
    let r = run().header("x-ud-csrf", &token).send().await.unwrap();
    assert_eq!(r.status(), 403);
    let r = run()
        .header("x-ud-csrf", &token)
        .header("origin", "http://evil.example")
        .header("sec-fetch-site", "cross-site")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    // The right Origin from another site, as the browser reports it.
    let r = run()
        .header("x-ud-csrf", &token)
        .header("origin", &app.origin)
        .header("sec-fetch-site", "cross-site")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    // Another website's form never carries the session's token, even with
    // the browser's own cookie.
    let r = c
        .post(format!("{}/logout", app.base))
        .header("origin", "http://evil.example")
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body("csrf=")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    let r = run()
        .headers(same_origin(&app))
        .header("x-ud-csrf", &token)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 202);
}

/// Owner decision 52: without a password nothing counts as recent
/// authentication (it used to be the session, DESIGN 14.13). Actions that
/// need it are refused, class `password_required`, and so is
/// re-authentication.
#[tokio::test]
async fn recent_auth_never_holds_without_password() {
    let app = start(Options::default()).await;
    let c = open_client(&app).await;
    let token = csrf(&app, &c).await;
    for (method, path, body) in [
        (
            reqwest::Method::DELETE,
            "/api/settings/assistant/key",
            serde_json::json!({ "expected_rev": 0 }),
        ),
        (reqwest::Method::POST, "/api/reauth", serde_json::json!({})),
    ] {
        let r = c
            .request(method, format!("{}{path}", app.base))
            .headers(same_origin(&app))
            .header("x-ud-csrf", &token)
            .header(CONTENT_TYPE, "application/json")
            .body(body.to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 403, "{path}");
        assert_eq!(
            r.headers()
                .get(ud_web::REFUSAL_HEADER)
                .and_then(|v| v.to_str().ok()),
            Some("password_required"),
            "{path}"
        );
    }
}

const LAN: &str = "192.0.2.10:7465";

async fn lan_app() -> App {
    let c = public_config(LAN.parse().unwrap(), &Tls::None, None, None).unwrap();
    start(Options {
        secure_cookies: c.secure_cookies,
        origin: Some(c.origin),
        ..Options::default()
    })
    .await
}

/// Browsers usually omit `Sec-Fetch-Site` on a plain-HTTP LAN address; the
/// configured `Origin` and the token still decide (DESIGN 9.3, 14.13).
#[tokio::test]
async fn lan_change_without_fetch_metadata_accepted() {
    let app = lan_app().await;
    let c = open_client(&app).await;
    let token = csrf(&app, &c).await;
    let r = c
        .post(format!("{}/api/checks/run", app.base))
        .header(CONTENT_TYPE, "application/json")
        .header("origin", "http://192.0.2.10:7465")
        .header("x-ud-csrf", &token)
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 202);
}

#[tokio::test]
async fn password_must_be_long_enough_and_repeated() {
    let app = start(Options::default()).await;
    let c = open_client(&app).await;
    let r = set_password(&app, &c, "short", "short").await;
    assert_eq!(r.status(), 400);
    assert!(r.text().await.unwrap().contains("at least 12 characters"));
    let r = set_password(&app, &c, PASSWORD, "correct horse battery stapler").await;
    assert_eq!(r.status(), 400);
    assert_eq!(r.text().await.unwrap(), "The passwords do not match.");
    assert!(!app.store.owner_exists().unwrap());
    assert_eq!(
        set_password(&app, &c, PASSWORD, PASSWORD).await.status(),
        200
    );
    // Once set, it is changed only by turning it off first.
    let r = set_password(&app, &c, PASSWORD, PASSWORD).await;
    assert_eq!(r.status(), 409);
    assert_eq!(r.text().await.unwrap(), "A password is already set.");
}

#[tokio::test]
async fn enable_password_ends_other_sessions_keeps_current() {
    let app = start(Options::default()).await;
    let (a, ha) = first_visit(&app).await;
    let (b, hb) = first_visit(&app).await;
    let token_b = csrf(&app, &b).await;
    let new = enable(&app, &a).await;
    // The current browser continues in a new session, just authenticated;
    // its old session ID is gone (review P124-C1).
    assert_ne!(new, ha);
    assert!(app.store.session(&ha).unwrap().is_none());
    let s = app.store.session(&new).unwrap().unwrap();
    assert_eq!(s.auth_at, app.clock.now_utc());
    assert_eq!(page(&app, &a, "/").await.0, 200);
    // Every other session has ended.
    assert!(app.store.session(&hb).unwrap().is_none());
    let r = b.get(format!("{}/", app.base)).send().await.unwrap();
    assert_eq!(r.status(), 303);
    assert_eq!(r.headers()["location"], "/login");
    assert!(r.headers().get("set-cookie").is_none());
    let (s, _) = api(&app, &b, &token_b, "/api/checks/run", serde_json::json!({})).await;
    assert_eq!(s, 403);
    // With a password, Sign out is offered.
    assert!(page(&app, &a, "/").await.1.contains("Sign out"));
}

/// Review P124-C1: a cookie planted before the password (cookies are not
/// port-scoped, so another service on the host could set one) grants
/// nothing once the owner turns the password on with it.
#[tokio::test]
async fn planted_cookie_refused_after_activation() {
    let app = start(Options::default()).await;
    let planted = cookieless(&app, &[]).await;
    let pair = set_cookie(&planted).split(';').next().unwrap().to_owned();
    // The owner's browser uses the planted session and turns a password on.
    let get = |path: &str| {
        client()
            .get(format!("{}{path}", app.base))
            .header("cookie", &pair)
    };
    let html = get("/").send().await.unwrap().text().await.unwrap();
    let token = csrf_of(&html);
    let r = client()
        .post(format!("{}/api/auth/password", app.base))
        .headers(same_origin(&app))
        .header("cookie", &pair)
        .header("x-ud-csrf", &token)
        .header(CONTENT_TYPE, "application/json")
        .body(
            serde_json::json!({
                "setup_code": setup_code(&app),
                "password": PASSWORD,
                "confirm": PASSWORD,
            })
            .to_string(),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let fresh = set_cookie(&r);
    assert_ne!(fresh.split(';').next().unwrap(), pair);
    // Whoever planted it is refused: pages, the API and changes.
    let r = get("/").send().await.unwrap();
    assert_eq!(r.status(), 303);
    assert_eq!(r.headers()["location"], "/login");
    assert_eq!(get("/api/status").send().await.unwrap().status(), 401);
    let r = client()
        .post(format!("{}/api/checks/run", app.base))
        .headers(same_origin(&app))
        .header("cookie", &pair)
        .header("x-ud-csrf", &token)
        .header(CONTENT_TYPE, "application/json")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    // The owner's new session works.
    let r = client()
        .get(format!("{}/", app.base))
        .header("cookie", fresh.split(';').next().unwrap())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
}

#[tokio::test]
async fn disable_password_needs_recent_auth() {
    let app = start(Options::default()).await;
    let c = owner_client(&app).await;
    app.clock.advance(Duration::from_secs(11 * 60));
    let (s, text) = remove_password(&app, &c).await;
    assert_eq!(s, 403);
    assert!(text.starts_with("Enter your password again"), "{text}");
    assert!(app.store.owner_exists().unwrap());
    let token = csrf(&app, &c).await;
    let reauth = |password: &'static str| {
        let (app, c, token) = (&app, &c, token.clone());
        async move {
            call(
                app,
                c,
                &token,
                reqwest::Method::POST,
                "/api/reauth",
                serde_json::json!({ "password": password }),
            )
            .await
            .0
        }
    };
    assert_eq!(reauth("wrong password").await, 401);
    assert_eq!(reauth("").await, 401);
    assert_eq!(reauth(PASSWORD).await, 200);
    let (s, text) = remove_password(&app, &c).await;
    assert_eq!(s, 200, "{text}");
    assert!(!app.store.owner_exists().unwrap());
    // The session continues, now without a password.
    let (s, html) = page(&app, &c, "/settings").await;
    assert_eq!(s, 200);
    assert!(html.contains("This desk has no password, so it is for viewing only"));
    assert!(!html.contains("Sign out"));
    // And there is nothing left to turn off: without a password the desk
    // is for viewing, so the route is refused (owner decision 52).
    let (s, text) = remove_password(&app, &c).await;
    assert_eq!(s, 403, "{text}");
    assert!(text.contains("for viewing only"), "{text}");
}

#[tokio::test]
async fn login_required_once_password_set() {
    let app = start(Options::default()).await;
    let (s, html) = page(&app, &open_client(&app).await, "/settings").await;
    assert_eq!(s, 200);
    assert!(
        html.contains("This desk has no password, so it is for viewing only"),
        "{html}"
    );
    assert!(html.contains("Require a password"));
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/settings").await;
    assert!(html.contains("A password is required to use this desk."));
    assert!(html.contains("Turn off the password"));
    // A new browser gets no session: it signs in first.
    let other = client();
    let r = other.get(format!("{}/", app.base)).send().await.unwrap();
    assert_eq!(r.status(), 303);
    assert_eq!(r.headers()["location"], "/login");
    assert!(r.headers().get("set-cookie").is_none());
    let (s, html) = page(&app, &other, "/login").await;
    assert_eq!(s, 200);
    assert!(html.contains("Sign in"));
    let r = other
        .get(format!("{}/api/status", app.base))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    assert_eq!(login(&app, &other, "wrong password").await.status(), 401);
    assert_eq!(login(&app, &other, PASSWORD).await.status(), 303);
    assert_eq!(page(&app, &other, "/").await.0, 200);
}

/// First visits racing the password being turned on, on several threads:
/// whichever way each lands, no session but the enabler's new one
/// survives, and none is made afterwards. Supplementary to the forced
/// orders below.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn password_activation_races_automatic_session() {
    let app = start(Options::default()).await;
    let (a, _) = first_visit(&app).await;
    let done = AtomicBool::new(false);
    let enable = async {
        let r = set_password(&app, &a, PASSWORD, PASSWORD).await;
        done.store(true, Ordering::SeqCst);
        r
    };
    let racers = async {
        let mut cookies = Vec::new();
        let mut statuses = Vec::new();
        // Argon2 gives the window; one more round after it closes.
        let mut after = 0;
        for _ in 0..2000 {
            if done.load(Ordering::SeqCst) {
                after += 1;
                if after > 2 {
                    break;
                }
            }
            // A new minute each round, under the issuance bound.
            app.clock.advance(Duration::from_secs(61));
            let round = futures_util::future::join_all((0..8).map(|_| cookieless(&app, &[]))).await;
            for r in round {
                statuses.push(r.status().as_u16());
                if let Some(v) = r.headers().get("set-cookie") {
                    cookies.push(v.to_str().unwrap().to_owned());
                }
            }
        }
        (cookies, statuses)
    };
    let (r, (cookies, statuses)) = tokio::join!(enable, racers);
    assert_eq!(r.status(), 200);
    let kept = id_hash(&set_cookie(&r));
    assert!(
        statuses.iter().all(|s| *s == 200 || *s == 303),
        "{statuses:?}"
    );
    assert!(!cookies.is_empty(), "some visits came before the password");
    assert!(
        statuses.contains(&303),
        "some visits came after the password"
    );
    for c in &cookies {
        assert!(
            app.store.session(&id_hash(c)).unwrap().is_none(),
            "a first visit's session survived the password"
        );
    }
    assert!(app.store.session(&kept).unwrap().is_some());
    assert_eq!(page(&app, &a, "/").await.0, 200);
    let r = cookieless(&app, &[]).await;
    assert_eq!(r.status(), 303);
    assert!(r.headers().get("set-cookie").is_none());
}

/// Both orders of a first visit and the password being turned on, forced
/// at the points where they meet (review P124-C5).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn activation_and_first_visit_in_both_orders() {
    // The visit's session is made first, while the password is being
    // hashed: storing the password ends it.
    let (app, gates) = with_gates().await;
    let (a, _) = first_visit(&app).await;
    gates.close(Gates::ENABLE_BEFORE_STORE);
    let (r, early) = tokio::join!(set_password(&app, &a, PASSWORD, PASSWORD), async {
        gates.reached(Gates::ENABLE_BEFORE_STORE).await;
        let r = cookieless(&app, &[]).await;
        assert_eq!(r.status(), 200);
        let made = id_hash(&set_cookie(&r));
        assert!(app.store.session(&made).unwrap().is_some());
        gates.open(Gates::ENABLE_BEFORE_STORE);
        made
    });
    assert_eq!(r.status(), 200);
    assert!(app.store.session(&early).unwrap().is_none());

    // The visit finds no password, then the password is stored before its
    // session is made: none is made.
    let (app, gates) = with_gates().await;
    let (a, _) = first_visit(&app).await;
    gates.close(Gates::OPEN_SESSION_BEFORE_CREATE);
    let (late, ()) = tokio::join!(cookieless(&app, &[]), async {
        gates.reached(Gates::OPEN_SESSION_BEFORE_CREATE).await;
        assert_eq!(
            set_password(&app, &a, PASSWORD, PASSWORD).await.status(),
            200
        );
        gates.open(Gates::OPEN_SESSION_BEFORE_CREATE);
    });
    assert_eq!(late.status(), 303);
    assert_eq!(late.headers()["location"], "/login");
    assert!(late.headers().get("set-cookie").is_none());
}

/// A restart keeps sessions as long as the mode it finds is the one they
/// were made in: the server is stopped, the store closed and opened again,
/// and the start's realm choice (`AppState::with_auth`) runs again.
#[tokio::test]
async fn sessions_end_on_enable_reset_and_survive_restart_by_mode() {
    let app = start(Options::default()).await;
    let (a, ha) = first_visit(&app).await;
    let (b, hb) = first_visit(&app).await;
    // Unchanged mode: both survive.
    let app = restart(app.stop().await, Options::default()).await;
    for (c, h) in [(&a, &ha), (&b, &hb)] {
        let r = c.get(format!("{}/", app.base)).send().await.unwrap();
        assert_eq!(r.status(), 200);
        assert!(r.headers().get("set-cookie").is_none(), "reused");
        assert!(app.store.session(h).unwrap().is_some());
    }
    // A password turned on, then a restart: the enabler's session survives,
    // the other ended when the password was turned on.
    let ha = enable(&app, &a).await;
    let app = restart(app.stop().await, Options::default()).await;
    let r = a.get(format!("{}/", app.base)).send().await.unwrap();
    assert_eq!(r.status(), 200);
    assert!(app.store.session(&ha).unwrap().is_some());
    let r = b.get(format!("{}/", app.base)).send().await.unwrap();
    assert_eq!(r.status(), 303);
    assert_eq!(r.headers()["location"], "/login");
    // Turned off, then a restart: sessions are kept.
    assert_eq!(remove_password(&app, &a).await.0, 200);
    let app = restart(app.stop().await, Options::default()).await;
    let r = a.get(format!("{}/", app.base)).send().await.unwrap();
    assert_eq!(r.status(), 200);
    assert!(r.headers().get("set-cookie").is_none(), "reused");
    // `update-desk auth reset` on the stopped desk: none survive.
    let ha = enable(&app, &a).await;
    let dir = app.stop().await;
    ud_store::Store::open(&dir.path().join("state"))
        .unwrap()
        .reset_password()
        .unwrap();
    let app = restart(dir, Options::default()).await;
    assert!(app.store.session(&ha).unwrap().is_none());
    let r = a.get(format!("{}/", app.base)).send().await.unwrap();
    assert_eq!(r.status(), 200);
    let ha = id_hash(&set_cookie(&r));
    // Started behind a trusted proxy instead: every session ends.
    let dir = app.stop().await;
    let store = std::sync::Arc::new(ud_store::Store::open(&dir.path().join("state")).unwrap());
    assert!(store.session(&ha).unwrap().is_some());
    let public = ud_web::WebConfig {
        origin: "https://desk.example".into(),
        secure_cookies: true,
    };
    let proxy = ud_web::ProxyAuth::new(
        ud_web::ProxyAuthConfig {
            peers: Vec::new(),
            owner: "demo-owner",
            secret: zeroize::Zeroizing::new("synthetic-boundary-secret-0123456789abcdef".into()),
            secret_header: Some("X-Demo-Boundary"),
            identity_header: None,
            expected_origin: None,
        },
        &public,
        "127.0.0.1:7465".parse().unwrap(),
    )
    .unwrap();
    let clock = std::sync::Arc::new(ud_core::clock::TestClock::new(t0()));
    let _state = ud_web::AppState::new(store.clone(), clock, public, None)
        .with_auth(Some(proxy))
        .unwrap();
    assert!(store.session(&ha).unwrap().is_none());
}

/// Review P124-C3: a sign-in checked against a password that was turned
/// off, and another turned on, before its session is made signs nobody in;
/// likewise a re-authentication.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn password_check_counts_only_for_the_current_password() {
    let (app, gates) = with_gates().await;
    let owner = owner_client(&app).await;
    gates.close(Gates::PASSWORD_CHECKED);
    let c = client();
    let (r, ()) = tokio::join!(login(&app, &c, PASSWORD), async {
        gates.reached(Gates::PASSWORD_CHECKED).await;
        assert!(app.store.disable_password().unwrap());
        assert!(
            app.store
                .enable_password("$argon2id$synthetic-b", "other", "t", app.clock.now_utc())
                .unwrap()
        );
        gates.open(Gates::PASSWORD_CHECKED);
    });
    assert_eq!(r.status(), 401);
    assert!(r.headers().get("set-cookie").is_none());
    assert_eq!(page(&app, &c, "/").await.0, 303);
    drop(owner);

    // Re-authentication: the password turned off meanwhile.
    let (app, gates) = with_gates().await;
    let c = owner_client(&app).await;
    let token = csrf(&app, &c).await;
    app.clock.advance(Duration::from_secs(11 * 60));
    gates.close(Gates::PASSWORD_CHECKED);
    let ((s, _, _), ()) = tokio::join!(
        call(
            &app,
            &c,
            &token,
            reqwest::Method::POST,
            "/api/reauth",
            serde_json::json!({ "password": PASSWORD }),
        ),
        async {
            gates.reached(Gates::PASSWORD_CHECKED).await;
            assert!(app.store.disable_password().unwrap());
            gates.open(Gates::PASSWORD_CHECKED);
        }
    );
    assert_eq!(s, 401);
}

/// Review P124-C4: at a fixed time, cookieless requests stop getting
/// sessions at the minute's bound and at the live-session cap; nothing
/// existing is evicted.
#[tokio::test]
async fn automatic_sessions_bounded_and_existing_kept() {
    let app = start(Options::default()).await;
    let (first, h0) = first_visit(&app).await;
    let mut made = vec![h0];
    for _ in 1..NEW_SESSIONS_PER_MINUTE {
        let r = cookieless(&app, &[]).await;
        assert_eq!(r.status(), 200);
        made.push(id_hash(&set_cookie(&r)));
    }
    for _ in 0..5 {
        let r = cookieless(&app, &[]).await;
        assert_eq!(r.status(), 429);
        assert!(r.headers().get("set-cookie").is_none());
        assert_eq!(
            r.text().await.unwrap(),
            "Too many new sessions. Try again in a minute."
        );
    }
    for h in &made {
        assert!(app.store.session(h).unwrap().is_some());
    }
    assert_eq!(
        page(&app, &first, "/").await.0,
        200,
        "existing sessions work"
    );
    // The next minute issues again.
    app.clock.advance(Duration::from_secs(61));
    assert_eq!(cookieless(&app, &[]).await.status(), 200);
    // At the live-session cap, none is issued and none is evicted.
    for i in 0..MAX_LIVE_SESSIONS {
        app.store
            .create_session(&format!("live-{i}"), "t", app.clock.now_utc())
            .unwrap();
    }
    app.clock.advance(Duration::from_secs(61));
    let r = cookieless(&app, &[]).await;
    // A refusal of its own, saying what is full (review P129-C2).
    assert_eq!(r.status(), 503);
    assert!(r.headers().get("set-cookie").is_none());
    assert_eq!(
        r.text().await.unwrap(),
        "Too many sessions. Unused sessions expire after 12 hours of inactivity."
    );
    assert!(app.store.session("live-0").unwrap().is_some());
    assert!(app.store.session(&made[0]).unwrap().is_some());
    assert_eq!(page(&app, &first, "/").await.0, 200);
}

/// Review P124-C4, P129-C1: another site's request that is not a
/// top-level navigation gets no session, frames included; top-level
/// navigations and requests without Fetch Metadata (bookmarks, links from
/// a dashboard, tools) do.
#[tokio::test]
async fn cross_site_subresource_gets_no_session() {
    let app = start(Options::default()).await;
    let fetch = |site: &'static str, mode: &'static str, dest: Option<&'static str>| {
        let mut f = vec![("sec-fetch-site", site), ("sec-fetch-mode", mode)];
        f.extend(dest.map(|d| ("sec-fetch-dest", d)));
        f
    };
    let refused = [
        fetch("cross-site", "no-cors", Some("image")),
        fetch("same-site", "cors", Some("empty")),
        fetch("cross-site", "cors", Some("empty")),
        // Navigations that are not top-level, or do not say so.
        fetch("cross-site", "navigate", Some("iframe")),
        fetch("cross-site", "navigate", Some("frame")),
        fetch("same-site", "navigate", Some("iframe")),
        fetch("cross-site", "navigate", Some("embed")),
        fetch("cross-site", "navigate", Some("object")),
        fetch("cross-site", "navigate", None),
    ];
    // More than a minute's allowance: none of it is used up.
    for _ in 0..3 {
        for f in &refused {
            let r = cookieless(&app, f).await;
            assert_eq!(r.status(), 403, "{f:?}");
            assert!(r.headers().get("set-cookie").is_none(), "{f:?}");
        }
    }
    // Two `Sec-Fetch-Dest` values are not a top-level navigation either.
    let r = client()
        .get(format!("{}/", app.base))
        .header("sec-fetch-site", "cross-site")
        .header("sec-fetch-mode", "navigate")
        .header("sec-fetch-dest", "document")
        .header("sec-fetch-dest", "iframe")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    let issued = [
        fetch("cross-site", "navigate", Some("document")),
        fetch("same-site", "navigate", Some("document")),
        fetch("none", "navigate", Some("document")),
        fetch("same-origin", "cors", Some("empty")),
        Vec::new(),
    ];
    for f in &issued {
        let r = cookieless(&app, f).await;
        assert_eq!(r.status(), 200, "{f:?}");
        assert!(r.headers().get("set-cookie").is_some(), "{f:?}");
    }
    // The whole minute's allowance was still there.
    for _ in issued.len()..NEW_SESSIONS_PER_MINUTE as usize {
        let r = cookieless(&app, &fetch("cross-site", "navigate", Some("document"))).await;
        assert_eq!(r.status(), 200);
    }
    assert_eq!(cookieless(&app, &[]).await.status(), 429);
}

/// Review P129-C2: signing in with a password is not an automatic session:
/// neither the minute's allowance nor the live-session cap applies.
#[tokio::test]
async fn login_not_subject_to_automatic_session_bounds() {
    let app = start(Options::default()).await;
    let owner = open_client(&app).await;
    for _ in 1..NEW_SESSIONS_PER_MINUTE {
        assert_eq!(cookieless(&app, &[]).await.status(), 200);
    }
    assert_eq!(cookieless(&app, &[]).await.status(), 429);
    assert_eq!(
        set_password(&app, &owner, PASSWORD, PASSWORD)
            .await
            .status(),
        200
    );
    for i in 0..MAX_LIVE_SESSIONS {
        app.store
            .create_session(&format!("live-{i}"), "t", app.clock.now_utc())
            .unwrap();
    }
    let c = client();
    let r = login(&app, &c, PASSWORD).await;
    assert_eq!(r.status(), 303);
    assert!(r.headers().get("set-cookie").is_some());
    assert_eq!(page(&app, &c, "/").await.0, 200);
    assert_eq!(page(&app, &owner, "/").await.0, 200);
}

#[tokio::test]
async fn password_hashed_argon2id() {
    let app = start(Options::default()).await;
    owner_client(&app).await;
    let h = app.store.owner_password_hash().unwrap().unwrap();
    assert!(h.starts_with("$argon2id$"), "{h}");
    assert!(!h.contains(PASSWORD));
    // Nothing in the database file holds the password either.
    let db = std::fs::read(app.dir.path().join("state/desk.db")).unwrap();
    assert!(!db.windows(PASSWORD.len()).any(|w| w == PASSWORD.as_bytes()));
}

#[tokio::test]
async fn cookie_flags_strict_httponly() {
    let app = start(Options::default()).await;
    let r = client().get(format!("{}/", app.base)).send().await.unwrap();
    let c = set_cookie(&r);
    assert!(c.starts_with("ud_session="), "{c}");
    for flag in ["HttpOnly", "SameSite=Strict", "Path=/"] {
        assert!(c.contains(flag), "{flag} missing: {c}");
    }
    assert!(!c.contains("Domain="));
    // Over HTTPS: __Host- prefix and Secure.
    let app = start(Options {
        secure_cookies: true,
        ..Options::default()
    })
    .await;
    let r = client().get(format!("{}/", app.base)).send().await.unwrap();
    let c = set_cookie(&r);
    assert!(c.starts_with("__Host-ud_session="), "{c}");
    assert!(c.contains("Secure") && c.contains("HttpOnly") && c.contains("SameSite=Strict"));
}

#[tokio::test]
async fn login_logout_and_idle_timeout() {
    let app = start(Options::default()).await;
    owner_client(&app).await;
    let c = client();
    assert_eq!(page(&app, &c, "/").await.0, 303);
    assert_eq!(login(&app, &c, "wrong password").await.status(), 401);
    assert_eq!(login(&app, &c, PASSWORD).await.status(), 303);
    let (s, html) = page(&app, &c, "/").await;
    assert_eq!(s, 200);
    // Logout needs the CSRF token like any other change.
    let r = c
        .post(format!("{}/logout", app.base))
        .headers(same_origin(&app))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(format!("csrf={}", csrf_of(&html)))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 303);
    assert_eq!(page(&app, &c, "/").await.0, 303);
    // Idle for more than 12 hours: the session is gone.
    assert_eq!(login(&app, &c, PASSWORD).await.status(), 303);
    assert_eq!(page(&app, &c, "/").await.0, 200);
    app.clock.advance(Duration::from_secs(11 * 3600));
    assert_eq!(page(&app, &c, "/").await.0, 200, "activity keeps it alive");
    app.clock.advance(Duration::from_secs(12 * 3600 + 60));
    assert_eq!(page(&app, &c, "/").await.0, 303);
}

#[tokio::test]
async fn login_rate_limited() {
    let app = start(Options::default()).await;
    owner_client(&app).await;
    let c = client();
    for _ in 0..5 {
        assert_eq!(login(&app, &c, "wrong password").await.status(), 401);
    }
    // Locked: even the right password is refused without being checked.
    assert_eq!(login(&app, &c, PASSWORD).await.status(), 429);
    app.clock.advance(Duration::from_secs(2));
    assert_eq!(login(&app, &c, PASSWORD).await.status(), 303);
    // Success resets the counter.
    let c = client();
    assert_eq!(login(&app, &c, "wrong password").await.status(), 401);
    assert_eq!(login(&app, &c, PASSWORD).await.status(), 303);
}

/// DESIGN 14.8: any address, plain HTTP included; all interfaces need the
/// origin browsers use.
#[test]
fn lan_bind_allowed_on_plain_http() {
    let a = |s: &str| s.parse::<SocketAddr>().unwrap();
    for (bind, origin) in [
        ("192.0.2.10:7465", "http://192.0.2.10:7465"),
        ("[2001:db8::1]:7465", "http://[2001:db8::1]:7465"),
        ("127.0.0.1:7465", "http://127.0.0.1:7465"),
    ] {
        let c = public_config(a(bind), &Tls::None, None, None).unwrap();
        assert_eq!(c.origin, origin, "{bind}");
        assert!(!c.secure_cookies, "{bind}");
    }
    for bind in ["0.0.0.0:7465", "[::]:7465"] {
        assert!(
            matches!(
                public_config(a(bind), &Tls::None, None, None),
                Err(ServeError::Origin(_))
            ),
            "{bind}"
        );
        let c = public_config(a(bind), &Tls::None, None, Some("http://192.0.2.10:7465")).unwrap();
        assert_eq!(c.origin, "http://192.0.2.10:7465");
        assert!(!c.secure_cookies);
    }
    // Built-in TLS and trusted-proxy mode still work on any address.
    let tls = Tls::Files {
        cert: "/srv/update-desk/tls/cert.pem".into(),
        key: "/srv/update-desk/tls/key.pem".into(),
    };
    assert!(public_config(a("192.0.2.10:7465"), &tls, None, None).is_ok());
    let proxy = TrustedProxy::one("192.0.2.1".parse().unwrap());
    let c = public_config(
        a("192.0.2.10:7465"),
        &Tls::None,
        Some(&proxy),
        Some("https://desk.example"),
    )
    .unwrap();
    assert!(c.secure_cookies);
}

/// DESIGN 9.1 and 14.8: on plain HTTP the session cookie has no `Secure`
/// flag and no `__Host-` prefix, and keeps `HttpOnly` and `SameSite=Strict`.
#[tokio::test]
async fn cookie_has_no_secure_flag_on_plain_http() {
    let app = lan_app().await;
    let r = client().get(format!("{}/", app.base)).send().await.unwrap();
    assert_eq!(r.status(), 200);
    let c = set_cookie(&r);
    assert!(c.starts_with("ud_session="), "{c}");
    assert!(!c.contains("Secure"), "{c}");
    for flag in ["HttpOnly", "SameSite=Strict", "Path=/"] {
        assert!(c.contains(flag), "{flag} missing: {c}");
    }
}

/// The configured LAN origin still decides the `Origin` check.
#[tokio::test]
async fn cross_origin_post_still_refused_on_lan_bind() {
    let app = lan_app().await;
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/").await;
    let token = csrf_of(&html);
    let post = |origin: &str, site: &'static str| {
        c.post(format!("{}/api/checks/run", app.base))
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header("origin", origin)
            .header("sec-fetch-site", site)
            .header("x-ud-csrf", &token)
            .body("{}")
    };
    for (origin, site) in [
        ("http://evil.example", "cross-site"),
        // The address the test connects to is not the configured origin.
        (app.base.as_str(), "same-origin"),
        ("https://192.0.2.10:7465", "same-origin"),
        // The right origin, but Fetch Metadata says another site sent it.
        (app.origin.as_str(), "cross-site"),
        (app.origin.as_str(), "same-site"),
    ] {
        let r = post(origin, site).send().await.unwrap();
        assert_eq!(r.status(), 403, "{origin}");
    }
    let r = post(&app.origin, "same-origin").send().await.unwrap();
    assert_eq!(r.status(), 202);
}

// --- Astra M1-B finding 1: concurrent attempts cannot bypass the throttle ---

#[tokio::test]
async fn concurrent_wrong_logins_are_bounded() {
    let app = start(Options::default()).await;
    owner_client(&app).await;
    let statuses: Vec<u16> = futures_util::future::join_all((0..20).map(|_| async {
        login(&app, &client(), "wrong password")
            .await
            .status()
            .as_u16()
    }))
    .await;
    let verified = statuses.iter().filter(|s| **s == 401).count();
    let refused = statuses.iter().filter(|s| **s == 429).count();
    assert_eq!(verified + refused, 20, "{statuses:?}");
    assert!(
        verified <= 5,
        "{verified} passwords verified concurrently: {statuses:?}"
    );
}

// --- Astra M1-B finding 4: browser-facing HTTPS decides cookie security ---

#[test]
fn public_origin_decides_cookie_security() {
    use ud_web::public_config;
    let a = |s: &str| s.parse::<SocketAddr>().unwrap();
    let proxy = TrustedProxy::one("192.0.2.1".parse().unwrap());
    // Loopback without TLS: http origin, plain cookies.
    let c = public_config(a("127.0.0.1:7465"), &Tls::None, None, None).unwrap();
    assert_eq!(c.origin, "http://127.0.0.1:7465");
    assert!(!c.secure_cookies);
    // TLS terminated at a trusted proxy: the public https origin is required
    // and makes cookies Secure with the __Host- prefix.
    let c = public_config(
        a("192.0.2.10:7465"),
        &Tls::None,
        Some(&proxy),
        Some("https://desk.example"),
    )
    .unwrap();
    assert!(c.secure_cookies);
    assert_eq!(c.origin, "https://desk.example");
    for bad in [
        None,
        Some("http://desk.example"),
        Some("https://desk.example/path"),
        Some("desk.example"),
    ] {
        assert!(
            public_config(a("192.0.2.10:7465"), &Tls::None, Some(&proxy), bad).is_err(),
            "{bad:?}"
        );
    }
    // Built-in TLS: https.
    let tls = Tls::Files {
        cert: "/srv/update-desk/tls/cert.pem".into(),
        key: "/srv/update-desk/tls/key.pem".into(),
    };
    let c = public_config(a("127.0.0.1:7465"), &tls, None, None).unwrap();
    assert!(c.secure_cookies && c.origin.starts_with("https://"));
    // An https origin claimed over plain loopback http is refused.
    assert!(
        public_config(
            a("127.0.0.1:7465"),
            &Tls::None,
            None,
            Some("https://desk.example")
        )
        .is_err()
    );
}

// --- Astra M1-B2 R1: a cancelled request keeps its slot until the work ends ---

#[tokio::test]
async fn cancelled_login_keeps_the_slot_and_counts() {
    use tower::ServiceExt;
    let app = start(Options::default()).await;
    owner_client(&app).await;
    // Drive the router directly and drop the handler's future after 5 ms,
    // long before Argon2 finishes: a deterministic request cancellation.
    let req = axum::http::Request::post("/login")
        .header("origin", &app.base)
        // The desk's own name (audit A-M1), as a client sends it.
        .header("host", app.base.trim_start_matches("http://"))
        .header("sec-fetch-site", "same-origin")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(axum::body::Body::from("password=wrong+password"))
        .unwrap();
    let router = ud_web::owner_router(app.state.clone());
    let cancelled =
        tokio::time::timeout(std::time::Duration::from_millis(5), router.oneshot(req)).await;
    assert!(
        cancelled.is_err(),
        "the request finished before it could be cancelled"
    );
    // The verification is still running: the slot is still taken.
    assert_eq!(login(&app, &client(), PASSWORD).await.status(), 429);
    // When it finishes, the slot is free again and the failure was counted
    // (4 more failures lock the login).
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    for _ in 0..4 {
        assert_eq!(login(&app, &client(), "wrong password").await.status(), 401);
    }
    assert_eq!(
        login(&app, &client(), PASSWORD).await.status(),
        429,
        "the cancelled failure was not counted"
    );
}

// --- Astra M1-B2 R4: origins are validated and canonical ---

#[test]
fn public_origin_is_validated_and_canonical() {
    use ud_web::public_config;
    let a = |s: &str| s.parse::<SocketAddr>().unwrap();
    let proxy = TrustedProxy::one("192.0.2.1".parse().unwrap());
    let ok = |o: &str| {
        public_config(a("192.0.2.10:7465"), &Tls::None, Some(&proxy), Some(o)).map(|c| c.origin)
    };
    assert_eq!(
        ok("https://desk.example:443").unwrap(),
        "https://desk.example"
    );
    assert_eq!(ok("https://DESK.example").unwrap(), "https://desk.example");
    assert_eq!(
        ok("https://desk.example:8443/").unwrap(),
        "https://desk.example:8443"
    );
    assert_eq!(
        ok("https://[2001:db8::1]:8443").unwrap(),
        "https://[2001:db8::1]:8443"
    );
    for bad in [
        "https://:",
        "https://[]",
        "https://desk.example:99999",
        "https://user@desk.example",
        "https://desk.example/app",
        "https://desk.example?x=1",
        "https://desk.example#x",
        "ftp://desk.example",
    ] {
        assert!(ok(bad).is_err(), "{bad}");
    }
}

// --- Astra M1-B3: generated origins are canonical; TLS needs https ---------

#[test]
fn generated_origins_are_canonical_and_tls_needs_https() {
    use ud_web::public_config;
    let a = |s: &str| s.parse::<SocketAddr>().unwrap();
    let tls = Tls::Files {
        cert: "/srv/update-desk/tls/cert.pem".into(),
        key: "/srv/update-desk/tls/key.pem".into(),
    };
    assert_eq!(
        public_config(a("127.0.0.1:80"), &Tls::None, None, None)
            .unwrap()
            .origin,
        "http://127.0.0.1"
    );
    assert_eq!(
        public_config(a("127.0.0.1:443"), &tls, None, None)
            .unwrap()
            .origin,
        "https://127.0.0.1"
    );
    assert_eq!(
        public_config(a("[::1]:7465"), &Tls::None, None, None)
            .unwrap()
            .origin,
        "http://[::1]:7465"
    );
    // A direct TLS listener is never described by an http origin.
    assert!(public_config(a("0.0.0.0:443"), &tls, None, Some("http://desk.example")).is_err());
    assert!(
        public_config(a("0.0.0.0:443"), &tls, None, Some("https://desk.example"))
            .unwrap()
            .secure_cookies
    );
}
