//! web, sqlite, proc: Pi-performed updates wired into `serve` (PLAN Task
//! 28 Part C2; DESIGN 14.1, 14.5, 5.7). The owner's click through `POST
//! /updates` is dispatched to the run state machine with `PiDriver`;
//! startup recovery runs before the dispatch, and a command a restart left
//! running gets its follower back from its stored bound; the batch page
//! shows each item's state, the desk's verifications and Pi's claims, and
//! a Stop behind the session and the CSRF guard. A clicked user-level
//! item runs end to end with the desk's trusted account helper release
//! (PLAN Task 28 Part B2b): the helper's own code answers the fake host's
//! streamed calls, on a synthetic install in a temporary directory.
//!
//! The host is Part B's fake host (`ud-exec/tests/run_host/fixture.rs`),
//! reached through a test [`RunHosts`]; Pi is `fake_pi` in the update
//! launch mode, playing the model's tool calls over the launch's real
//! socket (`FAKE_PI_SCRIPT`), as Part C's tests do. Everything is
//! synthetic; no model is called.

#![allow(dead_code, unused_imports)]

#[path = "../../ud-store/tests/common/mod.rs"]
mod store_common;

#[path = "../../../tests/support/skip.rs"]
mod skip;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderValue};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use store_common::{
    CLICK_FP, ClickFixture, accepted_run, card_run, click_fixture, click_local_enrolment,
    click_remote_enrolment, click_wrapper, fetched, open_with_catalog, read, t, v2_card,
};
use ud_adapters::health::HttpAnswer;
use ud_adapters::root::{RunMessage, RunSigner, Scope, SignError, Signed, sign_run_message};
use ud_adapters::transport::{CmdOutput, FakeTransport, FixedEnv, Transport, TransportError};
use ud_assistant::launch::LaunchPaths;
use ud_core::checker::ItemAccount;
use ud_core::click::{ClickItem, ClickSnapshot, ObservedVersion};
use ud_core::clock::{Clock, TestClock};
use ud_core::enrolment::HostCapability;
use ud_core::hosts::HostSpec;
use ud_core::machine::{HttpCheck, HttpExpect, ItemLocks, MachineSections, Update};
use ud_core::redact::{Redactor, SecretMatcher};
use ud_core::version::{Constraint, Scheme};
use ud_exec::commands::{
    self, CommandAnswer, CommandDeps, CommandResult, LAUNCH_UNIT, READ_OUTPUT, STOP_UNIT,
};
use ud_exec::dispatch::{RunHosts, Timing};
use ud_exec::driver::{
    Brief, Call, DriverReport, Failure, ScriptedDriver, ToolAnswer, UpdateDriver,
};
use ud_exec::prestart::PreStartDeps;
use ud_exec::run::{
    self, BatchEntry, BatchItem, ItemOutcome, ItemPlan, ItemReads, RunDeps, RunTools, StoredCovered,
};
use ud_root_proto::{Answer, Effect, KeyBytes, Kind, Outcome, Reply, ResultRecord, State, Verb};
use ud_secrets::SecretStore;
use ud_store::{Actor, RunClaim, RunStart, Store, StoreError};
use ud_web::{AppState, AssistantLaunch, Checks, PiRuns, WebConfig};

include!("../../ud-exec/tests/run_host/fixture.rs");

// ---------------------------------------------------------------------------
// The desk under test.

/// A pause in the pre-start checks: the first installed-version read (the
/// item is *claimed*) says so on `reached` and waits for `go`.
type Gate = Arc<
    Mutex<
        Option<(
            tokio::sync::oneshot::Sender<()>,
            tokio::sync::oneshot::Receiver<()>,
        )>,
    >,
>;

/// The fake host for every clicked item, and the host keys it was pinned
/// to.
struct FakeHosts {
    model: Shared,
    pins: Mutex<Vec<Option<String>>>,
    gate: Gate,
    /// The desk's trusted account helper release, as `serve`'s hosts read
    /// it from the store at start (`DeskHosts`, PLAN Task 28 Part B2b).
    helper: std::sync::OnceLock<ud_exec::account_copy::AccountHelper>,
    /// Where the account helper's streamed calls are answered, if anywhere.
    user: Mutex<Option<UserHost>>,
    /// Review P330-8: a fallback the transport keeps standing, if any.
    fallback: Mutex<Option<ud_adapters::transport::TransportEvent>>,
}

/// The fake host's account helper: the helper's own code, its runtime
/// directory and the install it keeps, and each request's operation.
#[derive(Clone)]
struct UserHost {
    runtime: PathBuf,
    app: PathBuf,
    asked: Arc<Mutex<Vec<String>>>,
}

/// What a reader gave, kept.
struct Tee<'r> {
    r: &'r mut dyn std::io::Read,
    seen: Vec<u8>,
}

impl std::io::Read for Tee<'_> {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        let n = self.r.read(b)?;
        self.seen.extend_from_slice(&b[..n]);
        Ok(n)
    }
}

/// The installed version, as the card's reader would read it here:
/// `VERSION` in the install.
fn read_version(app: &std::path::Path) -> Option<String> {
    std::fs::read_to_string(app.join("VERSION")).ok()
}

impl RunHosts for FakeHosts {
    fn pinned(&self, _card: &HostSpec, item: &ClickItem) -> Result<Arc<dyn Transport>, String> {
        self.pins.lock().unwrap().push(item.host_key.clone());
        let host = fake_host(self.model.clone());
        // Review P330-8: a standing fallback, shown every time it is asked.
        let host = match self.fallback.lock().unwrap().clone() {
            Some(e) => host.with_events(move || vec![e.clone()]),
            None => host,
        };
        let Some(u) = self.user.lock().unwrap().clone() else {
            return Ok(Arc::new(host));
        };
        let model = self.model.clone();
        Ok(Arc::new(host.with_stream_handler(
            move |_, argv, input, output| {
                assert_eq!(argv, [ud_exec::account_copy::HELPER_PATH.to_owned()]);
                let cfg = ud_xfer::host::Config::at_runtime(u.runtime.to_str().unwrap());
                let mut tee = Tee {
                    r: input,
                    seen: Vec::new(),
                };
                let code = ud_xfer::host::serve_with(&cfg, &mut tee, output);
                let op = match ud_xfer::proto::read_frame(&mut &tee.seen[..]) {
                    Ok(Some(ud_xfer::proto::Frame::Msg(ud_xfer::proto::Msg::Hello {
                        op, ..
                    }))) => format!("{op:?}").to_lowercase(),
                    // No request: the exec probe (review P223-C1).
                    Ok(None) => "probe".into(),
                    _ => "?".into(),
                };
                u.asked.lock().unwrap().push(op);
                model.lock().unwrap().installed = read_version(&u.app);
                Ok(code)
            },
        )))
    }

    fn account_helper(&self) -> Option<&ud_exec::account_copy::AccountHelper> {
        self.helper.get()
    }

    fn reads(
        &self,
        _transport: Arc<dyn Transport>,
        _card: &HostSpec,
        _item: &ClickItem,
        _sections: &MachineSections,
    ) -> Arc<dyn ItemReads> {
        Arc::new(GatedReads {
            inner: Reads(self.model.clone()),
            gate: self.gate.clone(),
        })
    }
}

/// The fixture's reads, with [`Gate`] before the first installed read.
struct GatedReads {
    inner: Reads,
    gate: Gate,
}

#[async_trait::async_trait]
impl ItemReads for GatedReads {
    async fn installed(
        &self,
        login: &HostSpec,
        admit: &ud_exec::run::Admit<'_>,
        binding: ud_exec::run::ReadBinding<'_>,
    ) -> Result<Option<String>, String> {
        let gate = self.gate.lock().unwrap().take();
        if let Some((reached, go)) = gate {
            let _ = reached.send(());
            let _ = go.await;
        }
        self.inner.installed(login, admit, binding).await
    }
    async fn packages(&self) -> Result<BTreeMap<String, String>, String> {
        self.inner.packages().await
    }
    async fn http_get(&self, address: &str, port: u16, path: &str) -> Result<HttpAnswer, String> {
        self.inner.http_get(address, port, path).await
    }
}

/// `fake_pi` as `<tmp>/bin/pi`, playing `script`.
struct Pi {
    dir: tempfile::TempDir,
}

impl Pi {
    fn new(script: Value) -> Pi {
        let dir = store_common::private_tempdir();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_fake_pi"), bin.join("pi")).unwrap();
        let script_path = dir.path().join("script.json");
        std::fs::write(&script_path, script.to_string()).unwrap();
        std::fs::write(
            bin.join("fake_pi.env"),
            format!(
                "FAKE_PI_LOG={}\nFAKE_PI_SCRIPT={}\n",
                dir.path().join("fake.log").display(),
                script_path.display()
            ),
        )
        .unwrap();
        std::fs::create_dir(dir.path().join("state")).unwrap();
        Pi { dir }
    }

    fn launch(&self) -> AssistantLaunch {
        let mut l = AssistantLaunch::new(LaunchPaths {
            state_dir: self.dir.path().join("state"),
            pi: self.dir.path().join("bin/pi"),
            node_dir: Some("/opt/node-test/bin".into()),
            extension: "/opt/update-desk/assistant/pi-extension/index.ts".into(),
        });
        l.rpc.term_after = Duration::from_millis(400);
        l.rpc.kill_after = Duration::from_millis(400);
        l
    }

    fn log(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.path().join("fake.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// Children started (not `--version`).
    fn starts(&self) -> usize {
        self.log()
            .iter()
            .filter(|l| l.starts_with("start "))
            .count()
    }

    fn answered(&self, id: &str) -> bool {
        self.log()
            .iter()
            .any(|l| l.starts_with(&format!("call {id} ")))
    }
}

/// PLAN Task 33 Batch 1: the fake host keeps `apt-refresh` running until
/// the desk's cancel, its clock left alone, so the desk's driver holds in
/// its update step (where Pi's scripted hold held before).
fn hold_refresh(d: &Desk) {
    let mut m = d.model.lock().unwrap();
    m.hang_verbs.insert("apt-refresh".into());
    m.hang_keeps_clock = true;
}

/// The owner password the desk fixture turns on (owner decision 52).
const DESK_PASSWORD: &str = "correct horse battery staple";

struct Desk {
    base: String,
    origin: String,
    dir: tempfile::TempDir,
    store: Arc<Store>,
    clock: Arc<TestClock>,
    model: Shared,
    hosts: Arc<FakeHosts>,
    /// The checks' transport, whose calls the desk's own reads made.
    transport: Arc<ud_adapters::transport::FakeTransport>,
    mem: Arc<ud_secrets::memory::MemoryStore>,
    state: AppState,
    client: reqwest::Client,
    csrf: String,
    server: tokio::task::JoinHandle<()>,
}

/// The synthetic request key the fake wrapper checks (`KEY`), as the hex
/// the desk keeps.
fn request_key_hex() -> String {
    KEY.iter().map(|b| format!("{b:02x}")).collect()
}

/// A store with the example catalog, `demo-remote`'s card logging in as
/// the run fixture's (its dedicated account, the default identity), the
/// version-2 cards `demo-agent` and `demo-tool` on it, both hosts enrolled
/// as the click fixture enrols them, the host key recorded, and each card
/// accepted by a re-check at `t(5)`: both rows offer Update.
fn clickable_store() -> (tempfile::TempDir, Store) {
    clickable_store_with(&[])
}

/// [`clickable_store`] with the version-2 cards `extra` on `demo-remote`
/// too, each accepted the same way.
fn clickable_store_with(extra: &[&str]) -> (tempfile::TempDir, Store) {
    use ud_core::catalog::Catalog;
    use ud_core::templates::ProbeRegistry;
    let (dir, store) = open_with_catalog();
    let (rev, cat) = store.current_catalog().unwrap().unwrap();
    let mut src = cat.to_sources();
    let mut hosts: toml::Table = toml::from_str(&src.hosts).unwrap();
    for h in hosts["host"].as_array_mut().unwrap() {
        let h = h.as_table_mut().unwrap();
        if h["id"].as_str() == Some("demo-remote") {
            h.insert("user".into(), "update-desk".into());
            h.remove("identity");
        }
    }
    src.hosts = toml::to_string(&hosts).unwrap();
    for (id, host) in [("demo-agent", "demo-remote"), ("demo-tool", "demo-remote")] {
        src.records.push(v2_card(id, host, id));
    }
    for id in extra {
        src.records.push(v2_card(id, "demo-remote", id));
    }
    let cat = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    store.save_catalog(&cat, Actor::Owner, rev).unwrap();
    let scope_rev = store.scope().unwrap().rev;
    store
        .save_scope(
            &ud_store::ScopeSet::draft_from(&cat),
            Actor::Owner,
            scope_rev,
        )
        .unwrap();
    store.trust_wrapper_release(&click_wrapper(), t(0)).unwrap();
    store
        .record_host_enrolment(&click_local_enrolment(0))
        .unwrap();
    store
        .record_host_enrolment(&click_remote_enrolment(0))
        .unwrap();
    store
        .set_host_key(
            "demo-remote",
            &ud_store::HostKey {
                fingerprint: CLICK_FP.into(),
                key_type: "ssh-ed25519".into(),
                enrolled_at: t(0),
            },
        )
        .unwrap();
    for id in ["demo-agent", "demo-tool"].iter().chain(extra) {
        accepted_run(&store, id, 1, "1.2.0", "1.3.0", t(5));
    }
    (dir, store)
}

/// The desk on `clickable_store`, serving on the loopback, with
/// `--pi-updates` when `pi_updates`, Pi `pi`, the fake host, and the
/// owner's open session with a configured provider and key. The dispatch
/// is not started: [`Desk::start`] does it, as `serve` does at start.
async fn desk(pi: &Pi, pi_updates: bool) -> Desk {
    let (dir, store) = clickable_store();
    desk_on(dir, store, pi, pi_updates).await
}

async fn desk_on(dir: tempfile::TempDir, store: Store, pi: &Pi, pi_updates: bool) -> Desk {
    desk_with(
        dir,
        store,
        pi,
        Opts {
            pi_updates,
            assistant: true,
            key: true,
            helper: false,
        },
    )
    .await
}

/// What [`desk_with`] gives the desk.
#[derive(Clone, Copy)]
struct Opts {
    pi_updates: bool,
    /// Pi was found when the desk started.
    assistant: bool,
    /// A provider and its key are configured in Settings.
    key: bool,
    /// The release account helper ([`HELPER_BYTES`]) was read at start
    /// (PLAN Task 28 Part B2b).
    helper: bool,
}

/// A synthetic release account helper.
const HELPER_BYTES: &[u8] = b"\x7fELF\x02\x01\x01 synthetic release account helper";

fn helper_sha() -> String {
    Sha256::digest(HELPER_BYTES)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

async fn desk_with(dir: tempfile::TempDir, store: Store, pi: &Pi, opts: Opts) -> Desk {
    let pi_updates = opts.pi_updates;
    let store = Arc::new(store);
    let clock = Arc::new(TestClock::new(t(20)));
    let model = model(clock.clone());
    let hosts = Arc::new(FakeHosts {
        model: model.clone(),
        pins: Mutex::new(Vec::new()),
        gate: Arc::new(Mutex::new(None)),
        helper: std::sync::OnceLock::new(),
        user: Mutex::new(None),
        fallback: Mutex::new(None),
    });
    // The fake wrapper's key, as the desk keeps a host's request key.
    let mem = Arc::new(ud_secrets::memory::MemoryStore::new());
    let slot = ud_secrets::SlotId::new().unwrap();
    mem.put(
        &slot,
        &ud_secrets::normalize_key_input(&request_key_hex()).unwrap(),
    )
    .unwrap();
    store
        .record_host_request_key(
            "demo-remote",
            &ud_secrets::ops::SlotRef::new(&slot, &*mem),
            t(0),
        )
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let transport = Arc::new(fake_host(model.clone()));
    let checks = Checks {
        transport: transport.clone(),
        fetch: Arc::new(ud_adapters::fetch::FixtureFetch::new()),
        docs: Arc::new(ud_adapters::fetch::FixtureFetch::new()),
        endpoints: ud_adapters::upstream::Endpoints {
            npm: "https://registry.invalid".into(),
            pypi: "https://registry.invalid".into(),
            github: "https://registry.invalid".into(),
        },
        env: FixedEnv::standard(Some("/home/demo")),
        probe_timeout: Duration::from_secs(5),
    };
    let state = AppState::new(
        store.clone(),
        clock.clone(),
        WebConfig {
            origin: base.clone(),
            secure_cookies: false,
        },
        Some(checks),
    )
    .with_secrets(ud_web::SecretHome::Given(
        mem.clone() as Arc<dyn SecretStore>
    ));
    let state = if pi_updates {
        state.with_pi_updates(ud_adapters::checker_fetch::CheckerHttp::new().unwrap())
    } else {
        state
    };
    let state = if opts.assistant {
        state.with_assistant(pi.launch())
    } else {
        state
    };
    // The release account helper, trusted as `serve` trusts it at start;
    // the hosts then hold the store's trusted release, as `DeskHosts` does.
    let state = if opts.helper {
        state
            .with_account_helper(ud_adapters::xfer_release::ReleaseHelper::from_bytes(
                HELPER_BYTES.to_vec(),
            ))
            .unwrap()
    } else {
        state
    };
    if let Some(t) = store.trusted_xfer().unwrap() {
        let _ = hosts.helper.set(ud_exec::account_copy::AccountHelper {
            sha256: t.release.sha256,
        });
    }
    let state = state
        .with_pi_runs(PiRuns {
            hosts: hosts.clone(),
            timing: Timing {
                poll: Duration::from_millis(1),
                call_timeout: Duration::from_secs(5),
                settle_polls: 3,
                unreachable_grace: Duration::from_secs(300),
                verify_poll: Duration::from_millis(1),
                verify_rounds: 2,
            },
            retry: Duration::from_millis(50),
        })
        .with_auth(None)
        .unwrap();
    let app = ud_web::owner_router(state.clone());
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let client = reqwest::Client::builder()
        .cookie_store(true)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let mut d = Desk {
        origin: base.clone(),
        base,
        dir,
        store,
        clock,
        model,
        hosts,
        transport,
        mem,
        state,
        client,
        csrf: String::new(),
        server,
    };
    let (s, html) = d.page("/").await;
    assert_eq!(s, 200, "{html}");
    // Clicks need a password (owner decision 52): the owner turns it on
    // with the startup output's setup code.
    let code = d
        .state
        .issue_setup_code()
        .unwrap()
        .expect("no password yet");
    let r = d
        .client
        .post(format!("{}/api/auth/password", d.base))
        .headers(d.same_origin())
        .header("x-ud-csrf", csrf_of(&html))
        .header(CONTENT_TYPE, "application/json")
        .body(
            json!({ "setup_code": code, "password": DESK_PASSWORD, "confirm": DESK_PASSWORD })
                .to_string(),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200, "{:?}", r.text().await);
    let (s, html) = d.page("/").await;
    assert_eq!(s, 200, "{html}");
    d.csrf = csrf_of(&html);
    if !opts.key {
        return d;
    }
    let r = d
        .client
        .post(format!("{}/api/settings/assistant/configure", d.base))
        .headers(d.same_origin())
        .header("x-ud-csrf", &d.csrf)
        .header(CONTENT_TYPE, "application/json")
        .body(
            json!({
                "expected_rev": 0,
                "provider": "openai-compatible",
                "model": "demo-model",
                "base_url": "https://llm.example/v1",
                "api_key": "ud-test-provider-key-0123456789abcdef",
            })
            .to_string(),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200, "{:?}", r.text().await);
    d
}

/// The CSRF token rendered into every owner page.
fn csrf_of(html: &str) -> String {
    let i = html.find(r#"name="ud-csrf" content=""#).expect("csrf meta");
    let rest = &html[i + r#"name="ud-csrf" content=""#.len()..];
    rest[..rest.find('"').unwrap()].to_owned()
}

impl Desk {
    /// The owner's new wrapper bundle after a move: a moved host's old
    /// request key is retired, so a fresh enrolment signs with a new one.
    fn install_fresh_request_key(&self) {
        assert!(
            self.store
                .host_request_key("demo-remote")
                .unwrap()
                .is_none(),
            "the move retired the old request key"
        );
        let slot = ud_secrets::SlotId::new().unwrap();
        self.mem
            .put(
                &slot,
                &ud_secrets::normalize_key_input(&request_key_hex()).unwrap(),
            )
            .unwrap();
        self.store
            .record_host_request_key(
                "demo-remote",
                &ud_secrets::ops::SlotRef::new(&slot, &*self.mem),
                self.clock.now_utc(),
            )
            .unwrap();
    }

    fn same_origin(&self) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert("origin", HeaderValue::from_str(&self.origin).unwrap());
        h.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
        h
    }

    async fn page(&self, path: &str) -> (u16, String) {
        let r = self
            .client
            .get(format!("{}{path}", self.base))
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.text().await.unwrap())
    }

    /// A form post as the browser makes it: status, location, body.
    async fn form(&self, path: &str, body: &str, headers: HeaderMap) -> (u16, String, String) {
        let r = self
            .client
            .post(format!("{}{path}", self.base))
            .headers(headers)
            .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(body.to_owned())
            .send()
            .await
            .unwrap();
        let status = r.status().as_u16();
        let location = r
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        (status, location, r.text().await.unwrap())
    }

    /// What a page showing `record`'s latest answer carries, as a
    /// selection form's `item` value.
    fn shown(&self, record: &str) -> (i64, String) {
        let (rev, cat) = self.store.current_catalog().unwrap().unwrap();
        let r = cat.record(record).unwrap();
        let run = self.store.latest_card_check(record).unwrap().unwrap();
        let item = format!(
            "{}.{}.{}.{}.{record}",
            self.store.host_enrolment(&r.host).unwrap().unwrap().rev,
            run.installed_obs.unwrap(),
            run.upstream_obs.unwrap(),
            ud_core::click::card_sha256(r),
        );
        (rev, item)
    }

    /// The owner's click on Update for `records` (a row's own form for
    /// one, the selection form for more), through `POST /updates` with the
    /// session's CSRF token: the batch it made.
    async fn click(&self, records: &[&str]) -> String {
        let click_id: String = (0..32).map(|i| format!("{:x}", (i * 7 + 3) % 16)).collect();
        let body = if let [record] = records {
            let (rev, item) = self.shown(record);
            let f: Vec<&str> = item.splitn(5, '.').collect();
            format!(
                "csrf={}&click_id={click_id}&record={record}&catalog_rev={rev}&card_sha256={}\
                 &enrolment_rev={}&installed_obs={}&upstream_obs={}",
                self.csrf, f[3], f[0], f[1], f[2]
            )
        } else {
            let mut b = format!("csrf={}&selection=1&click_id={click_id}", self.csrf);
            for r in records {
                let (rev, item) = self.shown(r);
                if !b.contains("catalog_rev") {
                    b.push_str(&format!("&catalog_rev={rev}"));
                }
                b.push_str(&format!("&item={item}"));
            }
            b
        };
        let (s, location, page) = self.form("/updates", &body, self.same_origin()).await;
        assert_eq!(s, 303, "{page}");
        location.trim_start_matches("/batches/").to_owned()
    }

    /// Starts recovery, the followers and the dispatch, as `serve` does.
    async fn start(&self) -> Option<tokio::task::JoinHandle<()>> {
        ud_web::start_pi_runs(&self.state).await.unwrap()
    }

    fn run_of(&self, batch: &str, item: &str) -> Option<ud_store::RunRow> {
        self.store.item_run(batch, item).unwrap()
    }

    /// Waits (real time, bounded) until `f` holds.
    async fn until(&self, what: &str, f: impl Fn(&Desk) -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        while !f(self) {
            assert!(std::time::Instant::now() < deadline, "timed out: {what}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Waits until `item`'s run in `batch` has ended.
    async fn ended(&self, batch: &str, item: &str) -> ud_store::RunRow {
        self.until(&format!("{item} ended"), |d| {
            d.run_of(batch, item)
                .is_some_and(|r| r.state == ud_store::RUN_ENDED)
        })
        .await;
        self.run_of(batch, item).unwrap()
    }

    fn steps(&self, run_id: &str) -> Vec<(String, Value)> {
        self.store
            .run_steps(run_id)
            .unwrap()
            .into_iter()
            .map(|s| (s.kind, serde_json::from_str(&s.detail_json).unwrap()))
            .collect()
    }

    fn verbs(&self) -> Vec<String> {
        self.model.lock().unwrap().verbs.clone()
    }
}

// The model's calls, as the script gives them.

fn host_run(id: &str, item: &str, command: &str) -> Value {
    json!({ "tool": "ud_host_run", "id": id, "args": { "item": item, "command": command } })
}

fn root(id: &str, item: &str, verb: &str, args: &[&str]) -> Value {
    json!({ "tool": "ud_root", "id": id, "args": { "item": item, "verb": verb, "args": args } })
}

fn upgrade(id: &str, item: &str) -> Value {
    json!({ "tool": "ud_root", "id": id, "args": {
        "item": item, "verb": "apt-upgrade", "args": ["demo-agent"],
        "effects": [{ "package": "demo-agent", "installed": "1.2.0", "candidate": "1.3.0" }],
    } })
}

fn report(id: &str, item: &str, outcome: &str, summary: &str) -> Value {
    json!({ "tool": "ud_item_report", "id": id,
            "args": { "item": item, "outcome": outcome, "summary": summary } })
}

// ---------------------------------------------------------------------------

/// PLAN Task 33 Batch 1 (A1's shape): the owner's click with `--updates`
/// and no Pi or provider key: the batch is dispatched at once to the run
/// state machine with the desk's own driver, through the fake host, pinned
/// to the click snapshot's host key. The frozen origin is read again, the
/// desk backs up, refreshes, plans, upgrades and verifies; the item is
/// *updated*. No Pi is started, and the batch page shows the desk's step as
/// the desk's, with no claim.
#[tokio::test]
async fn click_with_updates_runs_the_item_with_the_desks_driver_and_no_pi() {
    let pi = Pi::new(json!({ "demo-agent": [[
        report("rep", "demo-agent", "updated", "must never run"),
    ]] }));
    let (dir, store) = clickable_store();
    let d = desk_with(
        dir,
        store,
        &pi,
        Opts {
            pi_updates: true,
            assistant: false,
            key: false,
            helper: false,
        },
    )
    .await;
    let dispatch = d.start().await;
    assert!(dispatch.is_some(), "the dispatch runs with --updates");
    let batch = d.click(&["demo-agent"]).await;
    let run = d.ended(&batch, "demo-agent").await;
    assert_eq!(run.outcome.as_deref(), Some(run::UPDATED), "{run:?}");
    assert_eq!(
        d.hosts.pins.lock().unwrap().clone(),
        vec![Some(CLICK_FP.to_owned())]
    );
    let verbs = d.verbs();
    let names: Vec<&str> = verbs.iter().map(|v| v.split(' ').next().unwrap()).collect();
    assert_eq!(
        names,
        vec![
            "apt-plan",
            "backup",
            "apt-refresh",
            "apt-plan",
            "apt-upgrade",
            "deb-installed",
            "deb-installed",
            "backup-keep"
        ],
        "{verbs:?}"
    );
    assert_eq!(pi.starts(), 0, "no Pi launch");
    let steps = d.steps(&run.run_id);
    let verify = steps
        .iter()
        .find(|(k, _)| k == "verify")
        .map(|(_, v)| v.clone())
        .unwrap();
    assert_eq!(verify["passed"], true, "{verify}");
    let (s, html) = d.page(&format!("/batches/{batch}")).await;
    assert_eq!(s, 200);
    assert!(
        html.contains(r#"<span class="item-state">updated</span>"#),
        "{html}"
    );
    assert!(
        html.contains("Desk verification of the update, against the target 1.3.0: <b>passed</b>"),
        "{html}"
    );
    assert!(html.contains("The desk's update step: upgraded"), "{html}");
    assert!(!html.contains("Pi's claim"), "{html}");
    assert!(!html.contains("/stop\""), "no Stop once ended: {html}");
}

/// Without `--pi-updates` nothing dispatches: the click route is absent,
/// a click batch already stored is not taken up, and a command a desk left
/// running is made uncertain at start (nothing could follow it).
#[tokio::test]
async fn without_pi_updates_nothing_dispatches() {
    let pi = Pi::new(json!({}));
    let (dir, store) = clickable_store();
    let item = item_of(&store, "demo-agent", "i1");
    store
        .insert_click_snapshot(&ClickSnapshot {
            batch_id: "pb-1".into(),
            click_id: "click-pb-1".into(),
            created_at: t(10),
            items: vec![item.clone(), item_of(&store, "demo-tool", "i2")],
        })
        .unwrap();
    // A run a desk was running, its command still running.
    let clock = TestClock::new(t(12));
    assert_eq!(
        store.claim_run("pb-1", "i1", RUN, &[], &clock).unwrap(),
        RunClaim::Claimed
    );
    assert!(matches!(
        store
            .start_run(RUN, chrono::Duration::hours(1), &clock)
            .unwrap(),
        RunStart::Started { .. }
    ));
    let cmd = admit_host(&store, &item, &clock);
    let d = desk_on(dir, store, &pi, false).await;
    assert!(
        d.start().await.is_none(),
        "no dispatch without --pi-updates"
    );
    let c = d.store.command(&cmd).unwrap().unwrap();
    assert_eq!(c.state, "uncertain", "{c:?}");
    assert!(c.result_json.unwrap().contains("--pi-updates"));
    // The click route is absent.
    let (s, _, _) = d
        .form(
            "/updates",
            &format!("csrf={}&click_id=x", d.csrf),
            d.same_origin(),
        )
        .await;
    assert_eq!(s, 404);
    // A clicked item not yet taken up stays so.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(d.run_of("pb-1", "i2").is_none());
    assert_eq!(
        d.store.pending_click_batches().unwrap(),
        vec!["pb-1".to_owned()]
    );
    assert_eq!(pi.starts(), 0);
    assert!(d.model.lock().unwrap().host_commands.is_empty());
    assert!(d.verbs().is_empty());
}

/// Clicked item `item_id` of `record` as a click would fix it now.
fn item_of(store: &Store, record: &str, item_id: &str) -> ClickItem {
    let (rev, cat) = store.current_catalog().unwrap().unwrap();
    let r = cat.record(record).unwrap();
    let run = store.latest_card_check(record).unwrap().unwrap();
    ClickItem {
        item_id: item_id.into(),
        item_key: r.machine.as_ref().unwrap().identity(&r.host).key(),
        host_id: r.host.clone(),
        enrolment_rev: 1,
        destination: ud_core::enrolment::Destination::Ssh {
            address: "demo-remote.example".into(),
            port: 22,
        },
        host_key: Some(CLICK_FP.into()),
        account: "update-desk".into(),
        login_key_id: store_common::CLICK_REMOTE_KEY.into(),
        record_id: record.into(),
        catalog_rev: rev,
        card_sha256: ud_core::click::card_sha256(r),
        installed: ObservedVersion {
            observation: run.installed_obs.unwrap(),
            version: "1.2.0".into(),
        },
        upstream: ObservedVersion {
            observation: run.upstream_obs.unwrap(),
            version: "1.3.0".into(),
        },
        target_version: "1.3.0".into(),
        wrapper: Some(click_wrapper()),
        user_files_on_network: false,
        // PLAN Task 33 Batch 1: frozen as the click freezes them.
        apt_origins: vec![store_common::fake_origin(record, "1.3.0")],
        npm_origin: None,
        command_approval: None,
        system: None,
    }
}

/// Admits an account command for run `RUN` of item `item`, as the desk
/// does before it launches one; its command id.
fn admit_host(store: &Store, item: &ClickItem, clock: &TestClock) -> String {
    let id = format!("{:032x}", 0xc0ffee);
    let call = ud_store::CommandCall {
        run_id: RUN,
        batch_id: "pb-1",
        item,
        send_to: ud_store::SendTo {
            host_id: &item.host_id,
            destination: &item.destination,
            login: Some("update-desk"),
            login_key_id: &item.login_key_id,
        },
        tool_call_id: "p1",
        kind: ud_store::CommandKind::Host,
        request_json: "{\"command\":\"apt-get -y upgrade\"}",
        limit: chrono::Duration::minutes(15),
        not_after: None,
    };
    assert!(matches!(
        store.admit_command_as(&call, &id, clock, None).unwrap(),
        ud_store::CommandAdmission::Admitted { .. }
    ));
    id
}

/// A desk restart in the middle of a command: at start, recovery makes the
/// run uncertain before anything is dispatched, and the command gets its
/// follower back from the bound the ledger stored, never extended: the
/// follower polls the host (nothing is launched again) and, the command
/// still running when the stored bound passes (well before the deadline
/// and its grace), makes it uncertain. The run needs the owner's decision,
/// shown on the batch page. The batch's other item on the same host is
/// then skipped as the host's state is unknown, without Pi being started:
/// recovery ran before the dispatch.
#[tokio::test]
async fn restart_mid_command_follows_it_from_its_stored_bound_before_dispatch() {
    let pi = Pi::new(json!({ "i2": [[report("rep", "i2", "updated", "should not run")]] }));
    let (dir, store) = clickable_store();
    let agent = item_of(&store, "demo-agent", "i1");
    let tool = item_of(&store, "demo-tool", "i2");
    store
        .insert_click_snapshot(&ClickSnapshot {
            batch_id: "pb-1".into(),
            click_id: "click-pb-1".into(),
            created_at: t(10),
            items: vec![agent.clone(), tool.clone()],
        })
        .unwrap();
    let clock = TestClock::new(t(12));
    assert_eq!(
        store.claim_run("pb-1", "i1", RUN, &[], &clock).unwrap(),
        RunClaim::Claimed
    );
    assert!(matches!(
        store
            .start_run(RUN, chrono::Duration::hours(1), &clock)
            .unwrap(),
        RunStart::Started { .. }
    ));
    let cmd = admit_host(&store, &agent, &clock);
    // The desk had begun to establish how it ended: the bound stored is
    // 90 seconds after the restart's clock, far before deadline + grace.
    let bound = t(20) + chrono::Duration::seconds(90);
    assert_eq!(store.command_recovery(&cmd, bound).unwrap(), Some(bound));
    let deadline = store.command(&cmd).unwrap().unwrap().deadline_at;
    assert!(deadline + chrono::Duration::minutes(5) > bound + chrono::Duration::minutes(10));
    let d = desk_on(dir, store, &pi, true).await;
    {
        // On the host the command is still running, and stays so.
        let mut m = d.model.lock().unwrap();
        m.cmds.insert(cmd.clone(), (-2, String::new()));
        m.hang_keeps_clock = true;
    }
    d.start().await.unwrap();
    // Recovery ran first: the run is uncertain, the command still running
    // under its follower.
    assert_eq!(d.run_of("pb-1", "i1").unwrap().state, "uncertain");
    // The other item on the host is skipped, Pi never started.
    let skipped = d.ended("pb-1", "i2").await;
    assert_eq!(skipped.outcome.as_deref(), Some(run::SKIPPED_HOST));
    assert_eq!(pi.starts(), 0);
    // The follower is polling: still running until the bound.
    d.until("the follower polls", |d| {
        d.model.lock().unwrap().cmds.contains_key(&cmd)
            && d.store.command(&cmd).unwrap().unwrap().state == "running"
    })
    .await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(d.store.command(&cmd).unwrap().unwrap().state, "running");
    assert!(
        d.model.lock().unwrap().host_commands.is_empty(),
        "nothing launched again"
    );
    assert!(
        !d.model.lock().unwrap().stopped_cmds.contains(&cmd),
        "not stopped before its deadline"
    );
    // The stored bound passes (the deadline and its grace have not).
    move_to(&d.clock, bound + chrono::Duration::seconds(1));
    d.until("the command is uncertain at its stored bound", |d| {
        d.store.command(&cmd).unwrap().unwrap().state == "uncertain"
    })
    .await;
    let c = d.store.command(&cmd).unwrap().unwrap();
    assert!(
        c.result_json
            .as_deref()
            .unwrap()
            .contains("could not establish within its bound"),
        "{c:?}"
    );
    assert_eq!(c.recover_by, Some(bound), "the bound was never extended");
    assert!(d.store.running_commands().unwrap().is_empty());
    // The run needs the owner's decision; its lock stays quarantined.
    let r = d.run_of("pb-1", "i1").unwrap();
    assert_eq!(r.state, "uncertain");
    let (_, html) = d.page("/batches/pb-1").await;
    assert!(
        html.contains(r#"<span class="item-state">needs decision</span>"#),
        "{html}"
    );
    assert!(
        html.contains(r#"<span class="item-state">skipped</span>"#),
        "{html}"
    );
    assert!(
        !html.contains(" data-refresh"),
        "awaiting the owner: {html}"
    );
}

/// Stop on the batch page: refused without the CSRF token (the guard),
/// refused for an item that is not running; with it, the running item's
/// run gets the Stop with the command grace, Pi's held step is ended, and
/// the item ends *stopped after change* (its update step had begun), its
/// lock quarantined for the owner. A second Stop is refused.
#[tokio::test]
async fn stop_from_the_page_and_without_csrf_refused() {
    // PLAN Task 33 Batch 1: the desk's own driver holds in its refresh,
    // which the fake host keeps running until the desk's cancel.
    let pi = Pi::new(json!({}));
    let d = desk(&pi, true).await;
    hold_refresh(&d);
    d.start().await.unwrap();
    let batch = d.click(&["demo-agent"]).await;
    d.until("the desk's refresh holds the update step", |d| {
        d.verbs().iter().any(|v| v.starts_with("apt-refresh"))
            && d.run_of(&batch, "demo-agent")
                .is_some_and(|r| r.state == ud_store::RUN_RUNNING)
    })
    .await;
    let (_, html) = d.page(&format!("/batches/{batch}")).await;
    let stop = format!("/batches/{batch}/items/demo-agent/stop");
    assert!(html.contains(&format!(r#"action="{stop}""#)), "{html}");
    assert!(html.contains("running: the desk is updating"), "{html}");
    // Without the token: refused by the guard; nothing stored.
    let (s, _, _) = d.form(&stop, "", d.same_origin()).await;
    assert_eq!(s, 403);
    let (s, _, _) = d.form(&stop, "csrf=not-the-token", d.same_origin()).await;
    assert_eq!(s, 403);
    // The right token from another origin: refused too.
    let mut other = HeaderMap::new();
    other.insert("origin", HeaderValue::from_static("http://other.example"));
    other.insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
    let (s, _, _) = d.form(&stop, &format!("csrf={}", d.csrf), other).await;
    assert_eq!(s, 403);
    assert!(
        d.run_of(&batch, "demo-agent")
            .unwrap()
            .stop_requested_at
            .is_none()
    );
    // An item that is not running (no such item; the other card was not
    // clicked): refused.
    let (s, _, _) = d
        .form(
            &format!("/batches/{batch}/items/demo-tool/stop"),
            &format!("csrf={}", d.csrf),
            d.same_origin(),
        )
        .await;
    assert_eq!(s, 409);
    // With the token: stored, and the item ends stopped after change.
    let (s, location, body) = d
        .form(&stop, &format!("csrf={}", d.csrf), d.same_origin())
        .await;
    assert_eq!(
        (s, location.as_str()),
        (303, format!("/batches/{batch}").as_str()),
        "{body}"
    );
    let run = d.ended(&batch, "demo-agent").await;
    assert_eq!(
        run.outcome.as_deref(),
        Some(run::STOPPED_AFTER_CHANGE),
        "{run:?}"
    );
    assert_eq!(run.stop_requested_at, Some(d.clock.now_utc()), "{run:?}");
    assert!(
        !d.verbs().iter().any(|v| v.starts_with("restore")),
        "nothing restored"
    );
    let (s, _, _) = d
        .form(&stop, &format!("csrf={}", d.csrf), d.same_origin())
        .await;
    assert_eq!(s, 409, "a second Stop: not running");
    let (_, html) = d.page(&format!("/batches/{batch}")).await;
    assert!(
        html.contains(r#"<span class="item-state">stopped after change</span>"#),
        "{html}"
    );
    assert!(html.contains("needs your decision"), "{html}");
}

/// Audit A-M3: a clicked item that needs the owner's decision offers the
/// owner's control on its own page, the lift of each quarantined hold
/// (DESIGN 5.2), through the lift route behind the owner's session and the
/// CSRF guard. A running item shows none; without the token the lift is
/// refused and the hold stays; with it the hold is released and the page
/// no longer asks for a decision.
#[tokio::test]
async fn needs_decision_item_offers_the_lift_on_its_page() {
    // PLAN Task 33 Batch 1: the desk's own driver holds in its refresh,
    // which the fake host keeps running until the desk's cancel.
    let pi = Pi::new(json!({}));
    let d = desk(&pi, true).await;
    hold_refresh(&d);
    d.start().await.unwrap();
    let batch = d.click(&["demo-agent"]).await;
    d.until("the desk's refresh holds the update step", |d| {
        d.verbs().iter().any(|v| v.starts_with("apt-refresh"))
            && d.run_of(&batch, "demo-agent")
                .is_some_and(|r| r.state == ud_store::RUN_RUNNING)
    })
    .await;
    let page = format!("/batches/{batch}");
    let (_, html) = d.page(&page).await;
    assert!(
        !html.contains("/accept\"") && !html.contains("/restore\""),
        "a running item offers no recovery decision: {html}"
    );
    assert!(!html.contains("needs your decision"), "{html}");
    let stop = format!("/batches/{batch}/items/demo-agent/stop");
    let (s, _, _) = d
        .form(&stop, &format!("csrf={}", d.csrf), d.same_origin())
        .await;
    assert_eq!(s, 303);
    let run = d.ended(&batch, "demo-agent").await;
    assert_eq!(run.outcome.as_deref(), Some(run::STOPPED_AFTER_CHANGE));
    let (hold, generation) = quarantined_hold(&d.store);
    let (_, html) = d.page(&page).await;
    assert!(html.contains("needs your decision"), "{html}");
    // PLAN Task 33 Batch 2: the owner's recovery decisions, Accept the
    // host as it is and (the run recorded a backup) Restore.
    let lift = format!("/api/holds/{hold}/accept");
    for route in [lift.clone(), format!("/api/holds/{hold}/restore")] {
        assert!(
            html.contains(&format!(
                r#"data-post="{route}" data-body-generation="{generation}" data-ack-field="attested""#
            )),
            "{html}"
        );
    }
    assert!(
        html.contains(&format!("hold {hold} · generation {generation}")),
        "{html}"
    );
    let post_body = |csrf: Option<String>, headers: HeaderMap, body: Value| {
        let mut r = d
            .client
            .post(format!("{}{lift}", d.base))
            .headers(headers)
            .header(CONTENT_TYPE, "application/json")
            .body(body.to_string());
        if let Some(t) = csrf {
            r = r.header("x-ud-csrf", t);
        }
        async move { r.send().await.unwrap().status().as_u16() }
    };
    let post = |csrf: Option<String>, headers: HeaderMap| {
        post_body(
            csrf,
            headers,
            json!({ "generation": generation, "attested": true }),
        )
    };
    // Without the token, with a wrong one, or from another origin: refused
    // by the guard, the hold kept.
    assert_eq!(post(None, d.same_origin()).await, 403);
    assert_eq!(
        post(Some("not-the-token".into()), d.same_origin()).await,
        403
    );
    let mut other = HeaderMap::new();
    other.insert("origin", HeaderValue::from_static("http://other.example"));
    other.insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
    assert_eq!(post(Some(d.csrf.clone()), other).await, 403);
    assert_eq!(quarantined_hold(&d.store), (hold, generation));
    // Audit gap (Task 28c Part D, batch 2), the lift's own refusals on a
    // click hold (the version-1 flow test goes with Task 31): without the
    // attestation (422), for another generation (409), and once the recent
    // authentication has lapsed (403); each keeps the hold, claiming
    // nothing.
    assert_eq!(
        post_body(
            Some(d.csrf.clone()),
            d.same_origin(),
            json!({ "generation": generation, "attested": false }),
        )
        .await,
        422
    );
    assert_eq!(
        post_body(
            Some(d.csrf.clone()),
            d.same_origin(),
            json!({ "generation": generation + 1, "attested": true }),
        )
        .await,
        409
    );
    d.clock.advance(Duration::from_secs(11 * 60));
    assert_eq!(post(Some(d.csrf.clone()), d.same_origin()).await, 403);
    assert_eq!(quarantined_hold(&d.store), (hold, generation));
    assert!(d.store.lift_claims(hold).unwrap().is_empty());
    let r = d
        .client
        .post(format!("{}/api/reauth", d.base))
        .headers(d.same_origin())
        .header("x-ud-csrf", &d.csrf)
        .header(CONTENT_TYPE, "application/json")
        .body(json!({ "password": DESK_PASSWORD }).to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    // With the session's token: accepted, the fixed attestation claimed
    // with no advisory check; a second one finds it no longer quarantined.
    assert_eq!(post(Some(d.csrf.clone()), d.same_origin()).await, 200);
    assert_eq!(
        d.store.lift_claims(hold).unwrap(),
        vec![(None, ud_store::ACCEPT_ATTESTATION.to_owned())]
    );
    assert_eq!(post(Some(d.csrf.clone()), d.same_origin()).await, 409);
    assert!(
        !d.store
            .active_holds()
            .unwrap()
            .iter()
            .any(|h| h.hold_id == hold),
        "the hold is released"
    );
    let (_, html) = d.page(&page).await;
    assert!(!html.contains("needs your decision"), "{html}");
    assert!(!html.contains(&lift), "{html}");
    assert!(
        html.contains(r#"<span class="item-state">stopped after change</span>"#),
        "{html}"
    );
}

#[tokio::test]
async fn a_hold_whose_backup_records_no_architecture_says_why_and_offers_no_restore() {
    let pi = Pi::new(json!({}));
    let d = desk(&pi, true).await;
    hold_refresh(&d);
    d.start().await.unwrap();
    let batch = d.click(&["demo-agent"]).await;
    d.until("the desk's refresh holds the update step", |d| {
        d.verbs().iter().any(|v| v.starts_with("apt-refresh"))
            && d.run_of(&batch, "demo-agent")
                .is_some_and(|r| r.state == ud_store::RUN_RUNNING)
    })
    .await;
    let stop = format!("/batches/{batch}/items/demo-agent/stop");
    d.form(&stop, &format!("csrf={}", d.csrf), d.same_origin())
        .await;
    let run = d.ended(&batch, "demo-agent").await;
    let (hold, generation) = quarantined_hold(&d.store);
    let control = format!("/api/holds/{hold}/restore");
    let why = "the backup was taken by an earlier build, which did not record the architecture \
               of demo-agent, so it is not restored.";
    let (_, html) = d.page(&format!("/batches/{batch}")).await;
    assert!(html.contains(&control) && !html.contains(why), "{html}");
    let c = rusqlite::Connection::open(d.dir.path().join("desk.db")).unwrap();
    c.execute("DROP TRIGGER IF EXISTS run_steps_while_running", [])
        .unwrap();
    c.execute(
        "INSERT INTO run_steps(run_id, seq, kind, detail_json, at)
         SELECT run_id, (SELECT max(seq) + 1 FROM run_steps WHERE run_id = ?1), kind,
             json_remove(detail_json, '$.architectures'), at
         FROM run_steps WHERE run_id = ?1 AND kind = 'covered' ORDER BY seq DESC LIMIT 1",
        [&run.run_id],
    )
    .unwrap();
    let (_, html) = d.page(&format!("/batches/{batch}")).await;
    assert!(!html.contains(&control), "{html}");
    assert!(html.contains(why), "{html}");
    assert!(
        html.contains(
            "These steps do not confirm that the host is as it was, and they do not undo \
             packages the update added or files it changed"
        ),
        "{html}"
    );
    let r = d
        .client
        .post(format!("{}{control}", d.base))
        .headers(d.same_origin())
        .header("x-ud-csrf", &d.csrf)
        .header(CONTENT_TYPE, "application/json")
        .body(json!({ "generation": generation, "attested": true }).to_string())
        .send()
        .await
        .unwrap();
    assert!(r.status().is_client_error(), "{}", r.status());
    assert!(r.text().await.unwrap().contains(why));
    assert!(html.contains(&format!("/api/holds/{hold}/accept")));
}

/// PLAN Task 33 Batch 2 (DESIGN 15.2.5, 15.2.8 step 7): the owner's
/// **Restore** on a clicked item stopped after its change: the route takes
/// the quarantined lock over, the run is reopened for recovery 1 and
/// restores the backup it recorded through the wrapper, confirms it, and
/// ends *failed, restored*, the lock released; the page no longer asks
/// for a decision.
#[tokio::test]
async fn owner_restore_route_reopens_and_restores_the_run() {
    let pi = Pi::new(json!({}));
    let d = desk(&pi, true).await;
    hold_refresh(&d);
    d.start().await.unwrap();
    let batch = d.click(&["demo-agent"]).await;
    d.until("the desk's refresh holds the update step", |d| {
        d.verbs().iter().any(|v| v.starts_with("apt-refresh"))
            && d.run_of(&batch, "demo-agent")
                .is_some_and(|r| r.state == ud_store::RUN_RUNNING)
    })
    .await;
    let stop = format!("/batches/{batch}/items/demo-agent/stop");
    let (s, _, _) = d
        .form(&stop, &format!("csrf={}", d.csrf), d.same_origin())
        .await;
    assert_eq!(s, 303);
    let run = d.ended(&batch, "demo-agent").await;
    assert_eq!(run.outcome.as_deref(), Some(run::STOPPED_AFTER_CHANGE));
    let (hold, generation) = quarantined_hold(&d.store);
    let r = d
        .client
        .post(format!("{}/api/holds/{hold}/restore", d.base))
        .headers(d.same_origin())
        .header("x-ud-csrf", &d.csrf)
        .header(CONTENT_TYPE, "application/json")
        .body(json!({ "generation": generation, "attested": true }).to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["recovery"], 1, "{v}");
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while !d
        .store
        .run_recoveries(&run.run_id)
        .unwrap()
        .first()
        .is_some_and(|x| x.ended_at.is_some())
    {
        assert!(
            std::time::Instant::now() < deadline,
            "the owner's Restore did not end: {:?} {:?} {:?}",
            d.run_of(&batch, "demo-agent"),
            d.verbs(),
            d.steps(&run.run_id)
                .into_iter()
                .rev()
                .take(4)
                .collect::<Vec<_>>()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let after = d.run_of(&batch, "demo-agent").unwrap();
    assert_eq!(
        after.outcome.as_deref(),
        Some(run::FAILED_RESTORED),
        "{:?}",
        after.detail
    );
    // Review P328, P329-8: the run was stopped before any package
    // operation, so the restore starts from the backed-up state and sends
    // no package restore with a change, only its locked check.
    assert_eq!(
        d.model.lock().unwrap().restore_effects,
        [Some(0)],
        "{:?}",
        d.verbs()
    );
    assert!(d.store.active_holds().unwrap().is_empty());
    let (_, html) = d.page(&format!("/batches/{batch}")).await;
    assert!(!html.contains("needs your decision"), "{html}");
}

/// One failing item does not block the batch (A6's shape; PLAN Task 33
/// Batch 1): of a selection of two items on one host, the first fails
/// verification (the fake host leaves its version as it was), its incident
/// record is saved, and it is restored (*failed, restored*), with no fix
/// attempt; the second then runs and is *updated*. The page shows both,
/// each with the desk's verifications, and the first's incident record.
#[tokio::test]
async fn one_failing_item_does_not_block_the_batch() {
    let pi = Pi::new(json!({}));
    let d = desk(&pi, true).await;
    // Review P329-2: the fake host's dpkg record of demo-tool, at the
    // version the click froze (its backup checks it before any unit is
    // touched).
    d.model
        .lock()
        .unwrap()
        .debs
        .insert("demo-tool".into(), "1.2.0".into());
    d.start().await.unwrap();
    let batch = d.click(&["demo-tool", "demo-agent"]).await;
    let tool = d.ended(&batch, "demo-tool").await;
    let agent = d.ended(&batch, "demo-agent").await;
    assert_eq!(
        tool.outcome.as_deref(),
        Some(run::FAILED_RESTORED),
        "{tool:?}"
    );
    assert_eq!(agent.outcome.as_deref(), Some(run::UPDATED), "{agent:?}");
    assert!(
        tool.ended_at.unwrap() <= agent.claimed_at,
        "one at a time, in order"
    );
    let (_, html) = d.page(&format!("/batches/{batch}")).await;
    assert!(
        html.contains(r#"<span class="item-state">failed, restored</span>"#),
        "{html}"
    );
    assert!(
        html.contains(r#"<span class="item-state">updated</span>"#),
        "{html}"
    );
    // The card names no health unit, so its journal is not read; the
    // host's facts are not read yet (Batch 2).
    assert!(
        html.contains("saved before the restore, partial: journal not attempted"),
        "{html}"
    );
    assert_eq!(pi.starts(), 0);
    assert!(
        !d.steps(&tool.run_id).iter().any(|(k, _)| k == "fix"),
        "no fix step"
    );
    assert!(
        html.contains("Desk verification of the update, against the target 1.3.0: <b>failed</b>"),
        "{html}"
    );
    assert!(
        html.contains(
            "Desk verification of the restore, against the version before the run: <b>passed</b>"
        ),
        "{html}"
    );
}

#[tokio::test]
async fn only_an_outcome_that_may_leave_packages_unconfigured_shows_the_recovery_sentence() {
    const SENTENCE: &str = "If dpkg still lists unpacked packages or pending triggers from this \
         update, review that work on the host, run <code>dpkg --configure -a</code> when it is \
         appropriate to configure all pending packages, then re-check the host in Update Desk.";
    let effects = json!([{ "package": "demo-agent", "installed": "1.2.0", "candidate": "1.3.0" }]);
    let upgrade = |changed: bool, code: &str, detail: Option<&str>| {
        let mut o = json!({
            "verb": "apt-upgrade", "complete": true, "changed": changed,
            "effect_set": effects, "refused": { "code": code },
        });
        if let Some(d) = detail {
            o["refused"]["detail"] = json!(d);
        }
        o
    };
    let left = "The following packages are only half configured:\n demo-agent\n";
    for (what, outcome, audit, shown) in [
        (
            "an unconfirmed checkpoint",
            Some(upgrade(true, "host_changed", Some("/usr/bin/dpkg-query"))),
            Some(left),
            true,
        ),
        (
            "a maintainer script that failed",
            Some(upgrade(true, "apt_failed", None)),
            Some(left),
            true,
        ),
        (
            "the host's audit not read",
            Some(upgrade(true, "apt_failed", None)),
            None,
            true,
        ),
        (
            "a live check that failed on a settled host",
            Some(upgrade(true, "unit_reboot_action", None)),
            Some(""),
            false,
        ),
        (
            "a live check that failed, the audit not read",
            Some(upgrade(true, "unit_reboot_action", None)),
            None,
            false,
        ),
        (
            "a refusal before any change",
            Some(upgrade(false, "apt_failed", None)),
            Some(left),
            false,
        ),
        ("a failed verification", None, Some(left), false),
        ("an updated item", None, Some(""), false),
    ] {
        let pi = Pi::new(json!({}));
        let d = desk(&pi, true).await;
        d.model
            .lock()
            .unwrap()
            .debs
            .insert("demo-tool".into(), "1.2.0".into());
        let (upgraded, facts) = (outcome.clone(), audit);
        d.model.lock().unwrap().verb_hook = Some(Box::new(move |_, verb, _| match verb {
            "apt-upgrade" => upgraded.clone(),
            "host-facts" => {
                let mut h = json!({
                    "os_release": { "text": "ID=demo\n", "cut": false },
                    "kernel": "6.1.0-demo", "boot_id": "00000000-0000-0000-0000-000000000001",
                    "root_free_bytes": 1, "var_free_bytes": 1,
                });
                match facts {
                    Some(t) => h["dpkg_audit"] = json!({ "text": t, "cut": false }),
                    None => {
                        h["failed"] =
                            json!([{ "fact": "dpkg_audit", "reason": "it did not answer" }]);
                    }
                }
                Some(json!({ "verb": "host-facts", "complete": true, "host": h }))
            }
            _ => None,
        }));
        d.start().await.unwrap();
        let item = if what == "a failed verification" {
            "demo-tool"
        } else {
            "demo-agent"
        };
        let batch = d.click(&[item]).await;
        d.ended(&batch, item).await;
        let (_, html) = d.page(&format!("/batches/{batch}")).await;
        assert_eq!(html.contains(SENTENCE), shown, "{what}: {html}");
        assert_eq!(html.contains("dpkg --configure"), shown, "{what}");
        assert!(!html.contains("apt-repair"), "{what}");
    }
}

/// Review P330-8: a fallback the run transport keeps standing reaches
/// every run that shares the transport: of a selection of two items on one
/// host (one transport), each run records it once, and each end shows its
/// label.
#[tokio::test]
async fn a_standing_transport_fallback_is_recorded_on_each_run_of_the_batch() {
    let pi = Pi::new(json!({}));
    let d = desk(&pi, true).await;
    d.model
        .lock()
        .unwrap()
        .debs
        .insert("demo-tool".into(), "1.2.0".into());
    *d.hosts.fallback.lock().unwrap() = Some(ud_adapters::transport::TransportEvent {
        login: "update-desk@demo-remote".into(),
        what: "the run's commands could not share one SSH connection (its master connection \
               failed: ssh exited 255); each logged in on its own"
            .into(),
    });
    d.start().await.unwrap();
    let batch = d.click(&["demo-tool", "demo-agent"]).await;
    let tool = d.ended(&batch, "demo-tool").await;
    let agent = d.ended(&batch, "demo-agent").await;
    assert_eq!(
        d.hosts.pins.lock().unwrap().len(),
        1,
        "one transport for the host's items"
    );
    for run in [&tool, &agent] {
        let steps: Vec<Value> = d
            .steps(&run.run_id)
            .into_iter()
            .filter(|(k, _)| k == ud_store::STEP_TRANSPORT)
            .map(|(_, v)| v)
            .collect();
        assert_eq!(steps.len(), 1, "{}: {steps:?}", run.item_id);
        assert!(
            run.detail
                .as_deref()
                .is_some_and(|x| x.contains(ud_store::TRANSPORT_LABEL)),
            "{run:?}"
        );
    }
}

/// A desk restart while a root command ran: its follower is restarted
/// without signing or sending the `act` again; it asks the wrapper's
/// `status` (the run gate signs it for the uncertain run), finds the
/// request ended, reads its output and records how it ended. The run
/// still needs the owner's decision.
#[tokio::test]
async fn restart_mid_root_command_reads_its_end_without_resending() {
    let pi = Pi::new(json!({}));
    let (dir, store) = clickable_store();
    let agent = item_of(&store, "demo-agent", "i1");
    store
        .insert_click_snapshot(&ClickSnapshot {
            batch_id: "pb-1".into(),
            click_id: "click-pb-1".into(),
            created_at: t(10),
            items: vec![agent.clone()],
        })
        .unwrap();
    let clock = TestClock::new(t(12));
    assert_eq!(
        store.claim_run("pb-1", "i1", RUN, &[], &clock).unwrap(),
        RunClaim::Claimed
    );
    assert!(matches!(
        store
            .start_run(RUN, chrono::Duration::hours(1), &clock)
            .unwrap(),
        RunStart::Started { .. }
    ));
    let id = format!("{:032x}", 0xbeef);
    let call = ud_store::CommandCall {
        run_id: RUN,
        batch_id: "pb-1",
        item: &agent,
        send_to: ud_store::SendTo {
            host_id: &agent.host_id,
            destination: &agent.destination,
            login: Some("update-desk"),
            login_key_id: &agent.login_key_id,
        },
        tool_call_id: "p2",
        kind: ud_store::CommandKind::Root,
        request_json: "{\"verb\":\"apt-upgrade\",\"args\":[\"demo-agent\"]}",
        limit: chrono::Duration::minutes(15),
        not_after: None,
    };
    assert!(matches!(
        store.admit_command_as(&call, &id, &clock, None).unwrap(),
        ud_store::CommandAdmission::Admitted { .. }
    ));
    let d = desk_on(dir, store, &pi, true).await;
    // On the host the request ended while the desk was away.
    d.model.lock().unwrap().requests.insert(
        id.clone(),
        (
            State::Ended,
            Some(json!({
                "verb": "apt-upgrade",
                "complete": true,
                "changed": true,
                "effect_set": [{ "package": "demo-agent", "installed": "1.2.0", "candidate": "1.3.0" }],
            })),
            true,
        ),
    );
    d.start().await.unwrap();
    d.until("the root command is recorded", |d| {
        d.store.command(&id).unwrap().unwrap().state != "running"
    })
    .await;
    let c = d.store.command(&id).unwrap().unwrap();
    assert_eq!(c.state, "finished", "{c:?}");
    assert!(
        c.result_json.as_deref().unwrap().contains("\"ended\""),
        "{c:?}"
    );
    assert!(
        d.verbs().is_empty(),
        "the act was not sent again: {:?}",
        d.verbs()
    );
    assert_eq!(d.run_of("pb-1", "i1").unwrap().state, "uncertain");
    assert_eq!(pi.starts(), 0);
}

/// `f` (a store open), retried briefly while a child process another test
/// spawns still holds an inherited copy of the instance lock until it
/// execs (`ud-store/src/durable_tests.rs`'s note).
fn settled(f: impl Fn() -> Result<Store, StoreError>) -> Store {
    for _ in 0..100 {
        match f() {
            Err(StoreError::AlreadyRunning) => std::thread::sleep(Duration::from_millis(20)),
            r => return r.unwrap(),
        }
    }
    f().unwrap()
}

/// The batch page, polled (real time, bounded) until it contains `text`.
async fn page_until(d: &Desk, path: &str, text: &str) -> String {
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    loop {
        let (_, html) = d.page(path).await;
        if html.contains(text) {
            return html;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for {text:?}: {html}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Review P216-C1: a backup taken before the dispatch took a clicked batch
/// up, restored and adopted well within the click's 6 hours, never runs
/// the old click. The adoption ended its items *not started: the desk was
/// restored from a backup* and quarantined their host-and-account lock;
/// `serve --pi-updates` then starts with nothing pending: no transport,
/// no Pi, no command.
#[tokio::test]
async fn adopted_backup_never_dispatches_a_pending_click() {
    let pi = Pi::new(json!({ "i1": [[report("rep", "i1", "updated", "must not run")]] }));
    let (dir, store) = clickable_store();
    store
        .insert_click_snapshot(&ClickSnapshot {
            batch_id: "pb-1".into(),
            click_id: "click-pb-1".into(),
            created_at: t(10),
            items: vec![
                item_of(&store, "demo-agent", "i1"),
                item_of(&store, "demo-tool", "i2"),
            ],
        })
        .unwrap();
    assert_eq!(
        store.pending_click_batches().unwrap(),
        vec!["pb-1".to_owned()]
    );
    drop(store);
    // The owner restores the backup and adopts it, offline.
    let plan = settled(|| Store::open_for_adoption(dir.path()))
        .adopt(true, t(15))
        .unwrap();
    assert_eq!(
        plan.click_items,
        vec![
            ("pb-1".to_owned(), "i1".to_owned()),
            ("pb-1".to_owned(), "i2".to_owned())
        ]
    );
    let store = settled(|| Store::open(dir.path()));
    let d = desk_on(dir, store, &pi, true).await;
    assert!(d.start().await.is_some());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(d.store.pending_click_batches().unwrap().is_empty());
    for i in ["i1", "i2"] {
        let r = d.run_of("pb-1", i).unwrap();
        assert_eq!(
            (r.state.as_str(), r.outcome.as_deref(), r.detail.as_deref()),
            (
                "ended",
                Some(ud_store::INTERRUPTED_NOT_STARTED),
                Some(ud_store::RESTORED_NOT_STARTED_DETAIL)
            ),
            "{i}"
        );
    }
    assert_eq!(pi.starts(), 0);
    assert!(d.hosts.pins.lock().unwrap().is_empty(), "no transport made");
    assert!(d.model.lock().unwrap().host_commands.is_empty());
    assert!(d.verbs().is_empty());
    let holds = d.store.active_holds().unwrap();
    assert!(
        holds
            .iter()
            .any(|h| h.resource == "demo-remote/machine" && h.state == "quarantined"),
        "{holds:?}"
    );
    let (_, html) = d.page("/batches/pb-1").await;
    assert!(
        html.contains("the desk was restored from a backup"),
        "{html}"
    );
    assert!(!html.contains("Stop batch"), "{html}");
}

/// Review P216-C3, as PLAN Task 33 Batch 1 changes it: with no usable Pi
/// (none found at start), or no provider key, clicked items no longer
/// wait: the desk's own driver runs them, and no Pi starts. A click past
/// its 6 hours still ends *expired, not started*: after a restart past the
/// boundary, the desk's start records it before any pass.
#[tokio::test]
async fn pending_items_run_without_pi_or_a_key_and_still_expire() {
    let six = chrono::Duration::hours(6);
    for (assistant, key, why) in [
        (false, true, "Pi was not found when the desk started"),
        (
            true,
            false,
            "no assistant provider with a readable API key is configured",
        ),
    ] {
        let opts = Opts {
            pi_updates: true,
            assistant,
            key,
            helper: false,
        };
        // PLAN Task 33 Batch 1: nothing waits for Pi or a key any more;
        // the desk's own driver runs the item.
        let _ = why;
        let pi = Pi::new(json!({}));
        let (dir, store) = clickable_store();
        let d = desk_with(dir, store, &pi, opts).await;
        d.start().await.unwrap();
        let batch = d.click(&["demo-agent"]).await;
        let r = d.ended(&batch, "demo-agent").await;
        assert_eq!(r.outcome.as_deref(), Some(run::UPDATED), "{r:?}");
        let (_, html) = d.page(&format!("/batches/{batch}")).await;
        assert!(!html.contains("waiting:"), "{html}");
        assert_eq!(pi.starts(), 0);

        // A restart past the boundary: the start records it.
        let pi = Pi::new(json!({}));
        let (dir, store) = clickable_store();
        store
            .insert_click_snapshot(&ClickSnapshot {
                batch_id: "pb-1".into(),
                click_id: "click-pb-1".into(),
                created_at: t(10),
                items: vec![item_of(&store, "demo-agent", "i1")],
            })
            .unwrap();
        let d = desk_with(dir, store, &pi, opts).await;
        move_to(&d.clock, t(10) + six);
        d.start().await.unwrap();
        let r = d.run_of("pb-1", "i1").expect("recorded at start");
        assert_eq!(
            (r.state.as_str(), r.outcome.as_deref()),
            ("ended", Some(ud_store::EXPIRED_NOT_STARTED)),
            "{why}"
        );
        assert_eq!(pi.starts(), 0);
        assert!(d.hosts.pins.lock().unwrap().is_empty());
    }
}

/// Owner decision 47: **Stop batch** while one item runs and two wait.
/// Refused without the CSRF token, with a wrong one, and from another
/// origin, storing nothing. With it: the running item gets the owner's
/// Stop (it ends *stopped after change*: its update step had begun), and
/// the two waiting items end *not started: stopped by the owner*, never
/// dispatched (Pi started once, nothing sent for them). Once nothing is
/// left, Stop batch is refused and no longer offered.
#[tokio::test]
async fn stop_batch_stops_the_running_item_and_cancels_the_rest() {
    // PLAN Task 33 Batch 1: the desk's own driver holds in its refresh,
    // which the fake host keeps running until the desk's cancel.
    let pi = Pi::new(json!({}));
    let (dir, store) = clickable_store_with(&["demo-extra"]);
    let d = desk_on(dir, store, &pi, true).await;
    hold_refresh(&d);
    d.start().await.unwrap();
    let batch = d.click(&["demo-agent", "demo-tool", "demo-extra"]).await;
    d.until("the desk's refresh holds the update step", |d| {
        d.verbs().iter().any(|v| v.starts_with("apt-refresh"))
            && d.run_of(&batch, "demo-agent")
                .is_some_and(|r| r.state == ud_store::RUN_RUNNING)
    })
    .await;
    let stop = format!("/batches/{batch}/stop");
    let (_, html) = d.page(&format!("/batches/{batch}")).await;
    assert!(html.contains(&format!(r#"action="{stop}""#)), "{html}");
    assert!(html.contains("Stop batch"), "{html}");
    assert!(html.contains(" data-refresh"), "an item runs: {html}");
    // Without the token, a wrong one, another origin: refused by the
    // guard; nothing stored.
    let (s, _, _) = d.form(&stop, "", d.same_origin()).await;
    assert_eq!(s, 403);
    let (s, _, _) = d.form(&stop, "csrf=not-the-token", d.same_origin()).await;
    assert_eq!(s, 403);
    let mut other = HeaderMap::new();
    other.insert("origin", HeaderValue::from_static("http://other.example"));
    other.insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
    let (s, _, _) = d.form(&stop, &format!("csrf={}", d.csrf), other).await;
    assert_eq!(s, 403);
    assert!(
        d.run_of(&batch, "demo-agent")
            .unwrap()
            .stop_requested_at
            .is_none()
    );
    assert!(d.run_of(&batch, "demo-tool").is_none());
    assert!(d.run_of(&batch, "demo-extra").is_none());
    // With the token.
    let (s, location, body) = d
        .form(&stop, &format!("csrf={}", d.csrf), d.same_origin())
        .await;
    assert_eq!(
        (s, location.as_str()),
        (303, format!("/batches/{batch}").as_str()),
        "{body}"
    );
    for item in ["demo-tool", "demo-extra"] {
        let r = d.run_of(&batch, item).expect("cancelled at once");
        assert_eq!(
            (r.state.as_str(), r.outcome.as_deref()),
            ("ended", Some(ud_store::STOPPED_NOT_STARTED)),
            "{item}"
        );
    }
    let run = d.ended(&batch, "demo-agent").await;
    assert_eq!(
        run.outcome.as_deref(),
        Some(run::STOPPED_AFTER_CHANGE),
        "{run:?}"
    );
    assert_eq!(run.stop_requested_at, Some(d.clock.now_utc()), "{run:?}");
    // Let the dispatch pass over the batch again: nothing is taken up.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(d.store.pending_click_batches().unwrap().is_empty());
    assert_eq!(pi.starts(), 0, "no Pi launch");
    let host = d.model.lock().unwrap().host_commands.clone();
    assert!(
        !host
            .iter()
            .any(|c| c.contains("demo-tool") || c.contains("demo-extra")),
        "{host:?}"
    );
    assert!(
        !d.verbs()
            .iter()
            .any(|v| v.contains("demo-tool") || v.contains("demo-extra")),
        "{:?}",
        d.verbs()
    );
    // Nothing left: refused, and no longer offered.
    let (s, _, _) = d
        .form(&stop, &format!("csrf={}", d.csrf), d.same_origin())
        .await;
    assert_eq!(s, 409);
    let (_, html) = d.page(&format!("/batches/{batch}")).await;
    assert_eq!(
        html.matches(r#"<span class="item-state">not started: stopped by the owner</span>"#)
            .count(),
        2,
        "{html}"
    );
    assert!(
        html.contains(r#"<span class="item-state">stopped after change</span>"#),
        "{html}"
    );
    assert!(!html.contains("Stop batch"), "{html}");
    assert!(!html.contains(" data-refresh"), "every item ended: {html}");
    // Not a click batch.
    let (s, _, _) = d
        .form(
            "/batches/no-such-batch/stop",
            &format!("csrf={}", d.csrf),
            d.same_origin(),
        )
        .await;
    assert_eq!(s, 404);
}

/// Owner decision 47, racing the dispatch's claim: Stop batch arrives
/// while the first item is *claimed* (its pre-start checks paused at the
/// installed-version read). The claimed item is stopped as a run, not also
/// cancelled: the state machine meets the Stop before anything changes the
/// host and ends it *stopped*, its lock released, Pi never started and no
/// backup taken; the other item, not yet claimed, is cancelled and never
/// dispatched.
#[tokio::test]
async fn stop_batch_racing_a_claim_stops_the_claimed_item() {
    let pi = Pi::new(
        json!({ "demo-agent": [[report("rep", "demo-agent", "updated", "must not run")]] }),
    );
    let d = desk(&pi, true).await;
    let (reached_tx, reached) = tokio::sync::oneshot::channel();
    let (go, go_rx) = tokio::sync::oneshot::channel();
    *d.hosts.gate.lock().unwrap() = Some((reached_tx, go_rx));
    d.start().await.unwrap();
    let batch = d.click(&["demo-agent", "demo-tool"]).await;
    tokio::time::timeout(Duration::from_secs(60), reached)
        .await
        .expect("the pre-start checks reach the installed read")
        .unwrap();
    assert_eq!(
        d.run_of(&batch, "demo-agent").unwrap().state,
        ud_store::RUN_CLAIMED
    );
    assert!(d.run_of(&batch, "demo-tool").is_none());
    let (s, _, body) = d
        .form(
            &format!("/batches/{batch}/stop"),
            &format!("csrf={}", d.csrf),
            d.same_origin(),
        )
        .await;
    assert_eq!(s, 303, "{body}");
    let r = d.run_of(&batch, "demo-agent").unwrap();
    assert_eq!(
        (r.state.as_str(), r.stop_requested_at.is_some()),
        (ud_store::RUN_CLAIMED, true),
        "stopped as a run, not cancelled"
    );
    let (_, html) = d.page(&format!("/batches/{batch}")).await;
    assert!(
        html.contains(r#"<span class="item-state">stopping</span>"#),
        "{html}"
    );
    let tool = d.run_of(&batch, "demo-tool").unwrap();
    assert_eq!(tool.outcome.as_deref(), Some(ud_store::STOPPED_NOT_STARTED));
    go.send(()).unwrap();
    let r = d.ended(&batch, "demo-agent").await;
    assert_eq!(r.outcome.as_deref(), Some(run::STOPPED), "{r:?}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(pi.starts(), 0);
    assert!(
        !d.verbs().iter().any(|v| v.starts_with("backup")),
        "{:?}",
        d.verbs()
    );
    assert!(
        d.store.active_holds().unwrap().is_empty(),
        "the lock released"
    );
    assert_eq!(
        d.run_of(&batch, "demo-tool").unwrap().outcome.as_deref(),
        Some(ud_store::STOPPED_NOT_STARTED)
    );
}

/// Owner decision 46 (designer's call, coordinator): a desk that stopped
/// while an item was *claimed* (its read-only pre-start checks under way,
/// nothing in the ledger) resumes it at the next start: the run, still
/// claimed under its own id, is taken up again through the pre-start
/// checks and runs to *updated*. A desk that stopped after a command that
/// changes the host was admitted does not resume that item: it needs the
/// owner's decision, and Pi is not started for it.
#[tokio::test]
async fn a_restart_resumes_an_item_caught_claimed_but_not_one_that_ran() {
    let pi = Pi::new(json!({ "i1": [[
        root("plan", "i1", "apt-plan", &["demo-agent"]),
        json!({ "tool": "ud_root", "id": "up", "args": {
            "item": "i1", "verb": "apt-upgrade", "args": ["demo-agent"],
            "effects": [{ "package": "demo-agent", "installed": "1.2.0", "candidate": "1.3.0" }],
        } }),
        report("rep", "i1", "updated", "upgraded demo-agent to 1.3.0"),
    ]] }));
    let (dir, store) = clickable_store();
    store
        .insert_click_snapshot(&ClickSnapshot {
            batch_id: "pb-1".into(),
            click_id: "click-pb-1".into(),
            created_at: t(10),
            items: vec![item_of(&store, "demo-agent", "i1")],
        })
        .unwrap();
    // The desk stopped during the item's pre-start checks.
    assert_eq!(
        store
            .claim_run("pb-1", "i1", RUN, &[], &TestClock::new(t(12)))
            .unwrap(),
        RunClaim::Claimed
    );
    let d = desk_on(dir, store, &pi, true).await;
    d.start().await.unwrap();
    let r = d.ended("pb-1", "i1").await;
    assert_eq!(r.outcome.as_deref(), Some(run::UPDATED), "{r:?}");
    assert_eq!(r.run_id, RUN, "resumed under its own run id");
    // PLAN Task 33 Batch 1: by the desk's own driver, no Pi.
    assert_eq!(pi.starts(), 0);
    assert!(
        d.verbs().iter().any(|v| v.starts_with("apt-upgrade")),
        "{:?}",
        d.verbs()
    );
    let (_, html) = d.page("/batches/pb-1").await;
    assert!(
        html.contains(r#"<span class="item-state">updated</span>"#),
        "{html}"
    );

    // A command that changes the host was admitted: needs decision.
    let pi = Pi::new(json!({ "i1": [[report("rep", "i1", "updated", "must not run")]] }));
    let (dir, store) = clickable_store();
    let agent = item_of(&store, "demo-agent", "i1");
    store
        .insert_click_snapshot(&ClickSnapshot {
            batch_id: "pb-1".into(),
            click_id: "click-pb-1".into(),
            created_at: t(10),
            items: vec![agent.clone()],
        })
        .unwrap();
    let clock = TestClock::new(t(12));
    store.claim_run("pb-1", "i1", RUN, &[], &clock).unwrap();
    assert!(matches!(
        store
            .start_run(RUN, chrono::Duration::hours(1), &clock)
            .unwrap(),
        RunStart::Started { .. }
    ));
    admit_host(&store, &agent, &clock);
    let d = desk_on(dir, store, &pi, true).await;
    d.start().await.unwrap();
    assert_eq!(d.run_of("pb-1", "i1").unwrap().state, "uncertain");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!d.store.run_resumes(RUN).unwrap());
    assert!(d.store.pending_click_batches().unwrap().is_empty());
    assert_eq!(pi.starts(), 0);
    let (_, html) = d.page("/batches/pb-1").await;
    assert!(
        html.contains(r#"<span class="item-state">needs decision</span>"#),
        "{html}"
    );
}

/// No host can be reached: the pinned transport is refused.
struct Unreachable;

impl RunHosts for Unreachable {
    fn pinned(&self, _card: &HostSpec, _item: &ClickItem) -> Result<Arc<dyn Transport>, String> {
        Err("no route to the host".into())
    }

    fn reads(
        &self,
        _transport: Arc<dyn Transport>,
        _card: &HostSpec,
        _item: &ClickItem,
        _sections: &MachineSections,
    ) -> Arc<dyn ItemReads> {
        unreachable!("nothing is read without a transport")
    }
}

/// Review P218-C3: an item a restart caught *claimed* (owner decision 46)
/// that ends *not started* when it is taken up again (here its host
/// cannot be reached as the click saw it) ends under its own run id, and
/// the batch's entry names that run, not an id no run has.
#[tokio::test]
async fn a_resumed_item_ended_not_started_keeps_its_run_id() {
    let (_dir, store) = clickable_store();
    store
        .insert_click_snapshot(&ClickSnapshot {
            batch_id: "pb-1".into(),
            click_id: "click-pb-1".into(),
            created_at: t(10),
            items: vec![item_of(&store, "demo-agent", "i1")],
        })
        .unwrap();
    assert_eq!(
        store
            .claim_run("pb-1", "i1", RUN, &[], &TestClock::new(t(12)))
            .unwrap(),
        RunClaim::Claimed
    );
    store.recover_interrupted_runs(t(13)).unwrap();
    assert!(store.run_resumes(RUN).unwrap());
    let clock = Arc::new(TestClock::new(t(14)));
    let signer = GateSigner {
        store: &store,
        clock: clock.clone(),
    };
    let env = FixedEnv::standard(None);
    let deps = ud_exec::dispatch::DispatchDeps {
        store: &store,
        hosts: &Unreachable,
        env: &env,
        clock: &*clock,
        redactor: Arc::new(Redactor::new(clock.clone())),
        signer: &signer,
        probe: &ProbeKey,
        timing: Timing::product(),
    };
    let out = ud_exec::dispatch::run_click_batch(&deps, "pb-1", &mut ScriptedDriver::default())
        .await
        .unwrap();
    let [(item, BatchEntry::NotStarted { run_id, .. })] = out.as_slice() else {
        panic!("{out:?}")
    };
    assert_eq!((item.as_str(), run_id.as_str()), ("i1", RUN));
    let r = store.item_run("pb-1", "i1").unwrap().unwrap();
    assert_eq!(
        (r.run_id.as_str(), r.state.as_str(), r.outcome.as_deref()),
        (RUN, "ended", Some(ud_exec::prestart::NOT_STARTED))
    );
}

/// A host the dispatch must never reach: nothing is pinned or read.
struct NeverReached;

impl RunHosts for NeverReached {
    fn pinned(&self, _card: &HostSpec, item: &ClickItem) -> Result<Arc<dyn Transport>, String> {
        panic!("{} reached its host", item.item_id)
    }

    fn reads(
        &self,
        _transport: Arc<dyn Transport>,
        _card: &HostSpec,
        item: &ClickItem,
        _sections: &MachineSections,
    ) -> Arc<dyn ItemReads> {
        panic!("{} read its host", item.item_id)
    }
}

/// Audit gap (Task 28c Part D, batch 2), `dispatch::item_setup`'s one
/// reason a stored click can reach: the owner removed the host from the
/// catalog after the click (its records first, as the host route asks,
/// then the host). The item ends *not started* with that reason, under a
/// run of its own; its host is never reached, no lock is taken and nothing
/// is admitted. (Each other reason names state the store's checks at the
/// click, its foreign keys and its immutability triggers rule out; see
/// PLAN Task 28c Part D, batch 2.)
#[tokio::test]
async fn an_item_whose_host_left_the_catalog_does_not_start() {
    use ud_core::catalog::Catalog;
    use ud_core::templates::ProbeRegistry;
    let (_dir, store) = clickable_store();
    store
        .insert_click_snapshot(&ClickSnapshot {
            batch_id: "pb-1".into(),
            click_id: "click-pb-1".into(),
            created_at: t(10),
            items: vec![item_of(&store, "demo-agent", "i1")],
        })
        .unwrap();
    let (rev, cat) = store.current_catalog().unwrap().unwrap();
    let mut src = cat.to_sources();
    let on_host: Vec<bool> = cat
        .records()
        .iter()
        .map(|r| r.host == "demo-remote")
        .collect();
    let mut kept = on_host.iter();
    src.records.retain(|_| !kept.next().unwrap());
    let mut hosts: toml::Table = toml::from_str(&src.hosts).unwrap();
    hosts["host"]
        .as_array_mut()
        .unwrap()
        .retain(|h| h["id"].as_str() != Some("demo-remote"));
    src.hosts = toml::to_string(&hosts).unwrap();
    let cat = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    assert!(cat.host("demo-remote").is_none());
    store.save_catalog(&cat, Actor::Owner, rev).unwrap();

    let clock = Arc::new(TestClock::new(t(14)));
    let signer = GateSigner {
        store: &store,
        clock: clock.clone(),
    };
    let env = FixedEnv::standard(None);
    let deps = ud_exec::dispatch::DispatchDeps {
        store: &store,
        hosts: &NeverReached,
        env: &env,
        clock: &*clock,
        redactor: Arc::new(Redactor::new(clock.clone())),
        signer: &signer,
        probe: &ProbeKey,
        timing: Timing::product(),
    };
    let out = ud_exec::dispatch::run_click_batch(&deps, "pb-1", &mut ScriptedDriver::default())
        .await
        .unwrap();
    let [
        (
            item,
            BatchEntry::NotStarted {
                run_id,
                outcome,
                detail,
            },
        ),
    ] = out.as_slice()
    else {
        panic!("{out:?}")
    };
    assert_eq!(
        (item.as_str(), outcome.as_str(), detail.as_str()),
        (
            "i1",
            ud_exec::prestart::NOT_STARTED,
            "not started: the host is no longer in the catalog"
        )
    );
    let r = store.item_run("pb-1", "i1").unwrap().unwrap();
    assert_eq!(
        (r.run_id.as_str(), r.state.as_str(), r.outcome.as_deref()),
        (
            run_id.as_str(),
            "ended",
            Some(ud_exec::prestart::NOT_STARTED)
        )
    );
    assert!(store.active_holds().unwrap().is_empty());
    assert!(store.run_commands(run_id).unwrap().is_empty());
    assert!(store.pending_click_batches().unwrap().is_empty());
}

// ---------------------------------------------------------------------------
// PLAN Task 28 Part B2b: a user-level item through `serve`'s wiring.

/// A user-level install on the fake host, `<tmp>/root/app` (its version
/// in `VERSION`), the account's runtime directory beside it.
struct UserInstall {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    app: PathBuf,
    runtime: PathBuf,
}

fn user_install() -> UserInstall {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = |p: &std::path::Path, m: u32| {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
    };
    let tmp = tempfile::tempdir().unwrap();
    mode(tmp.path(), 0o700);
    let root = tmp.path().join("root");
    let app = root.join("app");
    let runtime = tmp.path().join("runtime");
    std::fs::create_dir_all(app.join("bin")).unwrap();
    std::fs::create_dir_all(&runtime).unwrap();
    mode(&root, 0o755);
    mode(&app, 0o755);
    mode(&app.join("bin"), 0o755);
    mode(&runtime, 0o700);
    std::fs::write(app.join("VERSION"), "1.2.0").unwrap();
    std::fs::write(app.join("bin/tool"), "v1").unwrap();
    mode(&app.join("bin/tool"), 0o755);
    UserInstall {
        _tmp: tmp,
        root,
        app,
        runtime,
    }
}

/// [`clickable_store`] with the version-2 card `demo-app` on
/// `demo-remote`: a `self_update` item in `install_root`, with a user unit
/// stopped for its backup, accepted by a re-check whose host facts give the
/// install root to the dedicated account (uid 1000), so the checker's rule
/// makes it a user-level item of that account and its row offers Update.
fn user_level_store(install_root: &str) -> (tempfile::TempDir, Store) {
    use ud_core::catalog::Catalog;
    use ud_core::checker::{AccountFact, HostFacts, PathFact, PathKind};
    use ud_core::templates::ProbeRegistry;
    let (dir, store) = clickable_store();
    let (rev, cat) = store.current_catalog().unwrap().unwrap();
    let mut src = cat.to_sources();
    let sections: serde_json::Map<String, Value> = serde_json::from_value(json!({
        "installed": { "template": "dpkg_version", "package": "demo-app" },
        "upstream": { "adapter": "apt_candidate", "package": "demo-app", "scheme": "debian", "channel": "stable" },
        "update": { "kind": "self_update", "install_root": install_root },
        "health": { "unit": { "name": "demo-user.service" } },
        "backup": { "stop_unit": true },
    }))
    .unwrap();
    src.records.push(
        ud_core::checker::assistant_card(
            "demo-app",
            "demo-app",
            "demo-remote",
            &sections,
            None,
            &[],
            t(0),
        )
        .unwrap(),
    );
    let cat = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    store.save_catalog(&cat, Actor::Owner, rev).unwrap();
    let scope_rev = store.scope().unwrap().rev;
    store
        .save_scope(
            &ud_store::ScopeSet::draft_from(&cat),
            Actor::Owner,
            scope_rev,
        )
        .unwrap();
    store_common::card_run_with(
        &store,
        "demo-app",
        Some(1),
        read("1.2.0"),
        fetched("1.3.0"),
        &store_common::accepted_result(false),
        Some(HostFacts {
            acquired: true,
            transport_account: Some("update-desk".into()),
            accounts: Some(vec![AccountFact {
                name: "update-desk".into(),
                uid: 1000,
            }]),
            paths: Some(vec![PathFact {
                path: install_root.into(),
                kind: PathKind::Dir,
                uid: Some(1000),
                mode: Some(0o755),
                target: None,
            }]),
            ..HostFacts::default()
        }),
        t(5),
    );
    store
        .record_host_machine("demo-remote", None, Some(&"0".repeat(64)), t(5))
        .unwrap();
    (dir, store)
}

/// The desk on [`user_level_store`], the account helper's release read at
/// start when `helper`, the fake host's streamed calls answered by the
/// helper's own code on `u`, its installed helper's SHA-256 `installed`
/// (`None`: not installed), and Pi's update the account command
/// `demo-update`, which writes version 1.3.0 into the install.
async fn user_desk(u: &UserInstall, pi: &Pi, helper: bool, installed: Option<String>) -> Desk {
    let (dir, store) = user_level_store(u.app.to_str().unwrap());
    let d = desk_with(
        dir,
        store,
        pi,
        Opts {
            pi_updates: true,
            assistant: true,
            key: true,
            helper,
        },
    )
    .await;
    *d.hosts.user.lock().unwrap() = Some(UserHost {
        runtime: u.runtime.clone(),
        app: u.app.clone(),
        asked: Arc::new(Mutex::new(Vec::new())),
    });
    let app = u.app.clone();
    let mut m = d.model.lock().unwrap();
    m.helper_sha = installed;
    m.on_host = Box::new(move |m, cmd| {
        if cmd == "demo-update" {
            std::fs::write(app.join("VERSION"), "1.3.0").unwrap();
            m.installed = read_version(&app);
        }
        (0, "done\n".into())
    });
    drop(m);
    d
}

fn asked(d: &Desk) -> Vec<String> {
    d.hosts
        .user
        .lock()
        .unwrap()
        .as_ref()
        .map(|u| u.asked.lock().unwrap().clone())
        .unwrap_or_default()
}

/// PLAN Task 33 Batch 1 (DESIGN 15.5, A2's shape): a user-level
/// `self_update` row offers no Update control, saying why, and a click on
/// it is refused, nothing written.
#[tokio::test]
async fn a_user_level_row_is_not_available_yet() {
    let u = user_install();
    let pi = Pi::new(json!({}));
    let d = user_desk(&u, &pi, true, Some(helper_sha())).await;
    d.start().await.unwrap();
    let (s, html) = d.page("/").await;
    assert_eq!(s, 200);
    assert!(html.contains("Not available"), "{html}");
    assert!(d.store.pending_click_batches().unwrap().is_empty());
    assert_eq!(pi.starts(), 0);
}

/// The owner's click on a user-level item with `--pi-updates` and the
/// desk's trusted account helper release (PLAN Task 28 Part B2b): the
/// dispatch gives the run the store's trusted release; the installed
/// helper is checked as the account, the user unit stopped, the install
/// streamed through the pinned transport into the desk's state and the
/// unit started again; Pi's account command updates it; the desk verifies
/// the version and the unit as the account, and the item ends *updated*.
/// Nothing is left beside the install, and no wrapper verb ran.
#[tokio::test]
#[ignore = "PLAN Task 33 Batch 1: self_update is not a Stage 1 method (DESIGN 15.2.3, 15.5), so the click is refused; Batch 5 ports the account helper path to the desk driver"]
async fn click_on_a_user_level_item_runs_it_through_the_account_helper() {
    let u = user_install();
    let pi = Pi::new(json!({ "demo-app": [[
        host_run("u1", "demo-app", "demo-update"),
        report("rep", "demo-app", "updated", "updated demo-app to 1.3.0"),
    ]] }));
    let d = user_desk(&u, &pi, true, Some(helper_sha())).await;
    assert_eq!(
        d.hosts.account_helper().map(|h| h.sha256.clone()),
        Some(helper_sha()),
        "the hosts hold the store's trusted release"
    );
    d.start().await.unwrap();
    let batch = d.click(&["demo-app"]).await;
    let run = d.ended(&batch, "demo-app").await;
    assert_eq!(run.outcome.as_deref(), Some(run::UPDATED), "{run:?}");
    assert_eq!(
        d.hosts.pins.lock().unwrap().clone(),
        vec![Some(CLICK_FP.to_owned())]
    );
    // The exec probe (review P223-C1), then one helper request, the
    // backup, kept on the desk as the covered set.
    assert_eq!(asked(&d), vec!["probe", "backup"]);
    let steps = d.steps(&run.run_id);
    let begun = steps
        .iter()
        .find(|(k, v)| k == "backup" && v["phase"] == "begun")
        .map(|(_, v)| v.clone())
        .unwrap();
    assert_eq!(begun["kept_on_desk"], true, "{begun}");
    let covered = steps
        .iter()
        .rfind(|(k, _)| k == "covered")
        .unwrap()
        .1
        .clone();
    assert_eq!(covered["paths"][0]["path"], json!(u.app.to_str().unwrap()));
    let (base, _) = d.store.user_backups().unwrap();
    let key = d
        .store
        .click_snapshot(&batch)
        .unwrap()
        .unwrap()
        .items
        .into_iter()
        .find(|i| i.item_id == "demo-app")
        .unwrap()
        .item_key;
    let kept = ud_xfer::desk::RunDir::open(std::os::fd::AsFd::as_fd(&base), &key, &run.run_id)
        .unwrap()
        .expect("the backup is on the desk");
    let (m, sha) = kept.read_manifest().unwrap().unwrap();
    assert_eq!(covered["manifest_sha256"], json!(sha));
    assert_eq!(m.account, "update-desk");
    // The unit as the account: the check came first, then stop, start,
    // and the verification's read.
    assert_eq!(
        d.model.lock().unwrap().user_systemctl.clone(),
        vec![
            "stop -- demo-user.service",
            "start -- demo-user.service",
            "show --property=ActiveState,SubState -- demo-user.service",
        ]
    );
    assert_eq!(d.model.lock().unwrap().host_commands, vec!["demo-update"]);
    // PLAN Task 28 Part B2d: the only wrapper verb is the root read
    // confirming the backup, signed under the application's run gate. The
    // card's `dpkg_version` reader runs a program as the account, so (the
    // second slice) its version is not read as root, and the result says
    // it rests on the account's own evidence.
    let app = u.app.to_str().unwrap();
    assert_eq!(d.verbs(), vec![format!("path-read {app}")]);
    let detail = run.detail.clone().unwrap_or_default();
    assert!(
        detail.contains(run::ACCOUNT_EVIDENCE_LABEL) && detail.contains("dpkg_version"),
        "{detail}"
    );
    assert_eq!(read_version(&u.app).as_deref(), Some("1.3.0"));
    let beside: Vec<String> = std::fs::read_dir(&u.root)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n != "app")
        .collect();
    assert!(beside.is_empty(), "{beside:?}");
    let (_, html) = d.page(&format!("/batches/{batch}")).await;
    assert!(
        html.contains(r#"<span class="item-state">updated</span>"#),
        "{html}"
    );
}

/// Without the desk's trusted account helper release, or with another
/// helper installed on the host (not installed, or another SHA-256), a
/// clicked user-level item ends *not started* with the reason: nothing is
/// streamed, the user unit is never touched, Pi is never started, and the
/// install is as it was.
#[tokio::test]
#[ignore = "PLAN Task 33 Batch 1: self_update is not a Stage 1 method (DESIGN 15.2.3, 15.5), so the click is refused; Batch 5 ports the account helper path to the desk driver"]
async fn a_user_level_item_without_the_trusted_or_installed_helper_does_not_start() {
    for (helper, installed, why) in [
        (
            false,
            Some(helper_sha()),
            "the desk has no trusted release of the account helper",
        ),
        (true, None, "is not installed safely"),
        (true, Some("ab".repeat(32)), "is not the desk's release"),
    ] {
        let u = user_install();
        let pi = Pi::new(json!({ "demo-app": [[
            host_run("u1", "demo-app", "demo-update"),
            report("rep", "demo-app", "updated", "updated"),
        ]] }));
        let d = user_desk(&u, &pi, helper, installed.clone()).await;
        d.start().await.unwrap();
        let batch = d.click(&["demo-app"]).await;
        let run = d.ended(&batch, "demo-app").await;
        let case = format!("{helper} {installed:?}");
        assert_eq!(
            run.outcome.as_deref(),
            Some(run::BACKUP_FAILED),
            "{case}: {run:?}"
        );
        let detail = run.detail.clone().unwrap_or_default();
        assert!(detail.starts_with("not started"), "{case}: {detail}");
        assert!(detail.contains(why), "{case}: {detail}");
        assert!(asked(&d).is_empty(), "{case}: {:?}", asked(&d));
        assert!(
            d.model.lock().unwrap().user_systemctl.is_empty(),
            "{case}: the unit was touched"
        );
        assert!(d.model.lock().unwrap().host_commands.is_empty(), "{case}");
        assert_eq!(pi.starts(), 0, "{case}");
        assert_eq!(read_version(&u.app).as_deref(), Some("1.2.0"), "{case}");
        let (_, html) = d.page(&format!("/batches/{batch}")).await;
        assert!(html.contains("not started"), "{case}: {html}");
    }
}

// ---------------------------------------------------------------------------
// Reviews P228-C1, P229: a quarantine is lifted only once every signed
// `go` of the run is shown terminal on the host, or closed by a sealed
// `cancel`; a kept `act` is claimed and inert, since nothing sends its `go`.

/// How the interceptor in the dedicated account's login treats the
/// messages of Pi's `apt-refresh` request.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kept {
    /// The `act` is kept, not passed on (no answer); `status` passes;
    /// every `cancel` is withheld (an unverifiable answer).
    ActAndCancels,
    /// The `act` passes (its *claimed* answer too); the `go` is kept (no
    /// answer); `status` passes; every `cancel` is withheld.
    GoAndCancels,
    /// As `GoAndCancels`, but the owner's release's `cancel` passes.
    GoAndFollowersCancel,
    /// The `go` runs (and keeps running) but its answer is dropped; the
    /// follower's `status` and `cancel` are withheld.
    RunningStatus,
    /// The `go` runs to its end but its answer is dropped; the follower's
    /// `status` and `cancel` are withheld.
    EndedStatus,
}

#[derive(Default)]
struct Interceptor {
    /// The request id of Pi's `apt-refresh`, and its kept frame (the `act`
    /// or the `go`).
    id: Option<String>,
    frame: Option<Vec<u8>>,
    /// Everything passes from now on (the owner's release, and the later
    /// submission of a kept frame).
    open: bool,
    /// Only the release's `cancel` passes (`GoAndFollowersCancel`).
    release: bool,
}

/// A quarantined item whose follower lost Pi's `apt-refresh` request as
/// `how` says, with the deps the owner's release runs with. With
/// `backup`, a copy of the state directory's database is taken there
/// first, before anything is signed (review P229-C2).
async fn withheld_run(
    how: Kept,
    backup: Option<&std::path::Path>,
) -> (
    tempfile::TempDir,
    Arc<Store>,
    Arc<TestClock>,
    Shared,
    Arc<Mutex<Interceptor>>,
) {
    let (dir, store) = clickable_store();
    store
        .insert_click_snapshot(&ClickSnapshot {
            batch_id: "pb-1".into(),
            click_id: "click-pb-1".into(),
            created_at: t(10),
            items: vec![item_of(&store, "demo-agent", "i1")],
        })
        .unwrap();
    let store = match backup {
        None => store,
        Some(to) => {
            drop(store);
            copy_db(dir.path(), to);
            settled(|| Store::open(dir.path()))
        }
    };
    let store = Arc::new(store);
    let clock = Arc::new(TestClock::new(t(14)));
    let m = model(clock.clone());
    let ic: Arc<Mutex<Interceptor>> = Arc::default();
    {
        let mut x = m.lock().unwrap();
        x.hang_keeps_clock = true;
        if how == Kept::RunningStatus {
            x.hang_verbs.insert("apt-refresh".into());
        }
        let i = ic.clone();
        x.intercept = Some(Box::new(move |_, msg, input| {
            let mut i = i.lock().unwrap();
            if i.open {
                return None;
            }
            let refresh = msg.act.as_ref().is_some_and(|a| a.verb == "apt-refresh");
            if refresh {
                i.id = Some(msg.request_id.clone());
                if how == Kept::ActAndCancels {
                    i.frame = Some(input.to_vec());
                    return Some((0, String::new()));
                }
                return None;
            }
            if i.id.as_deref() != Some(msg.request_id.as_str()) {
                return None;
            }
            let withheld = Some((0, "not an answer\n".to_owned()));
            match (how, msg.kind) {
                (Kept::GoAndCancels | Kept::GoAndFollowersCancel, Kind::Go) => {
                    i.frame = Some(input.to_vec());
                    Some((0, String::new()))
                }
                (Kept::GoAndFollowersCancel, Kind::Cancel) if i.release => None,
                (_, Kind::Cancel) => withheld,
                (Kept::RunningStatus | Kept::EndedStatus, Kind::Status) => withheld,
                _ => None,
            }
        }));
        let i = ic.clone();
        // The `go` that runs: its answer dropped on the way back.
        x.forge = Some(Box::new(move |_, msg, _| {
            let i = i.lock().unwrap();
            let ours = i.id.as_deref() == Some(msg.request_id.as_str());
            (ours
                && msg.kind == Kind::Go
                && !i.open
                && matches!(how, Kept::RunningStatus | Kept::EndedStatus))
            .then(|| (0, String::new()))
        }));
    }
    let hosts = FakeHosts {
        model: m.clone(),
        pins: Mutex::new(Vec::new()),
        gate: Arc::new(Mutex::new(None)),
        helper: std::sync::OnceLock::new(),
        user: Mutex::new(None),
        fallback: Mutex::new(None),
    };
    let signer = GateSigner {
        store: &store,
        clock: clock.clone(),
    };
    let env = FixedEnv::standard(None);
    let deps = ud_exec::dispatch::DispatchDeps {
        store: &store,
        hosts: &hosts,
        env: &env,
        clock: &*clock,
        redactor: Arc::new(Redactor::new(clock.clone())),
        signer: &signer,
        probe: &ProbeKey,
        timing: fast_timing(),
    };
    let mut driver = ScriptedDriver {
        update: vec![Call::root("p0", Verb::AptRefresh, None)],
        ..ScriptedDriver::default()
    };
    let out = ud_exec::dispatch::run_click_batch(&deps, "pb-1", &mut driver)
        .await
        .unwrap();
    let r = store.item_run("pb-1", "i1").unwrap().unwrap();
    assert_eq!(r.state, "uncertain", "{how:?}: {out:?}");
    drop(deps);
    (dir, store, clock, m, ic)
}

/// The state directory's database files, copied from `state` to `to`
/// (or back), the store closed: a file-copy backup and its restore.
fn copy_db(state: &std::path::Path, to: &std::path::Path) {
    for suffix in ["", "-wal", "-shm"] {
        let name = format!("desk.db{suffix}");
        let _ = std::fs::remove_file(to.join(&name));
        if state.join(&name).exists() {
            std::fs::copy(state.join(&name), to.join(&name)).unwrap();
        }
    }
}

fn fast_timing() -> Timing {
    Timing {
        poll: Duration::from_millis(1),
        call_timeout: Duration::from_secs(5),
        settle_polls: 3,
        unreachable_grace: Duration::from_secs(300),
        verify_poll: Duration::from_millis(1),
        verify_rounds: 2,
    }
}

/// The owner's release as the lift route runs it: the hold's outstanding
/// requests asked and closed through the pinned transport, then the
/// store's lift with its checks.
async fn release(
    store: &Store,
    clock: &Arc<TestClock>,
    m: &Shared,
    hold: (i64, i64),
) -> (
    Vec<ud_exec::dispatch::RequestCheck>,
    Result<(), ud_store::LiftError>,
) {
    let hosts = FakeHosts {
        model: m.clone(),
        pins: Mutex::new(Vec::new()),
        gate: Arc::new(Mutex::new(None)),
        helper: std::sync::OnceLock::new(),
        user: Mutex::new(None),
        fallback: Mutex::new(None),
    };
    let signer = GateSigner {
        store,
        clock: clock.clone(),
    };
    let env = FixedEnv::standard(None);
    let deps = ud_exec::dispatch::DispatchDeps {
        store,
        hosts: &hosts,
        env: &env,
        clock: &**clock,
        redactor: Arc::new(Redactor::new(clock.clone())),
        signer: &signer,
        probe: &ProbeKey,
        timing: fast_timing(),
    };
    let checks = ud_exec::dispatch::close_hold_requests(&deps, hold.0)
        .await
        .unwrap();
    let lifted = store.lift_quarantine(hold.0, hold.1, clock.now_utc());
    (checks, lifted)
}

fn quarantined_hold(store: &Store) -> (i64, i64) {
    let h = store
        .active_holds()
        .unwrap()
        .into_iter()
        .find(|h| h.resource == "demo-remote/machine" && h.state == "quarantined")
        .unwrap();
    (h.hold_id, h.quarantine_gen.unwrap())
}

/// Sends `frame` to the fake host's wrapper, as the interceptor submits a
/// kept `act`; the wrapper's answer.
async fn submit(m: &Shared, frame: &[u8]) -> String {
    let login = HostSpec::ssh(
        "demo-remote",
        "demo-remote",
        "update-desk",
        "demo-remote.example",
        Some(22),
        None,
    )
    .unwrap();
    fake_host(m.clone())
        .run_with_input(
            &login,
            &ud_adapters::root::sudo_argv(),
            &FixedEnv::standard(None),
            frame,
            1 << 20,
            Duration::from_secs(5),
        )
        .await
        .unwrap()
        .stdout
}

/// Review P228-C1, Astra's route, under two invocations (review P229):
/// the interceptor keeps Pi's signed `act`, passes the follower's `status`
/// (*unknown*) and withholds its `cancel`; the item is uncertain and
/// quarantined, and no request file exists. No `go` was ever signed, so
/// nothing of the run is outstanding: the lift goes on, and the kept
/// `act` submitted afterwards is only *claimed*, inert: the desk never
/// sends its `go`, and nothing runs.
#[tokio::test]
async fn a_withheld_act_is_claimed_and_inert_after_the_quarantine_is_lifted() {
    let (_dir, store, clock, m, ic) = withheld_run(Kept::ActAndCancels, None).await;
    let frame = ic.lock().unwrap().frame.clone().expect("the act was kept");
    let id = ic.lock().unwrap().id.clone().unwrap();
    assert!(
        !m.lock().unwrap().claims.contains_key(&id),
        "nothing claimed it"
    );
    assert!(
        store
            .outstanding_requests(&store.item_run("pb-1", "i1").unwrap().unwrap().run_id)
            .unwrap()
            .is_empty()
    );
    let hold = quarantined_hold(&store);
    let (checks, lifted) = release(&store, &clock, &m, hold).await;
    assert!(checks.is_empty(), "{checks:?}");
    lifted.unwrap();
    ic.lock().unwrap().open = true;
    let answer = submit(&m, &frame).await;
    assert!(answer.contains("\"claimed\""), "{answer}");
    let model = m.lock().unwrap();
    assert!(model.claims.contains_key(&id));
    assert!(
        !model.verbs.iter().any(|v| v.starts_with("apt-refresh")),
        "{:?}",
        model.verbs
    );
}

/// Review P229, P228's route with the `go` withheld instead, and C1: the
/// `act` is claimed, the `go` kept, the follower's `cancel` withheld. The
/// `go` is outstanding: the store alone refuses the lift, and so does the
/// release while the host gives no sealed answer to its `cancel`, at any
/// time after, however far past every expiry and the unit's bound (no
/// expiry fallback). Once the release's `cancel` passes, its sealed
/// *cancelled before start* closes the id, the lift goes on, and the kept
/// `go` submitted afterwards answers *cancelled before start*: nothing ran.
#[tokio::test]
async fn a_withheld_go_holds_the_quarantine_until_a_sealed_cancel() {
    for how in [Kept::GoAndCancels, Kept::GoAndFollowersCancel] {
        let (_dir, store, clock, m, ic) = withheld_run(how, None).await;
        let frame = ic.lock().unwrap().frame.clone().expect("the go was kept");
        let id = ic.lock().unwrap().id.clone().unwrap();
        assert!(
            m.lock().unwrap().claims.contains_key(&id),
            "{how:?}: claimed, not started"
        );
        let hold = quarantined_hold(&store);
        assert!(matches!(
            store.lift_quarantine(hold.0, hold.1, clock.now_utc()),
            Err(ud_store::LiftError::OutstandingRequests { .. })
        ));
        if how == Kept::GoAndCancels {
            for later in [
                Duration::from_secs(60 * 60),
                Duration::from_secs(30 * 86_400),
            ] {
                clock.advance(later);
                let (checks, lifted) = release(&store, &clock, &m, hold).await;
                assert_eq!(checks.len(), 1, "{checks:?}");
                assert_eq!(checks[0].command_id, id);
                assert!(checks[0].closed.is_err(), "{checks:?}");
                assert!(
                    matches!(lifted, Err(ud_store::LiftError::OutstandingRequests { .. })),
                    "{lifted:?}"
                );
                assert_eq!(quarantined_hold(&store), hold);
            }
            continue;
        }
        ic.lock().unwrap().release = true;
        let (checks, lifted) = release(&store, &clock, &m, hold).await;
        assert_eq!(checks.len(), 1, "{checks:?}");
        assert_eq!(checks[0].closed, Ok("cancelled_before_start"), "{checks:?}");
        lifted.unwrap();
        assert!(store.active_holds().unwrap().is_empty());
        ic.lock().unwrap().open = true;
        let answer = submit(&m, &frame).await;
        assert!(answer.contains("\"cancelled_before_start\""), "{answer}");
        let model = m.lock().unwrap();
        assert!(
            !model.verbs.iter().any(|v| v.starts_with("apt-refresh")),
            "{:?}",
            model.verbs
        );
        assert_eq!(
            model.requests.get(&id).map(|r| r.0),
            Some(State::CancelledBeforeStart)
        );
    }
}

/// Review P229-C2: a copy of the state taken before anything was signed;
/// the original desk then signs Pi's `act`, which the interceptor keeps;
/// the original stops, and the owner restores the copy and adopts it. The
/// copy holds no record of the request, so nothing is outstanding and the
/// adoption's quarantine lifts. The kept `act`, submitted during the
/// quarantine or after the lift, is only *claimed*: the restored desk
/// never signs its `go`, so nothing runs. (A `go` the original signed and
/// the interceptor kept is the documented limit of DESIGN 14.4 *As built
/// (PLAN Task 28 review P229)*, pending Task 28b.)
#[tokio::test]
async fn a_kept_act_from_before_a_restore_is_claimed_and_inert() {
    for submit_before_lift in [true, false] {
        let copy = tempfile::tempdir().unwrap();
        let (dir, store, clock, m, ic) = withheld_run(Kept::ActAndCancels, Some(copy.path())).await;
        let frame = ic.lock().unwrap().frame.clone().expect("the act was kept");
        let id = ic.lock().unwrap().id.clone().unwrap();
        // The original stops; the copy is restored and adopted.
        drop(store);
        copy_db(copy.path(), dir.path());
        settled(|| Store::open_for_adoption(dir.path()))
            .adopt(true, clock.now_utc())
            .unwrap();
        let store = settled(|| Store::open(dir.path()));
        assert!(
            store.command(&id).unwrap().is_none(),
            "the copy knows nothing of the request"
        );
        let hold = quarantined_hold(&store);
        assert!(store.hold_outstanding(hold.0).unwrap().is_empty());
        ic.lock().unwrap().open = true;
        if submit_before_lift {
            let answer = submit(&m, &frame).await;
            assert!(answer.contains("\"claimed\""), "{answer}");
        }
        store
            .lift_quarantine(hold.0, hold.1, clock.now_utc())
            .unwrap();
        let answer = submit(&m, &frame).await;
        let want = if submit_before_lift {
            "\"reused\""
        } else {
            "\"claimed\""
        };
        assert!(answer.contains(want), "{answer}");
        let model = m.lock().unwrap();
        assert!(model.claims.contains_key(&id), "claimed, never started");
        assert!(
            !model.verbs.iter().any(|v| v.starts_with("apt-refresh")),
            "{:?}",
            model.verbs
        );
    }
}

/// Reviews P228-C1, P229-C1: the release asks before it cancels. A
/// request still running on the host keeps the quarantine (the release
/// never stops it), however long it runs past its deadlines; one that
/// ended is closed by its sealed `status` alone, with nothing cancelled,
/// and the lift goes on: no false negative.
#[tokio::test]
async fn a_release_waits_for_a_running_request_and_takes_an_ended_one() {
    for how in [Kept::RunningStatus, Kept::EndedStatus] {
        let (_dir, store, clock, m, ic) = withheld_run(how, None).await;
        let id = ic.lock().unwrap().id.clone().unwrap();
        let hold = quarantined_hold(&store);
        ic.lock().unwrap().open = true;
        if how == Kept::RunningStatus {
            // Past its message's expiry, `RuntimeMaxSec` and any stop
            // timeout: still running, still held.
            clock.advance(Duration::from_secs(6 * 60 * 60));
        }
        let (checks, lifted) = release(&store, &clock, &m, hold).await;
        assert_eq!(checks.len(), 1, "{checks:?}");
        let state = m.lock().unwrap().requests.get(&id).map(|r| r.0);
        if how == Kept::RunningStatus {
            assert_eq!(
                checks[0].closed,
                Err("the request is running on the host".to_owned())
            );
            assert!(lifted.is_err(), "{lifted:?}");
            assert_eq!(state, Some(State::Running), "not stopped by the release");
        } else {
            assert_eq!(checks[0].closed, Ok("ended"));
            lifted.unwrap();
            assert_eq!(state, Some(State::Ended));
        }
    }
}

/// Review P244-C2: a click whose pre-start read is text that is no version
/// ends *changed since the click*, and neither the stored run nor the
/// batch page (which no-password viewing shows) repeats the value read, or
/// the version the click saw.
#[tokio::test]
async fn p244_c2_a_pre_start_read_that_is_not_a_version_is_never_shown() {
    const MARKER: &str = "zq244-planted-marker";
    let pi = Pi::new(json!({}));
    let d = desk(&pi, true).await;
    d.model.lock().unwrap().forged_read = Some(Some(MARKER.into()));
    d.start().await.unwrap();
    let batch = d.click(&["demo-agent"]).await;
    let run = d.ended(&batch, "demo-agent").await;
    assert_eq!(
        run.outcome.as_deref(),
        Some(ud_exec::prestart::CHANGED_SINCE_CLICK),
        "{run:?}"
    );
    let detail = run.detail.clone().unwrap_or_default();
    assert!(
        !detail.contains(MARKER) && !detail.contains("1.2.0"),
        "{detail}"
    );
    let (_, html) = d.page(&format!("/batches/{batch}")).await;
    assert!(html.contains("changed since the click"), "{html}");
    assert!(!html.contains(MARKER), "{html}");
}

/// A scheduled re-check of `record` an assistant card's run recorded under
/// `checker-10`, before the provenance rule, its installed value
/// `installed` (review P246-C2): as a database from before the upgrade
/// holds it. The run's checker version is set while it is running, which
/// the evidence triggers allow, so the finished run is otherwise genuine.
fn old_assistant_run(store: &Store, dir: &std::path::Path, record: &str, installed: &str) -> i64 {
    use ud_core::checker::{
        Author, CheckInput, CheckResult, InstalledOutcome, InstalledRead, UpstreamRead, Verdict,
    };
    let (_, cat) = store.current_catalog().unwrap().unwrap();
    let r = cat.record(record).unwrap();
    let text = r.to_toml();
    let key = r.machine.as_ref().unwrap().identity(&r.host).key();
    let sha = ud_core::checker::card_sha256(&text);
    let settings = ud_core::enrolment::settings_sha256(cat.host(&r.host).unwrap());
    let id = store
        .claim_card_check(
            &ud_store::Claim {
                host_id: &r.host,
                record_id: record,
                item_key: &key,
                card_sha256: &sha,
                card: &text,
                enrolment_rev: Some(1),
                settings_sha256: &settings,
                origin: ud_store::CardCheckOrigin::Scheduled,
                authored_by: Author::Assistant,
            },
            t(6),
        )
        .unwrap()
        .unwrap();
    rusqlite::Connection::open(dir.join("desk.db"))
        .unwrap()
        .execute(
            "UPDATE card_checks SET checker_version = 'checker-10' WHERE id = ?1",
            [id],
        )
        .unwrap();
    let mut input = CheckInput::new(&text, &r.host, None, Author::Assistant, Vec::new());
    input.checker_version = "checker-10".into();
    input.evidence.installed = Some(InstalledRead {
        source: ud_core::evidence::ReadingSource::Desk,
        target: "reader".into(),
        program: None,
        output: installed.into(),
        outcome: InstalledOutcome::Version {
            version: installed.into(),
        },
    });
    input.evidence.upstream = Some(UpstreamRead {
        source: ud_core::evidence::ReadingSource::Desk,
        adapter: "apt_candidate".into(),
        target: "upstream".into(),
        bodies: Vec::new(),
        outcome: fetched("1.3.0").unwrap(),
    });
    store
        .finish_card_check(
            id,
            &serde_json::to_string(&input).unwrap(),
            &CheckResult {
                checker_version: "checker-10".into(),
                verdict: Verdict::Accepted,
                steps: vec![],
            },
            ud_store::OnPass::Nothing,
            &text,
            t(7),
        )
        .unwrap();
    id
}

/// Review P246-C2: an installed value an assistant card's run recorded
/// under a checker before the provenance rule is shown on no page,
/// Inventory, Monitoring or a historical batch snapshot, and the evidence
/// is kept.
#[tokio::test]
async fn p246_c2_an_old_assistant_value_is_masked_on_every_page() {
    const SECRET: &str = "3f9a0c71d2e4b5a69c";
    let (dir, store) = clickable_store();
    let id = old_assistant_run(&store, dir.path(), "demo-agent", SECRET);
    let run = store.card_check(id).unwrap().unwrap();
    let seq = run
        .installed_obs
        .expect("the re-check recorded an observation");
    assert!(!store.installed_shown(seq).unwrap());
    let mut item = item_of(&store, "demo-agent", "i1");
    item.installed.version = SECRET.into();
    store
        .insert_click_snapshot(&ClickSnapshot {
            batch_id: "pb-1".into(),
            click_id: "click-pb-1".into(),
            created_at: t(10),
            items: vec![item],
        })
        .unwrap();
    // The evidence is kept.
    let hist = store
        .history("demo-agent", ud_core::evidence::Axis::Installed)
        .unwrap();
    assert!(
        hist.iter()
            .any(|o| o.obs.parsed_version.as_deref() == Some(SECRET))
    );
    let pi = Pi::new(json!({}));
    let d = desk_with(
        dir,
        store,
        &pi,
        Opts {
            pi_updates: true,
            assistant: false,
            key: false,
            helper: false,
        },
    )
    .await;
    // Inventory's row, Monitoring's checker answer (review P248-C2) and
    // the batch snapshot say the fixed text.
    for (path, masked) in [("/", true), ("/monitoring", true), ("/batches/pb-1", true)] {
        let (s, html) = d.page(path).await;
        assert_eq!(s, 200, "{path}");
        assert!(!html.contains(SECRET), "{path}: {html}");
        assert_eq!(
            html.contains(ud_core::checker::MASKED_INSTALLED),
            masked,
            "{path}: {html}"
        );
    }
}

/// Review P248-C2: Monitoring's *Not tracked* section shows a reason an
/// assistant card's check saved before the provenance rule masked, by
/// its originating check; the stored row is kept.
#[tokio::test]
async fn p248_c2_an_old_not_tracked_reason_is_masked_on_monitoring() {
    use ud_core::checker::{Author, CheckResult, Verdict};
    const MARKER: &str = "zq248-old-value";
    let (dir, store) = clickable_store();
    let session = store
        .start_discovery(
            "demo-remote",
            None,
            "launch-1",
            ud_store::Budget::default(),
            t(5),
        )
        .unwrap();
    for n in 0..3 {
        let key = format!("k{n}");
        let id = store
            .claim_card_check(
                &ud_store::Claim {
                    host_id: "demo-remote",
                    record_id: "demo-remote-tool",
                    item_key: &key,
                    card_sha256: &"0".repeat(64),
                    card: "",
                    enrolment_rev: None,
                    settings_sha256: &"0".repeat(64),
                    origin: ud_store::CardCheckOrigin::Assistant { session },
                    authored_by: Author::Assistant,
                },
                t(6),
            )
            .unwrap()
            .unwrap();
        rusqlite::Connection::open(dir.path().join("desk.db"))
            .unwrap()
            .execute(
                "UPDATE card_checks SET checker_version = 'checker-9' WHERE id = ?1",
                [id],
            )
            .unwrap();
        store
            .finish_card_check(
                id,
                "{}",
                &CheckResult {
                    checker_version: "checker-9".into(),
                    verdict: Verdict::Failed {
                        step: 5,
                        class: "installed_unparsed".into(),
                        reason: format!("the installed version {MARKER:?} does not parse"),
                    },
                    steps: vec![],
                },
                ud_store::OnPass::Nothing,
                "",
                t(6),
            )
            .unwrap();
    }
    assert_eq!(store.not_tracked(None).unwrap().len(), 1);
    let pi = Pi::new(json!({}));
    let d = desk_with(
        dir,
        store,
        &pi,
        Opts {
            pi_updates: true,
            assistant: false,
            key: false,
            helper: false,
        },
    )
    .await;
    let (s, html) = d.page("/monitoring").await;
    assert_eq!(s, 200);
    assert!(!html.contains(MARKER), "{html}");
    assert!(html.contains(ud_core::checker::MASKED_INSTALLED), "{html}");
}

/// Review P250-C1: whether an installed value may be shown is kept with
/// the observation. A value an assistant card's run recorded under
/// `checker-10` stays masked after five newer scheduled re-checks have
/// removed that run's row; and a checker run's observation with no kept
/// provenance (an orphan from before it was kept) is masked too.
#[tokio::test]
async fn p250_c1_masking_survives_scheduled_retention() {
    use ud_core::checker::Verdict;
    const SECRET: &str = "3f9a0c71d2e4b5a69c";
    let (dir, store) = clickable_store();
    let id = old_assistant_run(&store, dir.path(), "demo-agent", SECRET);
    let seq = store
        .card_check(id)
        .unwrap()
        .unwrap()
        .installed_obs
        .unwrap();
    assert!(!store.installed_shown(seq).unwrap());
    for n in 0..5 {
        store_common::card_run(
            &store,
            "demo-agent",
            Some(1),
            read("1.2.0"),
            fetched("1.3.0"),
            Verdict::Accepted,
            t(8 + n),
        );
    }
    assert!(
        store.card_check(id).unwrap().is_none(),
        "retention removed the run"
    );
    assert!(!store.installed_shown(seq).unwrap());
    // An orphan: a checker run's observation whose provenance was never
    // kept, as one whose run retention removed before this revision.
    let orphan = store
        .card_check(store.latest_card_check("demo-agent").unwrap().unwrap().id)
        .unwrap()
        .unwrap()
        .installed_obs
        .unwrap();
    assert!(store.installed_shown(orphan).unwrap());
    let c = rusqlite::Connection::open(dir.path().join("desk.db")).unwrap();
    c.execute_batch(
        "DROP TRIGGER observation_provenance_no_delete;
         DELETE FROM observation_provenance;",
    )
    .unwrap();
    assert!(!store.installed_shown(orphan).unwrap());
}

/// Review P321-C2 and C3: apt maintenance a stopped desk left, with a
/// request recorded but never sent (no `go`), keeps the machine's lock.
/// At the next start the follower reaches it from what it recorded, though
/// its card was removed and the host has a newer enrolment revision since:
/// a sealed `status` finds it unknown, a sealed `cancel` bars it
/// (*cancelled before start*), and only then is the lock released. With
/// every `cancel` lost, it stays.
#[tokio::test]
async fn left_maintenance_is_followed_from_what_it_recorded() {
    for lose_cancel in [false, true] {
        let pi = Pi::new(json!({}));
        let d = desk(&pi, true).await;
        let key = "demo-remote/machine";
        let now = d.clock.now_utc();
        assert!(d.store.begin_maintenance(key, now).unwrap());
        let (rev, cat) = d.store.current_catalog().unwrap().unwrap();
        let slot = d.store.host_request_key("demo-remote").unwrap().unwrap();
        let e = d.store.host_enrolment("demo-remote").unwrap().unwrap();
        let req = "cc".repeat(16);
        let check = "dd".repeat(16);
        d.store
            .maintenance_request_started(
                &ud_store::NewRequest {
                    request_id: &req,
                    host_id: "demo-remote",
                    record_id: "demo-agent",
                    check_id: &check,
                    enrolment_rev: e.rev,
                    verb: "apt-plan",
                    catalog_rev: rev,
                    connection: &cat.trust_context("demo-remote").unwrap(),
                    key_slot: slot.slot.as_str(),
                },
                now,
            )
            .unwrap();
        assert!(!d.store.end_maintenance(key).unwrap());
        // The card is removed; the host's enrolment moves on.
        let mut src = cat.to_sources();
        src.records.retain(|r| !r.contains("id = \"demo-agent\""));
        let reg = ud_core::templates::ProbeRegistry::builtin();
        let without = ud_core::catalog::Catalog::from_sources(&src, &reg).unwrap();
        d.store
            .save_catalog(&without, ud_store::Actor::Owner, rev)
            .unwrap();
        let mut newer = e.enrolment.clone();
        newer.capability.dpkg_repack = !newer.capability.dpkg_repack;
        d.store.record_host_enrolment(&newer).unwrap();
        assert!(d.store.host_enrolment("demo-remote").unwrap().unwrap().rev > e.rev);
        if lose_cancel {
            d.model.lock().unwrap().forge = Some(Box::new(|_, msg, _| {
                (msg.kind == ud_root_proto::Kind::Cancel).then(|| (255, String::new()))
            }));
        }
        d.start().await.unwrap();
        if lose_cancel {
            tokio::time::sleep(Duration::from_secs(2)).await;
            assert!(
                d.store.lock_holder(key).unwrap().is_some(),
                "the lock stays"
            );
            assert_eq!(d.store.left_maintenance_requests().unwrap().len(), 1);
        } else {
            d.until("the left maintenance released the lock", |d| {
                d.store.lock_holder(key).unwrap().is_none()
            })
            .await;
            assert!(d.store.left_maintenance_requests().unwrap().is_empty());
        }
    }
}

/// PLAN Task 33 Batch 3: the Restore from a row needs the owner's
/// confirmation, and is refused for a row that is not *Not working*, with
/// the reason; nothing is taken.
#[tokio::test]
async fn a_row_restore_needs_the_confirmation_and_a_not_working_row() {
    let pi = Pi::new(json!({}));
    let d = desk(&pi, true).await;
    d.start().await.unwrap();
    let post = |attested: bool| {
        d.client
            .post(format!("{}/api/records/demo-agent/restore", d.base))
            .headers(d.same_origin())
            .header("x-ud-csrf", &d.csrf)
            .header(CONTENT_TYPE, "application/json")
            .body(
                json!({
                    "attested": attested,
                    "offer": {
                        "run_id": "0123456789abcdef0123456789abcdef",
                        "host_id": "demo-remote",
                        "item_key": "item1-sha256:00",
                        "manifest_sha256": "aa",
                    },
                })
                .to_string(),
            )
            .send()
    };
    let r = post(false).await.unwrap();
    assert_eq!(r.status(), 422);
    assert!(r.text().await.unwrap().contains("Confirm"));
    let r = post(true).await.unwrap();
    assert_eq!(r.status(), 422);
    let text = r.text().await.unwrap();
    assert!(text.contains("Restore is not offered"), "{text}");
    assert!(d.store.active_holds().unwrap().is_empty());
}

fn system_vector(store: &Store, at: chrono::DateTime<chrono::Utc>) -> i64 {
    use ud_core::system::{Pending, Vector};
    let pending = |p: &str| Pending {
        package: p.into(),
        installed: "1.2.0".into(),
        candidate: "1.3.0".into(),
        origin: store_common::fake_origin(p, "1.3.0"),
    };
    let rev = store.host_enrolment("demo-remote").unwrap().unwrap().rev;
    store
        .record_system_vector(
            "demo-remote",
            rev,
            &Vector {
                pending: vec![pending("sys-app"), pending("sys-base")],
            },
            at,
        )
        .unwrap()
}

impl Desk {
    async fn click_system(
        &self,
        click_id: &str,
        seq: i64,
        packages: &[&str],
    ) -> (u16, String, String) {
        let (_, cat) = self.store.current_catalog().unwrap().unwrap();
        let tracked = ud_core::system::tracked_sha256(
            &self.store.system_tracked(&cat, "demo-remote").unwrap(),
        );
        self.click_system_shown(click_id, seq, packages, &tracked)
            .await
    }

    async fn click_system_shown(
        &self,
        click_id: &str,
        seq: i64,
        packages: &[&str],
        tracked: &str,
    ) -> (u16, String, String) {
        let rev = self
            .store
            .host_enrolment("demo-remote")
            .unwrap()
            .unwrap()
            .rev;
        let (cat_rev, _) = self.store.current_catalog().unwrap().unwrap();
        let mut body = format!(
            "csrf={}&click_id={click_id}&host=demo-remote&enrolment_rev={rev}&vector_seq={seq}\
             &catalog_rev={cat_rev}&tracked={tracked}",
            self.csrf
        );
        for p in packages {
            body.push_str(&format!("&package={p}"));
        }
        self.form("/updates/system", &body, self.same_origin())
            .await
    }

    fn sys_debs(&self) {
        let mut m = self.model.lock().unwrap();
        for p in ["sys-app", "sys-base"] {
            m.debs.insert(p.into(), "1.2.0".into());
        }
    }
}

#[tokio::test]
async fn the_system_row_is_clicked_and_dispatched_through_its_route() {
    let pi = Pi::new(json!({}));
    let (dir, store) = clickable_store();
    let seq = system_vector(&store, t(19));
    let d = desk_with(
        dir,
        store,
        &pi,
        Opts {
            pi_updates: true,
            assistant: false,
            key: false,
            helper: false,
        },
    )
    .await;
    d.sys_debs();
    let dispatch = d.start().await;
    assert!(dispatch.is_some());
    let (s, html) = d.page("/").await;
    assert_eq!(s, 200);
    assert!(html.contains("System packages: 2 pending"), "{html}");
    assert!(html.contains(r#"action="/updates/system""#), "{html}");
    assert!(
        html.contains(r#"name="package" value="sys-app" form="system-demo-remote" checked"#),
        "{html}"
    );
    assert!(
        html.contains("The update restarts no tracked unit."),
        "{html}"
    );
    let (cat_rev, _) = d.store.current_catalog().unwrap().unwrap();
    let rev = d.store.host_enrolment("demo-remote").unwrap().unwrap().rev;
    let forged = format!(
        "csrf=not-the-token&click_id={}&host=demo-remote&enrolment_rev={rev}&vector_seq={seq}\
         &catalog_rev={cat_rev}&package=sys-app",
        "a".repeat(32)
    );
    let (s, _, _) = d.form("/updates/system", &forged, d.same_origin()).await;
    assert_eq!(s, 403);
    assert!(d.store.latest_system_run("demo-remote").unwrap().is_none());
    let (s, _, page) = d.click_system(&"b".repeat(32), seq, &[]).await;
    assert_eq!(s, 422, "{page}");
    let click = "c".repeat(32);
    let (s, location, page) = d.click_system(&click, seq, &["sys-app", "sys-base"]).await;
    assert_eq!(s, 303, "{page}");
    let batch = location.trim_start_matches("/batches/").to_owned();
    let run = d.ended(&batch, "system").await;
    assert_eq!(run.outcome.as_deref(), Some(run::UPDATED), "{run:?}");
    let verbs = d.verbs();
    let names: Vec<&str> = verbs.iter().map(|v| v.split(' ').next().unwrap()).collect();
    for v in [
        "backup",
        "apt-refresh",
        "apt-plan-system",
        "apt-upgrade-system",
        "host-facts",
    ] {
        assert!(names.contains(&v), "{v}: {verbs:?}");
    }
    {
        let m = d.model.lock().unwrap();
        assert_eq!(m.debs.get("sys-app").map(String::as_str), Some("1.3.0"));
        assert_eq!(m.debs.get("sys-base").map(String::as_str), Some("1.3.0"));
    }
    let (s, again, _) = d.click_system(&click, seq, &["sys-app", "sys-base"]).await;
    assert_eq!((s, again), (303, location));
    let (s, html) = d.page(&format!("/batches/{batch}")).await;
    assert_eq!(s, 200);
    assert!(html.contains("System packages on demo-remote"), "{html}");
}

#[tokio::test]
async fn after_a_holdback_the_row_offers_the_rest() {
    let pi = Pi::new(json!({}));
    let (dir, store) = clickable_store();
    let seq = system_vector(&store, t(19));
    let d = desk_with(
        dir,
        store,
        &pi,
        Opts {
            pi_updates: true,
            assistant: false,
            key: false,
            helper: false,
        },
    )
    .await;
    d.sys_debs();
    d.model.lock().unwrap().verb_hook = Some(Box::new(|_, verb, args| {
        (verb == "apt-plan-system" && args.iter().any(|a| a == "sys-base")).then(|| {
            json!({
                "verb": "apt-plan-system",
                "complete": true,
                "refused": { "code": "system_needs_decision" },
                "blocked": { "remove": [], "held_back": ["sys-base"] },
            })
        })
    }));
    d.start().await;
    let (s, location, page) = d
        .click_system(&"d".repeat(32), seq, &["sys-app", "sys-base"])
        .await;
    assert_eq!(s, 303, "{page}");
    let batch = location.trim_start_matches("/batches/").to_owned();
    let run = d.ended(&batch, "system").await;
    assert_eq!(
        run.outcome.as_deref(),
        Some(ud_exec::driver::NEEDS_DECISION),
        "{run:?}"
    );
    assert!(
        !d.verbs()
            .iter()
            .any(|v| v.starts_with("apt-upgrade-system"))
    );
    let (_, html) = d.page("/").await;
    assert!(
        html.contains("Upgrade without the held-back packages"),
        "{html}"
    );
    let i = html.find("system-holdback").unwrap();
    let form = &html[i..i + html[i..].find("</form>").unwrap()];
    assert!(form.contains(r#"name="package" value="sys-app""#), "{form}");
    assert!(!form.contains(r#"value="sys-base""#), "{form}");
    let newer = system_vector(&d.store, t(20));
    {
        let mut m = d.model.lock().unwrap();
        m.manifest_key = None;
        m.manifest = None;
        m.covered.clear();
    }
    let (s, _, page) = d.click_system(&"e".repeat(32), seq, &["sys-app"]).await;
    assert_eq!(s, 409, "{page}");
    assert!(page.contains("out of date"), "{page}");
    let (s, location, page) = d.click_system(&"f".repeat(32), newer, &["sys-app"]).await;
    assert_eq!(s, 303, "{page}");
    let batch = location.trim_start_matches("/batches/").to_owned();
    let run = d.ended(&batch, "system").await;
    assert_eq!(run.outcome.as_deref(), Some(run::UPDATED), "{run:?}");
    let m = d.model.lock().unwrap();
    assert_eq!(m.debs.get("sys-app").map(String::as_str), Some("1.3.0"));
    assert_eq!(m.debs.get("sys-base").map(String::as_str), Some("1.2.0"));
}

#[tokio::test]
async fn the_daily_pass_reads_the_vector_of_a_host_with_no_tracked_apt_card() {
    use ud_sched::CheckStarter;
    let pi = Pi::new(json!({}));
    let (dir, store) = clickable_store();
    let (_, cat) = store.current_catalog().unwrap().unwrap();
    let mut scope = ud_store::ScopeSet::draft_from(&cat);
    for r in cat.records() {
        scope.set(&r.id, false);
    }
    let rev = store.scope().unwrap().rev;
    store.save_scope(&scope, Actor::Owner, rev).unwrap();
    assert!(store.latest_system_vector("demo-remote").unwrap().is_none());
    let d = desk_with(
        dir,
        store,
        &pi,
        Opts {
            pi_updates: true,
            assistant: false,
            key: false,
            helper: false,
        },
    )
    .await;
    d.start().await;
    ud_web::ScheduledChecks(d.state.clone())
        .start(ud_core::evidence::CheckOrigin::Scheduled)
        .await
        .unwrap();
    d.until("the daily pass records the host's vector", |d| {
        d.store
            .latest_system_vector("demo-remote")
            .unwrap()
            .is_some()
    })
    .await;
    let v = d
        .store
        .latest_system_vector("demo-remote")
        .unwrap()
        .unwrap();
    assert!(v.unusable.is_none(), "{v:?}");
    let verbs = d.verbs();
    for verb in ["host-facts", "apt-refresh", "apt-plan-system"] {
        assert!(
            verbs.iter().any(|x| x.starts_with(verb)),
            "{verb}: {verbs:?}"
        );
    }
    assert!(
        !verbs.iter().any(|x| x.starts_with("apt-plan ")),
        "{verbs:?}"
    );
    d.until("the maintenance ended", |d| {
        d.store.left_maintenance_requests().unwrap().is_empty()
    })
    .await;
    let (s, html) = d.page("/").await;
    assert_eq!(s, 200);
    assert!(html.contains("System packages: none pending"), "{html}");
}

/// The daily vector read meets the wrapper's completed refusal, whose step
/// exits 1: the row names the refusal's cause and withdraws its offer. A
/// vector whose unit exited 1 is not used either.
#[tokio::test]
async fn the_daily_rows_reason_is_the_wrappers_own_refusal() {
    for (code, why) in [
        (
            Some("system_vector_multiarch"),
            "an installed package is an instance of a foreign architecture",
        ),
        (
            Some("system_vector_too_large"),
            "more than 64 packages are pending",
        ),
        (
            None,
            "the read of the host's pending packages did not finish (its unit did not end \
             cleanly)",
        ),
    ] {
        let pi = Pi::new(json!({}));
        let (dir, store) = clickable_store();
        system_vector(&store, t(18));
        let d = desk_with(
            dir,
            store,
            &pi,
            Opts {
                pi_updates: true,
                assistant: false,
                key: false,
                helper: false,
            },
        )
        .await;
        {
            let mut m = d.model.lock().unwrap();
            match code {
                Some(code) => {
                    m.verb_hook = Some(Box::new(move |_, verb, args| {
                        (verb == "apt-plan-system" && args.is_empty()).then(|| {
                            json!({
                                "verb": "apt-plan-system",
                                "complete": true,
                                "refused": { "code": code },
                            })
                        })
                    }));
                }
                None => m.abnormal_exit = Some(("apt-plan-system".into(), "1".into())),
            }
        }
        d.start().await;
        let (_, html) = d.page("/").await;
        assert!(html.contains(r#"action="/updates/system""#), "{html}");
        daily_pass(&d).await;
        d.until("the daily pass records the host's vector", |d| {
            d.store
                .latest_system_vector("demo-remote")
                .unwrap()
                .is_some_and(|v| v.unusable.is_some())
        })
        .await;
        let v = d
            .store
            .latest_system_vector("demo-remote")
            .unwrap()
            .unwrap();
        assert_eq!(v.unusable.as_deref(), Some(why), "{code:?}");
        let (s, html) = d.page("/").await;
        assert_eq!(s, 200);
        assert!(html.contains("System packages: no usable vector"), "{html}");
        let shown = why.rsplit_once("host's").map_or(why, |(_, tail)| tail);
        assert!(html.contains(shown), "{code:?}: {html}");
        assert!(!html.contains(r#"action="/updates/system""#), "{html}");
    }
}

/// Moves `demo-remote` to `address` as the host route does: the catalog
/// saved with it, then the host's state cleared.
fn move_remote(store: &Store, address: &str, at: chrono::DateTime<chrono::Utc>) {
    use ud_core::catalog::Catalog;
    use ud_core::templates::ProbeRegistry;
    let (rev, cat) = store.current_catalog().unwrap().unwrap();
    let mut src = cat.to_sources();
    let mut hosts: toml::Table = toml::from_str(&src.hosts).unwrap();
    for h in hosts["host"].as_array_mut().unwrap() {
        let h = h.as_table_mut().unwrap();
        if h["id"].as_str() == Some("demo-remote") {
            h.insert("host".into(), address.into());
        }
    }
    src.hosts = toml::to_string(&hosts).unwrap();
    let cat = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    store.save_catalog(&cat, Actor::Owner, rev).unwrap();
    store.clear_host_state("demo-remote", at).unwrap();
}

/// One daily pass, to its end.
async fn daily_pass(d: &Desk) {
    use ud_sched::CheckStarter;
    ud_web::ScheduledChecks(d.state.clone())
        .start(ud_core::evidence::CheckOrigin::Scheduled)
        .await
        .unwrap();
    for _ in 0..500 {
        if !d.page("/").await.1.contains("Check running") {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the pass did not end");
}

/// DESIGN 2.1 item 13: a destination change withdraws the host's
/// enrolment, and changing the destination back does not make it current
/// again, even with the same host key trusted again (as a sibling sharing
/// the destination would). Until a fresh enrolment, the daily pass sends the host no
/// maintenance, vector, card or health request, its Stage is refused
/// before anything is sent, and its exploration has no roots. A fresh
/// enrolment is current at once.
#[tokio::test]
async fn a_destination_change_withdraws_the_enrolment_until_it_is_enrolled_again() {
    let pi = Pi::new(json!({}));
    let (dir, store) = clickable_store();
    let d = desk_with(
        dir,
        store,
        &pi,
        Opts {
            pi_updates: true,
            assistant: false,
            key: false,
            helper: false,
        },
    )
    .await;
    d.start().await;
    let host = || {
        d.store
            .current_catalog()
            .unwrap()
            .unwrap()
            .1
            .host("demo-remote")
            .cloned()
            .unwrap()
    };
    let enrolled = d.store.current_enrolment(&host()).unwrap().unwrap().rev;
    let checks = || {
        d.store
            .latest_card_check("demo-agent")
            .unwrap()
            .map(|c| c.id)
    };
    let sent = || (d.verbs(), d.model.lock().unwrap().host_commands.clone());
    let trust = || {
        d.store
            .set_host_key(
                "demo-remote",
                &ud_store::HostKey {
                    fingerprint: CLICK_FP.into(),
                    key_type: "ssh-ed25519".into(),
                    enrolled_at: t(40),
                },
            )
            .unwrap()
    };
    for address in ["demo-moved.example", "demo-remote.example"] {
        move_remote(&d.store, address, t(30));
        trust();
        let (before, sent_before) = (checks(), sent());
        daily_pass(&d).await;
        assert_eq!(sent(), sent_before, "{address}");
        assert!(
            d.store
                .latest_system_vector("demo-remote")
                .unwrap()
                .is_none()
        );
        assert_eq!(checks(), before, "{address}");
        let (s, v) = d.api("/api/hosts/demo-remote/read-helper", json!({})).await;
        assert_eq!(s, 409, "{address}: {v}");
        assert_eq!(sent(), sent_before, "{address}");
        assert!(
            d.store.current_enrolment(&host()).unwrap().is_none(),
            "{address}"
        );
        assert!(d.store.host_enrolment("demo-remote").unwrap().is_none());
    }
    let rev = d
        .store
        .record_host_enrolment(&click_remote_enrolment(40))
        .unwrap();
    assert!(rev > enrolled, "a fresh enrolment is a new revision");
    assert_eq!(
        d.store.current_enrolment(&host()).unwrap().map(|e| e.rev),
        Some(rev)
    );
    d.install_fresh_request_key();
    let sent_before = sent();
    daily_pass(&d).await;
    assert_ne!(sent(), sent_before, "the fresh enrolment's pass sends");
}

/// Adds `demo-watch` on `demo-remote`, an apt card whose health is its
/// unit, so the daily health pass reads it.
fn with_health_card(store: &Store) {
    use ud_core::catalog::Catalog;
    use ud_core::templates::ProbeRegistry;
    let (rev, cat) = store.current_catalog().unwrap().unwrap();
    let mut src = cat.to_sources();
    let sections: serde_json::Map<String, Value> = serde_json::from_value(json!({
        "installed": { "template": "dpkg_version", "package": "demo-watch" },
        "upstream": { "adapter": "apt_candidate", "package": "demo-watch", "scheme": "debian", "channel": "stable" },
        "update": { "kind": "apt", "packages": ["demo-watch"] },
        "health": { "unit": { "name": "demo-watch.service" } },
        "backup": {},
    }))
    .unwrap();
    src.records.push(
        ud_core::checker::assistant_card(
            "demo-watch",
            "demo-watch",
            "demo-remote",
            &sections,
            None,
            &[],
            t(0),
        )
        .unwrap(),
    );
    let cat = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    store.save_catalog(&cat, Actor::Owner, rev).unwrap();
    let scope_rev = store.scope().unwrap().rev;
    store
        .save_scope(
            &ud_store::ScopeSet::draft_from(&cat),
            Actor::Owner,
            scope_rev,
        )
        .unwrap();
}

/// DESIGN 2.1 item 13: with every other thing a request needs kept (the
/// host key, identity and machine, the account helpers and the discovery
/// switch, put back as they were after the moves, and the account helper
/// release configured), the withdrawal alone holds the daily pass's
/// maintenance, vector and health requests and the owner's discovery
/// listing, for a move away and back on this build and for one made
/// before 0057 recorded withdrawals (the store upgraded from schema 56).
/// A fresh enrolment sends each again.
#[tokio::test]
async fn a_withdrawn_enrolment_alone_holds_every_request_until_it_is_enrolled_again() {
    for upgraded in [false, true] {
        let pi = Pi::new(json!({}));
        let (dir, store) = clickable_store();
        with_health_card(&store);
        let db = dir.path().join("desk.db");
        store_common::keep_cleared(&db, "demo-remote");
        let store = if upgraded {
            move_remote(&store, "demo-moved.example", t(30));
            move_remote(&store, "demo-remote.example", t(31));
            store_common::restore_cleared(&db, "demo-remote");
            drop(store);
            let raw = rusqlite::Connection::open(&db).unwrap();
            raw.execute_batch("DROP TABLE host_enrolment_withdrawals; PRAGMA user_version = 56;")
                .unwrap();
            drop(raw);
            Store::open(dir.path()).unwrap()
        } else {
            store
        };
        let d = desk_with(
            dir,
            store,
            &pi,
            Opts {
                pi_updates: true,
                assistant: false,
                key: false,
                helper: true,
            },
        )
        .await;
        d.start().await;
        if !upgraded {
            move_remote(&d.store, "demo-moved.example", t(30));
            move_remote(&d.store, "demo-remote.example", t(31));
            store_common::restore_cleared(&db, "demo-remote");
        }
        let host = |id: &str| {
            d.store
                .current_catalog()
                .unwrap()
                .unwrap()
                .1
                .host(id)
                .cloned()
                .unwrap()
        };
        assert!(d.store.host_key("demo-remote").unwrap().is_some());
        let sent = || {
            let calls = d.transport.calls();
            let remote: Vec<_> = calls
                .into_iter()
                .filter(|(h, _)| h == "demo-remote")
                .collect();
            (remote, d.verbs())
        };
        let discover = || {
            d.api(
                "/api/hosts/demo-remote/discover",
                json!({ "template": "dpkg_list" }),
            )
        };
        let before = sent();
        daily_pass(&d).await;
        let (s, v) = discover().await;
        assert_eq!(sent(), before, "{upgraded}");
        assert_eq!(s, 409, "{upgraded}: {v}");
        assert_eq!(
            v["error"], "Enrol this host again before discovery.",
            "{upgraded}"
        );
        assert!(
            d.store
                .latest_system_vector("demo-remote")
                .unwrap()
                .is_none()
        );
        assert!(
            d.store
                .current_enrolment(&host("demo-remote"))
                .unwrap()
                .is_none(),
            "{upgraded}"
        );
        if upgraded {
            assert!(
                d.store
                    .current_enrolment(&host("demo-local"))
                    .unwrap()
                    .is_some(),
                "a host whose card never changed keeps its enrolment"
            );
        }
        let rev = d
            .store
            .record_host_enrolment(&click_remote_enrolment(40))
            .unwrap();
        assert_eq!(
            d.store
                .current_enrolment(&host("demo-remote"))
                .unwrap()
                .map(|e| e.rev),
            Some(rev)
        );
        if !upgraded {
            d.install_fresh_request_key();
        }
        daily_pass(&d).await;
        let verbs = d.verbs();
        for verb in ["host-facts", "service"] {
            assert!(
                verbs.iter().any(|x| x.starts_with(verb)),
                "{upgraded}: {verb}: {verbs:?}"
            );
        }
        let (s, v) = discover().await;
        assert_ne!(s, 409, "{upgraded}: {v}");
        assert!(
            sent()
                .0
                .iter()
                .any(|(_, a)| a.first().is_some_and(|x| x == "dpkg-query")),
            "{upgraded}: {:?}",
            sent().0
        );
    }
}

#[tokio::test]
async fn a_row_whose_host_facts_cannot_be_read_is_withdrawn() {
    use ud_sched::CheckStarter;
    let pi = Pi::new(json!({}));
    let (dir, store) = clickable_store();
    let seq = system_vector(&store, t(19));
    let d = desk_with(
        dir,
        store,
        &pi,
        Opts {
            pi_updates: true,
            assistant: false,
            key: false,
            helper: false,
        },
    )
    .await;
    d.model.lock().unwrap().verb_hook = Some(Box::new(|_, verb, _| {
        (verb == "host-facts")
            .then(|| json!({ "verb": verb, "complete": true, "refused": { "code": "io" } }))
    }));
    d.start().await;
    ud_web::ScheduledChecks(d.state.clone())
        .start(ud_core::evidence::CheckOrigin::Scheduled)
        .await
        .unwrap();
    d.until("the daily pass withdraws the row's offer", |d| {
        d.store
            .latest_system_vector("demo-remote")
            .unwrap()
            .is_some_and(|v| v.seq != seq)
    })
    .await;
    let v = d
        .store
        .latest_system_vector("demo-remote")
        .unwrap()
        .unwrap();
    let why = v.unusable.unwrap_or_default();
    assert!(
        why.starts_with("the host's packages could not be read"),
        "{why}"
    );
    assert!(why.len() <= 400);
    let (_, html) = d.page("/").await;
    assert!(!html.contains(r#"action="/updates/system""#), "{html}");
}

#[tokio::test]
async fn a_page_shown_before_a_scope_change_cannot_click() {
    let pi = Pi::new(json!({}));
    let (dir, store) = clickable_store();
    let (_, cat) = store.current_catalog().unwrap().unwrap();
    let mut scope = ud_store::ScopeSet::draft_from(&cat);
    scope.set("demo-agent", false);
    let rev = store.scope().unwrap().rev;
    store.save_scope(&scope, Actor::Owner, rev).unwrap();
    let seq = system_vector(&store, t(19));
    let d = desk_with(
        dir,
        store,
        &pi,
        Opts {
            pi_updates: true,
            assistant: false,
            key: false,
            helper: false,
        },
    )
    .await;
    d.start().await;
    let (s, html) = d.page("/").await;
    assert_eq!(s, 200);
    let field = r#"name="tracked" value=""#;
    let at = html.find(field).expect("the system row's form") + field.len();
    let shown = html[at..at + html[at..].find('"').unwrap()].to_owned();
    scope.set("demo-agent", true);
    let rev = d.store.scope().unwrap().rev;
    d.store.save_scope(&scope, Actor::Owner, rev).unwrap();
    let (s, _, page) = d
        .click_system_shown(&"7".repeat(32), seq, &["sys-app", "sys-base"], &shown)
        .await;
    assert_eq!(s, 409, "{page}");
    assert!(page.contains("tracked items changed"), "{page}");
    assert!(d.store.latest_system_run("demo-remote").unwrap().is_none());
}

#[tokio::test]
async fn a_row_whose_host_lost_its_trusted_wrapper_says_so() {
    for release_changed in [false, true] {
        let pi = Pi::new(json!({}));
        let (dir, store) = clickable_store();
        system_vector(&store, t(18));
        let rev = store.host_enrolment("demo-remote").unwrap().unwrap().rev;
        store
            .record_unusable_system_vector(
                "demo-remote",
                rev,
                "more than 64 packages are pending",
                t(19),
            )
            .unwrap();
        if release_changed {
            let mut other = click_wrapper();
            other.sha256 = "cd".repeat(32);
            store.trust_wrapper_release(&other, t(19)).unwrap();
        } else {
            let mut untrusted = click_remote_enrolment(19);
            untrusted.capability.wrapper_trusted = false;
            store.record_host_enrolment(&untrusted).unwrap();
        }
        let d = desk_with(
            dir,
            store,
            &pi,
            Opts {
                pi_updates: true,
                assistant: false,
                key: false,
                helper: false,
            },
        )
        .await;
        d.start().await;
        let (s, html) = d.page("/").await;
        assert_eq!(s, 200);
        assert!(html.contains("System packages: no usable vector"), "{html}");
        assert!(
            html.contains("The host has no trusted root wrapper."),
            "{release_changed}: {html}"
        );
        assert!(!html.contains(r#"action="/updates/system""#), "{html}");
    }
}

#[tokio::test]
async fn an_unusable_observation_withdraws_the_rows_offer() {
    let pi = Pi::new(json!({}));
    let (dir, store) = clickable_store();
    let seq = system_vector(&store, t(18));
    let rev = store.host_enrolment("demo-remote").unwrap().unwrap().rev;
    store
        .record_unusable_system_vector(
            "demo-remote",
            rev,
            "more than 64 packages are pending",
            t(19),
        )
        .unwrap();
    let d = desk_with(
        dir,
        store,
        &pi,
        Opts {
            pi_updates: true,
            assistant: false,
            key: false,
            helper: false,
        },
    )
    .await;
    d.start().await;
    let (s, html) = d.page("/").await;
    assert_eq!(s, 200);
    assert!(html.contains("System packages: no usable vector"), "{html}");
    assert!(html.contains("more than 64 packages are pending"), "{html}");
    assert!(!html.contains(r#"action="/updates/system""#), "{html}");
    let (s, _, page) = d
        .click_system(&"9".repeat(32), seq, &["sys-app", "sys-base"])
        .await;
    assert_eq!(s, 409, "{page}");
    assert!(page.contains("form no vector"), "{page}");
}

/// [`clickable_store`] with the account npm card `demo-cli` on
/// `demo-remote` as `alice`, checked with the registry its configuration
/// names, an accepted identity and the machine known to be another: its row
/// needs the owner's approval of that registry (DESIGN 15.2.3).
fn npm_store() -> (tempfile::TempDir, Store) {
    npm_store_with(json!({}))
}

/// [`npm_store`] with the card's `health` section `health`.
fn npm_store_with(health: Value) -> (tempfile::TempDir, Store) {
    use ud_core::catalog::Catalog;
    use ud_core::templates::ProbeRegistry;
    let (dir, store) = clickable_store();
    let (rev, cat) = store.current_catalog().unwrap().unwrap();
    let mut src = cat.to_sources();
    let mut hosts: toml::Table = toml::from_str(&src.hosts).unwrap();
    for h in hosts["host"].as_array_mut().unwrap() {
        let h = h.as_table_mut().unwrap();
        if h["id"].as_str() == Some("demo-remote") {
            let mut alice = toml::Table::new();
            alice.insert("user".into(), "alice".into());
            h.insert("account".into(), toml::Value::Array(vec![alice.into()]));
        }
    }
    src.hosts = toml::to_string(&hosts).unwrap();
    let sections: serde_json::Map<String, Value> = serde_json::from_value(json!({
        "installed": { "template": "dpkg_version", "package": "demo-cli" },
        "upstream": { "adapter": "apt_candidate", "package": "demo-cli", "scheme": "debian", "channel": "stable" },
        "update": { "kind": "npm", "package": "demo-cli", "prefix": "/srv/demo/npm" },
        "health": health,
        "backup": {},
    }))
    .unwrap();
    src.records.push(
        ud_core::checker::assistant_card(
            "demo-cli",
            "demo-cli",
            "demo-remote",
            &sections,
            None,
            &[],
            t(0),
        )
        .unwrap(),
    );
    let cat = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    store.save_catalog(&cat, Actor::Owner, rev).unwrap();
    let scope_rev = store.scope().unwrap().rev;
    store
        .save_scope(
            &ud_store::ScopeSet::draft_from(&cat),
            Actor::Owner,
            scope_rev,
        )
        .unwrap();
    npm_run(&store, &store_common::accepted_result(false), None, t(5));
    store
        .record_host_machine("demo-remote", None, Some(OTHER_MACHINE), t(5))
        .unwrap();
    (dir, store)
}

/// A check of [`npm_store`]'s `demo-cli` that gave `result`, its host
/// facts as that store's, with the checks' facts `checks`.
fn npm_run(
    store: &Store,
    result: &ud_core::checker::CheckResult,
    checks: Option<ud_core::checker::CheckFacts>,
    at: chrono::DateTime<chrono::Utc>,
) -> i64 {
    use ud_core::checker::{AccountFact, HostFacts, PathFact, PathKind};
    let enrolment_rev = store.host_enrolment("demo-remote").unwrap().unwrap().rev;
    store_common::card_run_with(
        store,
        "demo-cli",
        Some(enrolment_rev),
        read("1.0.0"),
        fetched("1.1.0"),
        result,
        Some(HostFacts {
            acquired: true,
            paths: Some(vec![PathFact {
                path: "/srv/demo/npm".into(),
                kind: PathKind::Dir,
                uid: Some(1001),
                mode: Some(0o755),
                target: None,
            }]),
            accounts: Some(vec![
                AccountFact {
                    name: "update-desk".into(),
                    uid: 990,
                },
                AccountFact {
                    name: "alice".into(),
                    uid: 1001,
                },
            ]),
            item_identity: Some(Ok(())),
            npm_origin: Some(Ok(ud_core::npm_origin::NpmOrigin {
                package: "demo-cli".into(),
                registry: "https://registry.example/".into(),
                approval: None,
            })),
            checks,
            ..HostFacts::default()
        }),
        at,
    )
}

fn unescaped(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&#34;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

impl Desk {
    /// A JSON call as the page's script makes it: status and body.
    async fn api(&self, path: &str, body: Value) -> (u16, Value) {
        let r = self
            .client
            .post(format!("{}{path}", self.base))
            .headers(self.same_origin())
            .header("x-ud-csrf", &self.csrf)
            .header(CONTENT_TYPE, "application/json")
            .body(body.to_string())
            .send()
            .await
            .unwrap();
        let status = r.status().as_u16();
        (status, r.json().await.unwrap_or(Value::Null))
    }

    /// The origin approval offer the page shows for `record`, as its
    /// script sends it back.
    fn offer_on(html: &str, record: &str) -> Option<Value> {
        Self::offer_of(html, record, "origin")
    }

    /// The approval offer of `kind` the page shows for `record`.
    fn offer_of(html: &str, record: &str, kind: &str) -> Option<Value> {
        let marker = format!(
            r#"data-approval="{record}" data-approval-kind="{kind}" data-approval-offer=""#
        );
        let i = html.find(&marker)? + marker.len();
        let raw = &html[i..i + html[i..].find('"')?];
        Some(serde_json::from_str(&unescaped(raw)).unwrap())
    }
}

/// PLAN Task 33 item 6 (DESIGN 15.2.3): the full path of an origin
/// approval through the web. The row needs the owner's approval of the
/// registry and offers no Update; the owner approves what the page showed,
/// with a recent authentication; the row then offers Update, and the click
/// freezes that approval beside the npm origin. A withdrawal lapses the
/// frozen approval, so the run the click made ends *changed since the
/// click* with nothing run, while a click under the approval given again
/// runs past the origin check. Withdrawn once more, the row needs the
/// approval again and another click is refused with that reason. An offer
/// shown before the card changed is refused.
#[tokio::test]
async fn an_origin_approval_goes_from_the_row_to_the_click_and_lapses_on_withdrawal() {
    let (dir, store) = npm_store();
    let pi = Pi::new(json!({}));
    let d = desk_with(
        dir,
        store,
        &pi,
        Opts {
            pi_updates: true,
            assistant: true,
            key: true,
            helper: false,
        },
    )
    .await;
    {
        let mut m = d.model.lock().unwrap();
        m.npm_registry = "https://registry.example/\n".into();
        m.installed = Some("1.0.0".into());
    }
    let (_, html) = d.page("/").await;
    assert!(
        html.contains("Approve the registry https://registry.example/ for demo-cli."),
        "{html}"
    );
    assert!(
        !html.contains(r#"name="record" value="demo-cli""#),
        "{html}"
    );
    let offer = Desk::offer_on(&html, "demo-cli").expect("the row's offer");
    let path = "/api/records/demo-cli/approvals";
    let (s, v) = d.api(path, json!({ "offer": offer })).await;
    assert_eq!(s, 422, "{v}");
    assert!(d.store.approvals("demo-cli").unwrap().is_empty());
    let (s, v) = d
        .api(path, json!({ "acknowledged": true, "offer": offer }))
        .await;
    assert_eq!(s, 200, "{v}");
    let live = d.store.approvals("demo-cli").unwrap();
    assert_eq!(live.len(), 1);
    assert_eq!(v["approval_id"], live[0].approval_id);
    let (_, html) = d.page("/").await;
    assert!(
        html.contains("You approved the registry https://registry.example/ for this card."),
        "{html}"
    );
    assert!(html.contains(r#"name="record" value="demo-cli""#), "{html}");
    let batch = d.click(&["demo-cli"]).await;
    let snap = d.store.click_snapshot(&batch).unwrap().unwrap();
    let frozen = snap.items[0]
        .npm_origin
        .as_ref()
        .and_then(|o| o.approval.clone())
        .expect("the click froze the approval");
    assert_eq!(frozen, live[0].frozen());
    assert_eq!(
        d.store
            .approval_lapse(frozen.approval_id, &frozen.digest)
            .unwrap(),
        None
    );
    let (s, v) = d
        .api(
            "/api/records/demo-cli/approvals/withdraw",
            json!({ "kind": "origin" }),
        )
        .await;
    assert_eq!((s, &v["withdrawn"]), (200, &json!(true)), "{v}");
    assert!(
        d.store
            .approval_lapse(frozen.approval_id, &frozen.digest)
            .unwrap()
            .is_some()
    );
    let (_, html) = d.page("/").await;
    let again = Desk::offer_on(&html, "demo-cli").expect("the offer again");
    let (s, v) = d
        .api(path, json!({ "acknowledged": true, "offer": again }))
        .await;
    assert_eq!(s, 200, "{v}");
    let live = d.store.approvals("demo-cli").unwrap();
    let (rev, item) = d.shown("demo-cli");
    let f: Vec<&str> = item.splitn(5, '.').collect();
    let form = |click_id: &str| {
        format!(
            "csrf={}&click_id={click_id}&record=demo-cli&catalog_rev={rev}&card_sha256={}\
             &enrolment_rev={}&installed_obs={}&upstream_obs={}",
            d.csrf, f[3], f[0], f[1], f[2]
        )
    };
    let (s, location, text) = d
        .form("/updates", &form(&"b".repeat(32)), d.same_origin())
        .await;
    assert_eq!(s, 303, "{text}");
    let approved_batch = location.trim_start_matches("/batches/").to_owned();
    let snap = d.store.click_snapshot(&approved_batch).unwrap().unwrap();
    assert_eq!(
        snap.items[0]
            .npm_origin
            .as_ref()
            .and_then(|o| o.approval.clone()),
        Some(live[0].frozen())
    );
    d.start().await.unwrap();
    let approved = d.ended(&approved_batch, "demo-cli").await;
    assert_ne!(
        approved.outcome.as_deref(),
        Some(ud_exec::driver::ORIGIN_CHANGED),
        "{approved:?}"
    );
    let origin_steps: Vec<Value> = d
        .steps(&approved.run_id)
        .into_iter()
        .filter(|(k, _)| k == ud_store::STEP_ORIGIN)
        .map(|(_, v)| v)
        .collect();
    assert!(
        !origin_steps.is_empty()
            && origin_steps
                .iter()
                .all(|v| v["equivalent"] == json!(true) && v.get("approval").is_none()),
        "{origin_steps:?}"
    );
    let (s, v) = d
        .api(
            "/api/records/demo-cli/approvals/withdraw",
            json!({ "kind": "origin" }),
        )
        .await;
    assert_eq!((s, &v["withdrawn"]), (200, &json!(true)), "{v}");
    let run = d.ended(&batch, "demo-cli").await;
    assert_eq!(
        run.outcome.as_deref(),
        Some(ud_exec::driver::ORIGIN_CHANGED),
        "{run:?}"
    );
    let detail = run.detail.clone().unwrap_or_default();
    assert!(
        detail.contains("the owner withdrew the approval"),
        "{detail}"
    );
    assert!(d.model.lock().unwrap().host_commands.is_empty());
    assert_eq!(pi.starts(), 0);
    let (_, html) = d.page("/").await;
    assert!(
        html.contains("Approve the registry https://registry.example/ for demo-cli."),
        "{html}"
    );
    assert!(
        !html.contains(r#"name="record" value="demo-cli""#),
        "{html}"
    );
    let (rev, item) = d.shown("demo-cli");
    let f: Vec<&str> = item.splitn(5, '.').collect();
    let body = format!(
        "csrf={}&click_id={}&record=demo-cli&catalog_rev={rev}&card_sha256={}\
         &enrolment_rev={}&installed_obs={}&upstream_obs={}",
        d.csrf,
        "d".repeat(32),
        f[3],
        f[0],
        f[1],
        f[2]
    );
    let (s, _, text) = d.form("/updates", &body, d.same_origin()).await;
    assert_eq!(s, 409, "{text}");
    assert!(
        text.contains(&format!(
            "demo-cli: {}",
            ud_core::update_row::NEEDS_APPROVAL_PREFIX
        )),
        "{text}"
    );
    let stale = Desk::offer_on(&html, "demo-cli").unwrap();
    let (rev, cat) = d.store.current_catalog().unwrap().unwrap();
    let mut src = cat.to_sources();
    for r in &mut src.records {
        if r.contains("id = \"demo-cli\"") {
            *r = r.replacen("name = \"demo-cli\"", "name = \"Demo CLI\"", 1);
        }
    }
    let changed = ud_core::catalog::Catalog::from_sources(
        &src,
        &ud_core::templates::ProbeRegistry::builtin(),
    )
    .unwrap();
    assert_ne!(
        ud_core::click::card_sha256(changed.record("demo-cli").unwrap()),
        ud_core::click::card_sha256(cat.record("demo-cli").unwrap())
    );
    d.store.save_catalog(&changed, Actor::Owner, rev).unwrap();
    let (s, v) = d
        .api(path, json!({ "acknowledged": true, "offer": stale }))
        .await;
    assert_eq!(s, 422, "{v}");
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .contains("the card changed since the page showed it"),
        "{v}"
    );
    assert!(d.store.approvals("demo-cli").unwrap().is_empty());
}

/// PLAN Task 33 item 6 (DESIGN 15.2.3, 15.2.7): the full path of a
/// `command` check's approval through the web, on an account npm card
/// whose registry is approved. The parked row shows the exact argv, the
/// account, the install root, the bound and 3.1's warning, and offers no
/// Update. Once the owner approved what the page showed, the row offers
/// Re-check, which runs the check once; after a check that ran it under
/// that approval, the row offers Update and the click is accepted. A
/// withdrawal by its kind lapses it: the click's run ends *changed since
/// the click* with nothing run, the row needs the approval again, and
/// another click is refused with that reason.
#[tokio::test]
async fn a_command_approval_goes_from_the_row_to_the_click_and_lapses_on_withdrawal() {
    use ud_core::approval::{Binding, Inputs};
    use ud_core::checker::{CheckFacts, CheckRead, CommandFact, StepOutcome, SubCheck, Verdict};
    let argv = vec![
        "/srv/demo/npm/bin/demo-cli".to_owned(),
        "--check".to_owned(),
    ];
    let (dir, store) = npm_store_with(json!({ "command": { "argv": argv } }));
    let (_, cat) = store.current_catalog().unwrap().unwrap();
    let card = ud_core::click::card_sha256(cat.record("demo-cli").unwrap());
    let enrolment_rev = store.host_enrolment("demo-remote").unwrap().unwrap().rev;
    let binding = Binding {
        record_id: "demo-cli".into(),
        card_sha256: card,
        host_id: "demo-remote".into(),
        enrolment_rev,
        account: "alice".into(),
    };
    store
        .approve_on_card(
            &binding,
            &Inputs::Origin {
                package: "demo-cli".into(),
                prefix: "/srv/demo/npm".into(),
                registry: "https://registry.example/".into(),
            },
            t(5),
        )
        .unwrap();
    let parked = {
        let mut r = store_common::accepted_result(false);
        let reason = "Needs your approval: the command check runs only after you approve it on \
                      the card, and it has not run";
        r.steps[7].outcome = StepOutcome::MonitorOnly {
            class: ud_core::checker::class::NEEDS_APPROVAL.into(),
            reason: reason.into(),
        };
        r.steps[7].checks = vec![SubCheck {
            name: ud_core::checker::check8::COMMAND.into(),
            ok: false,
            class: Some(ud_core::checker::class::NEEDS_APPROVAL.into()),
            reason: Some(reason.into()),
        }];
        r.verdict = Verdict::MonitorOnly {
            class: ud_core::checker::class::NEEDS_APPROVAL.into(),
            reason: reason.into(),
        };
        r
    };
    npm_run(&store, &parked, None, t(6));
    let pi = Pi::new(json!({}));
    let d = desk_with(
        dir,
        store,
        &pi,
        Opts {
            pi_updates: true,
            assistant: true,
            key: true,
            helper: false,
        },
    )
    .await;
    {
        let mut m = d.model.lock().unwrap();
        m.npm_registry = "https://registry.example/\n".into();
        m.installed = Some("1.0.0".into());
    }
    let update_form = r#"name="record" value="demo-cli""#;
    let (_, html) = d.page("/").await;
    let page = unescaped(&html);
    for line in [
        r#"Approve the command check ["/srv/demo/npm/bin/demo-cli","--check"]."#,
        "On demo-remote as alice; the item's install root is /srv/demo/npm.",
        "must exit 0 within 10 seconds",
        "This command runs with the full rights of alice on demo-remote.",
        "It runs repeatedly and automatically",
    ] {
        assert!(page.contains(line), "{line}: {html}");
    }
    assert!(!html.contains(update_form), "{html}");
    assert!(
        Desk::offer_of(&html, "demo-cli", "origin").is_none(),
        "{html}"
    );
    let offer = Desk::offer_of(&html, "demo-cli", "command").expect("the command offer");
    assert_eq!(offer["inputs"], json!({ "kind": "command", "argv": argv }));
    let path = "/api/records/demo-cli/approvals";
    let (s, v) = d
        .api(path, json!({ "acknowledged": true, "offer": offer }))
        .await;
    assert_eq!(s, 200, "{v}");
    let approval_id = v["approval_id"].as_i64().unwrap();
    let (_, html) = d.page("/").await;
    assert!(
        unescaped(&html).contains(ud_core::update_row::COMMAND_APPROVED)
            && html.contains(r#"data-recheck="demo-cli""#),
        "{html}"
    );
    assert!(!html.contains(update_form), "{html}");
    let ran = {
        let mut r = store_common::accepted_result(false);
        r.steps[7].checks = vec![SubCheck {
            name: ud_core::checker::check8::COMMAND.into(),
            ok: true,
            class: None,
            reason: None,
        }];
        r
    };
    npm_run(
        &d.store,
        &ran,
        Some(CheckFacts {
            command: Some(CommandFact {
                argv: argv.clone(),
                approval_id,
                read: CheckRead::Pass,
            }),
            ..CheckFacts::default()
        }),
        t(7),
    );
    let (_, html) = d.page("/").await;
    let page = unescaped(&html);
    assert!(html.contains(update_form), "{html}");
    assert!(
        page.contains(
            r#"You approved the command check ["/srv/demo/npm/bin/demo-cli","--check"] for this card."#
        ),
        "{html}"
    );
    let batch = d.click(&["demo-cli"]).await;
    let (s, v) = d
        .api(
            "/api/records/demo-cli/approvals/withdraw",
            json!({ "kind": "command" }),
        )
        .await;
    assert_eq!((s, &v["withdrawn"]), (200, &json!(true)), "{v}");
    assert_eq!(
        d.store
            .approvals("demo-cli")
            .unwrap()
            .iter()
            .map(|a| a.inputs.kind())
            .collect::<Vec<_>>(),
        vec![ud_core::approval::Kind::Origin]
    );
    d.start().await.unwrap();
    let run = d.ended(&batch, "demo-cli").await;
    assert_eq!(
        run.outcome.as_deref(),
        Some(ud_exec::prestart::CHANGED_SINCE_CLICK),
        "{run:?}"
    );
    let detail = run.detail.clone().unwrap_or_default();
    assert!(
        detail.contains("the command check's approval lapsed")
            && detail.contains("nothing was run"),
        "{detail}"
    );
    assert!(d.model.lock().unwrap().host_commands.is_empty());
    assert_eq!(pi.starts(), 0);
    let (_, html) = d.page("/").await;
    assert!(
        unescaped(&html).contains(ud_core::update_row::COMMAND_LAPSED),
        "{html}"
    );
    assert!(!html.contains(update_form), "{html}");
    assert!(
        Desk::offer_of(&html, "demo-cli", "command").is_some(),
        "{html}"
    );
    let (rev, item) = d.shown("demo-cli");
    let f: Vec<&str> = item.splitn(5, '.').collect();
    let body = format!(
        "csrf={}&click_id={}&record=demo-cli&catalog_rev={rev}&card_sha256={}\
         &enrolment_rev={}&installed_obs={}&upstream_obs={}",
        d.csrf,
        "e".repeat(32),
        f[3],
        f[0],
        f[1],
        f[2]
    );
    let (s, _, text) = d.form("/updates", &body, d.same_origin()).await;
    assert_eq!(s, 409, "{text}");
    assert!(
        unescaped(&text).contains(&format!(
            "demo-cli: {}",
            ud_core::update_row::COMMAND_LAPSED
        )),
        "{text}"
    );
}

/// Review P409 Major 5, in a browser: a batch page opened while its item
/// is *starting* (no Stop of its own yet) follows the item without a
/// reload. Once the run starts, the item's Stop appears and works, focus
/// stays on the control the owner was on, the change is announced in the
/// page's status, and the narrow page does not overflow. The refresh ends
/// with the item.
#[tokio::test]
async fn a_batch_page_opened_at_starting_shows_the_items_stop_without_a_reload() {
    let Some(r) = batch_page_follows("none").await else {
        return;
    };
    assert_eq!(r["failed"], 0, "{r}");
    assert_eq!(r["statusShown"], false, "{r}");
}

/// Review P410 Major 5: a batch page whose next refreshes fail, as a 503 or
/// as a body cut off after its headers, keeps trying, says so in its
/// status line, shown and announced, so a stale *starting* is never shown
/// as current, and follows the item once a refresh succeeds.
#[tokio::test]
async fn a_batch_page_says_it_may_be_out_of_date_while_a_503_lasts() {
    batch_page_recovers("503").await;
}

#[tokio::test]
async fn a_batch_page_says_it_may_be_out_of_date_while_its_body_is_cut_off() {
    batch_page_recovers("body").await;
}

/// Review P416 item 4: a refresh whose body never finishes after its
/// headers gives up at its deadline, and is retried like any failure: the
/// stale notice shows, and the page follows the item once a refresh
/// succeeds.
#[tokio::test]
async fn a_batch_page_says_it_may_be_out_of_date_while_its_body_stalls() {
    batch_page_recovers("stall").await;
}

/// Review P418: on Inventory, at 390, 800 and 1280 px in both themes, with
/// a row ticked, the basket and the assistant's panel never cover each
/// other: at the top, middle and bottom of the page, with the panel closed
/// and open, each basket button and the panel's title bar is the topmost
/// element at its centre. Where the panel opens over the page (below
/// 1100 px), the basket is reached at the page's end. A version with no
/// break in it keeps the page's width while a short one stays on one line,
/// the panel starts closed below 1100 px, leaving Review on top on load,
/// and the basket's empty result region stays in the accessibility tree,
/// taking no room. At the fractional widths 1099.5 and 700.5 px, exactly
/// one layout's rules apply, the narrow one at 1099.5 px, where the panel
/// starts closed.
#[tokio::test]
async fn inventory_keeps_its_basket_clear_of_the_assistant_and_its_width() {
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
    let pi = Pi::new(json!({}));
    let extra: Vec<String> = (1..=8).map(|i| format!("demo-extra-{i}")).collect();
    let extra: Vec<&str> = extra.iter().map(String::as_str).collect();
    let (dir, store) = clickable_store_with(&extra);
    let long = format!("1.2.0-{}", "a".repeat(300));
    accepted_run(&store, "demo-tool", 1, &long, "1.3.0", t(6));
    let d = desk_on(dir, store, &pi, true).await;
    let (_, html) = d.page("/").await;
    assert!(html.contains(&long), "the long version is shown");
    let script =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser/inventory_basket.mjs");
    let out = tokio::process::Command::new(node)
        .arg(script)
        .arg(&d.base)
        .arg(chromium)
        .arg(DESK_PASSWORD)
        .output()
        .await
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let r: Value = serde_json::from_slice(&out.stdout).unwrap();
    let pages = r["pages"].as_array().unwrap();
    assert_eq!(pages.len(), 6, "{r}");
    let cases = r["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 36, "{r}");
    let mut failed = Vec::new();
    let mut check = |ok: bool, what: &str, at: &Value| {
        if !ok {
            failed.push(format!("{what}: {at}"));
        }
    };
    for p in pages {
        let side = p["width"].as_u64().unwrap() >= 1100;
        check(
            p["openOnLoad"] == side,
            "the panel opens on load only beside the page",
            p,
        );
        check(p["reviewOnLoad"] == true, "Review on top on load", p);
        check(p["ticked"] == true, "a row is ticked", p);
        check(
            p["scrollHeight"].as_u64().unwrap() > p["innerHeight"].as_u64().unwrap() + 200,
            "the page scrolls",
            p,
        );
        check(p["scrollWidth"] == p["clientWidth"], "no overflow", p);
        check(
            p["shortVersionLines"] == 1,
            "a short version on one line",
            p,
        );
        check(
            p["statusInTree"] == 1,
            "the empty status region in the tree",
            p,
        );
        check(p["emptyMsgsHidden"] == 0, "no empty region hidden", p);
        check(
            p["reviewInset"].as_i64().unwrap() <= 18,
            "Review at the basket's end",
            p,
        );
    }
    for c in cases {
        let narrow_open = c["open"] == true && c["width"].as_u64().unwrap() < 1100;
        let reached = !narrow_open || c["at"] == "bottom";
        if reached {
            check(c["basketInView"] == true, "the basket in view", c);
            check(c["meet"] == false, "the basket clear of the panel", c);
        }
        if reached || (c["basketInView"] == true && c["meet"] == false) {
            check(c["review"] == true, "Review on top", c);
            check(c["updateSelected"] == true, "Update selected on top", c);
        }
        check(c["toggle"] == true, "the panel's title bar on top", c);
    }
    let fractional = r["fractional"].as_array().unwrap();
    assert_eq!(fractional.len(), 4, "{r}");
    for f in fractional {
        check(
            f["allEvaluated"] == true,
            "each rule on the boundary evaluated",
            f,
        );
        check(
            f["wideApplies"] != f["narrowApplies"],
            "exactly one layout at a fractional width",
            f,
        );
        if f["width"] == 1099.5 {
            check(f["openOnLoad"] == false, "the panel closed at 1099.5 px", f);
            check(
                f["narrowApplies"] == true,
                "the narrow layout at 1099.5 px, as the panel starts closed",
                f,
            );
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// Review P412 (the P410 Major 5 branch left untested): a batch page the
/// desk no longer serves to this session (here a 404) stops refreshing
/// and says so, shown, at once; its stale *starting* is not shown as
/// current.
#[tokio::test]
async fn a_batch_page_the_desk_no_longer_serves_says_it_stopped_refreshing() {
    let Some(r) = batch_page_follows("gone").await else {
        return;
    };
    assert!(
        r["stale"]
            .as_str()
            .is_some_and(|s| s.contains("stopped refreshing")),
        "{r}"
    );
    assert!(
        r["staleBox"]["width"].as_f64().unwrap() > 1.0
            && r["staleBox"]["height"].as_f64().unwrap() > 1.0,
        "{r}"
    );
    assert_eq!(r["failed"], 1, "{r}");
    assert!(
        r["staleScrollWidth"].as_u64().unwrap() <= r["staleClientWidth"].as_u64().unwrap(),
        "{r}"
    );
}

async fn batch_page_recovers(fault: &str) {
    let Some(r) = batch_page_follows(fault).await else {
        return;
    };
    assert_eq!(r["failed"], if fault == "503" { 3 } else { 0 }, "{r}");
    assert!(
        r["stale"]
            .as_str()
            .is_some_and(|s| s.contains("may be out of date")),
        "{r}"
    );
    assert_eq!(r["staleStateShown"], "starting", "{r}");
    assert!(
        r["staleBox"]["width"].as_f64().unwrap() > 1.0
            && r["staleBox"]["height"].as_f64().unwrap() > 1.0,
        "{r}"
    );
    assert!(
        r["staleScrollWidth"].as_u64().unwrap() <= r["staleClientWidth"].as_u64().unwrap(),
        "{r}"
    );
    assert_eq!(r["statusShown"], false, "{r}");
    assert!(
        !r["status"]
            .as_str()
            .is_some_and(|s| s.contains("may be out of date")),
        "{r}"
    );
}

/// The browser's view of a batch page opened while its item is starting,
/// the item then started, with the page's next refreshes failing as
/// `fault` says: the script's result, once its common checks passed.
/// `None` when the browser test is skipped.
async fn batch_page_follows(fault: &str) -> Option<Value> {
    use tokio::io::AsyncBufReadExt;
    let node = match std::env::var("UD_PLAYWRIGHT_NODE") {
        Ok(n) => n,
        Err(_) => {
            skip::or_fail(
                skip::BROWSER,
                "the browser test",
                "UD_PLAYWRIGHT_NODE does not name a Node runtime with Playwright",
            );
            return None;
        }
    };
    let chromium = std::env::var("UD_CHROMIUM").unwrap_or_else(|_| "/usr/bin/chromium".into());
    let pi = Pi::new(json!({}));
    let (dir, store) = clickable_store();
    let d = desk_on(dir, store, &pi, true).await;
    let batch = d.click(&["demo-agent"]).await;
    let run_id = "5".repeat(32);
    assert_eq!(
        d.store
            .claim_run(&batch, "demo-agent", &run_id, &[], &*d.clock)
            .unwrap(),
        ud_store::RunClaim::Claimed
    );
    let (_, html) = d.page(&format!("/batches/{batch}")).await;
    assert!(
        html.contains(r#"<span class="item-state">starting</span>"#),
        "{html}"
    );
    assert!(html.contains(" data-refresh"), "{html}");
    let script =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser/batch_refresh.mjs");
    let mut child = tokio::process::Command::new(node)
        .arg(script)
        .arg(&d.base)
        .arg(chromium)
        .arg(&batch)
        .arg("demo-agent")
        .arg(DESK_PASSWORD)
        .arg(fault)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut lines = tokio::io::BufReader::new(child.stdout.take().unwrap()).lines();
    let opened = tokio::time::timeout(Duration::from_secs(60), lines.next_line())
        .await
        .expect("the page opened")
        .unwrap();
    assert_eq!(opened.as_deref(), Some("opened"));
    assert!(matches!(
        d.store
            .start_run(&run_id, chrono::Duration::hours(1), &*d.clock)
            .unwrap(),
        ud_store::RunStart::Started { .. }
    ));
    let line = tokio::time::timeout(Duration::from_secs(120), lines.next_line())
        .await
        .expect("the item's Stop appeared")
        .unwrap()
        .unwrap_or_default();
    let out = child.wait_with_output().await.unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let r: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(r["startedAs"], "starting", "{r}");
    assert_eq!(r["stopAtOpen"], 0, "{r}");
    if fault == "gone" {
        assert!(
            d.store
                .end_run(&run_id, run::STOPPED, "test", d.clock.now_utc())
                .unwrap()
        );
        return Some(r);
    }
    assert_ne!(r["runningAs"], "starting", "{r}");
    assert_eq!(r["afterStop"], "stopping", "{r}");
    assert_eq!(r["focused"], format!("/batches/{batch}/stop"), "{r}");
    assert!(
        r["status"]
            .as_str()
            .is_some_and(|s| s.contains("demo-agent")),
        "{r}"
    );
    assert!(
        r["scrollWidth"].as_u64().unwrap() <= r["clientWidth"].as_u64().unwrap(),
        "{r}"
    );
    assert!(
        d.run_of(&batch, "demo-agent")
            .unwrap()
            .stop_requested_at
            .is_some()
    );
    assert!(
        d.store
            .end_run(&run_id, run::STOPPED, "test", d.clock.now_utc())
            .unwrap()
    );
    let (_, html) = d.page(&format!("/batches/{batch}")).await;
    assert!(!html.contains(" data-refresh"), "{html}");
    Some(r)
}
