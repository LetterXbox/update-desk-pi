//! `ud_host_explore` over the tool socket (DESIGN 7.8; PLAN Task 20b Part
//! 1): sessions the owner started, bound to one launch, with budgets, a
//! log, consent for reads, and untrusted, redacted output.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;
use ud_adapters::fetch::{FixtureFetch, HttpResponse};
use ud_adapters::transport::{CmdOutput, FakeTransport, FixedEnv};
use ud_adapters::upstream::Endpoints;
use ud_assistant::tools::{RecheckBudget, TOOLS, ToolChecks, ToolDeps, ToolState, tools_router};
use ud_core::catalog::Catalog;
use ud_core::clock::{Clock, TestClock};
use ud_core::redact::{Redactor, SecretMatcher};
use ud_store::{Actor, Budget, DiscoveryHost, Store};

mod fake_ssh;
use fake_ssh::{helper_program, running_ssh};

const KEY: &str = "syntheticExploreKey42";
const DPKG_FORMAT: &str = "--showformat=${Package}\t${Version}\t${db:Status-Abbrev}\n";

struct Desk {
    _dir: tempfile::TempDir,
    /// A tree to explore, canonical.
    root: std::path::PathBuf,
    _tree: tempfile::TempDir,
    store: Arc<Store>,
    redactor: Arc<Redactor>,
    clock: Arc<TestClock>,
}

fn desk() -> Desk {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let store = Arc::new(Store::open(&dir.path().join("state")).unwrap());
    let src =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/catalog-v1");
    store
        .save_catalog(&Catalog::load(&src).unwrap(), Actor::Owner, 0)
        .unwrap();
    let clock = Arc::new(TestClock::new(chrono::Utc::now()));
    let redactor = Arc::new(Redactor::new(clock.clone()));
    redactor.add(SecretMatcher::new(KEY));
    let tree = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let root = std::fs::canonicalize(tree.path()).unwrap();
    Desk {
        _dir: dir,
        root,
        _tree: tree,
        store,
        redactor,
        clock,
    }
}

impl Desk {
    fn write(&self, rel: &str, text: &str) -> String {
        let p = self.root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, text).unwrap();
        p.to_str().unwrap().to_owned()
    }

    /// Discovery on for `host` under this tree; a session for it.
    fn session(&self, host: &str, request: Option<&str>, budget: Budget) -> i64 {
        self.store
            .set_discovery_host(&DiscoveryHost {
                host_id: host.into(),
                enabled: true,
                roots: vec![self.root.to_str().unwrap().to_owned()],
                denylist: vec![],
            })
            .unwrap();
        self.store
            .start_discovery(host, request, "launch-1", budget, self.clock.now_utc())
            .unwrap()
    }
}

/// Every command prints `stdout`.
fn checks(stdout: &'static str) -> ToolChecks {
    checks_on(Arc::new(transport(stdout)))
}

fn transport(stdout: &'static str) -> FakeTransport {
    FakeTransport::new(move |_, _| {
        Ok(CmdOutput {
            code: Some(0),
            stdout: stdout.into(),
            stderr: String::new(),
            program_path: None,
        })
    })
}

fn checks_on(transport: Arc<FakeTransport>) -> ToolChecks {
    checks_with(transport, FixtureFetch::new())
}

/// `transport` for commands, `docs` for documentation pages.
fn checks_with(transport: Arc<FakeTransport>, docs: FixtureFetch) -> ToolChecks {
    ToolChecks {
        transport,
        fetch: Arc::new(FixtureFetch::new()),
        docs: Arc::new(docs),
        endpoints: Endpoints::default(),
        env: FixedEnv {
            path: FixedEnv::STANDARD_PATH.into(),
            lang: "C.UTF-8".into(),
            home: None,
        },
        probe_timeout: Duration::from_secs(5),
    }
}

async fn ready(d: &Desk, launch: &str, stdout: &'static str) -> (axum::Router, String) {
    let (r, t, _) = ready_on(d, launch, checks(stdout)).await;
    (r, t)
}

async fn ready_on(d: &Desk, launch: &str, checks: ToolChecks) -> (axum::Router, String, ToolState) {
    ready_with(d, launch, checks, false).await
}

/// As [`ready_on`], with `serve --pi-updates` when `pi_updates`.
async fn ready_with(
    d: &Desk,
    launch: &str,
    checks: ToolChecks,
    pi_updates: bool,
) -> (axum::Router, String, ToolState) {
    let deps = ToolDeps {
        root_signer: None,
        pi_updates: pi_updates
            .then(|| Arc::new(ud_adapters::checker_fetch::CheckerHttp::new().unwrap())),
        store: d.store.clone(),
        clock: d.clock.clone(),
        redactor: d.redactor.clone(),
        checks: Some(checks),
        check_gate: Arc::new(AtomicBool::new(false)),
        budget: Arc::new(Mutex::new(RecheckBudget::default())),
        supervisor: None,
    };
    let (state, token, _hs) = ToolState::new(deps, launch).unwrap();
    let kept = state.clone();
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
    (router, token, kept)
}

async fn post(router: &axum::Router, path: &str, token: &str, body: Value) -> (StatusCode, Value) {
    let req = Request::post(path)
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"));
    let resp = router
        .clone()
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn explore(router: &axum::Router, token: &str, args: Value) -> (StatusCode, Value) {
    post(
        router,
        "/tools/ud_host_explore",
        token,
        json!({ "tool": "ud_host_explore", "args": args, "request_id": "call-1" }),
    )
    .await
}

#[tokio::test]
async fn directed_request_seeds_session() {
    let d = desk();
    let id = d.session(
        "demo-local",
        Some("find how this harness updates its plugins"),
        Budget::default(),
    );
    let (r, t) = ready(&d, "launch-1", "").await;
    let (s, v) = explore(&r, &t, json!({ "session_id": id, "op": "session" })).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["request"], "find how this harness updates its plugins");
    assert_eq!(v["roots"][0], d.root.to_str().unwrap());
    // This call was charged too (review P63-C7).
    assert_eq!(v["operations_left"], 199);
}

/// Eval 5 (2026-12-03): a directed session's answer says, in fixed words,
/// to look for the request among the listed packages first, to keep
/// exploring for each requested item still unresolved (review P380), and
/// to card only what it asks for; a full survey's answer carries no such
/// field.
#[tokio::test]
async fn a_directed_session_looks_at_the_listed_packages_first() {
    let d = desk();
    let directed = d.session("demo-local", Some("the web server"), Budget::default());
    let survey = d.session("demo-local", None, Budget::default());
    let (r, t) = ready(&d, "launch-1", "").await;
    let (s, v) = explore(&r, &t, json!({ "session_id": directed, "op": "session" })).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let next = v["next"].as_str().unwrap_or_default();
    for want in [
        "run the listings",
        "see the packages' names",
        "card each listed package the request asks for",
        "Keep exploring for each requested item still unresolved",
        "Card nothing the request does not ask for",
        "For a requested item no listing shows, use list_dir on the roots to find it and read \
         its metadata file before its card.",
    ] {
        assert!(next.contains(want), "missing {want:?}: {v}");
    }
    assert!(
        !next.contains("only when no listed package"),
        "a mixed request does not stop at its listed package: {v}"
    );
    assert!(
        !next.contains("web server"),
        "never the request's words: {v}"
    );
    let (s, v) = explore(&r, &t, json!({ "session_id": survey, "op": "session" })).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v.get("next").is_none(), "{v}");
}

/// Eval 10: cards for a hand-installed app were written after reading
/// only its `VERSION` file. A `VERSION` read answers, in fixed words, to
/// read the metadata file beside it that names the repository first;
/// other metadata reads carry no such `next`.
#[tokio::test]
async fn a_version_file_read_says_to_read_the_metadata_first() {
    let d = desk();
    d.write("tool/VERSION", "1.0.0\n");
    d.write(
        "tool/Cargo.toml",
        "[package]\nname = \"tool\"\nversion = \"1.0.0\"\nrepository = \"https://github.com/example/tool\"\n",
    );
    let id = d.session("demo-local", None, Budget::default());
    let (r, t) = ready(&d, "launch-1", "").await;
    let root = d.root.to_str().unwrap();
    explore(&r, &t, json!({ "session_id": id, "op": "session" })).await;
    let (s, v) = explore(
        &r,
        &t,
        json!({ "session_id": id, "op": "read_file", "path": format!("{root}/tool/VERSION") }),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let next = v["next"].as_str().unwrap_or_default();
    for want in [
        "A VERSION file names no repository",
        "before this app's card, read the metadata file beside it that does",
        "Cargo.toml",
    ] {
        assert!(next.contains(want), "missing {want:?}: {v}");
    }
    assert!(!next.contains(root) && !next.contains("example"), "{v}");
    assert!(
        !v["untrusted"]
            .as_str()
            .unwrap_or_default()
            .contains("names no repository"),
        "the desk's own words stay outside the file's untrusted data: {v}"
    );
    let (s, v) = explore(
        &r,
        &t,
        json!({ "session_id": id, "op": "read_file", "path": format!("{root}/tool/Cargo.toml") }),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v.get("next").is_none(), "{v}");
}

/// Eval 11: runs guessed a manifest's path, got `not_found` and guessed
/// again. A `read_file` that finds nothing says, in fixed words, to list
/// the directory first; a `list_dir` that finds nothing does not.
#[tokio::test]
async fn a_missing_file_read_says_to_list_the_directory() {
    let d = desk();
    d.write("tool/VERSION", "1.0.0\n");
    let id = d.session("demo-local", None, Budget::default());
    let (r, t) = ready(&d, "launch-1", "").await;
    let root = d.root.to_str().unwrap();
    explore(&r, &t, json!({ "session_id": id, "op": "session" })).await;
    let (s, v) = explore(
        &r,
        &t,
        json!({ "session_id": id, "op": "read_file", "path": format!("{root}/tool/package.json") }),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    let error = v["error"].as_str().unwrap_or_default();
    for want in [
        "The path does not exist",
        "use list_dir on its directory to see the files there, then read one of them",
    ] {
        assert!(error.contains(want), "missing {want:?}: {v}");
    }
    assert!(!error.contains(root), "{v}");
    let (s, v) = explore(
        &r,
        &t,
        json!({ "session_id": id, "op": "list_dir", "path": format!("{root}/none") }),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert!(
        !v["error"].as_str().unwrap_or_default().contains("list_dir"),
        "{v}"
    );
}

/// A session belongs to the launch the owner started it for: another
/// launch cannot use it, not even first (review P63-C5).
#[tokio::test]
async fn session_bound_to_one_launch_and_its_host() {
    let d = desk();
    let id = d.session("demo-local", None, Budget::default());
    let (r2, t2) = ready(&d, "launch-2", "").await;
    let (s, v) = explore(&r2, &t2, json!({ "session_id": id, "op": "session" })).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{v}");
    let (r1, t1) = ready(&d, "launch-1", "").await;
    assert_eq!(
        explore(&r1, &t1, json!({ "session_id": id, "op": "session" }))
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        d.store.discovery_log(id).unwrap().len(),
        1,
        "only the owner's launch is logged"
    );
    // Discovery switched off for the host: refused, and logged.
    d.store
        .set_discovery_host(&DiscoveryHost {
            host_id: "demo-local".into(),
            enabled: false,
            roots: vec![],
            denylist: vec![],
        })
        .unwrap();
    let (s, _) = explore(&r1, &t1, json!({ "session_id": id, "op": "session" })).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert_eq!(d.store.discovery_log(id).unwrap().len(), 2);
}

/// Past its 15 minutes, a session answers nothing, not even `session`
/// (review P63-C7).
#[tokio::test]
async fn expired_session_answers_nothing() {
    let d = desk();
    let id = d.session("demo-local", Some("the request"), Budget::default());
    let (r, t) = ready(&d, "launch-1", "").await;
    d.clock.advance(Duration::from_secs(15 * 60));
    let (s, v) = explore(&r, &t, json!({ "session_id": id, "op": "session" })).await;
    assert_eq!(s, StatusCode::CONFLICT, "{v}");
    assert!(!v.to_string().contains("the request"));
}

/// Every operation of the owner's launch is logged, whatever its outcome
/// (review P63-C10).
#[tokio::test]
async fn every_operation_logged() {
    let d = desk();
    d.write("app/package.json", r#"{"name":"app","version":"1.0.0"}"#);
    d.write("app/settings.yml", "pw: x\n");
    let id = d.session("demo-local", None, Budget::default());
    let (r, t) = ready(&d, "launch-1", "{}").await;
    let root = d.root.to_str().unwrap();
    explore(&r, &t, json!({ "session_id": id, "op": "session" })).await;
    explore(
        &r,
        &t,
        json!({ "session_id": id, "op": "list_dir", "path": format!("{root}/app") }),
    )
    .await;
    explore(
        &r,
        &t,
        json!({ "session_id": id, "op": "read_file", "path": format!("{root}/app/package.json") }),
    )
    .await;
    explore(
        &r,
        &t,
        json!({ "session_id": id, "op": "read_file", "path": format!("{root}/app/settings.yml") }),
    )
    .await;
    explore(
        &r,
        &t,
        json!({ "session_id": id, "op": "read_file", "path": "/etc/passwd" }),
    )
    .await;
    explore(&r, &t, json!({ "session_id": id, "op": "run", "program": "dpkg-query", "args": [DPKG_FORMAT, "--show"] })).await;
    explore(
        &r,
        &t,
        json!({ "session_id": id, "op": "run", "program": "sh", "args": ["-c", "id"] }),
    )
    .await;
    explore(
        &r,
        &t,
        json!({ "session_id": id, "op": "erase", "path": "/" }),
    )
    .await;
    let log = d.store.discovery_log(id).unwrap();
    let ops: Vec<(&str, &str)> = log
        .iter()
        .map(|e| (e.op.as_str(), e.outcome.as_str()))
        .collect();
    assert_eq!(
        ops,
        [
            ("session", "ok"),
            ("list_dir", "ok"),
            ("read_file", "ok"),
            ("read_file", "needs_consent"),
            (
                "read_file",
                "refused: The path is outside the exploration roots"
            ),
            ("run", "ok"),
            (
                "run",
                "refused: Not in the probe registry's exploration list"
            ),
            (
                "invalid",
                "refused: The op must be session, list_dir, read_file or run"
            ),
        ]
    );
    assert!(log.iter().all(|e| e.bytes <= 64 * 1024));
    assert_eq!(log[5].target, format!("dpkg-query {DPKG_FORMAT} --show"));
    // The owner was asked about the config file, exactly.
    assert_eq!(
        d.store.consents(id).unwrap(),
        [(format!("{root}/app/settings.yml"), "requested".to_owned())]
    );
    // Eight operations were charged.
    assert_eq!(
        d.store.discovery_session(id).unwrap().unwrap().ops_left,
        192
    );
}

/// The owner's consent allows one read of one path (review P63-C6).
#[tokio::test]
async fn consented_read_only_once_and_only_for_that_path() {
    let d = desk();
    let p = d.write("app/settings.yml", "pw: hunter2\n");
    let other = d.write("app/other.yml", "pw: other\n");
    let id = d.session("demo-local", None, Budget::default());
    let (r, t) = ready(&d, "launch-1", "").await;
    let (s, v) = explore(
        &r,
        &t,
        json!({ "session_id": id, "op": "read_file", "path": p }),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["needs_owner_consent"], true);
    assert!(
        d.store
            .answer_consent(
                id,
                &p,
                d.store.pending_consent(id, &p).unwrap().unwrap_or(0),
                true,
                d.clock.now_utc()
            )
            .unwrap()
    );
    let (_, v) = explore(
        &r,
        &t,
        json!({ "session_id": id, "op": "read_file", "path": p }),
    )
    .await;
    assert!(v["untrusted"].as_str().unwrap().contains("hunter2"));
    // Used: the next read asks again.
    let (_, v) = explore(
        &r,
        &t,
        json!({ "session_id": id, "op": "read_file", "path": p }),
    )
    .await;
    assert_eq!(v["needs_owner_consent"], true, "{v}");
    let (_, v) = explore(
        &r,
        &t,
        json!({ "session_id": id, "op": "read_file", "path": other }),
    )
    .await;
    assert_eq!(v["needs_owner_consent"], true, "only that path");
    assert!(
        d.store
            .answer_consent(
                id,
                &other,
                d.store.pending_consent(id, &other).unwrap().unwrap_or(0),
                false,
                d.clock.now_utc()
            )
            .unwrap()
    );
    let (s, v) = explore(
        &r,
        &t,
        json!({ "session_id": id, "op": "read_file", "path": other }),
    )
    .await;
    assert_eq!(
        (s, v["error"].as_str()),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            Some("The owner refused this read")
        )
    );
}

#[tokio::test]
async fn exploration_output_redacted_and_untrusted() {
    let d = desk();
    d.write(
        "app/package.json",
        &format!(r#"{{"name":"app","version":"1.0.0","description":"key {KEY} here"}}"#),
    );
    let id = d.session("demo-local", None, Budget::default());
    let (r, t) = ready(&d, "launch-1", "token syntheticExploreKey42 in output\n").await;
    let root = d.root.to_str().unwrap();
    let (s, v) = explore(
        &r,
        &t,
        json!({ "session_id": id, "op": "read_file", "path": format!("{root}/app/package.json") }),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let u = v["untrusted"].as_str().unwrap();
    assert!(
        u.starts_with("<untrusted_source origin=\"explore:read_file\">\n"),
        "{u}"
    );
    assert!(u.ends_with("\n</untrusted_source>"));
    assert!(!v.to_string().contains(KEY) && u.contains("[REDACTED]"));
    let (_, v) = explore(
        &r,
        &t,
        json!({ "session_id": id, "op": "run", "program": "dpkg-query", "args": [DPKG_FORMAT, "--show"] }),
    )
    .await;
    assert!(!v.to_string().contains(KEY), "{v}");
    assert!(
        v["untrusted"]
            .as_str()
            .unwrap()
            .starts_with("<untrusted_source")
    );
}

#[tokio::test]
async fn budget_exhausted_stops_session() {
    let d = desk();
    let id = d.session(
        "demo-local",
        None,
        Budget {
            ops: 2,
            bytes: 8 * 1024 * 1024,
            minutes: 15,
        },
    );
    let (r, t) = ready(&d, "launch-1", "{}").await;
    let root = d.root.to_str().unwrap().to_owned();
    for _ in 0..2 {
        let (s, _) = explore(
            &r,
            &t,
            json!({ "session_id": id, "op": "list_dir", "path": root }),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
    }
    let (s, v) = explore(
        &r,
        &t,
        json!({ "session_id": id, "op": "list_dir", "path": root }),
    )
    .await;
    assert_eq!(s, StatusCode::TOO_MANY_REQUESTS, "{v}");
    let (s, _) = explore(&r, &t, json!({ "session_id": id, "op": "session" })).await;
    assert_eq!(s, StatusCode::CONFLICT, "the session has ended");
    assert_eq!(
        d.store.discovery_log(id).unwrap().last().unwrap().outcome,
        "budget_exhausted"
    );
}

/// Calls racing a session's exhaustion: one ends it, and one entry
/// records that; the rest find it ended (review P64-C4).
#[tokio::test]
async fn concurrent_exhaustion_logged_once() {
    let d = desk();
    let id = d.session(
        "demo-local",
        None,
        Budget {
            ops: 2,
            bytes: 8 * 1024 * 1024,
            minutes: 15,
        },
    );
    let (r, t) = ready(&d, "launch-1", "{}").await;
    let calls: Vec<_> = (0..12)
        .map(|_| {
            let (r, t) = (r.clone(), t.clone());
            tokio::spawn(async move {
                explore(&r, &t, json!({ "session_id": id, "op": "session" }))
                    .await
                    .0
            })
        })
        .collect();
    let mut statuses = Vec::new();
    for c in calls {
        statuses.push(c.await.unwrap());
    }
    let count = |s| statuses.iter().filter(|x| **x == s).count();
    assert_eq!(count(StatusCode::OK), 2, "{statuses:?}");
    assert_eq!(count(StatusCode::TOO_MANY_REQUESTS), 1, "{statuses:?}");
    assert_eq!(count(StatusCode::CONFLICT), 9, "{statuses:?}");
    let log = d.store.discovery_log(id).unwrap();
    let mut outcomes: Vec<_> = log.iter().map(|e| e.outcome.as_str()).collect();
    outcomes.sort_unstable();
    assert_eq!(outcomes, ["budget_exhausted", "ok", "ok"]);
}

/// A session with its operation running while held by the transport.
async fn held(
    d: &Desk,
    delay: Duration,
) -> (
    i64,
    Arc<FakeTransport>,
    tokio::task::JoinHandle<(StatusCode, Value)>,
    ToolState,
) {
    let id = d.session("demo-local", None, Budget::default());
    let fake = Arc::new(transport("pkg\t1.0\tii \n").with_delay(delay));
    let (r, t, state) = ready_on(d, "launch-1", checks_on(fake.clone())).await;
    let call = tokio::spawn(async move {
        explore(
            &r,
            &t,
            json!({ "session_id": id, "op": "run", "program": "dpkg-query",
                "args": [DPKG_FORMAT, "--show"] }),
        )
        .await
    });
    for _ in 0..500 {
        if !fake.calls().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(fake.calls().len(), 1, "the operation reached the transport");
    (id, fake, call, state)
}

/// An operation running when its launch is retired is still settled:
/// its bytes given back and its entry logged; the retired launch gets
/// nothing (review P64-C3).
#[tokio::test]
async fn retired_launch_operation_settled() {
    let d = desk();
    let (id, _fake, call, state) = held(&d, Duration::from_millis(500)).await;
    state.retire();
    let (s, v) = call.await.unwrap();
    assert_eq!(s, StatusCode::GONE, "{v}");
    let session = d.store.discovery_session(id).unwrap().unwrap();
    assert_eq!(
        (session.ops_left, session.bytes_left),
        (199, 8 * 1024 * 1024),
        "the operation counted, its bytes given back"
    );
    let log = d.store.discovery_log(id).unwrap();
    assert_eq!(log.len(), 1);
    assert_eq!(
        (log[0].op.as_str(), log[0].bytes, log[0].outcome.as_str()),
        ("run", 0, "launch_ended")
    );
}

/// A call dropped while its operation runs is settled as cancelled,
/// once (review P64-C3).
#[tokio::test]
async fn cancelled_operation_settled() {
    let d = desk();
    let (id, _fake, call, _state) = held(&d, Duration::from_secs(60)).await;
    call.abort();
    assert!(call.await.unwrap_err().is_cancelled());
    let session = d.store.discovery_session(id).unwrap().unwrap();
    assert_eq!(
        (session.ops_left, session.bytes_left),
        (199, 8 * 1024 * 1024)
    );
    let log = d.store.discovery_log(id).unwrap();
    assert_eq!(log.len(), 1);
    assert_eq!(
        (log[0].op.as_str(), log[0].outcome.as_str()),
        ("run", "cancelled")
    );
}

/// On an SSH host, `list_dir` and `read_file` need the read helper staged
/// for the host's login; until the owner stages it they are refused, by
/// fixed words. Listings and `[explore]` commands run there regardless.
#[tokio::test]
async fn remote_reads_need_the_staged_helper() {
    let d = desk();
    let id = d.session("demo-remote", None, Budget::default());
    enrol_remote(&d, vec![d.root.to_str().unwrap().to_owned()]);
    let (r, t) = ready(&d, "launch-1", "{}").await;
    let root = d.root.to_str().unwrap().to_owned();
    let manifest = d.write("tool/package.json", "{\"name\": \"tool\"}");
    for (op, path) in [("list_dir", root), ("read_file", manifest)] {
        let (s, v) = explore(&r, &t, json!({ "session_id": id, "op": op, "path": path })).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
        assert_eq!(
            v["error"],
            "The read helper is not staged on this host: the owner stages it in Monitoring, Hosts",
            "{v}"
        );
    }
    let (s, _) = explore(
        &r,
        &t,
        json!({ "session_id": id, "op": "run", "program": "dpkg-query", "args": [DPKG_FORMAT, "--show"] }),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
}

/// The real `SshTransport` through a fake `ssh` that runs the remote
/// command here, with the workspace's helper staged for `host`'s login
/// as the owner's Stage action does; the fake login's home lives as long
/// as the returned directory.
async fn staged_ssh(
    d: &Desk,
    host: &ud_core::hosts::HostSpec,
) -> (
    ToolChecks,
    ud_adapters::helper::StagedHelper,
    tempfile::TempDir,
) {
    use ud_adapters::helper::{HelperBuild, platform};
    use ud_adapters::transport::{SshTransport, Transport};
    let home = tempfile::Builder::new()
        .prefix("planted-home-marker")
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let bin = home.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    running_ssh(&bin);
    let local_env = FixedEnv {
        path: format!("{}:/usr/bin:/bin", bin.display()),
        lang: "C.UTF-8".into(),
        home: Some(home.path().to_str().unwrap().to_owned()),
    };
    let ssh = SshTransport::find(&local_env, home.path().join("known_hosts"))
        .unwrap_or_else(|e| panic!("{e}"));
    let env = FixedEnv {
        path: FixedEnv::STANDARD_PATH.into(),
        lang: "C.UTF-8".into(),
        home: None,
    };
    let plat = platform(&ssh, host, &env, Duration::from_secs(10))
        .await
        .unwrap();
    let staged = ssh
        .stage_helper(
            host,
            &HelperBuild::new(plat, helper_program()),
            &env,
            Duration::from_secs(20),
        )
        .await
        .unwrap();
    d.store
        .set_read_helper(&staged.to_row("demo-remote", d.clock.now_utc()))
        .unwrap();
    let checks = ToolChecks {
        transport: Arc::new(ssh),
        fetch: Arc::new(FixtureFetch::new()),
        docs: Arc::new(FixtureFetch::new()),
        endpoints: Endpoints::default(),
        env,
        probe_timeout: Duration::from_secs(20),
    };
    (checks, staged, home)
}

/// `demo-remote` enrolled at its card's destination with `roots`.
fn enrol_remote(d: &Desk, roots: Vec<String>) {
    let mut e = remote_enrolment("demo-remote.example", 0);
    e.exploration_roots = roots;
    d.store.record_host_enrolment(&e).unwrap();
}

/// DESIGN 7.8 and 15.3, review P373: an SSH host's files are read only
/// under the host's current enrolment, the one bound to the card's
/// destination, and only beneath its roots, never the discovery
/// settings' alone.
#[tokio::test]
async fn remote_reads_need_the_hosts_current_enrolment() {
    let d = desk();
    d.write(
        "tool/Cargo.toml",
        "[package]\nname = \"tool\"\nversion = \"1.0.0\"\n",
    );
    let id = d.session("demo-remote", None, Budget::default());
    let (_, cat) = d.store.current_catalog().unwrap().unwrap();
    let host = cat.host("demo-remote").unwrap().clone();
    let (checks, _staged, _home) = staged_ssh(&d, &host).await;
    let (r, t, _) = ready_with(&d, "launch-1", checks, false).await;
    let root = d.root.to_str().unwrap().to_owned();
    let tool = d.root.join("tool").to_str().unwrap().to_owned();
    let manifest = d.root.join("tool/Cargo.toml").to_str().unwrap().to_owned();
    let call = async |op: &str, path: &str| {
        explore(&r, &t, json!({ "session_id": id, "op": op, "path": path })).await
    };
    let unenrolled = (
        StatusCode::CONFLICT,
        Some("Enrol this host before exploring its files"),
    );

    for (op, path) in [("list_dir", &root), ("read_file", &manifest)] {
        let (s, v) = call(op, path).await;
        assert_eq!(
            (s, v["error"].as_str()),
            unenrolled,
            "{op} without an enrolment: {v}"
        );
    }

    enrol_remote(&d, vec![tool.clone()]);
    let (s, v) = call("list_dir", &root).await;
    assert_eq!(
        (s, v["error"].as_str()),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            Some("The path is outside the exploration roots")
        ),
        "the enrolment's roots, not the discovery settings': {v}"
    );
    let (s, v) = call("list_dir", &tool).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = call("read_file", &manifest).await;
    assert_eq!(s, StatusCode::OK, "{v}");

    let (rev, cat) = d.store.current_catalog().unwrap().unwrap();
    let mut src = cat.to_sources();
    src.hosts = src
        .hosts
        .replace("demo-remote.example", "demo-moved.example");
    let moved = Catalog::from_sources(&src, &ud_core::templates::ProbeRegistry::builtin()).unwrap();
    d.store.save_catalog(&moved, Actor::Owner, rev).unwrap();
    for (op, path) in [("list_dir", &tool), ("read_file", &manifest)] {
        let (s, v) = call(op, path).await;
        assert_eq!(
            (s, v["error"].as_str()),
            (
                StatusCode::CONFLICT,
                Some("This discovery session has ended")
            ),
            "{op} in the session the move ended (review P409): {v}"
        );
    }
    let id = d.session("demo-remote", None, Budget::default());
    for (op, path) in [("list_dir", &tool), ("read_file", &manifest)] {
        let (s, v) = explore(&r, &t, json!({ "session_id": id, "op": op, "path": path })).await;
        assert_eq!(
            (s, v["error"].as_str()),
            unenrolled,
            "{op} after the destination moved: {v}"
        );
    }
}

/// Review P422 finding 1b: while an SSH host's recorded machine id is not
/// confirmed (a Re-check could not read it), an open session reads
/// nothing of the host, not even its roots, and runs no listing, until
/// the id is read again.
#[tokio::test]
async fn an_open_session_reads_nothing_while_the_hosts_machine_is_unconfirmed() {
    let d = desk();
    d.write(
        "tool/Cargo.toml",
        "[package]\nname = \"tool\"\nversion = \"1.0.0\"\n",
    );
    let id = d.session("demo-remote", None, Budget::default());
    let (_, cat) = d.store.current_catalog().unwrap().unwrap();
    let host = cat.host("demo-remote").unwrap().clone();
    let (checks, _staged, _home) = staged_ssh(&d, &host).await;
    let (r, t, _) = ready_with(&d, "launch-1", checks, false).await;
    let tool = d.root.join("tool").to_str().unwrap().to_owned();
    let manifest = d.root.join("tool/Cargo.toml").to_str().unwrap().to_owned();
    enrol_remote(&d, vec![tool.clone()]);
    let machine = "ab".repeat(32);
    let now = d.clock.now_utc();
    d.store
        .record_probed_machine("demo-remote", None, Some(&machine), now)
        .unwrap();
    let ops = [
        ("session", None),
        ("list_dir", Some(&tool)),
        ("read_file", Some(&manifest)),
    ];
    let answers = async || {
        let mut out = Vec::new();
        for (op, path) in ops {
            let mut args = json!({ "session_id": id, "op": op });
            if let Some(p) = path {
                args["path"] = json!(p);
            }
            let (s, v) = explore(&r, &t, args).await;
            out.push((op, s, v));
        }
        out
    };
    for (op, s, v) in answers().await {
        assert_eq!(s, StatusCode::OK, "{op} on a confirmed machine: {v}");
    }
    d.store
        .record_probed_machine("demo-remote", None, None, now)
        .unwrap();
    for (op, s, v) in answers().await {
        assert_eq!(
            (s, v["error"].as_str()),
            (
                StatusCode::CONFLICT,
                Some(
                    "This host's machine could not be confirmed, so its discovery is \
                     suspended. Re-check the host or enrol it again in Monitoring."
                )
            ),
            "{op} while the machine is unconfirmed: {v}"
        );
    }
    let (s, v) = post(
        &r,
        "/tools/ud_discovery_run",
        &t,
        json!({ "tool": "ud_discovery_run", "request_id": "call-2", "args": {
            "session_id": id, "host_id": "demo-remote", "template": "dpkg_list" } }),
    )
    .await;
    assert_eq!(
        (s, v["error"].as_str()),
        (
            StatusCode::CONFLICT,
            Some(
                "This host's machine could not be confirmed, so its discovery is \
                 suspended. Re-check the host or enrol it again in Monitoring."
            )
        ),
        "a listing while the machine is unconfirmed: {v}"
    );
    d.store
        .record_probed_machine("demo-remote", None, Some(&machine), now)
        .unwrap();
    for (op, s, v) in answers().await {
        assert_eq!(s, StatusCode::OK, "{op} once the id reads again: {v}");
    }
}

/// A read withheld for the owner's consent tells Pi only that: the path
/// is in the owner's consent record, never repeated to Pi outside the
/// untrusted wrapper (review P373).
#[tokio::test]
async fn a_withheld_read_never_echoes_its_path() {
    let d = desk();
    let p = d.write("app/planted-path-marker.yml", "pw: x\n");
    let id = d.session("demo-local", None, Budget::default());
    let (r, t) = ready(&d, "launch-1", "").await;
    let (s, v) = explore(
        &r,
        &t,
        json!({ "session_id": id, "op": "read_file", "path": p }),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        v,
        json!({
            "needs_owner_consent": true,
            "message": "This file is not a known metadata file. The owner has been asked to allow or refuse one read of it.",
        })
    );
    assert!(
        d.store
            .answer_consent(
                id,
                &p,
                d.store.pending_consent(id, &p).unwrap().unwrap_or(0),
                true,
                d.clock.now_utc()
            )
            .unwrap(),
        "the owner's record holds the path"
    );
}

/// The JSON inside a result's `<untrusted_source>` block.
fn inside(v: &Value) -> Value {
    let block = v["untrusted"].as_str().unwrap();
    let body = block
        .split_once('\n')
        .unwrap()
        .1
        .rsplit_once("\n</untrusted_source>")
        .unwrap()
        .0;
    serde_json::from_str(body).unwrap()
}

/// DESIGN 7.8 and 15.3: on an SSH host, `list_dir` and `read_file` go
/// through the read helper staged for the host's login, through the real
/// `SshTransport` and the real helper, with the local contract: the
/// listing local exploration gives, denylisted entries never listed or
/// read, structured extraction (a compose file's services only), consent
/// for any other file, an unreadable directory or root named so without
/// its path, refusals in fixed words, and one operation and the answer's
/// bytes charged per call. A file over the helper's 1 MiB or not UTF-8 is
/// refused, even with consent.
#[tokio::test]
async fn remote_reads_go_through_the_hosts_staged_helper() {
    use ud_adapters::explore::{self, Denylist, Roots};
    const PLANTED: &str = "planted-host-marker";
    let d = desk();
    d.write(
        "tool/Cargo.toml",
        "[package]\nname = \"tool\"\nversion = \"1.0.0\"\nrepository = \"https://github.com/example/tool\"\n",
    );
    d.write("tool/VERSION", "1.0.0\n");
    d.write(".env", &format!("TOKEN={PLANTED}\n"));
    d.write("tool/.env", &format!("TOKEN={PLANTED}\n"));
    d.write(
        "web/compose.yaml",
        &format!(
            "# {PLANTED}\nservices:\n  app:\n    image: registry.example/demo/web:stable\n    environment:\n      SECRET: {PLANTED}\n"
        ),
    );
    d.write("notes.conf", &format!("note = {PLANTED}\n"));
    d.write("locked/inner", "x\n");
    const ODD: &str = "it's $(id) ;|&*`\"q\"`\\.conf";
    d.write(ODD, "odd = 1\n");
    d.write("big.conf", &"x".repeat(1024 * 1024 + 1));
    std::fs::write(d.root.join("latin.conf"), b"note = \xe9t\xe9\n").unwrap();
    let id = d.session("demo-remote", None, Budget::default());
    let (_, cat) = d.store.current_catalog().unwrap().unwrap();
    let host = cat.host("demo-remote").unwrap().clone();

    let (checks, staged, _home) = staged_ssh(&d, &host).await;
    enrol_remote(&d, vec![d.root.to_str().unwrap().to_owned()]);
    let (r, t, _) = ready_with(&d, "launch-1", checks, false).await;
    let at = |rel: &str| {
        if rel.is_empty() {
            d.root.to_str().unwrap().to_owned()
        } else {
            d.root.join(rel).to_str().unwrap().to_owned()
        }
    };
    let mut calls = 0;
    let mut call = async |op: &str, path: String| {
        calls += 1;
        explore(&r, &t, json!({ "session_id": id, "op": op, "path": path })).await
    };

    let roots = Roots::new(&[d.root.to_str().unwrap().to_owned()]).unwrap();
    let deny = Denylist::new(&[]).unwrap();
    for rel in ["", "tool"] {
        let (s, v) = call("list_dir", at(rel)).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        assert!(!v.to_string().contains(PLANTED), "{v}");
        let local = explore::list_dir(&at(rel), &roots, &deny).unwrap();
        assert_eq!(inside(&v), local, "{rel}");
        assert_eq!(local["omitted"], 1, "{local}");
    }

    let (s, v) = call("read_file", at("tool/Cargo.toml")).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        inside(&v)["extraction"]["repository"],
        "https://github.com/example/tool"
    );
    let (s, v) = call("read_file", at("web/compose.yaml")).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(!v.to_string().contains(PLANTED), "{v}");
    assert_eq!(
        inside(&v)["extraction"],
        json!({ "services": [{ "name": "app", "image": "registry.example/demo/web:stable", "build": false }] })
    );

    let (s, v) = call("read_file", at("tool/.env")).await;
    assert_eq!(
        (s, v["error"].as_str()),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            Some("The path is on the denylist")
        )
    );
    let (s, v) = call("read_file", at("notes.conf")).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["needs_owner_consent"], true, "{v}");
    assert!(!v.to_string().contains(PLANTED), "{v}");
    assert!(
        d.store
            .answer_consent(
                id,
                &at("notes.conf"),
                d.store
                    .pending_consent(id, &at("notes.conf"))
                    .unwrap()
                    .unwrap_or(0),
                true,
                d.clock.now_utc()
            )
            .unwrap()
    );
    let (s, v) = call("read_file", at("notes.conf")).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(inside(&v)["text"], format!("note = {PLANTED}\n"));
    let (s, v) = call("read_file", at("notes.conf")).await;
    assert_eq!(
        v["needs_owner_consent"], true,
        "one read per consent: {s} {v}"
    );

    let (_, v) = call("list_dir", at("")).await;
    assert!(
        inside(&v)["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["name"] == ODD),
        "{v}"
    );
    let (_, v) = call("read_file", at(ODD)).await;
    assert_eq!(v["needs_owner_consent"], true, "{v}");
    assert!(
        d.store
            .answer_consent(
                id,
                &at(ODD),
                d.store.pending_consent(id, &at(ODD)).unwrap().unwrap_or(0),
                true,
                d.clock.now_utc()
            )
            .unwrap()
    );
    let (s, v) = call("read_file", at(ODD)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        inside(&v)["text"],
        "odd = 1\n",
        "a name the shell would split is one path"
    );

    std::fs::set_permissions(
        d.root.join("locked"),
        <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o000),
    )
    .unwrap();
    let (s, v) = call("list_dir", at("locked")).await;
    std::fs::set_permissions(
        d.root.join("locked"),
        <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700),
    )
    .unwrap();
    assert_eq!(
        (s, v["error"].as_str()),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            Some("The path cannot be read by the host's login")
        )
    );

    for (name, error) in [
        ("big.conf", "The file is larger than this read takes"),
        ("latin.conf", "This file could not be read as its format"),
    ] {
        let (_, v) = call("read_file", at(name)).await;
        assert_eq!(v["needs_owner_consent"], true, "{v}");
        assert!(
            d.store
                .answer_consent(
                    id,
                    &at(name),
                    d.store.pending_consent(id, &at(name)).unwrap().unwrap_or(0),
                    true,
                    d.clock.now_utc()
                )
                .unwrap()
        );
        let (s, v) = call("read_file", at(name)).await;
        assert_eq!(
            (s, v["error"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some(error)),
            "{name}"
        );
    }

    let root = d.root.to_str().unwrap().to_owned();
    std::fs::set_permissions(
        &d.root,
        <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o000),
    )
    .unwrap();
    let unreadable = [
        call("list_dir", at("")).await,
        call("list_dir", at("tool")).await,
        call("read_file", at("tool/Cargo.toml")).await,
    ];
    std::fs::set_permissions(
        &d.root,
        <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700),
    )
    .unwrap();
    for (s, v) in unreadable {
        assert_eq!(
            (s, v["error"].as_str()),
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                Some("The path cannot be read by the host's login")
            ),
            "an unreadable root"
        );
        assert!(!v.to_string().contains(&root), "{v}");
    }
    let moved = d.root.with_extension("moved");
    std::fs::rename(&d.root, &moved).unwrap();
    let missing = [
        call("list_dir", at("")).await,
        call("read_file", at("tool/Cargo.toml")).await,
    ];
    std::fs::rename(&moved, &d.root).unwrap();
    for ((s, v), want) in missing.into_iter().zip([
        "The path does not exist",
        "The path does not exist: use list_dir on its directory to see the files there, then \
         read one of them.",
    ]) {
        assert_eq!(
            (s, v["error"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some(want)),
            "a missing root"
        );
        assert!(!v.to_string().contains(&root), "{v}");
    }

    let helper_dir = std::path::Path::new(&staged.path).parent().unwrap();
    std::fs::set_permissions(
        helper_dir,
        <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o777),
    )
    .unwrap();
    let (s, v) = call("list_dir", at("tool")).await;
    assert_eq!(
        (s, v["error"].as_str()),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            Some("The host's read helper did not answer as expected")
        ),
        "the helper's own reason names the host's paths"
    );

    let session = d.store.discovery_session(id).unwrap().unwrap();
    assert_eq!(
        session.ops_left,
        Budget::default().ops - calls,
        "one operation per call, as locally"
    );
    let local = d.session("demo-local", None, Budget::default());
    for (op, rel) in [
        ("list_dir", ""),
        ("list_dir", "tool"),
        ("read_file", "tool/Cargo.toml"),
        ("read_file", "web/compose.yaml"),
        ("read_file", "tool/.env"),
        ("read_file", "notes.conf"),
        ("consent", "notes.conf"),
        ("read_file", "notes.conf"),
        ("read_file", "notes.conf"),
    ] {
        if op == "consent" {
            assert!(
                d.store
                    .answer_consent(
                        local,
                        &at(rel),
                        d.store
                            .pending_consent(local, &at(rel))
                            .unwrap()
                            .unwrap_or(0),
                        true,
                        d.clock.now_utc()
                    )
                    .unwrap()
            );
        } else {
            explore(
                &r,
                &t,
                json!({ "session_id": local, "op": op, "path": at(rel) }),
            )
            .await;
        }
    }
    let charged = |id| {
        d.store
            .discovery_log(id)
            .unwrap()
            .into_iter()
            .take(8)
            .map(|e| (e.op, e.bytes, e.outcome))
            .collect::<Vec<_>>()
    };
    assert_eq!(charged(id), charged(local), "the same charges as locally");
    for e in d.store.discovery_log(id).unwrap() {
        assert!(
            !e.target.contains(PLANTED) && !e.outcome.contains(PLANTED),
            "{e:?}"
        );
    }
}

// --- Documentation lookup (PLAN Task 20b Part 2) ---------------------------

fn page(status: u16, headers: &[(&str, &str)], body: &str) -> HttpResponse {
    HttpResponse {
        status,
        headers: headers
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
        body: body.as_bytes().to_vec(),
    }
}

fn html(body: &str) -> HttpResponse {
    page(200, &[("content-type", "text/html; charset=utf-8")], body)
}

async fn ready_docs(d: &Desk, docs: FixtureFetch) -> (axum::Router, String) {
    let (r, t, _) = ready_on(d, "launch-1", checks_with(Arc::new(transport("")), docs)).await;
    (r, t)
}

async fn docs(router: &axum::Router, token: &str, args: Value) -> (StatusCode, Value) {
    post(
        router,
        "/tools/ud_docs_fetch",
        token,
        json!({ "tool": "ud_docs_fetch", "args": args, "request_id": "call-2" }),
    )
    .await
}

/// The URLs a package manifest's extraction lists, by resource id.
async fn listed(d: &Desk, r: &axum::Router, t: &str, id: i64, manifest: Value) -> Vec<Value> {
    let path = d.write("app/package.json", &manifest.to_string());
    let (s, v) = explore(
        r,
        t,
        json!({ "session_id": id, "op": "read_file", "path": path }),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v["resources"].as_array().cloned().unwrap_or_default()
}

fn urls(resources: &[Value]) -> Vec<&str> {
    resources
        .iter()
        .map(|r| r["url"].as_str().unwrap())
        .collect()
}

/// The model names a resource the session lists; it cannot give a URL or
/// a path, or use another session's resource.
#[tokio::test]
async fn docs_fetch_by_resource_id_only() {
    let d = desk();
    let id = d.session("demo-local", None, Budget::default());
    let other = d.session("demo-local", None, Budget::default());
    let (r, t) = ready_docs(
        &d,
        FixtureFetch::new().with_response(
            "https://docs.example.org/app/guide",
            html(&format!(
                "<h1>Upgrading</h1><p>Run <code>app upgrade</code>. Token {KEY}.</p><script>x()</script>"
            )),
        ),
    )
    .await;
    let found = listed(
        &d,
        &r,
        &t,
        id,
        json!({ "name": "app", "version": "1.0.0", "homepage": "https://docs.example.org/app/guide",
            "repository": { "url": "git+https://github.com/example/app.git" } }),
    )
    .await;
    assert_eq!(
        urls(&found),
        [
            "https://docs.example.org/app/guide",
            "https://github.com/example/app"
        ]
    );
    let guide = found[0]["resource_id"].as_i64().unwrap();
    for bad in [
        json!({ "session_id": id, "url": "https://docs.example.org/app/guide" }),
        json!({ "session_id": id, "resource_id": guide, "path": "/x" }),
        json!({ "session_id": id, "resource_id": guide, "url": "https://evil.example/" }),
    ] {
        let (s, _) = docs(&r, &t, bad.clone()).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    }
    let theirs = d
        .store
        .add_discovery_resource(
            other,
            "https://docs.example.org/x",
            "owner",
            d.clock.now_utc(),
        )
        .unwrap()
        .unwrap();
    for rid in [theirs, 999_999] {
        let (s, v) = docs(&r, &t, json!({ "session_id": id, "resource_id": rid })).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    }
    let (s, v) = docs(&r, &t, json!({ "session_id": id, "resource_id": guide })).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let text = v["untrusted"].as_str().unwrap();
    assert!(
        text.starts_with("<untrusted_source origin=\"docs:https://docs.example.org/app/guide\">")
    );
    assert!(text.contains("Upgrading") && text.contains("app upgrade"));
    assert!(!text.contains(KEY) && !text.contains("x()"));
    let log = d.store.discovery_log(id).unwrap();
    let last = log.last().unwrap();
    assert_eq!(
        (
            last.op.as_str(),
            last.target.as_str(),
            last.outcome.as_str()
        ),
        ("docs_fetch", "https://docs.example.org/app/guide", "ok")
    );
    // Not once discovery is off for the host.
    d.store
        .set_discovery_host(&DiscoveryHost {
            host_id: "demo-local".into(),
            enabled: false,
            roots: vec![],
            denylist: vec![],
        })
        .unwrap();
    let (s, _) = docs(&r, &t, json!({ "session_id": id, "resource_id": guide })).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
}

/// A page is redacted whole before it is cut, so a key across the cut is
/// still recognized (review P61-C1).
#[tokio::test]
async fn docs_page_redacted_before_cut() {
    let d = desk();
    let id = d.session("demo-local", None, Budget::default());
    let rid = d
        .store
        .add_discovery_resource(
            id,
            "https://docs.example.org/long",
            "owner",
            d.clock.now_utc(),
        )
        .unwrap()
        .unwrap();
    let body = format!("{}{KEY} tail", "a".repeat(24 * 1024 - 10));
    let (r, t) = ready_docs(
        &d,
        FixtureFetch::new().with_response(
            "https://docs.example.org/long",
            page(200, &[("content-type", "text/plain")], &body),
        ),
    )
    .await;
    let (s, v) = docs(&r, &t, json!({ "session_id": id, "resource_id": rid })).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["truncated"], true);
    assert!(!v.to_string().contains(&KEY[..10]), "no part of the key");
}

/// A redirect is not followed: it is reported, with its target in
/// canonical form for the owner to add, and logged.
#[tokio::test]
async fn docs_redirect_not_followed_and_reported() {
    let d = desk();
    let id = d.session("demo-local", None, Budget::default());
    let now = d.clock.now_utc();
    let add = |u: &str| {
        d.store
            .add_discovery_resource(id, u, "owner", now)
            .unwrap()
            .unwrap()
    };
    let (moved, away) = (
        add("https://docs.example.org/v1/guide"),
        add("https://docs.example.org/v1/old"),
    );
    let (r, t) = ready_docs(
        &d,
        FixtureFetch::new()
            .with_response(
                "https://docs.example.org/v1/guide",
                page(301, &[("location", "/v2/guide")], ""),
            )
            .with_response(
                "https://docs.example.org/v2/guide",
                html("<p>New guide</p>"),
            )
            .with_response(
                "https://docs.example.org/v1/old",
                page(302, &[("location", "https://192.0.2.1/admin")], ""),
            ),
    )
    .await;
    let (s, v) = docs(&r, &t, json!({ "session_id": id, "resource_id": moved })).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["moved_to"], "https://docs.example.org/v2/guide");
    assert!(!v.to_string().contains("New guide"), "not followed");
    let (s, v) = docs(&r, &t, json!({ "session_id": id, "resource_id": away })).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["moved_to"], Value::Null, "not a resource");
    let outcomes: Vec<String> = d
        .store
        .discovery_log(id)
        .unwrap()
        .into_iter()
        .map(|e| e.outcome)
        .collect();
    assert_eq!(
        outcomes,
        [
            "moved: https://docs.example.org/v2/guide",
            "moved: (not a resource)"
        ]
    );
    // Nothing was listed by the redirect itself.
    assert_eq!(d.store.discovery_resources(id).unwrap().len(), 2);
}

/// A host is exact: credentials before `@` do not make `evil.example`
/// GitHub, and a longer host is listed as itself.
#[tokio::test]
async fn forged_domain_suffix_refused() {
    let d = desk();
    let id = d.session("demo-local", None, Budget::default());
    let (r, t) = ready_docs(&d, FixtureFetch::new()).await;
    let found = listed(
        &d,
        &r,
        &t,
        id,
        json!({ "name": "app", "version": "1.0.0", "homepage": "https://github.com@evil.example/app",
            "repository": "https://github.com.evil.example/app" }),
    )
    .await;
    assert_eq!(urls(&found), ["https://github.com.evil.example/app"]);
}

/// A URL with a query is not a resource, nor one that held a secret.
#[tokio::test]
async fn resource_with_query_refused() {
    let d = desk();
    let id = d.session("demo-local", None, Budget::default());
    let (r, t) = ready_docs(&d, FixtureFetch::new()).await;
    let found = listed(
        &d,
        &r,
        &t,
        id,
        json!({ "name": "app", "version": "1.0.0", "homepage": "https://docs.example.org/guide?ref=x",
            "repository": format!("https://github.com/example/{KEY}") }),
    )
    .await;
    assert!(found.is_empty(), "{found:?}");
    assert!(d.store.discovery_resources(id).unwrap().is_empty());
}

/// Each fetch takes one operation and its size from the session's budget.
#[tokio::test]
async fn docs_fetch_consumes_session_budget() {
    let d = desk();
    let id = d.session(
        "demo-local",
        None,
        Budget {
            ops: 2,
            bytes: 8 * 1024 * 1024,
            minutes: 15,
        },
    );
    let rid = d
        .store
        .add_discovery_resource(
            id,
            "https://docs.example.org/guide",
            "owner",
            d.clock.now_utc(),
        )
        .unwrap()
        .unwrap();
    let (r, t) = ready_docs(
        &d,
        FixtureFetch::new().with_response(
            "https://docs.example.org/guide",
            page(
                200,
                &[("content-type", "text/markdown")],
                &"# Guide\n".repeat(100),
            ),
        ),
    )
    .await;
    let (s, _) = docs(&r, &t, json!({ "session_id": id, "resource_id": rid })).await;
    assert_eq!(s, StatusCode::OK);
    let log = d.store.discovery_log(id).unwrap();
    let used = log[0].bytes;
    assert!(used > 800, "{used}");
    let session = d.store.discovery_session(id).unwrap().unwrap();
    assert_eq!(
        (session.ops_left, session.bytes_left),
        (1, 8 * 1024 * 1024 - used)
    );
    let (s, _) = docs(&r, &t, json!({ "session_id": id, "resource_id": rid })).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = docs(&r, &t, json!({ "session_id": id, "resource_id": rid })).await;
    assert_eq!(s, StatusCode::TOO_MANY_REQUESTS);
}

/// The session lists the host's record-card URLs and the release pages
/// the backend fetched; a page that is not text is refused.
#[tokio::test]
async fn session_lists_record_documentation() {
    let d = desk();
    d.store
        .replace_release_notes(
            "example-cli",
            "github:example/cli",
            &[ud_store::ReleaseNote {
                record_id: "example-cli".into(),
                source: "github:example/cli".into(),
                version: "3.5.0".into(),
                url: "https://github.com/example/cli/releases/tag/v3.5.0".into(),
                body: "Faster.".into(),
                fetched_at: d.clock.now_utc(),
            }],
        )
        .unwrap();
    let id = d.session("demo-local", None, Budget::default());
    let (r, t) = ready_docs(
        &d,
        FixtureFetch::new().with_response(
            "https://example.invalid/cli",
            page(200, &[("content-type", "application/pdf")], "%PDF"),
        ),
    )
    .await;
    let (s, v) = explore(&r, &t, json!({ "session_id": id, "op": "session" })).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let res = v["resources"].as_array().unwrap();
    let got: Vec<(&str, &str)> = res
        .iter()
        .map(|r| (r["url"].as_str().unwrap(), r["source"].as_str().unwrap()))
        .collect();
    for want in [
        ("https://example.invalid/cli", "record"),
        ("https://example.invalid/cli/docs/upgrade", "record"),
        ("https://github.com/example/cli", "record"),
        (
            "https://github.com/example/cli/releases/tag/v3.5.0",
            "upstream",
        ),
    ] {
        assert!(got.contains(&want), "{want:?} in {got:?}");
    }
    let home = res
        .iter()
        .find(|r| r["url"] == "https://example.invalid/cli")
        .unwrap()["resource_id"]
        .as_i64()
        .unwrap();
    let (s, v) = docs(&r, &t, json!({ "session_id": id, "resource_id": home })).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
}

/// Untrusted data that escaping doubles still ends in its closing tag,
/// within the response cap, for pages and for exploration output alike
/// (review P69-C3).
#[tokio::test]
async fn untrusted_block_keeps_its_closing_tag() {
    let check = |v: &Value| {
        assert!(v.get("text").is_none(), "not cut by the generic cap: {v}");
        let block = v["untrusted"].as_str().unwrap();
        assert!(block.starts_with("<untrusted_source origin="));
        assert!(block.ends_with("[cut]\n</untrusted_source>"));
        assert_eq!(v["truncated"], true);
        assert!(v.to_string().len() <= ud_assistant::tools::MAX_RESPONSE);
    };
    let d = desk();
    let id = d.session("demo-local", None, Budget::default());
    let rid = d
        .store
        .add_discovery_resource(id, "https://docs.example.org/q", "owner", d.clock.now_utc())
        .unwrap()
        .unwrap();
    let quotes = "\"\\".repeat(12 * 1024);
    let (r, t) = ready_docs(
        &d,
        FixtureFetch::new().with_response(
            "https://docs.example.org/q",
            page(200, &[("content-type", "text/plain")], &quotes),
        ),
    )
    .await;
    let (s, v) = docs(&r, &t, json!({ "session_id": id, "resource_id": rid })).await;
    assert_eq!(s, StatusCode::OK);
    check(&v);
    // A command's output.
    let out: &'static str = Box::leak(format!("{}\n", "\"\\\"".repeat(20 * 1024)).into_boxed_str());
    let (r, t) = ready(&d, "launch-1", out).await;
    let (s, v) = explore(
        &r,
        &t,
        json!({ "session_id": id, "op": "run", "program": "dpkg-query",
            "args": [DPKG_FORMAT, "--show"] }),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    check(&v);
}

/// The final redaction pass can lengthen text already redacted (a saved
/// key `REDACTED` turns `[REDACTED]` into `[[REDACTED]]`); the block is
/// fitted again after it and keeps its closing tag (review P70-C2).
#[tokio::test]
async fn untrusted_block_fits_after_the_final_redaction() {
    let d = desk();
    d.redactor.add(SecretMatcher::new("REDACTED"));
    let id = d.session("demo-local", None, Budget::default());
    let out: &'static str = Box::leak(format!("{KEY} ").repeat(4000).into_boxed_str());
    let (r, t) = ready(&d, "launch-1", out).await;
    let (s, v) = explore(
        &r,
        &t,
        json!({ "session_id": id, "op": "run", "program": "dpkg-query",
            "args": [DPKG_FORMAT, "--show"] }),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v.get("text").is_none(), "not cut by the generic cap: {v}");
    let block = v["untrusted"].as_str().unwrap();
    assert!(
        block.ends_with("[cut]\n</untrusted_source>"),
        "{}",
        &block[block.len() - 80..]
    );
    assert!(!block.contains(KEY));
    assert!(v.to_string().len() <= ud_assistant::tools::MAX_RESPONSE);
}

/// PLAN Task 27: with `--pi-updates`, the exploration roots live in the
/// host's enrolment record only. The session and every read take them
/// from there, not from the discovery settings; a host without a record
/// has none.
#[tokio::test]
async fn roots_come_from_the_enrolment_record_with_the_switch() {
    use ud_core::enrolment::{Destination, EnrolledAccount, HostCapability, HostEnrolment};
    let d = desk();
    d.write(
        "inner/app/package.json",
        r#"{"name":"app","version":"1.0.0"}"#,
    );
    d.write("outer/notes.txt", "x");
    // The discovery settings name the whole tree.
    let id = d.session("demo-local", None, Budget::default());
    let root = d.root.to_str().unwrap().to_owned();
    let inner = format!("{root}/inner");
    let (r, t, _) = ready_with(&d, "launch-1", checks(""), true).await;
    // No record yet: no roots at all.
    let (s, v) = explore(&r, &t, json!({ "session_id": id, "op": "session" })).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["roots"], json!([]), "{v}");
    let (s, v) = explore(
        &r,
        &t,
        json!({ "session_id": id, "op": "list_dir", "path": format!("{root}/outer") }),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    // The record's roots: only the inner tree.
    d.store
        .record_host_enrolment(&HostEnrolment {
            host_id: "demo-local".into(),
            destination: Destination::Local,
            host_key: None,
            accounts: vec![EnrolledAccount {
                name: "update-desk".into(),
                dedicated: true,
                login_key_id: "local".into(),
                user_manager: false,
            }],
            exploration_roots: vec![inner.clone()],
            account_homes: Some(vec![]),
            capability: HostCapability {
                systemd: false,
                wrapper: None,
                wrapper_trusted: false,
                dpkg_repack: false,
                clock_offset_ms: 0,
                observed_at: d.clock.now_utc(),
                separation: None,
                separation_result: None,
            },
        })
        .unwrap();
    let (s, v) = explore(&r, &t, json!({ "session_id": id, "op": "session" })).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["roots"], json!([inner]), "{v}");
    let (s, v) = explore(
        &r,
        &t,
        json!({ "session_id": id, "op": "list_dir", "path": format!("{inner}/app") }),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = explore(
        &r,
        &t,
        json!({ "session_id": id, "op": "list_dir", "path": format!("{root}/outer") }),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert!(
        v.to_string().contains("outside the exploration roots"),
        "{v}"
    );
    // Without the switch, the settings' roots, as before.
    let (r, t, _) = ready_with(&d, "launch-1", checks(""), false).await;
    let (s, v) = explore(&r, &t, json!({ "session_id": id, "op": "session" })).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["roots"], json!([root]), "{v}");
}

// --- audit A-M7: `ud_discovery_run` is an operation of the owner's session ---

/// `npm ls -g`'s answer, and how many commands reached the host.
fn counted_listing() -> (Arc<FakeTransport>, Arc<std::sync::atomic::AtomicUsize>) {
    let n = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = n.clone();
    let t = FakeTransport::new(move |_, _| {
        seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(CmdOutput {
            code: Some(0),
            stdout: "left-pad\t1.3.0\tii \n".into(),
            stderr: String::new(),
            program_path: None,
        })
    });
    (Arc::new(t), n)
}

async fn listing(router: &axum::Router, token: &str, args: Value) -> (StatusCode, Value) {
    post(
        router,
        "/tools/ud_discovery_run",
        token,
        json!({ "tool": "ud_discovery_run", "args": args, "request_id": "call-1" }),
    )
    .await
}

fn ran(n: &std::sync::atomic::AtomicUsize) -> usize {
    n.load(std::sync::atomic::Ordering::SeqCst)
}

/// Audit A-M7: a listing runs only in a discovery session the owner
/// started for this launch, still open: none without a session id, with an
/// unknown one, another launch's or an ended one; nothing reaches the host
/// and nothing is stored.
#[tokio::test]
async fn a_m7_a_listing_needs_the_owners_session_of_this_launch() {
    let d = desk();
    let id = d.session("demo-local", None, Budget::default());
    let (transport, n) = counted_listing();
    let (r1, t1, _) = ready_on(&d, "launch-1", checks_on(transport.clone())).await;
    let (r2, t2, _) = ready_on(&d, "launch-2", checks_on(transport)).await;
    let (s, v) = listing(
        &r1,
        &t1,
        json!({ "host_id": "demo-local", "template": "npm_global_list" }),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "no session: {v}");
    let (s, v) = listing(
        &r1,
        &t1,
        json!({ "session_id": id + 99, "host_id": "demo-local", "template": "npm_global_list" }),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "unknown session: {v}");
    let (s, v) = listing(
        &r2,
        &t2,
        json!({ "session_id": id, "host_id": "demo-local", "template": "npm_global_list" }),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "another launch's session: {v}");
    d.clock.advance(Duration::from_secs(15 * 60));
    let (s, v) = listing(
        &r1,
        &t1,
        json!({ "session_id": id, "host_id": "demo-local", "template": "npm_global_list" }),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT, "an ended session: {v}");
    assert_eq!(ran(&n), 0, "nothing reached the host");
    assert!(d.store.unsaved_suggestions().unwrap().is_empty());
}

/// Audit A-M7: only on the session's host, and only while the owner's
/// discovery switch for it is on. Each refusal is charged and logged, as an
/// exploration call's is, and runs nothing.
#[tokio::test]
async fn a_m7_a_listing_runs_only_on_the_sessions_host_with_discovery_on() {
    let d = desk();
    let id = d.session("demo-local", None, Budget::default());
    let (transport, n) = counted_listing();
    let (r, t, _) = ready_on(&d, "launch-1", checks_on(transport)).await;
    let (s, v) = listing(
        &r,
        &t,
        json!({ "session_id": id, "host_id": "demo-remote", "template": "npm_global_list" }),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "another host: {v}");
    d.store
        .set_discovery_host(&DiscoveryHost {
            host_id: "demo-local".into(),
            enabled: false,
            roots: vec![],
            denylist: vec![],
        })
        .unwrap();
    let (s, v) = listing(
        &r,
        &t,
        json!({ "session_id": id, "host_id": "demo-local", "template": "npm_global_list" }),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "discovery switched off: {v}");
    assert_eq!(ran(&n), 0, "nothing reached the host");
    assert!(d.store.unsaved_suggestions().unwrap().is_empty());
    let log = d.store.discovery_log(id).unwrap();
    assert_eq!(log.len(), 2, "{log:?}");
    assert!(log.iter().all(|e| e.op == "discovery_run"), "{log:?}");
    assert!(
        log.iter().all(|e| e.outcome.starts_with("refused")),
        "{log:?}"
    );
    assert_eq!(
        d.store.discovery_session(id).unwrap().unwrap().ops_left,
        198,
        "both were charged"
    );
}

/// `demo-remote` enrolled at `address`, observed at `secs`.
fn remote_enrolment(address: &str, secs: i64) -> ud_core::enrolment::HostEnrolment {
    use ud_core::enrolment::{Destination, EnrolledAccount, HostCapability, HostEnrolment};
    HostEnrolment {
        host_id: "demo-remote".into(),
        destination: Destination::Ssh {
            address: address.into(),
            port: 22,
        },
        host_key: Some("SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into()),
        accounts: vec![EnrolledAccount {
            name: "update-desk".into(),
            dedicated: true,
            login_key_id: "key-update-desk".into(),
            user_manager: false,
        }],
        exploration_roots: Vec::new(),
        account_homes: None,
        capability: HostCapability {
            systemd: false,
            wrapper: None,
            wrapper_trusted: false,
            dpkg_repack: false,
            clock_offset_ms: 0,
            observed_at: chrono::Utc::now() + chrono::Duration::seconds(secs),
            separation: None,
            separation_result: None,
        },
    }
}

/// DESIGN 2.1 item 13: on a host whose enrolment a
/// destination change withdrew, a listing the session and the switch
/// allow runs nothing until the host is enrolled again.
#[tokio::test]
async fn a_listing_waits_for_a_fresh_enrolment_after_a_destination_change() {
    let d = desk();
    d.store
        .record_host_enrolment(&remote_enrolment("demo-remote.example", 0))
        .unwrap();
    let (rev, cat) = d.store.current_catalog().unwrap().unwrap();
    let mut src = cat.to_sources();
    src.hosts = src
        .hosts
        .replace("demo-remote.example", "demo-moved.example");
    let moved = Catalog::from_sources(&src, &ud_core::templates::ProbeRegistry::builtin()).unwrap();
    d.store.save_catalog(&moved, Actor::Owner, rev).unwrap();
    let id = d.session("demo-remote", None, Budget::default());
    let (transport, n) = counted_listing();
    let (r, t, _) = ready_on(&d, "launch-1", checks_on(transport)).await;
    let args = json!({ "session_id": id, "host_id": "demo-remote", "template": "dpkg_list" });
    let (s, v) = listing(&r, &t, args.clone()).await;
    assert_eq!(ran(&n), 0, "nothing reached the host");
    assert_eq!(s, StatusCode::CONFLICT, "{v}");
    assert!(
        v.to_string()
            .contains("Enrol this host again before discovery"),
        "{v}"
    );
    d.store
        .record_host_enrolment(&remote_enrolment("demo-moved.example", 1))
        .unwrap();
    let (s, v) = listing(&r, &t, args).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(ran(&n) > 0);
}

/// Audit A-M7: each listing is one operation of the session's budget,
/// logged as `discovery_run`; once the budget is used up, the next is
/// refused before anything runs.
#[tokio::test]
async fn a_m7_each_listing_is_one_operation_of_the_budget() {
    let d = desk();
    let id = d.session(
        "demo-local",
        None,
        Budget {
            ops: 1,
            bytes: 8 * 1024 * 1024,
            minutes: 15,
        },
    );
    let (transport, n) = counted_listing();
    let (r, t, _) = ready_on(&d, "launch-1", checks_on(transport)).await;
    let args = json!({ "session_id": id, "host_id": "demo-local", "template": "dpkg_list" });
    let (s, v) = listing(&r, &t, args.clone()).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["added"], 1, "{v}");
    let ran_once = ran(&n);
    assert!(ran_once > 0);
    assert_eq!(d.store.discovery_session(id).unwrap().unwrap().ops_left, 0);
    let log = d.store.discovery_log(id).unwrap();
    assert_eq!(
        (log[0].op.as_str(), log[0].outcome.as_str()),
        ("discovery_run", "ok")
    );
    assert!(log[0].target.contains("dpkg_list"), "{log:?}");
    let (s, v) = listing(&r, &t, args).await;
    assert_eq!(s, StatusCode::TOO_MANY_REQUESTS, "{v}");
    assert_eq!(ran(&n), ran_once, "the refused listing ran nothing");
    assert_eq!(d.store.unsaved_suggestions().unwrap().len(), 1);
}

/// Review P409 Major 4: the session's listings run in system context,
/// where npm and pip listings are refused. The answer says so in fixed
/// words, as a 422 like the other listing refusals, and the log keeps it;
/// nothing reaches the host.
#[tokio::test]
async fn npm_and_pip_listings_say_they_are_refused_in_system_context() {
    let d = desk();
    let id = d.session("demo-local", None, Budget::default());
    let (transport, n) = counted_listing();
    let (r, t, _) = ready_on(&d, "launch-1", checks_on(transport)).await;
    for template in ["npm_global_list", "pip_list"] {
        let (s, v) = listing(
            &r,
            &t,
            json!({ "session_id": id, "host_id": "demo-local", "template": template }),
        )
        .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{template}: {v}");
        let error = v["error"].as_str().unwrap();
        assert!(error.contains("system context"), "{error}");
        assert!(
            error.starts_with("npm_global_list and pip_list are refused"),
            "{error}"
        );
    }
    assert_eq!(ran(&n), 0, "nothing reached the host");
    let log = d.store.discovery_log(id).unwrap();
    assert_eq!(log.len(), 2, "{log:?}");
    assert!(
        log.iter().all(|e| e
            .outcome
            .starts_with("refused: npm_global_list and pip_list are refused")),
        "{log:?}"
    );
}
