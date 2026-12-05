//! web: the owner's side of assistant-led discovery (DESIGN 7.8; PLAN Task
//! 20b Part 1): host settings, sessions, the log and consents.

mod common;

use common::*;
use reqwest::Method;
use serde_json::{Value, json};
use ud_core::clock::Clock;

/// `fake_pi` as Pi, answering every message.
fn fake_pi(dir: &std::path::Path) -> ud_web::AssistantLaunch {
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_fake_pi"), bin.join("pi")).unwrap();
    let reply = json!({ "role": "assistant", "content": [{ "type": "text", "text": "OK" }], "stopReason": "stop" });
    std::fs::write(
        bin.join("fake_pi.env"),
        format!("FAKE_PI_MESSAGE={reply}\n"),
    )
    .unwrap();
    ud_web::AssistantLaunch::new(ud_assistant::launch::LaunchPaths {
        state_dir: "launch-state".into(),
        pi: bin.join("pi"),
        node_dir: Some("/usr/bin".into()),
        extension: std::fs::canonicalize(
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../assistant/pi-extension/index.ts"),
        )
        .unwrap(),
    })
}

async fn owner() -> (App, reqwest::Client, String) {
    owner_with(Options::default()).await
}

async fn owner_with(opts: Options) -> (App, reqwest::Client, String) {
    let app = start(opts).await;
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/").await;
    (app, c, csrf_of(&html))
}

async fn api(
    app: &App,
    c: &reqwest::Client,
    csrf: &str,
    m: Method,
    path: &str,
    body: Value,
) -> (u16, Value) {
    let (s, v, _) = call(app, c, csrf, m, path, body).await;
    (s, v)
}

#[tokio::test]
async fn host_settings_need_recent_auth_and_resolve_local_roots() {
    let (app, c, csrf) = owner().await;
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        Method::GET,
        "/api/discovery/hosts/demo-local",
        json!({}),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(
        (v["enabled"].as_bool(), v["saved"].as_bool()),
        (Some(false), Some(false))
    );
    assert_eq!(v["roots"], json!(["/usr/local", "/opt"]));
    let root = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let link = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let via_link = link.path().join("root");
    std::os::unix::fs::symlink(root.path(), &via_link).unwrap();
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        Method::PUT,
        "/api/discovery/hosts/demo-local",
        json!({ "destination": shown_destination(&app, "demo-local"), "enabled": true, "roots": [via_link.to_str().unwrap()], "denylist": ["vault"] }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let stored = app.store.discovery_host("demo-local").unwrap().unwrap();
    assert_eq!(
        stored.roots,
        [std::fs::canonicalize(root.path())
            .unwrap()
            .to_str()
            .unwrap()],
        "stored resolved"
    );
    for bad in [
        json!(["relative"]),
        json!(["/a/../b"]),
        json!(["/does/not/exist/here"]),
    ] {
        let (s, _) = api(
            &app,
            &c,
            &csrf,
            Method::PUT,
            "/api/discovery/hosts/demo-local",
            json!({ "destination": shown_destination(&app, "demo-local"), "enabled": true, "roots": bad }),
        )
        .await;
        assert_eq!(s, 422, "{bad}");
    }
    let (s, _) = api(
        &app,
        &c,
        &csrf,
        Method::PUT,
        "/api/discovery/hosts/no-such-host",
        json!({ "destination": shown_destination(&app, "no-such-host"), "enabled": true, "roots": [] }),
    )
    .await;
    assert_eq!(s, 422);
    // Without recent authentication, nothing changes.
    app.clock.advance(std::time::Duration::from_secs(20 * 60));
    let (s, _) = api(
        &app,
        &c,
        &csrf,
        Method::PUT,
        "/api/discovery/hosts/demo-local",
        json!({ "destination": shown_destination(&app, "demo-local"), "enabled": false, "roots": [] }),
    )
    .await;
    assert_eq!(s, 403);
    assert!(
        app.store
            .discovery_host("demo-local")
            .unwrap()
            .unwrap()
            .enabled
    );
}

#[tokio::test]
async fn sessions_only_for_enabled_hosts_and_consent_only_for_asked_paths() {
    let (app, c, csrf) = owner().await;
    let (s, _) = api(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/discovery/sessions",
        json!({ "host_id": "demo-local", "destination": shown_destination(&app, "demo-local") }),
    )
    .await;
    assert_eq!(s, 422, "not enabled");
    let root = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let (s, _) = api(
        &app,
        &c,
        &csrf,
        Method::PUT,
        "/api/discovery/hosts/demo-local",
        json!({ "destination": shown_destination(&app, "demo-local"), "enabled": true, "roots": [root.path().to_str().unwrap()] }),
    )
    .await;
    assert_eq!(s, 200);
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/discovery/sessions",
        json!({ "host_id": "demo-local", "request": "find the plugin manager", "destination": shown_destination(&app, "demo-local") }),
    )
    .await;
    // The session is opened only in the assistant's launch.
    assert_eq!(s, 422, "{v}");
    assert_eq!(v["error"], "The assistant is not configured");
    assert!(
        app.store
            .discovery_sessions("demo-local", 20)
            .unwrap()
            .is_empty()
    );
    let id = app
        .store
        .start_discovery(
            "demo-local",
            Some("find the plugin manager"),
            "launch-x",
            ud_store::Budget::default(),
            app.clock.now_utc(),
        )
        .unwrap();
    let path = format!("/api/discovery/sessions/{id}");
    let (_, v) = api(&app, &c, &csrf, Method::GET, &path, json!({})).await;
    assert_eq!(v["request"], "find the plugin manager");
    assert_eq!(
        (v["operations_left"].as_i64(), v["ended"].as_bool()),
        (Some(200), Some(false))
    );
    // Consent only for a path the assistant asked for.
    let consents = format!("{path}/consents");
    let (s, _) = api(
        &app,
        &c,
        &csrf,
        Method::POST,
        &consents,
        json!({ "path": "/etc/hosts", "request": 1, "allow": true }),
    )
    .await;
    assert_eq!(s, 422);
    app.store
        .request_consent(id, "/opt/app/settings.yml", chrono::Utc::now())
        .unwrap();
    let request = app
        .store
        .pending_consent(id, "/opt/app/settings.yml")
        .unwrap()
        .unwrap();
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        Method::POST,
        &consents,
        json!({ "path": "/opt/app/settings.yml", "request": request, "allow": true }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(
        app.store
            .consent(id, "/opt/app/settings.yml")
            .unwrap()
            .as_deref(),
        Some("allowed")
    );
    let (_, v) = api(&app, &c, &csrf, Method::GET, &path, json!({})).await;
    assert_eq!(v["consents"][0]["state"], "allowed");
    // Ended: no more consents.
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        Method::POST,
        &format!("{path}/end"),
        json!({}),
    )
    .await;
    assert_eq!((s, v["ended"].as_bool()), (200, Some(true)));
    let (s, _) = api(
        &app,
        &c,
        &csrf,
        Method::POST,
        &consents,
        json!({ "path": "/opt/app/settings.yml", "request": request, "allow": false }),
    )
    .await;
    assert_eq!(s, 422);
    // Without an owner session, nothing.
    let r = client()
        .post(format!("{}/api/discovery/sessions", app.base))
        .headers(same_origin(&app))
        .header("content-type", "application/json")
        .body(json!({ "host_id": "demo-local" }).to_string())
        .send()
        .await
        .unwrap();
    assert!(matches!(r.status().as_u16(), 401 | 403));
}

/// A session the owner starts belongs to the assistant session running
/// then, and to no other launch (review P63-C5); the assistant is told
/// in the same conversation.
#[tokio::test]
async fn session_bound_to_the_running_assistant() {
    let pi_dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let (app, c, csrf) = owner_with(Options {
        assistant: Some(fake_pi(pi_dir.path())),
        ..Options::default()
    })
    .await;
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/settings/assistant/configure",
        json!({ "expected_rev": 0, "provider": "openai-compatible", "model": "m",
            "base_url": "https://llm.example/v1", "api_key": "sk-test-0123456789abcdefWXYZ" }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/assistant/message",
        json!({ "text": "hi" }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    for _ in 0..200 {
        let (_, t) = page(&app, &c, "/api/assistant/transcript").await;
        if serde_json::from_str::<Value>(&t).unwrap()["phase"] == "idle" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let root = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    api(
        &app,
        &c,
        &csrf,
        Method::PUT,
        "/api/discovery/hosts/demo-local",
        json!({ "destination": shown_destination(&app, "demo-local"), "enabled": true, "roots": [root.path().to_str().unwrap()] }),
    )
    .await;
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/discovery/sessions",
        json!({ "host_id": "demo-local", "destination": shown_destination(&app, "demo-local") }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let id = v["session_id"].as_i64().unwrap();
    let conversation = app.store.latest_conversation().unwrap().unwrap();
    assert_eq!(v["conversation"], conversation.id);
    assert_eq!(
        app.store.discovery_session(id).unwrap().unwrap().launch_id,
        Some(conversation.launch_id)
    );
    let told = app.store.transcript(conversation.id).unwrap();
    assert!(
        told.iter().any(|r| r.role == ud_store::Role::User
            && r.text.contains(&format!("discovery session {id}"))),
        "{:?}",
        told.iter().map(|r| &r.text).collect::<Vec<_>>()
    );
}

/// The owner lists a documentation URL for a session, such as a reported
/// redirect's target: canonical, recent authentication, active session
/// only (PLAN Task 20b Part 2).
#[tokio::test]
async fn owner_adds_documentation_resource() {
    let (app, c, csrf) = owner().await;
    let id = app
        .store
        .start_discovery(
            "demo-local",
            None,
            "launch-x",
            ud_store::Budget::default(),
            app.clock.now_utc(),
        )
        .unwrap();
    let path = format!("/api/discovery/sessions/{id}/resources");
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        Method::POST,
        &path,
        json!({ "url": "HTTPS://Docs.Example.org:443/v2/guide#top" }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["url"], "https://docs.example.org/v2/guide");
    let rid = v["resource_id"].as_i64().unwrap();
    for (bad, why) in [
        ("http://docs.example.org/", "Only https"),
        ("https://docs.example.org/?ref=1", "query"),
        ("https://github.com@evil.example/", "user name"),
        ("https://192.0.2.1/", "public domain"),
    ] {
        let (s, v) = api(&app, &c, &csrf, Method::POST, &path, json!({ "url": bad })).await;
        assert_eq!(s, 422, "{bad}");
        assert!(v["error"].as_str().unwrap().contains(why), "{bad}: {v}");
    }
    let (_, v) = api(
        &app,
        &c,
        &csrf,
        Method::GET,
        &format!("/api/discovery/sessions/{id}"),
        json!({}),
    )
    .await;
    assert_eq!(
        v["resources"],
        json!([{ "resource_id": rid, "url": "https://docs.example.org/v2/guide", "source": "owner" }])
    );
    // Not for an ended session.
    app.store.end_discovery(id, app.clock.now_utc()).unwrap();
    let (s, _) = api(
        &app,
        &c,
        &csrf,
        Method::POST,
        &path,
        json!({ "url": "https://docs.example.org/v3/" }),
    )
    .await;
    assert_eq!(s, 422);
    // Without recent authentication, nothing.
    let id = app
        .store
        .start_discovery(
            "demo-local",
            None,
            "launch-x",
            ud_store::Budget::default(),
            app.clock.now_utc(),
        )
        .unwrap();
    app.clock.advance(std::time::Duration::from_secs(20 * 60));
    let (s, _) = api(
        &app,
        &c,
        &csrf,
        Method::POST,
        &format!("/api/discovery/sessions/{id}/resources"),
        json!({ "url": "https://docs.example.org/x" }),
    )
    .await;
    assert_eq!(s, 403);
}

/// The Discovery panel lists a host's sessions, newest first, and the
/// Monitoring page carries the panel (PLAN Task 20b Part 3).
#[tokio::test]
async fn host_sessions_listed_newest_first() {
    let (app, c, csrf) = owner().await;
    let now = app.clock.now_utc();
    let first = app
        .store
        .start_discovery(
            "demo-local",
            None,
            "launch-x",
            ud_store::Budget::default(),
            now,
        )
        .unwrap();
    let second = app
        .store
        .start_discovery(
            "demo-local",
            Some("find the plugin manager"),
            "launch-x",
            ud_store::Budget::default(),
            now,
        )
        .unwrap();
    app.store.end_discovery(first, now).unwrap();
    app.store
        .start_discovery(
            "demo-remote",
            None,
            "launch-x",
            ud_store::Budget::default(),
            now,
        )
        .unwrap();
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        Method::GET,
        "/api/discovery/hosts/demo-local/sessions",
        json!({}),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let got: Vec<(i64, bool)> = v["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["session_id"].as_i64().unwrap(),
                s["ended"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(got, [(second, false), (first, true)]);
    assert_eq!(v["sessions"][0]["request"], "find the plugin manager");
    let (s, _) = api(
        &app,
        &c,
        &csrf,
        Method::GET,
        "/api/discovery/hosts/no-such-host/sessions",
        json!({}),
    )
    .await;
    assert_eq!(s, 422);
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(html.contains("id=\"discovery\"") && html.contains("<option value=\"demo-local\">"));
}

/// `demo-remote`'s card moved, saved straight to the store: to another SSH
/// address, or to the desk's own machine.
fn move_remote(store: &ud_store::Store, to_local: bool) {
    let (rev, cat) = store.current_catalog().unwrap().unwrap();
    let mut src = cat.to_sources();
    let mut t: toml::Table = toml::from_str(&src.hosts).unwrap();
    for h in t["host"].as_array_mut().unwrap() {
        let h = h.as_table_mut().unwrap();
        if h["id"].as_str() != Some("demo-remote") {
            continue;
        }
        if to_local {
            for k in ["user", "host", "port", "identity"] {
                h.remove(k);
            }
            h.insert("transport".into(), "local".into());
        } else {
            h.insert("host".into(), "demo-elsewhere.example".into());
        }
    }
    src.hosts = toml::to_string(&t).unwrap();
    let moved = ud_core::catalog::Catalog::from_sources(
        &src,
        &ud_core::templates::ProbeRegistry::builtin(),
    )
    .unwrap();
    store
        .save_catalog(&moved, ud_store::Actor::Owner, rev)
        .unwrap();
}

fn a_root() -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap()
}

/// Review P412 item 2: the discovery settings a page shows carry the host
/// card's settings digest, and a save sends it back. A page left open
/// while the host moves (SSH to SSH, SSH to local) saves nothing for the
/// new destination: not `enabled`, not the roots, not the denylist; the
/// settings read again save as usual. A save for an SSH host sends the
/// roots its enrolment holds: none here.
#[tokio::test]
async fn a_stale_discovery_page_writes_nothing_for_the_hosts_new_destination() {
    for to_local in [false, true] {
        let (app, c, csrf) = owner().await;
        let root = a_root();
        let r = std::fs::canonicalize(root.path())
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let path = "/api/discovery/hosts/demo-remote";
        let (s, v) = api(&app, &c, &csrf, Method::GET, path, json!({})).await;
        assert_eq!(s, 200, "{v}");
        let shown = v["destination"]
            .as_str()
            .expect("the shown destination")
            .to_owned();
        assert_eq!(shown, shown_destination(&app, "demo-remote"));
        let (s, v) = api(
            &app,
            &c,
            &csrf,
            Method::PUT,
            path,
            json!({ "destination": shown, "enabled": true, "roots": [], "denylist": ["a.key"] }),
        )
        .await;
        assert_eq!(s, 200, "{to_local}: {v}");
        move_remote(&app.store, to_local);
        let after_move = app.store.discovery_host("demo-remote").unwrap().unwrap();
        assert!(
            !after_move.enabled && after_move.roots.is_empty(),
            "{after_move:?}"
        );
        let (s, v) = api(
            &app,
            &c,
            &csrf,
            Method::PUT,
            path,
            json!({ "destination": shown, "enabled": true, "roots": [r], "denylist": ["b.key"] }),
        )
        .await;
        assert_eq!(s, 409, "{to_local}: {v}");
        assert!(
            v["error"]
                .as_str()
                .is_some_and(|e| e.contains("destination changed")),
            "{v}"
        );
        assert_eq!(
            app.store.discovery_host("demo-remote").unwrap().unwrap(),
            after_move,
            "{to_local}"
        );
        let (_, v) = api(&app, &c, &csrf, Method::GET, path, json!({})).await;
        let fresh = v["destination"].as_str().unwrap().to_owned();
        assert_ne!(fresh, shown);
        let roots = if to_local {
            vec![r.clone()]
        } else {
            Vec::new()
        };
        let (s, v) = api(
            &app,
            &c,
            &csrf,
            Method::PUT,
            path,
            json!({ "destination": fresh, "enabled": true, "roots": &roots, "denylist": ["b.key"] }),
        )
        .await;
        assert_eq!(s, 200, "{to_local}: {v}");
        let saved = app.store.discovery_host("demo-remote").unwrap().unwrap();
        assert_eq!(
            (saved.enabled, saved.roots, saved.denylist),
            (true, roots, vec!["b.key".to_owned()]),
            "{to_local}"
        );
    }
}

/// Review P412 item 2, at commit: a move that commits while a save from a
/// current page is under way (a second tab) leaves the settings as the
/// move left them; the save is refused.
#[tokio::test]
async fn a_move_while_discovery_settings_are_saved_writes_nothing() {
    for to_local in [false, true] {
        let (app, c, csrf) = owner().await;
        let path = "/api/discovery/hosts/demo-remote";
        let shown = shown_destination(&app, "demo-remote");
        let store = app.store.clone();
        app.store
            .set_destination_write_hook(Box::new(move || move_remote(&store, to_local)));
        let (s, v) = api(
            &app,
            &c,
            &csrf,
            Method::PUT,
            path,
            json!({ "destination": shown, "enabled": true, "roots": [], "denylist": ["b.key"] }),
        )
        .await;
        assert_eq!(s, 409, "{to_local}: {v}");
        assert_ne!(
            shown_destination(&app, "demo-remote"),
            shown,
            "the move committed"
        );
        assert_eq!(
            app.store.discovery_host("demo-remote").unwrap(),
            None,
            "{to_local}"
        );
    }
}

/// Review P416 item 3: Discover names the destination its page showed. A
/// page left open while the host moved, and discovery was turned on for
/// the new destination in another tab, starts no session there: the start
/// is refused visibly, and the host's session list stays empty.
#[tokio::test]
async fn a_stale_discovery_page_cannot_start_a_session_on_the_hosts_new_destination() {
    let (app, c, csrf) = owner().await;
    let path = "/api/discovery/hosts/demo-remote";
    let (_, v) = api(&app, &c, &csrf, Method::GET, path, json!({})).await;
    let shown = v["destination"]
        .as_str()
        .expect("the shown destination")
        .to_owned();
    move_remote(&app.store, false);
    app.store
        .set_discovery_host(&ud_store::DiscoveryHost {
            host_id: "demo-remote".into(),
            enabled: true,
            roots: vec!["/srv".into()],
            denylist: vec![],
        })
        .unwrap();
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/discovery/sessions",
        json!({ "host_id": "demo-remote", "request": "find the tool", "destination": shown }),
    )
    .await;
    assert_eq!(s, 409, "{v}");
    assert!(
        v["error"]
            .as_str()
            .is_some_and(|e| e.contains("destination changed")),
        "{v}"
    );
    let (_, v) = api(
        &app,
        &c,
        &csrf,
        Method::GET,
        "/api/discovery/hosts/demo-remote/sessions",
        json!({}),
    )
    .await;
    assert_eq!(v["sessions"], json!([]), "{v}");
}

/// Review P416 item 3, at commit: a move that commits while Discover is
/// opening its session (a second tab) leaves no session; the start is
/// refused.
#[tokio::test]
async fn a_move_while_discover_starts_opens_no_session() {
    let pi_dir = a_root();
    let (app, c, csrf) = owner_with(Options {
        assistant: Some(fake_pi(pi_dir.path())),
        ..Options::default()
    })
    .await;
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/settings/assistant/configure",
        json!({ "expected_rev": 0, "provider": "openai-compatible", "model": "m",
            "base_url": "https://llm.example/v1", "api_key": "sk-test-0123456789abcdefWXYZ" }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/assistant/message",
        json!({ "text": "hi" }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    for _ in 0..200 {
        let (_, t) = page(&app, &c, "/api/assistant/transcript").await;
        if serde_json::from_str::<Value>(&t).unwrap()["phase"] == "idle" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let path = "/api/discovery/hosts/demo-remote";
    let (_, v) = api(&app, &c, &csrf, Method::GET, path, json!({})).await;
    let shown = v["destination"]
        .as_str()
        .expect("the shown destination")
        .to_owned();
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        Method::PUT,
        path,
        json!({ "destination": shown, "enabled": true, "roots": [] }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let (_, v) = api(&app, &c, &csrf, Method::GET, path, json!({})).await;
    let shown = v["destination"].as_str().unwrap().to_owned();
    let store = app.store.clone();
    app.store.set_destination_write_hook(Box::new(move || {
        move_remote(&store, false);
        store
            .set_discovery_host(&ud_store::DiscoveryHost {
                host_id: "demo-remote".into(),
                enabled: true,
                roots: vec!["/srv".into()],
                denylist: vec![],
            })
            .unwrap();
    }));
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/discovery/sessions",
        json!({ "host_id": "demo-remote", "destination": shown }),
    )
    .await;
    assert_eq!(s, 409, "{v}");
    let (_, v) = api(
        &app,
        &c,
        &csrf,
        Method::GET,
        "/api/discovery/hosts/demo-remote/sessions",
        json!({}),
    )
    .await;
    assert_eq!(v["sessions"], json!([]), "{v}");
}

/// Review P422 finding 4: a session's consents and their pending request
/// ids are read from one snapshot, so a read the assistant asks for while
/// the session is being read is shown with its id or not at all.
#[tokio::test]
async fn a_requested_read_is_shown_with_its_id() {
    let (app, c, csrf) = owner().await;
    let id = app
        .store
        .start_discovery(
            "demo-local",
            None,
            "launch-x",
            ud_store::Budget::default(),
            app.clock.now_utc(),
        )
        .unwrap();
    let store = app.store.clone();
    let at = app.clock.now_utc();
    app.store.set_read_hook(
        "consents",
        Box::new(move || {
            store
                .request_consent(id, "/opt/app/settings.yml", at)
                .unwrap();
        }),
    );
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        Method::GET,
        &format!("/api/discovery/sessions/{id}"),
        json!({}),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let without: Vec<&Value> = v["consents"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["state"] == "requested" && c["request"].as_i64().is_none())
        .collect();
    assert!(without.is_empty(), "requested without an id: {v}");
}

/// Review P421 finding 4: an owner's answer names the pending request it
/// answers, by its id. One for a request no longer pending, answered or
/// used, or one naming none (a page loaded before), is refused and writes
/// nothing, so a stale **Allow one read** cannot renew a used grant.
#[tokio::test]
async fn an_answer_is_taken_only_for_the_request_it_names() {
    let (app, c, csrf) = owner().await;
    let id = app
        .store
        .start_discovery(
            "demo-local",
            None,
            "launch-x",
            ud_store::Budget::default(),
            app.clock.now_utc(),
        )
        .unwrap();
    let p = "/opt/app/settings.yml";
    let path = format!("/api/discovery/sessions/{id}");
    let consents = format!("{path}/consents");
    let pending = |v: &Value| v["consents"][0]["request"].as_i64();
    let mut wrong = Vec::new();
    app.store
        .request_consent(id, p, app.clock.now_utc())
        .unwrap();
    let (_, v) = api(&app, &c, &csrf, Method::GET, &path, json!({})).await;
    let first = pending(&v);
    if first.is_none() {
        wrong.push(format!("a pending request has no id: {v}"));
    }
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        Method::POST,
        &consents,
        json!({ "path": p, "request": first, "allow": true }),
    )
    .await;
    if s != 200 {
        wrong.push(format!("the answer to the pending request: {s} {v}"));
    }
    let (s, _) = api(
        &app,
        &c,
        &csrf,
        Method::POST,
        &consents,
        json!({ "path": p, "request": first, "allow": false }),
    )
    .await;
    if s != 422 || app.store.consent(id, p).unwrap().as_deref() != Some("allowed") {
        wrong.push(format!("an answered request answered again: {s}"));
    }
    app.store.take_consent(id, p, app.clock.now_utc()).unwrap();
    app.store
        .request_consent(id, p, app.clock.now_utc())
        .unwrap();
    for (what, body) in [
        (
            "the used request's id",
            json!({ "path": p, "request": first, "allow": true }),
        ),
        ("no id", json!({ "path": p, "allow": true })),
    ] {
        let (s, v) = api(&app, &c, &csrf, Method::POST, &consents, body).await;
        let state = app.store.consent(id, p).unwrap();
        if s != 422 || state.as_deref() != Some("requested") {
            wrong.push(format!("an answer naming {what}: {s} {v}, then {state:?}"));
        }
    }
    let (_, v) = api(&app, &c, &csrf, Method::GET, &path, json!({})).await;
    let second = pending(&v);
    if second.is_none() || second == first {
        wrong.push(format!("the new request's id {second:?} after {first:?}"));
    }
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        Method::POST,
        &consents,
        json!({ "path": p, "request": second, "allow": true }),
    )
    .await;
    if s != 200 || app.store.consent(id, p).unwrap().as_deref() != Some("allowed") {
        wrong.push(format!("the answer to the new request: {s} {v}"));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Review P421 findings 4 and 6 (browser): the discovery panel keeps
/// following a running session through a read that stalls and reads
/// answered with HTML, says it may be out of date and then that it is
/// not, with no uncaught error; and a session that ends on its own keeps
/// focus on the Open button the owner was on.
#[tokio::test]
async fn following_a_session_survives_stalled_and_unreadable_reads_and_keeps_focus() {
    let node = match std::env::var("UD_PLAYWRIGHT_NODE") {
        Ok(n) => n,
        Err(_) => {
            skip::or_fail(
                skip::BROWSER,
                "the browser test",
                "UD_PLAYWRIGHT_NODE does not name a Node runtime with Playwright",
            );
            return;
        }
    };
    let chromium = std::env::var("UD_CHROMIUM").unwrap_or_else(|_| "/usr/bin/chromium".into());
    let (app, _c, _) = owner().await;
    let id = app
        .store
        .start_discovery(
            "demo-local",
            None,
            "launch-x",
            ud_store::Budget::default(),
            chrono::Utc::now(),
        )
        .unwrap();
    let script =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser/disc_follow.mjs");
    let out = tokio::process::Command::new(node)
        .arg(script)
        .arg(&app.origin)
        .arg(chromium)
        .arg(PASSWORD)
        .arg("demo-local")
        .arg(id.to_string())
        .output()
        .await
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let r: Value = serde_json::from_slice(&out.stdout).unwrap();
    let f = &r["faults"];
    let mut wrong = Vec::new();
    if f["errors"] != json!([]) {
        wrong.push(format!("uncaught errors: {f}"));
    }
    if !(f["shown"] == true && f["readsAtStale"].as_i64() >= Some(4) && f["hidden"] == true) {
        wrong.push(format!("following through failed reads: {f}"));
    }
    let k = &r["focus"];
    if !(k["relisted"] == true && k["focused"] == format!("Open session {id}")) {
        wrong.push(format!("focus after the session ended: {k}"));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
