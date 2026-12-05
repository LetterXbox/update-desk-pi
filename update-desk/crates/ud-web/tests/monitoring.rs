//! web/proc: Monitoring editors — hosts, enrollment, records, custom-command
//! trust and scope. SSH goes through a fake `ssh`; nothing connects.

mod common;

use std::time::Duration;

use common::*;
use serde_json::json;
use ud_core::catalog::Catalog;
use ud_core::clock::Clock;
use ud_core::evidence::Axis;

async fn owner(opts: Options) -> (App, reqwest::Client, String) {
    let app = start(opts).await;
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    let csrf = csrf_of(&html);
    (app, c, csrf)
}

fn ssh_opts() -> Options {
    Options {
        fake_ssh: true,
        ..Options::default()
    }
}

fn host_body(app: &App, user: &str, host: &str) -> serde_json::Value {
    json!({
        "expected_rev": catalog_rev(app),
        "id": "demo-new",
        "name": "Demo new",
        "transport": "ssh",
        "user": user,
        "host": host,
        "port": 22,
    })
}

#[tokio::test]
async fn add_edit_and_remove_host() {
    let (app, c, csrf) = owner(Options::default()).await;
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts",
        host_body(&app, "deploy", "demo-new.example"),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let (_, cat) = app.store.current_catalog().unwrap().unwrap();
    assert_eq!(
        cat.host("demo-new").unwrap().destination_display(),
        "deploy@demo-new.example:22"
    );
    // Removing a host that records still use is refused.
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/delete",
        json!({ "expected_rev": catalog_rev(&app) }),
    )
    .await;
    assert_eq!(s, 422, "{v}");
    let (s, _) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-new/delete",
        json!({ "expected_rev": catalog_rev(&app) }),
    )
    .await;
    assert_eq!(s, 200);
    assert!(
        app.store
            .current_catalog()
            .unwrap()
            .unwrap()
            .1
            .host("demo-new")
            .is_none()
    );
}

#[tokio::test]
async fn host_form_rejects_option_injection() {
    let (app, c, csrf) = owner(ssh_opts()).await;
    for (user, host) in [
        ("deploy", "-oProxyCommand=touch /tmp/x"),
        ("-oProxyCommand=x", "demo.example"),
        ("deploy", "demo.example -oProxyCommand=x"),
        ("deploy", "user@demo.example"),
        ("de ploy", "demo.example"),
    ] {
        let (s, v) = api(&app, &c, &csrf, "/api/hosts", host_body(&app, user, host)).await;
        assert_eq!(s, 422, "{user} {host}: {v}");
    }
    // An identity path that is not absolute is refused as well.
    let mut b = host_body(&app, "deploy", "demo.example");
    b["identity"] = json!("-i/etc/passwd");
    assert_eq!(api(&app, &c, &csrf, "/api/hosts", b).await.0, 422);
    assert!(ssh_calls(&app).is_empty(), "ssh was spawned");
}

async fn enroll(app: &App, c: &reqwest::Client, csrf: &str) -> (u16, serde_json::Value) {
    let (s, v) = api(app, c, csrf, "/api/hosts/demo-remote/enroll", json!({})).await;
    if s != 200 {
        return (s, v);
    }
    let token = v["token"].as_str().unwrap().to_owned();
    api(
        app,
        c,
        csrf,
        "/api/hosts/demo-remote/enroll/confirm",
        json!({ "token": token }),
    )
    .await
}

fn known_hosts(app: &App) -> String {
    std::fs::read_to_string(app.dir.path().join("state/ssh/known_hosts")).unwrap_or_default()
}

#[tokio::test]
async fn enroll_writes_known_hosts_only_after_confirm() {
    let (app, c, csrf) = owner(ssh_opts()).await;
    let (s, v) = api(&app, &c, &csrf, "/api/hosts/demo-remote/enroll", json!({})).await;
    assert_eq!(s, 200, "{v}");
    // The fingerprint is shown for comparison; nothing is trusted yet.
    let fp = v["fingerprint"].as_str().unwrap();
    assert!(fp.starts_with("SHA256:"), "{fp}");
    assert_eq!(v["key_type"], "ssh-ed25519");
    assert_eq!(known_hosts(&app), "");
    assert!(app.store.host_key("demo-remote").unwrap().is_none());
    // The fetch used accept-new against a temporary file, not the app's.
    let call = ssh_calls(&app).pop().unwrap();
    assert!(call.contains("StrictHostKeyChecking=accept-new"), "{call}");
    assert!(!call.contains("state/ssh/known_hosts"), "{call}");
    // A wrong token changes nothing.
    let (s, _) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/enroll/confirm",
        json!({ "token": "nope" }),
    )
    .await;
    assert_eq!(s, 422);
    assert_eq!(known_hosts(&app), "");
    let token = v["token"].as_str().unwrap().to_owned();
    let (s, v2) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/enroll/confirm",
        json!({ "token": token }),
    )
    .await;
    assert_eq!(s, 200, "{v2}");
    assert_eq!(
        known_hosts(&app).trim(),
        format!("demo-remote.example {KEY_A}")
    );
    assert_eq!(
        app.store
            .host_key("demo-remote")
            .unwrap()
            .unwrap()
            .fingerprint,
        fp
    );
    // The fixed identity probe ran through the now-trusted key.
    let id = app.store.host_identity("demo-remote").unwrap().unwrap();
    assert_eq!(
        (id.user_name.as_str(), id.uid, id.quoting_ok),
        ("deploy", 1001, true)
    );
    // Tokens are single use.
    let (s, _) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/enroll/confirm",
        json!({ "token": token }),
    )
    .await;
    assert_eq!(s, 422);
}

#[tokio::test]
async fn enroll_confirm_requires_recent_auth() {
    let (app, c, csrf) = owner(ssh_opts()).await;
    // Signed in at t0; fetch at t0+9 min; confirm at t0+11 min, when the
    // password entry is stale but the fetched key (10-minute life) is not.
    app.clock.advance(Duration::from_secs(9 * 60));
    let (_, v) = api(&app, &c, &csrf, "/api/hosts/demo-remote/enroll", json!({})).await;
    app.clock.advance(Duration::from_secs(2 * 60));
    let token = v["token"].as_str().unwrap().to_owned();
    let (s, _) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/enroll/confirm",
        json!({ "token": token }),
    )
    .await;
    assert_eq!(s, 403);
    assert_eq!(known_hosts(&app), "");
    let (s, _) = api(
        &app,
        &c,
        &csrf,
        "/api/reauth",
        json!({ "password": PASSWORD }),
    )
    .await;
    assert_eq!(s, 200);
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/enroll/confirm",
        json!({ "token": token }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
}

#[tokio::test]
async fn enrollment_fetch_expires_after_10_minutes() {
    let (app, c, csrf) = owner(ssh_opts()).await;
    let (_, v) = api(&app, &c, &csrf, "/api/hosts/demo-remote/enroll", json!({})).await;
    app.clock.advance(Duration::from_secs(11 * 60));
    assert_eq!(
        api(
            &app,
            &c,
            &csrf,
            "/api/reauth",
            json!({ "password": PASSWORD })
        )
        .await
        .0,
        200
    );
    let token = v["token"].as_str().unwrap().to_owned();
    let (s, _) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/enroll/confirm",
        json!({ "token": token }),
    )
    .await;
    assert_eq!(s, 422);
    assert_eq!(known_hosts(&app), "");
}

#[tokio::test]
async fn changed_host_key_blocks_until_reenrolled() {
    let (app, c, csrf) = owner(ssh_opts()).await;
    use_system_readers(&app);
    assert_eq!(enroll(&app, &c, &csrf).await.0, 200);
    let (s, _) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/identity",
        json!({}),
    )
    .await;
    assert_eq!(s, 200);
    // The server now presents a different key.
    std::fs::write(fake_home(&app).join("server_key"), KEY_B).unwrap();
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/identity",
        json!({}),
    )
    .await;
    assert_eq!(s, 502, "{v}");
    assert_eq!(v["error_class"], "host_key", "{v}");
    // A check marks the row access denied (host_key), not offline.
    let (_, html) = page(&app, &c, "/").await;
    let (s, _) = api(&app, &c, &csrf_of(&html), "/api/checks/run", json!({})).await;
    assert_eq!(s, 202);
    for _ in 0..100 {
        if app
            .store
            .last_check()
            .unwrap()
            .is_some_and(|c| c.finished_at.is_some())
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let tool = app
        .store
        .published("example-tool", Axis::Installed)
        .unwrap()
        .unwrap();
    assert_eq!(tool.obs.error_class.as_deref(), Some("host_key"));
    // The old key is still the only one trusted.
    assert!(known_hosts(&app).contains(KEY_A) && !known_hosts(&app).contains(KEY_B));
    // Re-enrolling replaces it.
    let (s, v) = enroll(&app, &c, &csrf).await;
    assert_eq!(s, 200, "{v}");
    assert!(known_hosts(&app).contains(KEY_B) && !known_hosts(&app).contains(KEY_A));
    assert_eq!(
        api(
            &app,
            &c,
            &csrf,
            "/api/hosts/demo-remote/identity",
            json!({})
        )
        .await
        .0,
        200
    );
}

#[tokio::test]
async fn quoting_probe_failure_refuses_host() {
    let (app, c, csrf) = owner(ssh_opts()).await;
    std::fs::write(fake_home(&app).join("mangle_quotes"), "").unwrap();
    let (s, v) = enroll(&app, &c, &csrf).await;
    assert_eq!(s, 422, "{v}");
    assert!(
        v["error"].as_str().unwrap().contains("quoted arguments"),
        "{v}"
    );
    // Not trusted: the key was removed again.
    assert!(!known_hosts(&app).contains(KEY_A));
    assert!(app.store.host_key("demo-remote").unwrap().is_none());
}

fn record_body(app: &App, installed: serde_json::Value) -> serde_json::Value {
    json!({
        "expected_rev": catalog_rev(app),
        "record": {
            "id": "demo-git",
            "name": "Git",
            "kind": "app",
            "host": "demo-local",
            "installed": installed,
            "upstream": {
                "adapter": "github_releases",
                "repo": "example/git",
                "scheme": "semver",
                "channel": "stable",
            },
        },
    })
}

#[tokio::test]
async fn record_editor_offers_only_builtin_templates() {
    let (app, c, csrf) = owner(Options::default()).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    let select = &html[html.find(r#"name="installed.template""#).unwrap()..];
    let select = &select[..select.find("</select>").unwrap()];
    for t in [
        "registry_version",
        "npm_global_version",
        "pip_version",
        "dpkg_version",
        "docker_image_digest",
        "http_json_version",
    ] {
        assert!(select.contains(&format!(r#"value="{t}""#)), "{t} missing");
    }
    assert!(!select.contains("custom_command"));
    // Built-in template: saved.
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/records",
        record_body(
            &app,
            json!({ "template": "registry_version", "program": "git" }),
        ),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert!(
        app.store
            .current_catalog()
            .unwrap()
            .unwrap()
            .1
            .record("demo-git")
            .is_some()
    );
    // Custom commands cannot come through the record editor …
    let custom = json!({
        "template": "custom_command",
        "argv": ["sh", "-c", "id"],
        "custom_command_trusted_by": "owner",
        "custom_command_trusted_at": "2026-10-22T10:00:00Z",
    });
    let (s, v) = api(&app, &c, &csrf, "/api/records", record_body(&app, custom)).await;
    assert_eq!(s, 422, "{v}");
    // … nor can raw argv ride along with a built-in template.
    let smuggled =
        json!({ "template": "registry_version", "program": "git", "argv": ["sh", "-c", "id"] });
    let (s, _) = api(&app, &c, &csrf, "/api/records", record_body(&app, smuggled)).await;
    assert_eq!(s, 422);
    // Unknown registry programs are refused.
    let (s, _) = api(
        &app,
        &c,
        &csrf,
        "/api/records",
        record_body(
            &app,
            json!({ "template": "registry_version", "program": "touch" }),
        ),
    )
    .await;
    assert_eq!(s, 422);
}

#[tokio::test]
async fn custom_command_requires_recent_auth_and_warning() {
    let (app, c, csrf) = owner(Options::default()).await;
    let body = |ack: bool| {
        json!({
            "expected_rev": catalog_rev(&app),
            "argv": ["/opt/demo-tool/bin/demo-tool", "--version"],
            "version_regex": r"^demo-tool (\S+)",
            "acknowledged": ack,
        })
    };
    // The warning names the account and host.
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(
        html.contains("runs with the full rights of"),
        "warning text missing"
    );
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/records/demo-node/custom-command",
        body(false),
    )
    .await;
    assert_eq!(s, 422, "{v}");
    app.clock.advance(Duration::from_secs(11 * 60));
    let (s, _) = api(
        &app,
        &c,
        &csrf,
        "/api/records/demo-node/custom-command",
        body(true),
    )
    .await;
    assert_eq!(s, 403);
    assert_eq!(
        api(
            &app,
            &c,
            &csrf,
            "/api/reauth",
            json!({ "password": "wrong password!" })
        )
        .await
        .0,
        401
    );
    assert_eq!(
        api(
            &app,
            &c,
            &csrf,
            "/api/reauth",
            json!({ "password": PASSWORD })
        )
        .await
        .0,
        200
    );
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/records/demo-node/custom-command",
        body(true),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let (_, cat) = app.store.current_catalog().unwrap().unwrap();
    let t = cat.record("demo-node").unwrap().installed.as_ref().unwrap();
    let ud_core::templates::Template::Custom(cc) = t else {
        panic!("{t:?}")
    };
    assert_eq!(cc.argv(), ["/opt/demo-tool/bin/demo-tool", "--version"]);
    assert_eq!(cc.trusted_at(), app.clock.now_utc());
}

#[tokio::test]
async fn custom_command_badged_everywhere() {
    let (app, c, csrf) = owner(Options::default()).await;
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/records/demo-node/custom-command",
        json!({ "expected_rev": catalog_rev(&app), "argv": ["demo-tool", "--version"], "acknowledged": true }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    for path in ["/", "/monitoring"] {
        let (_, html) = page(&app, &c, path).await;
        let i = html.find("Node.js runtime").unwrap();
        let row = &html[html[..i].rfind("<tr").unwrap()..i + html[i..].find("</tr>").unwrap()];
        assert!(row.contains(r#"class="badge-custom""#), "{path}: {row}");
    }
}

/// Review P409 observation 1 (P421 item 4d): while Enroll host key…
/// fetches the host's key the button says so and is disabled, and a fetch
/// that fails (a refused connection, a body that is not JSON, an error
/// answer) is said in an alert; the button is usable again after it.
#[tokio::test]
async fn enrolling_shows_its_wait_and_says_a_failed_fetch() {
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
    let (app, _c, _) = owner(ssh_opts()).await;
    let script =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser/enrol_wait.mjs");
    let out = tokio::process::Command::new(node)
        .arg(script)
        .arg(&app.origin)
        .arg(chromium)
        .arg(PASSWORD)
        .arg("demo-remote")
        .output()
        .await
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let r: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let cases = r.as_array().unwrap();
    assert_eq!(cases.len(), 3, "{r}");
    let mut failed = Vec::new();
    for k in cases {
        let alerts: Vec<&str> = k["dialogs"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|d| d["type"] == "alert")
            .filter_map(|d| d["message"].as_str())
            .collect();
        if !(k["pending"]["disabled"] == true && k["pending"]["text"] == "Fetching the host key…")
        {
            failed.push(format!("the wait is shown: {k}"));
        }
        if alerts.len() != 1 {
            failed.push(format!("one alert says the fetch failed: {k}"));
        }
        if k["fault"] == "refused" && !alerts.iter().any(|a| a.contains("did not answer")) {
            failed.push(format!("the error is the desk's: {k}"));
        }
        if !(k["after"]["disabled"] == false && k["after"]["text"] == k["before"]) {
            failed.push(format!("the button is usable again: {k}"));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// Review P421 finding 3: the password asked again before an action is
/// entered in a masked field of the page, which can be cancelled, never in
/// a native prompt that shows it and stops the page; cancelling sends
/// nothing, entering it sends the action again, and the field keeps no
/// value. No password prompt is left in the page's script. Enroll host
/// key… whose fetch, or whose password check (review P422 finding 3),
/// never answers is usable again, and says so.
#[tokio::test]
async fn the_password_is_asked_again_in_a_masked_field() {
    let script_text = include_str!("../static/app.js");
    assert!(
        !script_text.contains("prompt(\"Enter your password"),
        "a native password prompt is left"
    );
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
    let (app, _c, _) = owner(ssh_opts()).await;
    let script =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser/reauth_dialog.mjs");
    let out = tokio::process::Command::new(node)
        .arg(script)
        .arg(&app.origin)
        .arg(chromium)
        .arg(PASSWORD)
        .arg("demo-remote")
        .output()
        .await
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let r: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let cases = r.as_array().unwrap();
    assert_eq!(cases.len(), 5, "{r}");
    let mut failed = Vec::new();
    for k in cases {
        let prompts = k["dialogs"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|d| d["type"] == "prompt")
            .count();
        let usable = k["after"]["disabled"] == false && k["after"]["text"] == k["after"]["label"];
        let ok = match k["fault"].as_str() {
            Some("cancel") => {
                prompts == 0
                    && k["field"]["type"] == "password"
                    && k["field"]["focused"] == true
                    && k["field"]["ticking"] == true
                    && k["openAfter"] == 0
                    && k["leftValue"] == false
                    && k["reauths"] == 0
                    && k["fetches"] == 1
                    && usable
            }
            Some("enter") => {
                prompts == 0
                    && k["field"]["type"] == "password"
                    && k["openAfter"] == 0
                    && k["leftValue"] == false
                    && k["reauths"] == 1
                    && k["fetches"] == 2
            }
            Some("stall-reauth") => {
                prompts == 0
                    && k["reauths"] == 1
                    && k["fetches"] == 1
                    && usable
                    && k["dialogs"].as_array().unwrap().iter().any(|d| {
                        d["type"] == "alert"
                            && d["message"].as_str().is_some_and(|m| m.contains("in time"))
                    })
            }
            _ => {
                usable
                    && k["dialogs"].as_array().unwrap().iter().any(|d| {
                        d["type"] == "alert"
                            && d["message"].as_str().is_some_and(|m| m.contains("in time"))
                    })
            }
        };
        if !ok {
            failed.push(k.to_string());
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// Review P409 observation 4 (P421 item 4e): the discovery session's end
/// is told apart from the assistant's **End session** by its own label.
#[tokio::test]
async fn ending_discovery_is_not_labelled_as_ending_the_assistants_session() {
    let (app, c, _) = owner(Options::default()).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(
        html.contains(r#"<button type="button" id="disc-end">End discovery</button>"#),
        "{html}"
    );
}

#[tokio::test]
async fn save_scope_creates_revision() {
    let app = start(Options {
        catalog: false,
        ..Options::default()
    })
    .await;
    app.store
        .save_catalog(&examples(), ud_store::Actor::Owner, 0)
        .unwrap();
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(html.contains("proposed"), "draft switches are badged");
    let csrf = csrf_of(&html);
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/scope",
        json!({ "expected_rev": 0, "records": { "example-cli": true, "demo-node": false } }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let scope = app.store.scope().unwrap();
    assert!(!scope.draft);
    assert_eq!(scope.rev, 1);
    assert!(scope.in_scope("example-cli") && !scope.in_scope("demo-node"));
    // Records the form did not mention stay off.
    assert!(!scope.in_scope("example-tool"));
    // Unknown record IDs are refused.
    let (s, _) = api(
        &app,
        &c,
        &csrf,
        "/api/scope",
        json!({ "expected_rev": 1, "records": { "demo-missing": true } }),
    )
    .await;
    assert_eq!(s, 422);
}

#[tokio::test]
async fn scope_save_stale_rev_409() {
    let (app, c, csrf) = owner(Options::default()).await;
    let rev = app.store.scope().unwrap().rev;
    let body = json!({ "expected_rev": rev, "records": { "example-cli": true } });
    assert_eq!(
        api(&app, &c, &csrf, "/api/scope", body.clone()).await.0,
        200
    );
    // A second tab still holding the old revision.
    let (s, v) = api(&app, &c, &csrf, "/api/scope", body).await;
    assert_eq!(s, 409, "{v}");
    // Catalog edits use the same compare-and-set.
    let mut b = host_body(&app, "deploy", "demo-new.example");
    b["expected_rev"] = json!(catalog_rev(&app) - 1);
    assert_eq!(api(&app, &c, &csrf, "/api/hosts", b).await.0, 409);
}

// --- Astra M1-B findings 2, 5 and minor 3 ---------------------------------

#[tokio::test]
async fn custom_command_relocation_needs_retrust() {
    let (app, c, csrf) = owner(Options::default()).await;
    let trust = |rev| json!({ "expected_rev": rev, "argv": ["demo-tool", "--version"], "acknowledged": true });
    assert_eq!(
        api(
            &app,
            &c,
            &csrf,
            "/api/records/demo-node/custom-command",
            trust(catalog_rev(&app))
        )
        .await
        .0,
        200
    );
    // Long after the password was entered, an ordinary edit moves the record.
    app.clock.advance(Duration::from_secs(30 * 60));
    let (s, v) = api(&app, &c, &csrf, "/api/records", json!({
        "expected_rev": catalog_rev(&app),
        "record": { "id": "demo-node", "name": "Node.js runtime", "kind": "app", "host": "demo-remote" },
    })).await;
    assert_eq!(s, 200, "{v}");
    // The trust does not travel with it.
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(html.contains("trust needs renewal"), "{html}");
    let (_, home) = page(&app, &c, "/").await;
    let (s, _) = api(&app, &c, &csrf_of(&home), "/api/checks/run", json!({})).await;
    assert_eq!(s, 202);
    for _ in 0..100 {
        if app
            .store
            .last_check()
            .unwrap()
            .is_some_and(|c| c.finished_at.is_some())
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let o = app
        .store
        .published("demo-node", Axis::Installed)
        .unwrap()
        .unwrap();
    assert_eq!(o.obs.error_class.as_deref(), Some("custom_trust_stale"));
    // Re-trusting needs a fresh password entry again.
    assert_eq!(
        api(
            &app,
            &c,
            &csrf,
            "/api/records/demo-node/custom-command",
            trust(catalog_rev(&app))
        )
        .await
        .0,
        403
    );
    assert_eq!(
        api(
            &app,
            &c,
            &csrf,
            "/api/reauth",
            json!({ "password": PASSWORD })
        )
        .await
        .0,
        200
    );
    assert_eq!(
        api(
            &app,
            &c,
            &csrf,
            "/api/records/demo-node/custom-command",
            trust(catalog_rev(&app))
        )
        .await
        .0,
        200
    );
    let (_, cat) = app.store.current_catalog().unwrap().unwrap();
    let Some(ud_core::templates::Template::Custom(cc)) =
        &cat.record("demo-node").unwrap().installed
    else {
        panic!()
    };
    assert_eq!(
        cc.trusted_for(),
        cat.trust_context("demo-remote").as_deref()
    );
}

#[tokio::test]
async fn custom_command_warning_names_account_and_host() {
    let (app, c, _) = owner(Options::default()).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(
        html.contains("full rights of deploy on demo-remote.example"),
        "warning must name the SSH account and host"
    );
}

#[tokio::test]
async fn host_destination_change_removes_only_the_old_key() {
    let (app, c, csrf) = owner(ssh_opts()).await;
    // demo-twin is enrolled at the destination demo-remote will move to.
    let twin = json!({ "expected_rev": catalog_rev(&app), "id": "demo-twin", "name": "Twin", "transport": "ssh", "user": "deploy", "host": "demo-twin.example", "port": 22 });
    assert_eq!(api(&app, &c, &csrf, "/api/hosts", twin).await.0, 200);
    for (host, key, id) in [("demo-remote", KEY_A, "a"), ("demo-twin", KEY_B, "b")] {
        // PLAN Task 33 Batch 2: two machines, so two host keys and machine
        // ids (one machine enrolled twice is refused as a duplicate).
        std::fs::write(fake_home(&app).join("server_key"), key).unwrap();
        let probe = fake_home(&app).join("probe");
        std::fs::create_dir_all(&probe).unwrap();
        std::fs::write(probe.join("machine-id"), format!("{}\n", id.repeat(32))).unwrap();
        let (_, v) = api(
            &app,
            &c,
            &csrf,
            &format!("/api/hosts/{host}/enroll"),
            json!({}),
        )
        .await;
        let (s, v) = api(
            &app,
            &c,
            &csrf,
            &format!("/api/hosts/{host}/enroll/confirm"),
            json!({ "token": v["token"] }),
        )
        .await;
        assert_eq!(s, 200, "{host}: {v}");
    }
    assert!(
        known_hosts(&app).contains("demo-remote.example")
            && known_hosts(&app).contains("demo-twin.example")
    );
    // A pending enrollment for demo-remote is voided by the edit.
    let (_, pending) = api(&app, &c, &csrf, "/api/hosts/demo-remote/enroll", json!({})).await;
    let moved = json!({ "expected_rev": catalog_rev(&app), "id": "demo-remote", "name": "Demo remote", "transport": "ssh", "user": "deploy", "host": "demo-twin.example", "port": 22 });
    assert_eq!(api(&app, &c, &csrf, "/api/hosts", moved).await.0, 200);
    let kh = known_hosts(&app);
    assert!(
        !kh.contains("demo-remote.example"),
        "old destination kept: {kh}"
    );
    assert!(
        kh.contains("demo-twin.example"),
        "shared destination removed: {kh}"
    );
    assert!(app.store.host_key("demo-remote").unwrap().is_none());
    let (s, _) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/enroll/confirm",
        json!({ "token": pending["token"] }),
    )
    .await;
    assert_eq!(s, 422, "pending enrollment survived a host edit");
    // Removing demo-twin keeps the entry demo-remote now relies on.
    let (s, _) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-twin/delete",
        json!({ "expected_rev": catalog_rev(&app) }),
    )
    .await;
    assert_eq!(s, 200);
    assert!(known_hosts(&app).contains("demo-twin.example"));
}

// --- Astra M1-B2 R2/R3: enrollment against concurrent edits and sharing ----

fn edit_remote(app: &App, user: &str, host: &str) -> serde_json::Value {
    // As in the example catalog, identity included.
    json!({ "expected_rev": catalog_rev(app), "id": "demo-remote", "name": "Demo remote", "transport": "ssh", "user": user, "host": host, "port": 22, "identity": "/srv/update-desk/ssh/demo-remote_ed25519" })
}

#[tokio::test]
async fn host_edit_during_fetch_discards_the_fetch() {
    let (app, c, csrf) = owner(ssh_opts()).await;
    std::fs::write(fake_home(&app).join("slow_fetch"), "").unwrap();
    let fetch = {
        let (base, c, csrf) = (app.base.clone(), c.clone(), csrf.clone());
        tokio::spawn(async move {
            let r = c
                .post(format!("{base}/api/hosts/demo-remote/enroll"))
                .header("origin", &base)
                .header("sec-fetch-site", "same-origin")
                .header("x-ud-csrf", csrf)
                .header("content-type", "application/json")
                .body("{}")
                .send()
                .await
                .unwrap();
            (r.status().as_u16(), r.text().await.unwrap())
        })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    // The SSH account changes while the key is being fetched.
    assert_eq!(
        api(
            &app,
            &c,
            &csrf,
            "/api/hosts",
            edit_remote(&app, "other", "demo-remote.example")
        )
        .await
        .0,
        200
    );
    let (s, body) = fetch.await.unwrap();
    assert_eq!(s, 409, "{body}");
    assert!(app.state_pending_is_empty());
}

#[tokio::test]
async fn host_edit_during_confirmation_publishes_nothing() {
    let (app, c, csrf) = owner(ssh_opts()).await;
    let (_, v) = api(&app, &c, &csrf, "/api/hosts/demo-remote/enroll", json!({})).await;
    std::fs::write(fake_home(&app).join("slow_id"), "").unwrap();
    let confirm = {
        let (base, c, csrf, token) = (
            app.base.clone(),
            c.clone(),
            csrf.clone(),
            v["token"].as_str().unwrap().to_owned(),
        );
        tokio::spawn(async move {
            let r = c
                .post(format!("{base}/api/hosts/demo-remote/enroll/confirm"))
                .header("origin", &base)
                .header("sec-fetch-site", "same-origin")
                .header("x-ud-csrf", csrf)
                .header("content-type", "application/json")
                .body(json!({ "token": token }).to_string())
                .send()
                .await
                .unwrap();
            (r.status().as_u16(), r.text().await.unwrap())
        })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    // The destination changes while the identity probe runs.
    assert_eq!(
        api(
            &app,
            &c,
            &csrf,
            "/api/hosts",
            edit_remote(&app, "deploy", "demo-moved.example")
        )
        .await
        .0,
        200
    );
    let (s, body) = confirm.await.unwrap();
    assert_eq!(s, 409, "{body}");
    assert!(app.store.host_key("demo-remote").unwrap().is_none());
    assert!(app.store.host_identity("demo-remote").unwrap().is_none());
    assert_eq!(known_hosts(&app), "", "nothing was published");
}

#[tokio::test]
async fn failed_enrollment_keeps_a_shared_trusted_key() {
    let (app, c, csrf) = owner(ssh_opts()).await;
    assert_eq!(enroll(&app, &c, &csrf).await.0, 200);
    // A second host ID uses the same destination.
    let twin = json!({ "expected_rev": catalog_rev(&app), "id": "demo-twin", "name": "Twin", "transport": "ssh", "user": "deploy", "host": "demo-remote.example", "port": 22 });
    assert_eq!(api(&app, &c, &csrf, "/api/hosts", twin).await.0, 200);
    std::fs::write(fake_home(&app).join("mangle_quotes"), "").unwrap();
    let (_, v) = api(&app, &c, &csrf, "/api/hosts/demo-twin/enroll", json!({})).await;
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-twin/enroll/confirm",
        json!({ "token": v["token"] }),
    )
    .await;
    assert_eq!(s, 422, "{v}");
    assert!(
        known_hosts(&app).contains(&format!("demo-remote.example {KEY_A}")),
        "shared key removed"
    );
    assert!(app.store.host_key("demo-remote").unwrap().is_some());
    assert!(app.store.host_key("demo-twin").unwrap().is_none());
    // No candidate files are left behind.
    let leftovers: Vec<_> = std::fs::read_dir(app.dir.path().join("state/ssh"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n != "known_hosts")
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

// --- Astra M1-B3: generation boundary and candidate cleanup ----------------

#[tokio::test]
async fn edit_away_and_back_during_confirmation_publishes_nothing() {
    let (app, c, csrf) = owner(ssh_opts()).await;
    let (_, v) = api(&app, &c, &csrf, "/api/hosts/demo-remote/enroll", json!({})).await;
    std::fs::write(fake_home(&app).join("slow_id"), "").unwrap();
    let confirm = {
        let (base, c, csrf, token) = (
            app.base.clone(),
            c.clone(),
            csrf.clone(),
            v["token"].as_str().unwrap().to_owned(),
        );
        tokio::spawn(async move {
            let r = c
                .post(format!("{base}/api/hosts/demo-remote/enroll/confirm"))
                .header("origin", &base)
                .header("sec-fetch-site", "same-origin")
                .header("x-ud-csrf", csrf)
                .header("content-type", "application/json")
                .body(json!({ "token": token }).to_string())
                .send()
                .await
                .unwrap();
            (r.status().as_u16(), r.text().await.unwrap())
        })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    // Change the destination and restore it exactly.
    let original = app
        .store
        .current_catalog()
        .unwrap()
        .unwrap()
        .1
        .host("demo-remote")
        .cloned();
    assert_eq!(
        api(
            &app,
            &c,
            &csrf,
            "/api/hosts",
            edit_remote(&app, "deploy", "demo-moved.example")
        )
        .await
        .0,
        200
    );
    assert_eq!(
        api(
            &app,
            &c,
            &csrf,
            "/api/hosts",
            edit_remote(&app, "deploy", "demo-remote.example")
        )
        .await
        .0,
        200
    );
    let restored = app
        .store
        .current_catalog()
        .unwrap()
        .unwrap()
        .1
        .host("demo-remote")
        .cloned();
    assert_eq!(
        restored, original,
        "the restore must be exact for this test to mean anything"
    );
    let (s, body) = confirm.await.unwrap();
    assert_eq!(s, 409, "{body}");
    assert!(app.store.host_key("demo-remote").unwrap().is_none());
    assert_eq!(known_hosts(&app), "");
}

#[tokio::test]
async fn cancelled_confirmation_removes_its_candidate_file() {
    use sha2::{Digest, Sha256};
    use tower::ServiceExt;
    let (app, c, csrf) = owner(ssh_opts()).await;
    let (_, v) = api(&app, &c, &csrf, "/api/hosts/demo-remote/enroll", json!({})).await;
    std::fs::write(fake_home(&app).join("slow_id"), "").unwrap();
    // A second owner session to drive the router directly.
    let sid = "cafe".repeat(16);
    let id_hash: String = Sha256::digest(sid.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    app.store
        .create_session(&id_hash, "token-for-test", app.clock.now_utc())
        .unwrap();
    let req = axum::http::Request::post("/api/hosts/demo-remote/enroll/confirm")
        .header("origin", &app.base)
        // The desk's own name (audit A-M1), as a client sends it.
        .header("host", app.base.trim_start_matches("http://"))
        .header("sec-fetch-site", "same-origin")
        .header("cookie", format!("ud_session={sid}"))
        .header("x-ud-csrf", "token-for-test")
        .header("content-type", "application/json")
        .body(axum::body::Body::from(
            json!({ "token": v["token"] }).to_string(),
        ))
        .unwrap();
    let router = ud_web::owner_router(app.state.clone());
    let cancelled = tokio::time::timeout(Duration::from_millis(400), router.oneshot(req)).await;
    assert!(
        cancelled.is_err(),
        "confirmation finished before it could be cancelled"
    );
    let leftovers: Vec<_> = std::fs::read_dir(app.dir.path().join("state/ssh"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("candidate-"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

#[tokio::test]
async fn cancelled_fetch_removes_its_temporary_file() {
    use sha2::{Digest, Sha256};
    use tower::ServiceExt;
    let (app, _c, _csrf) = owner(ssh_opts()).await;
    std::fs::write(fake_home(&app).join("slow_after_fetch"), "").unwrap();
    let sid = "beef".repeat(16);
    let id_hash: String = Sha256::digest(sid.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    app.store
        .create_session(&id_hash, "token-for-test", app.clock.now_utc())
        .unwrap();
    let req = axum::http::Request::post("/api/hosts/demo-remote/enroll")
        .header("origin", &app.base)
        // The desk's own name (audit A-M1), as a client sends it.
        .header("host", app.base.trim_start_matches("http://"))
        .header("sec-fetch-site", "same-origin")
        .header("cookie", format!("ud_session={sid}"))
        .header("x-ud-csrf", "token-for-test")
        .header("content-type", "application/json")
        .body(axum::body::Body::from("{}"))
        .unwrap();
    let router = ud_web::owner_router(app.state.clone());
    let cancelled = tokio::time::timeout(Duration::from_millis(500), router.oneshot(req)).await;
    assert!(
        cancelled.is_err(),
        "fetch finished before it could be cancelled"
    );
    let leftovers: Vec<_> = std::fs::read_dir(app.dir.path().join("state/ssh"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("enroll-"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

// --- Task 20a: record cards (DESIGN 3.6) ---

fn seed_example_cli_evidence(app: &App) {
    use ud_core::evidence::{CheckOrigin, NewObservation, ObsState};
    let s = &app.store;
    let at = app.clock.now_utc() - chrono::Duration::minutes(9);
    let h = s
        .begin_check(ud_store::CheckScope::All, CheckOrigin::Owner, at)
        .unwrap();
    let mut i = NewObservation::new("example-cli", Axis::Installed, ObsState::MetadataOnly, at);
    i.parsed_version = Some("3.4.1".into());
    s.append_observation(&h, i, ud_core::evidence::ReadingSource::Desk)
        .unwrap();
    let mut u = NewObservation::new("example-cli", Axis::Upstream, ObsState::Fetched, at);
    u.releases = ["3.4.1", "3.5.0"]
        .iter()
        .map(|v| {
            let mut r = ud_core::version::Release::new(v);
            if *v == "3.5.0" {
                r.tags.push("latest".into());
            }
            r
        })
        .collect();
    s.append_observation(&h, u, ud_core::evidence::ReadingSource::Desk)
        .unwrap();
    s.finish_check(&h, at).unwrap();
}

/// The record's editable fields as the editor's Edit button loads them.
fn editable(app: &App, id: &str) -> serde_json::Map<String, serde_json::Value> {
    let (_, cat) = app.store.current_catalog().unwrap().unwrap();
    let t: toml::Table = cat.record(id).unwrap().to_toml().parse().unwrap();
    let mut m = serde_json::to_value(&t)
        .unwrap()
        .as_object()
        .unwrap()
        .clone();
    m.retain(|k, _| !["provenance", "notes", "update_plan"].contains(&k.as_str()));
    m
}

#[tokio::test]
async fn descriptive_edit_keeps_probe_revs_evidence_and_plan_behaviour() {
    let (app, c, csrf) = owner(Options::default()).await;
    seed_example_cli_evidence(&app);
    let (rev0, cat0) = app.store.current_catalog().unwrap().unwrap();
    let axes = [Axis::Installed, Axis::Upstream, Axis::Notes];
    let probe_revs = |app: &App| axes.map(|a| app.store.probe_rev("example-cli", a).unwrap());
    let before = probe_revs(&app);
    assert!(before.iter().all(Option::is_some));
    let published = |app: &App| {
        [Axis::Installed, Axis::Upstream].map(|a| {
            app.store
                .published("example-cli", a)
                .unwrap()
                .map(|o| o.seq)
        })
    };
    let pub_before = published(&app);
    assert!(pub_before.iter().all(Option::is_some));

    let mut rec = editable(&app, "example-cli");
    rec["about"]["summary"] = json!("Edited summary.");
    rec["upstream"]["expect"]["example_version"] = json!("3.9.0");
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/records",
        json!({ "expected_rev": rev0, "record": rec }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let (rev1, cat1) = app.store.current_catalog().unwrap().unwrap();
    assert!(rev1 > rev0, "a descriptive edit is a new revision");
    assert_eq!(probe_revs(&app), before, "probe revisions unchanged");
    assert_eq!(published(&app), pub_before, "published evidence unchanged");
    let (r0, r1) = (
        cat0.record("example-cli").unwrap(),
        cat1.record("example-cli").unwrap(),
    );
    assert_eq!(
        r1.about.as_ref().unwrap().summary.as_deref(),
        Some("Edited summary.")
    );
    // Everything the check and a plan read is identical.
    assert_eq!(r0.installed, r1.installed);
    assert_eq!(r0.update_plan, r1.update_plan);
    assert_eq!(r0.notes, r1.notes);
    let (u0, u1) = (r0.upstream.as_ref().unwrap(), r1.upstream.as_ref().unwrap());
    assert_eq!(
        (&u0.adapter, u0.scheme, &u0.channel, &u0.constraint),
        (&u1.adapter, u1.scheme, &u1.channel, &u1.constraint)
    );
    assert_ne!(u0.expect, u1.expect);
    // The inventory row reads the same.
    let (_, html) = page(&app, &c, "/").await;
    assert!(html.contains("3.4.1") && html.contains("3.5.0"), "{html}");
}

#[tokio::test]
async fn owner_edit_makes_provenance_owner() {
    use ud_core::card::Source;
    let (app, c, csrf) = owner(Options::default()).await;
    // Trusting a custom command makes `installed` the owner's.
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/records/demo-node/custom-command",
        json!({ "expected_rev": catalog_rev(&app), "argv": ["demo-tool", "--version"], "acknowledged": true }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let (_, cat) = app.store.current_catalog().unwrap().unwrap();
    assert_eq!(
        cat.record("demo-node").unwrap().provenance["installed"].source,
        Source::Owner
    );
    app.clock.advance(Duration::from_secs(3600));
    let now = app.clock.now_utc();
    let mut rec = editable(&app, "example-cli");
    rec["about"]["vendor"] = json!("Example Org Ltd");
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/records",
        json!({ "expected_rev": catalog_rev(&app), "record": rec }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let (_, cat) = app.store.current_catalog().unwrap().unwrap();
    let p = &cat.record("example-cli").unwrap().provenance;
    // The edited section is now the owner's, from now …
    assert_eq!(p["about"].source, Source::Owner);
    assert_eq!(p["about"].at.timestamp(), now.timestamp());
    assert!(p["about"].evidence.is_empty());
    // … sections resubmitted unchanged keep theirs.
    assert_eq!(p["installed"].source, Source::Assistant);
    assert_eq!(p["upstream"].at.to_rfc3339(), "2026-10-25T10:05:00+00:00");
    // Removing a section removes its provenance.
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/records",
        json!({ "expected_rev": catalog_rev(&app), "record": { "id": "example-cli", "about": null } }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let (_, cat) = app.store.current_catalog().unwrap().unwrap();
    let r = cat.record("example-cli").unwrap();
    assert!(r.about.is_none() && !r.provenance.contains_key("about"));
    // Provenance never comes from the request.
    for forged in [
        json!({ "id": "example-cli", "provenance": { "installed": { "source": "owner", "at": "2026-10-26T00:00:00Z" } } }),
        json!({ "id": "example-cli", "about": { "summary": "x" }, "provenance": {} }),
    ] {
        let (s, _) = api(
            &app,
            &c,
            &csrf,
            "/api/records",
            json!({ "expected_rev": catalog_rev(&app), "record": forged }),
        )
        .await;
        assert_eq!(s, 422);
    }
}

#[tokio::test]
async fn record_card_shows_sections_provenance_and_observations() {
    let (app, c, _) = owner(Options::default()).await;
    seed_example_cli_evidence(&app);
    let (_, html) = page(&app, &c, "/monitoring").await;
    let at = html.find("<div class=\"cap\">example-cli</div>").unwrap();
    let row = &html[html[..at].rfind("<tr>").unwrap()..];
    let row = &row[..row.find("</tr>").unwrap()];
    for want in [
        "Record card",
        "Example Org",
        "https://example.invalid/cli/docs/upgrade",
        "npm abbreviated package document",
        "example version 3.5.0",
        "Assistant-written",
        "3.4.1 · ",
        "3.5.0 · ",
        "based on 1 evidence item",
        "data-edit-record=",
    ] {
        assert!(row.contains(want), "{want} missing: {row}");
    }
    // Links are https only and open without a referrer.
    assert!(row.contains(r#"rel="noopener noreferrer""#));
    // The editor payload carries no provenance.
    let attr = &row[row.find("data-edit-record=\"").unwrap() + 18..];
    let attr = &attr[..attr.find('"').unwrap()];
    assert!(!attr.contains("provenance"), "{attr}");
    // A record without a card says so.
    assert!(html.contains("No description yet."));
}

// --- Task 20a part 2: proposed commands, trust and pair attestation ---

/// Stores an assistant suggestion for `host` with a full custom pair, as
/// `ud_record_suggest` would. Returns its id.
fn suggest_pair(app: &App, host: &str) -> i64 {
    let (_, cat) = app.store.current_catalog().unwrap().unwrap();
    let ctx = cat.trust_context(host).unwrap();
    let rid = format!("{host}-cli-plugins");
    let input: ud_core::suggestion::SuggestInput = serde_json::from_value(json!({
        "host": host,
        "name": "CLI plugins",
        "upstream": { "adapter": "npm_registry", "package": "@example/cli-plugin", "scheme": "semver", "channel": "latest" },
        "about": { "summary": "Plugins of the Example CLI." },
        "proposed": [
            { "id": "read", "argv": ["example-cli", "plugins", "version", "cli-plugin"], "purpose": "installed_version",
              "parser": { "kind": "version_regex", "pattern": "^cli-plugin (\\S+)$" } },
            { "id": "upd", "argv": ["example-cli", "plugins", "update", "cli-plugin"], "purpose": "update_step",
              "parser": { "kind": "first_line" },
              "effect": { "records": [rid], "resources": ["example-cli:plugins"] },
              "source": { "channel": "stable", "repository": "https://plugins.example.invalid/index", "config_files": ["/etc/example-cli/plugins.conf"] } },
            { "id": "cand", "argv": ["example-cli", "plugins", "outdated", "cli-plugin"], "purpose": "candidate",
              "parser": { "kind": "version_regex", "pattern": "^cli-plugin \\S+ (\\S+)$" }, "step": "upd" },
            { "id": "list", "argv": ["example-cli", "plugins", "list"], "purpose": "collateral_listing",
              "parser": { "kind": "listing", "line_regex": "^(?P<name>\\S+) (?P<version>\\S+)$", "end_marker": "-- end of list --" },
              "step": "upd", "scope": "example-cli plugins" }
        ]
    }))
    .unwrap();
    let s = input
        .into_suggestion(&ctx, &ud_core::templates::ProbeRegistry::builtin())
        .unwrap();
    assert_eq!(
        app.store
            .add_suggestions(&[s], app.clock.now_utc())
            .unwrap(),
        1
    );
    app.store
        .unsaved_suggestions()
        .unwrap()
        .into_iter()
        .find(|s| s.suggestion.record_id == rid)
        .unwrap()
        .id
}

async fn trust_cmd(
    app: &App,
    c: &reqwest::Client,
    csrf: &str,
    id: i64,
    cid: &str,
) -> (u16, serde_json::Value) {
    api(
        app,
        c,
        csrf,
        &format!("/api/suggestions/{id}/commands/{cid}/trust"),
        json!({ "acknowledged": true }),
    )
    .await
}

async fn accept(app: &App, c: &reqwest::Client, csrf: &str, id: i64) -> (u16, serde_json::Value) {
    api(
        app,
        c,
        csrf,
        &format!("/api/suggestions/{id}/accept"),
        json!({ "expected_rev": catalog_rev(app) }),
    )
    .await
}

#[tokio::test]
async fn suggestion_with_untrusted_proposed_command_cannot_be_accepted() {
    let (app, c, csrf) = owner(Options::default()).await;
    let id = suggest_pair(&app, "demo-local");
    // Shown verbatim, badged, each with its own Trust button.
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(html.contains("Proposed by assistant"));
    let code = &html[html.find("<code>[").expect("argv shown")..];
    let code = &code[..code.find("</code>").unwrap()];
    assert!(
        html.contains("<code>[&#34;example-cli&#34;, &#34;plugins&#34;, &#34;update&#34;, &#34;cli-plugin&#34;]</code>"),
        "argv not verbatim: {code}"
    );
    assert_eq!(
        html.matches(&format!("/api/suggestions/{id}/commands/"))
            .count(),
        4
    );
    let rev = catalog_rev(&app);
    let (s, v) = accept(&app, &c, &csrf, id).await;
    assert_eq!(s, 422, "{v}");
    assert!(v.to_string().contains("Trust the proposed command"), "{v}");
    // Three of four trusted is still not enough.
    for cid in ["read", "upd", "cand"] {
        assert_eq!(trust_cmd(&app, &c, &csrf, id, cid).await.0, 200);
    }
    let (s, v) = accept(&app, &c, &csrf, id).await;
    assert_eq!(s, 422);
    assert!(v.to_string().contains("\\\"list\\\""), "{v}");
    assert_eq!(catalog_rev(&app), rev, "nothing was saved");
    assert_eq!(trust_cmd(&app, &c, &csrf, id, "list").await.0, 200);
    let (s, v) = accept(&app, &c, &csrf, id).await;
    assert_eq!(s, 200, "{v}");
    let (_, cat) = app.store.current_catalog().unwrap().unwrap();
    let r = cat.record("demo-local-cli-plugins").unwrap();
    assert!(r.installed.as_ref().unwrap().is_custom());
    let step = &r.update_plan.as_ref().unwrap().custom_steps[0];
    let ctx = cat.trust_context("demo-local").unwrap();
    assert_eq!(step.status(&ctx), ud_core::pair::PairStatus::Unattested);
    assert_eq!(step.command.trusted_for(), Some(ctx.as_str()));
    assert_eq!(
        r.provenance["update_plan"].source,
        ud_core::card::Source::Assistant
    );
    // The trust moved into the catalog; nothing is left behind.
    assert!(app.store.proposed_trust(id).unwrap().is_empty());
}

#[tokio::test]
async fn proposed_command_trusted_individually_with_recent_auth() {
    let (app, c, csrf) = owner(Options::default()).await;
    let id = suggest_pair(&app, "demo-local");
    // The warning must be acknowledged.
    let (s, _) = api(
        &app,
        &c,
        &csrf,
        &format!("/api/suggestions/{id}/commands/read/trust"),
        json!({}),
    )
    .await;
    assert_eq!(s, 422);
    // Trusting one command trusts only that one.
    assert_eq!(trust_cmd(&app, &c, &csrf, id, "read").await.0, 200);
    let t = app.store.proposed_trust(id).unwrap();
    assert_eq!(t.keys().collect::<Vec<_>>(), ["read"]);
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert_eq!(html.matches("✓ trusted").count(), 1);
    // Without a recent password entry, trust is refused.
    app.clock.advance(Duration::from_secs(11 * 60));
    assert_eq!(trust_cmd(&app, &c, &csrf, id, "upd").await.0, 403);
    assert_eq!(
        api(
            &app,
            &c,
            &csrf,
            "/api/reauth",
            json!({ "password": PASSWORD })
        )
        .await
        .0,
        200
    );
    assert_eq!(trust_cmd(&app, &c, &csrf, id, "upd").await.0, 200);
    // Unknown commands and decided suggestions cannot be trusted.
    assert_eq!(trust_cmd(&app, &c, &csrf, id, "nope").await.0, 422);
    let (s, _) = api(
        &app,
        &c,
        &csrf,
        &format!("/api/suggestions/{id}/dismiss"),
        json!({}),
    )
    .await;
    assert_eq!(s, 200);
    assert!(
        app.store.proposed_trust(id).unwrap().is_empty(),
        "dismiss drops trust"
    );
    assert_eq!(trust_cmd(&app, &c, &csrf, id, "cand").await.0, 422);
}

#[tokio::test]
async fn changed_proposed_command_context_invalidates_trust() {
    let (app, c, csrf) = owner(ssh_opts()).await;
    let id = suggest_pair(&app, "demo-remote");
    for cid in ["read", "upd", "cand", "list"] {
        assert_eq!(trust_cmd(&app, &c, &csrf, id, cid).await.0, 200);
    }
    // The host's account changes after the owner trusted the commands.
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts",
        json!({
            "expected_rev": catalog_rev(&app),
            "id": "demo-remote", "name": "Demo remote", "transport": "ssh",
            "user": "other", "host": "demo-remote.example", "port": 22,
            "identity": "/srv/update-desk/ssh/demo-remote_ed25519",
        }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(
        !html.contains("✓ trusted"),
        "stale trust is not shown as trusted"
    );
    let (s, v) = accept(&app, &c, &csrf, id).await;
    assert_eq!(s, 422);
    assert!(v.to_string().contains("changed since you trusted"), "{v}");
    // Nor can it be trusted for the new account: it was proposed for the old.
    let (s, v) = trust_cmd(&app, &c, &csrf, id, "read").await;
    assert_eq!(s, 422);
    assert!(
        v.to_string()
            .contains("changed since this command was proposed"),
        "{v}"
    );
}

#[tokio::test]
async fn pair_attestation_requires_recent_auth_and_trusted_members() {
    use ud_core::pair::PairStatus;
    let (app, c, csrf) = owner(Options::default()).await;
    let id = suggest_pair(&app, "demo-local");
    for cid in ["read", "upd", "cand", "list"] {
        assert_eq!(trust_cmd(&app, &c, &csrf, id, cid).await.0, 200);
    }
    assert_eq!(accept(&app, &c, &csrf, id).await.0, 200);
    let attest = |ack: bool| json!({ "expected_rev": catalog_rev(&app), "acknowledged": ack });
    let url = "/api/records/demo-local-cli-plugins/steps/upd/attest";
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(html.contains("pair not attested yet") && html.contains("Attest pair"));
    // The owner sees every member verbatim before attesting.
    for role in ["update", "candidate", "collateral listing", "effect set"] {
        assert!(html.contains(&format!("<b>{role}</b>")), "{role} not shown");
    }
    assert!(html.contains("&#34;outdated&#34;"));
    assert_eq!(api(&app, &c, &csrf, url, attest(false)).await.0, 422);
    app.clock.advance(Duration::from_secs(11 * 60));
    assert_eq!(api(&app, &c, &csrf, url, attest(true)).await.0, 403);
    assert_eq!(
        api(
            &app,
            &c,
            &csrf,
            "/api/reauth",
            json!({ "password": PASSWORD })
        )
        .await
        .0,
        200
    );
    let (s, v) = api(&app, &c, &csrf, url, attest(true)).await;
    assert_eq!(s, 200, "{v}");
    let (_, cat) = app.store.current_catalog().unwrap().unwrap();
    let ctx = cat.trust_context("demo-local").unwrap();
    let r = cat.record("demo-local-cli-plugins").unwrap();
    assert_eq!(
        r.update_plan.as_ref().unwrap().custom_steps[0].status(&ctx),
        PairStatus::Attested
    );
    // The commands stay labelled as the assistant's.
    assert_eq!(
        r.provenance["update_plan"].source,
        ud_core::card::Source::Assistant
    );
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(html.contains("pair owner-attested"));
    // The step is unpinned, so the record is not approval-ready.
    assert!(html.contains("custom step upd · unpinned"));
    // Moving the record to another host makes every member's trust stale;
    // attesting is then refused.
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/records",
        json!({
            "expected_rev": catalog_rev(&app),
            "record": { "id": "demo-local-cli-plugins", "host": "demo-remote" },
        }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let (s, v) = api(&app, &c, &csrf, url, attest(true)).await;
    assert_eq!(s, 422);
    assert!(v.to_string().contains("trust needs renewal"), "{v}");
}

// --- Astra P11 ---

/// Every digest-bound field is shown before the owner trusts or attests.
fn assert_contract_shown(html: &str) {
    for want in [
        "example-cli:plugins",
        "https://plugins.example.invalid/index",
        "/etc/example-cli/plugins.conf",
        "channel stable",
        "-- end of list --",
        "covers example-cli plugins",
        // The execution contract every command runs under (P12-C1).
        ud_core::catalog::EXECUTION_CONTRACT,
    ] {
        assert!(html.contains(want), "{want} not shown");
    }
}

#[tokio::test]
async fn trusted_and_attested_contract_is_shown_in_full() {
    let (app, c, csrf) = owner(Options::default()).await;
    let id = suggest_pair(&app, "demo-local");
    let (_, html) = page(&app, &c, "/monitoring").await;
    let sugg = &html[html.find("id=\"sugg-h\"").unwrap()..html.find("id=\"hosts-h\"").unwrap()];
    assert_contract_shown(sugg);
    for cid in ["read", "upd", "cand", "list"] {
        assert_eq!(trust_cmd(&app, &c, &csrf, id, cid).await.0, 200);
    }
    assert_eq!(accept(&app, &c, &csrf, id).await.0, 200);
    let (_, html) = page(&app, &c, "/monitoring").await;
    let at = html
        .find("<div class=\"cap\">demo-local-cli-plugins</div>")
        .unwrap();
    let row = &html[at..];
    let row = &row[..row.find("</tr>").unwrap()];
    assert!(row.contains("Attest pair"));
    assert_contract_shown(row);
}

#[tokio::test]
async fn source_less_pair_cannot_be_attested() {
    let (app, c, csrf) = owner(Options::default()).await;
    let (_, cat) = app.store.current_catalog().unwrap().unwrap();
    let ctx = cat.trust_context("demo-local").unwrap();
    let id = suggest_pair(&app, "demo-local");
    let mut s = app.store.suggestion(id).unwrap().unwrap().suggestion;
    app.store
        .decide_suggestion(id, false, app.clock.now_utc())
        .unwrap();
    s.proposed[1].spec.source = None;
    s.record_id = "demo-local-cli-plugins".into();
    for p in &mut s.proposed {
        p.execution_context = ctx.clone();
    }
    app.store
        .add_suggestions(&[s], app.clock.now_utc())
        .unwrap();
    let id = app.store.unsaved_suggestions().unwrap()[0].id;
    for cid in ["read", "upd", "cand", "list"] {
        assert_eq!(trust_cmd(&app, &c, &csrf, id, cid).await.0, 200);
    }
    assert_eq!(accept(&app, &c, &csrf, id).await.0, 200);
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/records/demo-local-cli-plugins/steps/upd/attest",
        json!({ "expected_rev": catalog_rev(&app), "acknowledged": true }),
    )
    .await;
    assert_eq!(s, 422);
    assert!(v.to_string().contains("no source"), "{v}");
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(html.contains("pair incomplete"));
}

#[tokio::test]
async fn acceptance_is_atomic_with_dismissal_and_trust() {
    let (app, _c, _csrf) = owner(Options::default()).await;
    let (_, cat) = app.store.current_catalog().unwrap().unwrap();
    let ctx = cat.trust_context("demo-local").unwrap();
    let id = suggest_pair(&app, "demo-local");
    let s = app.store.suggestion(id).unwrap().unwrap().suggestion;
    let at = app.clock.now_utc();
    for p in &s.proposed {
        let t = ud_core::suggestion::CommandTrust {
            at,
            digest: p.spec.trust_digest(&ctx),
        };
        assert!(app.store.trust_proposed(id, &p.spec.id, &t).unwrap());
    }
    // What acceptance validated …
    let trust = app.store.proposed_trust(id).unwrap();
    let rec = s.accepted_record(&trust, &ctx, None).unwrap();
    let mut src = cat.to_sources();
    src.records.push(rec);
    let new = Catalog::from_sources(&src, &ud_core::templates::ProbeRegistry::builtin()).unwrap();
    let rev = catalog_rev(&app);
    // … then a dismissal lands before the catalog save.
    assert!(app.store.decide_suggestion(id, false, at).unwrap());
    assert!(
        app.store
            .accept_suggestion(id, &trust, &new, rev, at)
            .is_err()
    );
    assert_eq!(catalog_rev(&app), rev, "nothing saved");
    assert_eq!(
        app.store.suggestion(id).unwrap().unwrap().status,
        "dismissed"
    );
    // A dismissed suggestion without proposed commands is not accepted
    // either.
    let mut plain = s.clone();
    plain.proposed.clear();
    plain.record_id = "demo-local-plain".into();
    let pid = suggest_pair_again(&app, &plain);
    assert!(app.store.decide_suggestion(pid, false, at).unwrap());
    let mut src2 = cat.to_sources();
    src2.records.push(plain.record_toml());
    let plain_cat =
        Catalog::from_sources(&src2, &ud_core::templates::ProbeRegistry::builtin()).unwrap();
    assert!(
        app.store
            .accept_suggestion(pid, &Default::default(), &plain_cat, rev, at)
            .is_err()
    );
    assert_eq!(catalog_rev(&app), rev);
    // Trust renewed (or withdrawn) meanwhile also stops it.
    let id = suggest_pair_again(&app, &s);
    for p in &s.proposed {
        let t = ud_core::suggestion::CommandTrust {
            at,
            digest: p.spec.trust_digest(&ctx),
        };
        app.store.trust_proposed(id, &p.spec.id, &t).unwrap();
    }
    let trust = app.store.proposed_trust(id).unwrap();
    let later = ud_core::suggestion::CommandTrust {
        at: at + chrono::Duration::seconds(5),
        digest: s.proposed[0].spec.trust_digest(&ctx),
    };
    app.store.trust_proposed(id, "read", &later).unwrap();
    assert!(
        app.store
            .accept_suggestion(id, &trust, &new, rev, at)
            .is_err()
    );
    assert_eq!(catalog_rev(&app), rev);
    // Unchanged, it commits everything together.
    let trust = app.store.proposed_trust(id).unwrap();
    let r = app
        .store
        .accept_suggestion(id, &trust, &new, rev, at)
        .unwrap();
    assert_eq!(r, rev + 1);
    assert_eq!(
        app.store.suggestion(id).unwrap().unwrap().status,
        "accepted"
    );
    assert!(app.store.proposed_trust(id).unwrap().is_empty());
}

fn suggest_pair_again(app: &App, s: &ud_core::suggestion::Suggestion) -> i64 {
    app.store
        .add_suggestions(std::slice::from_ref(s), app.clock.now_utc())
        .unwrap();
    app.store
        .unsaved_suggestions()
        .unwrap()
        .into_iter()
        .find(|x| x.suggestion.record_id == s.record_id)
        .unwrap()
        .id
}

#[tokio::test]
async fn renewing_trust_in_an_unchanged_command_keeps_its_author() {
    use ud_core::card::Source;
    let (app, c, csrf) = owner(Options::default()).await;
    let id = suggest_pair(&app, "demo-local");
    for cid in ["read", "upd", "cand", "list"] {
        assert_eq!(trust_cmd(&app, &c, &csrf, id, cid).await.0, 200);
    }
    assert_eq!(accept(&app, &c, &csrf, id).await.0, 200);
    let url = "/api/records/demo-local-cli-plugins/custom-command";
    let body = |argv: serde_json::Value| {
        json!({
            "expected_rev": catalog_rev(&app),
            "argv": argv,
            "version_regex": "^cli-plugin (\\S+)$",
            "acknowledged": true,
        })
    };
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        url,
        body(json!(["example-cli", "plugins", "version", "cli-plugin"])),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let prov = |app: &App| {
        app.store
            .current_catalog()
            .unwrap()
            .unwrap()
            .1
            .record("demo-local-cli-plugins")
            .unwrap()
            .provenance["installed"]
            .clone()
    };
    assert_eq!(
        prov(&app).source,
        Source::Assistant,
        "unchanged command keeps its author"
    );
    // A different command is the owner's.
    let (s, _) = api(
        &app,
        &c,
        &csrf,
        url,
        body(json!(["example-cli", "plugins", "show", "cli-plugin"])),
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(prov(&app).source, Source::Owner);
}

// --- Astra P12 ---

/// The route itself is atomic: a dismissal that commits after acceptance
/// has validated the suggestion and its trust, just before the catalog is
/// saved, leaves nothing saved (P12-C2, P13-C1). The store's write hook
/// places the dismissal deterministically in that window, on the saving
/// path the old, non-atomic handler also used.
#[tokio::test]
async fn accept_route_loses_race_with_dismissal() {
    let (app, c, csrf) = owner(Options::default()).await;
    let id = suggest_pair(&app, "demo-local");
    for cid in ["read", "upd", "cand", "list"] {
        assert_eq!(trust_cmd(&app, &c, &csrf, id, cid).await.0, 200);
    }
    let rev = catalog_rev(&app);
    let db = app.dir.path().join("state/desk.db");
    let fired = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let f = fired.clone();
    app.store.set_catalog_write_hook(Box::new(move || {
        // A second writer, as a dismissal in another request would be.
        let raw = rusqlite::Connection::open(db).unwrap();
        raw.execute(
            "UPDATE suggestions SET status = 'dismissed', decided_at = '2026-10-26T10:00:00Z' WHERE id = ?1 AND status = 'unsaved'",
            [id],
        )
        .unwrap();
        raw.execute("DELETE FROM proposed_trust WHERE suggestion_id = ?1", [id])
            .unwrap();
        f.store(true, std::sync::atomic::Ordering::SeqCst);
    }));
    let (status, v) = accept(&app, &c, &csrf, id).await;
    assert!(
        fired.load(std::sync::atomic::Ordering::SeqCst),
        "the dismissal ran between validation and save"
    );
    assert_eq!(status, 422, "{v}");
    assert_eq!(catalog_rev(&app), rev, "nothing saved");
    let (_, cat) = app.store.current_catalog().unwrap().unwrap();
    assert!(cat.record("demo-local-cli-plugins").is_none());
    assert_eq!(
        app.store.suggestion(id).unwrap().unwrap().status,
        "dismissed"
    );
}

/// The whole execution context trust is bound to, including the SSH
/// identity, is shown before Trust and Attest; so are command ids and
/// every parser (P12-C1).
#[tokio::test]
async fn execution_context_ids_and_parsers_shown_before_confirmation() {
    let (app, c, csrf) = owner(ssh_opts()).await;
    let id = suggest_pair(&app, "demo-remote");
    let (_, cat) = app.store.current_catalog().unwrap().unwrap();
    let ctx = cat.execution_context("demo-remote").unwrap();
    assert!(ctx.contains("identity=/srv/update-desk/ssh/demo-remote_ed25519"));
    let (_, html) = page(&app, &c, "/monitoring").await;
    let sugg = &html[html.find("id=\"sugg-h\"").unwrap()..html.find("id=\"hosts-h\"").unwrap()];
    for want in [
        ctx.as_str(),
        "id read",
        "id upd",
        "id cand",
        "id list",
        "parser first_line (output not read)",
        "version pattern ^cli-plugin (\\S+)$",
    ] {
        assert!(sugg.contains(want), "{want} not shown before Trust");
    }
    for cid in ["read", "upd", "cand", "list"] {
        assert_eq!(trust_cmd(&app, &c, &csrf, id, cid).await.0, 200);
    }
    assert_eq!(accept(&app, &c, &csrf, id).await.0, 200);
    let (_, html) = page(&app, &c, "/monitoring").await;
    let at = html
        .find("<div class=\"cap\">demo-remote-cli-plugins</div>")
        .unwrap();
    let row = &html[at..];
    let row = &row[..row.find("</tr>").unwrap()];
    assert!(row.contains("Attest pair"));
    assert!(row.contains(&ctx), "context not shown before Attest");
    assert!(row.contains("parser first_line (output not read)"));
}

/// DESIGN 3.7.6: Retire on Monitoring removes the record and keeps why;
/// a record another refers to is refused with the reason.
#[tokio::test]
async fn retire_record_from_monitoring() {
    let (app, c, csrf) = owner(Options::default()).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(html.contains(r#"data-retire="/api/records/example-tool/retire""#));
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/records/example-cli/retire",
        json!({ "expected_rev": catalog_rev(&app), "reason": "replaced" }),
    )
    .await;
    assert_eq!(s, 422, "{v}");
    assert!(
        v.to_string()
            .contains("example-cli-plugin is its component"),
        "{v}"
    );
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/records/example-tool/retire",
        json!({ "expected_rev": catalog_rev(&app), "reason": "moved to another host" }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let (_, cat) = app.store.current_catalog().unwrap().unwrap();
    assert!(cat.record("example-tool").is_none());
    let r = app.store.retirements().unwrap();
    assert_eq!(r[0].reason, "moved to another host");
}

/// DESIGN 3.7.0, PLAN Task 21d: the owner stages the read helper on an
/// SSH host; the build for its platform goes by standard input, its hash
/// is checked and the result is shown. A local Linux host reads in the
/// desk's own process.
#[tokio::test]
async fn owner_stages_the_read_helper_on_an_ssh_host() {
    let builds = tempfile::tempdir().unwrap();
    let build = b"#!/bin/sh\nexit 0\n".to_vec();
    std::fs::write(builds.path().join("ud-read-helper-linux-x86_64"), &build).unwrap();
    let (app, c, csrf) = owner(Options {
        helpers: Some(builds.path().to_owned()),
        ..ssh_opts()
    })
    .await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(
        html.contains("not staged: file-based readers unavailable"),
        "{html}"
    );
    assert!(html.contains("read by the desk itself"), "{html}");
    assert!(html.contains("/api/hosts/demo-remote/read-helper"));
    assert!(!html.contains("/api/hosts/demo-local/read-helper"));
    // Not before the host key is enrolled.
    let (s, _) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/read-helper",
        json!({}),
    )
    .await;
    assert_eq!(s, 502);
    assert!(app.store.read_helper("demo-remote").unwrap().is_none());
    assert_eq!(enroll(&app, &c, &csrf).await.0, 200);
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/read-helper",
        json!({}),
    )
    .await;
    if std::env::consts::ARCH != "x86_64" {
        // Only an x86-64 build is provided here.
        assert_eq!(s, 422, "{v}");
        common::skip::report(
            "the staging of the read helper",
            "only an x86-64 build of it is provided, and this machine is not x86-64",
        );
        return;
    }
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["platform"], "linux-x86_64");
    let row = app.store.read_helper("demo-remote").unwrap().unwrap();
    assert_eq!(row.sha256, v["sha256"].as_str().unwrap());
    assert_eq!(row.hash_program, "sha256sum");
    let staged = fake_home(&app)
        .join(".cache/update-desk/helper")
        .join(&row.sha256)
        .join("ud-read-helper");
    assert_eq!(row.path, staged.to_str().unwrap());
    assert_eq!(std::fs::read(&staged).unwrap(), build);
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(
        html.contains(&format!("linux-x86_64 {}", &row.sha256[..12])),
        "{html}"
    );
    // A local Linux host has nothing to stage.
    let (s, _) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-local/read-helper",
        json!({}),
    )
    .await;
    assert_eq!(s, 422);
}

/// PLAN Task 21d: the owner can save a Homebrew reader; its prefix is
/// checked like any root, and nothing else rides along.
#[tokio::test]
async fn owner_saves_a_homebrew_reader() {
    let (app, c, csrf) = owner(Options::default()).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(
        html.contains(r#"<option value="brew_formula_version">"#),
        "{html}"
    );
    assert!(html.contains(r#"name="installed.prefix""#));
    for bad in [
        json!({ "template": "brew_formula_version", "formula": "git", "prefix": "relative" }),
        json!({ "template": "brew_formula_version", "formula": "Git", "prefix": "/opt/homebrew" }),
        json!({ "template": "brew_cask_version", "cask": "x", "prefix": "/opt/homebrew", "argv": ["brew"] }),
    ] {
        let (s, _) = api(
            &app,
            &c,
            &csrf,
            "/api/records",
            record_body(&app, bad.clone()),
        )
        .await;
        assert_eq!(s, 422, "{bad}");
    }
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/records",
        record_body(
            &app,
            json!({ "template": "brew_formula_version", "formula": "git", "prefix": "/opt/homebrew" }),
        ),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let (_, cat) = app.store.current_catalog().unwrap().unwrap();
    assert_eq!(
        cat.record("demo-git")
            .unwrap()
            .installed
            .as_ref()
            .unwrap()
            .name(),
        "brew_formula_version"
    );
}

/// PLAN Task 21d: Discover's Homebrew listing names one standard prefix;
/// any other root is refused before anything is read.
#[tokio::test]
async fn homebrew_discovery_takes_a_standard_prefix_only() {
    let (app, c, csrf) = owner(Options::default()).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(
        html.contains(r#"data-discover-prefix="demo-local""#),
        "{html}"
    );
    for body in [
        json!({ "template": "brew_list" }),
        json!({ "template": "brew_list", "prefix": "/home/owner" }),
        json!({ "template": "brew_list", "prefix": "/opt/homebrew/../etc" }),
    ] {
        let (s, v) = api(
            &app,
            &c,
            &csrf,
            "/api/hosts/demo-local/discover",
            body.clone(),
        )
        .await;
        assert_eq!(s, 422, "{body} {v}");
    }
}

// --- PLAN Task 26: an expected host key fingerprint at enrolment ---

fn ssh_pi_opts() -> Options {
    Options {
        fake_ssh: true,
        pi_updates: true,
        ..Options::default()
    }
}

fn fp(key: &str) -> String {
    ud_adapters::enroll::fingerprint(key.split_whitespace().nth(1).unwrap()).unwrap()
}

/// As [`ssh_pi_opts`], with the fake `ssh` recording what each
/// connection after a fetch trusted.
fn ssh_pi_recording_opts() -> Options {
    Options {
        record_trusted: true,
        ..ssh_pi_opts()
    }
}

/// What each connection after a fetch trusted, one entry a connection
/// (only with [`ssh_pi_recording_opts`]).
fn trusted(app: &App) -> Vec<String> {
    std::fs::read_to_string(fake_home(app).join("trusted.log"))
        .unwrap_or_default()
        .split("--\n")
        .filter(|e| !e.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Review P139-C3: the fetch returns several keys; only the expected one
/// reaches the confirmation's connection and storage.
#[tokio::test]
async fn expected_fingerprint_match_keeps_only_that_key() {
    let (app, c, csrf) = owner(ssh_pi_recording_opts()).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(html.contains("data-enroll-expected"), "{html}");
    // With the switch, the confirmation also probes the host's capability
    // (PLAN Task 27): a login key it can identify, and a host that answers.
    let identity = login_identity(&app, "deploy_ed25519", KEY_C);
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts",
        json!({
            "expected_rev": catalog_rev(&app),
            "id": "demo-remote", "name": "Demo remote", "transport": "ssh",
            "user": "deploy", "host": "demo-remote.example", "port": 22,
            "identity": identity,
        }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    fake_probe_host(
        &app,
        "deploy:x:1001:1001::/home/deploy:/bin/sh\n",
        &["deploy"],
    );
    // The fetch writes KEY_A (the key the host presents), KEY_B and KEY_C.
    std::fs::write(
        fake_home(&app).join("extra_keys"),
        format!("{KEY_B}\n{KEY_C}\n"),
    )
    .unwrap();
    // Without an expected fingerprint, all three would be kept.
    let (s, v) = api(&app, &c, &csrf, "/api/hosts/demo-remote/enroll", json!({})).await;
    assert_eq!(s, 200, "{v}");
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/enroll",
        json!({ "expected_fingerprint": fp(KEY_A) }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["fingerprint"], fp(KEY_A));
    assert_eq!(v["key_type"], "ssh-ed25519");
    assert_eq!(v["expected_matched"], true);
    assert_eq!(known_hosts(&app), "", "nothing trusted before confirm");
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/enroll/confirm",
        json!({ "token": v["token"] }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["fingerprint"], fp(KEY_A));
    // Every connection of the confirmation trusted KEY_A alone.
    let seen = trusted(&app);
    assert!(!seen.is_empty());
    for t in &seen {
        assert_eq!(t.trim(), format!("demo-remote.example {KEY_A}"), "{seen:?}");
    }
    // And only KEY_A is stored.
    assert_eq!(
        known_hosts(&app).trim(),
        format!("demo-remote.example {KEY_A}")
    );
    let k = app.store.host_key("demo-remote").unwrap().unwrap();
    assert_eq!(
        (k.fingerprint, k.key_type),
        (fp(KEY_A), "ssh-ed25519".to_owned())
    );
}

/// Review P139-C3: a host whose key changes between the fetch and the
/// confirmation is not enrolled.
#[tokio::test]
async fn host_key_changed_before_confirm_stops_enrolment() {
    let (app, c, csrf) = owner(ssh_pi_recording_opts()).await;
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/enroll",
        json!({ "expected_fingerprint": fp(KEY_A) }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    // The host now presents another key.
    std::fs::write(fake_home(&app).join("server_key"), KEY_B).unwrap();
    let (s, r) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/enroll/confirm",
        json!({ "token": v["token"] }),
    )
    .await;
    assert_eq!(s, 502, "{r}");
    assert_eq!(r["error_class"], "host_key", "{r}");
    assert_eq!(known_hosts(&app), "");
    assert!(app.store.host_key("demo-remote").unwrap().is_none());
    assert!(app.store.host_identity("demo-remote").unwrap().is_none());
    // The confirmation trusted only the expected key.
    let seen = trusted(&app);
    assert!(!seen.is_empty());
    for t in &seen {
        assert_eq!(t.trim(), format!("demo-remote.example {KEY_A}"), "{seen:?}");
    }
    // The token was used; nothing is left pending.
    assert_eq!(app.state.pending_enrollments(), 0);
}

#[tokio::test]
async fn expected_fingerprint_mismatch_stops_enrolment() {
    let (app, c, csrf) = owner(ssh_pi_opts()).await;
    // The host presents KEY_A; the owner expects KEY_B.
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/enroll",
        json!({ "expected_fingerprint": fp(KEY_B) }),
    )
    .await;
    assert_eq!(s, 502, "{v}");
    assert_eq!(
        v["error"],
        "The host presented a different key than expected."
    );
    assert_eq!(v["error_class"], "host_key_mismatch");
    assert!(v.get("token").is_none(), "{v}");
    // Nothing is pending, trusted or recorded.
    assert_eq!(app.state.pending_enrollments(), 0);
    assert_eq!(known_hosts(&app), "");
    assert!(app.store.host_key("demo-remote").unwrap().is_none());
    // The fetch connected once; no probe ran.
    assert_eq!(ssh_calls(&app).len(), 1, "{:?}", ssh_calls(&app));
    // A malformed fingerprint is refused before anything connects.
    for bad in ["SHA256:short", "MD5:aa:bb", "AAAAC3NzaC1lZDI1NTE5"] {
        let (s, v) = api(
            &app,
            &c,
            &csrf,
            "/api/hosts/demo-remote/enroll",
            json!({ "expected_fingerprint": bad }),
        )
        .await;
        assert_eq!(s, 422, "{bad}: {v}");
    }
    assert_eq!(ssh_calls(&app).len(), 1);
    // An empty one means none: the ordinary enrolment.
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/enroll",
        json!({ "expected_fingerprint": "" }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["expected_matched"], false);
}

#[tokio::test]
async fn enrolment_unchanged_without_the_switch() {
    let (app, c, csrf) = owner(ssh_opts()).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(!html.contains("data-enroll-expected"), "{html}");
    // The body is ignored, as before.
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/enroll",
        json!({ "expected_fingerprint": fp(KEY_B) }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["fingerprint"], fp(KEY_A));
}

#[tokio::test]
async fn the_suggestion_list_starts_folded_with_its_count() {
    let (app, c, _) = owner(Options::default()).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    let sugg = &html[html.find("id=\"sugg-h\"").unwrap()..html.find("id=\"hosts-h\"").unwrap()];
    assert!(sugg.contains("No unsaved suggestions."));
    assert!(!sugg.contains("<details"));
    suggest_pair(&app, "demo-local");
    let (_, html) = page(&app, &c, "/monitoring").await;
    let sugg = &html[html.find("id=\"sugg-h\"").unwrap()..html.find("id=\"hosts-h\"").unwrap()];
    let fold = sugg
        .find("<details id=\"sugg-list\">")
        .expect("the list is in a closed details");
    let summary = &sugg[fold..];
    assert!(
        summary.starts_with(
            "<details id=\"sugg-list\">\n    <summary>Suggested records (1)</summary>"
        )
    );
    assert!(fold < sugg.find("<table>").unwrap());
    assert!(sugg.rfind("</table>").unwrap() < sugg.rfind("</details>").unwrap());
}
