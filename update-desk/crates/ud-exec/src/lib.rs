//! The executor (DESIGN 5): the only component that changes a host.
//!
//! It runs an approved batch from its frozen snapshot alone. The catalog,
//! host table and resolver are never read; every transition reloads the
//! stored snapshot and recomputes its hash. Items move by compare-and-set;
//! resources are durable holds; a dispatch is recorded before its process
//! starts and is never repeated; an outcome that cannot be known becomes
//! `uncertain`, quarantines the item's resources and waits for the owner.
//! Verification is an independent probe, never a step's exit code.
//!
//! Unpinned items (owner-attested custom pairs) add the safeguards of
//! DESIGN 4.2 around their step (`unpinned.rs`).

use std::time::Duration;

use chrono::{DateTime, Utc};
use ud_adapters::fetch::{DEFAULT_MAX_BYTES, HttpFetch};
use ud_adapters::transport::{FixedEnv, Transport, TransportError};
use ud_core::canonical::hex;
use ud_core::clock::Clock;
use ud_core::evidence::{Axis, CheckOrigin, NewObservation, ObsState, ReadingSource};
use ud_core::hosts::HostSpec;
use ud_core::plan::{Destination, ProbeSpec, StepEnv};
use ud_core::snapshot::{Snapshot, SnapshotItem};
use ud_core::templates::Parser;
use ud_store::{
    CheckScope, ClaimOutcome, DispatchRefusal, DispatchRequest, ItemRow, LiftError, ReadyOutcome,
    ResumeState, StopKind, Store, StoreError, SupervisedLink,
};

pub mod account_copy;
pub mod commands;
pub mod dispatch;
pub mod driver;
pub mod held;
pub mod prestart;
mod resources;
pub mod run;
pub mod screen;
mod supervised;
mod transport_events;
mod unpinned;
pub mod verify;

pub use resources::{check_quiescence, lift_quarantine};
pub use supervised::{Stage, StepStart, Supervisor, SupervisorConfig};
pub use unpinned::{Listing, parse_listing};

/// Who runs the item: Update Desk alone, or a desk task working for one
/// step request (DESIGN 5.3).
#[derive(Clone, Copy)]
pub(crate) enum Mode<'a> {
    Desk,
    Supervised(SupervisedLink<'a>, &'a supervised::Hook),
}

/// Output kept per stream of a probe.
pub const OUTPUT_LIMIT: usize = 256 * 1024;

/// Output read per stream of a step. Exceeding it kills the step's process
/// group, so the outcome is unknown (`uncertain`); installers are chatty,
/// so the cap is generous.
pub const STEP_OUTPUT_LIMIT: usize = 8 * 1024 * 1024;

pub struct ExecContext<'a> {
    pub store: &'a Store,
    pub transport: &'a dyn Transport,
    pub fetch: &'a dyn HttpFetch,
    /// Where the frozen upstream queries of unpinned steps are re-run.
    pub endpoints: &'a ud_adapters::upstream::Endpoints,
    pub clock: &'a dyn Clock,
    /// Applied to step output before it is stored.
    pub redact: &'a (dyn Fn(&str) -> String + Send + Sync),
    /// How long a step may run before it is treated as lost (DESIGN 5.2:
    /// a step that times out becomes `uncertain`, never `step_failed`).
    pub step_timeout: Duration,
    pub probe_timeout: Duration,
    /// Lease length; renewed while a step runs.
    pub lease: Duration,
    /// Wait between attempts to acquire a held resource.
    pub poll: Duration,
}

#[derive(Debug, thiserror::Error)]
pub enum ExecError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("unknown batch {0:?}")]
    UnknownBatch(String),
    #[error("the stored snapshot does not match its hash")]
    HashMismatch,
    #[error("the batch is {0}, not approved")]
    NotApproved(String),
    #[error(transparent)]
    Lift(LiftError),
    /// The batch is supervised by the assistant: *Start supervised run*
    /// binds it, and it advances one step per `ud_step_next`.
    #[error("the batch is supervised by the assistant")]
    Supervised,
    /// Something else moved the item; this executor stopped acting on it.
    #[error("item {item} of batch {batch} changed under the executor (now {state})")]
    LostItem {
        batch: String,
        item: String,
        state: String,
    },
}

/// The final batch state and each item's state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchOutcome {
    pub state: String,
    pub items: Vec<(String, String)>,
}

pub(crate) fn load(store: &Store, batch_id: &str) -> Result<(Snapshot, String), ExecError> {
    match store.load_snapshot(batch_id) {
        Ok(Some((s, sha))) => Ok((s, hex(&sha))),
        Ok(None) => Err(ExecError::UnknownBatch(batch_id.to_owned())),
        Err(StoreError::Corrupt(_)) => Err(ExecError::HashMismatch),
        Err(e) => Err(e.into()),
    }
}

/// The host to run on, built from the frozen destination only.
pub fn host_of(d: &Destination) -> Result<HostSpec, String> {
    match d.transport.as_str() {
        "local" => HostSpec::local(&d.host_id, &d.host_id).map_err(|e| e.to_string()),
        "ssh" => {
            let (Some(user), Some(host)) = (&d.ssh_user, &d.ssh_host) else {
                return Err("the snapshot has no SSH destination".into());
            };
            HostSpec::ssh(
                &d.host_id,
                &d.host_id,
                user,
                host,
                d.ssh_port.map(u32::from),
                d.identity_path.as_deref(),
            )
            .map_err(|e| e.to_string())
        }
        other => Err(format!("unknown transport {other:?}")),
    }
}

pub(crate) fn fixed_env(e: &StepEnv) -> FixedEnv {
    FixedEnv {
        path: e.path.clone(),
        lang: e.lang.clone(),
        home: e.home.clone(),
    }
}

/// Where a verification probe's reading comes from (review P304), fixed
/// before the probe runs: a desk-side fetch for an HTTP probe, the desk's
/// own process on a local host, and otherwise the host's login.
pub fn verification_source(
    store: &Store,
    host_id: &str,
    spec: &ProbeSpec,
) -> Result<ReadingSource, String> {
    if matches!(spec, ProbeSpec::HttpGet { .. }) {
        return Ok(ReadingSource::Desk);
    }
    let card = store
        .current_catalog()
        .map_err(|e| e.to_string())?
        .and_then(|(_, c)| c.host(host_id).cloned());
    match card {
        Some(h) if h.transport == ud_core::hosts::Transport::Local => Ok(ReadingSource::Desk),
        _ => Ok(ReadingSource::Transport {
            wrapperless_policy_rev: None,
        }),
    }
}

/// Runs a verification probe with its source fixed first
/// ([`verification_source`]): the source, and what the probe saw. A source
/// that cannot be read refuses the reading before it starts.
pub async fn verification_probe(
    ctx: &ExecContext<'_>,
    host: &HostSpec,
    host_id: &str,
    spec: &ProbeSpec,
) -> (ReadingSource, Result<ProbeResult, String>) {
    let source = match verification_source(ctx.store, host_id, spec) {
        Ok(s) => s,
        Err(e) => {
            return (
                ReadingSource::Desk,
                Err(format!("the reading's source: {e}")),
            );
        }
    };
    let seen = run_probe(ctx, host, spec).await;
    (source, seen)
}

/// What a probe saw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeResult {
    pub version: String,
    pub path: Option<String>,
}

/// Runs a frozen probe spec. Read-only by construction of the templates it
/// was rendered from.
pub async fn run_probe(
    ctx: &ExecContext<'_>,
    host: &HostSpec,
    spec: &ProbeSpec,
) -> Result<ProbeResult, String> {
    match spec {
        ProbeSpec::Argv {
            argv,
            parser,
            stream,
            env,
            ..
        } => {
            let out = ctx
                .transport
                .run(host, argv, &fixed_env(env), OUTPUT_LIMIT, ctx.probe_timeout)
                .await
                .map_err(|e| e.to_string())?;
            if out.code != Some(0) {
                return Err(match out.code {
                    Some(c) => format!("the probe exited {c}"),
                    None => "the probe was killed".into(),
                });
            }
            let text = match stream {
                ud_core::templates::Stream::Stdout => &out.stdout,
                ud_core::templates::Stream::Stderr => &out.stderr,
            };
            let version = parser
                .parse(text)
                .ok_or_else(|| "the probe output had no version".to_owned())?;
            Ok(ProbeResult {
                version,
                path: out.program_path,
            })
        }
        ProbeSpec::HttpGet { url, pointer, .. } => {
            let r = ctx
                .fetch
                .get(url, "application/json", DEFAULT_MAX_BYTES)
                .await
                .map_err(|e| e.to_string())?;
            if r.status != 200 {
                return Err(format!("the endpoint answered {}", r.status));
            }
            let body = String::from_utf8_lossy(&r.body);
            let version = Parser::JsonPointer {
                pointer: pointer.clone(),
            }
            .parse(&body)
            .ok_or_else(|| "the response had no version".to_owned())?;
            Ok(ProbeResult {
                version,
                path: None,
            })
        }
    }
}

const DRIFT_NODE: &str = "Node changed since approval";
const DRIFT_DEST: &str = "destination, host key or effective user differs";
const DRIFT_INSTALLED: &str =
    "installed version or executable path differs from snapshot before a step";
const DRIFT_ARTIFACT: &str = "artifact bytes differ from snapshot";

/// Preflight (DESIGN 4.4 stop conditions): identity, host key, installed
/// version and path, artifact bytes. `Err` names the stop condition.
async fn preflight(
    ctx: &ExecContext<'_>,
    host: &HostSpec,
    it: &SnapshotItem,
) -> Result<(), String> {
    let d = &it.destination;
    if d.transport == "ssh" {
        let enrolled = ctx
            .store
            .host_key(&d.host_id)
            .map_err(|e| e.to_string())?
            .map(|k| k.fingerprint);
        if enrolled.is_none() || enrolled != d.host_key_fingerprint {
            return Err(format!("{DRIFT_DEST}: host key"));
        }
    }
    if d.effective_user.is_some() || d.effective_uid.is_some() {
        let env = it
            .steps
            .first()
            .map(|s| fixed_env(&s.env))
            .unwrap_or_else(|| FixedEnv::standard(None));
        let id = |flag: &'static str| {
            let env = env.clone();
            async move {
                let out = ctx
                    .transport
                    .run(
                        host,
                        &["id".to_owned(), flag.to_owned()],
                        &env,
                        4096,
                        ctx.probe_timeout,
                    )
                    .await
                    .map_err(|e| format!("{DRIFT_DEST}: identity probe failed ({e})"))?;
                if out.code != Some(0) {
                    return Err(format!("{DRIFT_DEST}: identity probe failed"));
                }
                Ok::<_, String>(out.stdout.trim().to_owned())
            }
        };
        let user = id("-un").await?;
        let uid = id("-u").await?;
        if d.effective_user.as_deref().is_some_and(|u| u != user)
            || d.effective_uid.is_some_and(|u| u.to_string() != uid)
        {
            return Err(format!("{DRIFT_DEST}: effective user is {user} ({uid})"));
        }
    }
    let seen = run_probe(ctx, host, &it.preflight_probe)
        .await
        .map_err(|e| format!("{DRIFT_INSTALLED}: {e}"))?;
    if seen.version != it.installed.version {
        return Err(format!(
            "{DRIFT_INSTALLED}: installed {} (approved from {})",
            seen.version, it.installed.version
        ));
    }
    if let (Some(was), Some(now)) = (&it.installed.observed_path, &seen.path)
        && was != now
    {
        return Err(format!(
            "{DRIFT_INSTALLED}: executable now at {now} (was {was})"
        ));
    }
    // Owner decision 16: npm still runs on the approved Node. Which Node
    // that is, is resolved again from the frozen npm's `#!` line and the
    // frozen PATH, before its version is checked (review P21-C2). Local
    // hosts only: SSH execution is not supported yet.
    if let Some(e) = &it.engine {
        let step = it
            .steps
            .first()
            .ok_or_else(|| format!("{DRIFT_NODE}: no step"))?;
        let npm = step
            .argv
            .first()
            .ok_or_else(|| format!("{DRIFT_NODE}: no npm"))?;
        if !ud_adapters::render::absolute_path_only(&step.env.path) {
            return Err(format!(
                "{DRIFT_NODE}: the step's PATH has a relative or empty entry"
            ));
        }
        let node = ud_adapters::render::script_interpreter(npm, &step.env.path)
            .map_err(|err| format!("{DRIFT_NODE}: {err}"))?;
        if node != e.node_path {
            return Err(format!(
                "{DRIFT_NODE}: npm now runs on {node} (was {})",
                e.node_path
            ));
        }
        let seen = run_probe(ctx, host, &e.probe)
            .await
            .map_err(|err| format!("{DRIFT_NODE}: {err}"))?;
        if seen.version != e.node_version {
            return Err(format!(
                "{DRIFT_NODE}: Node {} at {} (approved with {}, which satisfied {})",
                seen.version, e.node_path, e.node_version, e.requirement
            ));
        }
        if seen.path.as_deref() != Some(e.node_path.as_str()) {
            return Err(format!(
                "{DRIFT_NODE}: the Node probe ran {} (approved {})",
                seen.path.as_deref().unwrap_or("an unknown program"),
                e.node_path
            ));
        }
    }
    if let Some(a) = &it.target.artifact {
        let bytes =
            std::fs::read(&a.local_path).map_err(|_| format!("{DRIFT_ARTIFACT}: missing"))?;
        let sha = {
            use sha2::{Digest, Sha512};
            hex(&Sha512::digest(&bytes))
        };
        if sha != a.sha512 {
            return Err(DRIFT_ARTIFACT.to_owned());
        }
    }
    Ok(())
}

fn claim_id() -> String {
    let mut b = [0u8; 8];
    let _ = getrandom::fill(&mut b);
    format!("claim-{}", hex(&b))
}

/// Every resource the item holds: its steps' and an unpinned step's own,
/// and the remedy obligations it inherited (DESIGN 5.3 point 9), so a
/// quarantine on any of them blocks its claim.
pub(crate) fn resources(it: &SnapshotItem) -> Vec<String> {
    it.resources()
}

/// The item state a verification result means, and, when the store can
/// attribute it to the record's current probe, a published installed
/// observation from an independent check (origin `verification`). The
/// frozen probe is published only while the record's current installed
/// probe revision is the one it was frozen under (the revision covers the
/// destination too); otherwise the result stays the batch's own event
/// (review P17-C7). The item's verification event is recorded by the
/// caller either way, so the Batches page never depends on this.
fn record_verification(
    ctx: &ExecContext<'_>,
    it: &SnapshotItem,
    result: &Result<ProbeResult, String>,
    source: ReadingSource,
    at: DateTime<Utc>,
) -> &'static str {
    let template = match &it.verify.probe {
        ProbeSpec::Argv { template, .. } | ProbeSpec::HttpGet { template, .. } => template.as_str(),
    };
    let metadata = ["npm_global_version@", "pip_version@", "dpkg_version@"]
        .iter()
        .any(|p| template.starts_with(p));
    let ok_state = if metadata {
        ObsState::MetadataOnly
    } else {
        ObsState::Verified
    };
    // A version or path that needed redaction is not evidence: it is never
    // compared or published, as in the check runner (review P25-C4).
    let tainted = |s: &str| (ctx.redact)(s) != s;
    if let Ok(r) = result
        && (tainted(&r.version) || r.path.as_deref().is_some_and(tainted))
    {
        return "verify_unavailable";
    }
    let (state, item_state) = match result {
        Ok(r) if r.version == it.verify.expect => (ok_state, "verified_installed"),
        Ok(_) => (ok_state, "verify_mismatch"),
        Err(_) => (ObsState::Unknown, "verify_unavailable"),
    };
    let publish = || -> Result<(), StoreError> {
        let Some(frozen) = it.probe_rev else {
            return Ok(());
        };
        if ctx.store.probe_rev(&it.record_id, Axis::Installed)? != Some(frozen) {
            return Ok(());
        }
        let h = ctx.store.begin_check(
            CheckScope::Records(vec![it.record_id.clone()]),
            CheckOrigin::Verification,
            at,
        )?;
        let mut o = NewObservation::new(&it.record_id, Axis::Installed, state, at);
        o.adapter = template.to_owned();
        o.target = format!("{} (verification)", it.destination.host_id);
        match result {
            Ok(r) => {
                o.parsed_version = Some(r.version.clone());
                o.observed_path = r.path.clone();
            }
            Err(_) => o.error_class = Some("verify_unavailable".into()),
        }
        let appended = ctx
            .store
            .append_observation_for_probe(&h, o, frozen, source);
        ctx.store.finish_check(&h, at)?;
        appended.map(drop)
    };
    let _ = publish();
    item_state
}

fn verification_text(it: &SnapshotItem, result: &Result<ProbeResult, String>) -> String {
    match result {
        Ok(r) => format!(
            "observed version {}{} (expected {})",
            r.version,
            r.path
                .as_deref()
                .map(|p| format!(" at {p}"))
                .unwrap_or_default(),
            it.verify.expect
        ),
        Err(e) => format!("verification unavailable: {e}"),
    }
}

/// Awaits `fut` with the item's lease renewed while it runs. Also returns
/// whether the lease was kept throughout: `false` when a renewal, or the
/// final one when `fut` ends, found it lapsed or owned by another claim
/// (review P18-C4).
async fn leased<F: std::future::Future>(
    ctx: &ExecContext<'_>,
    batch_id: &str,
    item_id: &str,
    claim: &str,
    fut: F,
) -> (F::Output, bool) {
    let lease = chrono::Duration::from_std(ctx.lease).unwrap_or(chrono::Duration::minutes(5));
    let renew = || {
        matches!(
            ctx.store
                .renew_lease(batch_id, item_id, claim, lease, ctx.clock),
            Ok(true)
        )
    };
    let mut kept = true;
    tokio::pin!(fut);
    let mut tick = tokio::time::interval(ctx.lease / 3);
    let r = loop {
        tokio::select! {
            r = &mut fut => break r,
            _ = tick.tick() => kept &= renew(),
        }
    };
    kept &= renew();
    (r, kept)
}

/// The store, with every free-text detail, reason and event passed through
/// the context's redactor before it is written (review P24-C4). Transport
/// and probe errors can quote anything a host printed. Other calls go to
/// the store unchanged.
struct Scrubbed<'a, 'c>(&'a ExecContext<'c>);

impl std::ops::Deref for Scrubbed<'_, '_> {
    type Target = Store;
    fn deref(&self) -> &Store {
        self.0.store
    }
}

impl Scrubbed<'_, '_> {
    fn scrub(&self, s: &str) -> String {
        (self.0.redact)(s)
    }

    fn transition(
        &self,
        b: &str,
        i: &str,
        from: &str,
        to: &str,
        detail: Option<&str>,
        at: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        let d = detail.map(|d| self.scrub(d));
        self.0.store.transition(b, i, from, to, d.as_deref(), at)
    }

    fn settle_item(
        &self,
        b: &str,
        i: &str,
        from: &str,
        to: &str,
        detail: Option<&str>,
        at: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        let d = detail.map(|d| self.scrub(d));
        self.0.store.settle_item(b, i, from, to, d.as_deref(), at)
    }

    fn mark_uncertain(
        &self,
        b: &str,
        i: &str,
        reason: &str,
        at: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        self.0.store.mark_uncertain(b, i, &self.scrub(reason), at)
    }

    fn add_item_event(
        &self,
        b: &str,
        i: &str,
        kind: &str,
        detail: &str,
        at: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        self.0
            .store
            .add_item_event(b, i, kind, &self.scrub(detail), at)
    }

    /// Settles a `verifying` item in its verification's state. On
    /// `verified_installed`, the remedy obligations its snapshot froze, and
    /// only those, are cleared in the same transaction (DESIGN 5.3 point
    /// 9; review P85-C2).
    fn settle_verified(
        &self,
        b: &str,
        it: &SnapshotItem,
        to: &str,
        detail: &str,
        at: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        let frozen: Vec<i64> = it.inherited_resources.iter().map(|o| o.id).collect();
        self.0.store.settle_item_clearing(
            b,
            &it.item_id,
            "verifying",
            to,
            Some(&self.scrub(detail)),
            &frozen,
            at,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_dispatch(
        &self,
        dispatch_id: i64,
        exit_code: Option<i32>,
        stdout_sha256: Option<&str>,
        stderr_sha256: Option<&str>,
        note: Option<&str>,
        release_on_failure: bool,
        at: DateTime<Utc>,
    ) -> Result<Option<String>, StoreError> {
        let n = note.map(|n| self.scrub(n));
        self.0.store.finish_dispatch(
            dispatch_id,
            exit_code,
            stdout_sha256,
            stderr_sha256,
            n.as_deref(),
            release_on_failure,
            at,
        )
    }
}

/// The error for a compare-and-set this executor lost: something else
/// moved the item, so nothing further is done to it (review P17-C3).
fn lost(store: &Store, batch_id: &str, item_id: &str) -> ExecError {
    let state = match store.batch_item(batch_id, item_id) {
        Ok(Some(r)) => r.state,
        Ok(None) => "missing".into(),
        Err(e) => format!("unreadable ({e})"),
    };
    ExecError::LostItem {
        batch: batch_id.to_owned(),
        item: item_id.to_owned(),
        state,
    }
}

/// An item claimed with its resources, preflighted and `ready`.
pub(crate) struct Prepared {
    pub(crate) claim: String,
    pub(crate) host: HostSpec,
    /// An unpinned step's collateral baseline.
    pub(crate) before: Option<Listing>,
    pub(crate) needed: Vec<String>,
}

/// How a dispatched step left its item.
pub(crate) enum StepEnd {
    /// It exited 0: the item is `step_done`.
    Done,
    /// The item ended in this state.
    Final(String),
}

/// Claims a pending item together with every resource, waiting while
/// another item holds one; expiry, Stop and the clock are re-checked on
/// every attempt. `Err` is the state the item ended in instead.
async fn claim_waiting(
    ctx: &ExecContext<'_>,
    b: &str,
    i: &str,
    needed: &[String],
    expires_at: DateTime<Utc>,
) -> Result<Result<String, String>, ExecError> {
    let store = &Scrubbed(ctx);
    let now = || ctx.clock.now_utc();
    let lease = chrono::Duration::from_std(ctx.lease).unwrap_or(chrono::Duration::minutes(5));
    let claim = claim_id();
    let mut announced = None::<String>;
    loop {
        let refuse = if store.stop_requested(b)? {
            Some("approval expired, stopped or revoked before the step starts (stopped)")
        } else if now() >= expires_at {
            Some("approval expired, stopped or revoked before the step starts (expired)")
        } else {
            None
        };
        if let Some(reason) = refuse {
            if !store.transition(b, i, "pending", "not_started", Some(reason), now())? {
                return Err(lost(store, b, i));
            }
            return Ok(Err("not_started".into()));
        }
        match store.claim_with_resources(b, i, &claim, now() + lease, needed, now())? {
            ClaimOutcome::Claimed => return Ok(Ok(claim)),
            ClaimOutcome::Lost { .. } => return Err(lost(store, b, i)),
            ClaimOutcome::Waiting {
                resource,
                quarantined,
            } => {
                let text = waiting_text(&resource, quarantined);
                if announced.as_deref() != Some(text.as_str()) {
                    store.add_item_event(b, i, "waiting", &text, now())?;
                    announced = Some(text);
                }
                tokio::time::sleep(ctx.poll).await;
            }
        }
    }
}

pub(crate) fn waiting_text(resource: &str, quarantined: bool) -> String {
    if quarantined {
        format!("{resource} is quarantined: an earlier installer may still be running")
    } else {
        format!("Waiting for {resource}")
    }
}

/// Ends the item in `to` from `from`, releasing its held resources in the
/// same transaction.
fn settle(
    store: &Scrubbed<'_, '_>,
    b: &str,
    i: &str,
    from: &str,
    to: &'static str,
    reason: &str,
    at: DateTime<Utc>,
) -> Result<String, ExecError> {
    if !store.settle_item(b, i, from, to, Some(reason), at)? {
        return Err(lost(store, b, i));
    }
    Ok(to.into())
}

/// Preflight of a claimed item, then `ready` (DESIGN 4.4). `Err` is the
/// state the item ended in instead. Under supervision the move to `ready`
/// is refused while a stop is set (DESIGN 5.3 point 7).
async fn prepare(
    ctx: &ExecContext<'_>,
    b: &str,
    it: &SnapshotItem,
    claim: String,
    needed: Vec<String>,
    mode: Mode<'_>,
) -> Result<Result<Prepared, String>, ExecError> {
    let store = &Scrubbed(ctx);
    let i = it.item_id.as_str();
    let now = || ctx.clock.now_utc();
    let host = match host_of(&it.destination) {
        Ok(h) => h,
        Err(e) => {
            return settle(
                store,
                b,
                i,
                "claimed",
                "needs_decision",
                &format!("{DRIFT_DEST}: {e}"),
                now(),
            )
            .map(Err);
        }
    };
    if let Err(reason) = leased(ctx, b, i, &claim, preflight(ctx, &host, it)).await.0 {
        return settle(store, b, i, "claimed", "needs_decision", &reason, now()).map(Err);
    }
    // Unpinned steps: revalidation, candidate and a complete listing, just
    // before the pre-dispatch transaction (DESIGN 4.2, safeguards 3-5).
    let before = match &it.unpinned {
        Some(u) => match leased(
            ctx,
            b,
            i,
            &claim,
            unpinned::before_dispatch(ctx, &host, it, u),
        )
        .await
        .0
        {
            Ok(l) => Some(l),
            Err(reason) => {
                return settle(store, b, i, "claimed", "needs_decision", &reason, now()).map(Err);
            }
        },
        None => None,
    };
    match mode {
        Mode::Desk => {
            if !store.transition(b, i, "claimed", "ready", None, now())? {
                return Err(lost(store, b, i));
            }
        }
        Mode::Supervised(..) => match store.ready_after_preflight(b, i, &claim, now())? {
            ReadyOutcome::Ready => {}
            ReadyOutcome::Lost => return Err(lost(store, b, i)),
            ReadyOutcome::Stopped(stop) => {
                let (to, reason) = stop.before_dispatch(false);
                return settle(store, b, i, "claimed", to, reason, now()).map(Err);
            }
        },
    }
    Ok(Ok(Prepared {
        claim,
        host,
        before,
        needed,
    }))
}

/// Dispatches step `idx` of a `ready` item and records how it ended. A
/// step whose outcome cannot be known leaves the item `needs_decision`
/// after `uncertain`, with its resources quarantined.
async fn dispatch_step(
    ctx: &ExecContext<'_>,
    b: &str,
    sha: &str,
    it: &SnapshotItem,
    idx: usize,
    p: &Prepared,
    mode: Mode<'_>,
) -> Result<StepEnd, ExecError> {
    let store = &Scrubbed(ctx);
    let i = it.item_id.as_str();
    let now = || ctx.clock.now_utc();
    let cas = |ok: bool| if ok { Ok(()) } else { Err(lost(store, b, i)) };
    let step = &it.steps[idx];
    let host = &p.host;
    // Every action reloads the stored snapshot and checks its hash.
    let current = load(store, b).map(|(_, s)| s);
    if !matches!(&current, Ok(s) if s == sha) {
        settle(
            store,
            b,
            i,
            "ready",
            "needs_decision",
            "the stored snapshot no longer matches its hash",
            now(),
        )?;
        return Err(ExecError::HashMismatch);
    }
    let req = DispatchRequest {
        batch_id: b,
        item_id: i,
        claim_id: &p.claim,
        step_id: &step.step_id,
        step_index: idx as i64,
        resources: &p.needed,
        expected_sha: sha,
    };
    let link = match mode {
        Mode::Desk => None,
        Mode::Supervised(l, _) => Some(l),
    };
    let dispatch = match store.begin_dispatch_linked(&req, link, ctx.clock)? {
        Ok((id, _)) => id,
        // Not this executor's item any more: leave it alone.
        Err(DispatchRefusal::LostClaim | DispatchRefusal::NotReady { .. }) => {
            return Err(lost(store, b, i));
        }
        Err(DispatchRefusal::Stopped | DispatchRefusal::NotDelegated)
            if matches!(mode, Mode::Supervised(..)) =>
        {
            let (to, reason) = StopKind::Batch.before_dispatch(idx > 0);
            return settle(store, b, i, "ready", to, reason, now()).map(StepEnd::Final);
        }
        Err(DispatchRefusal::ItemStopped) => {
            let (to, reason) = StopKind::Item.before_dispatch(idx > 0);
            return settle(store, b, i, "ready", to, reason, now()).map(StepEnd::Final);
        }
        Err(refusal) => {
            let to = if idx == 0 {
                "not_started"
            } else {
                "needs_decision"
            };
            return settle(store, b, i, "ready", to, &refusal.text(), now()).map(StepEnd::Final);
        }
    };
    if let Mode::Supervised(_, hook) = mode {
        hook.at(Stage::Dispatched);
    }
    // The dispatch is committed and the step not started (VM stage A).
    ud_store::faults::failpoint("dispatch.after_commit");
    let env = fixed_env(&step.env);
    let run = ctx
        .transport
        .run(host, &step.argv, &env, STEP_OUTPUT_LIMIT, ctx.step_timeout);
    let (result, kept) = leased(ctx, b, i, &p.claim, run).await;
    let unknown = match result {
        // The claim lapsed while the step ran (the executor stalled past
        // its lease): treated as lost, whatever the exit (DESIGN 5.2;
        // review P18-C4).
        r if !kept => format!(
            "the claim's lease ran out while the step ran ({})",
            match &r {
                Ok(out) => match out.code {
                    Some(c) => format!("it later exited {c}"),
                    None => "it was killed by a signal".into(),
                },
                Err(e) => e.to_string(),
            }
        ),
        // A signal death is not an exit: what the process started may
        // still run (review P17-C5).
        Ok(out) if out.code.is_none() => "killed by a signal".to_owned(),
        Ok(out) => {
            // The step exited and its exit is not recorded (VM stage A).
            ud_store::faults::failpoint("dispatch.before_exit_record");
            let o = store.put_evidence((ctx.redact)(&out.stdout).as_bytes())?;
            let e = store.put_evidence((ctx.redact)(&out.stderr).as_bytes())?;
            // An unpinned item keeps its holds through a failure until the
            // collateral check below has run (review P18-C3).
            let outcome = store.finish_dispatch(
                dispatch,
                out.code,
                Some(&o),
                Some(&e),
                None,
                it.unpinned.is_none(),
                now(),
            )?;
            return match outcome.as_deref() {
                None => Err(lost(store, b, i)),
                Some("step_failed") => Ok(StepEnd::Final("step_failed".into())),
                Some("checking_collateral") => {
                    let (Some(u), Some(before)) = (&it.unpinned, &p.before) else {
                        return settle(
                            store,
                            b,
                            i,
                            "checking_collateral",
                            "verify_unavailable",
                            "the step failed and no collateral baseline exists",
                            now(),
                        )
                        .map(StepEnd::Final);
                    };
                    // A failed installer may still have changed things
                    // outside the approved set.
                    let exit = format!("exit {}", out.code.unwrap_or_default());
                    match unpinned::after_step(ctx, host, u, before, false).await {
                        Err((state, reason)) => settle(
                            store,
                            b,
                            i,
                            "checking_collateral",
                            state,
                            &format!("the step failed ({exit}); {reason}"),
                            now(),
                        ),
                        Ok(()) => settle(
                            store,
                            b,
                            i,
                            "checking_collateral",
                            "step_failed",
                            &format!(
                                "{exit}; nothing outside the approved set changed in {}",
                                u.collateral.scope
                            ),
                            now(),
                        ),
                    }
                    .map(StepEnd::Final)
                }
                Some(_) => {
                    if let Mode::Supervised(_, hook) = mode {
                        hook.at(Stage::Exited);
                    }
                    Ok(StepEnd::Done)
                }
            };
        }
        // The program never started: nothing ran.
        Err(
            e @ (TransportError::NotFound
            | TransportError::PermissionDenied
            | TransportError::Refused(_)),
        ) => {
            let note = format!("did not start: {e}");
            return match store.finish_dispatch(
                dispatch,
                None,
                None,
                None,
                Some(&note),
                true,
                now(),
            )? {
                Some(state) => Ok(StepEnd::Final(state)),
                None => Err(lost(store, b, i)),
            };
        }
        // Anything else may have left the process running.
        Err(e) => e.to_string(),
    };
    cas(store.mark_uncertain(b, i, &format!("outcome unknown: {unknown}"), now())?)?;
    let seen = run_probe(ctx, host, &it.verify.probe).await;
    store.add_item_event(b, i, "observation", &verification_text(it, &seen), now())?;
    cas(store.transition(
        b,
        i,
        "uncertain",
        "needs_decision",
        Some(&format!(
            "outcome unknown ({unknown}); {}",
            verification_text(it, &seen)
        )),
        now(),
    )?)?;
    Ok(StepEnd::Final("needs_decision".into()))
}

/// After the last step exited 0: an unpinned step's collateral check, then
/// verification (DESIGN 5.4), which settles the item.
async fn verify_item(
    ctx: &ExecContext<'_>,
    b: &str,
    it: &SnapshotItem,
    p: &Prepared,
    hook: Option<&supervised::Hook>,
) -> Result<String, ExecError> {
    let store = &Scrubbed(ctx);
    let i = it.item_id.as_str();
    let now = || ctx.clock.now_utc();
    if let (Some(u), Some(before)) = (&it.unpinned, &p.before)
        && let Err((state, reason)) = unpinned::after_step(ctx, &p.host, u, before, true).await
    {
        return settle(store, b, i, "step_done", state, &reason, now());
    }
    if !store.transition(b, i, "step_done", "verifying", None, now())? {
        return Err(lost(store, b, i));
    }
    if let Some(h) = hook {
        h.at(Stage::Verifying);
    }
    let (source, seen) =
        verification_probe(ctx, &p.host, &it.destination.host_id, &it.verify.probe).await;
    let state = record_verification(ctx, it, &seen, source, now());
    if !store.settle_verified(b, it, state, &verification_text(it, &seen), now())? {
        return Err(lost(store, b, i));
    }
    Ok(state.into())
}

/// Why the executor sends nothing for this item (DESIGN 15.2.4, 15.2.9):
/// an owner-trusted custom step or the version-1 npm method, both of
/// which would run as the desk's own account.
pub(crate) fn refusal(it: &SnapshotItem) -> Option<&'static str> {
    ud_core::readiness::v1_refusal(
        it.unpinned.is_some(),
        it.steps.iter().map(|s| s.template.as_str()),
    )
}

/// Runs one item to a final state. Returns the item's state. Every state
/// change is a compare-and-set whose success is required before anything
/// else happens; a lost one ends the item with [`ExecError::LostItem`].
async fn run_item(
    ctx: &ExecContext<'_>,
    batch_id: &str,
    sha: &str,
    it: &SnapshotItem,
    expires_at: DateTime<Utc>,
) -> Result<String, ExecError> {
    let (b, i) = (batch_id, it.item_id.as_str());
    if let Some(why) = refusal(it) {
        let store = &Scrubbed(ctx);
        if !store.transition(
            b,
            i,
            "pending",
            "not_started",
            Some(&format!("not started: {why}")),
            ctx.clock.now_utc(),
        )? {
            return Err(lost(store, b, i));
        }
        return Ok("not_started".into());
    }
    let needed = resources(it);
    let claim = match claim_waiting(ctx, b, i, &needed, expires_at).await? {
        Ok(c) => c,
        Err(state) => return Ok(state),
    };
    let p = match prepare(ctx, b, it, claim, needed, Mode::Desk).await? {
        Ok(p) => p,
        Err(state) => return Ok(state),
    };
    for idx in 0..it.steps.len() {
        match dispatch_step(ctx, b, sha, it, idx, &p, Mode::Desk).await? {
            StepEnd::Final(state) => return Ok(state),
            StepEnd::Done if idx + 1 < it.steps.len() => {
                if !ctx
                    .store
                    .transition(b, i, "step_done", "ready", None, ctx.clock.now_utc())?
                {
                    return Err(lost(ctx.store, b, i));
                }
            }
            StepEnd::Done => {}
        }
    }
    verify_item(ctx, b, it, &p, None).await
}

/// Moves a `running` batch to its final state from the items' persisted
/// states (review P17-C3), if none can still advance. Idempotent; returns
/// the outcome when the batch was finalized here.
pub(crate) fn finalize(
    store: &Store,
    batch_id: &str,
    expired: bool,
) -> Result<Option<BatchOutcome>, ExecError> {
    let Some(state) = store.finalize_batch(batch_id, expired)? else {
        return Ok(None);
    };
    let items = store
        .batch_items(batch_id)?
        .into_iter()
        .filter(|x| x.state != "member")
        .map(|x| (x.item_id, x.state))
        .collect();
    Ok(Some(BatchOutcome { state, items }))
}

/// Runs an approved batch to its end. The outcome is read back from the
/// store, never from what this executor believes it did.
pub async fn run_batch(ctx: &ExecContext<'_>, batch_id: &str) -> Result<BatchOutcome, ExecError> {
    let (snap, sha) = load(ctx.store, batch_id)?;
    if snap.executor == ud_core::snapshot::Executor::Assistant {
        return Err(ExecError::Supervised);
    }
    if !ctx
        .store
        .set_batch_state(batch_id, &["approved"], "running")?
    {
        let state = ctx.store.batch_state(batch_id)?.unwrap_or_default();
        return Err(ExecError::NotApproved(state));
    }
    for it in &snap.items {
        run_item(ctx, batch_id, &sha, it, snap.expires_at).await?;
    }
    let expired = ctx.clock.now_utc() >= snap.expires_at;
    match finalize(ctx.store, batch_id, expired)? {
        Some(outcome) => Ok(outcome),
        None => Err(ExecError::NotApproved(
            ctx.store.batch_state(batch_id)?.unwrap_or_default(),
        )),
    }
}

/// Owner Stop: prevents every later claim and dispatch; a dispatched step
/// runs to its recorded exit.
pub fn request_stop(store: &Store, batch_id: &str, at: DateTime<Utc>) -> Result<bool, StoreError> {
    store.request_stop(batch_id, at)
}

/// Startup recovery (DESIGN 5.2). It must run before any executor starts
/// in this state directory (the server holds the directory's lock and
/// recovers before serving); every change is still a compare-and-set, so a
/// row that moved since it was read is left alone (review P17-C3).
///
/// - `dispatched`: the process died with the executor, outcome unknown →
///   `uncertain` (resources quarantined), the frozen verify probe runs
///   once, then `needs_decision`.
/// - `uncertain` with no decision recorded → `needs_decision`.
/// - `verifying`: every step exited; verification is read-only and runs
///   again.
/// - `claimed`, `ready` → `needs_decision` (*interrupted before
///   dispatch*); `step_done` → `needs_decision` (*interrupted after a step
///   exited 0*, verification unfinished); holds released.
/// - `checking_collateral` → `verify_unavailable` (the baseline listing is
///   gone, so collateral changes are unknown).
/// - `pending` in a `running` batch → `not_started` (*the executor stopped
///   before this item started*; review P17-C4).
///
/// Then `held` holds of items that can no longer run anything are
/// released (an interrupted release), quarantine untouched, and every
/// `running` batch whose items are all final is finalized. Last, every
/// supervised step request still in flight is answered as interrupted.
/// Nothing is retried; running recovery again changes nothing.
/// Recovers one interrupted item as startup recovery does (see
/// [`recover`]); `None` when the item moved meanwhile.
pub(crate) async fn recover_item(
    ctx: &ExecContext<'_>,
    row: &ItemRow,
    resume: ResumeState,
) -> Result<Option<&'static str>, ExecError> {
    let now = || ctx.clock.now_utc();
    let store = &Scrubbed(ctx);
    let (b, i) = (row.batch_id.as_str(), row.item_id.as_str());
    let to = match resume {
        ResumeState::Uncertain { .. } => {
            if !store.mark_uncertain(
                b,
                i,
                "outcome unknown: the executor stopped while the step ran",
                now(),
            )? {
                return Ok(None);
            }
            let detail = match load(store, b) {
                Ok((snap, _)) => match snap.items.iter().find(|x| x.item_id == i) {
                    Some(it) => match refusal(it) {
                        Some(why) => format!("verification was not read: {why}"),
                        None => {
                            let seen = match host_of(&it.destination) {
                                Ok(h) => run_probe(ctx, &h, &it.verify.probe).await,
                                Err(e) => Err(e),
                            };
                            verification_text(it, &seen)
                        }
                    },
                    None => "no frozen item".into(),
                },
                Err(e) => e.to_string(),
            };
            store.add_item_event(b, i, "observation", &detail, now())?;
            let reason = format!("outcome unknown after a restart; {detail}");
            if !store.transition(b, i, "uncertain", "needs_decision", Some(&reason), now())? {
                return Ok(None);
            }
            "needs_decision"
        }
        ResumeState::UncertainUndecided => {
            if !store.transition(
                b,
                i,
                "uncertain",
                "needs_decision",
                Some("outcome unknown; the executor stopped before the owner was asked"),
                now(),
            )? {
                return Ok(None);
            }
            "needs_decision"
        }
        ResumeState::InterruptedVerifying => {
            let Ok((snap, _)) = load(store, b) else {
                return Ok(None);
            };
            let Some(it) = snap.items.iter().find(|x| x.item_id == i) else {
                return Ok(None);
            };
            if let Some(why) = refusal(it) {
                let reason = format!("verification was not read: {why}");
                if !store.settle_item(
                    b,
                    i,
                    "verifying",
                    "verify_unavailable",
                    Some(&reason),
                    now(),
                )? {
                    return Ok(None);
                }
                return Ok(Some("verify_unavailable"));
            }
            let (source, seen) = match host_of(&it.destination) {
                Ok(h) => {
                    verification_probe(ctx, &h, &it.destination.host_id, &it.verify.probe).await
                }
                Err(e) => (ReadingSource::Desk, Err(e)),
            };
            let state = record_verification(ctx, it, &seen, source, now());
            if !store.settle_verified(b, it, state, &verification_text(it, &seen), now())? {
                return Ok(None);
            }
            state
        }
        // The baseline listing was in memory only, so the check cannot
        // be finished; the installer exited, so nothing runs.
        ResumeState::InterruptedCollateralCheck => {
            if !store.settle_item(
                b,
                i,
                "checking_collateral",
                "verify_unavailable",
                Some(
                    "the step failed, and the executor stopped before checking \
                     for changes outside the approved set: they are unknown",
                ),
                now(),
            )? {
                return Ok(None);
            }
            "verify_unavailable"
        }
        ResumeState::InterruptedBeforeDispatch | ResumeState::InterruptedAfterStep => {
            let reason = if resume == ResumeState::InterruptedAfterStep {
                "interrupted after a step exited 0: nothing further was dispatched, \
                 and verification (with any check for changes outside the approved \
                 set) did not finish"
            } else {
                "interrupted before dispatch"
            };
            if !store.settle_item(b, i, &row.state, "needs_decision", Some(reason), now())? {
                return Ok(None);
            }
            "needs_decision"
        }
    };
    Ok(Some(to))
}

pub async fn recover(ctx: &ExecContext<'_>) -> Result<Vec<(String, String, String)>, ExecError> {
    let now = || ctx.clock.now_utc();
    let store = &Scrubbed(ctx);
    let mut out = Vec::new();
    for (row, resume) in store.interrupted_items()? {
        if let Some(to) = recover_item(ctx, &row, resume).await? {
            out.push((row.batch_id.clone(), row.item_id.clone(), to.to_owned()));
        }
    }
    let running = store.running_batches()?;
    for b in &running {
        for row in store.batch_items(b)? {
            if row.state == "pending"
                && store.transition(
                    b,
                    &row.item_id,
                    "pending",
                    "not_started",
                    Some("the executor stopped before this item started"),
                    now(),
                )?
            {
                out.push((b.clone(), row.item_id, "not_started".to_owned()));
            }
        }
    }
    store.release_settled_holds(now())?;
    for b in &running {
        finalize(store, b, false)?;
    }
    // Step requests whose unit did not finish (DESIGN 5.3 point 5): nothing
    // is replayed; each is answered from what is persisted.
    for r in store.open_requests()? {
        store.interrupt_request(&r.request_id, supervised::interrupted_text(&r), now())?;
    }
    Ok(out)
}
