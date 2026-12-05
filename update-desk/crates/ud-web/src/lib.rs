//! Update Desk owner web interface (DESIGN 9, 11, 14.13): sessions (made
//! automatically without a password, by signing in with one, or by a
//! trusted proxy), CSRF/Origin/Fetch-Metadata checks and server-rendered
//! pages. The tool router for the assistant is a separate type (Task 16);
//! nothing here is reachable without an owner session except login.
//! Without a password the desk is for viewing only (owner decision 52),
//! and every request must name one of the desk's own hosts (audit A-M1).

mod assistant;
pub mod auth;
mod body;
mod command_checks;
mod csrf;
mod errors;
mod pi_runs;
pub mod proxy;
mod request_keys;
pub mod routes;
mod scheduled;
mod secrets;
mod sse;
mod view;
mod view_batches;
mod view_updates;

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::middleware;
use axum::routing::{get, post, put};
use ud_adapters::fetch::HttpFetch;
use ud_adapters::transport::{FixedEnv, SshTransport, Transport};
use ud_adapters::upstream::Endpoints;
use ud_core::clock::Clock;
use ud_store::Store;

pub use assistant::{Gates, PanelOptions};
pub use auth::{OwnerSession, RecentAuth};
pub use errors::WebError;
pub use pi_runs::{DeskHosts, PiRuns, start_pi_runs};
pub use proxy::{ProxyAuth, ProxyAuthConfig, ProxyConfigError, REFUSAL_HEADER, load_secret};
pub use request_keys::RequestKeyError;
pub use scheduled::ScheduledChecks;
pub use secrets::{CatalogTextError, SecretHome, check_catalog_import};
pub use sse::StreamBounds;

/// How the owner reaches this instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebConfig {
    /// The exact origin browsers use, for example `http://127.0.0.1:7465`.
    /// Mutating requests must carry it in `Origin`.
    pub origin: String,
    /// Served over HTTPS: cookies get `Secure` and the `__Host-` prefix.
    pub secure_cookies: bool,
}

/// What "Run check now" needs.
pub struct Checks {
    pub transport: Arc<dyn Transport>,
    pub fetch: Arc<dyn HttpFetch>,
    /// Documentation lookup (`ReqwestFetch::for_docs`).
    pub docs: Arc<dyn HttpFetch>,
    pub endpoints: Endpoints,
    pub env: FixedEnv,
    pub probe_timeout: Duration,
}

pub(crate) struct Inner {
    pub store: Arc<Store>,
    pub clock: Arc<dyn Clock>,
    pub config: WebConfig,
    pub checks: Option<Checks>,
    pub throttle: Mutex<auth::Throttle>,
    /// Automatic sessions issued this minute (DESIGN 14.13).
    pub issuance: Mutex<auth::Issuance>,
    /// One check at a time: the owner's, the scheduler's and the
    /// assistant's re-checks take this same flag ([`AppState::tool_deps`]).
    pub check_running: Arc<AtomicBool>,
    /// The process's re-check budget, shared by every launch.
    pub recheck_budget: Arc<Mutex<ud_assistant::tools::RecheckBudget>>,
    /// The supervisor of assistant-supervised batches (DESIGN 5.3), made on
    /// first use, once the state is complete.
    pub supervisor: std::sync::OnceLock<Arc<ud_exec::Supervisor>>,
    /// SSH for host-key enrollment; `None` when SSH is unavailable.
    pub enroll: Option<SshTransport>,
    /// The read helper builds shipped with the desk (DESIGN 3.7.0).
    pub helpers: Option<ud_adapters::helper::HelperBuilds>,
    /// The release root wrapper each host's install bundle offers (PLAN
    /// Task 27 Part E), read once at start, or why it was refused; `None`
    /// when there is none.
    pub root_wrapper: Option<
        Result<
            ud_adapters::wrapper_release::ReleaseWrapper,
            ud_adapters::wrapper_release::ReleaseError,
        >,
    >,
    /// The release account helper each host's install bundle offers beside
    /// the wrapper (PLAN Task 28 Part B2b), read once at start, or why it
    /// was refused; `None` when there is none.
    pub account_helper: Option<
        Result<
            ud_adapters::xfer_release::ReleaseHelper,
            ud_adapters::wrapper_release::ReleaseError,
        >,
    >,
    /// `serve --pi-updates` (PLAN M8): the card checker's HTTPS client.
    /// With it, version-2 suggestions and hand edits go through the checker
    /// and scheduled checks re-check version-2 cards; without it, nothing
    /// changes.
    pub pi_updates: Option<Arc<ud_adapters::checker_fetch::CheckerHttp>>,
    /// How clicked items run (PLAN Task 28 Part C2); `None`: nothing runs
    /// them.
    pub pi_runs: Option<PiRuns>,
    /// Wakes the dispatch of clicked batches ([`start_pi_runs`]).
    pub dispatch: tokio::sync::Notify,
    /// Why clicked items wait, when Pi cannot run updates now.
    pub dispatch_waiting: Mutex<Option<String>>,
    pub pending: Mutex<HashMap<String, routes::monitoring::PendingEnroll>>,
    /// Serializes host edits with the publication of enrollment results.
    /// The value is the host-edit generation: every host edit or delete
    /// increments it, and enrollment results publish only under the
    /// generation they started in.
    pub host_ops: Mutex<u64>,
    /// Moves with every change a capability record is built from (PLAN
    /// Task 27, review P142-C1/C2): each record written, each discovery
    /// settings save, each key enrolment. Changed and compared only while
    /// `host_ops` is held, so a re-check or an enrolment that started
    /// before a change cannot publish what it read before it.
    pub capability_ops: std::sync::atomic::AtomicU64,
    /// Per host, moves with each machine identity recorded for it. Changed
    /// and compared only while `host_ops` is held, so a failed re-check
    /// leaves a newer identity of the same host alone, and nothing about
    /// another host stops it marking its own machine unknown.
    pub machine_ops: Mutex<HashMap<String, u64>>,
    /// Every exit's redactor (DESIGN 9.4). Saved keys join it before they
    /// are stored, and at start (Task 14).
    pub redactor: Arc<ud_core::redact::Redactor>,
    /// Trusted-proxy authentication (DESIGN 9.5), when configured.
    pub proxy: Option<Arc<ProxyAuth>>,
    /// The names a request may be sent to without `--auth proxy` (audit
    /// A-M1): the origin's host and, from [`AppState::with_bind`], the
    /// bound address.
    pub hosts: Vec<String>,
    /// Where API keys are kept, and which redactor generation each has.
    pub keys: secrets::KeyStore,
    /// Each new configuration revision, for running assistant sessions to
    /// stop on (DESIGN 6.4).
    pub settings_events: tokio::sync::broadcast::Sender<i64>,
    /// How Pi is launched; `None` when Pi was not found at start.
    pub assistant: Option<AssistantLaunch>,
    /// One connection test at a time (DESIGN 6.7).
    pub conntest_running: Arc<AtomicBool>,
    /// The last connection test whose revision was current when it ended
    /// (DESIGN 6.4).
    pub last_test: Mutex<Option<ud_assistant::conntest::TestResult>>,
    /// The assistant panel's bounds (PLAN Task 19).
    pub panel: assistant::PanelOptions,
    /// The panel's browser connections.
    pub(crate) hub: sse::Hub,
    /// The assistant session, if one runs.
    pub(crate) sessions: assistant::Sessions,
}

/// Where Pi, Node and the extension are, and the deadlines launches use
/// (DESIGN 7.3, 7.5, 6.7).
#[derive(Clone)]
pub struct AssistantLaunch {
    pub paths: ud_assistant::launch::LaunchPaths,
    pub rpc: ud_assistant::rpc::RpcOptions,
    pub startup: ud_assistant::startup::StartupOptions,
    pub conntest: ud_assistant::conntest::ConnTestOptions,
}

impl AssistantLaunch {
    /// `paths` with the default deadlines.
    pub fn new(paths: ud_assistant::launch::LaunchPaths) -> AssistantLaunch {
        AssistantLaunch {
            paths,
            rpc: Default::default(),
            startup: Default::default(),
            conntest: Default::default(),
        }
    }

    /// Finds Pi and Node at start (DESIGN 7.3): `pi` as given, or the
    /// first executable `pi` on `path`, resolved through symlinks; Node's
    /// directory as given, or the `PATH` directory holding the first
    /// executable `node`. Launches keep their state in `state_dir`. The
    /// extension is `extension` as given, or `pi-extension/index.ts` beside
    /// the running program; without one, only connection tests launch
    /// (the panel says why). Says what is missing otherwise.
    pub fn find(
        pi: Option<PathBuf>,
        node_dir: Option<PathBuf>,
        extension: Option<PathBuf>,
        path: Option<&std::ffi::OsStr>,
        state_dir: &std::path::Path,
    ) -> Result<AssistantLaunch, String> {
        let on_path = |name: &str| {
            std::env::split_paths(path.unwrap_or_default())
                .filter(|d| d.is_absolute())
                .map(|d| d.join(name))
                .find(|p| executable(p))
        };
        let pi = match pi {
            Some(p) => p,
            None => on_path("pi").ok_or("pi was not found on PATH; use --pi")?,
        };
        let pi = std::fs::canonicalize(&pi).map_err(|e| format!("{}: {e}", pi.display()))?;
        if !executable(&pi) {
            return Err(format!("{} is not executable", pi.display()));
        }
        let node_dir = match node_dir {
            Some(d) => d,
            None => on_path("node")
                .and_then(|n| n.parent().map(std::path::Path::to_path_buf))
                .ok_or("node was not found on PATH; use --node-dir")?,
        };
        let extension = match extension {
            Some(e) => {
                let e =
                    std::fs::canonicalize(&e).map_err(|err| format!("{}: {err}", e.display()))?;
                if !e.is_file() {
                    return Err(format!("{} is not a file", e.display()));
                }
                e
            }
            None => std::env::current_exe()
                .ok()
                .and_then(|exe| exe.parent().map(|d| d.join("pi-extension/index.ts")))
                .and_then(|e| std::fs::canonicalize(e).ok())
                .filter(|e| e.is_file())
                .unwrap_or_default(),
        };
        Ok(AssistantLaunch::new(ud_assistant::launch::LaunchPaths {
            state_dir: state_dir.to_path_buf(),
            pi,
            node_dir: Some(node_dir),
            extension,
        }))
    }
}

fn executable(p: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// Removes launch directories a previous run left (DESIGN 7.3). Call at
/// start, before anything launches. Returns how many were removed.
pub fn remove_stale_launches(state_dir: &std::path::Path) -> usize {
    ud_assistant::launch::remove_stale_launches(state_dir)
}

#[derive(Clone)]
pub struct AppState(pub(crate) Arc<Inner>);

impl AppState {
    pub fn new(
        store: Arc<Store>,
        clock: Arc<dyn Clock>,
        config: WebConfig,
        checks: Option<Checks>,
    ) -> Self {
        let redactor = Arc::new(ud_core::redact::Redactor::new(clock.clone()));
        let hosts = proxy::origin_authority(&config.origin)
            .into_iter()
            .collect();
        AppState(Arc::new(Inner {
            redactor,
            proxy: None,
            hosts,
            store,
            clock,
            config,
            checks,
            throttle: Mutex::new(auth::Throttle::default()),
            issuance: Mutex::new(auth::Issuance::default()),
            check_running: Arc::new(AtomicBool::new(false)),
            recheck_budget: Arc::default(),
            supervisor: std::sync::OnceLock::new(),
            enroll: None,
            helpers: None,
            root_wrapper: None,
            account_helper: None,
            pi_updates: None,
            pi_runs: None,
            dispatch: tokio::sync::Notify::new(),
            dispatch_waiting: Mutex::new(None),
            pending: Mutex::new(HashMap::new()),
            host_ops: Mutex::new(0),
            capability_ops: std::sync::atomic::AtomicU64::new(0),
            machine_ops: Mutex::new(HashMap::new()),
            keys: secrets::KeyStore::new(SecretHome::None),
            settings_events: tokio::sync::broadcast::channel(16).0,
            assistant: None,
            conntest_running: Arc::new(AtomicBool::new(false)),
            last_test: Mutex::new(None),
            panel: assistant::PanelOptions::default(),
            hub: sse::Hub::new(sse::StreamBounds::default()),
            sessions: assistant::Sessions::default(),
        }))
    }

    /// What an assistant launch's tools work with (PLAN Task 17): this
    /// state's store, clock, redactor and checks, the owner's check flag and
    /// the process's re-check budget.
    pub fn tool_deps(&self) -> ud_assistant::tools::ToolDeps {
        let i = &self.0;
        ud_assistant::tools::ToolDeps {
            root_signer: Some(Arc::new(self.clone())),
            store: i.store.clone(),
            clock: i.clock.clone(),
            redactor: i.redactor.clone(),
            checks: i.checks.as_ref().map(|c| ud_assistant::tools::ToolChecks {
                transport: c.transport.clone(),
                fetch: c.fetch.clone(),
                docs: c.docs.clone(),
                endpoints: c.endpoints.clone(),
                env: c.env.clone(),
                probe_timeout: c.probe_timeout,
            }),
            check_gate: i.check_running.clone(),
            budget: i.recheck_budget.clone(),
            supervisor: self.supervisor(),
            pi_updates: i.pi_updates.clone(),
        }
    }

    /// The desk's one supervisor of assistant-supervised batches; `None`
    /// when updating is not configured.
    pub fn supervisor(&self) -> Option<Arc<ud_exec::Supervisor>> {
        let i = &self.0;
        let c = i.checks.as_ref()?;
        Some(
            i.supervisor
                .get_or_init(|| {
                    let redactor = i.redactor.clone();
                    ud_exec::Supervisor::new(ud_exec::SupervisorConfig {
                        store: i.store.clone(),
                        transport: c.transport.clone(),
                        fetch: c.fetch.clone(),
                        endpoints: c.endpoints.clone(),
                        clock: i.clock.clone(),
                        redact: Arc::new(move |s: &str| redactor.redact(s)),
                        step_timeout: STEP_TIMEOUT,
                        probe_timeout: c.probe_timeout,
                        lease: EXEC_LEASE,
                    })
                })
                .clone(),
        )
    }

    /// Runs the supervision sweep every minute, whatever the assistant
    /// does (DESIGN 5.3 point 8): items lapsed between steps settle, and
    /// failed units are cleaned up.
    pub fn spawn_supervision_sweep(&self) -> Option<tokio::task::JoinHandle<()>> {
        let sv = self.supervisor()?;
        Some(tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(60));
            loop {
                tick.tick().await;
                if let Err(e) = sv.sweep().await {
                    tracing::error!(error = %e, "the supervision sweep failed");
                }
            }
        }))
    }

    /// Keeps API keys in `home`. Call before the state is shared.
    pub fn with_secrets(mut self, home: SecretHome) -> Self {
        self.configuring().keys = secrets::KeyStore::new(home);
        self
    }

    /// Adds every key the store may still hold to the redactor. Call at
    /// start, after [`AppState::with_redactor`]. Returns how many could not
    /// be read.
    pub fn load_saved_keys(&self) -> usize {
        let _ops = self.0.keys.exclusive();
        self.0
            .keys
            .sync(&self.0.store, &self.0.redactor, self.0.clock.now_utc())
    }

    /// Finishes credential operations a previous run left unfinished
    /// (DESIGN 6.5). Call at start, after [`AppState::load_saved_keys`].
    /// Returns how many are still pending.
    pub fn reconcile_keys(&self) -> Result<usize, String> {
        let _ops = self.0.keys.exclusive();
        let db = &self.0.store;
        let store = self
            .0
            .keys
            .get(db, false, self.0.clock.now_utc())
            .ok()
            .flatten();
        let stores: Vec<&dyn ud_secrets::SecretStore> = store.as_deref().into_iter().collect();
        let done = ud_secrets::ops::reconcile(&stores, &db.credential_journal());
        self.0
            .keys
            .sync(db, &self.0.redactor, self.0.clock.now_utc());
        let done = done.map_err(|e| e.to_string())?;
        Ok(done
            .iter()
            .filter(|(_, r)| matches!(r, ud_secrets::ops::Reconciled::StillPending(_)))
            .count())
    }

    /// New configuration revisions, as they are saved.
    pub fn subscribe_settings(&self) -> tokio::sync::broadcast::Receiver<i64> {
        self.0.settings_events.subscribe()
    }

    /// Enables host-key enrollment through a compatibility-checked `ssh`.
    /// Call before the state is shared.
    pub fn with_enrollment(mut self, ssh: SshTransport) -> Self {
        self.configuring().enroll = Some(ssh);
        self
    }

    /// Turns on `--pi-updates` (PLAN M8) with the checker's client. Call
    /// before the state is shared.
    pub fn with_pi_updates(mut self, http: ud_adapters::checker_fetch::CheckerHttp) -> Self {
        self.configuring().pi_updates = Some(Arc::new(http));
        self
    }

    /// The state while it is configured, before it is shared. A
    /// configuration builder called once the state is shared would be
    /// skipped, so it stops the desk instead.
    fn configuring(&mut self) -> &mut Inner {
        Arc::get_mut(&mut self.0)
            .expect("a configuration builder was called after the desk's state was shared")
    }

    /// Whether the desk runs with `--pi-updates`.
    pub fn pi_updates(&self) -> bool {
        self.0.pi_updates.is_some()
    }

    /// Runs clicked items with `runs` (PLAN Task 28 Part C2), once
    /// [`start_pi_runs`] starts the dispatch. Call before the state is
    /// shared.
    pub fn with_pi_runs(mut self, runs: PiRuns) -> Self {
        self.configuring().pi_runs = Some(runs);
        self
    }

    /// [`AppState::with_pi_runs`] with the product's hosts
    /// ([`DeskHosts`]: a transport pinned to the click snapshot's host
    /// key). Call after [`AppState::with_pi_updates`] and
    /// [`AppState::with_enrollment`], before the state is shared; without
    /// `--pi-updates` or checks it changes nothing.
    pub fn with_desk_pi_runs(self) -> Self {
        match DeskHosts::of(&self) {
            Some(h) => {
                let signer = h.signer_cell();
                let state = self.with_pi_runs(PiRuns::new(Arc::new(h)));
                let _ = signer.set(Arc::downgrade(&state.0));
                state
            }
            None => self,
        }
    }

    /// Lets the owner stage the read helper from `builds` (DESIGN 3.7.0).
    /// Call before the state is shared.
    pub fn with_helpers(mut self, builds: ud_adapters::helper::HelperBuilds) -> Self {
        self.configuring().helpers = Some(builds);
        self
    }

    /// Offers `wrapper` (or says why it was refused) in each host's
    /// install bundle (PLAN Task 27 Part E). Call before the state is
    /// shared.
    ///
    /// A usable wrapper also becomes the desk's trusted release (review
    /// P194-C1, [`ud_store::Store::trust_wrapper_release`]): its SHA-256,
    /// with the desk's own version, since the release is built from the
    /// same source and only the hash decides. A release with another
    /// SHA-256 than the one trusted before replaces it, withdrawing trust
    /// from hosts that have the earlier one; that is logged and shown on
    /// the install pages. A refused wrapper, or none, keeps the trusted
    /// release as it was. Fails only when the store cannot keep it.
    pub fn with_root_wrapper(
        mut self,
        wrapper: Result<
            ud_adapters::wrapper_release::ReleaseWrapper,
            ud_adapters::wrapper_release::ReleaseError,
        >,
    ) -> Result<Self, ud_store::StoreError> {
        if let Ok(w) = &wrapper {
            let release = ud_core::enrolment::WrapperInstall {
                version: ud_core::plan::APP_BUILD.to_owned(),
                sha256: w.sha256().to_owned(),
            };
            let now = self.0.clock.now_utc();
            match self.0.store.trust_wrapper_release(&release, now)? {
                ud_store::TrustChange::Unchanged => {}
                ud_store::TrustChange::First => {
                    tracing::info!(sha256 = %release.sha256, "the root wrapper release is trusted");
                }
                ud_store::TrustChange::Replaced {
                    previous,
                    withdrawn,
                } => tracing::warn!(
                    sha256 = %release.sha256,
                    previous = %previous.sha256,
                    hosts = withdrawn.len(),
                    "a new root wrapper release replaces the trusted one; hosts with the \
                     previous one are monitor only for root actions until it is installed again"
                ),
            }
        }
        self.configuring().root_wrapper = Some(wrapper);
        Ok(self)
    }

    /// Offers `helper` (or says why it was refused) in each host's install
    /// bundle beside the wrapper (PLAN Task 28 Part B2b). Call before the
    /// state is shared, and before [`AppState::with_desk_pi_runs`].
    ///
    /// A usable helper also becomes the desk's trusted account helper
    /// release ([`ud_store::Store::trust_xfer_release`]), as the wrapper's
    /// does: its SHA-256, with the desk's own version. One with another
    /// SHA-256 than the one trusted before replaces it, which is logged and
    /// shown on the install pages: a user-level item on a host with the
    /// earlier one ends *not started* until the install command is run
    /// again. A refused helper, or none, keeps the trusted release as it
    /// was. Fails only when the store cannot keep it.
    pub fn with_account_helper(
        mut self,
        helper: Result<
            ud_adapters::xfer_release::ReleaseHelper,
            ud_adapters::wrapper_release::ReleaseError,
        >,
    ) -> Result<Self, ud_store::StoreError> {
        if let Ok(h) = &helper {
            let release = ud_core::enrolment::WrapperInstall {
                version: ud_core::plan::APP_BUILD.to_owned(),
                sha256: h.sha256().to_owned(),
            };
            let now = self.0.clock.now_utc();
            match self.0.store.trust_xfer_release(&release, now)? {
                ud_store::TrustChange::Unchanged => {}
                ud_store::TrustChange::First => {
                    tracing::info!(sha256 = %release.sha256, "the account helper release is trusted");
                }
                ud_store::TrustChange::Replaced { previous, .. } => tracing::warn!(
                    sha256 = %release.sha256,
                    previous = %previous.sha256,
                    "a new account helper release replaces the trusted one; user-level items on \
                     hosts with the previous one do not start until it is installed again"
                ),
            }
        }
        self.configuring().account_helper = Some(helper);
        Ok(self)
    }

    /// Launches Pi with `launch` (connection tests, assistant sessions).
    /// Call before the state is shared.
    pub fn with_assistant(mut self, launch: AssistantLaunch) -> Self {
        self.configuring().assistant = Some(launch);
        self
    }

    /// The assistant panel's bounds, instead of DESIGN's. Call before the
    /// state is shared.
    pub fn with_panel(mut self, panel: assistant::PanelOptions) -> Self {
        {
            let inner = self.configuring();
            inner.hub = sse::Hub::new(panel.stream);
            inner.panel = panel;
        }
        self
    }

    /// How many browsers have the assistant panel's event stream open.
    pub fn assistant_connections(&self) -> usize {
        self.0.hub.connections()
    }

    /// Whether a connection test is running.
    pub fn conntest_running(&self) -> bool {
        self.0
            .conntest_running
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn store(&self) -> &Store {
        &self.0.store
    }

    /// The shared redactor.
    pub fn redactor(&self) -> &Arc<ud_core::redact::Redactor> {
        &self.0.redactor
    }

    /// Uses `redactor` (the process's, which also redacts the log). Call
    /// before the state is shared.
    /// Authenticates the owner through a trusted proxy (DESIGN 9.5).
    /// Stored sessions made by password or for another owner are deleted.
    /// How the owner signs in, as configured at start (DESIGN 9.5, 14.13):
    /// behind a trusted proxy, that proxy's owner; otherwise `password`
    /// when a password is stored, else `open`. Sessions made under any
    /// other realm end. Call before the state is shared.
    pub fn with_auth(self, proxy: Option<ProxyAuth>) -> Result<Self, WebError> {
        match proxy {
            Some(p) => self.with_proxy(p),
            None => {
                let realm = if self.0.store.owner_exists()? {
                    "password"
                } else {
                    "open"
                };
                self.0.store.bind_session_realm(realm)?;
                Ok(self)
            }
        }
    }

    /// Accepts requests sent to the bound address `bind` too (audit A-M1),
    /// unless it is the unspecified address, which no request names. Call
    /// before the state is shared.
    pub fn with_bind(mut self, bind: SocketAddr) -> Self {
        if !bind.ip().is_unspecified() {
            self.configuring().hosts.push(bind.to_string());
        }
        self
    }

    /// Makes the one-time setup code (owner decision 62) when the desk has
    /// no password and no proxy signs the owner in, valid for 30 minutes
    /// and replacing any earlier one. The caller prints it in the startup
    /// output, and nowhere else. `None` in the other modes.
    pub fn issue_setup_code(&self) -> Result<Option<String>, WebError> {
        auth::issue_setup_code(self)
    }

    /// Whether the desk has no password and no proxy sign-in: it is then
    /// for viewing only (owner decision 52).
    pub fn view_only(&self) -> Result<bool, WebError> {
        Ok(auth::mode(self)? == auth::Mode::Open)
    }

    pub fn with_proxy(mut self, proxy: ProxyAuth) -> Result<Self, WebError> {
        self.0.store.bind_session_realm(&proxy.realm())?;
        match Arc::get_mut(&mut self.0) {
            Some(inner) => inner.proxy = Some(Arc::new(proxy)),
            None => return Err(WebError::Internal("state already shared".into())),
        }
        Ok(self)
    }

    pub fn with_redactor(mut self, redactor: Arc<ud_core::redact::Redactor>) -> Self {
        self.configuring().redactor = redactor;
        self
    }

    /// Runs an approved batch in the background with the configured
    /// transport (DESIGN 5). Returns `false` when updating is not
    /// configured on this installation.
    pub fn spawn_batch(&self, batch_id: String) -> bool {
        let Some(checks) = self.0.checks.as_ref() else {
            return false;
        };
        let (transport, fetch, endpoints, probe_timeout) = (
            checks.transport.clone(),
            checks.fetch.clone(),
            checks.endpoints.clone(),
            checks.probe_timeout,
        );
        let (store, clock) = (self.0.store.clone(), self.0.clock.clone());
        let redactor = self.0.redactor.clone();
        tokio::spawn(async move {
            let redact = |s: &str| redactor.redact(s);
            let ctx = exec_context(
                &store,
                &*transport,
                &*fetch,
                &endpoints,
                &*clock,
                &redact,
                probe_timeout,
            );
            if let Err(e) = ud_exec::run_batch(&ctx, &batch_id).await {
                tracing::error!(batch = %batch_id, error = %e, "batch run failed");
            }
        });
        true
    }

    /// Enrollments waiting for the owner's confirmation.
    pub fn pending_enrollments(&self) -> usize {
        self.0
            .pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .len()
    }
}

/// How long one update step may run before its outcome counts as unknown
/// (DESIGN 5.2: a timeout is `uncertain`, never `step_failed`).
pub const STEP_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// The executor's claim lease, renewed while it works on an item.
const EXEC_LEASE: Duration = Duration::from_secs(120);

/// The executor context for the server's handles.
pub fn exec_context<'a>(
    store: &'a Store,
    transport: &'a dyn Transport,
    fetch: &'a dyn HttpFetch,
    endpoints: &'a Endpoints,
    clock: &'a dyn Clock,
    redact: &'a (dyn Fn(&str) -> String + Send + Sync),
    probe_timeout: Duration,
) -> ud_exec::ExecContext<'a> {
    ud_exec::ExecContext {
        store,
        transport,
        fetch,
        endpoints,
        clock,
        redact,
        step_timeout: STEP_TIMEOUT,
        probe_timeout,
        lease: EXEC_LEASE,
        poll: Duration::from_secs(2),
    }
}

/// Every owner-facing route. Mutating requests pass the CSRF guard; pages
/// get security headers; requests are logged by method and route only.
pub fn owner_router(state: AppState) -> Router {
    Router::new()
        .route("/", get(routes::inventory::page))
        .route("/batches", get(routes::batches::list))
        .route("/batches/{id}", get(routes::batches::page))
        .route("/review/{plan_id}", get(routes::review::page))
        .route("/api/review", post(routes::review::render))
        .route("/api/drafts/{id}/review", post(routes::review::open_draft))
        .route(
            "/api/drafts/{id}/dismiss",
            post(routes::review::dismiss_draft),
        )
        .route(
            "/api/review/{plan_id}/approve",
            post(routes::review::approve),
        )
        .route(
            "/api/records/{id}/accept-major",
            post(routes::review::accept_major),
        )
        .route("/api/batches/{id}/stop", post(routes::batches::stop))
        .route("/api/batches/{id}/start", post(routes::batches::start))
        .route(
            "/api/batches/{id}/supervise",
            post(routes::batches::supervise),
        )
        .route(
            "/api/batches/{id}/items/{item}/accept",
            post(routes::batches::accept_item),
        )
        .route("/api/holds/{hold}/check", post(routes::batches::check))
        .route("/api/holds/{hold}/lift", post(routes::batches::lift))
        .route("/api/holds/{hold}/restore", post(routes::batches::restore))
        .route("/api/holds/{hold}/accept", post(routes::batches::accept))
        .route(
            "/api/records/{id}/restore",
            post(routes::batches::restore_row),
        )
        .route("/monitoring", get(routes::monitoring::page))
        .route("/settings", get(routes::settings::page))
        .route(
            "/api/settings/assistant",
            get(routes::settings::get_settings).put(routes::settings::save_settings),
        )
        .route(
            "/api/settings/assistant/configure",
            post(routes::settings::configure),
        )
        .route(
            "/api/settings/assistant/key",
            put(routes::settings::replace_key).delete(routes::settings::delete_key),
        )
        .route(
            "/api/settings/assistant/key/retry",
            post(routes::settings::retry),
        )
        .route(
            "/api/settings/assistant/check",
            post(routes::settings::check),
        )
        .route("/api/settings/assistant/test", post(routes::settings::test))
        .route(
            "/api/discovery/hosts/{id}",
            get(routes::discovery::get_host).put(routes::discovery::put_host),
        )
        .route(
            "/api/discovery/hosts/{id}/sessions",
            get(routes::discovery::host_sessions),
        )
        .route("/api/discovery/sessions", post(routes::discovery::start))
        .route(
            "/api/discovery/sessions/{id}",
            get(routes::discovery::get_session),
        )
        .route(
            "/api/discovery/sessions/{id}/consents",
            post(routes::discovery::consent),
        )
        .route(
            "/api/discovery/sessions/{id}/resources",
            post(routes::discovery::add_resource),
        )
        .route(
            "/api/discovery/sessions/{id}/end",
            post(routes::discovery::end),
        )
        .route("/api/assistant/message", post(routes::assistant::message))
        .route("/api/assistant/stop", post(routes::assistant::stop))
        .route("/api/assistant/end", post(routes::assistant::end))
        .route(
            "/api/assistant/transcript",
            get(routes::assistant::transcript),
        )
        .route("/api/assistant/stream", get(routes::assistant::stream))
        .route("/login", get(auth::login_page).post(auth::login_submit))
        .route("/logout", post(auth::logout))
        .route("/api/status", get(routes::inventory::status))
        .route("/api/checks/run", post(routes::inventory::run_check_now))
        .route(
            "/api/records/{id}/recheck",
            post(routes::inventory::recheck_card),
        )
        .route("/updates", post(routes::updates::click))
        .route("/updates/system", post(routes::updates::click_system))
        .route(
            "/batches/{id}/items/{item}/stop",
            post(routes::updates::stop_item),
        )
        .route("/batches/{id}/stop", post(routes::updates::stop_batch))
        .route("/api/reauth", post(auth::reauth))
        .route("/api/auth/password", post(auth::set_password))
        .route("/api/auth/password/remove", post(auth::remove_password))
        .route("/api/scope", post(routes::monitoring::save_scope))
        .route("/api/schedule", post(routes::monitoring::save_schedule))
        .route("/api/hosts", post(routes::monitoring::upsert_host))
        .route(
            "/api/hosts/{id}/delete",
            post(routes::monitoring::delete_host),
        )
        .route(
            "/api/hosts/{id}/enroll",
            post(routes::monitoring::enroll_fetch),
        )
        .route(
            "/api/hosts/{id}/enroll/confirm",
            post(routes::monitoring::enroll_confirm),
        )
        .route(
            "/api/hosts/{id}/identity",
            post(routes::monitoring::check_identity),
        )
        .route(
            "/api/hosts/{id}/capability",
            post(routes::monitoring::recheck_capability),
        )
        .route(
            "/api/hosts/{id}/read-helper",
            post(routes::monitoring::stage_read_helper),
        )
        .route(
            "/hosts/{id}/install",
            get(routes::install::page).post(routes::install::create),
        )
        .route(
            "/hosts/{id}/user-storage",
            post(routes::install::set_user_storage),
        )
        .route(
            "/hosts/{id}/install/ud-root",
            get(routes::install::wrapper_file),
        )
        .route(
            "/hosts/{id}/install/ud-xfer",
            get(routes::install::helper_file),
        )
        .route(
            "/hosts/{id}/install/script",
            get(routes::install::script_file),
        )
        .route(
            "/api/hosts/{id}/discover",
            post(routes::monitoring::discover),
        )
        .route(
            "/api/suggestions/{id}/accept",
            post(routes::monitoring::accept_suggestion),
        )
        .route(
            "/api/suggestions/{id}/dismiss",
            post(routes::monitoring::dismiss_suggestion),
        )
        .route(
            "/api/hosts/{id}/reset-notice/dismiss",
            post(routes::monitoring::dismiss_reset_notice),
        )
        .route(
            "/api/suggestions/{id}/commands/{cid}/trust",
            post(routes::monitoring::trust_proposed_command),
        )
        .route(
            "/api/records/{id}/steps/{sid}/attest",
            post(routes::monitoring::attest_pair),
        )
        .route("/api/records", post(routes::monitoring::upsert_record))
        .route(
            "/api/records/{id}/delete",
            post(routes::monitoring::delete_record),
        )
        .route(
            "/api/records/{id}/retire",
            post(routes::monitoring::retire_record),
        )
        .route(
            "/api/records/{id}/custom-command",
            post(routes::monitoring::set_custom_command),
        )
        .route(
            "/api/records/{id}/approvals",
            post(routes::approvals::approve),
        )
        .route(
            "/api/records/{id}/approvals/withdraw",
            post(routes::approvals::withdraw),
        )
        .route("/static/app.css", get(routes::assets::css))
        .route("/static/app.js", get(routes::assets::js))
        .route("/static/panel.js", get(routes::assets::panel_js))
        .route("/static/discovery.js", get(routes::assets::discovery_js))
        .route("/favicon.ico", get(routes::assets::no_icon))
        .route_layer(middleware::from_fn(errors::note_route))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            errors::redact_error_messages,
        ))
        // Inside the CSRF guard: without a password, a change that passed
        // it is still refused unless it is on the short list (owner
        // decision 52).
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth::view_only_gate,
        ))
        .layer(middleware::from_fn_with_state(state.clone(), csrf::guard))
        // Outside the CSRF guard: a first page visit without a password
        // gets its session before anything else (DESIGN 14.13).
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth::open_gate,
        ))
        // Before any session is made: only the desk's own names (audit
        // A-M1).
        .layer(middleware::from_fn_with_state(
            state.clone(),
            proxy::host_gate,
        ))
        .layer(middleware::from_fn(errors::security_headers))
        .layer(middleware::from_fn(errors::log_request))
        .with_state(state)
}

/// The served application: the owner router, behind the trusted-proxy
/// checks when configured. It needs `ConnectInfo<SocketAddr>`.
pub fn app(state: AppState, proxy: Option<TrustedProxy>) -> Router {
    let gated = state.0.proxy.is_some();
    let router = owner_router(state.clone());
    if gated {
        // Outermost, so nothing runs before authentication (DESIGN 9.5
        // step 2); its refusals still get the security headers.
        router
            .layer(middleware::from_fn_with_state(state, proxy::gate))
            .layer(middleware::from_fn(errors::security_headers))
    } else if let Some(p) = proxy {
        router.layer(middleware::from_fn(move |req, next| {
            errors::only_from(p.peers.clone(), req, next)
        }))
    } else {
        router
    }
}

/// Built-in TLS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tls {
    None,
    Files { cert: PathBuf, key: PathBuf },
}

/// Trusted reverse-proxy mode (DESIGN 9.1, opt-in). Connections are
/// accepted only from `peers`. Without [`AppState::with_proxy`] the owner
/// still signs in with the password; with it, the proxy authenticates the
/// owner (DESIGN 9.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedProxy {
    pub peers: Vec<IpAddr>,
}

impl TrustedProxy {
    pub fn one(addr: IpAddr) -> TrustedProxy {
        TrustedProxy { peers: vec![addr] }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ServeError {
    #[error("TLS configuration: {0}")]
    Tls(String),
    #[error("public origin: {0}")]
    Origin(String),
    #[error("server: {0}")]
    Io(String),
}

/// The browser-facing configuration (DESIGN 9.1, 14.8).
///
/// - Any address, plain HTTP included (DESIGN 14.8): the origin defaults
///   to `http(s)://<bind>`. Binding all interfaces needs `--origin`.
/// - Trusted-proxy mode: the proxy terminates TLS, so an explicit
///   `https://host[:port]` public origin is required. Cookies are then
///   `Secure` with the `__Host-` prefix even though this listener speaks
///   plain HTTP to the proxy.
/// - An `https` origin is refused when nothing provides HTTPS.
pub fn public_config(
    bind: SocketAddr,
    tls: &Tls,
    proxy: Option<&TrustedProxy>,
    origin: Option<&str>,
) -> Result<WebConfig, ServeError> {
    let bad = |m: &str| ServeError::Origin(m.to_owned());
    let https_available = *tls != Tls::None || proxy.is_some();
    let origin = match origin {
        Some(o) => {
            // Parsed and serialized the way browsers serialize an origin:
            // lower-case host, default port omitted.
            let u = url::Url::parse(o).map_err(|_| bad("the origin is not a valid URL"))?;
            let plain = matches!(u.scheme(), "http" | "https")
                && u.username().is_empty()
                && u.password().is_none()
                && u.query().is_none()
                && u.fragment().is_none()
                && matches!(u.path(), "" | "/")
                && u.host_str().is_some_and(|h| !h.is_empty() && h != "[]");
            if !plain {
                return Err(bad(
                    "the origin must be http(s)://host[:port] with nothing else",
                ));
            }
            if u.scheme() == "https" && !https_available {
                return Err(bad(
                    "an https origin needs --tls-cert/--tls-key or a trusted proxy",
                ));
            }
            if u.scheme() == "http" && *tls != Tls::None {
                return Err(bad(
                    "a TLS listener is reached over https; use an https origin",
                ));
            }
            u.origin().ascii_serialization()
        }
        None if proxy.is_some() => {
            return Err(bad(
                "trusted-proxy mode needs --origin https://… (the URL browsers use)",
            ));
        }
        None if bind.ip().is_unspecified() => {
            return Err(bad(
                "binding all interfaces needs --origin (the URL browsers use)",
            ));
        }
        // Through the same serializer as browsers: no default port.
        None => url::Url::parse(&format!(
            "{}://{bind}",
            if *tls == Tls::None { "http" } else { "https" }
        ))
        .map_err(|_| bad("cannot form an origin from the bind address"))?
        .origin()
        .ascii_serialization(),
    };
    if proxy.is_some() && !origin.starts_with("https://") {
        return Err(bad("trusted-proxy mode needs an https origin"));
    }
    Ok(WebConfig {
        secure_cookies: origin.starts_with("https://"),
        origin,
    })
}

pub async fn serve(
    state: AppState,
    bind: SocketAddr,
    tls: Tls,
    proxy: Option<TrustedProxy>,
) -> Result<(), ServeError> {
    let svc = app(state, proxy).into_make_service_with_connect_info::<SocketAddr>();
    match tls {
        Tls::None => {
            let listener = tokio::net::TcpListener::bind(bind)
                .await
                .map_err(|e| ServeError::Io(e.to_string()))?;
            axum::serve(listener, svc)
                .await
                .map_err(|e| ServeError::Io(e.to_string()))
        }
        Tls::Files { cert, key } => {
            let config = axum_server::tls_rustls::RustlsConfig::from_pem_file(cert, key)
                .await
                .map_err(|e| ServeError::Tls(e.to_string()))?;
            axum_server::bind_rustls(bind, config)
                .serve(svc)
                .await
                .map_err(|e| ServeError::Io(e.to_string()))
        }
    }
}
