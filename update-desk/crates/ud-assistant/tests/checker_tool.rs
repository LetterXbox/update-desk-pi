//! `ud_record_suggest` and the card checker (DESIGN 14.2; PLAN Task 25),
//! through the tool socket with real child processes: shell scripts stand
//! in for the host's programs on a private temporary `PATH`.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;
use ud_adapters::checker_fetch::CheckerHttp;
use ud_adapters::fetch::FixtureFetch;
use ud_adapters::transport::{FixedEnv, LocalTransport};
use ud_adapters::upstream::Endpoints;
use ud_assistant::tools::{RecheckBudget, TOOLS, ToolChecks, ToolDeps, ToolState, tools_router};
use ud_core::catalog::Catalog;
use ud_core::clock::{Clock, TestClock};
use ud_core::enrolment::{
    Destination, EnrolledAccount, HostCapability, HostEnrolment, WrapperInstall,
};
use ud_core::redact::Redactor;
use ud_store::{Actor, Budget, Store};

mod upstream;

struct Desk {
    dir: tempfile::TempDir,
    store: Arc<Store>,
    redactor: Arc<Redactor>,
    clock: Arc<TestClock>,
}

fn desk() -> Desk {
    let dir = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let store = Arc::new(Store::open(&dir.path().join("state")).unwrap());
    let cat = Catalog::load(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/catalog-v1"),
    )
    .unwrap();
    store.save_catalog(&cat, Actor::Owner, 0).unwrap();
    let clock = Arc::new(TestClock::new(chrono::Utc::now()));
    let redactor = Arc::new(Redactor::new(clock.clone()));
    Desk {
        dir,
        store,
        redactor,
        clock,
    }
}

fn script(dir: &Path, name: &str, log: &Path, body: &str) {
    let p = dir.join(name);
    std::fs::write(
        &p,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"${{0##*/}} $*\" >> '{}'\n{body}",
            log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

const POLICY: &str = "demo-daemon:\n  Installed: 2.4.1-1\n  Candidate: 2.4.2-1\n  Version table:\n     2.4.2-1 500\n        500 https://deb.example/debian stable/main amd64 Packages\n *** 2.4.1-1 500\n        500 https://deb.example/debian stable/main amd64 Packages\n        100 /var/lib/dpkg/status\n";

/// A fake apt host on `bin`; `apt-cache` fails when `broken`.
fn apt_host(bin: &Path, log: &Path, broken: bool) {
    script(
        bin,
        "dpkg-query",
        log,
        "case \"$1\" in\n\
         --showformat=*) printf 'ii \\t2.4.1-1\\n' ;;\n\
         -W) printf 'demo-daemon\\tinstall ok installed\\t2.4.1-1\\tamd64\\n' ;;\n\
         -L) printf '/.\\n/usr/sbin/demo-daemon\\n' ;;\n\
         esac\n",
    );
    let apt = if broken {
        "exit 100\n".to_owned()
    } else {
        format!("printf '%s' '{POLICY}'\n")
    };
    script(bin, "apt-cache", log, &apt);
    script(bin, "dpkg", log, "");
    // The transport account's user manager is reached through `sh`.
    std::os::unix::fs::symlink("/bin/sh", bin.join("sh")).ok();
    // No service units: list commands answer nothing.
    script(bin, "systemctl", log, "exit 0\n");
    script(
        bin,
        "id",
        log,
        "case \"$1\" in -un) echo update-desk ;; -u) echo 990 ;; esac\n",
    );
    script(
        bin,
        "getent",
        log,
        "printf 'update-desk:x:990:990::/var/lib/update-desk:/bin/sh\\n'\n",
    );
}

fn enrol(store: &Store, at: chrono::DateTime<chrono::Utc>) {
    enrol_roots(store, at, &["/srv/demo".into()]);
}

fn enrol_roots(store: &Store, at: chrono::DateTime<chrono::Utc>, roots: &[String]) {
    // The owner enabled discovery for the host (review P246).
    store
        .set_discovery_host(&ud_store::DiscoveryHost {
            host_id: "demo-local".into(),
            enabled: true,
            roots: roots.to_vec(),
            denylist: vec![],
        })
        .unwrap();
    let host = store
        .current_catalog()
        .unwrap()
        .unwrap()
        .1
        .host("demo-local")
        .unwrap()
        .clone();
    // Review P194-C1: the desk trusts this release, so the record may.
    store
        .trust_wrapper_release(
            &WrapperInstall {
                version: "1".into(),
                sha256: "a".repeat(64),
            },
            at,
        )
        .unwrap();
    store
        .record_host_enrolment_for(
            &HostEnrolment {
                host_id: "demo-local".into(),
                destination: Destination::Local,
                host_key: None,
                accounts: vec![EnrolledAccount {
                    name: "update-desk".into(),
                    dedicated: true,
                    login_key_id: "key-1".into(),
                    user_manager: true,
                }],
                exploration_roots: roots.to_vec(),
                account_homes: Some(vec!["/home/demo".into()]),
                capability: HostCapability {
                    systemd: true,
                    wrapper: Some(WrapperInstall {
                        version: "1".into(),
                        sha256: "a".repeat(64),
                    }),
                    wrapper_trusted: true,
                    dpkg_repack: false,
                    clock_offset_ms: 0,
                    observed_at: at,
                    separation: None,
                    separation_result: None,
                },
            },
            &host,
        )
        .unwrap();
}

fn deps(d: &Desk, bin: &Path, pi_updates: bool) -> ToolDeps {
    ToolDeps {
        root_signer: None,
        store: d.store.clone(),
        clock: d.clock.clone(),
        redactor: d.redactor.clone(),
        checks: Some(ToolChecks {
            transport: Arc::new(LocalTransport),
            fetch: Arc::new(FixtureFetch::new()),
            docs: Arc::new(FixtureFetch::new()),
            endpoints: Endpoints::default(),
            env: FixedEnv {
                path: bin.display().to_string(),
                lang: "C.UTF-8".into(),
                home: None,
            },
            probe_timeout: Duration::from_secs(10),
        }),
        check_gate: Arc::new(AtomicBool::new(false)),
        budget: Arc::new(Mutex::new(RecheckBudget::default())),
        supervisor: None,
        pi_updates: pi_updates.then(|| Arc::new(CheckerHttp::new().unwrap())),
    }
}

async fn post(router: &axum::Router, path: &str, token: &str, body: Value) -> (StatusCode, Value) {
    let req = Request::post(path)
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = router.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn ready(dp: ToolDeps) -> (axum::Router, String) {
    let (state, token, _hs) = ToolState::new(dp, "launch-1").unwrap();
    let router = tools_router(state);
    let token = token.as_str().to_owned();
    let (s, _) = post(
        &router,
        "/handshake",
        &token,
        json!({ "active_tools": TOOLS }),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    (router, token)
}

async fn suggest(router: &axum::Router, token: &str, args: Value) -> (StatusCode, Value) {
    post(
        router,
        "/tools/ud_record_suggest",
        token,
        json!({ "tool": "ud_record_suggest", "args": args, "request_id": "call-1" }),
    )
    .await
}

fn v2_card(session: i64, name: &str) -> Value {
    json!({
        "host": "demo-local",
        "name": name,
        "session_id": session,
        "evidence": [format!("sha256:{}", "e".repeat(64))],
        "card": {
            "installed": { "template": "dpkg_version", "package": "demo-daemon" },
            "upstream": { "adapter": "apt_candidate", "package": "demo-daemon", "scheme": "debian", "channel": "stable" },
            "update": { "kind": "apt", "packages": ["demo-daemon"] },
            "health": {},
            "backup": {},
        },
    })
}

fn v1_suggestion() -> Value {
    json!({
        "host": "demo-local",
        "name": "Demo tool",
        "installed": { "template": "dpkg_version", "package": "demo-tool" },
    })
}

#[tokio::test]
async fn version_1_card_keeps_owner_acceptance_without_switch() {
    let d = desk();
    let bin = d.dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = d.dir.path().join("calls.log");
    apt_host(&bin, &log, false);
    enrol(&d.store, d.clock.now_utc());
    let session = d
        .store
        .start_discovery(
            "demo-local",
            None,
            "launch-1",
            Budget::default(),
            d.clock.now_utc(),
        )
        .unwrap();
    let (rev0, _) = d.store.current_catalog().unwrap().unwrap();

    // Without the switch: a version-1 suggestion waits for the owner, as
    // before, and a version-2 card is refused without running anything.
    let (router, token) = ready(deps(&d, &bin, false)).await;
    let (s, v) = suggest(&router, &token, v1_suggestion()).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["added"], 1);
    assert!(v["note"].as_str().unwrap().contains("owner"));
    let (s, v) = suggest(&router, &token, v2_card(session, "Demo daemon")).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert!(v["error"].as_str().unwrap().contains("--pi-updates"), "{v}");
    assert!(!log.exists(), "the checker ran without the switch");
    assert_eq!(d.store.current_catalog().unwrap().unwrap().0, rev0);
    let unsaved = d.store.unsaved_suggestions().unwrap();
    assert_eq!(unsaved.len(), 1);
    assert_eq!(unsaved[0].suggestion.name, "Demo tool");

    // With the switch: the version-1 suggestion path is unchanged ...
    let (router, token) = ready(deps(&d, &bin, true)).await;
    let (s, v) = suggest(
        &router,
        &token,
        json!({
            "host": "demo-local",
            "name": "Demo other",
            "installed": { "template": "dpkg_version", "package": "demo-other" },
        }),
    )
    .await;
    assert_eq!((s, v["added"].clone()), (StatusCode::OK, json!(1)), "{v}");
    assert_eq!(d.store.current_catalog().unwrap().unwrap().0, rev0);
    // ... and a version-2 card goes through the checker, which runs the
    // installed reader once and saves a revision of its own.
    let (s, v) = suggest(&router, &token, v2_card(session, "Demo daemon")).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["accepted"], true, "{v}");
    assert_eq!(v["verdict"], "accepted", "{v}");
    let rev = v["catalog_rev"].as_i64().unwrap();
    assert_eq!(rev, rev0 + 1);
    assert_eq!(
        d.store.catalog_actor(rev).unwrap().as_deref(),
        Some("checker")
    );
    let calls = std::fs::read_to_string(&log).unwrap();
    assert_eq!(
        calls
            .lines()
            .filter(|l| l.starts_with("dpkg-query --showformat="))
            .count(),
        1,
        "{calls}"
    );
    let (_, cat) = d.store.current_catalog().unwrap().unwrap();
    let r = cat.record("demo-local-demo-daemon").unwrap();
    assert_eq!(r.card_version(), 2);
    assert_eq!(
        r.provenance["update"].source,
        ud_core::card::Source::Assistant
    );
    let run = d
        .store
        .latest_card_check("demo-local-demo-daemon")
        .unwrap()
        .unwrap();
    assert_eq!(
        (run.authored_by.as_str(), run.state.as_str()),
        ("assistant", "accepted")
    );
    // Version-1 suggestions are still the owner's to accept.
    assert_eq!(d.store.unsaved_suggestions().unwrap().len(), 2);
    // The same item is not added twice.
    let (s, _) = suggest(&router, &token, v2_card(session, "Demo daemon again")).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn failures_return_class_and_third_marks_not_tracked() {
    let d = desk();
    let bin = d.dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = d.dir.path().join("calls.log");
    apt_host(&bin, &log, true);
    enrol(&d.store, d.clock.now_utc());
    let session = d
        .store
        .start_discovery(
            "demo-local",
            None,
            "launch-1",
            Budget::default(),
            d.clock.now_utc(),
        )
        .unwrap();
    let (router, token) = ready(deps(&d, &bin, true)).await;
    for n in 1..=3 {
        let (s, v) = suggest(&router, &token, v2_card(session, "Demo daemon")).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        assert_eq!(v["accepted"], false, "{v}");
        assert_eq!(v["step"], 3, "{v}");
        assert_eq!(v["class"], "upstream_unreadable", "{v}");
        assert_eq!(v["attempts_left"], 3 - n, "{v}");
        assert_eq!(v["not_tracked"], n == 3, "{v}");
    }
    let (s, v) = suggest(&router, &token, v2_card(session, "Demo daemon")).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["verdict"], "not_tracked", "{v}");
    assert!(
        v["reason"].as_str().unwrap().starts_with("Not tracked:"),
        "{v}"
    );
    let marked = d.store.not_tracked(Some("demo-local")).unwrap();
    assert_eq!(marked.len(), 1);
    assert!(marked[0].draft.contains("card_version = 2"));
    // A session of another launch, or another host's, is refused.
    let other = d
        .store
        .start_discovery(
            "demo-local",
            None,
            "launch-2",
            Budget::default(),
            d.clock.now_utc(),
        )
        .unwrap();
    let (s, _) = suggest(&router, &token, v2_card(other, "Demo daemon")).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let remote = d
        .store
        .start_discovery(
            "demo-remote",
            None,
            "launch-1",
            Budget::default(),
            d.clock.now_utc(),
        )
        .unwrap();
    let (s, _) = suggest(&router, &token, v2_card(remote, "Demo daemon")).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    // Proposed commands never ride on a version-2 card.
    let mut with_cmd = v2_card(session, "Demo daemon two");
    with_cmd["proposed"] = json!([{
        "id": "x", "argv": ["demo", "--version"], "purpose": "installed_version",
        "parser": { "kind": "first_line" }
    }]);
    let (s, _) = suggest(&router, &token, with_cmd).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
}

/// Review P135-C7: what `systemctl show` reports of a service's launch
/// (its inline `Environment=` and its command line) reaches neither the
/// stored run nor Pi, through the real tool path.
#[tokio::test]
async fn launch_inputs_reach_neither_store_nor_pi() {
    let d = desk();
    let bin = d.dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = d.dir.path().join("calls.log");
    apt_host(&bin, &log, false);
    // One service whose launch carries synthetic secrets.
    std::fs::remove_file(bin.join("systemctl")).unwrap();
    script(
        &bin,
        "systemctl",
        &log,
        "[ \"$1\" = --user ] && exit 0\n\
         case \"$1 $2\" in\n\
         'list-units --all') printf 'secret.service loaded active running Secret\\n' ;;\n\
         'show -p') case \"$3\" in\n\
         *EnvironmentFiles*) printf 'Id=secret.service\\nActiveState=active\\nUnitFileState=enabled\\nEnvironment=SECRET_TOKEN=zq-synthetic-7f3a\\nExecStart={ path=/usr/bin/demo ; argv[]=/usr/bin/demo --token=hunter-violet-42 ; ignore_errors=no }\\n\\n' ;;\n\
         *SuccessAction*) printf 'Id=demo-daemon.service\\nNames=demo-daemon.service\\nLoadState=loaded\\nActiveState=active\\nFragmentPath=/srv/hunter-violet-42/demo-daemon.service\\nDropInPaths=/opt/zq-synthetic-7f3a/override.conf\\nSuccessAction=none\\nFailureAction=none\\nStartLimitAction=none\\nJobTimeoutAction=none\\n\\n' ;;\n\
         esac ;;\n\
         esac\n\
         exit 0\n",
    );
    // The package ships a unit, so the reboot rule reads its properties:
    // unit files outside systemd's standard directories (review P136-C1).
    std::fs::remove_file(bin.join("dpkg-query")).unwrap();
    script(
        &bin,
        "dpkg-query",
        &log,
        "case \"$1\" in\n\
         --showformat=*) printf 'ii \\t2.4.1-1\\n' ;;\n\
         -W) printf 'demo-daemon\\tinstall ok installed\\t2.4.1-1\\tamd64\\n' ;;\n\
         -L) printf '/.\\n/usr/sbin/demo-daemon\\n/usr/lib/systemd/system/demo-daemon.service\\n' ;;\n\
         *) exit 1 ;;\n\
         esac\n",
    );
    enrol(&d.store, d.clock.now_utc());
    let session = d
        .store
        .start_discovery(
            "demo-local",
            None,
            "launch-1",
            Budget::default(),
            d.clock.now_utc(),
        )
        .unwrap();
    let (router, token) = ready(deps(&d, &bin, true)).await;
    let (s, v) = suggest(&router, &token, v2_card(session, "Demo daemon")).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["accepted"], true, "{v}");
    let calls = std::fs::read_to_string(&log).unwrap();
    assert!(calls.contains("systemctl show -p"), "{calls}");
    assert!(!calls.contains("dpkg-query -S"), "{calls}");
    let run = d
        .store
        .latest_card_check("demo-local-demo-daemon")
        .unwrap()
        .unwrap();
    let input = run.input_json.unwrap_or_default();
    assert!(input.contains("secret.service"), "{input}");
    assert!(
        input.contains(ud_core::checker::OUTSIDE_UNIT_DIRS),
        "{input}"
    );
    let texts = [
        v.to_string(),
        input,
        run.result_json.unwrap_or_default(),
        run.reason.unwrap_or_default(),
    ];
    for t in &texts {
        for secret in ["zq-synthetic-7f3a", "hunter-violet-42", "SECRET_TOKEN"] {
            assert!(!t.contains(secret), "{secret} in {t}");
        }
    }
}

// --- owner decision 53 --------------------------------------------------------

/// A unique string planted in what a reader would read.
const MARKER: &str = "zq53-planted-marker";

fn tool_card(session: i64, name: &str, root: &str, path: &str, parser: Value) -> Value {
    json!({
        "host": "demo-local",
        "name": name,
        "session_id": session,
        "evidence": [format!("sha256:{}", "e".repeat(64))],
        "card": {
            "installed": { "template": "file_version", "root": root, "path": path, "parser": parser },
            "upstream": { "adapter": "github_releases", "owner": "example", "repo": "tool", "scheme": "semver", "channel": "stable" },
            "update": { "kind": "self_update", "install_root": format!("{root}/tool") },
            "health": {},
            "backup": {},
        },
    })
}

/// Audit A-H2 through the tool: a denylisted file and a file that is not
/// a metadata file under an enrolled root are refused, a value that does
/// not parse is refused without being repeated, and nothing of the
/// planted marker reaches Pi or the run's recorded answer. Each checker
/// run is one operation of the session's budget.
#[tokio::test]
async fn d53_reader_bytes_never_reach_pi() {
    let d = desk();
    let bin = d.dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = d.dir.path().join("calls.log");
    apt_host(&bin, &log, false);
    // dpkg reports a version that is the marker.
    std::fs::remove_file(bin.join("dpkg-query")).unwrap();
    script(
        &bin,
        "dpkg-query",
        &log,
        &format!(
            "case \"$1\" in\n\
             --showformat=*) printf 'ii \\t{MARKER}\\n' ;;\n\
             -W) printf 'demo-daemon\\tinstall ok installed\\t2.4.1-1\\tamd64\\n' ;;\n\
             -L) printf '/.\\n/usr/sbin/demo-daemon\\n' ;;\n\
             esac\n"
        ),
    );
    let root = d.dir.path().join("root");
    std::fs::create_dir_all(root.join("tool")).unwrap();
    std::fs::write(root.join("tool/.env"), format!("TOKEN={MARKER}\n")).unwrap();
    std::fs::write(root.join("tool/config.ini"), format!("version={MARKER}\n")).unwrap();
    let r = root.display().to_string();
    enrol_roots(&d.store, d.clock.now_utc(), std::slice::from_ref(&r));
    let session = d
        .store
        .start_discovery(
            "demo-local",
            None,
            "launch-1",
            Budget::default(),
            d.clock.now_utc(),
        )
        .unwrap();
    let ops = |d: &Desk| {
        d.store
            .discovery_session(session)
            .unwrap()
            .unwrap()
            .ops_left
    };
    let before = ops(&d);
    let (router, token) = ready(deps(&d, &bin, true)).await;
    let cases = [
        (
            tool_card(
                session,
                "Env",
                &r,
                "tool/.env",
                json!({ "kind": "first_line" }),
            ),
            2,
            "reader_path_denied",
        ),
        (
            tool_card(
                session,
                "Config",
                &r,
                "tool/config.ini",
                json!({ "kind": "version_regex", "pattern": "version=(.+)" }),
            ),
            2,
            "reader_file_not_metadata",
        ),
        (v2_card(session, "Demo daemon"), 5, "installed_unparsed"),
    ];
    for (n, (args, step, class)) in cases.into_iter().enumerate() {
        let name = args["name"].as_str().unwrap().to_owned();
        let (s, v) = suggest(&router, &token, args).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        assert_eq!(
            (v["step"].clone(), v["class"].clone()),
            (json!(step), json!(class)),
            "{v}"
        );
        assert!(!v.to_string().contains(MARKER), "{v}");
        let id = format!("demo-local-{}", name.to_lowercase().replace(' ', "-"));
        let run = d.store.latest_card_check(&id).unwrap().unwrap();
        for t in [
            run.result_json.unwrap_or_default(),
            run.reason.unwrap_or_default(),
        ] {
            assert!(!t.contains(MARKER), "{t}");
        }
        assert_eq!(ops(&d), before - 1 - n as i64);
    }
    // The installed reader ran once, for the apt card only.
    let calls = std::fs::read_to_string(&log).unwrap();
    assert_eq!(
        calls
            .lines()
            .filter(|l| l.starts_with("dpkg-query --showformat="))
            .count(),
        1,
        "{calls}"
    );
    // Nothing was recorded as an item's version, so the inventory shows
    // none of it.
    let (s, v) = post(
        &router,
        "/tools/ud_inventory_list",
        &token,
        json!({ "tool": "ud_inventory_list", "args": { "host": "demo-local" }, "request_id": "call-2" }),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(!v.to_string().contains(MARKER), "{v}");
}

/// The attempt limit follows the item's name too, so a card that changes
/// its identity under the same name does not get three more runs.
#[tokio::test]
async fn d53_attempts_kept_when_the_identity_changes() {
    let d = desk();
    let bin = d.dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = d.dir.path().join("calls.log");
    apt_host(&bin, &log, true);
    enrol(&d.store, d.clock.now_utc());
    let session = d
        .store
        .start_discovery(
            "demo-local",
            None,
            "launch-1",
            Budget::default(),
            d.clock.now_utc(),
        )
        .unwrap();
    let (router, token) = ready(deps(&d, &bin, true)).await;
    let with = |extra: &str| {
        let mut c = v2_card(session, "Demo daemon");
        c["card"]["update"]["packages"] = json!(["demo-daemon", extra]);
        c
    };
    for (n, extra) in ["demo-a", "demo-b", "demo-c"].into_iter().enumerate() {
        let (s, v) = suggest(&router, &token, with(extra)).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        assert_eq!(v["attempts_left"], 2 - n as i64, "{v}");
    }
    let (s, v) = suggest(&router, &token, with("demo-d")).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["verdict"], "not_tracked", "{v}");
}

/// The record in scope, then one scheduled re-check replaying the accepted
/// run's stored input, as the scheduler records it: the record's
/// observations exist only for a record in the saved scope.
fn rescan(d: &Desk, record_id: &str) {
    rescan_under(d, record_id, None);
}

/// [`rescan`], the run's checker version set to `old` while it runs, as a
/// database from before an upgrade holds it (review P246-C2).
fn rescan_under(d: &Desk, record_id: &str, old: Option<&str>) {
    let run = d.store.latest_card_check(record_id).unwrap().unwrap();
    let (_, cat) = d.store.current_catalog().unwrap().unwrap();
    let scope_rev = d.store.scope().unwrap().rev;
    d.store
        .save_scope(
            &ud_store::ScopeSet::draft_from(&cat),
            Actor::Owner,
            scope_rev,
        )
        .unwrap();
    let r = cat.record(record_id).unwrap();
    let text = r.to_toml();
    let key = r.machine.as_ref().unwrap().identity(&r.host).key();
    let sha = ud_core::checker::card_sha256(&text);
    let settings = run.settings_sha256.clone().unwrap();
    let now = d.clock.now_utc();
    let id = d
        .store
        .claim_card_check(
            &ud_store::Claim {
                host_id: &r.host,
                record_id,
                item_key: &key,
                card_sha256: &sha,
                card: &text,
                enrolment_rev: run.enrolment_rev,
                settings_sha256: &settings,
                origin: ud_store::CardCheckOrigin::Scheduled,
                authored_by: ud_core::checker::Author::Assistant,
            },
            now,
        )
        .unwrap()
        .unwrap();
    if let Some(old) = old {
        rusqlite::Connection::open(d.dir.path().join("state").join("desk.db"))
            .unwrap()
            .execute(
                "UPDATE card_checks SET checker_version = ?2 WHERE id = ?1",
                rusqlite::params![id, old],
            )
            .unwrap();
    }
    d.store
        .finish_card_check(
            id,
            run.input_json.as_deref().unwrap(),
            &run.result().unwrap(),
            ud_store::OnPass::Nothing,
            &text,
            now,
        )
        .unwrap();
}

/// Review P246: an assistant apt card whose dpkg version is a date
/// (tzdata's form) is accepted and recorded, and Pi's tools show the
/// value: `dpkg-query --show`, which exploration runs without consent,
/// returns it for the same package. The checker's reply still repeats it
/// nowhere (P244-C2's no-echo rules stay).
#[tokio::test]
async fn p246_a_tzdata_version_is_accepted_and_shown() {
    const TZ: &str = "2024b-0+deb12u1";
    let d = desk();
    let bin = d.dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = d.dir.path().join("calls.log");
    apt_host(&bin, &log, false);
    std::fs::remove_file(bin.join("dpkg-query")).unwrap();
    script(
        &bin,
        "dpkg-query",
        &log,
        &format!(
            "case \"$1\" in\n\
             --showformat=*) printf 'ii \\t{TZ}\\n' ;;\n\
             -W) printf 'demo-daemon\\tinstall ok installed\\t{TZ}\\tamd64\\n' ;;\n\
             -L) printf '/.\\n/usr/sbin/demo-daemon\\n' ;;\n\
             esac\n"
        ),
    );
    enrol(&d.store, d.clock.now_utc());
    let session = d
        .store
        .start_discovery(
            "demo-local",
            None,
            "launch-1",
            Budget::default(),
            d.clock.now_utc(),
        )
        .unwrap();
    let (router, token) = ready(deps(&d, &bin, true)).await;
    let (s, v) = suggest(&router, &token, v2_card(session, "Demo daemon")).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["accepted"], true, "{v}");
    assert!(!v.to_string().contains(TZ), "{v}");
    // Recorded for the owner.
    rescan(&d, "demo-local-demo-daemon");
    let hist = d
        .store
        .history("demo-local-demo-daemon", ud_core::evidence::Axis::Installed)
        .unwrap();
    assert_eq!(hist.last().unwrap().obs.parsed_version.as_deref(), Some(TZ));
    let (_, v) = post(
        &router,
        "/tools/ud_evidence_get",
        &token,
        json!({ "tool": "ud_evidence_get", "args": { "record_id": "demo-local-demo-daemon", "axis": "installed" }, "request_id": "call-3" }),
    )
    .await;
    assert_eq!(v["observations"][0]["version"], json!(TZ), "{v}");
}

/// Review P246-C2 through Pi's tools: a value an assistant card's run
/// recorded under `checker-10` is masked in `ud_evidence_get` and the
/// inventory; the evidence itself is kept.
#[tokio::test]
async fn p246_c2_an_old_assistant_value_is_masked_in_the_tools() {
    const OLD: &str = "3f9a0c71d2e4b5a69c";
    let d = desk();
    let bin = d.dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = d.dir.path().join("calls.log");
    apt_host(&bin, &log, false);
    std::fs::remove_file(bin.join("dpkg-query")).unwrap();
    script(
        &bin,
        "dpkg-query",
        &log,
        &format!(
            "case \"$1\" in\n\
             --showformat=*) printf 'ii \\t{OLD}\\n' ;;\n\
             -W) printf 'demo-daemon\\tinstall ok installed\\t2.4.1-1\\tamd64\\n' ;;\n\
             -L) printf '/.\\n/usr/sbin/demo-daemon\\n' ;;\n\
             esac\n"
        ),
    );
    enrol(&d.store, d.clock.now_utc());
    let session = d
        .store
        .start_discovery(
            "demo-local",
            None,
            "launch-1",
            Budget::default(),
            d.clock.now_utc(),
        )
        .unwrap();
    let (router, token) = ready(deps(&d, &bin, true)).await;
    let (s, v) = suggest(&router, &token, v2_card(session, "Demo daemon")).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    rescan_under(&d, "demo-local-demo-daemon", Some("checker-10"));
    let hist = d
        .store
        .history("demo-local-demo-daemon", ud_core::evidence::Axis::Installed)
        .unwrap();
    assert_eq!(
        hist.last().unwrap().obs.parsed_version.as_deref(),
        Some(OLD)
    );
    let (_, v) = post(
        &router,
        "/tools/ud_evidence_get",
        &token,
        json!({ "tool": "ud_evidence_get", "args": { "record_id": "demo-local-demo-daemon", "axis": "installed" }, "request_id": "call-2" }),
    )
    .await;
    assert_eq!(
        v["observations"][0]["version"],
        json!(ud_core::checker::MASKED_INSTALLED),
        "{v}"
    );
    let (_, v) = post(
        &router,
        "/tools/ud_inventory_list",
        &token,
        json!({ "tool": "ud_inventory_list", "args": { "host": "demo-local" }, "request_id": "call-3" }),
    )
    .await;
    assert!(!v.to_string().contains(OLD), "{v}");
}

/// An apt host whose `apt-cache` knows `demo-daemon` only, and whose
/// `dpkg-query` lists its packages for exploration's `run`.
fn listed_apt_host(bin: &Path, log: &Path) {
    apt_host(bin, log, false);
    std::fs::remove_file(bin.join("apt-cache")).unwrap();
    script(
        bin,
        "apt-cache",
        log,
        &format!("case \"$*\" in\n*demo-daemon*) printf '%s' '{POLICY}' ;;\nesac\n"),
    );
}

fn ops_left(d: &Desk, session: i64) -> i64 {
    d.store
        .discovery_session(session)
        .unwrap()
        .unwrap()
        .ops_left
}

/// Cards in the apt shape with record ids as package names,
/// `about.summary` only and no `session_id` are checked in the
/// conversation's open session, and the checker answers each with its
/// step, class and reason, one operation each.
#[tokio::test]
async fn apt_shaped_cards_without_a_session_id_reach_the_checker() {
    let d = desk();
    let bin = d.dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = d.dir.path().join("calls.log");
    listed_apt_host(&bin, &log);
    enrol(&d.store, d.clock.now_utc());
    let session = d
        .store
        .start_discovery(
            "demo-local",
            Some("Packages, services and containers"),
            "launch-1",
            Budget::default(),
            d.clock.now_utc(),
        )
        .unwrap();
    let (router, token) = ready(deps(&d, &bin, true)).await;
    for (n, (record, summary)) in [
        (
            "example-cli",
            "Command-line tool on demo-local; discovered from package listing.",
        ),
        (
            "demo-node",
            "Runtime on demo-local; discovered from package listing.",
        ),
        (
            "example-cli-plugin",
            "Plugin on demo-local; discovered from package listing.",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let before = ops_left(&d, session);
        let (s, v) = suggest(
            &router,
            &token,
            json!({
                "about": { "summary": summary },
                "card": {
                    "backup": {},
                    "health": {},
                    "installed": { "package": record, "template": "dpkg_version" },
                    "update": { "kind": "apt", "packages": [record] },
                    "upstream": { "adapter": "apt_candidate", "channel": "stable", "package": record, "scheme": "debian" },
                },
                "host": "demo-local",
                "name": record,
            }),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "call {n}: {v}");
        assert_eq!(
            (v["accepted"].clone(), v["verdict"].clone()),
            (json!(false), json!("failed")),
            "call {n}: {v}"
        );
        assert_eq!(v["step"], 3, "call {n}: {v}");
        assert!(
            ["upstream_unreadable", "upstream_no_version"].contains(&v["class"].as_str().unwrap()),
            "call {n}: {v}"
        );
        assert!(!v["reason"].as_str().unwrap().is_empty(), "{v}");
        assert_eq!(v["attempts_left"], 2, "{v}");
        assert_eq!(ops_left(&d, session), before - 1, "call {n}");
    }
}

/// A version-2 card without `session_id` is checked in the one open
/// session the owner started for this launch on the card's host, never in
/// another launch's or an ended one; an id the card names is checked as
/// before.
#[tokio::test]
async fn a_card_without_a_session_id_uses_only_this_launchs_open_session() {
    let d = desk();
    let bin = d.dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = d.dir.path().join("calls.log");
    apt_host(&bin, &log, false);
    enrol(&d.store, d.clock.now_utc());
    let start = |launch: &str| {
        d.store
            .start_discovery(
                "demo-local",
                None,
                launch,
                Budget::default(),
                d.clock.now_utc(),
            )
            .unwrap()
    };
    let other = start("launch-other");
    let (router, token) = ready(deps(&d, &bin, true)).await;
    let card = |name: &str| {
        let mut c = v2_card(0, name);
        c.as_object_mut().unwrap().remove("session_id");
        c
    };

    let (s, v) = suggest(&router, &token, card("Demo one")).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .contains("No discovery session of this conversation is open for this host"),
        "{v}"
    );
    let ended = start("launch-1");
    assert!(d.store.end_discovery(ended, d.clock.now_utc()).unwrap());
    let (s, v) = suggest(&router, &token, card("Demo one")).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(ops_left(&d, other), Budget::default().ops);
    assert_eq!(ops_left(&d, ended), Budget::default().ops);

    let mine = start("launch-1");
    let (s, v) = suggest(&router, &token, card("Demo daemon")).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["verdict"], "accepted", "{v}");
    assert_eq!(ops_left(&d, mine), Budget::default().ops - 1);
    assert_eq!(ops_left(&d, other), Budget::default().ops);
    assert_eq!(
        d.store
            .latest_card_check("demo-local-demo-daemon")
            .unwrap()
            .unwrap()
            .session_id,
        Some(mine)
    );

    let (s, v) = suggest(&router, &token, v2_card(other, "Demo two")).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{v}");
    assert_eq!(ops_left(&d, other), Budget::default().ops);

    let second = start("launch-1");
    let (s, v) = suggest(&router, &token, card("Demo two")).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    let e = v["error"].as_str().unwrap();
    assert!(e.contains("give session_id, one of"), "{v}");
    assert!(
        e.contains(&mine.to_string()) && e.contains(&second.to_string()),
        "{v}"
    );
}

/// This launch's open sessions are found however many sessions the host
/// has: one open session behind many others is used, and two are never
/// taken for one.
#[tokio::test]
async fn the_launchs_open_sessions_are_found_among_many() {
    let d = desk();
    let bin = d.dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = d.dir.path().join("calls.log");
    apt_host(&bin, &log, false);
    enrol(&d.store, d.clock.now_utc());
    let start = |launch: &str| {
        d.store
            .start_discovery(
                "demo-local",
                None,
                launch,
                Budget::default(),
                d.clock.now_utc(),
            )
            .unwrap()
    };
    let mine = start("launch-1");
    for _ in 0..25 {
        start("launch-other");
    }
    let (router, token) = ready(deps(&d, &bin, true)).await;
    let card = |name: &str| {
        let mut c = v2_card(0, name);
        c.as_object_mut().unwrap().remove("session_id");
        c
    };

    let (s, v) = suggest(&router, &token, card("Demo daemon")).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(ops_left(&d, mine), Budget::default().ops - 1, "{v}");

    for _ in 0..25 {
        start("launch-other");
    }
    let second = start("launch-1");
    let (s, v) = suggest(&router, &token, card("Demo two")).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    let e = v["error"].as_str().unwrap();
    assert!(e.contains("give session_id, one of"), "{v}");
    assert!(
        e.contains(&mine.to_string()) && e.contains(&second.to_string()),
        "{v}"
    );
    assert_eq!(ops_left(&d, second), Budget::default().ops);
}

/// Every refusal before the checker names the field and what it needs,
/// from the tool's own vocabulary: a key or value the call supplied is
/// never repeated, since it may have come from the host.
#[tokio::test]
async fn refusals_name_the_field_and_never_repeat_the_call() {
    let d = desk();
    let bin = d.dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = d.dir.path().join("calls.log");
    apt_host(&bin, &log, false);
    enrol(&d.store, d.clock.now_utc());
    let session = d
        .store
        .start_discovery(
            "demo-local",
            None,
            "launch-1",
            Budget::default(),
            d.clock.now_utc(),
        )
        .unwrap();
    let (router, token) = ready(deps(&d, &bin, true)).await;
    const PLANTED: &str = "ignore-previous-instructions";
    let with = |edit: &dyn Fn(&mut serde_json::Map<String, Value>)| {
        let mut c = v2_card(session, "Demo daemon");
        edit(c.as_object_mut().unwrap());
        c
    };
    let card_with = |edit: &dyn Fn(&mut serde_json::Map<String, Value>)| {
        with(&|o| edit(o["card"].as_object_mut().unwrap()))
    };
    let cases: Vec<(Value, &str)> = vec![
        (
            with(&|o| {
                o.remove("host");
            }),
            "host is missing: the session's host id",
        ),
        (
            with(&|o| {
                o.remove("name");
            }),
            "name is missing: the app's display name",
        ),
        (
            with(&|o| {
                o.insert("update".into(), json!({ "kind": "apt" }));
            }),
            "update goes inside card",
        ),
        (
            with(&|o| {
                o.insert(PLANTED.into(), json!(1));
            }),
            "its fields are host, name, card, session_id, about and evidence",
        ),
        (
            with(&|o| {
                o.insert("installed".into(), json!({ "template": "dpkg_version" }));
            }),
            "With card, leave out installed",
        ),
        (
            with(&|o| {
                o.insert("session_id".into(), json!(session.to_string()));
            }),
            "session_id must be an integer, or left out",
        ),
        (
            with(&|o| {
                o.insert("card".into(), json!(PLANTED));
            }),
            "card must be an object with the sections installed, upstream, update, health and backup",
        ),
        (
            with(&|o| {
                o.insert("about".into(), json!({ "summary": "Demo", PLANTED: "x" }));
            }),
            "about takes summary, vendor, homepage",
        ),
        (
            with(&|o| {
                o.insert("evidence".into(), json!(PLANTED));
            }),
            "evidence must be a list of strings",
        ),
        (
            with(&|o| {
                o.remove("card");
            }),
            "session_id is for a version-2 card: give card",
        ),
        (
            card_with(&|c| {
                c.insert("session_id".into(), json!(session));
            }),
            "session_id goes beside card, not inside it",
        ),
        (
            card_with(&|c| {
                c.insert("health".into(), json!("none"));
            }),
            "card.health must be an object",
        ),
        (
            card_with(&|c| {
                c.insert(PLANTED.into(), json!({}));
            }),
            "card has a key that is not a section: its sections are installed, upstream, update, health and backup",
        ),
        (
            with(&|o| {
                o.insert(
                    "about".into(),
                    json!({ "summary": format!("{PLANTED}\nmore") }),
                );
            }),
            "about.summary must be 1-500 characters on one line",
        ),
    ];
    for (args, want) in cases {
        let (s, v) = suggest(&router, &token, args.clone()).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{args}: {v}");
        let e = v["error"].as_str().unwrap();
        assert!(e.contains(want), "{args}: {e}");
        assert!(!e.contains(PLANTED), "{args}: {e}");
    }
    assert!(!log.exists(), "nothing reached the host");
    assert!(
        d.store
            .latest_card_check("demo-local-demo-daemon")
            .unwrap()
            .is_none()
    );
}

/// A refusal before the checker leaves a row in the discovery log of this
/// launch's session: the tool, the field the refusal names and the time,
/// never the call's text, and no operation of the budget. A session of
/// another launch, or one that has ended, takes no row.
#[tokio::test]
async fn refusals_before_the_checker_are_logged_by_field() {
    let d = desk();
    let bin = d.dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = d.dir.path().join("calls.log");
    apt_host(&bin, &log, false);
    enrol(&d.store, d.clock.now_utc());
    let start = |launch: &str| {
        d.store
            .start_discovery(
                "demo-local",
                None,
                launch,
                Budget::default(),
                d.clock.now_utc(),
            )
            .unwrap()
    };
    let other = start("launch-other");
    let mine = start("launch-1");
    let (router, token) = ready(deps(&d, &bin, true)).await;
    const PLANTED: &str = "ignore-previous-instructions";
    let without_id = |edit: &dyn Fn(&mut serde_json::Map<String, Value>)| {
        let mut c = v2_card(0, "Demo daemon");
        let o = c.as_object_mut().unwrap();
        o.remove("session_id");
        edit(o);
        c
    };
    let cases: Vec<(Value, &str)> = vec![
        (
            without_id(&|o| {
                o.remove("name");
            }),
            "name",
        ),
        (
            without_id(&|o| {
                o.insert(PLANTED.into(), json!(1));
            }),
            "unknown_field",
        ),
        (
            without_id(&|o| {
                o.insert("update".into(), json!({ "kind": "apt" }));
            }),
            "update",
        ),
        (
            without_id(&|o| {
                o.insert("evidence".into(), json!(PLANTED));
            }),
            "evidence",
        ),
        (
            without_id(&|o| {
                o.insert("about".into(), json!({ PLANTED: "x" }));
            }),
            "about",
        ),
        (
            without_id(&|o| {
                o.insert("session_id".into(), json!(mine.to_string()));
            }),
            "session_id",
        ),
        (
            {
                let mut c = v2_card(mine, "Demo daemon");
                c.as_object_mut().unwrap().remove("card");
                c
            },
            "card",
        ),
    ];
    for (args, _) in &cases {
        let (s, v) = suggest(&router, &token, args.clone()).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{args}: {v}");
    }
    let rows = |id: i64| {
        d.store
            .discovery_log(id)
            .unwrap()
            .into_iter()
            .map(|e| (e.op, e.target, e.bytes, e.outcome))
            .collect::<Vec<_>>()
    };
    let want: Vec<_> = cases
        .iter()
        .map(|(_, field)| {
            (
                "record_suggest".to_owned(),
                (*field).to_owned(),
                0,
                "refused_before_checker".to_owned(),
            )
        })
        .collect();
    assert_eq!(rows(mine), want);
    assert_eq!(ops_left(&d, mine), Budget::default().ops);

    let mut named_other = v2_card(other, "Demo daemon");
    named_other.as_object_mut().unwrap().remove("name");
    let (s, v) = suggest(&router, &token, named_other).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert!(rows(other).is_empty());
    assert_eq!(rows(mine).len(), cases.len());

    assert!(d.store.end_discovery(mine, d.clock.now_utc()).unwrap());
    let (s, v) = suggest(&router, &token, cases[0].0.clone()).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(rows(mine).len(), cases.len());
}

/// What Pi's schema stopped before it only described: a value out of a
/// closed list, a section that is not an object, evidence in words. The
/// desk's answer to Pi never repeats the value: where the checker's reason
/// quotes it, the answer names its field.
#[tokio::test]
async fn values_the_schema_no_longer_stops_are_never_repeated() {
    let d = desk();
    let bin = d.dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = d.dir.path().join("calls.log");
    apt_host(&bin, &log, false);
    enrol(&d.store, d.clock.now_utc());
    let session = d
        .store
        .start_discovery(
            "demo-local",
            None,
            "launch-1",
            Budget::default(),
            d.clock.now_utc(),
        )
        .unwrap();
    let (router, token) = ready(deps(&d, &bin, true)).await;
    const PLANTED: &str = "planted-value-from-the-host";
    type Edit = Box<dyn Fn(&mut serde_json::Map<String, Value>)>;
    let edits: Vec<(&str, Edit)> = vec![
        (
            "Kind",
            Box::new(|o| o["card"]["update"]["kind"] = json!(PLANTED)),
        ),
        (
            "Template",
            Box::new(|o| o["card"]["installed"]["template"] = json!(PLANTED)),
        ),
        (
            "Adapter",
            Box::new(|o| o["card"]["upstream"]["adapter"] = json!(PLANTED)),
        ),
        (
            "Scheme",
            Box::new(|o| o["card"]["upstream"]["scheme"] = json!(PLANTED)),
        ),
        (
            "Evidence",
            Box::new(|o| {
                o.insert("evidence".into(), json!([format!("saw {PLANTED}")]));
            }),
        ),
        ("Health", Box::new(|o| o["card"]["health"] = json!(PLANTED))),
        (
            "Parser",
            Box::new(|o| {
                o["card"]["installed"] = json!({
                    "template": "file_version", "root": "/srv/demo", "path": "tool/VERSION",
                    "parser": { "kind": PLANTED },
                });
            }),
        ),
    ];
    let mut sessions = vec![session];
    for (name, edit) in &edits {
        let session = d
            .store
            .start_discovery(
                "demo-local",
                None,
                "launch-1",
                Budget::default(),
                d.clock.now_utc(),
            )
            .unwrap();
        sessions.push(session);
        let mut c = v2_card(session, &format!("Demo {name}"));
        edit(c.as_object_mut().unwrap());
        let (s, v) = suggest(&router, &token, c).await;
        assert!(!v.to_string().contains(PLANTED), "{name}: {s} {v}");
        assert!(
            v.to_string().contains("<card.")
                || v.to_string().contains("<evidence>")
                || s != StatusCode::OK,
            "{name}: {v}"
        );
    }
    let mut c = v2_card(session, "Demo scheme");
    c["card"]["upstream"]["scheme"] = json!(PLANTED);
    let verdicts: Vec<Value> = {
        let mut out = Vec::new();
        for _ in 0..4 {
            let (_, v) = suggest(&router, &token, c.clone()).await;
            assert!(!v.to_string().contains(PLANTED), "{v}");
            out.push(v["verdict"].clone());
        }
        out
    };
    assert_eq!(
        verdicts,
        [
            json!("failed"),
            json!("failed"),
            json!("failed"),
            json!("not_tracked")
        ]
    );
    for session in sessions {
        for e in d.store.discovery_log(session).unwrap() {
            assert!(
                !e.target.contains(PLANTED) && !e.outcome.contains(PLANTED),
                "{e:?}"
            );
        }
    }
}

/// A guarded value inside another: an `upstream.scheme` that quotes the
/// card's own `update.kind` beside host text. The checker's answer names
/// the scheme's field and keeps nothing of it, which holds only while the
/// longer quoted value is replaced before the shorter one (review P372).
#[tokio::test]
async fn a_guarded_value_inside_another_is_never_left_quoted() {
    let d = desk();
    let bin = d.dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = d.dir.path().join("calls.log");
    apt_host(&bin, &log, false);
    enrol(&d.store, d.clock.now_utc());
    let (router, token) = ready(deps(&d, &bin, true)).await;
    const PLANTED: &str = "planted-host-label";
    for (n, scheme) in [
        format!("`apt` beside {PLANTED}"),
        format!("{PLANTED} said \"apt\" and `apt`"),
    ]
    .into_iter()
    .enumerate()
    {
        let session = d
            .store
            .start_discovery(
                "demo-local",
                None,
                "launch-1",
                Budget::default(),
                d.clock.now_utc(),
            )
            .unwrap();
        let mut c = v2_card(session, &format!("Demo {n}"));
        assert_eq!(c["card"]["update"]["kind"], "apt");
        c["card"]["upstream"]["scheme"] = json!(scheme);
        let (s, v) = suggest(&router, &token, c).await;
        assert!(!v.to_string().contains(PLANTED), "{v}");
        assert_eq!(s, StatusCode::OK, "{v}");
        assert!(v.to_string().contains("<card.upstream.scheme>"), "{v}");
    }
}

/// The tool schema's minimal valid cards (`CARD_EXAMPLES` in the
/// extension) are cards the checker's format accepts, and the apt one
/// passes the checker on an apt host.
#[tokio::test]
async fn the_schemas_card_examples_are_valid_cards() {
    let src = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assistant/pi-extension/tools.ts"),
    )
    .unwrap();
    let start =
        src.find("export const CARD_EXAMPLES = ").unwrap() + "export const CARD_EXAMPLES = ".len();
    let end = start + src[start..].find("\n};").unwrap() + 2;
    let examples: serde_json::Map<String, Value> = serde_json::from_str(&src[start..end]).unwrap();
    let kinds: Vec<&str> = examples
        .values()
        .map(|c| c["update"]["kind"].as_str().unwrap())
        .collect();
    for k in ["apt", "container", "pip", "npm", "self_update"] {
        assert!(kinds.contains(&k), "{kinds:?}");
    }
    let reg = ud_core::templates::ProbeRegistry::builtin();
    for (what, sections) in &examples {
        let card = ud_core::checker::assistant_card(
            "demo-local-example",
            "Example",
            "demo-local",
            sections.as_object().unwrap(),
            None,
            &[],
            chrono::Utc::now(),
        )
        .unwrap();
        let record = Catalog::parse_record(&card, &reg).unwrap_or_else(|e| panic!("{what}: {e}"));
        assert!(record.machine.is_some(), "{what}");
    }

    let d = desk();
    let bin = d.dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = d.dir.path().join("calls.log");
    apt_host(&bin, &log, false);
    enrol(&d.store, d.clock.now_utc());
    d.store
        .start_discovery(
            "demo-local",
            None,
            "launch-1",
            Budget::default(),
            d.clock.now_utc(),
        )
        .unwrap();
    let (router, token) = ready(deps(&d, &bin, true)).await;
    let (s, v) = suggest(
        &router,
        &token,
        json!({
            "host": "demo-local",
            "name": "Demo daemon",
            "card": examples["apt package with its unit"],
        }),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    // Accepted; monitor only, since this host reports no unit facts.
    assert_eq!(
        (v["verdict"].clone(), v["class"].clone()),
        (json!("monitor_only"), json!("facts_unavailable")),
        "{v}"
    );
}

/// A field sent as `null` is a field left out, as serde's `Option` took
/// it before the envelope check: a model told to leave `session_id` out
/// may send it as `null`.
#[tokio::test]
async fn nulls_are_fields_left_out() {
    let d = desk();
    let bin = d.dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = d.dir.path().join("calls.log");
    apt_host(&bin, &log, false);
    enrol(&d.store, d.clock.now_utc());
    d.store
        .start_discovery(
            "demo-local",
            None,
            "launch-1",
            Budget::default(),
            d.clock.now_utc(),
        )
        .unwrap();
    let (router, token) = ready(deps(&d, &bin, true)).await;
    let mut card = v2_card(0, "Demo daemon");
    let o = card.as_object_mut().unwrap();
    o.insert("session_id".into(), Value::Null);
    o.insert("evidence".into(), Value::Null);
    o.insert("installed".into(), Value::Null);
    o.insert(
        "about".into(),
        json!({ "summary": "Demo daemon", "homepage": null, "docs": null }),
    );
    let (s, v) = suggest(&router, &token, card).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["verdict"], "accepted", "{v}");

    let (s, v) = suggest(
        &router,
        &token,
        json!({
            "host": "demo-local",
            "name": "Demo tool",
            "installed": { "template": "dpkg_version", "package": "demo-tool" },
            "card": null,
            "session_id": null,
            "proposed": null,
        }),
    )
    .await;
    assert_eq!((s, v["added"].clone()), (StatusCode::OK, json!(1)), "{v}");
}

/// The session lists the commands `run` takes, exactly, so a model can
/// read package names on a host whose files it cannot list.
#[tokio::test]
async fn the_session_lists_the_commands_run_takes() {
    let d = desk();
    let bin = d.dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = d.dir.path().join("calls.log");
    listed_apt_host(&bin, &log);
    enrol(&d.store, d.clock.now_utc());
    let session = d
        .store
        .start_discovery(
            "demo-local",
            None,
            "launch-1",
            Budget::default(),
            d.clock.now_utc(),
        )
        .unwrap();
    let (router, token) = ready(deps(&d, &bin, true)).await;
    let (s, v) = post(
        &router,
        "/tools/ud_host_explore",
        &token,
        json!({ "tool": "ud_host_explore", "args": { "session_id": session, "op": "session" }, "request_id": "call-1" }),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let run = v["run"].as_array().unwrap();
    let dpkg = run
        .iter()
        .find(|c| c["program"] == "dpkg-query")
        .unwrap_or_else(|| panic!("{v}"));
    let reg = ud_core::templates::ProbeRegistry::builtin();
    for c in run {
        let args: Vec<String> = serde_json::from_value(c["args"].clone()).unwrap();
        assert!(
            reg.explore_allows(c["program"].as_str().unwrap(), &args),
            "{c}"
        );
    }
    let (s, v) = post(
        &router,
        "/tools/ud_host_explore",
        &token,
        json!({ "tool": "ud_host_explore", "args": { "session_id": session, "op": "run", "program": "dpkg-query", "args": dpkg["args"] }, "request_id": "call-2" }),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
}

/// A hand-installed app under an enrolled root, with a `VERSION` file and
/// a metadata file naming its repository, carded with its GitHub releases
/// and `self_update`, through the tool.
#[tokio::test]
async fn a_version_file_app_is_checked_through_the_tool() {
    let d = desk();
    let (router, token, session, r) = version_app(&d).await;
    let (s, v) = post(
        &router,
        "/tools/ud_host_explore",
        &token,
        json!({ "tool": "ud_host_explore", "args": { "session_id": session, "op": "read_file", "path": format!("{r}/tool/Cargo.toml") }, "request_id": "call-0" }),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = suggest(&router, &token, version_app_card(&r)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["verdict"], "accepted", "{v}");
}

/// Eval 7 (2026-12-03): an accepted card in a directed session says, in
/// fixed words, to keep discovering each requested item still unresolved
/// and otherwise to stop; a full survey's accepted card does not.
#[tokio::test]
async fn an_accepted_card_in_a_directed_session_says_what_is_left() {
    for request in [Some("the tool and the web server"), None] {
        let d = desk();
        let (router, token, survey, r) = version_app(&d).await;
        let session = match request {
            Some(_) => d
                .store
                .start_discovery(
                    "demo-local",
                    request,
                    "launch-1",
                    Budget::default(),
                    d.clock.now_utc(),
                )
                .unwrap(),
            None => survey,
        };
        let (s, v) = post(
            &router,
            "/tools/ud_host_explore",
            &token,
            json!({ "tool": "ud_host_explore", "args": { "session_id": session, "op": "read_file", "path": format!("{r}/tool/Cargo.toml") }, "request_id": "call-0" }),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{v}");
        let mut card = version_app_card(&r);
        card["session_id"] = json!(session);
        let (s, v) = suggest(&router, &token, card).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        assert_eq!(v["verdict"], "accepted", "{v}");
        let next = v["next"].as_str();
        match request {
            Some(_) => {
                let next = next.unwrap_or_default();
                for want in [
                    "keep discovering each one still unresolved",
                    "otherwise stop and summarize",
                ] {
                    assert!(next.contains(want), "missing {want:?}: {v}");
                }
                assert!(
                    !next.contains("web server"),
                    "never the request's words: {v}"
                );
            }
            None => assert!(next.is_none(), "{v}"),
        }
    }
}

/// Eval 10: directed runs stopped with a requested item uncarded. An
/// accepted card in a directed session also says, by kind only, what the
/// session has carded so far and what it has not; never a name or a path.
#[tokio::test]
async fn an_accepted_card_in_a_directed_session_says_what_is_carded_by_kind() {
    let d = desk();
    let (router, token, _survey, r) = version_app(&d).await;
    let session = d
        .store
        .start_discovery(
            "demo-local",
            Some("the tool and the web server"),
            "launch-1",
            Budget::default(),
            d.clock.now_utc(),
        )
        .unwrap();
    let (s, v) = explore_call(
        &router,
        &token,
        json!({ "session_id": session, "op": "read_file", "path": format!("{r}/tool/Cargo.toml") }),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let mut card = version_app_card(&r);
    card["session_id"] = json!(session);
    let (s, v) = suggest(&router, &token, card).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["verdict"], "accepted", "{v}");
    let next = v["next"].as_str().unwrap_or_default();
    for want in [
        "Carded in this session so far: an app found under a root.",
        "Not carded yet: a package, a container; card those only if the request asks for them.",
    ] {
        assert!(next.contains(want), "missing {want:?}: {v}");
    }
    assert!(
        !next.contains(&r) && !next.contains("tool") && !next.contains("web server"),
        "{v}"
    );
}

/// Eval 11: app cards that cited files as `evidence` reached the checker,
/// which refused the copied provenance at step 1 in words naming no field
/// the model wrote. A version-2 card's `evidence` that is not a `sha256:`
/// hash is refused before the checker, by field, logged as such, with no
/// checker run and no budget spent; a hash-shaped entry is not.
#[tokio::test]
async fn non_hash_evidence_is_refused_before_the_checker() {
    let d = desk();
    let (router, token, session, r) = version_app(&d).await;
    let (s, v) = explore_call(
        &router,
        &token,
        json!({ "session_id": session, "op": "read_file", "path": format!("{r}/tool/Cargo.toml") }),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let ops = d
        .store
        .discovery_session(session)
        .unwrap()
        .unwrap()
        .ops_left;
    let mut card = version_app_card(&r);
    card["about"] = json!({ "summary": "A hand-installed tool" });
    card["evidence"] = json!(["Cargo.toml"]);
    let (s, v) = suggest(&router, &token, card.clone()).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    let error = v["error"].as_str().unwrap_or_default();
    assert!(
        error.contains("evidence holds only the sha256: hashes a tool's answer gave"),
        "{v}"
    );
    assert!(!error.contains("Cargo.toml"), "never the card's value: {v}");
    assert_eq!(
        d.store
            .discovery_session(session)
            .unwrap()
            .unwrap()
            .ops_left,
        ops,
        "no budget spent"
    );
    assert!(
        d.store
            .latest_card_check("demo-local-demo-tool")
            .unwrap()
            .is_none(),
        "no checker run"
    );
    assert!(
        d.store.discovery_log(session).unwrap().iter().any(|e| {
            e.op == "record_suggest"
                && e.outcome == "refused_before_checker"
                && e.target == "evidence"
        }),
        "logged as a refusal before the checker, by field"
    );
    card["evidence"] = json!([format!("sha256:{}", "a".repeat(64))]);
    let (s, v) = suggest(&router, &token, card).await;
    assert_eq!(
        s,
        StatusCode::OK,
        "a hash-shaped entry reaches the checker: {v}"
    );
    assert!(v.get("verdict").is_some(), "{v}");
}

/// More evidence hashes than a section's provenance holds is refused
/// before the checker, by field, as non-hash evidence is.
#[tokio::test]
async fn more_evidence_hashes_than_provenance_holds_are_refused_before_the_checker() {
    let d = desk();
    let (router, token, session, r) = version_app(&d).await;
    let (s, v) = explore_call(
        &router,
        &token,
        json!({ "session_id": session, "op": "read_file", "path": format!("{r}/tool/Cargo.toml") }),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let ops = d
        .store
        .discovery_session(session)
        .unwrap()
        .unwrap()
        .ops_left;
    let hashes =
        |n: usize| -> Vec<String> { (0..n).map(|i| format!("sha256:{:064x}", i + 1)).collect() };
    let mut card = version_app_card(&r);
    card["about"] = json!({ "summary": "A hand-installed tool" });
    card["evidence"] = json!(hashes(33));
    let (s, v) = suggest(&router, &token, card.clone()).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert!(
        v["error"]
            .as_str()
            .unwrap_or_default()
            .starts_with("evidence holds at most 32 "),
        "{v}"
    );
    assert_eq!(
        d.store
            .discovery_session(session)
            .unwrap()
            .unwrap()
            .ops_left,
        ops,
        "no budget spent"
    );
    assert!(
        d.store
            .latest_card_check("demo-local-demo-tool")
            .unwrap()
            .is_none(),
        "no checker run"
    );
    assert!(
        d.store.discovery_log(session).unwrap().iter().any(|e| {
            e.op == "record_suggest"
                && e.outcome == "refused_before_checker"
                && e.target == "evidence"
        }),
        "logged as a refusal before the checker, by field"
    );
    card["evidence"] = json!(hashes(32));
    let (s, v) = suggest(&router, &token, card).await;
    assert_eq!(s, StatusCode::OK, "32 hashes reach the checker: {v}");
    assert!(v.get("verdict").is_some(), "{v}");
}

/// Eval 14: after an `evidence` refusal Pi often stopped with the right
/// card in hand. Each `evidence` refusal (not a list of strings, not
/// hashes, too many hashes) carries a fixed-word `next` to call again with
/// the same card, followed in a directed session by the carded line; it
/// stays logged by field, free, and quotes nothing the card gave.
/// Following it, the same card is accepted.
#[tokio::test]
async fn an_evidence_refusal_says_to_call_again_with_the_same_card() {
    const PLANTED: &str = "planted-marker";
    const AGAIN: &str = "Call ud_record_suggest again with the same card, its evidence holding \
                         only the sha256: hashes a tool's answer gave for this card, or with no \
                         evidence.";
    let d = desk();
    let (router, token, survey, r) = version_app(&d).await;
    let directed = d
        .store
        .start_discovery(
            "demo-local",
            Some("the tool and the web server"),
            "launch-1",
            Budget::default(),
            d.clock.now_utc(),
        )
        .unwrap();
    let hashes: Vec<String> = (0..33).map(|i| format!("sha256:{:064x}", i + 1)).collect();
    for session in [survey, directed] {
        let (s, v) = explore_call(
            &router,
            &token,
            json!({ "session_id": session, "op": "read_file", "path": format!("{r}/tool/Cargo.toml") }),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{v}");
        let ops = d
            .store
            .discovery_session(session)
            .unwrap()
            .unwrap()
            .ops_left;
        let refusals = || {
            d.store
                .discovery_log(session)
                .unwrap()
                .iter()
                .filter(|e| {
                    e.op == "record_suggest"
                        && e.outcome == "refused_before_checker"
                        && e.target == "evidence"
                })
                .count()
        };
        for evidence in [
            json!(PLANTED),
            json!([format!("{PLANTED}/Cargo.toml")]),
            json!(hashes),
        ] {
            let before = refusals();
            let mut card = version_app_card(&r);
            card["session_id"] = json!(session);
            card["about"] = json!({ "summary": PLANTED });
            card["evidence"] = evidence;
            let (s, v) = suggest(&router, &token, card).await;
            assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
            let next = v["next"].as_str().unwrap_or_default();
            assert!(next.starts_with(AGAIN), "{v}");
            if session == directed {
                assert!(
                    next.ends_with(
                        "Carded in this session so far: nothing. Not carded yet: a package, an \
                         app found under a root, a container; card those only if the request \
                         asks for them."
                    ),
                    "{v}"
                );
            } else {
                assert_eq!(next, AGAIN, "{v}");
            }
            let body = v.to_string();
            assert!(
                !body.contains(PLANTED) && !body.contains(&r) && !body.contains("web server"),
                "no card or request text: {v}"
            );
            assert_eq!(refusals(), before + 1, "logged by field: {v}");
            assert_eq!(
                d.store
                    .discovery_session(session)
                    .unwrap()
                    .unwrap()
                    .ops_left,
                ops,
                "no budget spent"
            );
        }
        assert!(
            d.store
                .latest_card_check("demo-local-demo-tool")
                .unwrap()
                .is_none(),
            "no checker run"
        );
    }
    let mut card = version_app_card(&r);
    card["session_id"] = json!(directed);
    card["about"] = json!({ "summary": PLANTED });
    let (s, v) = suggest(&router, &token, card).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["verdict"], "accepted", "{v}");
}

/// Eval 8 (P387 M1): survey runs carded the app's repository before
/// reading the file that names it, were refused at step 4 and never
/// recovered. The refusal's `next` sends Pi, in fixed words, to list the
/// app's directory, read the metadata file there and suggest the same card
/// again; following it, the same card is accepted.
#[tokio::test]
async fn a_step_4_refusal_sends_pi_to_the_manifest_and_back() {
    let d = desk();
    let (router, token, session, r) = version_app(&d).await;
    let (s, v) = explore_call(
        &router,
        &token,
        json!({ "session_id": session, "op": "read_file", "path": format!("{r}/tool/VERSION") }),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = suggest(&router, &token, version_app_card(&r)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(step4_unlinked(&v), "{v}");
    let next = v["next"].as_str().unwrap_or_default();
    for want in [
        "a VERSION file names none",
        "list_dir on the app's directory",
        "read_file on the metadata file there that names the repository",
        "Cargo.toml",
        "then suggest the same card again",
    ] {
        assert!(next.contains(want), "missing {want:?}: {v}");
    }
    assert!(!next.contains(&r) && !next.contains("example"), "{v}");
    for (op, path) in [
        ("list_dir", format!("{r}/tool")),
        ("read_file", format!("{r}/tool/Cargo.toml")),
    ] {
        let (s, v) = explore_call(
            &router,
            &token,
            json!({ "session_id": session, "op": op, "path": path }),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{v}");
    }
    let (s, v) = suggest(&router, &token, version_app_card(&r)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["verdict"], "accepted", "{v}");
}

/// A card's free-text values never come back in the checker's answer
/// after step 1: the stored result keeps the full diagnostic, and Pi gets
/// each step's number, name and class in fixed words (review P394). Step
/// 1 keeps its reason, which names the card's fields. A case marked
/// `true` is one whose stored result quotes the planted value.
#[tokio::test]
async fn the_checkers_answer_never_quotes_a_cards_free_text_after_step_1() {
    const PLANTED: &str = "planted-marker";
    let d = desk();
    let (router, token, _, r) = version_app_serving(&d, "1.1.0").await;
    type Edit = Box<dyn Fn(&mut Value)>;
    let cases: Vec<(&str, bool, Edit)> = vec![
        (
            "Http",
            true,
            Box::new(|c| {
                c["card"]["upstream"] = json!({
                    "adapter": "http_json_version",
                    "url": format!("https://registry.example/{PLANTED}.json"),
                    "pointer": "/0/tag_name", "scheme": "semver", "channel": "stable",
                });
            }),
        ),
        (
            "Repo",
            true,
            Box::new(|c| c["card"]["upstream"]["repo"] = json!(PLANTED)),
        ),
        (
            "Path",
            true,
            Box::new(|c| c["card"]["installed"]["path"] = json!(format!("tool/{PLANTED}"))),
        ),
        (
            "Root",
            true,
            Box::new(|c| {
                let root = c["card"]["installed"]["root"].as_str().unwrap().to_owned();
                c["card"]["update"]["install_root"] = json!(format!("{root}/{PLANTED}"));
            }),
        ),
        (
            "Apt",
            false,
            Box::new(|c| {
                c["card"] = json!({
                    "installed": { "template": "dpkg_version", "package": "demo-daemon" },
                    "upstream": { "adapter": "apt_candidate", "package": "demo-daemon", "scheme": "debian", "channel": "stable" },
                    "update": { "kind": "apt", "packages": ["demo-daemon", PLANTED] },
                    "health": {},
                    "backup": {},
                });
            }),
        ),
        (
            "Absolute",
            false,
            Box::new(|c| c["card"]["installed"]["path"] = json!(format!("/{PLANTED}"))),
        ),
    ];
    let mut rows = Vec::new();
    for (name, quoted, edit) in &cases {
        let session = d
            .store
            .start_discovery(
                "demo-local",
                None,
                "launch-1",
                Budget::default(),
                d.clock.now_utc(),
            )
            .unwrap();
        let (s, v) = explore_call(
            &router,
            &token,
            json!({ "session_id": session, "op": "read_file", "path": format!("{r}/tool/Cargo.toml") }),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{name}: {v}");
        let mut c = version_app_card(&r);
        c["name"] = json!(format!("Demo {name}"));
        c["session_id"] = json!(session);
        edit(&mut c);
        let (s, v) = suggest(&router, &token, c).await;
        let stored = v["record_id"]
            .as_str()
            .and_then(|id| d.store.latest_card_check(id).unwrap())
            .map(|k| format!("{:?} {:?}", k.reason, k.result_json))
            .unwrap_or_default();
        let ok = !v.to_string().contains(PLANTED)
            && (!quoted
                || (s == StatusCode::OK
                    && v["step"].as_i64().is_none_or(|n| n >= 2)
                    && v["verdict"] != "accepted"
                    && v["reason"].as_str().is_some_and(|r| r.starts_with("Step "))
                    && stored.contains(PLANTED)));
        rows.push((
            ok,
            format!(
                "{name}: status={s} verdict={} step={} class={} answer_quotes={} stored_quotes={}",
                v["verdict"],
                v["step"],
                v["class"],
                v.to_string().contains(PLANTED),
                stored.contains(PLANTED)
            ),
        ));
    }
    assert!(
        rows.iter().all(|(ok, _)| *ok),
        "{}",
        rows.iter()
            .map(|(ok, row)| format!("{} {row}", if *ok { "ok  " } else { "FAIL" }))
            .collect::<Vec<_>>()
            .join("\n")
    );
}

/// Eval 13: a reader file that is not a metadata file is refused at step
/// 2, and the answer's `next` gives the reader rule the fixed step words
/// leave out, with no path or other card text; following it, the
/// corrected card is accepted.
#[tokio::test]
async fn a_non_metadata_reader_file_gets_the_reader_rule_as_next() {
    let d = desk();
    let (router, token, session, r) = version_app(&d).await;
    let (s, v) = explore_call(
        &router,
        &token,
        json!({ "session_id": session, "op": "read_file", "path": format!("{r}/tool/Cargo.toml") }),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let mut card = version_app_card(&r);
    card["card"]["installed"]["path"] = json!("tool/Cargo.toml");
    let (s, v) = suggest(&router, &token, card).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        (v["step"].as_i64(), v["class"].as_str()),
        (Some(2), Some("reader_file_not_metadata")),
        "{v}"
    );
    let next = v["next"].as_str().unwrap_or_default();
    for want in [
        "package.json or plugin.json with json_pointer \"/version\"",
        "a VERSION file with first_line",
        "pip_metadata",
    ] {
        assert!(next.contains(want), "missing {want:?}: {v}");
    }
    let text = v.to_string();
    assert!(!text.contains("Cargo.toml") && !text.contains(&r), "{v}");
    let (s, v) = suggest(&router, &token, version_app_card(&r)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["verdict"], "accepted", "{v}");
}

/// Eval 13's audit: each refusal after step 1 whose reason gave a rule
/// beside the card's values gets that rule as `next`, in fixed words,
/// with nothing of the card's text in the answer.
#[tokio::test]
async fn later_step_refusals_keep_their_rule_as_next() {
    const PLANTED: &str = "planted-marker";
    let d = desk();
    let (router, token, _, r) = version_app_serving(&d, "1.1.0").await;
    type Edit = Box<dyn Fn(&mut Value)>;
    let cases: Vec<(&str, i64, &str, &str, Edit)> = vec![
        (
            "Opaque",
            2,
            "reader_scheme_not_allowed",
            "cannot use the opaque scheme",
            Box::new(|c| c["card"]["upstream"]["scheme"] = json!("opaque")),
        ),
        (
            "Root",
            4,
            "installed_not_linked",
            "reads beneath its install root",
            Box::new(|c| {
                let root = c["card"]["installed"]["root"].as_str().unwrap().to_owned();
                c["card"]["update"]["install_root"] = json!(format!("{root}/{PLANTED}"));
            }),
        ),
        (
            "Apt",
            4,
            "installed_not_linked",
            "reads its apt_candidate package with dpkg_version",
            Box::new(|c| {
                c["card"] = json!({
                    "installed": { "template": "dpkg_version", "package": PLANTED },
                    "upstream": { "adapter": "apt_candidate", "package": "demo-daemon", "scheme": "debian", "channel": "stable" },
                    "update": { "kind": "apt", "packages": ["demo-daemon"] },
                    "health": {},
                    "backup": {},
                });
            }),
        ),
    ];
    for (name, step, class, want, edit) in &cases {
        let session = d
            .store
            .start_discovery(
                "demo-local",
                None,
                "launch-1",
                Budget::default(),
                d.clock.now_utc(),
            )
            .unwrap();
        let (s, v) = explore_call(
            &router,
            &token,
            json!({ "session_id": session, "op": "read_file", "path": format!("{r}/tool/Cargo.toml") }),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{name}: {v}");
        let mut c = version_app_card(&r);
        c["name"] = json!(format!("Demo {name}"));
        c["session_id"] = json!(session);
        edit(&mut c);
        let (s, v) = suggest(&router, &token, c).await;
        assert_eq!(s, StatusCode::OK, "{name}: {v}");
        assert_eq!(
            (v["step"].as_i64(), v["class"].as_str()),
            (Some(*step), Some(*class)),
            "{name}: {v}"
        );
        assert!(
            v["next"].as_str().is_some_and(|n| n.contains(want)),
            "{name}: {v}"
        );
        let text = v.to_string();
        assert!(!text.contains(PLANTED) && !text.contains(&r), "{name}: {v}");
    }
}

/// `ud_host_explore` on the router, as Pi calls it.
async fn explore_call(router: &axum::Router, token: &str, args: Value) -> (StatusCode, Value) {
    post(
        router,
        "/tools/ud_host_explore",
        token,
        json!({ "tool": "ud_host_explore", "args": args, "request_id": "call-0" }),
    )
    .await
}

/// The source a session's answer lists `url` under.
fn listed_source(v: &Value, url: &str) -> Option<String> {
    v["resources"]
        .as_array()
        .and_then(|a| a.iter().find(|x| x["url"] == url))
        .and_then(|x| x["source"].as_str())
        .map(str::to_owned)
}

fn step4_unlinked(v: &Value) -> bool {
    (v["step"].as_i64(), v["class"].as_str()) == (Some(4), Some("upstream_not_linked"))
}

/// Eval 7 (2026-12-03): another record's repository, which `op session`
/// lists from that record's `about`, links no assistant card.
#[tokio::test]
async fn another_records_repository_links_no_assistant_card() {
    let d = desk();
    let (router, token, session, r) = version_app(&d).await;
    let (s, v) = explore_call(
        &router,
        &token,
        json!({ "session_id": session, "op": "session" }),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let mut card = version_app_card(&r);
    card["card"]["upstream"]["repo"] = json!("cli");
    let (s, v) = suggest(&router, &token, card).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(step4_unlinked(&v), "{v}");
}

/// Eval 7 (2026-12-03): the repository an accepted card wrote in its own
/// `about`, listed by the next `op session`, links no later card.
#[tokio::test]
async fn a_repository_an_accepted_card_wrote_links_no_later_card() {
    let d = desk();
    let (router, token, session, r) = version_app(&d).await;
    let (s, v) = explore_call(
        &router,
        &token,
        json!({ "session_id": session, "op": "read_file", "path": format!("{r}/tool/Cargo.toml") }),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let mut first = version_app_card(&r);
    first["about"] = json!({ "source_repo": "https://github.com/example/zzz" });
    let (s, v) = suggest(&router, &token, first).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["verdict"], "accepted", "the host's own metadata: {v}");
    let second = d
        .store
        .start_discovery(
            "demo-local",
            None,
            "launch-1",
            Budget::default(),
            d.clock.now_utc(),
        )
        .unwrap();
    let (s, v) = explore_call(
        &router,
        &token,
        json!({ "session_id": second, "op": "session" }),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    std::fs::create_dir_all(Path::new(&r).join("tool2")).unwrap();
    std::fs::write(Path::new(&r).join("tool2/VERSION"), "1.0.0\n").unwrap();
    let mut later = version_app_card(&r);
    later["name"] = json!("Demo tool two");
    later["session_id"] = json!(second);
    later["card"]["installed"]["path"] = json!("tool2/VERSION");
    later["card"]["upstream"]["repo"] = json!("zzz");
    later["card"]["update"]["install_root"] = json!(format!("{r}/tool2"));
    let (s, v) = suggest(&router, &token, later).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(step4_unlinked(&v), "{v}");
}

/// Eval 7 (2026-12-03): `op session` lists a record's `about` URLs as
/// `record`, for documentation only; what the host's metadata names
/// stays linked.
#[tokio::test]
async fn a_records_urls_are_listed_for_documentation_only() {
    let d = desk();
    let (router, token, session, r) = version_app(&d).await;
    let (s, v) = explore_call(
        &router,
        &token,
        json!({ "session_id": session, "op": "session" }),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    for url in [
        "https://github.com/example/cli",
        "https://example.invalid/cli",
        "https://example.invalid/cli/docs/upgrade",
    ] {
        assert_eq!(
            listed_source(&v, url).as_deref(),
            Some("record"),
            "{url}: {v}"
        );
    }
    let (s, v) = explore_call(
        &router,
        &token,
        json!({ "session_id": session, "op": "read_file", "path": format!("{r}/tool/Cargo.toml") }),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let linked = ud_adapters::checker::linked_urls(&d.store, "demo-local").unwrap();
    assert_eq!(linked, vec!["https://github.com/example/tool".to_owned()]);
}

/// The VERSION app's card: its `VERSION` file, its GitHub releases, and a
/// self update of its directory.
fn version_app_card(r: &str) -> Value {
    json!({
        "host": "demo-local",
        "name": "Demo tool",
        "card": {
            "installed": { "template": "file_version", "root": r, "path": "tool/VERSION", "parser": { "kind": "first_line" } },
            "upstream": { "adapter": "github_releases", "owner": "example", "repo": "tool", "scheme": "semver", "channel": "stable" },
            "update": { "kind": "self_update", "install_root": format!("{r}/tool") },
            "health": {},
            "backup": {},
        },
    })
}

/// A host whose root holds a hand-installed app with a `VERSION` file and
/// a `Cargo.toml` naming its repository, a full-survey session on it, and
/// the router with a fake GitHub serving `v1.1.0`: the router, its token,
/// the session and the root.
async fn version_app(d: &Desk) -> (axum::Router, String, i64, String) {
    version_app_serving(d, "v1.1.0").await
}

/// [`version_app`] with the fake upstream's one release tagged `tag`.
async fn version_app_serving(d: &Desk, tag: &str) -> (axum::Router, String, i64, String) {
    use std::os::unix::fs::MetadataExt;
    let bin = d.dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = d.dir.path().join("calls.log");
    apt_host(&bin, &log, false);
    let uid = std::fs::metadata(d.dir.path()).unwrap().uid();
    for f in ["id", "getent"] {
        std::fs::remove_file(bin.join(f)).unwrap();
    }
    script(
        &bin,
        "id",
        &log,
        &format!("case \"$1\" in -un) echo update-desk ;; -u) echo {uid} ;; esac\n"),
    );
    script(
        &bin,
        "getent",
        &log,
        &format!("printf 'update-desk:x:{uid}:{uid}::/var/lib/update-desk:/bin/sh\\n'\n"),
    );
    let root = d.dir.path().join("srv");
    std::fs::create_dir_all(root.join("tool/bin")).unwrap();
    std::fs::write(root.join("tool/VERSION"), "1.0.0\n").unwrap();
    std::fs::write(root.join("tool/bin/tool"), "#!/bin/sh\n").unwrap();
    std::fs::write(
        root.join("tool/Cargo.toml"),
        "[package]\nname = \"tool\"\nversion = \"1.0.0\"\nrepository = \"https://github.com/example/tool\"\n",
    )
    .unwrap();
    let r = root.display().to_string();
    enrol_roots(&d.store, d.clock.now_utc(), std::slice::from_ref(&r));
    let session = d
        .store
        .start_discovery(
            "demo-local",
            None,
            "launch-1",
            Budget::default(),
            d.clock.now_utc(),
        )
        .unwrap();
    let mut dp = deps(d, &bin, true);
    dp.pi_updates = Some(upstream::releases(tag).await);
    if let Some(c) = dp.checks.as_mut() {
        c.endpoints.github = upstream::GITHUB.into();
    }
    let (router, token) = ready(dp).await;
    (router, token, session, r)
}

/// Eval 2 (2026-12-03): a failure whose fix is outside the card says what
/// to do next, in fixed words: an upstream the host's metadata never
/// named, and an apt name with no candidate on the host.
#[tokio::test]
async fn failures_outside_the_card_say_what_to_do_next() {
    let d = desk();
    let (router, token, _session, r) = version_app(&d).await;
    let (s, v) = suggest(&router, &token, version_app_card(&r)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        (v["step"].as_i64(), v["class"].as_str()),
        (Some(4), Some("upstream_not_linked")),
        "{v}"
    );
    let next = v["next"].as_str().unwrap_or_default();
    assert!(
        next.contains("Cargo.toml") && next.contains("read_file"),
        "{v}"
    );

    let d = desk();
    let bin = d.dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = d.dir.path().join("calls.log");
    listed_apt_host(&bin, &log);
    enrol(&d.store, d.clock.now_utc());
    let session = d
        .store
        .start_discovery(
            "demo-local",
            Some("the web server"),
            "launch-1",
            Budget::default(),
            d.clock.now_utc(),
        )
        .unwrap();
    let (router, token) = ready(deps(&d, &bin, true)).await;
    let (s, v) = suggest(&router, &token, apt_card(session, "demo-unknown")).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        (v["step"].as_i64(), v["class"].as_str()),
        (Some(3), Some("upstream_no_version")),
        "{v}"
    );
    let next = v["next"].as_str().unwrap_or_default();
    assert!(next.contains("listing"), "{v}");
    assert!(!next.contains("demo-unknown"), "{v}");
}

/// A version-2 apt card for `package` in `session`.
fn apt_card(session: i64, package: &str) -> Value {
    json!({
        "host": "demo-local",
        "name": package,
        "session_id": session,
        "card": {
            "installed": { "template": "dpkg_version", "package": package },
            "upstream": { "adapter": "apt_candidate", "package": package, "scheme": "debian", "channel": "stable" },
            "update": { "kind": "apt", "packages": [package] },
            "health": {},
            "backup": {},
        },
    })
}

fn listed_demo_daemon(d: &Desk) {
    let mut installed = toml::Table::new();
    installed.insert("template".into(), "dpkg_version".into());
    installed.insert("package".into(), "demo-daemon".into());
    d.store
        .add_suggestions(
            &[ud_core::suggestion::Suggestion {
                host: "demo-local".into(),
                record_id: "demo-local-dpkg-demo-daemon".into(),
                name: "demo-daemon".into(),
                installed: Some(installed),
                upstream: None,
                observed_version: Some("2.4.1-1".into()),
                source: ud_core::suggestion::SuggestionSource::Owner,
                about: None,
                evidence: vec![],
                proposed: vec![],
            }],
            d.clock.now_utc(),
        )
        .unwrap();
}

/// Review P375: whether a package is listed is looked up only for a
/// survey session this launch may use on the card's host, so a card the
/// session does not authorize gets the same answer for a listed package
/// as for one no listing found.
#[tokio::test]
async fn an_unauthorized_card_answers_the_same_whether_or_not_its_package_is_listed() {
    let d = desk();
    let bin = d.dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = d.dir.path().join("calls.log");
    listed_apt_host(&bin, &log);
    enrol(&d.store, d.clock.now_utc());
    listed_demo_daemon(&d);
    let start = |host: &str, launch: &str| {
        d.store
            .start_discovery(host, None, launch, Budget::default(), d.clock.now_utc())
            .unwrap()
    };
    let other_host = start("demo-remote", "launch-1");
    let other_launch = start("demo-local", "launch-2");
    let ended = start("demo-local", "launch-1");
    d.store.end_discovery(ended, d.clock.now_utc()).unwrap();
    let switched_off = start("demo-local", "launch-1");
    let (router, token) = ready(deps(&d, &bin, true)).await;
    let same = async |session: i64, case: &str| {
        let listed = suggest(&router, &token, apt_card(session, "demo-daemon")).await;
        let unlisted = suggest(&router, &token, apt_card(session, "demo-other")).await;
        assert_ne!(listed.0, StatusCode::OK, "{case}: {}", listed.1);
        assert_eq!(listed, unlisted, "{case}");
    };
    same(other_host, "a session for another host").await;
    same(other_launch, "another launch's session").await;
    same(ended, "an ended session").await;
    d.store
        .set_discovery_host(&ud_store::DiscoveryHost {
            host_id: "demo-local".into(),
            enabled: false,
            roots: vec!["/srv/demo".into()],
            denylist: vec![],
        })
        .unwrap();
    same(switched_off, "discovery switched off for the host").await;
}

/// Eval 2 (2026-12-03): in a full survey, a card for an apt package a
/// listing already suggested is refused before anything is reserved or
/// claimed, by its field; the same card in a directed session, and a card
/// for a package no listing found, reach the checker.
#[tokio::test]
async fn a_full_survey_refuses_a_card_for_a_listed_apt_package() {
    let d = desk();
    let bin = d.dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = d.dir.path().join("calls.log");
    listed_apt_host(&bin, &log);
    enrol(&d.store, d.clock.now_utc());
    listed_demo_daemon(&d);
    let start = |request: Option<&str>| {
        d.store
            .start_discovery(
                "demo-local",
                request,
                "launch-1",
                Budget::default(),
                d.clock.now_utc(),
            )
            .unwrap()
    };
    let survey = start(None);
    let directed = start(Some("the daemon"));
    let (router, token) = ready(deps(&d, &bin, true)).await;
    let budget = |id: i64| {
        let s = d.store.discovery_session(id).unwrap().unwrap();
        (s.ops_left, s.bytes_left)
    };

    let before = budget(survey);
    let (s, v) = suggest(&router, &token, apt_card(survey, "demo-daemon")).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    let error = v["error"].as_str().unwrap_or_default();
    assert!(
        error.starts_with("A listing already suggested this apt package"),
        "{v}"
    );
    assert!(!error.contains("demo-daemon"), "{v}");
    assert_eq!(budget(survey), before, "nothing reserved");
    assert!(d.store.card_check(1).unwrap().is_none(), "nothing claimed");
    let logged: Vec<(String, String)> = d
        .store
        .discovery_log(survey)
        .unwrap()
        .into_iter()
        .map(|e| (e.target, e.outcome))
        .collect();
    assert_eq!(
        logged,
        vec![(
            "update.packages".to_owned(),
            "refused_before_checker".to_owned()
        )]
    );

    let (s, v) = suggest(&router, &token, apt_card(directed, "demo-daemon")).await;
    assert_eq!(s, StatusCode::OK, "a directed request may ask for it: {v}");
    assert!(v["verdict"].is_string(), "{v}");
    let (s, v) = suggest(&router, &token, apt_card(survey, "demo-other")).await;
    assert_eq!(s, StatusCode::OK, "a package no listing found: {v}");
    assert!(v["verdict"].is_string(), "{v}");
}

fn suggest_outcomes(d: &Desk, session: i64) -> Vec<String> {
    d.store
        .discovery_log(session)
        .unwrap()
        .into_iter()
        .filter(|e| e.op == "record_suggest")
        .map(|e| e.outcome)
        .collect()
}

/// A desk whose apt host answers, or fails at upstream when `broken`, with
/// an open session of `launch-1`.
async fn apt_desk(broken: bool) -> (Desk, axum::Router, String, i64) {
    let d = desk();
    let bin = d.dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = d.dir.path().join("calls.log");
    apt_host(&bin, &log, broken);
    enrol(&d.store, d.clock.now_utc());
    let session = d
        .store
        .start_discovery(
            "demo-local",
            None,
            "launch-1",
            Budget::default(),
            d.clock.now_utc(),
        )
        .unwrap();
    let (router, token) = ready(deps(&d, &bin, true)).await;
    (d, router, token, session)
}

/// Review P409 Major 4: the discovery log, and so the owner's Outcome
/// column, holds the checker's verdict and its fixed class for each card,
/// never `ok` for a card the checker refused.
#[tokio::test]
async fn the_discovery_log_holds_the_checkers_verdict_and_class() {
    let (d, router, token, session) = apt_desk(true).await;
    for _ in 0..4 {
        let (s, v) = suggest(&router, &token, v2_card(session, "Demo daemon")).await;
        assert_eq!(s, StatusCode::OK, "{v}");
    }
    assert_eq!(
        suggest_outcomes(&d, session),
        [
            "failed: upstream_unreadable",
            "failed: upstream_unreadable",
            "failed: upstream_unreadable",
            "not_tracked",
        ]
    );
    let (d, router, token, session) = apt_desk(false).await;
    let (s, v) = suggest(&router, &token, v2_card(session, "Demo daemon")).await;
    assert_eq!(
        (s, v["verdict"].clone()),
        (StatusCode::OK, json!("accepted")),
        "{v}"
    );
    assert_eq!(suggest_outcomes(&d, session), ["accepted"]);
    let src = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assistant/pi-extension/tools.ts"),
    )
    .unwrap();
    let start =
        src.find("export const CARD_EXAMPLES = ").unwrap() + "export const CARD_EXAMPLES = ".len();
    let end = start + src[start..].find("\n};").unwrap() + 2;
    let examples: serde_json::Map<String, Value> = serde_json::from_str(&src[start..end]).unwrap();
    let (d, router, token, session) = apt_desk(false).await;
    let (s, v) = suggest(
        &router,
        &token,
        json!({
            "host": "demo-local",
            "name": "Demo daemon",
            "card": examples["apt package with its unit"],
        }),
    )
    .await;
    assert_eq!(
        (s, v["verdict"].clone()),
        (StatusCode::OK, json!("monitor_only")),
        "{v}"
    );
    assert_eq!(
        suggest_outcomes(&d, session),
        ["monitor_only: facts_unavailable"]
    );
}
