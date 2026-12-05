//! The tool socket's lifecycle: retirement, draining, shutdown and the
//! re-check budget at its edges (DESIGN 7.4; PLAN Task 16). Adopted from
//! GPT-6 Astra's review P47 probes (docs/reviews/astra-p47.md).

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;
use ud_adapters::fetch::FixtureFetch;
use ud_adapters::transport::{CmdOutput, FakeTransport, FixedEnv};
use ud_adapters::upstream::Endpoints;
use ud_assistant::tools::{
    MAX_RESPONSE, RecheckBudget, TOOLS, ToolChecks, ToolDeps, ToolServer, ToolState, tools_router,
};
use ud_core::catalog::{Catalog, CatalogSources};
use ud_core::clock::TestClock;
use ud_core::redact::{Redactor, SecretMatcher};
use ud_core::templates::{ProbeRegistry, Template};
use ud_store::{Actor, Store};

const KEY: &str = "syntheticToolKey42";

struct Desk {
    _dir: tempfile::TempDir,
    store: Arc<Store>,
    redactor: Arc<Redactor>,
    clock: Arc<TestClock>,
}

/// The shipped examples with each program reader replaced by `dpkg_version`
/// of the record's own id, so a re-check sends its probe (DESIGN 15.3's
/// reader boundary refuses a program reader in system context).
fn examples() -> CatalogSources {
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/catalog-v1");
    let cat = Catalog::load(&dir).unwrap();
    let mut src = cat.to_sources();
    src.records = cat
        .records()
        .iter()
        .map(|r| {
            let mut r = r.clone();
            if r.installed.as_ref().is_some_and(Template::runs_program) {
                r.installed = Some(Template::DpkgVersion {
                    package: r.id.clone(),
                });
                if let Some(u) = r
                    .upstream
                    .as_mut()
                    .filter(|u| u.scheme != ud_core::version::Scheme::Debian)
                {
                    u.installed_part = Some(ud_core::catalog::InstalledPart::DebianUpstream);
                }
            }
            r.to_toml()
        })
        .collect();
    src
}

fn desk_with(src: CatalogSources) -> Desk {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let store = Arc::new(Store::open(&dir.path().join("state")).unwrap());
    let cat = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    store.save_catalog(&cat, Actor::Owner, 0).unwrap();
    let clock = Arc::new(TestClock::new(chrono::Utc::now()));
    let redactor = Arc::new(Redactor::new(clock.clone()));
    redactor.add(SecretMatcher::new(KEY));
    Desk {
        _dir: dir,
        store,
        redactor,
        clock,
    }
}

fn desk() -> Desk {
    desk_with(examples())
}

fn deps(d: &Desk, checks: Option<ToolChecks>) -> ToolDeps {
    ToolDeps {
        root_signer: None,
        pi_updates: None,
        store: d.store.clone(),
        clock: d.clock.clone(),
        redactor: d.redactor.clone(),
        checks,
        check_gate: Arc::new(AtomicBool::new(false)),
        budget: Arc::new(Mutex::new(RecheckBudget::default())),
        supervisor: None,
    }
}

fn fake_checks(stdout: &'static str) -> ToolChecks {
    ToolChecks {
        transport: Arc::new(FakeTransport::new(move |_, _| {
            Ok(CmdOutput {
                code: Some(0),
                stdout: stdout.into(),
                stderr: String::new(),
                program_path: None,
            })
        })),
        fetch: Arc::new(FixtureFetch::new()),
        docs: Arc::new(FixtureFetch::new()),
        endpoints: Endpoints::default(),
        env: FixedEnv {
            path: FixedEnv::STANDARD_PATH.into(),
            lang: "C.UTF-8".into(),
            home: None,
        },
        probe_timeout: Duration::from_secs(5),
    }
}

async fn post(
    router: &axum::Router,
    path: &str,
    token: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    let mut req = Request::post(path).header("content-type", "application/json");
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    let resp = router
        .clone()
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    assert!(bytes.len() <= MAX_RESPONSE, "{}", bytes.len());
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn tool(router: &axum::Router, token: &str, name: &str, args: Value) -> (StatusCode, Value) {
    post(
        router,
        &format!("/tools/{name}"),
        Some(token),
        json!({ "tool": name, "args": args, "request_id": "call-1" }),
    )
    .await
}

use std::sync::atomic::Ordering::SeqCst;

async fn bounded<F: std::future::Future>(f: F) -> F::Output {
    tokio::time::timeout(Duration::from_secs(5), f)
        .await
        .expect("probe timeout")
}
async fn until(mut f: impl FnMut() -> bool) {
    bounded(async {
        while !f() {
            tokio::task::yield_now().await;
        }
    })
    .await
}
fn save_scope(d: &Desk) {
    d.store
        .save_scope(&d.store.scope().unwrap().set, Actor::Owner, 0)
        .unwrap();
}
async fn ready_deps(dp: ToolDeps) -> (ToolState, axum::Router, String) {
    let (st, token, _) = ToolState::new(dp, "review").unwrap();
    let router = tools_router(st.clone());
    post(
        &router,
        "/handshake",
        Some(token.as_str()),
        json!({"active_tools": TOOLS}),
    )
    .await;
    (st, router, token.as_str().to_owned())
}
fn delayed(d: &Desk) -> (ToolDeps, Arc<FakeTransport>, Arc<AtomicBool>) {
    let transport = Arc::new(
        FakeTransport::new(|_, _| {
            Ok(CmdOutput {
                code: Some(0),
                stdout: "v22.0.0\n".into(),
                stderr: String::new(),
                program_path: None,
            })
        })
        .with_delay(Duration::from_millis(500)),
    );
    let mut checks = fake_checks("");
    checks.transport = transport.clone();
    let dp = deps(d, Some(checks));
    let gate = dp.check_gate.clone();
    (dp, transport, gate)
}
async fn socket_post(path: &std::path::Path, token: &str, route: &str, body: Value) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let body = body.to_string();
    let mut stream = tokio::net::UnixStream::connect(path).await.unwrap();
    stream.write_all(format!("POST {route} HTTP/1.1\r\nHost: tools\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
    let mut out = String::new();
    bounded(stream.read_to_string(&mut out)).await.unwrap();
    out
}
async fn start_socket_check(server: &ToolServer, token: &str) -> tokio::task::JoinHandle<String> {
    let path = server.socket_path().to_owned();
    assert!(
        socket_post(&path, token, "/handshake", json!({"active_tools": TOOLS}))
            .await
            .starts_with("HTTP/1.1 200")
    );
    let token = token.to_owned();
    tokio::spawn(async move {
        socket_post(&path, &token, "/tools/ud_recheck_request", json!({
            "tool": "ud_recheck_request", "args": {"record_id": "demo-node"}, "request_id": "review"
        })).await
    })
}

#[tokio::test]
async fn p47_cancelled_caller_finishes_check_then_releases_gate() {
    let d = desk();
    save_scope(&d);
    let (dp, transport, gate) = delayed(&d);
    let (st, router, token) = ready_deps(dp).await;
    let task = tokio::spawn(async move {
        tool(
            &router,
            &token,
            "ud_recheck_request",
            json!({"record_id":"demo-node"}),
        )
        .await
    });
    until(|| !transport.calls().is_empty()).await;
    task.abort();
    assert!(bounded(task).await.unwrap_err().is_cancelled());
    assert!(gate.load(SeqCst));
    st.retire();
    bounded(st.drain()).await;
    assert!(!gate.load(SeqCst));
    assert!(d.store.last_check().unwrap().unwrap().finished_at.is_some());
}

#[tokio::test]
async fn p47_server_shutdown_drains_result_writes_after_retire() {
    let d = desk();
    save_scope(&d);
    let (dp, transport, gate) = delayed(&d);
    let (server, token) = ToolServer::bind(&d._dir.path().join("run"), "shutdown", dp).unwrap();
    let path = server.socket_path().to_owned();
    let request = start_socket_check(&server, token.as_str()).await;
    until(|| !transport.calls().is_empty()).await;
    assert!(d.store.last_check().unwrap().unwrap().finished_at.is_none());
    let shutdown = tokio::spawn(server.shutdown());
    until(|| !path.exists()).await;
    assert!(!shutdown.is_finished());
    assert!(gate.load(SeqCst));
    bounded(shutdown).await.unwrap();
    assert!(!gate.load(SeqCst));
    assert!(d.store.last_check().unwrap().unwrap().finished_at.is_some());
    assert!(bounded(request).await.unwrap().starts_with("HTTP/1.1 200"));
    assert_eq!(
        d.store
            .history("demo-node", ud_core::evidence::Axis::Installed)
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn p47_server_drop_leaves_check_owned_and_finishes() {
    let d = desk();
    save_scope(&d);
    let (dp, transport, gate) = delayed(&d);
    let (server, token) = ToolServer::bind(&d._dir.path().join("run"), "drop", dp).unwrap();
    let path = server.socket_path().to_owned();
    let request = start_socket_check(&server, token.as_str()).await;
    until(|| !transport.calls().is_empty()).await;
    drop(server);
    assert!(!path.exists());
    assert!(gate.load(SeqCst));
    until(|| !gate.load(SeqCst)).await;
    assert!(d.store.last_check().unwrap().unwrap().finished_at.is_some());
    assert!(bounded(request).await.unwrap().starts_with("HTTP/1.1 200"));
}

#[tokio::test]
async fn p47_shutdown_must_preserve_rebound_socket() {
    let d = desk();
    save_scope(&d);
    let (dp, transport, _) = delayed(&d);
    let run = d._dir.path().join("run");
    let (server, token) = ToolServer::bind(&run, "reuse", dp).unwrap();
    let path = server.socket_path().to_owned();
    let request = start_socket_check(&server, token.as_str()).await;
    until(|| !transport.calls().is_empty()).await;
    let shutdown = tokio::spawn(server.shutdown());
    until(|| !path.exists()).await;
    assert!(!shutdown.is_finished());
    let (replacement, _) = ToolServer::bind(&run, "reuse", deps(&d, None)).unwrap();
    assert!(replacement.socket_path().exists());
    bounded(shutdown).await.unwrap();
    bounded(request).await.unwrap();
    assert!(
        replacement.socket_path().exists(),
        "old shutdown Drop unlinked the replacement server socket"
    );
}

#[tokio::test]
async fn p47_concurrent_drain_is_a_snapshot_not_a_shared_barrier() {
    let d = desk();
    save_scope(&d);
    let (dp, transport, gate) = delayed(&d);
    let (st, router, token) = ready_deps(dp).await;
    let request = tokio::spawn(async move {
        tool(
            &router,
            &token,
            "ud_recheck_request",
            json!({"record_id":"demo-node"}),
        )
        .await
    });
    until(|| !transport.calls().is_empty()).await;
    st.retire();
    let mut first = Box::pin(st.drain());
    assert!(
        tokio::time::timeout(Duration::from_millis(30), &mut first)
            .await
            .is_err()
    );
    bounded(st.drain()).await;
    assert!(
        gate.load(SeqCst),
        "second drain should document that it does not await the first drain"
    );
    bounded(first).await;
    assert!(!gate.load(SeqCst));
    bounded(request).await.unwrap();
}

#[tokio::test]
async fn p47_panicking_probe_releases_gate() {
    let d = desk();
    save_scope(&d);
    let mut checks = fake_checks("");
    checks.transport = Arc::new(FakeTransport::new(|_, _| panic!("synthetic probe panic")));
    let dp = deps(&d, Some(checks));
    let gate = dp.check_gate.clone();
    let (st, router, token) = ready_deps(dp).await;
    let (status, _) = bounded(tool(
        &router,
        &token,
        "ud_recheck_request",
        json!({"record_id":"demo-node"}),
    ))
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(!gate.load(SeqCst));
    st.retire();
    bounded(st.drain()).await;
    // Runner panic bookkeeping is a pre-existing limitation, distinct from gate ownership.
    assert!(d.store.last_check().unwrap().unwrap().finished_at.is_none());
}

struct PausedClock {
    pause_monotonic: bool,
    armed: AtomicBool,
    entered: std::sync::mpsc::Sender<()>,
    release: Mutex<std::sync::mpsc::Receiver<()>>,
}
impl PausedClock {
    fn pause(&self, monotonic: bool) {
        if self.pause_monotonic == monotonic && self.armed.swap(false, SeqCst) {
            self.entered.send(()).unwrap();
            self.release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(4))
                .expect("clock release timeout");
        }
    }
}
impl ud_core::clock::Clock for PausedClock {
    fn now_utc(&self) -> chrono::DateTime<chrono::Utc> {
        self.pause(false);
        chrono::Utc::now()
    }
    fn monotonic(&self) -> std::time::Instant {
        self.pause(true);
        std::time::Instant::now()
    }
}
fn paused_clock(
    monotonic: bool,
) -> (
    Arc<PausedClock>,
    std::sync::mpsc::Receiver<()>,
    std::sync::mpsc::Sender<()>,
) {
    let (entered, rx) = std::sync::mpsc::channel();
    let (tx, release) = std::sync::mpsc::channel();
    (
        Arc::new(PausedClock {
            pause_monotonic: monotonic,
            armed: AtomicBool::new(true),
            entered,
            release: Mutex::new(release),
        }),
        rx,
        tx,
    )
}
async fn wait_signal(rx: std::sync::mpsc::Receiver<()>) {
    bounded(tokio::task::spawn_blocking(move || {
        rx.recv_timeout(Duration::from_secs(3))
            .expect("signal timeout")
    }))
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p47_retire_waits_for_admitted_synchronous_write() {
    let d = desk();
    let (clock, entered, release) = paused_clock(false);
    let mut dp = deps(&d, None);
    dp.clock = clock;
    let (st, router, token) = ready_deps(dp).await;
    let task = tokio::spawn(async move {
        tool(
            &router,
            &token,
            "ud_update_propose",
            json!({"items":[{"record_id":"demo-node","target_version":null}]}),
        )
        .await
    });
    wait_signal(entered).await;
    let (retiring_tx, retiring_rx) = std::sync::mpsc::channel();
    let retire_st = st.clone();
    let mut retiring = tokio::task::spawn_blocking(move || {
        retiring_tx.send(()).unwrap();
        retire_st.retire();
    });
    wait_signal(retiring_rx).await;
    let blocked = tokio::time::timeout(Duration::from_millis(50), &mut retiring)
        .await
        .is_err();
    release.send(()).unwrap();
    bounded(retiring).await.unwrap();
    assert!(blocked, "retire passed a currently admitted write");
    assert_eq!(bounded(task).await.unwrap().0, StatusCode::OK);
    assert_eq!(d.store.drafts().unwrap().len(), 1);
    bounded(st.drain()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p47_retire_before_registration_starts_and_charges_nothing() {
    let d = desk();
    save_scope(&d);
    let (clock, entered, release) = paused_clock(true);
    let mut dp = deps(&d, Some(fake_checks("v22.0.0\n")));
    let budget = dp.budget.clone();
    let gate = dp.check_gate.clone();
    dp.clock = clock;
    let (st, router, token) = ready_deps(dp).await;
    let task = tokio::spawn(async move {
        tool(
            &router,
            &token,
            "ud_recheck_request",
            json!({"record_id":"demo-node"}),
        )
        .await
    });
    wait_signal(entered).await;
    st.retire();
    bounded(st.drain()).await;
    release.send(()).unwrap();
    assert_eq!(bounded(task).await.unwrap().0, StatusCode::GONE);
    assert!(!gate.load(SeqCst));
    assert!(d.store.last_check().unwrap().is_none());
    let mut next = deps(&d, Some(fake_checks("v22.0.0\n")));
    next.budget = budget;
    next.check_gate = gate;
    // Real time moves forward across launches.
    next.clock = Arc::new(ud_core::clock::SystemClock);
    let (_, router, token) = ready_deps(next).await;
    assert_eq!(
        bounded(tool(
            &router,
            &token,
            "ud_recheck_request",
            json!({"record_id":"demo-node"})
        ))
        .await
        .0,
        StatusCode::OK,
        "request rejected at retirement consumed the next launch's process budget without running a check"
    );
}

#[tokio::test]
async fn p47_poisoned_budget_does_not_stick_gate() {
    let d = desk();
    save_scope(&d);
    let dp = deps(&d, Some(fake_checks("v22.0.0\n")));
    let budget = dp.budget.clone();
    let gate = dp.check_gate.clone();
    assert!(
        std::thread::spawn(move || {
            let _g = budget.lock().unwrap();
            panic!("synthetic mutex poison");
        })
        .join()
        .is_err()
    );
    let (st, router, token) = ready_deps(dp).await;
    assert_eq!(
        bounded(tool(
            &router,
            &token,
            "ud_recheck_request",
            json!({"record_id":"demo-node"})
        ))
        .await
        .0,
        StatusCode::OK
    );
    st.retire();
    bounded(st.drain()).await;
    assert!(!gate.load(SeqCst));
}
