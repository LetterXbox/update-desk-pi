//! web: an API key never reaches the log (DESIGN 9.4; PLAN Task 14). In
//! its own test binary, like `logging.rs`: tracing caches callsite interest
//! process-wide.

mod common;

use std::sync::{Arc, Mutex};

use common::*;
use reqwest::Method;
use serde_json::json;

const KEY: &str = "sk-test-0123456789abcdefWXYZ";
const KEY2: &str = "sk-test-fedcba9876543210QRST";

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Capture {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test(flavor = "current_thread")]
async fn key_never_in_logs() {
    let cap = Capture::default();
    let c2 = cap.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || c2.clone())
        .finish();
    let _g = tracing::subscriber::set_default(subscriber);
    let app = start(Options::default()).await;
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/settings").await;
    let csrf = csrf_of(&html);
    let configure = json!({
        "expected_rev": 0,
        "provider": "openai-compatible",
        "model": "demo-model",
        "base_url": "https://llm.example/v1",
        "api_key": KEY,
    });
    let path = "/api/settings/assistant/configure";
    assert_eq!(
        call(&app, &c, &csrf, Method::POST, path, configure.clone())
            .await
            .0,
        200
    );
    // Refused with the key in the request: stale, malformed.
    assert_eq!(
        call(&app, &c, &csrf, Method::POST, path, configure).await.0,
        409
    );
    let key_path = "/api/settings/assistant/key";
    let bad = json!({ "expected_rev": 1, "api_key": format!("{KEY2} inner space") });
    assert_eq!(
        call(&app, &c, &csrf, Method::PUT, key_path, bad).await.0,
        422
    );
    let good = json!({ "expected_rev": 1, "api_key": KEY2 });
    assert_eq!(
        call(&app, &c, &csrf, Method::PUT, key_path, good).await.0,
        200
    );
    let del = json!({ "expected_rev": 2 });
    assert_eq!(
        call(&app, &c, &csrf, Method::DELETE, key_path, del).await.0,
        200
    );
    let logs = String::from_utf8(cap.0.lock().unwrap().clone()).unwrap();
    assert!(
        logs.contains("/api/settings/assistant"),
        "requests are logged: {logs}"
    );
    for secret in [KEY, KEY2, "0123456789abcdef", "fedcba9876543210"] {
        assert!(!logs.contains(secret), "key in logs");
    }
}

/// Review P31-C1: a refused body is not traced with what it carried.
#[tokio::test(flavor = "current_thread")]
async fn refused_key_request_not_logged() {
    let cap = Capture::default();
    let c2 = cap.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || c2.clone())
        .finish();
    let _g = tracing::subscriber::set_default(subscriber);
    let app = start(Options::default()).await;
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/settings").await;
    let csrf = csrf_of(&html);
    let key = "syntheticMalformedCredential42";
    let body = json!({ "expected_rev": key, "api_key": key });
    let path = "/api/settings/assistant/key";
    assert_eq!(call(&app, &c, &csrf, Method::PUT, path, body).await.0, 422);
    let logs = String::from_utf8(cap.0.lock().unwrap().clone()).unwrap();
    assert!(logs.contains(path), "requests are logged: {logs}");
    assert!(!logs.contains(key), "key in logs");
}

/// Review P32-C6: the log names the matched route, never the path as sent.
#[tokio::test(flavor = "current_thread")]
async fn log_names_routes_not_paths() {
    let cap = Capture::default();
    let c2 = cap.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || c2.clone())
        .finish();
    let _g = tracing::subscriber::set_default(subscriber);
    let app = start(Options::default()).await;
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/settings").await;
    let csrf = csrf_of(&html);
    let key = "syntheticPathCredential42";
    page(&app, &c, &format!("/nowhere/{key}")).await;
    call(
        &app,
        &c,
        &csrf,
        Method::POST,
        &format!("/api/holds/{key}/check"),
        json!({}),
    )
    .await;
    page(&app, &c, &format!("/batches/{key}")).await;
    let logs = String::from_utf8(cap.0.lock().unwrap().clone()).unwrap();
    assert!(logs.contains("/api/holds/{hold}/check"), "{logs}");
    assert!(logs.contains("/batches/{id}"), "{logs}");
    assert!(logs.contains("(not routed)"), "{logs}");
    assert!(!logs.contains(key), "path text in logs");
    // Review P33-C3: an extension method is logged by a fixed label.
    let method = "SYNTHETICUNKNOWNMETHODNNN42";
    let r = c
        .request(
            Method::from_bytes(method.as_bytes()).unwrap(),
            format!("{}/settings", app.base),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    let logs = String::from_utf8(cap.0.lock().unwrap().clone()).unwrap();
    assert!(logs.contains("OTHER"), "{logs}");
    assert!(!logs.contains(method), "method text in logs");
}
