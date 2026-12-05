//! `POST /api/settings/assistant/test` (DESIGN 6.7, 6.8; PLAN Task 18):
//! acknowledgement and revision checks, one test at a time, a test that
//! outlives the request that started it, and the result on the page. The
//! test's own behaviour against Pi is in `ud-assistant`'s
//! `tests/conntest.rs` and `tests/real_pi.rs`.

mod common;

use std::path::PathBuf;
use std::time::Duration;

use common::*;
use reqwest::Method;
use serde_json::{Value, json};
use ud_assistant::launch::LaunchPaths;
use ud_assistant::startup::StartupOptions;
use ud_web::AssistantLaunch;

const KEY: &str = "sk-test-0123456789abcdefWXYZ";

async fn owner(opts: Options) -> (App, reqwest::Client, String) {
    let app = start(opts).await;
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/settings").await;
    (app, c, csrf_of(&html))
}

/// Configures a compatible provider with a key: revision 1.
async fn configure(app: &App, c: &reqwest::Client, csrf: &str) {
    let (s, v, _) = call(
        app,
        c,
        csrf,
        Method::POST,
        "/api/settings/assistant/configure",
        json!({
            "expected_rev": 0,
            "provider": "openai-compatible",
            "model": "demo-model",
            "base_url": "https://llm.example/v1",
            "api_key": KEY,
        }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
}

async fn test(app: &App, c: &reqwest::Client, csrf: &str, body: Value) -> (u16, Value, String) {
    call(
        app,
        c,
        csrf,
        Method::POST,
        "/api/settings/assistant/test",
        body,
    )
    .await
}

/// A `pi` whose `--version` never answers: the test runs for the version
/// check's `secs` deadline, then fails to start.
fn slow_pi(app_dir: &std::path::Path) -> PathBuf {
    let bin = app_dir.join("slowbin");
    std::fs::create_dir_all(&bin).unwrap();
    let pi = bin.join("pi");
    std::fs::write(&pi, "#!/bin/sh\nexec sleep 30\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&pi, std::fs::Permissions::from_mode(0o755)).unwrap();
    pi
}

fn slow_launch(pi: PathBuf, version_timeout: Duration) -> AssistantLaunch {
    let mut l = AssistantLaunch::new(LaunchPaths {
        state_dir: "launch-state".into(),
        pi,
        node_dir: None,
        extension: PathBuf::new(),
    });
    l.startup = StartupOptions {
        version_timeout,
        ..StartupOptions::default()
    };
    l
}

#[tokio::test]
async fn test_requires_acknowledgement_and_current_revision() {
    let (app, c, csrf) = owner(Options::default()).await;
    let (s, v, _) = test(
        &app,
        &c,
        &csrf,
        json!({ "expected_rev": 0, "acknowledge_billable": true }),
    )
    .await;
    assert_eq!(
        (s, v["error"].as_str()),
        (422, Some("Nothing is configured yet"))
    );
    configure(&app, &c, &csrf).await;
    for body in [
        json!({ "expected_rev": 1 }),
        json!({ "expected_rev": 1, "acknowledge_billable": false }),
    ] {
        let (s, v, _) = test(&app, &c, &csrf, body).await;
        assert_eq!(
            (s, v["error"].as_str()),
            (422, Some("Confirm that this request may be billed"))
        );
    }
    let (s, v, _) = test(
        &app,
        &c,
        &csrf,
        json!({ "expected_rev": 0, "acknowledge_billable": true }),
    )
    .await;
    assert_eq!((s, v["current_rev"].as_i64()), (409, Some(1)));
    assert!(app.state.store().current_config().unwrap().is_some());
    // Without the CSRF token, nothing runs.
    let (s, _, _) = call(
        &app,
        &c,
        "wrong",
        Method::POST,
        "/api/settings/assistant/test",
        json!({ "expected_rev": 1, "acknowledge_billable": true }),
    )
    .await;
    assert_eq!(s, 403);
}

#[tokio::test]
async fn test_without_pi_reports_pi_missing() {
    let (app, c, csrf) = owner(Options::default()).await;
    configure(&app, &c, &csrf).await;
    let (s, v, text) = test(
        &app,
        &c,
        &csrf,
        json!({ "expected_rev": 1, "acknowledge_billable": true }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["ok"], false);
    assert_eq!(v["class"], "pi_missing");
    assert_eq!(v["rev"], 1);
    assert_eq!(v["current"], true);
    assert!(v.get("usage").is_none());
    assert!(!text.contains(KEY) && !text.contains("0123456789abcdef"));
    // The page shows it, with its class and time.
    let (_, html) = page(&app, &c, "/settings").await;
    assert!(html.contains("Test failed (pi_missing) at "), "{html}");
    assert!(html.contains("Send test request"));
    assert!(html.contains("This sends one short request to"));
    // Once the settings change, it is for an earlier configuration.
    let (s, _, _) = call(
        &app,
        &c,
        &csrf,
        Method::PUT,
        "/api/settings/assistant",
        json!({
            "expected_rev": 1,
            "provider": "openai-compatible",
            "model": "other-model",
            "base_url": "https://llm.example/v1",
        }),
    )
    .await;
    assert_eq!(s, 200);
    let (_, html) = page(&app, &c, "/settings").await;
    assert!(
        html.contains("For an earlier configuration: Test failed (pi_missing)"),
        "{html}"
    );
}

#[tokio::test]
async fn one_test_at_a_time_and_a_dropped_request_does_not_cancel_it() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let pi = slow_pi(dir.path());
    let (app, c, csrf) = owner(Options {
        assistant: Some(slow_launch(pi, Duration::from_secs(2))),
        ..Options::default()
    })
    .await;
    configure(&app, &c, &csrf).await;
    // The first request goes away while its test runs.
    let first = c
        .post(format!("{}/api/settings/assistant/test", app.base))
        .headers(same_origin(&app))
        .header("x-ud-csrf", &csrf)
        .header("content-type", "application/json")
        .body(json!({ "expected_rev": 1, "acknowledge_billable": true }).to_string())
        .timeout(Duration::from_millis(300))
        .send()
        .await;
    assert!(first.is_err(), "the client gave up");
    assert!(app.state.conntest_running());
    // A second test is refused while the first runs.
    let (s, v, _) = test(
        &app,
        &c,
        &csrf,
        json!({ "expected_rev": 1, "acknowledge_billable": true }),
    )
    .await;
    assert_eq!(
        (s, v["error"].as_str()),
        (409, Some("A connection test is already running"))
    );
    // The first test finishes on its own and tears down.
    for _ in 0..100 {
        if !app.state.conntest_running() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(!app.state.conntest_running());
    let launches = app.dir.path().join("launch-state/pi-launch");
    assert_eq!(std::fs::read_dir(&launches).unwrap().count(), 0);
    // Its result was kept, though no one received it.
    let (_, html) = page(&app, &c, "/settings").await;
    assert!(html.contains("Test failed (pi_start_failed)"), "{html}");
    // And the next test runs.
    let (s, v, _) = test(
        &app,
        &c,
        &csrf,
        json!({ "expected_rev": 1, "acknowledge_billable": true }),
    )
    .await;
    assert_eq!(
        (s, v["class"].as_str()),
        (200, Some("pi_start_failed")),
        "{v}"
    );
}

#[test]
fn pi_and_node_found_on_path() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let a = dir.path().join("a");
    let b = dir.path().join("b");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    let target = slow_pi(dir.path());
    std::os::unix::fs::symlink(&target, b.join("pi")).unwrap();
    std::fs::copy(&target, a.join("node")).unwrap();
    // A file named `pi` that is not executable is skipped.
    std::fs::write(a.join("pi"), "").unwrap();
    let path =
        std::env::join_paths(["relative", a.to_str().unwrap(), b.to_str().unwrap()]).unwrap();
    let l = AssistantLaunch::find(None, None, None, Some(&path), dir.path()).unwrap();
    assert_eq!(l.paths.pi, std::fs::canonicalize(&target).unwrap());
    assert_eq!(l.paths.node_dir.as_deref(), Some(a.as_path()));
    assert_eq!(l.paths.state_dir, dir.path());
    // Given paths win; a missing `pi` is said.
    let l = AssistantLaunch::find(
        Some(target.clone()),
        Some("/opt/node/bin".into()),
        None,
        None,
        dir.path(),
    )
    .unwrap();
    assert_eq!(
        l.paths.node_dir.as_deref(),
        Some(std::path::Path::new("/opt/node/bin"))
    );
    let empty = std::ffi::OsString::new();
    assert!(
        AssistantLaunch::find(None, None, None, Some(&empty), dir.path())
            .err()
            .unwrap()
            .contains("--pi")
    );
    // The extension: as given, resolved; none beside a test program.
    assert_eq!(l.paths.extension, std::path::PathBuf::new());
    let ext = dir.path().join("index.ts");
    std::fs::write(&ext, "").unwrap();
    let l = AssistantLaunch::find(
        Some(target.clone()),
        Some("/opt/node/bin".into()),
        Some(ext.clone()),
        None,
        dir.path(),
    )
    .unwrap();
    assert_eq!(l.paths.extension, std::fs::canonicalize(&ext).unwrap());
    assert!(
        AssistantLaunch::find(
            Some(target),
            Some("/opt/node/bin".into()),
            Some(dir.path().join("missing.ts")),
            None,
            dir.path(),
        )
        .is_err()
    );
}

/// A result whose revision stopped being current while the test ran is
/// returned, labelled, but not kept as the last result (DESIGN 6.4, 6.7).
#[tokio::test]
async fn stale_result_not_kept() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let pi = slow_pi(dir.path());
    let (app, c, csrf) = owner(Options {
        assistant: Some(slow_launch(pi, Duration::from_secs(1))),
        ..Options::default()
    })
    .await;
    configure(&app, &c, &csrf).await;
    let running = {
        let (app_base, c2, csrf2) = (app.base.clone(), c.clone(), csrf.clone());
        let headers = same_origin(&app);
        tokio::spawn(async move {
            let r = c2
                .post(format!("{app_base}/api/settings/assistant/test"))
                .headers(headers)
                .header("x-ud-csrf", csrf2)
                .header("content-type", "application/json")
                .body(json!({ "expected_rev": 1, "acknowledge_billable": true }).to_string())
                .send()
                .await
                .unwrap();
            r.json::<Value>().await.unwrap()
        })
    };
    while !app.state.conntest_running() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (s, _, _) = call(
        &app,
        &c,
        &csrf,
        Method::PUT,
        "/api/settings/assistant",
        json!({
            "expected_rev": 1,
            "provider": "openai-compatible",
            "model": "other-model",
            "base_url": "https://llm.example/v1",
        }),
    )
    .await;
    assert_eq!(s, 200);
    let v = running.await.unwrap();
    assert_eq!(
        (v["rev"].as_i64(), v["current"].as_bool()),
        (Some(1), Some(false)),
        "{v}"
    );
    let (_, html) = page(&app, &c, "/settings").await;
    assert!(!html.contains("Test failed"), "not kept");
}
