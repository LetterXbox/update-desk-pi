//! web/proc: host enrolment's accounts and capability record (DESIGN 14.4,
//! 14.2 steps 2 and 7; PLAN Task 27 Part A), through the real routes and
//! the fake `ssh`, whose capability probe answers come from fixture files
//! (`common::fake_probe_host`), never from the machine running the tests.

mod common;
#[path = "../../ud-store/tests/common/mod.rs"]
mod store_common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use reqwest::Method;
use serde_json::{Value, json};
use ud_core::clock::Clock;

/// A synthetic account database: the dedicated account, a per-user
/// account, an account that is not enrolled whose home lies outside the
/// usual home parents, system accounts, and homes that normalise.
const PASSWD: &str = "root:x:0:0:root:/root:/bin/sh\n\
deploy:x:1001:1001::/home/deploy/:/bin/sh\n\
demo:x:1002:1002::/home/./demo:/bin/sh\n\
other-user:x:1003:1003::/srv//other-user:/bin/sh\n\
www-data:x:33:33::/var/www:/usr/sbin/nologin\n\
nobody:x:65534:65534::/nonexistent:/usr/sbin/nologin\n\
gone:x:1004:1004::/srv/tmp/../gone:/bin/sh\n\
odd:x:1005:1005:::/bin/sh\n\
rootish:x:1006:1006::/:/bin/sh\n";

/// [`PASSWD`]'s homes as the record holds them, sorted.
const HOMES: [&str; 7] = [
    "/home/demo",
    "/home/deploy",
    "/nonexistent",
    "/root",
    "/srv/gone",
    "/srv/other-user",
    "/var/www",
];

fn homes() -> Vec<String> {
    HOMES.iter().map(|h| (*h).to_owned()).collect()
}

fn fp(key: &str) -> String {
    ud_adapters::enroll::fingerprint(key.split_whitespace().nth(1).unwrap()).unwrap()
}

fn pi_ssh() -> Options {
    Options {
        fake_ssh: true,
        pi_updates: true,
        ..Options::default()
    }
}

async fn owner(opts: Options) -> (App, reqwest::Client, String) {
    let app = start(opts).await;
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    (app, c, csrf_of(&html))
}

/// Gives `demo-remote` login identities whose public keys are synthetic
/// (KEY_C for `deploy`, KEY_B for `demo`) and, with `per_user`, the
/// per-user login `demo`. The private key files do not exist, so nothing
/// can have opened them.
async fn host_with_logins(app: &App, c: &reqwest::Client, csrf: &str, per_user: bool) {
    let deploy = login_identity(app, "deploy_ed25519", KEY_C);
    let demo = login_identity(app, "demo_ed25519", KEY_B);
    let mut body = json!({
        "expected_rev": catalog_rev(app),
        "id": "demo-remote", "name": "Demo remote", "transport": "ssh",
        "user": "deploy", "host": "demo-remote.example", "port": 22,
        "identity": deploy,
    });
    if per_user {
        body["accounts"] = json!([{ "user": "demo", "identity": demo }]);
    }
    let (s, v) = api(app, c, csrf, "/api/hosts", body).await;
    assert_eq!(s, 200, "{v}");
}

async fn enroll(app: &App, c: &reqwest::Client, csrf: &str) -> (u16, Value) {
    enroll_host(app, c, csrf, "demo-remote").await
}

async fn enroll_host(app: &App, c: &reqwest::Client, csrf: &str, id: &str) -> (u16, Value) {
    let (s, v) = api(app, c, csrf, &format!("/api/hosts/{id}/enroll"), json!({})).await;
    assert_eq!(s, 200, "{v}");
    api(
        app,
        c,
        csrf,
        &format!("/api/hosts/{id}/enroll/confirm"),
        json!({ "token": v["token"] }),
    )
    .await
}

fn known_hosts(app: &App) -> String {
    std::fs::read_to_string(app.dir.path().join("state/ssh/known_hosts")).unwrap_or_default()
}

#[tokio::test]
async fn enrolment_records_accounts_and_capability() {
    let (app, c, csrf) = owner(pi_ssh()).await;
    host_with_logins(&app, &c, &csrf, true).await;
    // `deploy` lingers; `demo`'s user manager does not answer.
    fake_probe_host(&app, PASSWD, &["deploy"]);
    let (s, v) = enroll(&app, &c, &csrf).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["enrolment_rev"], 1, "{v}");
    let stored = app.store.host_enrolment("demo-remote").unwrap().unwrap();
    assert_eq!(stored.rev, 1);
    let e = &stored.enrolment;
    assert_eq!(e.host_key.as_deref(), Some(fp(KEY_A).as_str()));
    assert_eq!(
        e.destination,
        ud_core::enrolment::Destination::Ssh {
            address: "demo-remote.example".into(),
            port: 22
        }
    );
    let accounts: Vec<(&str, bool, &str, bool)> = e
        .accounts
        .iter()
        .map(|a| {
            (
                a.name.as_str(),
                a.dedicated,
                a.login_key_id.as_str(),
                a.user_manager,
            )
        })
        .collect();
    let (kc, kb) = (fp(KEY_C), fp(KEY_B));
    assert_eq!(
        accounts,
        [
            ("demo", false, kb.as_str(), false),
            ("deploy", true, kc.as_str(), true)
        ]
    );
    // Every account's home, enrolled or not, normalised: no empty,
    // relative or `/` home.
    assert_eq!(e.account_homes.as_ref().unwrap(), &homes());
    assert!(e.capability.systemd);
    // No wrapper exists yet; with no read helper staged, its path and
    // dpkg-repack's could not be read, so neither counts.
    assert_eq!(e.capability.wrapper, None);
    assert!(!e.capability.dpkg_repack);
    assert_eq!(v["capability"]["wrapper"], "unreadable", "{v}");
    assert_eq!(v["capability"]["paths_read"], false, "{v}");
    // The host's seconds read t0; their midpoint against the frozen clock.
    assert_eq!(e.capability.clock_offset_ms, 500);
    assert!(e.exploration_roots.is_empty());
    // Under the host card's settings, per-user login included.
    let host = app
        .store
        .current_catalog()
        .unwrap()
        .unwrap()
        .1
        .host("demo-remote")
        .unwrap()
        .clone();
    assert_eq!(
        stored.settings_sha256.as_deref(),
        Some(ud_core::enrolment::settings_sha256(&host).as_str())
    );
    // Each account was probed through its own login.
    let calls = probe_calls(&app);
    assert!(
        calls
            .iter()
            .any(|c| c.starts_with("demo ") && c.ends_with("'id' '-un'")),
        "{calls:?}"
    );
    assert!(
        calls
            .iter()
            .any(|c| c.starts_with("demo ") && c.contains("systemctl --user")),
        "{calls:?}"
    );
    assert!(
        calls.iter().any(|c| c.starts_with("deploy ")
            && c.ends_with("'loginctl' 'show-user' '--property=Linger' '--value' 'deploy'")),
        "{calls:?}"
    );
    assert!(
        calls
            .iter()
            .filter(|c| c.contains("getent"))
            .all(|c| c.starts_with("deploy ")),
        "{calls:?}"
    );
    // The response and the page count the homes; neither lists them.
    assert_eq!(v["capability"]["account_homes"], 7, "{v}");
    assert!(!v.to_string().contains("other-user"), "{v}");
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(html.contains("Capability record rev 1"), "{html}");
    assert!(html.contains("dpkg-repack not read"), "{html}");
    assert!(html.contains("account homes 7"), "{html}");
    assert!(!html.contains("other-user"), "{html}");
    assert!(html.contains("Per-user logins: demo"), "{html}");
    assert!(html.contains("Re-check host"), "{html}");
}

#[tokio::test]
async fn failed_capability_probe_publishes_nothing() {
    let (app, c, csrf) = owner(pi_ssh()).await;
    host_with_logins(&app, &c, &csrf, true).await;
    fake_probe_host(&app, PASSWD, &["deploy"]);
    // The per-user login lands as another account.
    std::fs::write(fake_home(&app).join("probe/as-demo"), "deploy\n").unwrap();
    let (s, v) = enroll(&app, &c, &csrf).await;
    assert_eq!(s, 502, "{v}");
    assert_eq!(v["error_class"], "capability", "{v}");
    assert_eq!(known_hosts(&app), "");
    assert!(app.store.host_key("demo-remote").unwrap().is_none());
    assert!(app.store.host_identity("demo-remote").unwrap().is_none());
    assert!(app.store.host_enrolment("demo-remote").unwrap().is_none());
    // A login whose public key is missing: refused, nothing published.
    std::fs::remove_file(fake_home(&app).join("probe/as-demo")).unwrap();
    std::fs::remove_file(app.dir.path().join("keys/demo_ed25519.pub")).unwrap();
    let (s, v) = enroll(&app, &c, &csrf).await;
    assert_eq!(s, 422, "{v}");
    assert!(
        v["error"].as_str().unwrap().contains("demo_ed25519.pub"),
        "{v}"
    );
    assert_eq!(known_hosts(&app), "");
    assert!(app.store.host_enrolment("demo-remote").unwrap().is_none());
}

/// Re-checks `demo-remote`: its revision, and whether it is new.
async fn recheck(app: &App, c: &reqwest::Client, csrf: &str) -> (i64, bool) {
    let (s, v) = api(app, c, csrf, "/api/hosts/demo-remote/capability", json!({})).await;
    assert_eq!(s, 200, "{v}");
    (
        v["enrolment_rev"].as_i64().unwrap(),
        v["new_revision"] == true,
    )
}

async fn discovery_settings(app: &App, c: &reqwest::Client, csrf: &str) -> Value {
    let (s, v, _) = call(
        app,
        c,
        csrf,
        Method::GET,
        "/api/discovery/hosts/demo-remote",
        json!({}),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    v
}

#[tokio::test]
async fn recheck_writes_a_revision_only_when_something_changed() {
    let (app, c, csrf) = owner(pi_ssh()).await;
    host_with_logins(&app, &c, &csrf, true).await;
    fake_probe_host(&app, PASSWD, &["deploy"]);
    assert_eq!(enroll(&app, &c, &csrf).await.0, 200);
    // Unchanged, a minute later: the same revision, observed again.
    app.clock.advance(Duration::from_secs(60));
    assert_eq!(recheck(&app, &c, &csrf).await, (1, false));
    let e = app.store.host_enrolment("demo-remote").unwrap().unwrap();
    assert_eq!(e.enrolment.capability.clock_offset_ms, 500 - 60_000);
    assert_eq!(e.enrolment.capability.observed_at, app.clock.now_utc());
    // The clock alone is not revision content.
    std::fs::write(
        fake_home(&app).join("probe/date"),
        format!("{}\n", app.clock.now_utc().timestamp() + 30),
    )
    .unwrap();
    assert_eq!(recheck(&app, &c, &csrf).await, (1, false));
    // A new account on the host: its home is new content.
    let probe = fake_home(&app).join("probe");
    std::fs::write(
        probe.join("passwd"),
        format!("{PASSWD}new:x:1007:1007::/opt/new-home:/bin/sh\n"),
    )
    .unwrap();
    assert_eq!(recheck(&app, &c, &csrf).await, (2, true));
    // Lingering turned on for `demo`.
    std::fs::write(probe.join("manager-demo"), "").unwrap();
    std::fs::write(probe.join("linger-demo"), "").unwrap();
    assert_eq!(recheck(&app, &c, &csrf).await, (3, true));
    // An account database that cannot be read leaves the homes unknown.
    std::fs::remove_file(probe.join("passwd")).unwrap();
    assert_eq!(recheck(&app, &c, &csrf).await, (4, true));
    let e = app.store.host_enrolment("demo-remote").unwrap().unwrap();
    assert_eq!(e.enrolment.account_homes, None);
    // Earlier revisions keep what they recorded.
    let r2 = app
        .store
        .host_enrolment_rev("demo-remote", 2)
        .unwrap()
        .unwrap();
    assert!(
        r2.enrolment
            .account_homes
            .as_ref()
            .unwrap()
            .contains(&"/opt/new-home".to_owned())
    );
    assert!(!r2.enrolment.account("demo").unwrap().user_manager);
}

#[tokio::test]
async fn recheck_needs_the_switch_and_an_enrolled_key() {
    let (app, c, csrf) = owner(Options {
        fake_ssh: true,
        ..Options::default()
    })
    .await;
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/capability",
        json!({}),
    )
    .await;
    assert_eq!(s, 503, "{v}");
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(!html.contains("Re-check host"), "{html}");
    assert!(!html.contains("Capability record"), "{html}");
    assert!(!html.contains("h-accounts"), "{html}");
    assert!(ssh_calls(&app).is_empty());
    // With the switch, an SSH host needs its key enrolled first.
    let (app, c, csrf) = owner(pi_ssh()).await;
    fake_probe_host(&app, PASSWD, &["deploy"]);
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/capability",
        json!({}),
    )
    .await;
    assert_eq!(s, 422, "{v}");
    assert!(probe_calls(&app).is_empty());
}

/// Without the switch, enrolment runs no probe and writes no record, and
/// the host API ignores per-user logins.
#[tokio::test]
async fn enrolment_writes_no_record_without_the_switch() {
    let (app, c, csrf) = owner(Options {
        fake_ssh: true,
        ..Options::default()
    })
    .await;
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts",
        json!({
            "expected_rev": catalog_rev(&app),
            "id": "demo-remote", "name": "Demo remote", "transport": "ssh",
            "user": "deploy", "host": "demo-remote.example", "port": 22,
            "accounts": [{ "user": "demo" }],
        }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let (_, cat) = app.store.current_catalog().unwrap().unwrap();
    assert!(cat.host("demo-remote").unwrap().accounts.is_empty());
    let (s, v) = enroll(&app, &c, &csrf).await;
    assert_eq!(s, 200, "{v}");
    assert!(v.get("enrolment_rev").is_none(), "{v}");
    assert!(app.store.host_enrolment("demo-remote").unwrap().is_none());
    // Only the fetch, the quoting probe and the identity probe connected.
    let calls = ssh_calls(&app);
    assert!(
        calls
            .iter()
            .all(|c| ["getent", "'test'", "'date'", "loginctl", "systemctl"]
                .iter()
                .all(|p| !c.contains(p))),
        "{calls:?}"
    );
    assert!(probe_calls(&app).is_empty());
}

#[tokio::test]
async fn discovery_roots_live_in_the_record() {
    let (app, c, csrf) = owner(pi_ssh()).await;
    host_with_logins(&app, &c, &csrf, false).await;
    fake_probe_host(&app, PASSWD, &["deploy"]);
    assert_eq!(enroll(&app, &c, &csrf).await.0, 200);
    let v = discovery_settings(&app, &c, &csrf).await;
    assert_eq!(v["roots"], json!([]), "{v}");
    assert_eq!(v["roots_from"], "enrolment", "{v}");
    // Saving roots re-probes the host and records them in a new revision.
    let before = probe_calls(&app).len();
    let (s, v, _) = call(
        &app,
        &c,
        &csrf,
        Method::PUT,
        "/api/discovery/hosts/demo-remote",
        json!({ "destination": shown_destination(&app, "demo-remote"), "enabled": true, "roots": ["/srv", "/opt/tools"], "denylist": ["vault"] }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["enrolment_rev"], 2, "{v}");
    assert!(probe_calls(&app).len() > before);
    let e = app.store.host_enrolment("demo-remote").unwrap().unwrap();
    assert_eq!(e.rev, 2);
    assert_eq!(e.enrolment.exploration_roots, ["/opt/tools", "/srv"]);
    // The discovery settings keep only the switch and the denylist.
    let saved = app.store.discovery_host("demo-remote").unwrap().unwrap();
    assert!(saved.enabled);
    assert!(saved.roots.is_empty(), "{:?}", saved.roots);
    assert_eq!(saved.denylist, ["vault"]);
    let v = discovery_settings(&app, &c, &csrf).await;
    assert_eq!(v["roots"], json!(["/opt/tools", "/srv"]), "{v}");
    assert_eq!(v["enrolment_rev"], 2, "{v}");
    // The same roots again: no probe, no revision.
    let before = probe_calls(&app).len();
    let (s, v, _) = call(
        &app,
        &c,
        &csrf,
        Method::PUT,
        "/api/discovery/hosts/demo-remote",
        json!({ "destination": shown_destination(&app, "demo-remote"), "enabled": false, "roots": ["/srv", "/opt/tools"] }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(probe_calls(&app).len(), before);
    assert_eq!(
        app.store
            .host_enrolment("demo-remote")
            .unwrap()
            .unwrap()
            .rev,
        2
    );
    // A re-check keeps them.
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/capability",
        json!({}),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(
        v["capability"]["exploration_roots"],
        json!(["/opt/tools", "/srv"])
    );
}

/// A version-2 card for `demo-remote` backing up `path`. Its upstream is
/// the host's apt candidate, which the probe host does not answer, so a
/// card that passes step 2 stops at step 3 and nothing is fetched.
fn remote_card(app: &App, path: &str) -> Value {
    json!({
        "expected_rev": catalog_rev(app),
        "record": {
            "id": "demo-remote-tool",
            "name": "Demo tool",
            "kind": "app",
            "host": "demo-remote",
            "card_version": 2,
            "installed": { "template": "dpkg_version", "package": "demo-tool" },
            "upstream": { "adapter": "apt_candidate", "package": "demo-tool", "scheme": "debian", "channel": "stable" },
            "update": { "kind": "apt", "packages": ["demo-tool"] },
            "health": {},
            "backup": { "paths": [path] },
        },
    })
}

/// PLAN Task 27: the record holds every account's home, and card
/// validation refuses a backup path that is one, even for an account that
/// is not enrolled and lives outside the usual home parents.
#[tokio::test]
async fn backup_path_of_a_non_enrolled_account_home_is_refused() {
    let (app, c, csrf) = owner(pi_ssh()).await;
    host_with_logins(&app, &c, &csrf, false).await;
    fake_probe_host(&app, PASSWD, &["deploy"]);
    assert_eq!(enroll(&app, &c, &csrf).await.0, 200);
    let (s, v, _) = call(
        &app,
        &c,
        &csrf,
        Method::PUT,
        "/api/discovery/hosts/demo-remote",
        json!({ "destination": shown_destination(&app, "demo-remote"), "enabled": true, "roots": ["/srv"] }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let before = catalog_rev(&app);
    for path in ["/srv/other-user", "/srv"] {
        let (s, v) = api(&app, &c, &csrf, "/api/records", remote_card(&app, path)).await;
        assert_eq!(s, 422, "{path}: {v}");
        assert_eq!(v["checker_step"], 2, "{path}: {v}");
        assert_eq!(v["checker_class"], "backup_path_home", "{path}: {v}");
        let want = if path == "/srv" {
            "is or contains the home directory \"/srv/gone\""
        } else {
            "is or contains the home directory \"/srv/other-user\""
        };
        assert!(v["error"].as_str().unwrap().contains(want), "{v}");
    }
    assert_eq!(catalog_rev(&app), before);
    // A path beside the home passes step 2 (and stops at the upstream).
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/records",
        remote_card(&app, "/srv/app"),
    )
    .await;
    assert_eq!(s, 422, "{v}");
    assert_eq!(v["checker_step"], 3, "{v}");
    // Homes the record does not know refuse every backup path.
    std::fs::remove_file(fake_home(&app).join("probe/passwd")).unwrap();
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/capability",
        json!({}),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/records",
        remote_card(&app, "/srv/app"),
    )
    .await;
    assert_eq!(s, 422, "{v}");
    assert_eq!(v["checker_step"], 2, "{v}");
    assert_eq!(v["checker_class"], "backup_path_home", "{v}");
}

/// A local host's first record comes from a re-check (it has no host key
/// to enrol): its account is the desk's own, with no key, and the wrapper's
/// fixed path is read in the desk's own process. Nothing installs the
/// wrapper on a machine that runs these tests (it does not exist before
/// PLAN Task 27 Part B), so its path reads as absent.
#[tokio::test]
async fn local_host_recheck_records_its_account_and_absent_wrapper() {
    let now = t0().timestamp();
    let transport = ud_adapters::transport::FakeTransport::new(move |_, argv| {
        let out = |s: &str, code: i32| {
            Ok(ud_adapters::transport::CmdOutput {
                code: Some(code),
                stdout: s.into(),
                stderr: String::new(),
                program_path: None,
            })
        };
        let a: Vec<&str> = argv.iter().map(String::as_str).collect();
        match a.as_slice() {
            ["id", "-un"] => out("update-desk\n", 0),
            ["test", "-d", "/run/systemd/system"] => out("", 1),
            ["getent", "passwd"] => out("update-desk:x:990:990::/var/lib/update-desk:/bin/sh\n", 0),
            ["date", "-u", "+%s"] => out(&format!("{now}\n"), 0),
            _ => Err(ud_adapters::transport::TransportError::NotFound),
        }
    });
    let (app, c, csrf) = owner(Options {
        pi_updates: true,
        transport: Some(Arc::new(transport)),
        ..Options::default()
    })
    .await;
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-local/capability",
        json!({}),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(
        (v["enrolment_rev"].as_i64(), v["new_revision"].as_bool()),
        (Some(1), Some(true))
    );
    let e = app
        .store
        .host_enrolment("demo-local")
        .unwrap()
        .unwrap()
        .enrolment;
    assert_eq!(e.destination, ud_core::enrolment::Destination::Local);
    assert_eq!(e.host_key, None);
    assert_eq!(e.accounts.len(), 1);
    let a = &e.accounts[0];
    assert_eq!(
        (
            a.name.as_str(),
            a.dedicated,
            a.login_key_id.as_str(),
            a.user_manager
        ),
        ("update-desk", true, "local", false)
    );
    // No systemd: no user manager is asked for.
    assert!(!e.capability.systemd);
    assert_eq!(e.capability.wrapper, None);
    assert_eq!(
        e.account_homes,
        Some(vec!["/var/lib/update-desk".to_owned()])
    );
    if cfg!(target_os = "linux") {
        // Read in process: nothing is at the wrapper's fixed path here.
        assert_eq!(v["capability"]["wrapper"], "absent", "{v}");
        assert_eq!(v["capability"]["paths_read"], true, "{v}");
        let (_, html) = page(&app, &c, "/monitoring").await;
        assert!(!html.contains("dpkg-repack not read"), "{html}");
    } else {
        common::skip::report(
            "the in-process wrapper and path reads",
            "they are read in process on Linux only",
        );
    }
}

/// Review P348 finding 2 (PLAN Task 33 Batch 6): a re-check whose machine
/// id read fails, followed by a clock read that fails the probe, leaves the
/// host's machine unknown: the earlier *different* reading does not stay in
/// force because nothing was published.
#[tokio::test]
async fn a_failed_recheck_leaves_the_machine_unknown() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let now = t0().timestamp();
    let failing = Arc::new(AtomicBool::new(false));
    let fails = failing.clone();
    let transport = ud_adapters::transport::FakeTransport::new(move |_, argv| {
        let out = |s: &str, code: i32| {
            Ok(ud_adapters::transport::CmdOutput {
                code: Some(code),
                stdout: s.into(),
                stderr: String::new(),
                program_path: None,
            })
        };
        let failing = fails.load(Ordering::SeqCst);
        let a: Vec<&str> = argv.iter().map(String::as_str).collect();
        match a.as_slice() {
            ["id", "-un"] => out("update-desk\n", 0),
            ["test", "-d", "/run/systemd/system"] => out("", 1),
            ["getent", "passwd"] => out("update-desk:x:990:990::/var/lib/update-desk:/bin/sh\n", 0),
            ["cat", "/etc/machine-id"] if failing => out("", 1),
            ["cat", "/etc/machine-id"] => out("0123456789abcdef0123456789abcdef\n", 0),
            ["date", "-u", "+%s"] if failing => out("", 1),
            ["date", "-u", "+%s"] => out(&format!("{now}\n"), 0),
            _ => Err(ud_adapters::transport::TransportError::NotFound),
        }
    });
    let (app, c, csrf) = owner(Options {
        pi_updates: true,
        transport: Some(Arc::new(transport)),
        ..Options::default()
    })
    .await;
    let machine = || app.store.desk_machine("demo-local", false).unwrap();
    let (s, v) = recheck_raw(&app, &c, &csrf, "demo-local").await;
    assert_eq!(s, 200, "{v}");
    ud_store::desk_machine_id().expect("the desk's machine id");
    assert_eq!(machine(), ud_core::identity::DeskMachine::Different);
    failing.store(true, Ordering::SeqCst);
    let (s, v) = recheck_raw(&app, &c, &csrf, "demo-local").await;
    assert_ne!(s, 200, "{v}");
    assert_eq!(machine(), ud_core::identity::DeskMachine::Unknown);
    failing.store(false, Ordering::SeqCst);
    let (s, v) = recheck_raw(&app, &c, &csrf, "demo-local").await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(machine(), ud_core::identity::DeskMachine::Different);
}

/// The generation guarding a failed re-check's
/// invalidation is the host's own. `demo-remote`'s re-check is held at its
/// clock read and then fails. (a) Meanwhile `demo-local`'s re-check
/// publishes: `demo-remote` still ends *unknown*. (b) Meanwhile
/// `demo-remote`'s own second re-check publishes: that newer identity
/// survives the older failure.
#[tokio::test]
async fn a_failed_recheck_is_guarded_by_its_own_hosts_generation() {
    use ud_core::identity::DeskMachine;
    let now = t0().timestamp();
    let local = ud_adapters::transport::FakeTransport::new(move |_, argv| {
        let out = |s: &str, code: i32| {
            Ok(ud_adapters::transport::CmdOutput {
                code: Some(code),
                stdout: s.into(),
                stderr: String::new(),
                program_path: None,
            })
        };
        let a: Vec<&str> = argv.iter().map(String::as_str).collect();
        match a.as_slice() {
            ["id", "-un"] => out("update-desk\n", 0),
            ["test", "-d", "/run/systemd/system"] => out("", 1),
            ["getent", "passwd"] => out("update-desk:x:990:990::/var/lib/update-desk:/bin/sh\n", 0),
            ["cat", "/etc/machine-id"] => out("fedcba9876543210fedcba9876543210\n", 0),
            ["date", "-u", "+%s"] => out(&format!("{now}\n"), 0),
            _ => Err(ud_adapters::transport::TransportError::NotFound),
        }
    });
    let (app, c, csrf) = owner(Options {
        transport: Some(Arc::new(local)),
        ..pi_ssh()
    })
    .await;
    host_with_logins(&app, &c, &csrf, false).await;
    fake_probe_host(&app, PASSWD, &["deploy"]);
    let probe = fake_home(&app).join("probe");
    std::fs::write(
        probe.join("machine-id"),
        "0123456789abcdef0123456789abcdef\n",
    )
    .unwrap();
    assert_eq!(enroll(&app, &c, &csrf).await.0, 200);
    let machine = |id: &str| app.store.desk_machine(id, false).unwrap();
    let (s, v) = recheck_raw(&app, &c, &csrf, "demo-remote").await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(machine("demo-remote"), DeskMachine::Different);
    let failed_while = |name: &'static str| {
        let probe = probe.clone();
        let (app, c, csrf) = (&app, &c, &csrf);
        async move {
            for f in ["held-date", "release-date", "fail-date"] {
                let _ = std::fs::remove_file(probe.join(f));
            }
            std::fs::write(probe.join("hold-date"), "").unwrap();
            let ((s, v), ()) = tokio::join!(recheck_raw(app, c, csrf, "demo-remote"), async {
                wait_for(&probe.join("held-date")).await;
                let (s, v) = recheck_raw(app, c, csrf, name).await;
                assert_eq!(s, 200, "{name}: {v}");
                std::fs::write(probe.join("fail-date"), "no clock\n").unwrap();
                std::fs::write(probe.join("release-date"), "").unwrap();
            });
            assert_ne!(s, 200, "{name}: {v}");
        }
    };
    failed_while("demo-local").await;
    assert_eq!(machine("demo-local"), DeskMachine::Different);
    assert_eq!(
        machine("demo-remote"),
        DeskMachine::Unknown,
        "another host's publication"
    );
    std::fs::remove_file(probe.join("fail-date")).unwrap();
    let (s, v) = recheck_raw(&app, &c, &csrf, "demo-remote").await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(machine("demo-remote"), DeskMachine::Different);
    failed_while("demo-remote").await;
    assert_eq!(
        machine("demo-remote"),
        DeskMachine::Different,
        "its own newer publication"
    );
}

async fn recheck_raw(app: &App, c: &reqwest::Client, csrf: &str, id: &str) -> (u16, Value) {
    api(
        app,
        c,
        csrf,
        &format!("/api/hosts/{id}/capability"),
        json!({}),
    )
    .await
}

async fn put_roots(app: &App, c: &reqwest::Client, csrf: &str, roots: Value) -> (u16, Value) {
    let (s, v, _) = call(
        app,
        c,
        csrf,
        Method::PUT,
        "/api/discovery/hosts/demo-remote",
        json!({ "destination": shown_destination(app, "demo-remote"), "enabled": true, "roots": roots }),
    )
    .await;
    (s, v)
}

fn roots_of(app: &App, id: &str) -> (i64, Vec<String>) {
    let e = app.store.host_enrolment(id).unwrap().unwrap();
    (e.rev, e.enrolment.exploration_roots)
}

/// Review P142-C1: a slow re-check cannot bring back roots the owner
/// narrowed while it ran. The fake host holds the re-check's last probe
/// command while a discovery save narrows the roots; the re-check is
/// then refused, and the narrower roots stay.
#[tokio::test]
async fn slow_recheck_cannot_restore_narrowed_roots() {
    let (app, c, csrf) = owner(pi_ssh()).await;
    host_with_logins(&app, &c, &csrf, false).await;
    fake_probe_host(&app, PASSWD, &["deploy"]);
    assert_eq!(enroll(&app, &c, &csrf).await.0, 200);
    assert_eq!(
        put_roots(&app, &c, &csrf, json!(["/srv", "/opt/tools"]))
            .await
            .0,
        200
    );
    assert_eq!(roots_of(&app, "demo-remote").0, 2);
    let probe = fake_home(&app).join("probe");
    std::fs::write(probe.join("hold-date"), "").unwrap();
    let ((s, v), ()) = tokio::join!(recheck_raw(&app, &c, &csrf, "demo-remote"), async {
        wait_for(&probe.join("held-date")).await;
        // Narrowed meanwhile: its own re-check is not held.
        let (s, v) = put_roots(&app, &c, &csrf, json!(["/srv"])).await;
        assert_eq!(s, 200, "{v}");
        std::fs::write(probe.join("release-date"), "").unwrap();
    });
    assert_eq!(s, 409, "{v}");
    assert!(
        v["error"].as_str().unwrap().contains("Re-check it again"),
        "{v}"
    );
    assert_eq!(roots_of(&app, "demo-remote"), (3, vec!["/srv".to_owned()]));
    // Not retried: a new re-check keeps the narrower roots.
    assert_eq!(recheck(&app, &c, &csrf).await, (3, false));

    // Enrolment's confirmation is guarded the same way.
    std::fs::remove_file(probe.join("held-date")).unwrap();
    std::fs::remove_file(probe.join("release-date")).unwrap();
    std::fs::write(probe.join("hold-date"), "").unwrap();
    let ((s, v), ()) = tokio::join!(enroll(&app, &c, &csrf), async {
        wait_for(&probe.join("held-date")).await;
        let (s, v) = put_roots(&app, &c, &csrf, json!(["/srv/narrow"])).await;
        assert_eq!(s, 200, "{v}");
        std::fs::write(probe.join("release-date"), "").unwrap();
    });
    assert_eq!(s, 409, "{v}");
    assert!(
        v["error"].as_str().unwrap().contains("Enrol it again"),
        "{v}"
    );
    assert_eq!(
        roots_of(&app, "demo-remote"),
        (4, vec!["/srv/narrow".to_owned()])
    );
}

/// Review P142-C2: a re-check probes only through the key it recorded.
/// `demo-twin` shares `demo-remote`'s destination; enrolling its new key
/// replaces the shared trusted key while `demo-remote`'s re-check is held:
/// the re-check's later probe commands meet the new key and are refused,
/// and nothing is recorded against the old fingerprint. `demo-remote` then
/// shares the twin's key, so the twin's enrolment again is refused as a
/// duplicate, and so is a re-check of `demo-remote` at its write.
#[tokio::test]
async fn recheck_probes_only_through_the_recorded_key() {
    let (app, c, csrf) = owner(Options {
        record_trusted: true,
        ..pi_ssh()
    })
    .await;
    host_with_logins(&app, &c, &csrf, false).await;
    let identity = login_identity(&app, "deploy_ed25519", KEY_C);
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts",
        json!({
            "expected_rev": catalog_rev(&app),
            "id": "demo-twin", "name": "Demo twin", "transport": "ssh",
            "user": "deploy", "host": "demo-remote.example", "port": 22,
            "identity": identity,
        }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    fake_probe_host(&app, PASSWD, &["deploy"]);
    assert_eq!(enroll(&app, &c, &csrf).await.0, 200);
    let probe = fake_home(&app).join("probe");
    std::fs::write(probe.join("hold-systemd"), "").unwrap();
    let _ = std::fs::remove_file(fake_home(&app).join("trusted.log"));
    let ((s, v), ()) = tokio::join!(recheck_raw(&app, &c, &csrf, "demo-remote"), async {
        wait_for(&probe.join("held-systemd")).await;
        // The host now presents KEY_B, and the owner enrols it for the twin.
        std::fs::write(fake_home(&app).join("server_key"), KEY_B).unwrap();
        let (s, v) = enroll_host(&app, &c, &csrf, "demo-twin").await;
        assert_eq!(s, 200, "{v}");
        assert!(known_hosts(&app).contains(KEY_B.split(' ').nth(1).unwrap()));
        assert!(app.store.machine_conflict("demo-remote").unwrap());
        assert!(app.store.machine_conflict("demo-twin").unwrap());
        std::fs::write(probe.join("release-systemd"), "").unwrap();
    });
    assert_eq!(s, 502, "{v}");
    assert_eq!(v["error_class"], "host_key", "{v}");
    // Nothing of the re-check is recorded. `demo-remote` met another key
    // through the twin (review P418): its latest revision names it and holds
    // none of the old machine's facts; its first stays as history.
    let e = app.store.host_enrolment("demo-remote").unwrap().unwrap();
    assert_eq!(e.rev, 2);
    assert_eq!(e.enrolment.host_key.as_deref(), Some(fp(KEY_B).as_str()));
    assert_eq!(e.enrolment.capability.wrapper, None);
    assert_eq!(
        app.store
            .host_enrolment_rev("demo-remote", 1)
            .unwrap()
            .unwrap()
            .enrolment
            .host_key
            .as_deref(),
        Some(fp(KEY_A).as_str())
    );
    // Every connection of the re-check trusted KEY_A alone; the twin's
    // trusted KEY_B alone.
    let log = std::fs::read_to_string(fake_home(&app).join("trusted.log")).unwrap();
    let entries: Vec<&str> = log.split("--\n").filter(|e| !e.is_empty()).collect();
    assert!(!entries.is_empty());
    for t in &entries {
        let t = t.trim();
        assert!(
            t == format!("demo-remote.example {KEY_A}")
                || t == format!("demo-remote.example {KEY_B}"),
            "{t}"
        );
    }
    // The shared key now recorded for both hosts: a re-check of
    // `demo-remote` held while the twin is enrolled again is refused at the
    // write, though every probe met the key it trusted.
    assert_eq!(
        app.store
            .host_key("demo-remote")
            .unwrap()
            .unwrap()
            .fingerprint,
        fp(KEY_B)
    );
    std::fs::write(probe.join("hold-date"), "").unwrap();
    let ((s, v), ()) = tokio::join!(recheck_raw(&app, &c, &csrf, "demo-remote"), async {
        wait_for(&probe.join("held-date")).await;
        let (s, v) = enroll_host(&app, &c, &csrf, "demo-twin").await;
        assert_eq!(s, 422, "{v}");
        assert!(v["error"].as_str().unwrap().contains("demo-remote"), "{v}");
        std::fs::write(probe.join("release-date"), "").unwrap();
    });
    assert_eq!(s, 422, "{v}");
    assert!(v["error"].as_str().unwrap().contains("demo-twin"), "{v}");
    assert_eq!(
        app.store
            .host_enrolment("demo-remote")
            .unwrap()
            .unwrap()
            .rev,
        2
    );
    // PLAN Task 33 Batch 2 (DESIGN 15.2.5): unhindered, the re-check
    // would record the key the twin's enrolment already holds: one machine
    // enrolled as two hosts, refused as a duplicate, naming the twin, and
    // nothing is recorded.
    let (s, v) = recheck_raw(&app, &c, &csrf, "demo-remote").await;
    assert_eq!(s, 422, "{v}");
    assert!(v["error"].as_str().unwrap().contains("demo-twin"), "{v}");
    let e = app.store.host_enrolment("demo-remote").unwrap().unwrap();
    assert_eq!(e.rev, 2);
}

/// Review P142-C4: a user manager that answers without lingering does
/// not count; lingering turned on later does.
#[tokio::test]
async fn user_manager_without_lingering_does_not_count() {
    let (app, c, csrf) = owner(pi_ssh()).await;
    host_with_logins(&app, &c, &csrf, true).await;
    fake_probe_host(&app, PASSWD, &["deploy"]);
    let probe = fake_home(&app).join("probe");
    // `demo`'s manager answers; lingering is off.
    std::fs::write(probe.join("manager-demo"), "").unwrap();
    assert_eq!(enroll(&app, &c, &csrf).await.0, 200);
    let e = app.store.host_enrolment("demo-remote").unwrap().unwrap();
    assert!(!e.enrolment.account("demo").unwrap().user_manager);
    assert!(e.enrolment.account("deploy").unwrap().user_manager);
    let calls = probe_calls(&app);
    assert!(
        calls.iter().any(|c| c.starts_with("demo ")
            && c.ends_with("'loginctl' 'show-user' '--property=Linger' '--value' 'demo'")),
        "{calls:?}"
    );
    std::fs::write(probe.join("linger-demo"), "").unwrap();
    assert_eq!(recheck(&app, &c, &csrf).await, (2, true));
    let e = app.store.host_enrolment("demo-remote").unwrap().unwrap();
    assert!(e.enrolment.account("demo").unwrap().user_manager);
}

/// Review P142-C4: a home holding a saved secret leaves the homes unknown
/// and is stored, shown and returned nowhere.
#[tokio::test]
async fn home_with_a_saved_secret_is_never_stored() {
    const SECRET: &str = "SyntheticHomeSecret4242";
    let (app, c, csrf) = owner(pi_ssh()).await;
    app.state
        .redactor()
        .add(ud_core::redact::SecretMatcher::new(SECRET));
    host_with_logins(&app, &c, &csrf, false).await;
    fake_probe_host(
        &app,
        &format!("{PASSWD}leaky:x:1010:1010::/srv/{SECRET}:/bin/sh\n"),
        &["deploy"],
    );
    let (s, v) = enroll(&app, &c, &csrf).await;
    assert_eq!(s, 200, "{v}");
    assert!(!v.to_string().contains(SECRET), "{v}");
    assert_eq!(v["capability"]["account_homes"], Value::Null, "{v}");
    let e = app.store.host_enrolment("demo-remote").unwrap().unwrap();
    assert_eq!(e.enrolment.account_homes, None);
    let raw = rusqlite_content(&app);
    assert!(!raw.contains(SECRET));
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(!html.contains(SECRET));
    assert!(html.contains("account homes not known"), "{html}");
}

/// Every stored enrolment revision's content, read from the database file.
fn rusqlite_content(app: &App) -> String {
    let c = rusqlite::Connection::open(app.dir.path().join("state/desk.db")).unwrap();
    c.query_row(
        "SELECT coalesce(group_concat(content_json, ''), '') FROM host_enrolments",
        [],
        |r| r.get(0),
    )
    .unwrap()
}

/// Review P142-C4: without the switch, per-user logins already saved in
/// the host card are kept by a host edit, whatever the request says.
#[tokio::test]
async fn saved_logins_kept_without_the_switch() {
    let (app, c, csrf) = owner(Options {
        fake_ssh: true,
        ..Options::default()
    })
    .await;
    // A host card with a per-user login, as an import (or a desk run with
    // the switch) saved it.
    let (rev, cat) = app.store.current_catalog().unwrap().unwrap();
    let mut src = cat.to_sources();
    let mut hosts: toml::Table = src.hosts.parse().unwrap();
    for h in hosts["host"].as_array_mut().unwrap() {
        if h["id"].as_str() == Some("demo-remote") {
            let mut a = toml::Table::new();
            a.insert("user".into(), "demo".into());
            a.insert("identity".into(), "/srv/keys/demo_ed25519".into());
            h.as_table_mut()
                .unwrap()
                .insert("account".into(), toml::Value::Array(vec![a.into()]));
        }
    }
    src.hosts = toml::to_string(&hosts).unwrap();
    let reg = ud_core::templates::ProbeRegistry::builtin();
    let cat = ud_core::catalog::Catalog::from_sources(&src, &reg).unwrap();
    app.store
        .save_catalog(&cat, ud_store::Actor::Owner, rev)
        .unwrap();
    let logins = |app: &App| -> Vec<(String, Option<String>)> {
        let (_, cat) = app.store.current_catalog().unwrap().unwrap();
        cat.host("demo-remote")
            .unwrap()
            .accounts
            .iter()
            .map(|a| {
                (
                    a.user.clone(),
                    a.identity.as_ref().map(|p| p.display().to_string()),
                )
            })
            .collect()
    };
    let want = vec![("demo".to_owned(), Some("/srv/keys/demo_ed25519".to_owned()))];
    assert_eq!(logins(&app), want);
    for accounts in [None, Some(json!([])), Some(json!([{ "user": "other" }]))] {
        let mut body = json!({
            "expected_rev": catalog_rev(&app),
            "id": "demo-remote", "name": "Demo remote edited", "transport": "ssh",
            "user": "deploy", "host": "demo-remote.example", "port": 22,
            "identity": "/srv/update-desk/ssh/demo-remote_ed25519",
        });
        if let Some(a) = accounts {
            body["accounts"] = a;
        }
        let (s, v) = api(&app, &c, &csrf, "/api/hosts", body).await;
        assert_eq!(s, 200, "{v}");
        assert_eq!(logins(&app), want);
    }
}

/// Every byte of the desk's database files, as text.
fn database_bytes(app: &App) -> String {
    let mut all = Vec::new();
    for name in ["desk.db", "desk.db-wal", "desk.db-journal"] {
        if let Ok(b) = std::fs::read(app.dir.path().join("state").join(name)) {
            all.extend(b);
        }
    }
    String::from_utf8_lossy(&all).into_owned()
}

/// Review P143-C1: when `ssh` fails on a login probe (exit 255), its last
/// stderr line, here synthetic private diagnostic text, never reaches the
/// response, the page or the database: enrolment's quoting and identity
/// probes, the capability probe's own login and a per-user login, and a
/// re-check, each answer with their class and a fixed message.
#[tokio::test]
async fn login_probe_failures_never_show_ssh_text() {
    const DIAG: &str = "debug1: private diagnostic SyntheticDiagText42 at 198.51.100.7";
    // (failing command, enrol first?, expected class, expected message)
    let cases = [
        (
            "fail-printf",
            false,
            "connect",
            "Could not connect to the host.",
        ),
        (
            "fail-idun-deploy",
            false,
            "connect",
            "Could not connect to the host.",
        ),
        (
            "fail-idun-demo",
            false,
            "capability",
            "the login of demo did not answer",
        ),
        (
            "fail-date",
            false,
            "connect",
            "Could not connect to the host.",
        ),
        (
            "fail-date",
            true,
            "connect",
            "Could not connect to the host.",
        ),
        // A re-check runs no identity probe: these fail the capability
        // probe's own logins directly (review P144-C1).
        (
            "fail-idun-deploy",
            true,
            "connect",
            "Could not connect to the host.",
        ),
        (
            "fail-idun-demo",
            true,
            "capability",
            "the login of demo did not answer",
        ),
    ];
    for (file, recheck_it, class, message) in cases {
        let (app, c, csrf) = owner(pi_ssh()).await;
        host_with_logins(&app, &c, &csrf, true).await;
        fake_probe_host(&app, PASSWD, &["deploy"]);
        let probe = fake_home(&app).join("probe");
        let (s, v) = if recheck_it {
            assert_eq!(enroll(&app, &c, &csrf).await.0, 200, "{file}");
            std::fs::write(probe.join(file), format!("{DIAG}\n")).unwrap();
            recheck_raw(&app, &c, &csrf, "demo-remote").await
        } else {
            std::fs::write(probe.join(file), format!("{DIAG}\n")).unwrap();
            enroll(&app, &c, &csrf).await
        };
        assert_eq!(s, 502, "{file}: {v}");
        assert_eq!(v["error_class"], class, "{file}: {v}");
        assert_eq!(v["error"], message, "{file}: {v}");
        // The command did fail as `ssh` would.
        assert!(!probe_calls(&app).is_empty(), "{file}: the probe never ran");
        for leak in ["SyntheticDiagText42", "debug1", "198.51.100.7"] {
            assert!(!v.to_string().contains(leak), "{file}: {v}");
            let (_, html) = page(&app, &c, "/monitoring").await;
            assert!(!html.contains(leak), "{file}: the page shows {leak}");
            assert!(
                !database_bytes(&app).contains(leak),
                "{file}: {leak} reached the database"
            );
        }
        // Nothing was published by a failed enrolment; a failed re-check
        // keeps the first record.
        let rev = app
            .store
            .host_enrolment("demo-remote")
            .unwrap()
            .map(|e| e.rev);
        assert_eq!(rev, recheck_it.then_some(1), "{file}");
    }
}

/// Review P143-C2: a re-check whose recorded fingerprint is no longer in
/// the desk's `known_hosts` is refused (409) before any probe connects,
/// and nothing persisted changes.
#[tokio::test]
async fn recheck_refused_before_probing_when_the_recorded_key_is_gone() {
    let (app, c, csrf) = owner(pi_ssh()).await;
    host_with_logins(&app, &c, &csrf, true).await;
    fake_probe_host(&app, PASSWD, &["deploy"]);
    assert_eq!(enroll(&app, &c, &csrf).await.0, 200);
    // The desk's `known_hosts` now trusts another key for the destination.
    let kh = app.dir.path().join("state/ssh/known_hosts");
    std::fs::write(&kh, format!("demo-remote.example {KEY_B}\n")).unwrap();
    let persisted = || {
        (
            app.store.host_enrolment("demo-remote").unwrap(),
            app.store.host_key("demo-remote").unwrap(),
            app.store.host_identity("demo-remote").unwrap(),
            catalog_rev(&app),
            std::fs::read_to_string(&kh).unwrap(),
        )
    };
    let before = persisted();
    let (ssh_before, probe_before) = (ssh_calls(&app).len(), probe_calls(&app).len());
    let (s, v) = recheck_raw(&app, &c, &csrf, "demo-remote").await;
    assert_eq!(s, 409, "{v}");
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .contains("not the one recorded; nothing was probed"),
        "{v}"
    );
    assert_eq!(ssh_calls(&app).len(), ssh_before, "ssh connected");
    assert_eq!(probe_calls(&app).len(), probe_before, "a probe ran");
    assert_eq!(persisted(), before);
    // An empty `known_hosts` is refused the same way, and stays empty
    // (review P144-C2).
    std::fs::write(&kh, "").unwrap();
    let before = persisted();
    assert_eq!(before.4, "");
    let (s, v) = recheck_raw(&app, &c, &csrf, "demo-remote").await;
    assert_eq!(s, 409, "{v}");
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .contains("not the one recorded; nothing was probed"),
        "{v}"
    );
    assert_eq!(ssh_calls(&app).len(), ssh_before, "ssh connected");
    assert_eq!(probe_calls(&app).len(), probe_before, "a probe ran");
    assert_eq!(persisted(), before);
    assert_eq!(std::fs::read_to_string(&kh).unwrap(), "");
}

/// PLAN Task 33 item 6 (DESIGN 3.7.0): the owner's **Stage** stages the
/// control login's helper, then each enrolled per-user account's through
/// that account's own login once its checks pass, records it, and forgets
/// every other account's row, a departed one included. A check that fails
/// later (the machine answers with another id) stages nothing for the
/// account, answers why, and forgets its row.
#[tokio::test]
async fn stage_stages_each_enrolled_accounts_own_helper_after_its_checks() {
    let builds = tempfile::tempdir().unwrap();
    let build = b"#!/bin/sh\nexit 0\n".to_vec();
    std::fs::write(builds.path().join("ud-read-helper-linux-x86_64"), &build).unwrap();
    let (app, c, csrf) = owner(Options {
        helpers: Some(builds.path().to_owned()),
        ..pi_ssh()
    })
    .await;
    host_with_logins(&app, &c, &csrf, true).await;
    fake_probe_host(&app, PASSWD, &["deploy"]);
    let probe = fake_home(&app).join("probe");
    std::fs::write(
        probe.join("machine-id"),
        "0123456789abcdef0123456789abcdef\n",
    )
    .unwrap();
    std::fs::write(probe.join("uid-demo"), "1002\n").unwrap();
    std::fs::write(probe.join("run-others"), "").unwrap();
    let (s, v) = enroll(&app, &c, &csrf).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(
        app.store.desk_machine("demo-remote", false).unwrap(),
        ud_core::identity::DeskMachine::Different
    );
    let departed = ud_store::ReadHelper {
        host: "demo-remote".into(),
        platform: "linux-x86_64".into(),
        sha256: "f".repeat(64),
        path: "/home/gone/.cache/update-desk/helper/f/ud-read-helper".into(),
        hash_program: "sha256sum".into(),
        staged_at: t0(),
    };
    rusqlite::Connection::open(app.dir.path().join("state/desk.db"))
        .unwrap()
        .execute(
            "INSERT INTO account_read_helpers(host_id, account, platform, sha256, path,
                 hash_program, staged_at)
             VALUES (?1, 'gone', ?2, ?3, ?4, ?5, '2026-10-22T10:00:00.000000Z')",
            [
                &departed.host,
                &departed.platform,
                &departed.sha256,
                &departed.path,
                &departed.hash_program,
            ],
        )
        .unwrap();
    let stage = || {
        api(
            &app,
            &c,
            &csrf,
            "/api/hosts/demo-remote/read-helper",
            json!({}),
        )
    };
    let (s, v) = stage().await;
    if std::env::consts::ARCH != "x86_64" {
        assert_eq!(s, 422, "{v}");
        common::skip::report(
            "the staging of an account's read helper",
            "only an x86-64 build of it is provided, and this machine is not x86-64",
        );
        return;
    }
    assert_eq!(s, 200, "{v}");
    let control = app.store.read_helper("demo-remote").unwrap().unwrap();
    assert_eq!(
        v["accounts"],
        json!([{ "account": "demo", "sha256": control.sha256 }]),
        "{v}"
    );
    let rows = app.store.account_read_helpers("demo-remote").unwrap();
    assert_eq!(
        rows.iter().map(|(a, _)| a.as_str()).collect::<Vec<_>>(),
        ["demo"]
    );
    assert_eq!(rows[0].1.sha256, control.sha256);
    let staged = fake_home(&app)
        .join(".cache/update-desk/helper")
        .join(&control.sha256)
        .join("ud-read-helper");
    assert_eq!(rows[0].1.path, staged.to_str().unwrap());
    let calls = probe_calls(&app);
    let as_demo = |needle: &str| {
        calls
            .iter()
            .any(|c| c.starts_with("demo ") && c.contains(needle))
    };
    assert!(as_demo("'id' '-u'"), "{calls:?}");
    assert!(as_demo("'sh' '-c'"), "{calls:?}");
    assert!(
        calls
            .iter()
            .filter(|c| c.contains("/etc/machine-id") || c.contains("'getent' 'passwd'"))
            .all(|c| c.starts_with("deploy ")),
        "{calls:?}"
    );
    std::fs::write(
        probe.join("machine-id"),
        "fedcba9876543210fedcba9876543210\n",
    )
    .unwrap();
    std::fs::remove_file(fake_home(&app).join("probe.log")).unwrap();
    let (s, v) = stage().await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["accounts"][0]["account"], "demo", "{v}");
    assert!(v["accounts"][0]["refused"].is_string(), "{v}");
    assert!(
        app.store
            .account_read_helpers("demo-remote")
            .unwrap()
            .is_empty()
    );
    let calls = probe_calls(&app);
    assert!(!calls.iter().any(|c| c.starts_with("demo ")), "{calls:?}");
}

/// What the account `demo`'s own login was asked in [`account_rechecks`]:
/// each command, and each read helper request (as JSON).
#[derive(Debug, Default)]
struct AccountAsked {
    commands: Vec<Vec<String>>,
    helper: Vec<String>,
    verdicts: Vec<String>,
}

/// The install root, with an npm package's version file, in the home
/// [`account_rechecks`] gives `demo`, made if missing.
fn demo_root(app: &App) -> std::path::PathBuf {
    let home = app.dir.path().join("homes/demo");
    let root = home.join(".npm-global");
    std::fs::create_dir_all(root.join("lib/node_modules/demo-tool")).unwrap();
    std::fs::write(
        root.join("lib/node_modules/demo-tool/package.json"),
        r#"{"version":"1.0.0"}"#,
    )
    .unwrap();
    std::fs::canonicalize(root).unwrap()
}

/// A card whose install root is in `demo`'s home, re-checked by the
/// owner and by the schedule on `app`'s `demo-remote` (the checker's
/// `prepare` and `run_prepared`, each card named with `tag`), through a fake host whose machine id is
/// `machine` and whose `demo` is the account running the tests. Returns
/// what `demo`'s login was asked and whether the root was read.
async fn account_rechecks(app: &App, machine: &str, tag: &str) -> (AccountAsked, bool) {
    use std::os::unix::fs::MetadataExt as _;
    use ud_adapters::transport::{CmdOutput, FakeTransport, FixedEnv};
    let root = demo_root(app);
    let home = root.parent().unwrap().to_owned();
    let uid = std::fs::metadata(&home).unwrap().uid();
    let h = home.display().to_string();
    let control = uid.wrapping_add(1);
    let passwd = format!(
        "deploy:x:{control}:{control}::/home/deploy:/bin/sh\ndemo:x:{uid}:{uid}::{h}:/bin/sh\n"
    );
    let sha = app
        .store
        .read_helper("demo-remote")
        .unwrap()
        .map(|r| r.sha256)
        .unwrap_or_default();
    let machine = machine.to_owned();
    let asked = Arc::new(std::sync::Mutex::new(AccountAsked::default()));
    let (log, input_log) = (asked.clone(), asked.clone());
    let who = |spec: &ud_core::hosts::HostSpec| match &spec.transport {
        ud_core::hosts::Transport::Ssh { user, .. } => user.clone(),
        ud_core::hosts::Transport::Local => "update-desk".to_owned(),
    };
    let transport = FakeTransport::new(move |spec, argv| {
        let me = who(spec);
        if me == "demo" {
            log.lock().unwrap().commands.push(argv.to_vec());
        }
        let out = |s: String| {
            Ok(CmdOutput {
                code: Some(0),
                stdout: s,
                stderr: String::new(),
                program_path: None,
            })
        };
        let a: Vec<&str> = argv.iter().map(String::as_str).collect();
        match a.as_slice() {
            ["id", "-un"] => out(format!("{me}\n")),
            ["id", "-u"] => out(format!("{}\n", if me == "demo" { uid } else { control })),
            ["cat", "/etc/machine-id"] => out(format!("{machine}\n")),
            ["getent", "passwd", ..] => out(passwd.clone()),
            ["sha256sum", ..] => out(format!("{sha} *x\n")),
            _ => out(String::new()),
        }
    })
    .with_input_handler(move |spec, _argv, input| {
        let req: ud_read::Request = serde_json::from_slice(input).unwrap();
        if who(spec) == "demo" {
            input_log
                .lock()
                .unwrap()
                .helper
                .push(serde_json::to_string(&req).unwrap());
        }
        Ok(CmdOutput {
            code: Some(0),
            stdout: serde_json::to_string(&ud_read::serve(&req)).unwrap(),
            stderr: String::new(),
            program_path: None,
        })
    });
    let http = ud_adapters::checker_fetch::CheckerHttp::new().unwrap();
    let installed = ud_adapters::fetch::FixtureFetch::new();
    let endpoints = ud_adapters::upstream::Endpoints::default();
    let env = FixedEnv::standard(None);
    let redact = |s: &str| s.to_owned();
    let deps = ud_adapters::checker::CheckerDeps {
        transport: &transport,
        upstream: &http,
        installed_fetch: &installed,
        endpoints: &endpoints,
        env: &env,
        timeout: Duration::from_secs(10),
        redact: &redact,
        stats: None,
        command: None,
        wrapper: None,
    };
    let spec = app
        .store
        .current_catalog()
        .unwrap()
        .unwrap()
        .1
        .host("demo-remote")
        .cloned()
        .unwrap();
    let r = root.display();
    let mut read = false;
    for (n, origin) in [
        ud_store::CardCheckOrigin::Owner,
        ud_store::CardCheckOrigin::Scheduled,
    ]
    .into_iter()
    .enumerate()
    {
        let card = format!(
            "card_version = 2\nid = \"demo-remote-tool-{tag}-{n}\"\nname = \"Demo tool\"\nkind = \"app\"\nhost = \"demo-remote\"\n\
             [installed]\ntemplate = \"file_version\"\nroot = \"{r}\"\npath = \"lib/node_modules/demo-tool/package.json\"\nparser = {{ kind = \"json_pointer\", pointer = \"/version\" }}\n\
             [upstream]\nadapter = \"npm_registry\"\npackage = \"demo-tool\"\nscheme = \"semver\"\nchannel = \"latest\"\n\
             [update]\nkind = \"npm\"\npackage = \"demo-tool\"\nprefix = \"{r}\"\n\
             [health]\n\
             [backup]\n"
        );
        let mut p = ud_adapters::checker::prepare(
            &app.store,
            &spec,
            &card,
            origin,
            ud_core::checker::Author::Owner,
            app.clock.now_utc(),
        )
        .unwrap()
        .unwrap();
        p.input.evidence.upstream = Some(ud_core::checker::UpstreamRead {
            source: ud_core::evidence::ReadingSource::Desk,
            adapter: "npm_registry".into(),
            target: "given".into(),
            bodies: vec![],
            outcome: ud_core::checker::UpstreamOutcome::Fetched {
                version: Some("1.1.0".into()),
                eligible: Some("1.1.0".into()),
                releases: 1,
                unparsed: 0,
            },
        });
        let (_, input, result) = ud_adapters::checker::run_prepared(&deps, &spec, p).await;
        asked
            .lock()
            .unwrap()
            .verdicts
            .push(format!("{:?}", result.verdict));
        read |= input.evidence.installed.as_ref().is_some_and(|i| {
            i.outcome
                == ud_core::checker::InstalledOutcome::Version {
                    version: "1.0.0".into(),
                }
        });
    }
    let asked = std::mem::take(&mut *asked.lock().unwrap());
    (asked, read)
}

/// Stage publishes the binding it checked. A
/// capability re-check that publishes another machine id for the host
/// (the same key: a re-image) while Stage waits on the account's `id -u`
/// leaves Stage saving nothing: no helper row is bound to the new
/// machine, and an owner's and a scheduled re-check of a card in the
/// account's home send its login nothing, until Stage runs on the new
/// machine.
#[tokio::test]
async fn stage_saves_nothing_when_the_machine_changes_while_it_stages() {
    let builds = tempfile::tempdir().unwrap();
    let build = b"#!/bin/sh\nexit 0\n".to_vec();
    std::fs::write(builds.path().join("ud-read-helper-linux-x86_64"), &build).unwrap();
    let (app, c, csrf) = owner(Options {
        helpers: Some(builds.path().to_owned()),
        ..pi_ssh()
    })
    .await;
    if std::env::consts::ARCH != "x86_64" {
        common::skip::report(
            "the staging of an account's read helper during a re-check",
            "only an x86-64 build of it is provided, and this machine is not x86-64",
        );
        return;
    }
    host_with_logins(&app, &c, &csrf, true).await;
    fake_probe_host(&app, PASSWD, &["deploy"]);
    let probe = fake_home(&app).join("probe");
    let (a, b) = (
        "0123456789abcdef0123456789abcdef",
        "fedcba9876543210fedcba9876543210",
    );
    std::fs::write(probe.join("machine-id"), format!("{a}\n")).unwrap();
    std::fs::write(probe.join("uid-demo"), "1002\n").unwrap();
    std::fs::write(probe.join("run-others"), "").unwrap();
    let (s, v) = enroll(&app, &c, &csrf).await;
    assert_eq!(s, 200, "{v}");
    let root = demo_root(&app).display().to_string();
    let (s, v) = put_roots(&app, &c, &csrf, json!([root])).await;
    assert_eq!(s, 200, "{v}");
    let stage = || {
        api(
            &app,
            &c,
            &csrf,
            "/api/hosts/demo-remote/read-helper",
            json!({}),
        )
    };
    std::fs::write(probe.join("hold-idu"), "").unwrap();
    let ((s, v), ()) = tokio::join!(stage(), async {
        wait_for(&probe.join("held-idu")).await;
        std::fs::write(probe.join("machine-id"), format!("{b}\n")).unwrap();
        let (s, v) = recheck_raw(&app, &c, &csrf, "demo-remote").await;
        assert_eq!(s, 200, "{v}");
        std::fs::write(probe.join("release-idu"), "").unwrap();
    });
    assert_eq!(
        app.store.current_machine_id("demo-remote").unwrap(),
        ud_core::identity::machine_id_sha256(b),
        "the re-check published the new machine"
    );
    let (asked, read) = account_rechecks(&app, b, "refused").await;
    assert!(asked.helper.is_empty(), "{asked:?}");
    assert!(asked.commands.is_empty(), "{asked:?}");
    assert!(!read);
    let rows = app.store.account_read_helpers("demo-remote").unwrap();
    assert!(
        rows.is_empty(),
        "a helper bound to the new machine: {rows:?}"
    );
    assert_eq!(s, 409, "{v}");
    // Review P417: the new machine keeps none of the old one's roots; the
    // owner saves them for it.
    let (s, v) = put_roots(&app, &c, &csrf, json!([root])).await;
    assert_eq!(s, 200, "{v}");
    let (s, v) = stage().await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["accounts"][0]["account"], "demo", "{v}");
    assert!(v["accounts"][0]["sha256"].is_string(), "{v}");
    let (asked, read) = account_rechecks(&app, b, "staged").await;
    assert!(!asked.helper.is_empty(), "{asked:?}");
    assert!(read, "{asked:?}");
}

/// Saves `demo-remote` at `address` through the host route, its logins
/// as [`host_with_logins`] gave them.
async fn move_host(app: &App, c: &reqwest::Client, csrf: &str, address: &str) {
    let deploy = login_identity(app, "deploy_ed25519", KEY_C);
    let demo = login_identity(app, "demo_ed25519", KEY_B);
    let (s, v) = api(
        app,
        c,
        csrf,
        "/api/hosts",
        json!({
            "expected_rev": catalog_rev(app),
            "id": "demo-remote", "name": "Demo remote", "transport": "ssh",
            "user": "deploy", "host": address, "port": 22,
            "identity": deploy,
            "accounts": [{ "user": "demo", "identity": demo }],
        }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
}

/// DESIGN 2.1 item 13: with every other thing Stage needs kept (the
/// host key, identity and machine, the trusted `known_hosts` entry and
/// the read helper builds, put back as they were after the moves), the
/// withdrawal alone keeps Stage from sending anything after the host is
/// moved away and back, on this build and in a store upgraded from schema
/// 56, where no withdrawal was recorded. A fresh enrolment sends again.
#[tokio::test]
async fn a_withdrawn_enrolment_alone_holds_stage_until_it_is_enrolled_again() {
    let builds = tempfile::tempdir().unwrap();
    std::fs::write(
        builds.path().join("ud-read-helper-linux-x86_64"),
        b"#!/bin/sh\nexit 0\n",
    )
    .unwrap();
    let opts = || Options {
        helpers: Some(builds.path().to_owned()),
        ..pi_ssh()
    };
    for upgraded in [false, true] {
        let (app, c, csrf) = owner(opts()).await;
        host_with_logins(&app, &c, &csrf, true).await;
        fake_probe_host(&app, PASSWD, &["deploy"]);
        let probe = fake_home(&app).join("probe");
        std::fs::write(
            probe.join("machine-id"),
            "0123456789abcdef0123456789abcdef\n",
        )
        .unwrap();
        std::fs::write(probe.join("uid-demo"), "1002\n").unwrap();
        std::fs::write(probe.join("run-others"), "").unwrap();
        let (s, v) = enroll(&app, &c, &csrf).await;
        assert_eq!(s, 200, "{v}");
        let db = app.dir.path().join("state/desk.db");
        let trusted = known_hosts(&app);
        store_common::keep_cleared(&db, "demo-remote");
        move_host(&app, &c, &csrf, "demo-moved.example").await;
        move_host(&app, &c, &csrf, "demo-remote.example").await;
        store_common::restore_cleared(&db, "demo-remote");
        std::fs::write(app.dir.path().join("state/ssh/known_hosts"), &trusted).unwrap();
        let (app, c, csrf) = if upgraded {
            let dir = app.stop().await;
            let raw = rusqlite::Connection::open(dir.path().join("state/desk.db")).unwrap();
            raw.execute_batch("DROP TABLE host_enrolment_withdrawals; PRAGMA user_version = 56;")
                .unwrap();
            drop(raw);
            let app = restart(dir, opts()).await;
            let (_, html) = page(&app, &c, "/monitoring").await;
            let csrf = csrf_of(&html);
            (app, c, csrf)
        } else {
            (app, c, csrf)
        };
        assert!(app.store.host_key("demo-remote").unwrap().is_some());
        assert_eq!(
            app.store.desk_machine("demo-remote", false).unwrap(),
            ud_core::identity::DeskMachine::Different,
            "{upgraded}"
        );
        let stage = || {
            api(
                &app,
                &c,
                &csrf,
                "/api/hosts/demo-remote/read-helper",
                json!({}),
            )
        };
        let before = ssh_calls(&app).len();
        let (s, v) = stage().await;
        assert_eq!(
            ssh_calls(&app).len(),
            before,
            "{upgraded}: {:?}",
            ssh_calls(&app)
        );
        assert_eq!(s, 409, "{upgraded}: {v}");
        let (s, v) = enroll(&app, &c, &csrf).await;
        assert_eq!(s, 200, "{upgraded}: {v}");
        let before = ssh_calls(&app).len();
        let (s, v) = stage().await;
        assert_ne!(s, 409, "{upgraded}: {v}");
        assert!(
            ssh_calls(&app).len() > before,
            "{upgraded}: the fresh enrolment's Stage"
        );
    }
}

/// Review P348 finding 2 (PLAN Task 33 Batch 6, I(c)): an enrolment whose
/// sibling, a host card with the same destination, has an unresolved
/// machine (here its lock quarantined for the owner's decision) is refused
/// before any key is installed: the sibling keeps its trusted key and
/// machine, and the host enrolled gets none.
#[tokio::test]
async fn an_enrolment_beside_an_unresolved_sibling_installs_no_key() {
    let (app, c, csrf) = owner(pi_ssh()).await;
    host_with_logins(&app, &c, &csrf, false).await;
    let identity = login_identity(&app, "deploy_ed25519", KEY_C);
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts",
        json!({
            "expected_rev": catalog_rev(&app),
            "id": "demo-twin", "name": "Demo twin", "transport": "ssh",
            "user": "deploy", "host": "demo-remote.example", "port": 22,
            "identity": identity,
        }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    fake_probe_host(&app, PASSWD, &["deploy"]);
    assert_eq!(enroll(&app, &c, &csrf).await.0, 200);
    let raw = rusqlite::Connection::open(app.dir.path().join("state/desk.db")).unwrap();
    raw.execute(
        "INSERT INTO click_batches(batch_id, click_id, item_count, created_at)
         VALUES ('u-1', 'c-1', 1, '2026-10-22T10:00:00Z')",
        [],
    )
    .unwrap();
    raw.execute(
        "INSERT INTO resource_holds(resource, batch_id, item_id, state, quarantine_gen, since)
         VALUES ('demo-remote/machine', 'u-1', 'demo-item', 'quarantined', 1,
                 '2026-10-22T10:00:00Z')",
        [],
    )
    .unwrap();
    assert!(app.store.host_unresolved("demo-remote").unwrap().is_some());
    std::fs::write(fake_home(&app).join("server_key"), KEY_B).unwrap();
    let (s, v) = enroll_host(&app, &c, &csrf, "demo-twin").await;
    assert_eq!(s, 422, "{v}");
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .contains("shares this destination and its machine is unresolved"),
        "{v}"
    );
    assert!(!known_hosts(&app).contains(KEY_B.split(' ').nth(1).unwrap()));
    assert_eq!(
        app.store
            .host_key("demo-remote")
            .unwrap()
            .map(|k| k.fingerprint),
        Some(fp(KEY_A))
    );
    assert!(app.store.host_key("demo-twin").unwrap().is_none());
    assert!(!app.store.machine_conflict("demo-remote").unwrap());
}

/// Review P421 finding 1: a host enrolled again keeps its bindings only
/// when a fresh read of its machine id is the id recorded for it, with or
/// without `--pi-updates`. Behind the same host key, another id, an id
/// that cannot be read, or no recorded id to compare with is another or
/// an unknown machine: its request key is retired, its open discovery
/// session ends, its network-storage setting resets, its discovery turns
/// off with no roots, and so do a sibling's at the same destination; the
/// answer says so. The same id keeps them all.
#[tokio::test]
async fn an_enrolment_keeps_the_hosts_bindings_only_for_the_machine_it_read() {
    use ud_core::enrolment::{Destination, HostCapability, HostEnrolment};
    const A: &str = "0123456789abcdef0123456789abcdef";
    const B: &str = "fedcba9876543210fedcba9876543210";
    let mut wrong = Vec::new();
    for switch in [false, true] {
        for case in ["same", "another", "unreadable", "never recorded"] {
            let (app, c, csrf) = owner(Options {
                fake_ssh: true,
                pi_updates: switch,
                ..Options::default()
            })
            .await;
            host_with_logins(&app, &c, &csrf, false).await;
            let identity = login_identity(&app, "deploy_ed25519", KEY_C);
            let (s, v) = api(
                &app,
                &c,
                &csrf,
                "/api/hosts",
                json!({
                    "expected_rev": catalog_rev(&app),
                    "id": "demo-twin", "name": "Demo twin", "transport": "ssh",
                    "user": "deploy", "host": "demo-remote.example", "port": 22,
                    "identity": identity,
                }),
            )
            .await;
            assert_eq!(s, 200, "{v}");
            fake_probe_host(&app, PASSWD, &["deploy"]);
            let probe = fake_home(&app).join("probe");
            if case != "never recorded" {
                std::fs::write(probe.join("machine-id"), format!("{A}\n")).unwrap();
            }
            let (s, v) = enroll(&app, &c, &csrf).await;
            assert_eq!(s, 200, "{switch} {case}: {v}");
            let now = app.clock.now_utc();
            if switch {
                let root = demo_root(&app).display().to_string();
                let (s, v) = put_roots(&app, &c, &csrf, json!([root])).await;
                assert_eq!(s, 200, "{v}");
                assert!(
                    app.state
                        .ensure_request_key_shown(
                            "demo-remote",
                            &app.store.destination_token("demo-remote").unwrap().unwrap()
                        )
                        .unwrap()
                );
            } else {
                app.store
                    .record_host_enrolment(&HostEnrolment {
                        host_id: "demo-remote".into(),
                        destination: Destination::Ssh {
                            address: "demo-remote.example".into(),
                            port: 22,
                        },
                        host_key: Some(fp(KEY_A)),
                        accounts: vec![store_common::click_account("deploy", true, "key-deploy")],
                        exploration_roots: vec!["/srv/enrolled".into()],
                        account_homes: None,
                        capability: HostCapability {
                            systemd: true,
                            wrapper: None,
                            wrapper_trusted: false,
                            dpkg_repack: false,
                            clock_offset_ms: 0,
                            observed_at: now,
                            separation: None,
                            separation_result: None,
                        },
                    })
                    .unwrap();
            }
            app.store
                .set_user_files_on_network("demo-remote", true, now)
                .unwrap();
            app.store
                .set_host_key(
                    "demo-twin",
                    &ud_store::HostKey {
                        fingerprint: fp(KEY_A),
                        key_type: "ssh-ed25519".into(),
                        enrolled_at: now,
                    },
                )
                .unwrap();
            let mut sessions = Vec::new();
            for host in ["demo-remote", "demo-twin"] {
                app.store
                    .set_discovery_host(&ud_store::DiscoveryHost {
                        host_id: host.into(),
                        enabled: true,
                        roots: vec!["/srv".into()],
                        denylist: Vec::new(),
                    })
                    .unwrap();
                sessions.push(
                    app.store
                        .start_discovery(host, None, "launch-a", ud_store::Budget::default(), now)
                        .unwrap(),
                );
            }
            match case {
                "same" => {}
                "another" => {
                    std::fs::write(probe.join("machine-id"), format!("{B}\n")).unwrap();
                }
                "unreadable" => std::fs::remove_file(probe.join("machine-id")).unwrap(),
                _ => {
                    std::fs::write(probe.join("machine-id"), format!("{A}\n")).unwrap();
                }
            }
            let (s, v) = enroll(&app, &c, &csrf).await;
            assert_eq!(s, 200, "{switch} {case}: {v}");
            let mut held = Vec::new();
            for (n, host) in ["demo-remote", "demo-twin"].iter().enumerate() {
                let d = app.store.discovery_host(host).unwrap().unwrap();
                if d.enabled || !d.roots.is_empty() {
                    held.push(format!("{host} discovery"));
                }
                let open = app
                    .store
                    .discovery_session(sessions[n])
                    .unwrap()
                    .unwrap()
                    .ended_at
                    .is_none();
                if open {
                    held.push(format!("{host} session"));
                }
            }
            if app.store.user_files_on_network("demo-remote").unwrap() {
                held.push("network storage".into());
            }
            if app.store.host_request_key("demo-remote").unwrap().is_some() {
                held.push("request key".into());
            }
            if !roots_of(&app, "demo-remote").1.is_empty() {
                held.push("enrolment roots".into());
            }
            let expected_held = if switch { 7 } else { 6 };
            let said = v["machine"].as_str();
            let machine = app.store.desk_machine("demo-remote", false).unwrap();
            let fine = match case {
                "same" => held.len() == expected_held && said.is_none(),
                "another" => {
                    held.is_empty()
                        && said == Some("another")
                        && app.store.current_machine_id("demo-remote").unwrap()
                            == ud_core::identity::machine_id_sha256(B)
                }
                "unreadable" => {
                    held.is_empty()
                        && said == Some("unconfirmed")
                        && machine == ud_core::identity::DeskMachine::Unknown
                }
                _ => held.is_empty() && said == Some("unconfirmed"),
            };
            if !fine {
                wrong.push(format!(
                    "switch {switch}, {case}: holds {held:?}, says {said:?}, machine {machine:?}"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Review P421 finding 7: the revision a cleanup records for a host whose
/// destination now answers as another machine observed nothing of it, so
/// Monitoring shows its clock offset and observation as not observed,
/// never the old machine's, until a probe observes the host.
#[tokio::test]
async fn a_cleanup_revision_shows_nothing_observed_of_the_new_machine() {
    let (app, c, csrf) = owner(pi_ssh()).await;
    host_with_logins(&app, &c, &csrf, false).await;
    let identity = login_identity(&app, "deploy_ed25519", KEY_C);
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts",
        json!({
            "expected_rev": catalog_rev(&app),
            "id": "demo-twin", "name": "Demo twin", "transport": "ssh",
            "user": "deploy", "host": "demo-remote.example", "port": 22,
            "identity": identity,
        }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    fake_probe_host(&app, PASSWD, &["deploy"]);
    std::fs::write(
        fake_home(&app).join("probe").join("date"),
        format!("{}\n", t0().timestamp() + 4321),
    )
    .unwrap();
    assert_eq!(enroll(&app, &c, &csrf).await.0, 200);
    let first = app.store.host_enrolment("demo-remote").unwrap().unwrap();
    assert!(first.enrolment.capability.clock_offset_ms.abs() > 4_000_000);
    std::fs::write(fake_home(&app).join("server_key"), KEY_B).unwrap();
    let (s, v) = enroll_host(&app, &c, &csrf, "demo-twin").await;
    assert_eq!(s, 200, "{v}");
    let rev = app
        .store
        .host_enrolment("demo-remote")
        .unwrap()
        .unwrap()
        .rev;
    assert!(rev > first.rev);
    let (_, html) = page(&app, &c, "/monitoring").await;
    let at = html
        .find(&format!("Capability record rev {rev}:"))
        .expect("the cleanup revision is shown");
    let line = &html[at..at + html[at..].find('<').unwrap_or(400)];
    assert!(
        line.contains("clock offset not observed") && line.contains("observed not yet"),
        "{line}"
    );
}

/// Review P416 item 1: enrolled again at the same address, a host that
/// answers with another machine's key keeps none of the old machine's
/// bindings: its request key is retired (kept for audit), its open
/// discovery session ends, its network-storage setting resets and its
/// discovery turns off, as at a move. Enrolled again as the same machine
/// (its machine id read again), it keeps them.
#[tokio::test]
async fn a_replacement_machine_at_the_same_address_loses_the_hosts_bindings() {
    let (app, c, csrf) = owner(pi_ssh()).await;
    host_with_logins(&app, &c, &csrf, false).await;
    fake_probe_host(&app, PASSWD, &["deploy"]);
    std::fs::write(
        fake_home(&app).join("probe").join("machine-id"),
        "0123456789abcdef0123456789abcdef\n",
    )
    .unwrap();
    assert_eq!(enroll(&app, &c, &csrf).await.0, 200);
    let now = app.clock.now_utc();
    assert!(
        app.state
            .ensure_request_key_shown(
                "demo-remote",
                &app.store.destination_token("demo-remote").unwrap().unwrap()
            )
            .unwrap()
    );
    app.store
        .set_user_files_on_network("demo-remote", true, now)
        .unwrap();
    app.store
        .set_discovery_host(&ud_store::DiscoveryHost {
            host_id: "demo-remote".into(),
            enabled: true,
            roots: vec!["/srv".into()],
            denylist: vec!["*.key".into()],
        })
        .unwrap();
    let session = app
        .store
        .start_discovery(
            "demo-remote",
            None,
            "launch-a",
            ud_store::Budget::default(),
            now,
        )
        .unwrap();
    let bound = || {
        let key = app.store.host_request_key("demo-remote").unwrap().is_some();
        let open = app
            .store
            .discovery_session(session)
            .unwrap()
            .unwrap()
            .ended_at
            .is_none();
        let storage = app.store.user_files_on_network("demo-remote").unwrap();
        let d = app.store.discovery_host("demo-remote").unwrap().unwrap();
        assert_eq!(d.denylist, vec!["*.key".to_owned()]);
        let explore = d.enabled || !d.roots.is_empty();
        assert!(
            key == open && open == storage && storage == explore,
            "{key} {open} {storage} {explore}"
        );
        key
    };
    let (s, v) = enroll(&app, &c, &csrf).await;
    assert_eq!(s, 200, "{v}");
    assert!(bound(), "the same machine keeps its bindings");
    std::fs::write(fake_home(&app).join("server_key"), KEY_B).unwrap();
    let (s, v) = enroll(&app, &c, &csrf).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(
        app.store
            .host_key("demo-remote")
            .unwrap()
            .unwrap()
            .fingerprint,
        fp(KEY_B)
    );
    assert!(!bound(), "another machine at the address");
}

/// Review P417 item 1: a replacement machine at the same address keeps
/// none of the old machine's exploration roots: the roots the checker and
/// the discovery settings read are the enrolment's, and the new machine's
/// first enrolment has none until the owner saves roots for it.
#[tokio::test]
async fn a_replacement_machine_does_not_keep_the_old_machines_exploration_roots() {
    let (app, c, csrf) = owner(pi_ssh()).await;
    host_with_logins(&app, &c, &csrf, false).await;
    fake_probe_host(&app, PASSWD, &["deploy"]);
    let probe = fake_home(&app).join("probe");
    std::fs::write(
        probe.join("machine-id"),
        "0123456789abcdef0123456789abcdef\n",
    )
    .unwrap();
    assert_eq!(enroll(&app, &c, &csrf).await.0, 200);
    let root = demo_root(&app).display().to_string();
    let (s, v) = put_roots(&app, &c, &csrf, json!([root])).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(roots_of(&app, "demo-remote").1, vec![root.clone()]);
    std::fs::write(fake_home(&app).join("server_key"), KEY_B).unwrap();
    std::fs::write(
        probe.join("machine-id"),
        "fedcba9876543210fedcba9876543210\n",
    )
    .unwrap();
    let (s, v) = enroll(&app, &c, &csrf).await;
    assert_eq!(s, 200, "{v}");
    assert!(
        roots_of(&app, "demo-remote").1.is_empty(),
        "{:?}",
        roots_of(&app, "demo-remote")
    );
    let (_, v, _) = call(
        &app,
        &c,
        &csrf,
        Method::GET,
        "/api/discovery/hosts/demo-remote",
        json!({}),
    )
    .await;
    assert_eq!(v["roots"], json!([]), "{v}");
}

/// Review P417 item 1, the stale write: a page's roots save whose re-check
/// meets another machine (a changed machine id) is refused, and the roots
/// it submitted are published nowhere.
#[tokio::test]
async fn a_roots_save_that_meets_a_replaced_machine_publishes_no_roots() {
    let (app, c, csrf) = owner(pi_ssh()).await;
    host_with_logins(&app, &c, &csrf, false).await;
    fake_probe_host(&app, PASSWD, &["deploy"]);
    let probe = fake_home(&app).join("probe");
    std::fs::write(
        probe.join("machine-id"),
        "0123456789abcdef0123456789abcdef\n",
    )
    .unwrap();
    assert_eq!(enroll(&app, &c, &csrf).await.0, 200);
    let root = demo_root(&app).display().to_string();
    let (s, v) = put_roots(&app, &c, &csrf, json!([root])).await;
    assert_eq!(s, 200, "{v}");
    let shown = shown_destination(&app, "demo-remote");
    std::fs::write(
        probe.join("machine-id"),
        "fedcba9876543210fedcba9876543210\n",
    )
    .unwrap();
    let (s, v, _) = call(
        &app,
        &c,
        &csrf,
        Method::PUT,
        "/api/discovery/hosts/demo-remote",
        json!({ "destination": shown, "enabled": true, "roots": ["/srv"] }),
    )
    .await;
    assert_eq!(s, 409, "{v}");
    let published = app
        .store
        .host_enrolment("demo-remote")
        .unwrap()
        .map(|e| e.enrolment.exploration_roots)
        .unwrap_or_default();
    assert!(published.is_empty(), "{published:?}");
    let d = app.store.discovery_host("demo-remote").unwrap();
    assert!(
        d.as_ref().is_none_or(|d| !d.enabled && d.roots.is_empty()),
        "{d:?}"
    );
}

/// Review P418 item 1 (the settings split): without `--pi-updates`, an
/// SSH host is explored under its enrolment's roots only, so its
/// discovery settings show those roots, not the older settings' own, and
/// a save that would change them is refused with nothing saved; a save
/// that keeps them still turns exploration on.
#[tokio::test]
async fn an_ssh_hosts_discovery_settings_show_the_roots_it_is_explored_under() {
    use ud_core::enrolment::{Destination, HostCapability, HostEnrolment};
    let (app, c, csrf) = owner(Options {
        fake_ssh: true,
        ..Options::default()
    })
    .await;
    host_with_logins(&app, &c, &csrf, false).await;
    let enrolled = vec!["/srv/enrolled".to_owned()];
    app.store
        .record_host_enrolment(&HostEnrolment {
            host_id: "demo-remote".into(),
            destination: Destination::Ssh {
                address: "demo-remote.example".into(),
                port: 22,
            },
            host_key: Some(fp(KEY_A)),
            accounts: vec![store_common::click_account("deploy", true, "key-deploy")],
            exploration_roots: enrolled.clone(),
            account_homes: None,
            capability: HostCapability {
                systemd: true,
                wrapper: None,
                wrapper_trusted: false,
                dpkg_repack: false,
                clock_offset_ms: 0,
                observed_at: app.clock.now_utc(),
                separation: None,
                separation_result: None,
            },
        })
        .unwrap();
    app.store
        .set_discovery_host(&ud_store::DiscoveryHost {
            host_id: "demo-remote".into(),
            enabled: false,
            roots: vec!["/legacy".into()],
            denylist: Vec::new(),
        })
        .unwrap();
    let v = discovery_settings(&app, &c, &csrf).await;
    assert_eq!(v["roots"], json!(enrolled), "{v}");
    let (s, v) = put_roots(&app, &c, &csrf, json!(["/other"])).await;
    assert_eq!(s, 422, "{v}");
    let d = app.store.discovery_host("demo-remote").unwrap().unwrap();
    assert!(!d.enabled, "{d:?}");
    assert_eq!(roots_of(&app, "demo-remote").1, enrolled);
    let (s, v) = put_roots(&app, &c, &csrf, json!(enrolled)).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["roots"], json!(enrolled), "{v}");
    assert!(
        app.store
            .discovery_host("demo-remote")
            .unwrap()
            .unwrap()
            .enabled
    );
    assert_eq!(roots_of(&app, "demo-remote").1, enrolled);
}

/// Adds a revision to `host`'s enrolment that this build cannot read, after
/// its latest: with `same_digest`, it keeps the latest's content digest and
/// settings, as a fresh probe of the same host would record them.
fn corrupt_enrolment(app: &App, host: &str, same_digest: bool) {
    let raw = rusqlite::Connection::open(app.dir.path().join("state/desk.db")).unwrap();
    raw.execute(
        "INSERT INTO host_enrolments (host_id, rev, content_json, content_sha256,
             clock_offset_ms, first_observed_at, last_observed_at, settings_sha256)
         SELECT host_id, rev + 1, '{\"not\":\"an enrolment\"}',
                CASE WHEN ?2 THEN content_sha256 ELSE ?3 END, clock_offset_ms,
                last_observed_at, last_observed_at, settings_sha256
         FROM host_enrolments WHERE host_id = ?1 ORDER BY rev DESC LIMIT 1",
        rusqlite::params![host, same_digest, "a".repeat(64)],
    )
    .unwrap();
    assert!(matches!(
        app.store.host_enrolment(host),
        Err(ud_store::StoreError::Corrupt(_))
    ));
}

/// Review P422 finding 1b: B answers with A's key and its machine id
/// cannot be read at a Re-check. The host keeps its set-up, but nothing
/// uses it until its machine is confirmed again: no new or open
/// discovery session reads it, and neither its staged helper nor its
/// request key serves. The Re-check says so. Once the id reads again as
/// the recorded one, every use resumes. A host whose id was never
/// recorded is not suspended by an unreadable id.
#[tokio::test]
async fn a_recheck_that_cannot_read_the_machine_id_suspends_the_hosts_set_up() {
    let (app, c, csrf) = owner(pi_ssh()).await;
    host_with_logins(&app, &c, &csrf, false).await;
    fake_probe_host(&app, PASSWD, &["deploy"]);
    let id_file = fake_home(&app).join("probe").join("machine-id");
    std::fs::write(&id_file, "0123456789abcdef0123456789abcdef\n").unwrap();
    assert_eq!(enroll(&app, &c, &csrf).await.0, 200);
    let token = app.store.destination_token("demo-remote").unwrap().unwrap();
    assert!(
        app.state
            .ensure_request_key_shown("demo-remote", &token)
            .unwrap()
    );
    app.store
        .set_read_helper(&ud_store::ReadHelper {
            host: "demo-remote".into(),
            platform: "linux-x86_64".into(),
            sha256: "a".repeat(64),
            path: "/var/cache/update-desk/helper/ud-read-helper".into(),
            hash_program: "sha256sum".into(),
            staged_at: app.clock.now_utc(),
        })
        .unwrap();
    app.store
        .set_discovery_host(&ud_store::DiscoveryHost {
            host_id: "demo-remote".into(),
            enabled: true,
            roots: vec![],
            denylist: vec![],
        })
        .unwrap();
    let now = app.clock.now_utc();
    let open = app
        .store
        .start_discovery(
            "demo-remote",
            None,
            "launch-a",
            ud_store::Budget::default(),
            now,
        )
        .unwrap();
    let card = app
        .store
        .current_catalog()
        .unwrap()
        .unwrap()
        .1
        .host("demo-remote")
        .unwrap()
        .clone();
    let uses = || {
        let mut usable = Vec::new();
        if app
            .store
            .start_discovery(
                "demo-remote",
                None,
                "launch-b",
                ud_store::Budget::default(),
                now,
            )
            .is_ok()
        {
            usable.push("a new discovery session");
        }
        if app.state.with_request_key("demo-remote", |_| ()).is_ok() {
            usable.push("the request key");
        }
        if matches!(
            ud_exec::run::read_helper_for(
                &app.store,
                "demo-remote",
                &card,
                &card,
                ud_exec::run::ReadBinding::Run(None),
            ),
            Ok(Some(_))
        ) {
            usable.push("the staged helper");
        }
        usable
    };
    let recheck = || {
        api(
            &app,
            &c,
            &csrf,
            "/api/hosts/demo-remote/capability",
            json!({}),
        )
    };
    let mut wrong = Vec::new();
    std::fs::remove_file(&id_file).unwrap();
    let (s, v) = recheck().await;
    if s == 200
        || !v["error"]
            .as_str()
            .is_some_and(|e| e.contains("machine id could not be read"))
    {
        wrong.push(format!(
            "the Re-check that could not read the id answered {s} {v}"
        ));
    }
    let kept = app.store.host_request_key("demo-remote").unwrap().is_some()
        && app
            .store
            .staged_read_helper("demo-remote")
            .unwrap()
            .is_some()
        && app
            .store
            .discovery_session(open)
            .unwrap()
            .unwrap()
            .ended_at
            .is_none()
        && app
            .store
            .discovery_host("demo-remote")
            .unwrap()
            .unwrap()
            .enabled;
    if !kept {
        wrong.push("the set-up was not kept".into());
    }
    let usable = uses();
    if !usable.is_empty() {
        wrong.push(format!(
            "usable while the machine is unconfirmed: {usable:?}"
        ));
    }
    let (_, html) = page(&app, &c, "/monitoring").await;
    if !html.contains("· suspended") {
        wrong.push("the row shows the staged helper as in use".into());
    }
    std::fs::write(&id_file, "0123456789abcdef0123456789abcdef\n").unwrap();
    let (s, v) = recheck().await;
    if s != 200 {
        wrong.push(format!(
            "the Re-check that read the id again answered {s} {v}"
        ));
    }
    let usable = uses();
    if usable.len() != 3 {
        wrong.push(format!("usable once the machine is confirmed: {usable:?}"));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");

    let (app, c, csrf) = owner(pi_ssh()).await;
    host_with_logins(&app, &c, &csrf, false).await;
    fake_probe_host(&app, PASSWD, &["deploy"]);
    assert_eq!(enroll(&app, &c, &csrf).await.0, 200);
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/capability",
        json!({}),
    )
    .await;
    assert_eq!(s, 200, "a host whose id was never recorded: {v}");
    let token = app.store.destination_token("demo-remote").unwrap().unwrap();
    assert!(
        app.state
            .ensure_request_key_shown("demo-remote", &token)
            .unwrap()
    );
    assert!(app.state.with_request_key("demo-remote", |_| ()).is_ok());
}

/// Review P422 finding 1b (P423): a host suspended because a Re-check
/// could not read its machine id, whose next Re-check or roots save meets
/// another machine, gives the new machine none of the old machine's roots,
/// nor the roots the save submitted, and its row says another machine
/// answered.
#[tokio::test]
async fn a_suspended_hosts_recheck_that_meets_another_machine_keeps_no_roots() {
    let mut wrong = Vec::new();
    for save in [false, true] {
        let (app, c, csrf) = owner(pi_ssh()).await;
        host_with_logins(&app, &c, &csrf, false).await;
        fake_probe_host(&app, PASSWD, &["deploy"]);
        let id_file = fake_home(&app).join("probe").join("machine-id");
        std::fs::write(&id_file, "0123456789abcdef0123456789abcdef\n").unwrap();
        assert_eq!(enroll(&app, &c, &csrf).await.0, 200);
        let roots = |r: &[&str]| json!({ "destination": shown_destination(&app, "demo-remote"), "enabled": true, "roots": r });
        let (s, v, _) = call(
            &app,
            &c,
            &csrf,
            Method::PUT,
            "/api/discovery/hosts/demo-remote",
            roots(&["/srv"]),
        )
        .await;
        assert_eq!(s, 200, "{v}");
        std::fs::remove_file(&id_file).unwrap();
        let recheck = || {
            api(
                &app,
                &c,
                &csrf,
                "/api/hosts/demo-remote/capability",
                json!({}),
            )
        };
        assert_ne!(recheck().await.0, 200);
        std::fs::write(&id_file, "fedcba9876543210fedcba9876543210\n").unwrap();
        let (s, v) = if save {
            let (s, v, _) = call(
                &app,
                &c,
                &csrf,
                Method::PUT,
                "/api/discovery/hosts/demo-remote",
                roots(&["/srv", "/opt/tools"]),
            )
            .await;
            (s, v)
        } else {
            recheck().await
        };
        let e = app.store.host_enrolment("demo-remote").unwrap().unwrap();
        if !e.enrolment.exploration_roots.is_empty() {
            wrong.push(format!(
                "save {save}: the new machine's revision {} has roots {:?} ({s} {v})",
                e.rev, e.enrolment.exploration_roots
            ));
        }
        let (_, html) = page(&app, &c, "/monitoring").await;
        if !html.contains("another machine answered") {
            wrong.push(format!(
                "save {save}: the row does not say another machine answered"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

const MACHINE_A: &str = "0123456789abcdef0123456789abcdef\n";
const MACHINE_B: &str = "fedcba9876543210fedcba9876543210\n";

/// Review P423 A.1: a Re-check that read machine A's id and is held at
/// its clock read cannot confirm A once a newer Re-check, meeting a
/// machine whose id does not read, suspended the host meanwhile.
#[tokio::test]
async fn an_older_recheck_cannot_confirm_a_machine_a_newer_one_suspended() {
    let (app, c, csrf) = owner(pi_ssh()).await;
    host_with_logins(&app, &c, &csrf, false).await;
    fake_probe_host(&app, PASSWD, &["deploy"]);
    let probe = fake_home(&app).join("probe");
    let id_file = probe.join("machine-id");
    std::fs::write(&id_file, MACHINE_A).unwrap();
    assert_eq!(enroll(&app, &c, &csrf).await.0, 200);
    let suspended = || app.store.machine_suspended("demo-remote").unwrap();
    assert!(!suspended());
    std::fs::write(probe.join("hold-date"), "").unwrap();
    let ((s, v), ()) = tokio::join!(recheck_raw(&app, &c, &csrf, "demo-remote"), async {
        wait_for(&probe.join("held-date")).await;
        std::fs::remove_file(&id_file).unwrap();
        let (s, v) = recheck_raw(&app, &c, &csrf, "demo-remote").await;
        assert_ne!(s, 200, "{v}");
        assert!(suspended(), "the newer Re-check suspends the host");
        std::fs::write(probe.join("release-date"), "").unwrap();
    });
    assert_ne!(s, 200, "the older Re-check: {v}");
    assert!(
        suspended(),
        "the older Re-check confirmed machine A again: {v}"
    );
}

/// Review P423 A.1: a suspended host's Re-check that read machine A's id
/// and is held before recording it records nothing once machine B was
/// enrolled meanwhile: B stays the host's current machine, even when the
/// older Re-check's probe then fails.
#[tokio::test]
async fn a_delayed_machine_id_cannot_reset_a_newer_enrolment() {
    let (app, c, csrf) = owner(pi_ssh()).await;
    host_with_logins(&app, &c, &csrf, false).await;
    fake_probe_host(&app, PASSWD, &["deploy"]);
    let probe = fake_home(&app).join("probe");
    let id_file = probe.join("machine-id");
    std::fs::write(&id_file, MACHINE_A).unwrap();
    assert_eq!(enroll(&app, &c, &csrf).await.0, 200);
    std::fs::remove_file(&id_file).unwrap();
    assert_ne!(recheck_raw(&app, &c, &csrf, "demo-remote").await.0, 200);
    let suspended = || app.store.machine_suspended("demo-remote").unwrap();
    let recorded = || app.store.recorded_machine_id("demo-remote").unwrap();
    assert!(suspended());
    std::fs::write(&id_file, MACHINE_A).unwrap();
    std::fs::write(probe.join("hold-mid"), "").unwrap();
    let b = ud_core::identity::machine_id_sha256(MACHINE_B);
    let ((s, v), ()) = tokio::join!(recheck_raw(&app, &c, &csrf, "demo-remote"), async {
        wait_for(&probe.join("held-mid")).await;
        std::fs::write(&id_file, MACHINE_B).unwrap();
        let (s, v) = enroll(&app, &c, &csrf).await;
        assert_eq!((recorded(), suspended()), (b.clone(), false), "{s} {v}");
        std::fs::write(probe.join("fail-date"), "no clock\n").unwrap();
        std::fs::write(probe.join("release-mid"), "").unwrap();
    });
    assert_ne!(s, 200, "the older Re-check: {v}");
    assert_eq!(
        (recorded(), suspended()),
        (b, false),
        "the older Re-check reset the newer enrolment: {v}"
    );
}

/// Review P422 finding 1d: the reset of a host's set-up at an enrolment
/// stays on its Monitoring row, whatever became of the confirmation's
/// answer and after a Re-check that observes the host, until the owner
/// dismisses it; a later reset replaces it.
#[tokio::test]
async fn a_reset_stays_on_the_hosts_row_until_dismissed() {
    let (app, c, csrf) = owner(pi_ssh()).await;
    host_with_logins(&app, &c, &csrf, false).await;
    fake_probe_host(&app, PASSWD, &["deploy"]);
    let id_file = fake_home(&app).join("probe").join("machine-id");
    std::fs::write(&id_file, "0123456789abcdef0123456789abcdef\n").unwrap();
    assert_eq!(enroll(&app, &c, &csrf).await.0, 200);
    std::fs::write(&id_file, "fedcba9876543210fedcba9876543210\n").unwrap();
    let _ = enroll(&app, &c, &csrf).await;
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/capability",
        json!({}),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let mut wrong = Vec::new();
    let (_, html) = page(&app, &c, "/monitoring").await;
    if !html.contains("Set-up reset") || !html.contains("another machine answered") {
        wrong.push("the reset is not on the row after a Re-check".to_owned());
    }
    let (s, v) = dismiss_notice(&app, &c, &csrf, shown_notice(&html)).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    if s != 200 || html.contains("Set-up reset") {
        wrong.push(format!(
            "dismissing answered {s} {v}, and the row still says so: {}",
            html.contains("Set-up reset")
        ));
    }
    std::fs::remove_file(&id_file).unwrap();
    let _ = enroll(&app, &c, &csrf).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    if !html.contains("Set-up reset") || !html.contains("machine could not be confirmed") {
        wrong.push("a later reset is not on the row".to_owned());
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The reset notice the Monitoring page `html` shows `demo-remote`'s
/// Dismiss for, if its button names one.
fn shown_notice(html: &str) -> Option<i64> {
    let at = html.find("/api/hosts/demo-remote/reset-notice/dismiss")?;
    let tail = &html[at..];
    let tail = &tail[..tail.find('>')?];
    let n = &tail[tail.find("data-body-notice=\"")? + 18..];
    n[..n.find('"')?].parse().ok()
}

async fn dismiss_notice(
    app: &App,
    c: &reqwest::Client,
    csrf: &str,
    notice: Option<i64>,
) -> (u16, Value) {
    api(
        app,
        c,
        csrf,
        "/api/hosts/demo-remote/reset-notice/dismiss",
        json!({ "notice": notice }),
    )
    .await
}

/// Review P423 A.2: a Dismiss sent from a page that showed an earlier
/// reset notice of the host deletes nothing once a later reset replaced
/// it, even at the same time: the later notice stays on the row until its
/// own Dismiss.
#[tokio::test]
async fn dismissing_an_earlier_reset_keeps_the_later_notice() {
    let (app, c, csrf) = owner(pi_ssh()).await;
    host_with_logins(&app, &c, &csrf, false).await;
    fake_probe_host(&app, PASSWD, &["deploy"]);
    let id_file = fake_home(&app).join("probe").join("machine-id");
    std::fs::write(&id_file, MACHINE_A).unwrap();
    assert_eq!(enroll(&app, &c, &csrf).await.0, 200);
    std::fs::write(&id_file, MACHINE_B).unwrap();
    let _ = enroll(&app, &c, &csrf).await;
    let (_, earlier) = page(&app, &c, "/monitoring").await;
    assert!(earlier.contains("another machine answered"), "{earlier}");
    std::fs::remove_file(&id_file).unwrap();
    let _ = enroll(&app, &c, &csrf).await;
    let (_, later) = page(&app, &c, "/monitoring").await;
    assert!(later.contains("machine could not be confirmed"), "{later}");
    let mut wrong = Vec::new();
    let (s, v) = dismiss_notice(&app, &c, &csrf, shown_notice(&earlier)).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    if !html.contains("machine could not be confirmed") {
        wrong.push(format!(
            "the earlier notice's Dismiss ({s} {v}) deleted the later one"
        ));
    }
    let (s, v) = dismiss_notice(&app, &c, &csrf, shown_notice(&later)).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    if s != 200 || html.contains("Set-up reset") {
        wrong.push(format!("the later notice's own Dismiss answered {s} {v}"));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Review P421 finding 2: the discovery settings of an SSH host whose
/// latest enrolment revision is unreadable, with or without
/// `--pi-updates`, say so with the host's way out, both when read and when
/// saved, and a save changes nothing.
#[tokio::test]
async fn discovery_settings_of_an_unreadable_enrolment_name_the_way_out() {
    let mut wrong = Vec::new();
    for switch in [true, false] {
        let (app, c, csrf) = owner(Options {
            fake_ssh: true,
            pi_updates: switch,
            ..Options::default()
        })
        .await;
        host_with_logins(&app, &c, &csrf, false).await;
        fake_probe_host(&app, PASSWD, &["deploy"]);
        std::fs::write(
            fake_home(&app).join("probe").join("machine-id"),
            "0123456789abcdef0123456789abcdef\n",
        )
        .unwrap();
        assert_eq!(enroll(&app, &c, &csrf).await.0, 200);
        if app.store.host_enrolment("demo-remote").unwrap().is_none() {
            app.store
                .record_unobserved_enrolment_for(
                    &unreadable_seed(&app),
                    &app.store
                        .current_catalog()
                        .unwrap()
                        .unwrap()
                        .1
                        .host("demo-remote")
                        .unwrap()
                        .clone(),
                )
                .unwrap();
        }
        let before = app.store.discovery_host("demo-remote").unwrap();
        corrupt_enrolment(&app, "demo-remote", false);
        let (s, v, _) = call(
            &app,
            &c,
            &csrf,
            Method::GET,
            "/api/discovery/hosts/demo-remote",
            json!({}),
        )
        .await;
        let says = |v: &Value| {
            v["error"]
                .as_str()
                .is_some_and(|e| e.contains("Enrolment record unreadable. Enrol the host again"))
        };
        if s == 200 || !says(&v) {
            wrong.push(format!("switch {switch}: reading answered {s} {v}"));
        }
        let (s, v) = put_roots(&app, &c, &csrf, json!([])).await;
        if s == 200 || !says(&v) {
            wrong.push(format!("switch {switch}: saving answered {s} {v}"));
        }
        if app.store.discovery_host("demo-remote").unwrap() != before {
            wrong.push(format!("switch {switch}: a save changed the settings"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Review P421 finding 2, the coordinator's ruling: on a desk without
/// `--pi-updates`, a local host's unreadable enrolment revision names the
/// way out that desk has, starting it with `--pi-updates` to re-check the
/// host, and no Re-check control the page does not show; Inventory and
/// the discovery settings say so alike.
#[tokio::test]
async fn a_local_unreadable_enrolment_without_the_switch_names_the_switch() {
    use ud_core::enrolment::{Destination, EnrolledAccount, HostCapability, HostEnrolment};
    let (app, c, csrf) = owner(Options::default()).await;
    app.store
        .record_host_enrolment(&HostEnrolment {
            host_id: "demo-local".into(),
            destination: Destination::Local,
            host_key: None,
            accounts: vec![EnrolledAccount {
                name: "update-desk".into(),
                dedicated: true,
                login_key_id: "local".into(),
                user_manager: true,
            }],
            exploration_roots: vec![],
            account_homes: Some(vec![]),
            capability: HostCapability {
                systemd: true,
                wrapper: None,
                wrapper_trusted: false,
                dpkg_repack: false,
                clock_offset_ms: 0,
                observed_at: app.clock.now_utc(),
                separation: None,
                separation_result: None,
            },
        })
        .unwrap();
    corrupt_enrolment(&app, "demo-local", false);
    const SAYS: &str =
        "Enrolment record unreadable. Re-checking the host needs serve --pi-updates.";
    let mut wrong = Vec::new();
    let (s, html) = page(&app, &c, "/").await;
    if s != 200 || !html.contains(SAYS) || html.contains("Re-check the host in Monitoring") {
        wrong.push(format!(
            "Inventory answered {s} without the way out this desk has"
        ));
    }
    let (s, v, _) = call(
        &app,
        &c,
        &csrf,
        Method::GET,
        "/api/discovery/hosts/demo-local",
        json!({}),
    )
    .await;
    if v["error"] != SAYS {
        wrong.push(format!("the discovery settings answered {s} {v}"));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// An enrolment for `demo-remote` as its card has it, observed by no
/// probe.
fn unreadable_seed(app: &App) -> ud_core::enrolment::HostEnrolment {
    use ud_core::enrolment::{Destination, HostCapability, HostEnrolment};
    HostEnrolment {
        host_id: "demo-remote".into(),
        destination: Destination::Ssh {
            address: "demo-remote.example".into(),
            port: 22,
        },
        host_key: Some(fp(KEY_A)),
        accounts: vec![store_common::click_account("deploy", true, "key-deploy")],
        exploration_roots: Vec::new(),
        account_homes: None,
        capability: HostCapability {
            systemd: true,
            wrapper: None,
            wrapper_trusted: false,
            dpkg_repack: false,
            clock_offset_ms: 0,
            observed_at: app.clock.now_utc(),
            separation: None,
            separation_result: None,
        },
    }
}

/// Review P421 finding 2: an unreadable enrolment revision is contained to
/// its host, and its way out works on every transport. With a saved scope
/// and a system vector for the host, every page loads and says so. An SSH
/// host enrolled again, with or without `--pi-updates`, and a local host
/// re-checked, each record a fresh revision that reads, even when the
/// unreadable one keeps the digest the fresh probe has. The way out a page
/// names is the host's own: enrolling an SSH host, re-checking a local one.
#[tokio::test]
async fn an_unreadable_enrolment_is_contained_and_repaired_on_every_transport() {
    use ud_core::enrolment::{Destination, HostCapability, HostEnrolment};
    use ud_core::system::{Pending, Vector};
    let mut wrong = Vec::new();
    {
        let (app, c, csrf) = owner(pi_ssh()).await;
        host_with_logins(&app, &c, &csrf, false).await;
        fake_probe_host(&app, PASSWD, &["deploy"]);
        assert_eq!(enroll(&app, &c, &csrf).await.0, 200);
        let (_, cat) = app.store.current_catalog().unwrap().unwrap();
        let scope_rev = app.store.scope().unwrap().rev;
        app.store
            .save_scope(
                &ud_store::ScopeSet::draft_from(&cat),
                ud_store::Actor::Owner,
                scope_rev,
            )
            .unwrap();
        let rev = app
            .store
            .host_enrolment("demo-remote")
            .unwrap()
            .unwrap()
            .rev;
        app.store
            .record_system_vector(
                "demo-remote",
                rev,
                &Vector {
                    pending: vec![Pending {
                        package: "sys-app".into(),
                        installed: "1.2.0".into(),
                        candidate: "1.3.0".into(),
                        origin: store_common::fake_origin("sys-app", "1.3.0"),
                    }],
                },
                app.clock.now_utc(),
            )
            .unwrap();
        corrupt_enrolment(&app, "demo-remote", false);
        for path in [
            "/",
            "/monitoring",
            "/batches",
            "/settings",
            "/hosts/demo-remote/install",
        ] {
            let (s, html) = page(&app, &c, path).await;
            if s != 200 {
                wrong.push(format!("page {path}: {s}"));
            } else if ["/", "/monitoring"].contains(&path)
                && !html.contains("Enrolment record unreadable. Enrol the host again")
            {
                wrong.push(format!("page {path} does not say so"));
            }
        }
    }
    for switch in [true, false] {
        let (app, c, csrf) = owner(Options {
            fake_ssh: true,
            pi_updates: switch,
            ..Options::default()
        })
        .await;
        host_with_logins(&app, &c, &csrf, false).await;
        fake_probe_host(&app, PASSWD, &["deploy"]);
        std::fs::write(
            fake_home(&app).join("probe").join("machine-id"),
            "0123456789abcdef0123456789abcdef\n",
        )
        .unwrap();
        assert_eq!(enroll(&app, &c, &csrf).await.0, 200);
        if !switch {
            app.store
                .record_host_enrolment(&HostEnrolment {
                    host_id: "demo-remote".into(),
                    destination: Destination::Ssh {
                        address: "demo-remote.example".into(),
                        port: 22,
                    },
                    host_key: Some(fp(KEY_A)),
                    accounts: vec![store_common::click_account("deploy", true, "key-deploy")],
                    exploration_roots: Vec::new(),
                    account_homes: None,
                    capability: HostCapability {
                        systemd: true,
                        wrapper: None,
                        wrapper_trusted: false,
                        dpkg_repack: false,
                        clock_offset_ms: 0,
                        observed_at: app.clock.now_utc(),
                        separation: None,
                        separation_result: None,
                    },
                })
                .unwrap();
        }
        corrupt_enrolment(&app, "demo-remote", switch);
        let (s, v) = enroll(&app, &c, &csrf).await;
        match app.store.host_enrolment("demo-remote") {
            Ok(Some(_)) if s == 200 => {}
            other => wrong.push(format!(
                "SSH, switch {switch}: enrolling again answered {s} {v}, then reads {other:?}"
            )),
        }
    }
    {
        let now = t0().timestamp();
        let transport = ud_adapters::transport::FakeTransport::new(move |_, argv| {
            let out = |s: &str, code: i32| {
                Ok(ud_adapters::transport::CmdOutput {
                    code: Some(code),
                    stdout: s.into(),
                    stderr: String::new(),
                    program_path: None,
                })
            };
            let a: Vec<&str> = argv.iter().map(String::as_str).collect();
            match a.as_slice() {
                ["id", "-un"] => out("update-desk\n", 0),
                ["test", "-d", "/run/systemd/system"] => out("", 1),
                ["getent", "passwd"] => {
                    out("update-desk:x:990:990::/var/lib/update-desk:/bin/sh\n", 0)
                }
                ["date", "-u", "+%s"] => out(&format!("{now}\n"), 0),
                _ => Err(ud_adapters::transport::TransportError::NotFound),
            }
        });
        let (app, c, csrf) = owner(Options {
            pi_updates: true,
            transport: Some(Arc::new(transport)),
            ..Options::default()
        })
        .await;
        let recheck = || {
            api(
                &app,
                &c,
                &csrf,
                "/api/hosts/demo-local/capability",
                json!({}),
            )
        };
        assert_eq!(recheck().await.0, 200);
        corrupt_enrolment(&app, "demo-local", true);
        let (_, html) = page(&app, &c, "/monitoring").await;
        if !html.contains("Enrolment record unreadable. Re-check the host") {
            wrong.push("a local host's way out is not Re-check".into());
        }
        let (s, v) = recheck().await;
        match app.store.host_enrolment("demo-local") {
            Ok(Some(_)) if s == 200 => {}
            other => wrong.push(format!(
                "local: re-checking answered {s} {v}, then reads {other:?}"
            )),
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Review P418 item 1 (recovery): a host whose latest enrolment revision
/// this build cannot read is a contained, visible state. Inventory and
/// Monitoring load and say so; everything that acts on the enrolment
/// still refuses; and enrolling the host again records a revision that
/// reads, without removing the host.
#[tokio::test]
async fn an_unreadable_enrolment_is_shown_and_enrolling_again_recovers() {
    let (app, c, csrf) = owner(pi_ssh()).await;
    host_with_logins(&app, &c, &csrf, false).await;
    fake_probe_host(&app, PASSWD, &["deploy"]);
    assert_eq!(enroll(&app, &c, &csrf).await.0, 200);
    let raw = rusqlite::Connection::open(app.dir.path().join("state/desk.db")).unwrap();
    raw.execute(
        "INSERT INTO host_enrolments (host_id, rev, content_json, content_sha256,
             clock_offset_ms, first_observed_at, last_observed_at)
         SELECT 'demo-remote', max(rev) + 1, '{\"not\":\"an enrolment\"}', ?1, 0,
                last_observed_at, last_observed_at
         FROM host_enrolments WHERE host_id = 'demo-remote'",
        ["a".repeat(64)],
    )
    .unwrap();
    drop(raw);
    assert!(matches!(
        app.store.host_enrolment("demo-remote"),
        Err(ud_store::StoreError::Corrupt(_))
    ));
    for path in ["/", "/monitoring"] {
        let (s, html) = page(&app, &c, path).await;
        assert_eq!(s, 200, "{path}: {html}");
        assert!(
            html.contains("Enrolment record unreadable"),
            "{path}: {html}"
        );
    }
    let (s, v) = enroll(&app, &c, &csrf).await;
    assert_eq!(s, 200, "{v}");
    let e = app.store.host_enrolment("demo-remote").unwrap().unwrap();
    assert_eq!(e.rev, 3);
    let (s, html) = page(&app, &c, "/monitoring").await;
    assert_eq!(s, 200);
    assert!(!html.contains("Enrolment record unreadable"), "{html}");
}
