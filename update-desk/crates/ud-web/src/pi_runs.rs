//! Updates in `serve --updates` (DESIGN 14.1, 14.5, 5.7, 15.2.8; PLAN Task
//! 28 Part C2, Task 33 Batch 1): startup recovery, the followers a restart
//! left, and the dispatch of clicked batches to the run state machine with
//! the desk's own driver ([`ud_exec::driver::DeskDriver`]).
//!
//! **PLAN Task 33 Batch 1** replaces what the paragraphs below say of Pi:
//! each batch gets a fresh desk driver, which needs no model, provider or
//! key, so no item waits for one. The module keeps its name until a
//! clean-up decision.
//!
//! **At start** ([`start_pi_runs`], before the desk serves): the store's
//! recovery makes a run the desk was running *uncertain* (5.7: it needs
//! the owner's decision; nothing replays) and leaves its command still
//! *running* in the ledger; then each such command gets its follower back
//! (`ud_exec::dispatch::follow_again`), from the bound the ledger stored,
//! or is made uncertain at once where it cannot. Only then is the dispatch
//! started. Without `--pi-updates` nothing dispatches, and a command left
//! running is made uncertain.
//!
//! **The dispatch** is one worker, one batch at a time (**designer's
//! call**: DESIGN 14.5 fixes one item at a time within a batch; across
//! batches the host-and-account locks would allow more). It takes up the
//! click batches with an item not yet taken up, oldest first, when a click
//! wakes it and every [`PiRuns::retry`], so an item waiting on another's
//! lock is taken up again until its 6 hours end it. Each batch gets a
//! fresh [`PiDriver`] with the assistant's revision and key current when
//! the batch starts (**designer's call**), the key kept redacted for the
//! batch's whole run. When Pi, its extension or a key is missing, nothing
//! is claimed: the items stay pending, the batch page says why, and their
//! expiry ends them (**designer's call**: a backup and restore with no
//! update step between would only churn the host). The expiry is settled
//! by the store on every pass and at start, before Pi or any transport is
//! built, so it holds whatever is missing (review P216-C3).

use std::sync::Arc;
use std::time::Duration;

use ud_adapters::checker_fetch::CheckerHttp;
use ud_adapters::fetch::HttpFetch;
use ud_adapters::health::HttpAnswer;
use ud_adapters::transport::{
    CmdOutput, FixedEnv, LocalTransport, SshTransport, StreamExit, StreamIo, Transport,
    TransportError,
};
use ud_adapters::upstream::Endpoints;
use ud_assistant::update_driver::{PiDriver, PiUpdateConfig};
use ud_core::click::ClickItem;
use ud_core::hosts::{HostSpec, Transport as HostKind};
use ud_core::machine::MachineSections;
use ud_core::redact::Redactor;
use ud_exec::dispatch::{DispatchDeps, RunHosts, Timing};
use ud_exec::run::{BatchEntry, ItemReads};
use ud_store::Store;

use crate::AppState;

/// How the desk runs clicked items (`AppState::with_pi_runs`).
#[derive(Clone)]
pub struct PiRuns {
    /// How a clicked item's host is reached.
    pub hosts: Arc<dyn RunHosts>,
    /// Commands' and verification's times; the Stop route's grace.
    pub timing: Timing,
    /// How often the dispatch looks again without a click, for items
    /// waiting on another's lock (**designer's call**: a minute).
    pub retry: Duration,
}

impl PiRuns {
    /// `hosts`, with the product's times.
    pub fn new(hosts: Arc<dyn RunHosts>) -> PiRuns {
        PiRuns {
            hosts,
            timing: Timing::product(),
            retry: Duration::from_secs(60),
        }
    }
}

// ---------------------------------------------------------------------------
// The product's hosts: a transport pinned to the click snapshot's host key.

/// A file removed when dropped.
struct TempFile(std::path::PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The desk's `ssh`, trusting only a private `known_hosts` that holds the
/// click snapshot's host key, removed when the transport is dropped.
struct PinnedSsh {
    ssh: SshTransport,
    _known_hosts: TempFile,
}

/// Review P329's ruling (a): the run's master connection ends with the
/// run's transport, not a minute later (`ControlPersist`) in another run's
/// guarded unit action.
impl Drop for PinnedSsh {
    fn drop(&mut self) {
        self.ssh.close_masters();
    }
}

#[async_trait::async_trait]
impl Transport for PinnedSsh {
    fn take_events(&self) -> Vec<ud_adapters::transport::TransportEvent> {
        self.ssh.take_events()
    }

    async fn run(
        &self,
        dest: &HostSpec,
        argv: &[String],
        env: &FixedEnv,
        limit: usize,
        timeout: Duration,
    ) -> Result<CmdOutput, TransportError> {
        self.ssh.run(dest, argv, env, limit, timeout).await
    }

    async fn run_with_input(
        &self,
        dest: &HostSpec,
        argv: &[String],
        env: &FixedEnv,
        input: &[u8],
        limit: usize,
        timeout: Duration,
    ) -> Result<CmdOutput, TransportError> {
        self.ssh
            .run_with_input(dest, argv, env, input, limit, timeout)
            .await
    }

    /// The account helper's bounded stream (PLAN Task 28 Part B2b): the
    /// same checked `ssh`, the same pinned key.
    async fn run_stream(
        &self,
        dest: &HostSpec,
        argv: &[String],
        env: &FixedEnv,
        io: StreamIo,
        timeout: Duration,
    ) -> Result<StreamExit, TransportError> {
        self.ssh.run_stream(dest, argv, env, io, timeout).await
    }
}

/// The product's [`RunHosts`]: a local host through the local transport;
/// an SSH host through the desk's checked `ssh`, trusting only the key
/// with the click snapshot's fingerprint, as the capability probe trusts
/// only the recorded one (14.1 item 6; the probe's `trust_file`), its
/// account helper stream included. Reads are the card's reader
/// (`checker::installed_now_admitted`, as a check reads, the run's Stop
/// checked before each request: review P273-C1), `dpkg-query` as the
/// item's account, and the `http` fetch. The account helper's release is
/// the store's trusted one, read when the hosts are made at start (PLAN
/// Task 28 Part B2b), after `AppState::with_account_helper` trusted the
/// release read then, or kept from an earlier start.
pub struct DeskHosts {
    ssh: Option<SshTransport>,
    store: Arc<Store>,
    env: FixedEnv,
    upstream: Arc<CheckerHttp>,
    fetch: Arc<dyn HttpFetch>,
    endpoints: Endpoints,
    redactor: Arc<Redactor>,
    timeout: Duration,
    account_helper: Option<ud_exec::account_copy::AccountHelper>,
    /// The desk's state, as a container item's pre-start signs its wrapper
    /// read with it; set once the state holds these hosts
    /// ([`crate::AppState::with_desk_pi_runs`]), since a reference to the
    /// state taken earlier would keep it from being completed.
    signer: Arc<std::sync::OnceLock<std::sync::Weak<crate::Inner>>>,
}

impl DeskHosts {
    /// From what the state holds; `None` without `--pi-updates` or checks.
    /// A store that cannot say which helper release it trusts gives none,
    /// logged: user-level items then end *not started*.
    pub(crate) fn of(state: &AppState) -> Option<DeskHosts> {
        let i = &state.0;
        let checks = i.checks.as_ref()?;
        let upstream = i.pi_updates.clone()?;
        let account_helper = match i.store.trusted_xfer() {
            Ok(t) => t.map(|t| ud_exec::account_copy::AccountHelper {
                sha256: t.release.sha256,
            }),
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    "the trusted account helper release could not be read; user-level items \
                     will not start"
                );
                None
            }
        };
        Some(DeskHosts {
            ssh: i.enroll.clone(),
            store: i.store.clone(),
            env: checks.env.clone(),
            upstream,
            fetch: checks.fetch.clone(),
            endpoints: checks.endpoints.clone(),
            redactor: i.redactor.clone(),
            timeout: checks.probe_timeout,
            account_helper,
            signer: Arc::default(),
        })
    }

    /// Where the state is recorded once it holds these hosts.
    pub(crate) fn signer_cell(&self) -> Arc<std::sync::OnceLock<std::sync::Weak<crate::Inner>>> {
        self.signer.clone()
    }
}

fn token() -> Result<String, String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|_| "no random name could be made".to_owned())?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// Where a run's pinned `known_hosts` goes: `run-<token>.known_hosts` in
/// `dir`, the directory of the desk's own `known_hosts` (in the state
/// directory), checked whole as one `UserKnownHostsFile` value (review
/// P216-C4, `known_hosts_option`): a path OpenSSH would split or expand
/// is refused, with the reason, so nothing is sent and no file is
/// written. (**Designer's call:** no other name is tried; a fixed
/// subdirectory of the same directory would hold the same characters.)
pub(crate) fn pinned_known_hosts_path(
    dir: &std::path::Path,
    token: &str,
) -> Result<std::path::PathBuf, String> {
    let path = dir.join(format!("run-{token}.known_hosts"));
    ud_adapters::transport::known_hosts_option(&path).map_err(|_| {
        "the desk's state directory path holds white space, a quote, a backslash, %, $ or ~, \
         which ssh would misread in its known_hosts option; move the state directory to a \
         plain path"
            .to_owned()
    })?;
    Ok(path)
}

impl RunHosts for DeskHosts {
    fn pinned(&self, card: &HostSpec, item: &ClickItem) -> Result<Arc<dyn Transport>, String> {
        if matches!(card.transport, HostKind::Local) {
            return Ok(Arc::new(LocalTransport));
        }
        let ssh = self
            .ssh
            .as_ref()
            .ok_or("SSH is not available on this installation")?;
        let fp = item
            .host_key
            .as_deref()
            .ok_or("the click recorded no host key for an SSH host")?;
        pinned_to(ssh, card, fp)
    }

    fn reads(
        &self,
        transport: Arc<dyn Transport>,
        card: &HostSpec,
        item: &ClickItem,
        sections: &MachineSections,
    ) -> Arc<dyn ItemReads> {
        Arc::new(DeskReads {
            transport,
            store: self.store.clone(),
            card: card.clone(),
            item: item.clone(),
            sections: sections.clone(),
            env: self.env.clone(),
            upstream: self.upstream.clone(),
            fetch: self.fetch.clone(),
            endpoints: self.endpoints.clone(),
            redactor: self.redactor.clone(),
            timeout: self.timeout,
            signer: self.signer.get().cloned().unwrap_or_default(),
        })
    }

    fn account_helper(&self) -> Option<&ud_exec::account_copy::AccountHelper> {
        self.account_helper.as_ref()
    }
}

/// The product's [`ItemReads`] for one item.
struct DeskReads {
    transport: Arc<dyn Transport>,
    store: Arc<Store>,
    card: HostSpec,
    item: ClickItem,
    sections: MachineSections,
    env: FixedEnv,
    upstream: Arc<CheckerHttp>,
    fetch: Arc<dyn HttpFetch>,
    endpoints: Endpoints,
    redactor: Arc<Redactor>,
    timeout: Duration,
    signer: std::sync::Weak<crate::Inner>,
}

#[async_trait::async_trait]
impl ItemReads for DeskReads {
    /// Review P273-C1: the read is the admitted one, `admit` (the run's
    /// Stop check) asked before each of its requests; a refused read is
    /// never an answer (the run ends stopped, with its own outcome).
    async fn installed(
        &self,
        login: &HostSpec,
        admit: &ud_exec::run::Admit<'_>,
        binding: ud_exec::run::ReadBinding<'_>,
    ) -> Result<Option<String>, String> {
        use ud_core::checker::{Author, InstalledOutcome};
        let redactor = self.redactor.clone();
        let redact = move |s: &str| redactor.redact(s);
        let deps = ud_adapters::checker::CheckerDeps {
            transport: self.transport.as_ref(),
            upstream: self.upstream.as_ref(),
            installed_fetch: self.fetch.as_ref(),
            endpoints: &self.endpoints,
            env: &self.env,
            timeout: self.timeout,
            redact: &redact,
            stats: None,
            command: None,
            wrapper: None,
        };
        let staged = ud_exec::run::read_helper_for(
            &self.store,
            &self.item.host_id,
            &self.card,
            login,
            binding,
        )?;
        let target = ud_adapters::checker::CheckTarget {
            host: login,
            staged,
            logins: Vec::new(),
            account_staged: Vec::new(),
            account_context: login.transport != self.card.transport,
            account_machine: Default::default(),
        };
        // Review P244-C3, C5: an assistant card's read is held to the
        // host's denylist as it stands now, checked before each operation.
        // A card whose author cannot be read is held to it too.
        let author = self
            .store
            .catalog_at(self.item.catalog_rev)
            .ok()
            .and_then(|c| c.record(&self.item.record_id).map(Author::of))
            .unwrap_or(Author::Assistant);
        let owner_patterns = self
            .store
            .discovery_host(&self.item.host_id)
            .map_err(|e| format!("the host's denylist could not be read: {e}"))?
            .map(|h| h.denylist)
            .unwrap_or_default();
        // The host's enrolled roots, which every read is anchored at
        // (review P250-C2).
        let roots = self
            .store
            .host_enrolment(&self.item.host_id)
            .map_err(|e| format!("the host's enrolment could not be read: {e}"))?
            .map(|e| e.enrolment.exploration_roots)
            .unwrap_or_default();
        let deny = ud_adapters::checker::reader_policy(author, &owner_patterns, &roots);
        let digest_read = matches!(
            (&self.sections.installed, &self.sections.update),
            (
                ud_core::machine::InstalledReader::Template(
                    ud_core::templates::Template::DockerImageDigest { .. }
                ),
                ud_core::machine::Update::Container { .. }
            )
        );
        let signer = self.signer.upgrade().map(AppState);
        let enrolment = if digest_read && signer.is_some() {
            self.store
                .host_enrolment_rev(&self.item.host_id, self.item.enrolment_rev)
                .map_err(|e| format!("the click's enrolment could not be read: {e}"))?
        } else {
            None
        };
        let wrapper = enrolment.as_ref().zip(signer.as_ref()).map(|(e, signer)| {
            (
                ud_adapters::checker_root::WrapperAccess {
                    signer,
                    redactor: self.redactor.clone(),
                    maintenance: None,
                },
                ud_adapters::checker_root::WrapperItem {
                    record_id: &self.item.record_id,
                    rev: e.rev,
                    enrolment: &e.enrolment,
                },
            )
        });
        let Some(read) = ud_adapters::checker::installed_now_admitted(
            &deps,
            &target,
            &self.sections,
            deny,
            admit,
            wrapper,
        )
        .await
        else {
            return Err(format!(
                "the installed version read was stopped: {}",
                ud_adapters::admission::NOT_ADMITTED
            ));
        };
        match read.outcome {
            InstalledOutcome::Version { version } => Ok(Some(version)),
            InstalledOutcome::NotInstalled => Ok(None),
            InstalledOutcome::Failed { class } => {
                Err(format!("the installed version could not be read ({class})"))
            }
        }
    }

    async fn packages(&self) -> Result<std::collections::BTreeMap<String, String>, String> {
        let login = ud_exec::commands::login_for(&self.card, &self.item.account)
            .ok_or("the host card has no login for the item's account")?;
        ud_exec::run::dpkg_inventory(self.transport.as_ref(), &login, &self.env, self.timeout).await
    }

    async fn http_get(&self, address: &str, port: u16, path: &str) -> Result<HttpAnswer, String> {
        ud_adapters::health::http_get(address, port, path, ud_adapters::health::HTTP_TIMEOUT)
            .await
            .map_err(|e| e.to_string())
    }
}

// ---------------------------------------------------------------------------
// Start, followers and the dispatch.

/// Startup recovery, the followers a restart left, then the dispatch (see
/// the module's comment). Call once at start, after the state is complete
/// and before the desk serves. Returns the dispatch's task, when it runs.
pub async fn start_pi_runs(
    state: &AppState,
) -> Result<Option<tokio::task::JoinHandle<()>>, String> {
    let i = &state.0;
    let now = i.clock.now_utc();
    let recovered = i
        .store
        .recover_interrupted_runs(now)
        .map_err(|e| format!("interrupted runs could not be recovered: {e}"))?;
    // Clicked items past their 6 hours end now, with or without
    // `--pi-updates` (review P216-C3).
    expire_pending(state).map_err(|e| format!("expired items could not be recorded: {e}"))?;
    for r in &recovered {
        if r.resumes {
            tracing::info!(batch = %r.batch_id, item = %r.item_id,
                "an item the desk had not yet begun is taken up again");
        } else {
            tracing::warn!(batch = %r.batch_id, item = %r.item_id, was = %r.was,
                "an item the desk was running when it stopped needs the owner's decision");
        }
    }
    let left = i
        .store
        .running_commands()
        .map_err(|e| format!("the ledger could not be read: {e}"))?;
    let runs = match (&i.pi_runs, state.pi_updates()) {
        (Some(r), true) => Some(r.clone()),
        _ => None,
    };
    let Some(runs) = runs else {
        for c in &left {
            let reason = "the desk restarted without Pi-performed updates (`--pi-updates`), so \
                          nothing follows the command";
            i.store
                .command_uncertain(&c.command_id, reason, now)
                .map_err(|e| format!("a command could not be recorded uncertain: {e}"))?;
            tracing::warn!(command = %c.command_id, "a command left running is uncertain");
        }
        return Ok(None);
    };
    if !left.is_empty() {
        let st = state.clone();
        let followers = runs.clone();
        tokio::spawn(async move { follow_left(&st, &followers, left).await });
    }
    // Review P320-C1: apt maintenance a stopped desk left is followed.
    let follower = state.clone();
    tokio::spawn(async move { crate::scheduled::follow_maintenance(&follower).await });
    let st = state.clone();
    Ok(Some(tokio::spawn(
        async move { dispatcher(st, runs).await },
    )))
}

/// How often a follower that met a store failure is started again, and
/// the first wait between (doubled each time): **designer's call**, P216's
/// note. Following again sends nothing but what establishes how the
/// command ended, so a retry is safe.
const FOLLOW_TRIES: u32 = 5;
const FOLLOW_BACKOFF: Duration = Duration::from_secs(1);

/// Why a command the restarted follower gave up on is made uncertain.
const FOLLOW_GAVE_UP: &str = "the desk restarted and could not record how the command ended: \
     its store failed while it followed the command";

/// Follows command `c` again, starting its follower again after a store
/// failure up to [`FOLLOW_TRIES`] times while the ledger still holds it
/// running; after the last, the command is made uncertain if the store
/// allows it, so no command stays running with nobody following it. See
/// [`retry_follow`].
async fn follow_with_retry(
    deps: &DispatchDeps<'_>,
    c: &ud_store::CommandRow,
    backoff: Duration,
) -> Result<ud_exec::commands::CommandAnswer, ud_store::StoreError> {
    retry_follow(
        &c.command_id,
        backoff,
        || ud_exec::dispatch::follow_again(deps, c),
        || {
            deps.store
                .command(&c.command_id)
                .map(|r| r.is_some_and(|r| r.state == ud_store::CMD_RUNNING))
        },
        || {
            deps.store
                .command_uncertain(&c.command_id, FOLLOW_GAVE_UP, deps.clock.now_utc())
        },
    )
    .await
}

/// [`follow_with_retry`]'s loop, with the follower, the ledger read and
/// the uncertain record given (the product's, or a test's that injects
/// store failures: review P218-C2). After each failed `follow`,
/// `still_running` says whether the ledger still holds the command
/// running: `Ok(false)` (it ended, or is not stored) returns the failure
/// at once, as something else recorded how it ended; `Ok(true)` and a
/// failed read are both followed again, within the same [`FOLLOW_TRIES`],
/// since a failed read says nothing about how it ended. When the tries
/// run out, `record_uncertain` is tried whatever the last read said (it
/// changes only a command still running), and its own failure is logged.
async fn retry_follow<A, E, F, Fut>(
    command_id: &str,
    backoff: Duration,
    mut follow: F,
    mut still_running: impl FnMut() -> Result<bool, E>,
    mut record_uncertain: impl FnMut() -> Result<bool, E>,
) -> Result<A, E>
where
    E: std::fmt::Display,
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<A, E>>,
{
    let mut wait = backoff;
    let mut tried = 0;
    loop {
        tried += 1;
        let err = match follow().await {
            Ok(a) => return Ok(a),
            Err(e) => e,
        };
        match still_running() {
            Ok(true) => {}
            Ok(false) => return Err(err),
            Err(read) => tracing::warn!(command = %command_id, error = %read, attempt = tried,
                "whether a command left running still runs could not be read"),
        }
        if tried >= FOLLOW_TRIES {
            match record_uncertain() {
                Ok(true) => tracing::warn!(command = %command_id,
                    "a command left running could not be followed; it is now uncertain"),
                Ok(false) => {}
                Err(e) => tracing::error!(command = %command_id, error = %e,
                    "a command left running could not be followed, nor recorded uncertain; \
                     the ledger still holds it running"),
            }
            return Err(err);
        }
        tracing::warn!(command = %command_id, error = %err, attempt = tried,
            "a command left running could not be followed; following it again");
        tokio::time::sleep(wait).await;
        wait = wait.saturating_mul(2);
    }
}

/// Follows again each command left running (all at once: each has its
/// own bound).
async fn follow_left(state: &AppState, runs: &PiRuns, left: Vec<ud_store::CommandRow>) {
    let i = &state.0;
    let Some(checks) = i.checks.as_ref() else {
        for c in &left {
            let _ = i.store.command_uncertain(
                &c.command_id,
                "the desk restarted without checks configured, so nothing follows the command",
                i.clock.now_utc(),
            );
        }
        return;
    };
    let deps = DispatchDeps {
        store: &i.store,
        hosts: runs.hosts.as_ref(),
        env: &checks.env,
        clock: i.clock.as_ref(),
        redactor: i.redactor.clone(),
        signer: state,
        probe: state,
        timing: runs.timing,
    };
    let all = left
        .iter()
        .map(|c| follow_with_retry(&deps, c, FOLLOW_BACKOFF));
    for (c, r) in left.iter().zip(futures_util::future::join_all(all).await) {
        match r {
            Ok(a) => tracing::info!(command = %c.command_id, answer = ?a,
                "a command left running was followed to its end; its item needs the owner's decision"),
            Err(e) => tracing::error!(command = %c.command_id, error = %e,
                "a command left running could not be followed"),
        }
    }
}

/// Wakes the dispatch: a click made a batch.
pub(crate) fn wake_dispatch(state: &AppState) {
    state.0.dispatch.notify_one();
}

async fn dispatcher(state: AppState, runs: PiRuns) {
    loop {
        if let Err(e) = dispatch_pending(&state, &runs).await {
            tracing::error!(error = %e, "the dispatch of clicked batches failed");
        }
        // A wake while a batch ran is kept (one permit), so a click is
        // never missed.
        tokio::select! {
            _ = state.0.dispatch.notified() => {}
            _ = tokio::time::sleep(runs.retry) => {}
        }
    }
}

/// Why updates cannot run now, as the batch page shows it.
fn set_waiting(state: &AppState, why: Option<String>) {
    *state
        .0
        .dispatch_waiting
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = why;
}

/// Why pending items wait, if something the desk needs is missing.
pub(crate) fn waiting_reason(state: &AppState) -> Option<String> {
    state
        .0
        .dispatch_waiting
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// A Pi driver with the assistant's current revision and key, and the
/// guard that keeps that key redacted while it is used; or why not.
///
/// PLAN Task 33 Batch 1: no longer used. The desk's own driver performs
/// every update (DESIGN 15.2.8), so Pi's update mode is never launched; the
/// code stays until a clean-up decision (DESIGN 15.6, decision 72's row).
#[allow(dead_code)]
fn pi_driver(state: &AppState) -> Result<(PiDriver, ud_core::redact::KeyUse), String> {
    let launch = state
        .0
        .assistant
        .as_ref()
        .ok_or("Pi was not found when the desk started")?;
    if launch.paths.extension.as_os_str().is_empty() {
        return Err("Pi's update desk extension was not found when the desk started".into());
    }
    let (rev, key, guard) = crate::assistant::current_key(state)
        .map_err(|e| format!("the assistant's settings could not be read: {e:?}"))?
        .ok_or("no assistant provider with a readable API key is configured in Settings")?;
    Ok((
        PiDriver::new(PiUpdateConfig {
            rev,
            catalog: ud_assistant::providers::catalog().clone(),
            paths: launch.paths.clone(),
            key,
            redactor: state.0.redactor.clone(),
            rpc: launch.rpc.clone(),
            startup: launch.startup.clone(),
        }),
        guard,
    ))
}

/// Ends the clicked items not taken up within 6 hours of their click
/// (`Store::expire_pending_clicks`), whatever the desk could run.
fn expire_pending(state: &AppState) -> Result<(), ud_store::StoreError> {
    for (batch, item) in state
        .0
        .store
        .expire_pending_clicks(state.0.clock.as_ref())?
    {
        tracing::info!(%batch, %item, "clicked item expired, not started");
    }
    Ok(())
}

/// Takes up every click batch with an item not yet taken up, one at a
/// time, oldest first. Expired items are ended first, before Pi or any
/// transport is built (review P216-C3).
async fn dispatch_pending(state: &AppState, runs: &PiRuns) -> Result<(), String> {
    let i = &state.0;
    expire_pending(state).map_err(|e| e.to_string())?;
    let pending = i.store.pending_click_batches().map_err(|e| e.to_string())?;
    if pending.is_empty() {
        set_waiting(state, None);
        return Ok(());
    }
    let Some(checks) = i.checks.as_ref() else {
        set_waiting(
            state,
            Some("checks are not configured on this installation".into()),
        );
        return Ok(());
    };
    for batch_id in pending {
        // PLAN Task 33 Batch 1 (DESIGN 15.2.8, 15.5): the desk performs the
        // update itself, with no model: no Pi, no provider and no key is
        // needed or read, so nothing waits for one.
        let mut driver = ud_exec::driver::DeskDriver::new();
        set_waiting(state, None);
        let deps = DispatchDeps {
            store: &i.store,
            hosts: runs.hosts.as_ref(),
            env: &checks.env,
            clock: i.clock.as_ref(),
            redactor: i.redactor.clone(),
            signer: state,
            probe: state,
            timing: runs.timing,
        };
        let ran = ud_exec::dispatch::run_click_batch(&deps, &batch_id, &mut driver).await;
        match ran {
            Ok(entries) => {
                for (item, e) in entries {
                    log_entry(&batch_id, &item, &e);
                }
            }
            Err(e) => {
                tracing::error!(batch = %batch_id, error = %e, "a clicked batch could not be run");
            }
        }
    }
    Ok(())
}

fn log_entry(batch: &str, item: &str, e: &BatchEntry) {
    match e {
        BatchEntry::Ran(r) => {
            tracing::info!(%batch, %item, run = %r.run_id, outcome = ?r.outcome, "clicked item ran")
        }
        BatchEntry::NotStarted {
            run_id, outcome, ..
        } => tracing::info!(%batch, %item, run = %run_id, %outcome, "clicked item not started"),
        BatchEntry::Waiting {
            resource,
            quarantined,
        } => tracing::info!(%batch, %item, %resource, quarantined, "clicked item waits"),
        BatchEntry::AlreadyTaken { state } => {
            tracing::info!(%batch, %item, %state, "clicked item already taken up")
        }
        BatchEntry::Skipped { run_id } => {
            tracing::info!(%batch, %item, run = %run_id, "clicked item skipped")
        }
    }
}

/// A transport to `card` that trusts only the host key `fp` of the desk's
/// `known_hosts`, over one connection: a run's, and an approved command
/// check's, never the shared `known_hosts`.
pub(crate) fn pinned_to(
    ssh: &SshTransport,
    card: &HostSpec,
    fp: &str,
) -> Result<Arc<dyn Transport>, String> {
    use ud_adapters::enroll::{known_hosts_pattern, parse_known_hosts};
    let pattern = known_hosts_pattern(card).map_err(|e| e.to_string())?;
    let text = std::fs::read_to_string(ssh.known_hosts()).unwrap_or_default();
    let lines: String = parse_known_hosts(&text, &pattern)
        .into_iter()
        .filter(|k| k.fingerprint == fp)
        .map(|k| format!("{}\n", k.line))
        .collect();
    if lines.is_empty() {
        return Err(
            "the desk no longer trusts the host key the click saw; enroll the host's key \
             again and click again"
                .into(),
        );
    }
    let dir = ssh
        .known_hosts()
        .parent()
        .ok_or("the desk's known_hosts has no directory")?;
    let file = TempFile(pinned_known_hosts_path(dir, &token()?)?);
    {
        use std::io::Write as _;
        use std::os::unix::fs::OpenOptionsExt as _;
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&file.0)
            .and_then(|mut f| f.write_all(lines.as_bytes()))
            .map_err(|e| format!("the pinned known_hosts could not be written: {e}"))?;
    }
    // Review P329's ruling (a): the run's commands to the host over one
    // connection, so that it opens no new login during a guarded unit
    // action.
    Ok(Arc::new(PinnedSsh {
        ssh: ssh.with_known_hosts(file.0.clone()).with_mux(),
        _known_hosts: file,
    }))
}

/// The desk's runner of approved `command` checks for `state`'s checks
/// (DESIGN 15.2.3): every SSH connection it makes is pinned to the host key
/// the approval's enrolment names.
pub(crate) fn desk_pin(
    state: &AppState,
) -> impl Fn(&HostSpec, &str) -> Result<Arc<dyn Transport>, String> + Send + Sync + '_ {
    move |card: &HostSpec, fp: &str| {
        if matches!(card.transport, HostKind::Local) {
            return Err("a command check runs only on another machine, over SSH".into());
        }
        let ssh = state
            .0
            .enroll
            .as_ref()
            .ok_or("SSH is not available on this installation")?;
        pinned_to(ssh, card, fp)
    }
}

#[cfg(test)]
mod tests {
    use super::{FOLLOW_TRIES, PinnedSsh, TempFile, pinned_known_hosts_path, retry_follow};
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::path::Path;
    use std::time::Duration;

    /// What [`retry_follow`] was given and did: the follower's and the
    /// ledger read's scripted answers, taken in order, and each call.
    #[derive(Default)]
    struct Script {
        follow: VecDeque<Result<&'static str, String>>,
        read: VecDeque<Result<bool, String>>,
        uncertain: Option<Result<bool, String>>,
        calls: Vec<&'static str>,
    }

    async fn run(script: Script) -> (Result<&'static str, String>, Vec<&'static str>) {
        let s = RefCell::new(script);
        let r = retry_follow(
            "c1",
            Duration::ZERO,
            || {
                let mut s = s.borrow_mut();
                s.calls.push("follow");
                let a = s.follow.pop_front().expect("a follower answer");
                async move { a }
            },
            || {
                let mut s = s.borrow_mut();
                s.calls.push("read");
                s.read.pop_front().expect("a read answer")
            },
            || {
                let mut s = s.borrow_mut();
                s.calls.push("uncertain");
                s.uncertain.clone().expect("an uncertain answer")
            },
        )
        .await;
        (r, s.into_inner().calls)
    }

    fn failed(n: usize) -> VecDeque<Result<&'static str, String>> {
        (0..n).map(|i| Err(format!("follow failed {i}"))).collect()
    }

    /// Review P218-C2: consecutive follower failures, each followed by a
    /// failed ledger read, are followed again within the budget; the
    /// follower then recovers and its answer is returned, nothing made
    /// uncertain.
    #[tokio::test]
    async fn failed_follows_and_failed_reads_are_retried_until_recovery() {
        let mut follow = failed(3);
        follow.push_back(Ok("ended"));
        let (r, calls) = run(Script {
            follow,
            read: VecDeque::from([
                Err("store read failed".into()),
                Err("store read failed".into()),
                Ok(true),
            ]),
            ..Script::default()
        })
        .await;
        assert_eq!(r, Ok("ended"));
        assert_eq!(
            calls,
            [
                "follow", "read", "follow", "read", "follow", "read", "follow"
            ]
        );
    }

    /// Review P218-C2: a failed read never ends the retries early; when
    /// every try fails, with every read failing, the command is still made
    /// uncertain, and the follower's failure returned. A failed uncertain
    /// record is reported (logged) the same way, the follower's failure
    /// still returned.
    #[tokio::test]
    async fn failed_reads_to_the_last_try_still_record_uncertain() {
        let n = FOLLOW_TRIES as usize;
        for uncertain in [Ok(true), Err("store write failed".to_owned())] {
            let (r, calls) = run(Script {
                follow: failed(n),
                read: (0..n)
                    .map(|_| Err("store read failed".to_owned()))
                    .collect(),
                uncertain: Some(uncertain.clone()),
                ..Script::default()
            })
            .await;
            assert_eq!(r, Err(format!("follow failed {}", n - 1)), "{uncertain:?}");
            let mut want: Vec<&str> = (0..n).flat_map(|_| ["follow", "read"]).collect();
            want.push("uncertain");
            assert_eq!(calls, want, "{uncertain:?}");
        }
        // Reads that recover partway count against the same budget.
        let (_, calls) = run(Script {
            follow: failed(n),
            read: (0..n)
                .map(|i| {
                    if i % 2 == 0 {
                        Err("x".to_owned())
                    } else {
                        Ok(true)
                    }
                })
                .collect(),
            uncertain: Some(Ok(true)),
            ..Script::default()
        })
        .await;
        assert_eq!(calls.iter().filter(|c| **c == "follow").count(), n);
        assert_eq!(calls.last(), Some(&"uncertain"));
    }

    /// A read that succeeds and finds the command no longer running ends
    /// the retries at once, after an earlier failed read too: something
    /// else recorded how it ended.
    #[tokio::test]
    async fn a_command_no_longer_running_is_not_followed_again() {
        let (r, calls) = run(Script {
            follow: failed(2),
            read: VecDeque::from([Err("store read failed".into()), Ok(false)]),
            ..Script::default()
        })
        .await;
        assert_eq!(r, Err("follow failed 1".to_owned()));
        assert_eq!(calls, ["follow", "read", "follow", "read"]);
    }

    /// The fake `ssh -G` answer for `g` (OpenSSH 10.0's output for the fixed
    /// options), with the control options the argv gives: the plain argv's,
    /// the run's master's or a run's command's (P329's ruling (a)).
    fn g_answer(g: &str) -> String {
        format!(
            "cm=false; cp=; pc=; ex=; for a in \"$@\"; do case \"$a\" in ControlMaster=yes) cm=true;; \
             ControlPath=none) ;; ControlPath=*) cp=\"${{a#ControlPath=}}\";; \
             ProxyCommand=none) ;; ProxyCommand=*) pc=\"${{a#ProxyCommand=}}\";; \
             ControlPersist=*|ServerAliveInterval=*|ServerAliveCountMax=*) ex=\"$ex $a\";; esac; done; \
             printf '%s' '{g}' | sed \"s/^controlmaster false$/controlmaster $cm/\"; \
             [ -n \"$cp\" ] && echo \"controlpath $cp\"; \
             [ -n \"$pc\" ] && echo \"proxycommand $pc\"; \
             for e in $ex; do echo \"$(echo \"${{e%%=*}}\" | tr A-Z a-z) ${{e#*=}}\"; done; true"
        )
    }

    /// `ssh -G` output from OpenSSH 10.0 for the fixed options (as the web
    /// tests' fake `ssh` answers it).
    const GOOD_G: &str = "user probe\nhostname probe.invalid\nport 22\nbatchmode yes\ncontrolmaster false\nclearallforwardings yes\nidentitiesonly yes\npermitlocalcommand no\nstricthostkeychecking true\nidentityagent none\nglobalknownhostsfile none\nuserknownhostsfile /nonexistent/update-desk-compat/known_hosts\nforwardagent no\nconnecttimeout 8\nidentityfile /nonexistent/update-desk-compat/identity\n";

    /// PLAN Task 28 Part B2b: the pinned transport streams to the account
    /// helper through the same checked `ssh` (it no longer refuses as a
    /// transport without a stream): a fake `ssh` that echoes its standard
    /// input back gives the desk's bytes back, with its own known_hosts
    /// option on the command line.
    #[tokio::test]
    async fn the_pinned_transport_streams_through_its_ssh() {
        use std::os::unix::fs::PermissionsExt as _;
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        use ud_adapters::transport::{FixedEnv, SshTransport, StreamIo, Transport};
        let d = tempfile::tempdir().unwrap();
        let ssh = d.path().join("ssh");
        let args = d.path().join("args");
        let g_answer_text = g_answer(GOOD_G);
        std::fs::write(
            &ssh,
            format!(
                "#!/bin/sh\nif [ \"$3\" = \"-G\" ]; then {g_answer_text}; exit 0; fi\n\
                 printf '%s\\n' \"$@\" > '{}'\nexec cat\n",
                args.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let env = FixedEnv::standard(Some(d.path().to_str().unwrap()));
        let base = SshTransport::checked(ssh, d.path().join("known_hosts"), env.clone()).unwrap();
        let kh = d.path().join("run-pinned.known_hosts");
        std::fs::write(&kh, "").unwrap();
        let t = PinnedSsh {
            ssh: base.with_known_hosts(kh.clone()),
            _known_hosts: TempFile(kh.clone()),
        };
        let dest = ud_core::hosts::HostSpec::ssh(
            "demo-remote",
            "Demo remote",
            "update-desk",
            "demo-remote.invalid",
            None,
            None,
        )
        .unwrap();
        let (mut to_host, input) = tokio::io::duplex(1024);
        let (output, mut from_host) = tokio::io::duplex(1024);
        let io = StreamIo {
            input: Box::new(input),
            output: Box::new(output),
            limit: 1024,
        };
        let argv = vec![ud_exec::account_copy::HELPER_PATH.to_owned()];
        let run = t.run_stream(&dest, &argv, &env, io, Duration::from_secs(10));
        let feed = async {
            to_host.write_all(b"ud-xfer/1 request").await.unwrap();
            drop(to_host);
            let mut got = Vec::new();
            from_host.read_to_end(&mut got).await.unwrap();
            got
        };
        let (exit, got) = tokio::join!(run, feed);
        let exit = exit.unwrap();
        assert_eq!(exit.code, Some(0), "{exit:?}");
        assert_eq!(got, b"ud-xfer/1 request");
        let called = std::fs::read_to_string(&args).unwrap();
        assert!(
            called.contains(&format!("UserKnownHostsFile={}", kh.display())),
            "{called}"
        );
        assert!(called.contains("ud-xfer"), "{called}");
    }

    /// The product's state takes up clicked work: once `with_desk_pi_runs`
    /// gave it the desk's hosts, the dispatch starts.
    #[tokio::test]
    async fn the_desks_hosts_start_the_dispatch() {
        use std::sync::Arc;
        use ud_adapters::fetch::FixtureFetch;
        use ud_adapters::transport::{FakeTransport, FixedEnv, TransportError};
        let dir = tempfile::tempdir().unwrap();
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let store = Arc::new(ud_store::Store::open(dir.path()).unwrap());
        let checks = crate::Checks {
            transport: Arc::new(FakeTransport::new(|_, _| {
                Err(TransportError::Refused("none".into()))
            })),
            fetch: Arc::new(FixtureFetch::new()),
            docs: Arc::new(FixtureFetch::new()),
            endpoints: ud_adapters::upstream::Endpoints::default(),
            env: FixedEnv::standard(None),
            probe_timeout: Duration::from_secs(5),
        };
        let state = crate::AppState::new(
            store,
            Arc::new(ud_core::clock::SystemClock),
            crate::WebConfig {
                origin: "http://127.0.0.1:7465".into(),
                secure_cookies: false,
            },
            Some(checks),
        )
        .with_pi_updates(ud_adapters::checker_fetch::CheckerHttp::new().unwrap())
        .with_desk_pi_runs();
        assert!(state.0.pi_runs.is_some());
        let dispatch = super::start_pi_runs(&state).await.unwrap();
        assert!(dispatch.is_some());
        dispatch.unwrap().abort();
    }

    /// DESIGN 15.2.3 (the scheduled command binding): with two keys for the
    /// destination in the desk's `known_hosts`, the pinned
    /// transport trusts exactly the line of the key it was given, in its
    /// own file, which is gone once the transport is; a key the desk does
    /// not hold for the destination gives no transport.
    #[test]
    fn a_pinned_transport_trusts_only_the_key_it_was_given() {
        use std::os::unix::fs::PermissionsExt as _;
        use ud_adapters::transport::{FixedEnv, SshTransport};
        let d = tempfile::tempdir().unwrap();
        let ssh = d.path().join("ssh");
        std::fs::write(
            &ssh,
            format!(
                "#!/bin/sh\nif [ \"$3\" = \"-G\" ]; then {}; exit 0; fi\nexit 1\n",
                g_answer(GOOD_G)
            ),
        )
        .unwrap();
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (kept, other) = ("c3ludGhldGljLWtleS1h", "c3ludGhldGljLWtleS1i");
        let line = |key: &str| format!("demo-remote.invalid ssh-ed25519 {key}");
        std::fs::write(
            d.path().join("known_hosts"),
            format!(
                "{}\n{}\nother.invalid ssh-ed25519 {kept}\n",
                line(other),
                line(kept)
            ),
        )
        .unwrap();
        let env = FixedEnv::standard(Some(d.path().to_str().unwrap()));
        let base = SshTransport::checked(ssh, d.path().join("known_hosts"), env).unwrap();
        let dest = ud_core::hosts::HostSpec::ssh(
            "demo-remote",
            "Demo remote",
            "update-desk",
            "demo-remote.invalid",
            None,
            None,
        )
        .unwrap();
        let pinned = || {
            std::fs::read_dir(d.path())
                .unwrap()
                .map(|e| e.unwrap().path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("run-") && n.ends_with(".known_hosts"))
                })
                .collect::<Vec<_>>()
        };
        let fp = ud_adapters::enroll::fingerprint(kept).unwrap();
        let t = super::pinned_to(&base, &dest, &fp).unwrap();
        let files = pinned();
        assert_eq!(files.len(), 1, "{files:?}");
        assert_eq!(
            std::fs::read_to_string(&files[0]).unwrap(),
            format!("{}\n", line(kept))
        );
        drop(t);
        assert!(pinned().is_empty());
        let unknown = ud_adapters::enroll::fingerprint("c3ludGhldGljLWtleS1j").unwrap();
        assert!(super::pinned_to(&base, &dest, &unknown).is_err());
        assert!(pinned().is_empty());
    }

    /// PLAN Task 28 Part B2b: `serve`'s hosts give every run the store's
    /// trusted account helper release: none before one is read; the one
    /// read at start; and, after a start without the file, the one an
    /// earlier start trusted.
    #[test]
    fn the_desks_hosts_give_runs_the_trusted_helper_release() {
        use std::sync::Arc;
        use ud_adapters::fetch::FixtureFetch;
        use ud_adapters::transport::{FakeTransport, FixedEnv};
        use ud_exec::dispatch::RunHosts as _;
        let dir = tempfile::tempdir().unwrap();
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let state = |helper: Option<&[u8]>| {
            let store = Arc::new(ud_store::Store::open(dir.path()).unwrap());
            let checks = crate::Checks {
                transport: Arc::new(FakeTransport::new(|_, _| {
                    Err(ud_adapters::transport::TransportError::Refused(
                        "none".into(),
                    ))
                })),
                fetch: Arc::new(FixtureFetch::new()),
                docs: Arc::new(FixtureFetch::new()),
                endpoints: ud_adapters::upstream::Endpoints::default(),
                env: FixedEnv::standard(None),
                probe_timeout: Duration::from_secs(5),
            };
            let s = crate::AppState::new(
                store,
                Arc::new(ud_core::clock::SystemClock),
                crate::WebConfig {
                    origin: "http://127.0.0.1:7465".into(),
                    secure_cookies: false,
                },
                Some(checks),
            )
            .with_pi_updates(ud_adapters::checker_fetch::CheckerHttp::new().unwrap());
            match helper {
                Some(b) => s
                    .with_account_helper(ud_adapters::xfer_release::ReleaseHelper::from_bytes(
                        b.to_vec(),
                    ))
                    .unwrap(),
                None => s,
            }
        };
        let sha = |b: &[u8]| -> String {
            use sha2::Digest as _;
            sha2::Sha256::digest(b)
                .iter()
                .map(|x| format!("{x:02x}"))
                .collect()
        };
        let helper_of = |s: &crate::AppState| {
            super::DeskHosts::of(s)
                .unwrap()
                .account_helper()
                .map(|h| h.sha256.clone())
        };
        let bytes: &[u8] = b"\x7fELF synthetic helper";
        assert_eq!(helper_of(&state(None)), None);
        assert_eq!(helper_of(&state(Some(bytes))), Some(sha(bytes)));
        assert_eq!(
            helper_of(&state(None)),
            Some(sha(bytes)),
            "kept from the earlier start"
        );
        let mut hooked = bytes.to_vec();
        hooked.extend_from_slice(b"UD-XFER-TEST-HOOKS-BUILT");
        assert_eq!(
            helper_of(&state(Some(&hooked))),
            Some(sha(bytes)),
            "a refused helper keeps the trusted release"
        );
    }

    /// Review P273-C1: the product's reads (`DeskHosts::reads`) carry the
    /// run's admission into the version read. Refused, the read's one
    /// request (an `http_json_version` reader's fetch) is not made and
    /// the answer says the read was stopped; admitted, the same read is
    /// made as before. Each asks the admission once.
    #[tokio::test]
    async fn p273_c1_the_desks_reads_ask_the_runs_admission() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use ud_adapters::fetch::FixtureFetch;
        use ud_adapters::transport::{FakeTransport, FixedEnv, Transport, TransportError};
        use ud_core::checker::{Author, CheckInput};
        use ud_core::click::{ClickItem, ObservedVersion};
        use ud_core::templates::ProbeRegistry;
        use ud_exec::dispatch::RunHosts as _;
        let dir = tempfile::tempdir().unwrap();
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let store = Arc::new(ud_store::Store::open(dir.path()).unwrap());
        let refused = || -> Arc<dyn Transport> {
            Arc::new(FakeTransport::new(|_, _| {
                Err(TransportError::Refused("none".into()))
            }))
        };
        let checks = crate::Checks {
            transport: refused(),
            fetch: Arc::new(FixtureFetch::new()),
            docs: Arc::new(FixtureFetch::new()),
            endpoints: ud_adapters::upstream::Endpoints::default(),
            env: FixedEnv::standard(None),
            probe_timeout: Duration::from_secs(5),
        };
        let state = crate::AppState::new(
            store,
            Arc::new(ud_core::clock::SystemClock),
            crate::WebConfig {
                origin: "http://127.0.0.1:7465".into(),
                secure_cookies: false,
            },
            Some(checks),
        )
        .with_pi_updates(ud_adapters::checker_fetch::CheckerHttp::new().unwrap());
        let card_src = "card_version = 2\nid = \"demo-local-demo-tool\"\nname = \"Demo tool\"\n\
             kind = \"app\"\nhost = \"demo-local\"\n\
             [installed]\ntemplate = \"http_json_version\"\nurl = \"http://127.0.0.1:9/version\"\n\
             pointer = \"/version\"\n\
             [upstream]\nadapter = \"github_releases\"\nowner = \"example\"\nrepo = \"tool\"\n\
             scheme = \"semver\"\nchannel = \"stable\"\n\
             [update]\nkind = \"self_update\"\ninstall_root = \"/opt/demo\"\n[health]\n[backup]\n";
        let input = CheckInput::new(card_src, "demo-local", None, Author::Owner, vec![]);
        let sections = ud_core::checker::parse_card(&input, &ProbeRegistry::builtin())
            .unwrap()
            .machine;
        let card = ud_core::hosts::HostSpec::local("demo-local", "Demo").unwrap();
        let seen = |v: &str| ObservedVersion {
            observation: 1,
            version: v.into(),
        };
        let item = ClickItem {
            item_id: "i1".into(),
            item_key: "demo-local-demo-tool".into(),
            host_id: "demo-local".into(),
            enrolment_rev: 1,
            destination: ud_core::enrolment::Destination::Local,
            host_key: None,
            account: "update-desk".into(),
            login_key_id: "key-1".into(),
            record_id: "demo-local-demo-tool".into(),
            catalog_rev: 1,
            card_sha256: "0".repeat(64),
            installed: seen("1.2.0"),
            upstream: seen("1.3.0"),
            target_version: "1.3.0".into(),
            wrapper: None,
            user_files_on_network: false,
            apt_origins: Vec::new(),
            npm_origin: None,
            command_approval: None,
            system: None,
        };
        let hosts = super::DeskHosts::of(&state).unwrap();
        let reads = hosts.reads(refused(), &card, &item, &sections);
        for (admits, stopped) in [(false, true), (true, false)] {
            let asked = AtomicUsize::new(0);
            let admit = || {
                asked.fetch_add(1, Ordering::SeqCst);
                admits
            };
            let r = reads
                .installed(&card, &admit, ud_exec::run::ReadBinding::Run(None))
                .await;
            assert_eq!(asked.load(Ordering::SeqCst), 1, "{r:?}");
            let was_stopped =
                matches!(&r, Err(e) if e.contains(ud_adapters::admission::NOT_ADMITTED));
            assert_eq!(was_stopped, stopped, "{r:?}");
        }
    }

    /// Review P216-C4: the production path of a run's pinned `known_hosts`
    /// is one plain `UserKnownHostsFile` value, or refused with the reason.
    #[test]
    fn pinned_known_hosts_path_refuses_what_ssh_would_misread() {
        let token = "0123456789abcdef0123456789abcdef";
        let ok = pinned_known_hosts_path(Path::new("/srv/update-desk/state"), token).unwrap();
        assert_eq!(
            ok,
            Path::new("/srv/update-desk/state/run-0123456789abcdef0123456789abcdef.known_hosts")
        );
        for dir in [
            "/srv/update desk/state",
            "/srv/update\tdesk",
            "/srv/desk%h",
            "/srv/desk${HOME}",
            "/srv/~desk",
            "~/state",
            "/srv/\"desk\"",
            "/srv/'desk'",
            "/srv/desk\\x",
            "/srv/desk\u{7}",
            "relative/state",
        ] {
            let e = pinned_known_hosts_path(Path::new(dir), token).unwrap_err();
            assert!(e.contains("move the state directory"), "{dir}: {e}");
        }
    }

    /// A read through an account's login uses the helper staged in that
    /// account's own cache, never the control login's. A run's read uses it
    /// only while it is bound to the machine id and login key the run's
    /// identity check accepted (DESIGN 15.2.4): after a same-key re-image
    /// is published and staged, the run that accepted the first machine is
    /// refused before anything is sent, and a run that accepted the second
    /// uses the second's helper.
    #[tokio::test]
    async fn an_accounts_read_uses_only_the_helper_bound_to_the_runs_identity() {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use ud_core::hosts::HostSpec;
        use ud_exec::run::{
            HELPER_UNBOUND, ItemReads as _, NO_RUN_IDENTITY, ReadBinding, RunIdentity,
            read_helper_for,
        };
        let dir = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let store = Arc::new(ud_store::Store::open(dir.path()).unwrap());
        let card = HostSpec::ssh(
            "demo-remote",
            "Demo",
            "update-desk",
            "192.0.2.10",
            None,
            None,
        )
        .unwrap()
        .with_accounts(&[("demo", None)])
        .unwrap();
        let demo = card.login_as("demo").unwrap();
        let row = |sha: char, path: &str| ud_store::ReadHelper {
            host: "demo-remote".into(),
            platform: "linux-x86_64".into(),
            sha256: sha.to_string().repeat(64),
            path: path.into(),
            hash_program: "sha256sum".into(),
            staged_at: chrono::Utc::now(),
        };
        let control = row(
            'a',
            "/var/lib/update-desk/.cache/update-desk/helper/a/ud-read-helper",
        );
        store.set_read_helper(&control).unwrap();
        let sha = |login: &HostSpec, b: ReadBinding<'_>| {
            read_helper_for(&store, "demo-remote", &card, login, b).map(|h| h.map(|h| h.sha256))
        };
        assert_eq!(sha(&card, ReadBinding::Run(None)), Ok(Some("a".repeat(64))));
        assert_eq!(
            sha(&demo, ReadBinding::Run(None)),
            Err(NO_RUN_IDENTITY.to_owned())
        );
        let key = "a".repeat(64);
        let account = |name: &str, dedicated| ud_core::enrolment::EnrolledAccount {
            name: name.into(),
            dedicated,
            login_key_id: key.clone(),
            user_manager: true,
        };
        store
            .record_host_enrolment(&ud_core::enrolment::HostEnrolment {
                host_id: "demo-remote".into(),
                destination: ud_core::enrolment::Destination::Ssh {
                    address: "192.0.2.10".into(),
                    port: 22,
                },
                host_key: Some(format!("SHA256:{}", "A".repeat(43))),
                accounts: vec![account("demo", false), account("update-desk", true)],
                exploration_roots: Vec::new(),
                account_homes: None,
                capability: ud_core::enrolment::HostCapability {
                    systemd: true,
                    wrapper: None,
                    wrapper_trusted: false,
                    dpkg_repack: false,
                    clock_offset_ms: 0,
                    observed_at: chrono::Utc::now(),
                    separation: None,
                    separation_result: None,
                },
            })
            .unwrap();
        store
            .set_host_key(
                "demo-remote",
                &ud_store::HostKey {
                    fingerprint: "SHA256:key-a".into(),
                    key_type: "ssh-ed25519".into(),
                    enrolled_at: chrono::Utc::now(),
                },
            )
            .unwrap();
        let machine = |m: char| {
            store
                .record_probed_machine(
                    "demo-remote",
                    Some("SHA256:key-a"),
                    Some(&m.to_string().repeat(64)),
                    chrono::Utc::now(),
                )
                .unwrap();
        };
        let stage = |h: char| {
            let checked = store.account_binding(&card).unwrap();
            let staged = row(
                h,
                &format!("/home/demo/.cache/update-desk/helper/{h}/ud-read-helper"),
            );
            assert!(
                store
                    .publish_staging(
                        &card,
                        &ud_store::StagePublication {
                            control: &control,
                            accounts: &[("demo".to_owned(), Some(staged))],
                            checked: &checked,
                        },
                    )
                    .unwrap()
            );
        };
        let first = RunIdentity {
            machine: "1".repeat(64),
            login_key_id: key.clone(),
        };
        let second = RunIdentity {
            machine: "2".repeat(64),
            login_key_id: key.clone(),
        };
        machine('1');
        stage('b');
        let b = Ok(Some("b".repeat(64)));
        assert_eq!(sha(&demo, ReadBinding::Run(Some(&first))), b);
        assert_eq!(sha(&card, ReadBinding::Run(None)), Ok(Some("a".repeat(64))));
        assert_eq!(
            sha(&demo, ReadBinding::Run(None)),
            Err(NO_RUN_IDENTITY.to_owned())
        );
        let other_key = RunIdentity {
            machine: "1".repeat(64),
            login_key_id: "b".repeat(64),
        };
        assert_eq!(
            sha(&demo, ReadBinding::Run(Some(&other_key))),
            Err(HELPER_UNBOUND.to_owned())
        );

        machine('2');
        assert_eq!(
            sha(&demo, ReadBinding::Run(Some(&first))),
            Err(HELPER_UNBOUND.to_owned())
        );
        stage('c');
        assert_eq!(
            sha(&demo, ReadBinding::Run(Some(&first))),
            Err(HELPER_UNBOUND.to_owned())
        );
        assert_eq!(
            sha(&demo, ReadBinding::Run(Some(&second))),
            Ok(Some("c".repeat(64)))
        );

        let sent = Arc::new(AtomicUsize::new(0));
        let transport = {
            let sent = sent.clone();
            ud_adapters::transport::FakeTransport::new(move |_, _| {
                sent.fetch_add(1, Ordering::SeqCst);
                Err(ud_adapters::transport::TransportError::Refused(
                    "none".into(),
                ))
            })
        };
        let card_src = r#"id = "demo-remote-demo-tool"
name = "Demo tool"
kind = "app"
host = "demo-remote"
card_version = 2

[installed]
template = "file_version"
root = "/home/demo/app"
path = "VERSION"
parser = { kind = "first_line" }

[upstream]
adapter = "github_releases"
owner = "example"
repo = "tool"
scheme = "semver"
channel = "stable"

[update]
kind = "self_update"
install_root = "/home/demo/app"

[health]

[backup]
"#;
        let input = ud_core::checker::CheckInput::new(
            card_src,
            "demo-remote",
            None,
            ud_core::checker::Author::Owner,
            vec![],
        );
        let sections =
            ud_core::checker::parse_card(&input, &ud_core::templates::ProbeRegistry::builtin())
                .unwrap()
                .machine;
        let seen = |v: &str| ud_core::click::ObservedVersion {
            observation: 1,
            version: v.into(),
        };
        let clock: Arc<dyn ud_core::clock::Clock> = Arc::new(ud_core::clock::SystemClock);
        let reads = super::DeskReads {
            transport: Arc::new(transport),
            store: store.clone(),
            card: card.clone(),
            item: ud_core::click::ClickItem {
                item_id: "i1".into(),
                item_key: "demo-remote-demo-tool".into(),
                host_id: "demo-remote".into(),
                enrolment_rev: 1,
                destination: ud_core::enrolment::Destination::Ssh {
                    address: "192.0.2.10".into(),
                    port: 22,
                },
                host_key: Some("SHA256:key-a".into()),
                account: "demo".into(),
                login_key_id: key.clone(),
                record_id: "demo-remote-demo-tool".into(),
                catalog_rev: 1,
                card_sha256: "0".repeat(64),
                installed: seen("1.2.0"),
                upstream: seen("1.3.0"),
                target_version: "1.3.0".into(),
                wrapper: None,
                user_files_on_network: false,
                apt_origins: Vec::new(),
                npm_origin: None,
                command_approval: None,
                system: None,
            },
            sections,
            env: ud_adapters::transport::FixedEnv::standard(None),
            upstream: Arc::new(ud_adapters::checker_fetch::CheckerHttp::new().unwrap()),
            fetch: Arc::new(ud_adapters::fetch::FixtureFetch::new()),
            endpoints: ud_adapters::upstream::Endpoints::default(),
            redactor: Arc::new(ud_core::redact::Redactor::new(clock)),
            timeout: Duration::from_secs(5),
            signer: std::sync::Weak::new(),
        };
        let r = reads
            .installed(&demo, &|| true, ReadBinding::Run(Some(&first)))
            .await;
        assert_eq!(r, Err(HELPER_UNBOUND.to_owned()));
        assert_eq!(sent.load(Ordering::SeqCst), 0);

        assert_eq!(
            store
                .forget_account_read_helpers("demo-remote", &[])
                .unwrap(),
            vec!["demo".to_owned()]
        );
        assert_eq!(sha(&demo, ReadBinding::Run(Some(&second))), Ok(None));
    }
}
