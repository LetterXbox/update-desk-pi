//! web: CSRF, Origin and Fetch-Metadata checks on mutating requests.

mod common;

use common::*;
use reqwest::header::CONTENT_TYPE;

async fn logged_in() -> (App, reqwest::Client, String) {
    let app = start(Options::default()).await;
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/").await;
    let token = csrf_of(&html);
    (app, c, token)
}

fn run_check(app: &App, c: &reqwest::Client) -> reqwest::RequestBuilder {
    c.post(format!("{}/api/checks/run", app.base))
        .header(CONTENT_TYPE, "application/json")
        .body("{}")
}

#[tokio::test]
async fn post_without_csrf_403() {
    let (app, c, token) = logged_in().await;
    let r = run_check(&app, &c)
        .headers(same_origin(&app))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    assert_eq!(r.text().await.unwrap(), "Request rejected");
    let r = run_check(&app, &c)
        .headers(same_origin(&app))
        .header("x-ud-csrf", "not-the-token")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    let r = run_check(&app, &c)
        .headers(same_origin(&app))
        .header("x-ud-csrf", &token)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 202);
}

#[tokio::test]
async fn foreign_origin_403() {
    let (app, c, token) = logged_in().await;
    for origin in [Some("https://attacker.example"), Some("null"), None] {
        let mut req = run_check(&app, &c)
            .header("x-ud-csrf", &token)
            .header("sec-fetch-site", "same-origin");
        if let Some(o) = origin {
            req = req.header("origin", o);
        }
        assert_eq!(req.send().await.unwrap().status(), 403, "{origin:?}");
    }
    // Login is protected by Origin too, although it has no session yet.
    let r = client()
        .post(format!("{}/login", app.base))
        .header("origin", "https://attacker.example")
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body("password=x")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
}

#[tokio::test]
async fn cross_site_fetch_metadata_403() {
    let (app, c, token) = logged_in().await;
    for site in ["cross-site", "same-site", "none"] {
        let r = run_check(&app, &c)
            .header("origin", &app.base)
            .header("sec-fetch-site", site)
            .header("x-ud-csrf", &token)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 403, "{site}");
    }
    // Absent (older clients) is allowed; Origin and token still apply.
    let r = run_check(&app, &c)
        .header("origin", &app.base)
        .header("x-ud-csrf", &token)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 202);
}

#[tokio::test]
async fn form_content_type_on_json_route_415() {
    let (app, c, token) = logged_in().await;
    for ct in [
        "application/x-www-form-urlencoded",
        "text/plain",
        "multipart/form-data; boundary=x",
    ] {
        let r = c
            .post(format!("{}/api/checks/run", app.base))
            .headers(same_origin(&app))
            .header("x-ud-csrf", &token)
            .header(CONTENT_TYPE, ct)
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 415, "{ct}");
    }
    // Turning a password on is a JSON route as well.
    let r = client()
        .post(format!("{}/api/auth/password", app.base))
        .headers(same_origin(&app))
        .header(CONTENT_TYPE, "text/plain")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 415);
}

#[tokio::test]
async fn pages_carry_security_headers() {
    let (app, c, _) = logged_in().await;
    let r = c.get(format!("{}/", app.base)).send().await.unwrap();
    let h = |n: &str| r.headers().get(n).map(|v| v.to_str().unwrap().to_owned());
    let csp = h("content-security-policy").unwrap();
    assert!(
        csp.contains("default-src 'none'") && csp.contains("frame-ancestors 'none'"),
        "{csp}"
    );
    assert!(!csp.contains("unsafe-inline"));
    assert_eq!(h("x-content-type-options").as_deref(), Some("nosniff"));
    // `no-referrer` would make browsers send `Origin: null` on form posts.
    assert_eq!(h("referrer-policy").as_deref(), Some("same-origin"));
    assert_eq!(h("cache-control").as_deref(), Some("no-store"));
}
