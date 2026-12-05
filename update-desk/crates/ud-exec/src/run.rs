//! The run state machine (DESIGN 14.5 *Steps*; PLAN Task 28 Part B):
//! record, back up, update, verify, fix, restore, report, for one clicked
//! item, and a batch's items in turn.
//!
//! The item's run is already recorded and *running* (Part A's
//! [`crate::prestart::take_item`]). Then, by the desk:
//! 1. **Inventory.** For an apt item, the host's packages, read as the
//!    item's account, before anything changes (14.5 *Coverage*).
//! 2. **Back up** (14.5 step 2): the item's packages through the wrapper's
//!    `backup apt`, its install root and the card's `backup.paths` through
//!    `backup path`, each extending the run's covered set, which the record
//!    keeps (`run_steps`, kind `covered`); for a container item (Part B2c)
//!    its compose file and the env inputs its `compose-status` names, then
//!    `backup compose`. With `backup.stop_unit` the
//!    health unit is stopped for the copy and started after it. A backup
//!    that fails ends the item *not started: backup failed*; a unit that
//!    does not start again ends it *backup failed, service not restarted*,
//!    its lock quarantined.
//! 3. **Update** (step 3): the [`UpdateDriver`] gets the item and a
//!    [`RunTools`]: its calls are admitted only during this step, within
//!    the run's budget, and only through the run's ledger, which checks
//!    the step's window again at admission (review P205-C2). A root verb
//!    whose packages the run's backup does not cover is preceded by the
//!    desk's own `backup` of them, or refused with the reason (14.5
//!    *Coverage*). The desk ends the step at its window or on a Stop,
//!    whether or not the driver returns, once no call is being answered
//!    (review P205-C4). The desk, not the driver's future, answers each
//!    call (review P207-C1): [`RunTools`] only hands the call to the
//!    desk and awaits its answer, so a driver that drops or stops polling
//!    that future cancels or stalls nothing, and every exit of the driver
//!    waits for the desk's answers to settle before anything else runs.
//! 4. **Verify** (step 4): the installed version against the target,
//!    channel and pin ([`crate::verify`]), the `unit` check through the
//!    wrapper's `service status`, the `http` check, sampled until all pass
//!    within 2 minutes, every read bounded by what is left of them (review
//!    P205-C6), 10 seconds slept after each failed sample. A container
//!    item's *compose* check (Part B2c, DESIGN 14.13) takes every sample
//!    of the window, fails at once on a container replaced, restarted,
//!    stopped or missing, and judges the image, the health checks and the
//!    published binding on the last.
//! 5. **Fix** (step 5): up to 3 attempts within 20 minutes, each given why
//!    verification failed and the step before's calls with their results,
//!    each followed by step 4.
//! 6. **Restore** (step 6): the health unit stopped, `restore apt`, then
//!    `restore path`, then `restore compose` (a container item: the kept
//!    images), the unit started, the old version and the health
//!    checks confirmed, and `discard-replaced` for what the path restore
//!    set aside. Confirmed: *failed, restored*. Otherwise *failed, not
//!    restored*, the lock quarantined, and the batch skips the host's
//!    remaining items.
//! 7. **Report** (step 7): the record's `report` row, with what changed
//!    beyond the backup (the account's package inventory after, against
//!    before).
//!
//! **Uncertainty comes first** (14.5): when any command, Pi's or the
//! desk's, ends *uncertain*, Part A has made the run uncertain and
//! quarantined its lock; the state machine starts nothing more (no fix,
//! no restore) and the run stays uncertain for the owner's decision.
//! **A Stop** (the owner's, stored on the run) ends the item where it is:
//! no command is admitted after it, so nothing is restored, and once the
//! host may have changed the lock stays quarantined (**designer's
//! call**) and the item ends *stopped after change*. It is checked at
//! every step boundary, and the run's end yields to it in the same
//! transaction (review P205-C3).

use std::collections::{BTreeMap, BTreeSet};
use std::os::fd::AsFd as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::{mpsc, oneshot};
pub use ud_adapters::admission::Admit;
use ud_adapters::capability::ProbeSigner;
use ud_adapters::health::HttpAnswer;
use ud_adapters::root::{
    Context, CoveredSet, OutputLog, PendingCommit, ReadHeld, RequestId, RunMessage, RunSigner,
    Scope, ScopeReader, SignError, uncoverable, uncovered,
};
use ud_adapters::transport::{FixedEnv, Transport, TransportError};
use ud_core::checker::ItemAccount;
use ud_core::click::ClickItem;
use ud_core::enrolment::{Destination, HostCapability};
use ud_core::hosts::HostSpec;
use ud_core::incident::IncidentRecord;
use ud_core::machine::{InstalledReader, ItemLocks, MachineSections, Update, UpstreamSource};
use ud_core::templates::Template;
use ud_core::version::Scheme;
use ud_root_proto::rootread::FileRead;
use ud_root_proto::verb::{MAX_BACKUP_PACKAGES, MAX_BACKUP_PATHS};
use ud_root_proto::{
    CoveredCompose, CoveredPath, Effect, Outcome, Refusal, Reply, ServiceAction, State,
    SystemServiceReport, Verb,
};
use ud_store::{
    EVIDENCE_LABEL_KEY, RunConclusion, STEP_BACKUP, STEP_BEYOND_BACKUP, STEP_CAPTURE, STEP_COVERED,
    STEP_DISCARD, STEP_FIX, STEP_INVENTORY, STEP_ORIGIN, STEP_RESTORE, STEP_STOPPED, STEP_UPDATE,
    STEP_VERIFY, Store, StoreError,
};

use crate::account_copy::{self, AccountHelper, USER_SYSTEMCTL, Xfer};
use crate::commands::{
    self, COMMAND_OUTPUT_LIMIT, CommandAnswer, CommandDeps, CommandResult, RootDeps, RootResult,
    RunTarget,
};
use crate::driver::{
    Brief, DriverReport, Failure, Omitted, RefusedUnsent, ToolAnswer, ToolCall, UpdateDriver,
};
use crate::prestart::{ItemTarget, PreStartDeps, Taken, WrapperCheck};
use crate::verify::{self, Expect};

/// Fix attempts after a failed verification (14.5 step 5, **designer's
/// call**).
pub const FIX_ATTEMPTS: u32 = 3;

/// The fix window, from the first attempt (14.5 step 5, **designer's
/// call**). The run's command budget is moved to its end.
pub const FIX_WINDOW_MINUTES: i64 = 20;

/// How long every health check has to pass (14.5 step 4, **designer's
/// call**).
pub const VERIFY_WINDOW: Duration = Duration::from_secs(120);

/// Between verification samples (**designer's call**).
pub const VERIFY_POLL: Duration = Duration::from_secs(10);

/// The wrapper's refusals of a status read that the host's unit graph
/// changing under its walk causes (review P320's verification retries;
/// review P321-C6: compared as typed codes).
const TRANSIENT_UNIT_REFUSALS: [ud_root_proto::Refusal; 2] = [
    ud_root_proto::Refusal::UnitQueryFailed,
    ud_root_proto::Refusal::UnitViewStale,
];

/// How many times one sample's status read is tried again after such a
/// refusal (**designer's call**).
const UNIT_READ_RETRIES: u32 = 4;

/// The least of the window a verification sample is admitted with (PLAN
/// Task 33 Batch 1, review P317-C6, **designer's call**): room for its root
/// reads, each needing the wrapper's least `go` life and the round trips.
/// It applies to admitting a sample only, never to a container watch's
/// two-minute observation.
pub const VERIFY_SAMPLE_MARGIN_SECS: i64 = 30;

/// The most samples in one verification (a cap, not a schedule). After a
/// failed sample the desk sleeps [`VERIFY_POLL`], and only when that sleep
/// ends before [`VERIFY_WINDOW`] does, so samples start at least a poll
/// apart (more when their reads take time): with instant reads, at 0, 10,
/// ... 110 seconds. A sample may start with less than a poll left (one
/// that fails at 109 seconds is followed by one at 119); each of its reads
/// gets only what is left of the window (review P205-C6, P207's note).
pub const VERIFY_ROUNDS: u32 = 12;

/// The run's command budget is moved this far ahead of each of the desk's
/// own steps after the update (a verification, the restore), so the desk's
/// commands are admitted however long Pi's steps took (**designer's
/// call**). Pi's calls are bounded by its step's window instead
/// ([`RunTools`]), never by these extensions. The budget gates only the
/// admission of a desk command that carries no window; once admitted, its
/// deadline is its own limit ([`CommandDeps::limit`]) from admission, not
/// capped to the budget's end (P207's note).
pub const DESK_STEP_MINUTES: i64 = 30;

/// Capture's bound on each source it reads from the host (DESIGN 15.2.8
/// step 5, a designer's call there): 20 seconds; there are two in Batch 1
/// (the version and the journal), within its 2 minutes in all.
pub const CAPTURE_SOURCE_SECS: i64 = 20;

/// Capture's bound in all, from its start (DESIGN 15.2.8 step 5): every
/// source's own bound ends by then, and a source that could no longer be
/// started by then (its `go` would have too little time) is saved as *not
/// attempted*.
pub const CAPTURE_TOTAL_SECS: i64 = 120;

/// The most bytes of one command's recorded result an incident record
/// keeps (**designer's call**).
pub const CAPTURE_COMMAND_BYTES: usize = 4096;

/// The prefix of the tool-call ids the desk gives its own wrapper verbs in
/// the run's ledger (**designer's call**); a driver's call id may not
/// start with it.
pub const DESK_CALL_PREFIX: &str = "desk:";

/// Outcomes (`item_runs.outcome`).
pub const UPDATED: &str = "updated";

/// How long the checks sampled before a backup may take (**designer's
/// call**; PLAN Task 33 Batch 3).
const PRE_BACKUP_CHECK_SECS: i64 = 60;
pub const FAILED_RESTORED: &str = "failed_restored";
pub const FAILED_NOT_RESTORED: &str = "failed_not_restored";
pub const BACKUP_FAILED: &str = "not_started_backup_failed";
pub const BACKUP_FAILED_SERVICE_NOT_RESTARTED: &str = "backup_failed_service_not_restarted";
/// The owner's Stop before anything could change the host: the lock is
/// released.
pub const STOPPED: &str = "stopped";
/// The owner's Stop once the host may have changed (the update step began,
/// or the health unit was stopped for the copy): nothing restored, the
/// lock quarantined, and the host's remaining items skipped, now and on a
/// later pass (review P205-C5).
pub const STOPPED_AFTER_CHANGE: &str = "stopped_after_change";
pub const SKIPPED_HOST: &str = "skipped_host_unknown";
/// What a skipped item's record says.
pub const SKIPPED_HOST_DETAIL: &str = "skipped: an earlier item on this host was not restored, \
     was stopped after it may have changed the host, or is uncertain, so the host is in a state \
     the desk does not know";

/// What the desk reads of the host for an item, outside the ledger: none
/// of it changes anything.
#[async_trait::async_trait]
pub trait ItemReads: Send + Sync {
    /// The installed version, read with the snapshot card's reader as a
    /// check reads it (production:
    /// `ud_adapters::checker::installed_now_admitted`), through `login`:
    /// the item's login, derived and checked against the click snapshot
    /// (P204's note on P202-C2). `None`: not installed.
    ///
    /// `admit` is asked immediately before each request the read sends
    /// (review P273-C1): the run passes its Stop check, so after a Stop
    /// nothing more is sent; the run then does not use the answer and ends
    /// with its own stopped outcome. The pre-start check admits each
    /// request while the identity it accepted for a per-user account's
    /// login still holds; once it no longer does, it refuses the next
    /// request and records why.
    ///
    /// `binding` is what an account's read helper must be bound to
    /// ([`read_helper_for`]).
    async fn installed(
        &self,
        login: &HostSpec,
        admit: &Admit<'_>,
        binding: ReadBinding<'_>,
    ) -> Result<Option<String>, String>;

    /// The host's packages as the item's account reads them (production:
    /// [`dpkg_inventory`]), by name.
    async fn packages(&self) -> Result<BTreeMap<String, String>, String>;

    /// One `http` health fetch (production: `ud_adapters::health::http_get`
    /// with [`ud_adapters::health::HTTP_TIMEOUT`]).
    async fn http_get(&self, address: &str, port: u16, path: &str) -> Result<HttpAnswer, String>;
}

/// The machine id (SHA-256) and login key a run accepted for its account
/// (DESIGN 15.2.4): the recorded machine id its fresh read matched, and the
/// click's login key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunIdentity {
    pub machine: String,
    pub login_key_id: String,
}

/// What an account's read helper must be bound to for one read.
#[derive(Debug, Clone, Copy)]
pub enum ReadBinding<'a> {
    /// A read of a run or of its pre-start check: the identity accepted
    /// before it, `None` if none was. A read through an account's login
    /// needs one.
    Run(Option<&'a RunIdentity>),
}

/// Why a run's read through an account's login used no helper: its
/// binding is not the identity the run accepted.
pub const HELPER_UNBOUND: &str = "the account's read helper is not bound to the machine and \
     login key this run checked; nothing was read through the account";

/// Why a run refused its account once the host's recorded machine id moved
/// from the one its identity check accepted.
pub const MACHINE_MOVED: &str = "the host's recorded machine id is no longer the one this run \
     checked";

/// Why a run refused its account once the host's enrolment no longer names
/// the login key its identity check accepted.
pub const LOGIN_KEY_MOVED: &str =
    "the host's enrolment no longer names the login key this run checked for the account";

/// Why a run's read through an account's login was refused before the run
/// checked the host's identity.
pub const NO_RUN_IDENTITY: &str =
    "the run checked no machine identity for the account; nothing was read through the account";

/// The read helper a read through `login` on host card `card` uses: the
/// host's own for the card's control login; for an account's login, the
/// one staged in the account's own cache, bound as `binding` requires, and
/// never the control login's. `Err`: the read is refused, nothing sent.
pub fn read_helper_for(
    store: &Store,
    host_id: &str,
    card: &HostSpec,
    login: &HostSpec,
    binding: ReadBinding<'_>,
) -> Result<Option<ud_adapters::helper::StagedHelper>, String> {
    use ud_core::hosts::Transport as Kind;
    let failed = |e: StoreError| format!("the read helper could not be looked up: {e}");
    let row = match &login.transport {
        _ if login.transport == card.transport => store.read_helper(host_id).map_err(failed)?,
        Kind::Ssh { user, .. } => match binding {
            ReadBinding::Run(None) => return Err(NO_RUN_IDENTITY.into()),
            ReadBinding::Run(Some(id)) => match store
                .account_read_helper_for(host_id, user, &id.machine, &id.login_key_id)
                .map_err(failed)?
            {
                ud_store::RunHelper::Bound(h) => Some(h),
                ud_store::RunHelper::Unstaged => None,
                ud_store::RunHelper::Unbound => return Err(HELPER_UNBOUND.into()),
            },
        },
        Kind::Local => None,
    };
    Ok(row
        .as_ref()
        .and_then(ud_adapters::helper::StagedHelper::from_row))
}

/// A host's machine as the control login read it before an account's
/// request (DESIGN 15.2.4): the recorded machine id (SHA-256) the fresh
/// read matched, and the control login and account it was read through.
#[derive(Debug, Clone)]
pub struct MachineChecked {
    pub machine: String,
    pub control_login: HostSpec,
    pub control: String,
}

/// The control-side machine decision that comes before any request through
/// an account's own login on `item`'s host (DESIGN 15.2.4): the host is known to be another machine than the desk's, its
/// recorded machine id is still `expected` when one is given, and its
/// `/etc/machine-id`, read again through the control login now, is the
/// recorded one. `Err(why)`: no account request may be sent.
#[allow(clippy::too_many_arguments)]
pub async fn check_machine(
    store: &Store,
    transport: &dyn Transport,
    env: &FixedEnv,
    call_timeout: Duration,
    batch_id: &str,
    item: &ClickItem,
    card: &HostSpec,
    expected: Option<&str>,
) -> Result<Result<MachineChecked, String>, StoreError> {
    if let Some(why) = store
        .desk_machine(&item.host_id, item.destination == Destination::Local)?
        .refusal()
    {
        return Ok(Err(why.to_owned()));
    }
    let (control_login, control) = match commands::control_login(store, batch_id, item, card)? {
        Ok(c) => c,
        Err(why) => return Ok(Err(format!("the control login was not checked: {why}"))),
    };
    let recorded = store.current_machine_id(&item.host_id)?;
    if let Some(e) = expected
        && recorded.as_deref() != Some(e)
    {
        return Ok(Err(MACHINE_MOVED.into()));
    }
    let argv = vec!["cat".to_owned(), "/etc/machine-id".to_owned()];
    let fresh = match transport
        .run(&control_login, &argv, env, 128, call_timeout)
        .await
    {
        Ok(o) if o.code == Some(0) => ud_core::identity::machine_id_sha256(&o.stdout),
        _ => None,
    };
    if let Some(why) = ud_core::identity::fresh_machine_refusal(
        ud_store::desk_machine_id().as_deref(),
        recorded.as_deref(),
        fresh.as_deref(),
    ) {
        return Ok(Err(why.to_owned()));
    }
    let Some(machine) = recorded else {
        return Ok(Err(ud_core::identity::DeskMachine::Unknown
            .refusal()
            .unwrap_or_default()
            .to_owned()));
    };
    Ok(Ok(MachineChecked {
        machine,
        control_login,
        control,
    }))
}

/// The `dpkg-query` format the inventory reads.
pub const DPKG_FORMAT: &str = "${Package}\t${Architecture}\t${Version}\t${db:Status-Abbrev}\n";

/// Reads the host's dpkg database as `login` (nothing runs as root):
/// each package's architecture, version and status, by name; a package of
/// two architectures has both, sorted.
pub async fn dpkg_inventory(
    transport: &dyn Transport,
    login: &HostSpec,
    env: &FixedEnv,
    timeout: Duration,
) -> Result<BTreeMap<String, String>, String> {
    let argv = vec![
        "dpkg-query".to_owned(),
        "-W".to_owned(),
        format!("-f={DPKG_FORMAT}"),
    ];
    let out = transport
        .run(login, &argv, env, 16 * 1024 * 1024, timeout)
        .await
        .map_err(|e| format!("dpkg-query could not be run: {e}"))?;
    if out.code != Some(0) {
        return Err("dpkg-query failed".into());
    }
    parse_dpkg_inventory(&out.stdout)
}

/// The inventory in [`DPKG_FORMAT`]'s lines.
pub fn parse_dpkg_inventory(s: &str) -> Result<BTreeMap<String, String>, String> {
    let mut m: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for line in s.lines().filter(|l| !l.is_empty()) {
        let f: Vec<&str> = line.split('\t').collect();
        let [name, arch, version, status] = f.as_slice() else {
            return Err(format!("an inventory line is not four fields: {line:?}"));
        };
        if name.is_empty() {
            return Err("an inventory line names no package".into());
        }
        m.entry((*name).to_owned())
            .or_default()
            .push(format!("{arch} {version} {}", status.trim()));
    }
    Ok(m.into_iter()
        .map(|(k, mut v)| {
            v.sort();
            (k, v.join("; "))
        })
        .collect())
}

/// What the state machine depends on.
pub struct RunDeps<'a> {
    /// The ledger, the transport (pinned to the snapshot's host key), the
    /// clock, the redactor and the command limits (Part A).
    pub cmd: CommandDeps<'a>,
    /// Signs only through the run gate (`AppState`).
    pub signer: &'a dyn RunSigner,
    /// Between verification samples ([`VERIFY_POLL`]).
    pub verify_poll: Duration,
    /// Samples in one verification ([`VERIFY_ROUNDS`]); the window
    /// ([`VERIFY_WINDOW`]) on the desk's clock also ends it.
    pub verify_rounds: u32,
    /// The account helper's release the desk trusts, for a user-level
    /// item's backup kept on the desk (PLAN Task 28 Part B2); `None`: such
    /// an item ends *not started: backup failed* before anything runs.
    pub account_helper: Option<&'a AccountHelper>,
}

/// One clicked item, as the state machine runs it. The caller builds it
/// from the click snapshot: `sections` must be the card the snapshot pins
/// (`card_sha256`), `account` the checker's identity of the item's account
/// (a system item's is `ItemAccount::Root`), `capability` and
/// `account_homes` the host's record at the snapshot's enrolment revision.
pub struct ItemPlan<'a> {
    pub batch_id: &'a str,
    pub item: &'a ClickItem,
    /// The host's card as the catalog holds it now (Part A's
    /// [`RunTarget::host`]).
    pub host: &'a HostSpec,
    /// Transient user units for account commands; `setsid` otherwise.
    pub systemd: bool,
    pub sections: &'a MachineSections,
    pub account: &'a ItemAccount,
    pub capability: &'a HostCapability,
    pub account_homes: Option<&'a [String]>,
    pub reads: &'a dyn ItemReads,
}

/// How an item's run ended, or did not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemOutcome {
    /// The run ended with this outcome.
    Ended { outcome: String, detail: String },
    /// The run is *uncertain*: its lock quarantined, for the owner.
    Uncertain { reason: String },
}

/// One item's run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemRun {
    pub run_id: String,
    pub outcome: ItemOutcome,
    /// The host may be in a state the desk does not know (a failed
    /// restore, a Stop after the change began, or an uncertain run): the
    /// batch skips its remaining items, now and on a later pass.
    pub host_unknown: bool,
}

/// Why the state machine stops where it is.
enum Halt {
    Store(StoreError),
    /// A command ended uncertain: the run is uncertain (Part A did it).
    Uncertain(String),
    /// The owner's Stop.
    Stopped,
}

/// What stops a run's multi-request read through a per-user login before
/// its next request: the run's own [`Halt`], or the loss of the identity
/// the run holds for that login ([`crate::held`]).
enum Gated {
    Halt(Halt),
    Unheld(String),
}

impl From<StoreError> for Halt {
    fn from(e: StoreError) -> Self {
        Halt::Store(e)
    }
}

/// The run's covered set as the record keeps it (`run_steps`, kind
/// `covered`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredCovered {
    pub manifest_sha256: String,
    pub packages: BTreeMap<String, Option<String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub architectures: BTreeMap<String, String>,
    pub paths: Vec<CoveredPath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compose: Option<CoveredCompose>,
    /// An unconfirmed commit: the `backup` request whose `status`
    /// reconciles it, and the set before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<StoredPending>,
    /// A per-user account's backup kept on the desk: the machine id
    /// (SHA-256) the run accepted when it took the backup. A backup without one is not restored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_machine: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredPending {
    pub request: String,
    pub prior: Option<Box<StoredCovered>>,
}

impl StoredCovered {
    pub fn of(c: &CoveredSet) -> StoredCovered {
        StoredCovered {
            manifest_sha256: c.manifest_sha256.clone(),
            packages: c.packages.clone(),
            architectures: c.architectures.clone(),
            paths: c.paths.values().cloned().collect(),
            compose: c.compose.clone(),
            pending: c.pending.as_ref().map(|p| StoredPending {
                request: p.request.as_str().to_owned(),
                prior: p.prior.as_deref().map(|x| Box::new(StoredCovered::of(x))),
            }),
            source_machine: None,
        }
    }

    /// The set again; `None` if a request id does not parse.
    pub fn to_set(&self) -> Option<CoveredSet> {
        Some(CoveredSet {
            manifest_sha256: self.manifest_sha256.clone(),
            packages: self.packages.clone(),
            architectures: self.architectures.clone(),
            paths: self
                .paths
                .iter()
                .map(|p| (p.path.clone(), p.clone()))
                .collect(),
            compose: self.compose.clone(),
            pending: match &self.pending {
                None => None,
                Some(p) => Some(PendingCommit {
                    request: RequestId::parse(&p.request)?,
                    prior: match &p.prior {
                        None => None,
                        Some(x) => Some(Box::new(x.to_set()?)),
                    },
                }),
            },
        })
    }
}

/// The wrapper's reply a finished root command recorded, rebuilt for
/// [`CoveredSet::after_backup`]: only a request that reached a terminal
/// state has one (*refused* and *not signed* never ran).
fn reply_of(id: &RequestId, r: &RootResult) -> Option<Reply> {
    let state: State = serde_json::from_value(serde_json::Value::String(r.state.clone())).ok()?;
    Some(Reply {
        request_id: id.as_str().to_owned(),
        state,
        cancel_requested: false,
        submit_failed: false,
        result: r.result.clone(),
        output: None,
        outcome: r.outcome.as_deref().cloned(),
        nonce: None,
    })
}

/// A wrapper verb that ended, by its unit's exit and its own outcome,
/// without a refusal; else why not.
/// Review P328: what the ledger establishes about a run's covered
/// packages ([`Desk::expectation`]).
enum Expectation {
    /// Not an apt workflow: no package backup, or a user-level item.
    NotApt,
    Known(BTreeMap<String, Option<String>>),
    /// A package operation changed the host and did not finish: each
    /// package is at its state `before` it or `after` it, or neither.
    Partial {
        before: BTreeMap<String, Option<String>>,
        after: BTreeMap<String, Option<String>>,
        why: String,
    },
    Unknown(String),
}

#[derive(Default)]
struct ComposeBaselines {
    seen: BTreeMap<String, Vec<verify::ContainerIdentity>>,
    broken: bool,
}

enum Closing {
    Passed(Closed),
    Failed(Vec<String>),
}

struct Closed {
    after: Option<BTreeMap<String, String>>,
    found: Vec<String>,
}

struct SystemSample {
    failures: Vec<String>,
    tracked: Vec<serde_json::Value>,
    decisive: bool,
}

#[derive(Debug, Default)]
struct TrackedChecks {
    failures: Vec<String>,
    unavailable: Vec<String>,
    results: Vec<serde_json::Value>,
}

impl TrackedChecks {
    fn read(&mut self, record: &str, check: &str, failure: Option<String>) {
        match failure {
            None => self
                .results
                .push(json!({ "record": record, "check": check, "ok": true })),
            Some(why) => {
                self.failures
                    .push(format!("tracked item {record} ({check}): {why}"));
                self.results
                    .push(json!({ "record": record, "check": check, "ok": false, "reason": why }));
            }
        }
    }

    fn unavailable(&mut self, record: &str, check: &str, why: &str) {
        self.unavailable
            .push(format!("tracked item {record} ({check}): {why}"));
        self.results
            .push(json!({ "record": record, "check": check, "unavailable": true, "reason": why }));
    }
}

const CAPTURE_OVER: &str = "the capture's two minutes had ended first";

/// Why a root message other than [`commands::control_read`]'s is never
/// sent for a user-level item: its own account has no sudo, and the control
/// login carries only those reads on its behalf.
const ACCOUNT_ROOT_REFUSED: &str =
    "a user-level item's run sends the root wrapper only its reads, through the control login";

const LAST_LOOK_SECS: i64 = 20;

const LAST_LOOK: Duration = Duration::from_secs(LAST_LOOK_SECS.unsigned_abs());

const LATE_EVIDENCE: &str = "answered after its deadline, so it does not count";

const ONE_COMPOSE_SAMPLE: &str = "a tracked container was seen in one sample only, so its \
     stability through the verification's window is not shown";

const NO_APT_PACKAGE: &str = "the item has no apt package to read";

fn versions_part(versions: serde_json::Value) -> ud_core::incident::Part {
    use ud_core::incident::Part;
    if let Some(why) = versions["after_update_not_attempted"]
        .as_str()
        .map(str::to_owned)
    {
        return Part {
            data: versions,
            ..Part::not_attempted("versions", &why)
        };
    }
    match versions["after_update_error"].as_str().map(str::to_owned) {
        Some(why) => Part {
            data: versions,
            ..Part::failed("versions", &format!("the version after the update: {why}"))
        },
        None => Part::collected("versions", versions),
    }
}

/// dpkg's `db:Status-Abbrev` `ii ` is its status `install ok installed`,
/// and `hi ` is `hold ok installed`.
fn dpkg_status_text(abbrev: &str) -> String {
    match abbrev {
        "ii " => "install ok installed".into(),
        "hi " => "hold ok installed".into(),
        other => other.to_owned(),
    }
}

/// Review P328: `states` as a comparison vector (the covered part), each
/// package at `covered`'s recorded architecture where it is as backed up.
fn vector_of(
    states: &BTreeMap<String, Option<String>>,
    covered: &CoveredSet,
) -> ud_root_proto::message::Vector {
    ud_root_proto::message::Vector::covered(
        states
            .iter()
            .map(|(p, v)| ud_root_proto::message::Expected {
                package: p.clone(),
                version: v.clone(),
                architecture: covered.architecture_at(p, v.as_deref()),
            })
            .collect(),
    )
}

/// Review P328: a unit's start, stop or restart, or a path restore: the
/// steps where the wrapper takes the frontend lock itself to compare.
fn unit_or_path_step(verb: &Verb) -> bool {
    matches!(
        verb,
        Verb::Service {
            action: ServiceAction::Start | ServiceAction::Stop | ServiceAction::Restart,
            ..
        } | Verb::RestorePath { .. }
    )
}

/// Review P328 (DESIGN 15.2.8 *On a mismatch*): the bounded reads still
/// sent after a mismatch (step 5's capture among them); nothing else is.
fn read_only(verb: &Verb) -> bool {
    matches!(
        verb,
        Verb::DebInstalled(_)
            | Verb::DebInventory(_)
            | Verb::PathRead(_)
            | Verb::FileRead(_)
            | Verb::ProcRead(_)
            | Verb::JournalRead { .. }
            | Verb::HostFacts
            | Verb::ComposeStatus { .. }
            | Verb::Service {
                action: ServiceAction::Status | ServiceAction::RestartCheck,
                ..
            }
    )
}

pub(crate) const OTHER_PACKAGES: &str =
    "the wrapper's read names other packages than it was asked for";

/// A named `deb-installed` read's answer names exactly `asked`, each once.
pub(crate) fn names_exactly(
    installed: Option<&[ud_root_proto::InstalledDeb]>,
    asked: &[String],
) -> bool {
    installed
        .is_some_and(|v| v.len() == asked.len() && v.iter().all(|x| asked.contains(&x.package)))
}

pub(crate) fn verb_ok(r: &RootResult) -> Result<&Outcome, String> {
    if r.state != "ended" {
        return Err(match &r.detail {
            Some(d) => format!("{} ({d})", r.state),
            None => r.state.clone(),
        });
    }
    let Some(o) = r.outcome.as_deref() else {
        return Err("it reported no outcome".into());
    };
    if let Some(f) = &o.refused {
        return Err(format!(
            "refused: {}{}",
            f.code.as_str(),
            f.detail
                .as_deref()
                .map(|d| format!(" ({d})"))
                .unwrap_or_default()
        ));
    }
    if !o.complete {
        return Err("it did not complete".into());
    }
    if r.result
        .as_ref()
        .is_some_and(|x| x.service_result != "success")
    {
        return Err("its unit did not end successfully".into());
    }
    Ok(o)
}

/// Where an item's restore material is kept.
enum Material {
    /// A system item's, on the host through the wrapper: the apt kind's
    /// packages and the root paths; for a container item (PLAN Task 28
    /// Part B2c), its compose file and the card's services, whose
    /// configuration, env inputs and images `backup compose` keeps once
    /// the files are covered.
    Wrapper {
        packages: Vec<String>,
        paths: Vec<String>,
        compose: Option<(String, Vec<String>)>,
    },
    /// A user-level item's paths, kept on the desk through the account
    /// helper (PLAN Task 28 Part B2).
    Desk { paths: Vec<String> },
}

/// What the item's kind backs up, and where, or why it cannot be backed up
/// yet (PLAN Task 28 Parts B, B2 and B2c; the npm and brew kinds are Part
/// B2d). `helper`: the desk has a trusted release of the account helper.
fn restore_material(p: &ItemPlan<'_>, helper: bool) -> Result<Material, String> {
    match p.account {
        ItemAccount::Root(a) if *a == p.item.account => {}
        ItemAccount::User(a) if *a == p.item.account => return desk_material(p, helper),
        _ => return Err("the item's account is not the one the click saw".into()),
    }
    if p.item.wrapper.is_none() {
        return Err("the host has no root wrapper to keep the backup".into());
    }
    let mut paths: Vec<String> = Vec::new();
    let mut compose = None;
    let packages = match &p.sections.update {
        Update::Apt { packages } => packages.clone(),
        Update::Container {
            compose_file,
            services,
        } => {
            // The compose file and its env inputs are added once the
            // compose status names them (`Desk::backup_step`).
            compose = Some((compose_file.clone(), services.clone()));
            Vec::new()
        }
        Update::Pip { venv, .. } => {
            paths.push(venv.clone());
            Vec::new()
        }
        Update::SelfUpdate { install_root } | Update::Script { install_root } => {
            paths.push(install_root.clone());
            Vec::new()
        }
        other => {
            return Err(format!(
                "the {} kind's restore material is not built yet (PLAN Task 28 Part B2d)",
                other.kind().as_str()
            ));
        }
    };
    paths.extend(p.sections.backup.paths.iter().cloned());
    Ok(Material::Wrapper {
        packages,
        paths: outermost(paths),
        compose,
    })
}

/// Why a user-level item does not start without the desk's trusted
/// release of the account helper (PLAN Task 28 Part B2b).
pub const NO_TRUSTED_HELPER: &str = "the desk has no trusted release of the account helper, \
     which keeps a user-level item's backup on the desk: start the desk with the release build \
     of ud-xfer beside it (or --account-helper FILE), then install it on the host with the \
     host's install bundle";

/// A user-level item's paths (PLAN Task 28 Part B2): the pip kind's venv
/// or the `self_update` and `script` kinds' install root, and the card's
/// `backup.paths`, outermost; none that is or holds one of the host's
/// account homes (unknown homes refuse every path, as the signer does for
/// root paths). The npm and brew kinds are Part B2d's; a container item is
/// a system item (DESIGN 14.13: its compose file is root's, and only the
/// wrapper reaches Docker).
fn desk_material(p: &ItemPlan<'_>, helper: bool) -> Result<Material, String> {
    if let Update::Container { .. } = &p.sections.update {
        return Err(
            "a container item runs as the host's dedicated account, through the \
                    wrapper: its compose file is root's (DESIGN 14.13), so a user-level one has \
                    no restore material"
                .into(),
        );
    }
    if !helper {
        return Err(NO_TRUSTED_HELPER.into());
    }
    let Some(paths) = user_paths(p) else {
        return Err(format!(
            "a user-level {} item's restore material is not built yet (PLAN Task 28 Part B2d)",
            p.sections.update.kind().as_str()
        ));
    };
    let Some(homes) = p.account_homes else {
        return Err("the host's account homes are not known, so no path can be kept".into());
    };
    if let Some(bad) = paths
        .iter()
        .find(|path| homes.iter().any(|h| ud_root_proto::paths::within(h, path)))
    {
        return Err(format!("{bad} is or holds an account's home directory"));
    }
    Ok(Material::Desk { paths })
}

/// A user-level item's paths as the snapshot card names them (PLAN Task 28
/// Parts B2 and B2d): the pip kind's venv, the `self_update` and `script`
/// kinds' install root or the npm kind's package directory, and the card's
/// `backup.paths`, outermost; `None` for a kind whose user-level material
/// is not built. What the desk keeps, and the only paths its root reads
/// may name (the signer's `item_paths`), with an npm item's bin links
/// added at its backup or, for a recovery, from its covered set.
fn user_paths(p: &ItemPlan<'_>) -> Option<Vec<String>> {
    let mut paths: Vec<String> = match &p.sections.update {
        Update::Pip { venv, .. } => vec![venv.clone()],
        Update::SelfUpdate { install_root } | Update::Script { install_root } => {
            vec![install_root.clone()]
        }
        Update::Npm { package, prefix } => vec![format!("{prefix}/lib/node_modules/{package}")],
        _ => return None,
    };
    paths.extend(p.sections.backup.paths.iter().cloned());
    Some(outermost(paths))
}

/// The outermost of `paths` (review P205-C1): a path that is or lies
/// within another is dropped, and adding a parent removes what it
/// contains, so the backup and its restore replace each kept path whole,
/// siblings included, whatever order the kind's paths and the card's
/// `backup.paths` come in. Sorted.
pub fn outermost(paths: Vec<String>) -> Vec<String> {
    use ud_core::machine::path_within;
    let mut kept: Vec<String> = Vec::new();
    for p in paths {
        if kept.iter().any(|k| path_within(&p, k)) {
            continue;
        }
        kept.retain(|k| !path_within(k, &p));
        kept.push(p);
    }
    kept.sort();
    kept
}

/// The packages whose inventory line changed from `before` to `after` and
/// that the run's backup does not cover (14.5 *Coverage*: "changed beyond
/// the backup").
pub fn beyond_backup(
    before: &BTreeMap<String, String>,
    after: &BTreeMap<String, String>,
    covered: Option<&CoveredSet>,
) -> Vec<String> {
    let names: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    names
        .into_iter()
        .filter(|n| before.get(*n) != after.get(*n))
        .filter(|n| !covered.is_some_and(|c| c.covers(n)))
        .map(|n| {
            format!(
                "{n}: {} -> {}",
                before.get(n).map_or("absent", String::as_str),
                after.get(n).map_or("absent", String::as_str)
            )
        })
        .collect()
}

/// What the desk's watcher, the desk's answering of calls and the
/// driver's handle share while a driver's step runs (reviews P205-C4,
/// P207-C1, P209, P211): the watcher ends the step (its window passed, the
/// owner's Stop, the run no longer running), after which the handle
/// refuses every call itself, without handing it over; the handle counts
/// the calls it hands over and the desk the answers it hands back, so the
/// desk drops the driver only once every call it took is answered; the
/// desk also notes which answers the driver's future has been polled
/// after (the grace for delivering them); the handle counts the calls it
/// refused itself. All of it is the desk's: none depends on the driver's
/// future being kept or polled.
///
/// **No call is taken after the step ends** (review P211-C1): the handle
/// reads `ended` and hands the call over in one synchronous stretch of
/// the driver's poll, and the watcher (or the desk's answering, on a store
/// failure) sets it in another branch of the same `select!`, on the same
/// task; the two never interleave. So once `ended` is set, `accepted` no
/// longer grows, and once `answered` reaches it the desk holds nothing of
/// the step.
#[derive(Default)]
struct StepControl {
    /// Why the step ended; `None` while it is open.
    ended: Mutex<Option<String>>,
    /// Calls the handle has handed to the desk in the step.
    accepted: AtomicU64,
    /// Answers the desk has handed back in the step, one for each call it
    /// took; never a refusal the handle made itself.
    answered: AtomicU64,
    /// `answered` as it was when the driver's future was last polled
    /// (review P209-C1: the grace for delivering an answer).
    driver_saw: AtomicU64,
    /// Calls the handle refused because the desk already held as many as
    /// it takes ([`CALL_QUEUE`], review P209-C2).
    queue_full: AtomicU64,
    /// Calls the handle refused as larger than any the desk could send.
    oversized: AtomicU64,
    /// Calls the handle refused because the step had ended (review
    /// P211-C1).
    after_end: AtomicU64,
}

impl StepControl {
    fn ended(&self) -> Option<String> {
        self.ended
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Ends the step; the first reason given stays.
    fn end(&self, why: String) {
        self.ended
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get_or_insert(why);
    }

    /// The calls the handle refused without handing them over, as the
    /// step's record and a fix attempt count them.
    fn unsent(&self) -> RefusedUnsent {
        RefusedUnsent {
            queue_full: self.queue_full.load(Ordering::SeqCst),
            oversized: self.oversized.load(Ordering::SeqCst),
            after_end: self.after_end.load(Ordering::SeqCst),
        }
    }
}

/// Why the desk ends a driver's step, once it must: the step's window has
/// passed, the owner's Stop is stored, or the run is no longer running
/// (review P205-C4). Read every `poll`; never returns otherwise.
async fn watch_step(d: &RunDeps<'_>, run_id: &str, until: DateTime<Utc>) -> String {
    loop {
        if d.cmd.clock.now_utc() >= until {
            return STEP_TIME_OVER.into();
        }
        match d.cmd.store.run(run_id) {
            Ok(Some(r)) if r.stop_requested_at.is_some() => {
                return "the owner stopped this item".into();
            }
            Ok(Some(r)) if r.state == ud_store::RUN_RUNNING => {}
            Ok(Some(r)) => return format!("the item's run is {}", r.state),
            Ok(None) => return "the item's run vanished".into(),
            Err(e) => return format!("the desk could not read the item's run: {e}"),
        }
        tokio::time::sleep(d.cmd.poll).await;
    }
}

/// The delivery grace, in polls (review P211-C1, **designer's call**):
/// once the step has ended and every call the desk took is answered, the
/// driver is dropped at the first idle check that finds its future polled
/// since the last answer was handed back, or, at the latest, this many
/// polls after the first check that found the step drained, regardless.
pub const DELIVERY_GRACE_POLLS: u32 = 3;

/// Returns once the step has ended (the watcher, or the desk's own store
/// failure), every call the desk took is answered, and the delivery grace
/// is over (reviews P207-C1, P209-C1, P211-C1).
///
/// The drain protects a command's completion: the driver is dropped only
/// once nothing of its step is being followed. It is final: after the
/// step's end the handle hands nothing more over ([`StepControl`]), so
/// once `answered` reaches `accepted` it stays there, and a driver that
/// keeps calling, each call refused by the handle at once, neither moves
/// it nor postpones this. The grace is separate and bounded: it lasts
/// until a check finds the driver's future polled since the last answer
/// was handed back, which gives a driver awaiting that answer a poll in
/// which to take it (not a guarantee that it does: a driver that spends
/// its poll elsewhere may not reach its await), and at most
/// [`DELIVERY_GRACE_POLLS`] polls.
async fn idle(poll: Duration, ctl: &StepControl) {
    // Checks of the grace left, once the step is drained.
    let mut grace: Option<u32> = None;
    loop {
        let answered = ctl.answered.load(Ordering::SeqCst);
        let drained = ctl.ended().is_some() && answered >= ctl.accepted.load(Ordering::SeqCst);
        if drained {
            let left = grace.get_or_insert(DELIVERY_GRACE_POLLS);
            if ctl.driver_saw.load(Ordering::SeqCst) >= answered || *left == 0 {
                return;
            }
            *left -= 1;
        }
        tokio::time::sleep(poll).await;
    }
}

/// The command an answer names, if any.
fn command_of(a: &ToolAnswer) -> Option<&str> {
    match a {
        ToolAnswer::Command(
            CommandAnswer::Finished { command_id, .. }
            | CommandAnswer::StillRunning { command_id }
            | CommandAnswer::Uncertain { command_id, .. },
        ) => Some(command_id),
        _ => None,
    }
}

/// Why a verification's read did not happen, or did not end, in time.
const WINDOW_ENDED: &str = "the verification's window ended before it answered";

const CAPTURE_JOURNAL_UNITS: usize = 8;

/// What a call after the driver's window is told.
const STEP_TIME_OVER: &str = "the step's time is over; the desk now verifies the item";

/// What a call made after the driver's step method returned is told.
const STEP_RETURNED: &str = "the driver's step has returned; no call is taken after it";

/// What a call is told if the desk did not answer it (the step's desk side
/// is gone: only when the whole run was dropped).
const NOT_ANSWERED: &str = "the desk ended the step before it answered this call";

/// Calls the desk holds waiting, besides the one it is answering (review
/// P209-C2, **designer's call**): the desk answers one at a time, so a
/// driver that awaits each answer never has more than one call out. A
/// call made while the desk holds one waiting is refused at once, by the
/// handle, with [`QUEUE_FULL`]; a driver that drops a call's future frees
/// nothing of it, since the call is the desk's until it is answered.
pub const CALL_QUEUE: usize = 1;

/// What a call is told when the desk already holds [`CALL_QUEUE`] waiting.
pub const QUEUE_FULL: &str = "the desk is still answering an earlier call of this step; \
                              await its answer before the next call";

/// The longest tool-call id the desk takes, in bytes (the ledger's bound).
pub const MAX_CALL_ID_BYTES: usize = 128;

/// Calls of a step whose answer started no new command (a refusal, an
/// invalid call, or a repeat the ledger answered from a command already
/// kept) that the step's record keeps; the rest are counted, not kept
/// (review P209-C2). Every call that started a command is kept.
pub const KEPT_OTHER_CALLS: usize = 32;

/// One call of the driver, as the desk receives it.
enum ToolRequest {
    Host {
        tool_call_id: String,
        command: String,
    },
    Root {
        tool_call_id: String,
        verb: Verb,
        effect_set: Option<Vec<Effect>>,
    },
    /// A call the driver refused itself (PLAN Task 28 Part C2), handed
    /// over only to be kept in the step's record.
    Refused {
        tool_call_id: String,
        tool: String,
        request: String,
        reason: String,
    },
}

impl ToolRequest {
    /// Why the call is larger than any the desk could send, if it is
    /// (reviews P209-C2, P211-C2): checked before the call is handed over,
    /// so the desk never holds more than the bounds below, and without
    /// building or cloning anything of the call. The bounds are the
    /// ledger's and the wrapper's own: a tool-call id of at most
    /// [`MAX_CALL_ID_BYTES`]; a command line of at most
    /// [`commands::MAX_COMMAND_BYTES`]; for a verb, at most
    /// [`ud_root_proto::message::MAX_EFFECTS`] effects, at most
    /// [`ud_root_proto::message::MAX_ARGS`] arguments (counted first, in
    /// constant time, [`Verb::arg_count`]), each of at most
    /// [`ud_root_proto::message::MAX_ARG_BYTES`] (the wire's own checks in
    /// `Act::check`), and an early payload bound: the id, the arguments
    /// and the effects' text together at most
    /// [`ud_root_proto::MAX_MESSAGE_BYTES`]. That sum is not the encoded
    /// message's size (the encoding adds its fields, quoting and the
    /// frame); the encoder's own check of the signed message's size stays
    /// the final one. No call within these bounds is refused here, and none
    /// beyond them could be sent.
    fn oversized(&self) -> Option<String> {
        use ud_root_proto::message::{MAX_ARG_BYTES, MAX_ARGS, MAX_EFFECTS};
        match self {
            ToolRequest::Host {
                tool_call_id,
                command,
            } => (tool_call_id.len() > MAX_CALL_ID_BYTES
                || command.len() > commands::MAX_COMMAND_BYTES)
                .then(|| {
                    format!(
                        "the call is too large: a tool-call id is at most {MAX_CALL_ID_BYTES} \
                         bytes, a command at most {} bytes",
                        commands::MAX_COMMAND_BYTES
                    )
                }),
            ToolRequest::Root {
                tool_call_id,
                verb,
                effect_set,
            } => {
                let effects = effect_set.as_deref().unwrap_or_default();
                let too_large = tool_call_id.len() > MAX_CALL_ID_BYTES
                    || effects.len() > MAX_EFFECTS
                    || verb.arg_count() > MAX_ARGS
                    || {
                        // Walked only once the count is bounded.
                        let args = verb.arg_sizes();
                        let text = |o: &Option<String>| o.as_deref().map_or(0, str::len);
                        let payload = effects
                            .iter()
                            .map(|e| e.package.len() + text(&e.installed) + text(&e.candidate))
                            .fold(
                                tool_call_id.len().saturating_add(args.total),
                                usize::saturating_add,
                            );
                        args.longest > MAX_ARG_BYTES || payload > ud_root_proto::MAX_MESSAGE_BYTES
                    };
                too_large.then(|| {
                    format!(
                        "the call is too large: a tool-call id is at most {MAX_CALL_ID_BYTES} \
                         bytes, an effect set at most {MAX_EFFECTS} entries, a verb at most \
                         {MAX_ARGS} arguments of at most {MAX_ARG_BYTES} bytes each, and a \
                         verb's message at most {} bytes",
                        ud_root_proto::MAX_MESSAGE_BYTES
                    )
                })
            }
            // The driver's own refusal: its texts within what the desk
            // holds for a call (its tool's name is a short fixed word).
            ToolRequest::Refused {
                tool_call_id,
                tool,
                request,
                reason,
            } => (tool_call_id.len() > MAX_CALL_ID_BYTES
                || tool.len() > 32
                || request.len().saturating_add(reason.len()) > ud_root_proto::MAX_MESSAGE_BYTES)
                .then(|| {
                    format!(
                        "the call is too large: a tool-call id is at most {MAX_CALL_ID_BYTES} \
                         bytes, a call's text at most {} bytes",
                        ud_root_proto::MAX_MESSAGE_BYTES
                    )
                }),
        }
    }
}

/// A call and where its answer goes.
struct Request {
    call: ToolRequest,
    reply: oneshot::Sender<Answered>,
}

/// The desk's answer to a call, with the run's covered set after it.
struct Answered {
    answer: Result<ToolAnswer, StoreError>,
    covered: Option<CoveredSet>,
}

/// The driver's handle on the item's run during one of its steps (see
/// [`crate::driver`]). Every call goes through Part A's ledger, for the
/// item's own run, host and account; the driver cannot name another.
///
/// The handle answers no call itself (review P207-C1): a call is handed
/// to the desk, which admits, launches and follows its command in its own
/// future, polled by the desk beside the driver's, and the handle only
/// awaits the answer. Dropping that await, or not polling it, does not
/// cancel or stall the command; the desk still follows it to its end,
/// records the call, and waits for it before the step ends.
///
/// The desk takes a bounded number of calls (review P209-C2): the one it
/// is answering and at most [`CALL_QUEUE`] waiting, and none once the
/// step has ended (review P211-C1). A call made after the step's end, one
/// beyond the queue, or one larger than any the desk could send, is
/// refused by the handle at once, without being handed over; the step's
/// record counts these refusals and keeps nothing else of them, and they
/// do not hold the step open. Being immediate, they do not suspend the
/// driver: see [`UpdateDriver`]'s prompt-return rule.
pub struct RunTools<'t> {
    desk: mpsc::Sender<Request>,
    ctl: Arc<StepControl>,
    item: &'t ClickItem,
    open_until: Option<DateTime<Utc>>,
    covered: Option<CoveredSet>,
}

impl RunTools<'_> {
    /// The run's covered set as of the last answer this handle received
    /// (or the step's start). It is not the desk's live set: an answer the
    /// driver did not take (it dropped the call's future) leaves it as it
    /// was, though the desk may have extended the set for that call.
    pub fn covered(&self) -> Option<&CoveredSet> {
        self.covered.as_ref()
    }

    /// The item.
    pub fn item(&self) -> &ClickItem {
        self.item
    }

    /// The end of the driver's current step: no call is admitted at or
    /// after it.
    pub fn open_until(&self) -> Option<DateTime<Utc>> {
        self.open_until
    }

    /// `ud_host_run`: one command line as the item's account (Part A's
    /// [`commands::host_command`]), during the driver's step only.
    pub async fn host_run(
        &mut self,
        tool_call_id: &str,
        command: &str,
    ) -> Result<ToolAnswer, StoreError> {
        self.ask(ToolRequest::Host {
            tool_call_id: tool_call_id.to_owned(),
            command: command.to_owned(),
        })
        .await
    }

    /// `ud_root`: one wrapper verb (Part A's [`commands::root_command`]),
    /// during the driver's step only. The run's backup is the desk's: a
    /// `backup`, `restore` or `discard-replaced` from the driver is
    /// refused. Before a verb whose packages the run's backup does not
    /// cover is admitted, the desk adds them to the backup (14.5
    /// *Coverage*); if it cannot, the verb is refused with the reason and
    /// nothing of it is admitted.
    pub async fn root(
        &mut self,
        tool_call_id: &str,
        verb: Verb,
        effect_set: Option<Vec<Effect>>,
    ) -> Result<ToolAnswer, StoreError> {
        self.ask(ToolRequest::Root {
            tool_call_id: tool_call_id.to_owned(),
            verb,
            effect_set,
        })
        .await
    }

    /// Keeps a call the driver refused itself, before it reached
    /// [`RunTools::host_run`] or [`RunTools::root`] (PLAN Task 28 Part C2:
    /// an approval verb, a verb the wrapper does not have, a call for
    /// another item), in the step's record like the desk's own refusals,
    /// bounded the same way ([`KEPT_OTHER_CALLS`], then counted), and
    /// answers it with `reason`. `tool` names the call's tool (`host`,
    /// `root`, `report`); `request` is its text, which the record redacts
    /// and cuts. Nothing is admitted or sent. The handle's own refusals
    /// apply first, so after the step's end it is only counted, as any
    /// call is.
    pub async fn refuse(
        &mut self,
        tool_call_id: &str,
        tool: &str,
        request: &str,
        reason: &str,
    ) -> Result<ToolAnswer, StoreError> {
        self.ask(ToolRequest::Refused {
            tool_call_id: tool_call_id.to_owned(),
            tool: tool.to_owned(),
            request: request.to_owned(),
            reason: reason.to_owned(),
        })
        .await
    }

    /// Hands `call` to the desk and awaits its answer. The hand-over is
    /// synchronous, so a call is either with the desk whole or never was.
    /// Three refusals are the handle's own, made here before the first
    /// await and only counted: a call made once the step has ended (review
    /// P211-C1: the desk would only refuse it, and handing it over would
    /// keep the desk answering), a call too large, and one made while the
    /// desk already holds [`CALL_QUEUE`] calls waiting (review P209-C2).
    ///
    /// Each is answered without suspending, so a driver that calls again
    /// at once on such an answer loops without returning from its poll:
    /// the prompt-return rule of [`UpdateDriver`] applies to it, and such
    /// a loop must await something that can be pending (its provider, a
    /// timer, a yield) between calls.
    async fn ask(&mut self, call: ToolRequest) -> Result<ToolAnswer, StoreError> {
        if let Some(why) = self.ctl.ended() {
            self.ctl.after_end.fetch_add(1, Ordering::SeqCst);
            return Ok(ToolAnswer::Refused(why));
        }
        if let Some(why) = call.oversized() {
            self.ctl.oversized.fetch_add(1, Ordering::SeqCst);
            return Ok(ToolAnswer::Refused(why));
        }
        let (reply, answer) = oneshot::channel();
        // Counted before the hand-over, so the desk never finds a call
        // with it that `accepted` does not count.
        self.ctl.accepted.fetch_add(1, Ordering::SeqCst);
        match self.desk.try_send(Request { call, reply }) {
            Ok(()) => {}
            Err(e) => {
                self.ctl.accepted.fetch_sub(1, Ordering::SeqCst);
                return Ok(ToolAnswer::Refused(match e {
                    mpsc::error::TrySendError::Full(_) => {
                        self.ctl.queue_full.fetch_add(1, Ordering::SeqCst);
                        QUEUE_FULL.into()
                    }
                    mpsc::error::TrySendError::Closed(_) => NOT_ANSWERED.into(),
                }));
            }
        }
        match answer.await {
            Ok(a) => {
                self.covered = a.covered;
                a.answer
            }
            Err(_) => Ok(ToolAnswer::Refused(NOT_ANSWERED.into())),
        }
    }
}

/// The desk's side of an item's run: the state machine's state, and what
/// answers the driver's calls (see [`RunTools`]).
struct Desk<'a> {
    d: &'a RunDeps<'a>,
    plan: &'a ItemPlan<'a>,
    run_id: &'a str,
    covered: Option<CoveredSet>,
    desk_calls: u32,
    /// The owner's recovery the run was reopened for (PLAN Task 33 Batch
    /// 2), `0` for the run itself: the desk's call ids carry it, so they
    /// never repeat the run's own.
    recovery: i64,
    /// PLAN Task 33 Batch 3: the recovery is a Restore from a *Not
    /// working* row, of a run that left the host as it updated it.
    row_restore: bool,
    /// Review P328 (DESIGN 15.2.8 *On a mismatch*): the wrapper refused a
    /// mutation because the host is not in the state the desk expects
    /// (another package manager changed it). From then on no mutation is
    /// sent, only bounded reads; the run ends quarantined, never through
    /// an automatic restore or a best-effort start.
    mismatch: Option<String>,
    /// Review P329-2: the package backup found the card's package moved
    /// since the click.
    changed_since_click: Option<String>,
    /// The request id of the desk's last finished root command.
    last_desk: Option<RequestId>,
    /// The driver's step is open until then; `None`: closed.
    open_until: Option<DateTime<Utc>>,
    /// The current step's calls, as the record keeps them.
    calls: Vec<ToolCall>,
    /// Of `calls`, those whose answer started no new command.
    kept_other: usize,
    /// The current step's calls not kept, past [`KEPT_OTHER_CALLS`].
    not_kept: u64,
    /// The host may have changed: the update step began, or the health
    /// unit was stopped.
    touched: bool,
    /// Shared with the desk's watcher of the current step.
    ctl: Arc<StepControl>,
    /// A user-level item's paths (PLAN Task 28 Part B2d): what its root
    /// reads may name, the signer's `item_paths`; empty for any other item.
    item_paths: Vec<String>,
    /// An account npm item's bin names the backup holds a link of: the
    /// installed manifest's and the candidate's (DESIGN 15.2.10 safeguard
    /// 4); `None` before its backup.
    npm_backed_bins: Option<BTreeSet<String>>,
    /// A restore's confirmation did not run the card's `command` check,
    /// since its approval lapsed (DESIGN 15.2.3); why, for the outcome.
    restore_skipped_command: Option<String>,
    coverage_note: Option<String>,
    /// PLAN Task 33 Batch 3: the snapshot card's `process` check's
    /// `proc-read` path ([`ud_core::checker::process_path`]).
    process_path: Option<String>,
    capture_end: Option<DateTime<Utc>>,
    /// How a user-level item's backup and restore are confirmed, decided
    /// once before anything is done on the host, and frozen for the run
    /// (owner decisions 49 and 50; [`RootCheck`]).
    root_check: Option<RootCheck>,
    /// On a host the owner marked *user files are on network storage*: the
    /// wrapper refused a read, so the result rests on the account's own
    /// evidence from here on; why (owner decision 50).
    fell_back: Option<String>,
    /// How a user-level item's version is confirmed (PLAN Task 28 Part
    /// B2d, second slice; [`VersionCheck`]), decided from the snapshot when
    /// the run is taken up; `None` for a system item.
    version: Option<VersionCheck>,
    /// On a ticked host, the wrapper refused a read of the item's version,
    /// so that conclusion rests on the account's own evidence; why. Also
    /// when the owner's patterns, read again for a held read, can no longer
    /// be carried (review P246-C4).
    version_fell_back: Option<String>,
    /// The owner's patterns the item's root version read is held to
    /// (review P246-C4, [`reader_patterns`]): read when the run is taken up
    /// and again before each held read, which carries them and is signed
    /// with them; `None` for an owner's card.
    read_patterns: Option<Vec<String>>,
    /// The label last recorded in the run's steps (review P234-C4): a new
    /// one is recorded when it changes.
    recorded_label: Option<String>,
    /// The machine id and login key the run's first passing identity check
    /// accepted for its account (DESIGN 15.2.4): every later identity
    /// check and account read of the run is held to them.
    identity: std::sync::OnceLock<RunIdentity>,
    /// The recorded machine id the pre-start check accepted before its
    /// account's first request: the run's first identity check must find
    /// it still recorded.
    taken_machine: Option<String>,
    /// The run's transport: every request through a per-user login is
    /// held to the identity the run accepted ([`crate::held`]). It keeps
    /// a system item's machine decision for the tracked accounts' reads
    /// (DESIGN 15.2.4), made through the control login before the first
    /// request through a tracked account's login.
    tx: crate::held::HeldTransport<'a>,
    /// The machine id a per-user account's backup kept on the desk was
    /// taken from: the run's accepted one when it
    /// took the backup, or the one its record names for a recovery.
    backup_source: Option<String>,
}

/// How a user-level item's version is confirmed (PLAN Task 28 Part B2d,
/// second slice; DESIGN 14.5 *As built (PLAN Task 28 Part B2d, second
/// slice)*), decided from the click snapshot alone, before anything is
/// done on the host, and kept for the run: the snapshot card's reader (the
/// checker accepted it), the snapshot's capability record and the owner's
/// host setting of decision 50. Nothing the account controls at run time
/// moves an item from one to the other.
#[derive(Debug, Clone, PartialEq, Eq)]
enum VersionCheck {
    /// The reader reads files only, and the host's wrapper works: every
    /// version sample reads the reader's file as root (`file-read`, the
    /// verb [`ud_adapters::root::version_file_read`] derives from the
    /// card), the desk parses it with the card's parser, and the account's
    /// read, which reads the same file, must agree. `ticked`: the owner's
    /// host setting is on, so a sealed refusal of the read itself falls
    /// back to the account's read, labelled (decision 50).
    Root { read: FileRead, ticked: bool },
    /// No working wrapper, or a reader root cannot confirm without running
    /// a program (decision 49's principle): the account's own evidence,
    /// labelled, with why.
    Account(String),
}

/// The owner's denylist patterns a user-level item's root version read is
/// held to now (review P246-C4), as the click's account read is held
/// (`ud_web::pi_runs`): `None` for an owner's card, which no denylist
/// holds; for an assistant card, or one whose author in the snapshot's
/// catalog revision cannot be read, the host's owner patterns as they
/// stand (none saved: none).
pub fn reader_patterns(store: &Store, item: &ClickItem) -> Result<Option<Vec<String>>, StoreError> {
    use ud_core::checker::Author;
    let author = store
        .catalog_at(item.catalog_rev)
        .ok()
        .and_then(|c| c.record(&item.record_id).map(Author::of))
        .unwrap_or(Author::Assistant);
    if author == Author::Owner {
        return Ok(None);
    }
    Ok(Some(
        store
            .discovery_host(&item.host_id)?
            .map(|h| h.denylist)
            .unwrap_or_default(),
    ))
}

/// [`reader_patterns`] as the signer and the read take it.
fn held_of(patterns: Option<&[String]>) -> ReadHeld<'_> {
    patterns.map_or(ReadHeld::Owner, ReadHeld::Assistant)
}

/// A user-level item's [`VersionCheck`], from its plan's snapshot and the
/// policy its read is held to now ([`reader_patterns`], or why it could
/// not be read); `None` for a system item.
fn version_check(
    plan: &ItemPlan<'_>,
    patterns: &Result<Option<Vec<String>>, String>,
) -> Option<VersionCheck> {
    let ItemAccount::User(account) = plan.account else {
        return None;
    };
    if let Some(why) = no_working_wrapper(plan.capability) {
        return Some(VersionCheck::Account(why.to_owned()));
    }
    let patterns = match patterns {
        Ok(p) => p.as_deref(),
        Err(why) => {
            return Some(VersionCheck::Account(format!(
                "the host's denylist could not be read: {why}"
            )));
        }
    };
    Some(
        match ud_adapters::root::version_file_read(
            &plan.sections.installed,
            &plan.sections.update,
            account,
            held_of(patterns),
        ) {
            Ok(read) => VersionCheck::Root {
                read,
                ticked: plan.item.user_files_on_network,
            },
            Err(why) => VersionCheck::Account(why),
        },
    )
}

/// How the pre-start check may end a user-level item *already up to date*
/// (PLAN Task 28 Part B2d, second slice), from its plan's snapshot and the
/// policy its read is held to now ([`reader_patterns`]): `Some(Ok(()))`,
/// only on the run's root read, which it asks first, as a system item's
/// (review P226); `Some(Err(label))`, there, on the account's read,
/// labelled; `None` for a system item.
pub fn user_up_to_date(
    plan: &ItemPlan<'_>,
    patterns: &Result<Option<Vec<String>>, String>,
) -> Option<Result<(), String>> {
    version_check(plan, patterns).map(|c| match c {
        VersionCheck::Root { .. } => Ok(()),
        VersionCheck::Account(why) => Err(format!("{ACCOUNT_EVIDENCE_LABEL}: {why}")),
    })
}

/// The version root read in `c` (a `file-read` answer) under the card's
/// reader: `Ok(None)` for a `file_version` file that is not there;
/// `Err(why)` when it does not parse, or for a `pip_metadata` venv where
/// no single `METADATA` was found (the account's reader never says *not
/// installed* there either).
fn root_reader_version(
    reader: &InstalledReader,
    c: &ud_root_proto::rootread::FileContent,
    redact: &(dyn Fn(&str) -> String + Send + Sync),
) -> Result<Option<String>, String> {
    use ud_core::checker::InstalledOutcome;
    let Some(bytes) = c.bytes() else {
        return match reader {
            InstalledReader::PipMetadata { .. } => {
                Err("no single .dist-info METADATA of the package was found".into())
            }
            _ => Ok(None),
        };
    };
    let o = match reader {
        // The account's reader's extraction, redacted as it is, so the two
        // reads agree (review P246-C1).
        InstalledReader::FileVersion { root, path, parser } => {
            let mut o = ud_adapters::checker::file_version_value(
                &format!("{root}/{path}"),
                &bytes,
                parser,
                redact,
            );
            if let InstalledOutcome::Version { version } = &mut o {
                *version = redact(version);
            }
            o
        }
        InstalledReader::PipMetadata { .. } => ud_adapters::checker::pip_version_of_header(&bytes),
        InstalledReader::Template(_) => return Err("the reader reads no file".into()),
    };
    match o {
        InstalledOutcome::Version { version } => Ok(Some(version)),
        InstalledOutcome::NotInstalled => Ok(None),
        InstalledOutcome::Failed { class } => Err(format!("it does not parse ({class})")),
    }
}

/// How a user-level item's backup and restore are confirmed (PLAN Task 28
/// Part B2d, owner decisions 49 and 50), decided once, at the start of its
/// backup step and before anything is done on the host, from two records
/// of the desk's that the account cannot change, both in the click
/// snapshot, and kept for the whole run (the run record's `backup` step
/// holds it as `root_read`):
/// - the host's root wrapper working, from the snapshot's capability
///   record (systemd, a wrapper installed, the desk's trusted release);
/// - the owner's host setting *user files are on network storage*, as the
///   click froze it ([`ClickItem::user_files_on_network`]).
///
/// Nothing the account controls at run time, its mounts included, moves an
/// item from one to another (review P234: the first slice's guesses from
/// the host's mounts are gone).
#[derive(Debug, Clone, PartialEq, Eq)]
enum RootCheck {
    /// No working wrapper: the account's own evidence, labelled (decision
    /// 49), with why.
    NoWrapper(&'static str),
    /// A root read matching the desk's kept copy is required: a refused,
    /// mismatched or failed read fails; an unverified one is uncertain.
    Required,
    /// The owner ticked the host: the read is still made; a match
    /// confirms, a mismatch fails, an unverified answer is uncertain, and a
    /// sealed refusal of the read itself ([`READ_REFUSALS`]) falls back to
    /// the account's own evidence, labelled (decision 50).
    NetworkStorage,
}

/// The wrapper's refusals of the read itself (**designer's call**, owner
/// decision 50): what its walk refuses (a FUSE, network or unmounted
/// automount file system, an entry it cannot read or a nested mount, a
/// link above the path, a bound, an I/O failure, a refused path). On a
/// ticked host only these, sealed in a request that ran to its end, fall
/// back; any other failure (the request not signed or not admitted, the
/// wrapper's own checks before the read, a unit that did not end well)
/// fails, as on any host, so a host that lost its wrapper still fails.
/// Review P238: `file-read`'s `account_access_denied` (the account could
/// not read the file itself, or root's account database does not name it
/// as the wrapper requires) is one of them. Review P246-C4's
/// `read_path_denied` (a held read met a denied path) is not: only a
/// forged account answer, or a change between the two reads, brings the
/// wrapper there, so it fails even on a ticked host.
const READ_REFUSALS: [Refusal; 7] = [
    Refusal::FileSystemUnsupported,
    Refusal::EntryUnsupported,
    Refusal::PathParentUnusable,
    Refusal::ReadLimit,
    Refusal::Io,
    Refusal::PathRefused,
    Refusal::AccountAccessDenied,
];

/// The label of a result that rests, in part, on the account's own
/// evidence (owner decision 49).
pub const ACCOUNT_EVIDENCE_LABEL: &str = ud_store::ACCOUNT_EVIDENCE_LABEL;

/// Why a user-level item's host has no working root wrapper, from the
/// snapshot's capability record (owner decision 49); `None`: it has one.
fn no_working_wrapper(cap: &ud_core::enrolment::HostCapability) -> Option<&'static str> {
    if !cap.systemd {
        return Some("the host has no systemd, which the root wrapper needs");
    }
    match (&cap.wrapper, cap.actionable_wrapper()) {
        (None, _) => Some("the host has no root wrapper installed"),
        (Some(_), None) => Some(
            "the host's root wrapper is not the desk's trusted release (run the install \
             command again)",
        ),
        (Some(_), Some(_)) => None,
    }
}

/// Whether a root command's unit ended, sealed, by exiting with `status`
/// (review P235-C1): its request *ended*, and systemd's record of the unit
/// `exited` with that status, `success` for 0 and `exit-code` otherwise.
/// A signal, a timeout or another status is not that end.
fn unit_exited(r: &RootResult, status: &str) -> bool {
    r.state == "ended"
        && r.result.as_ref().is_some_and(|x| {
            let service = if status == "0" {
                "success"
            } else {
                "exit-code"
            };
            x.service_result == service
                && x.exit_code.as_deref() == Some("exited")
                && x.exit_status.as_deref() == Some(status)
        })
}

/// The record of a kept path, as the root read digests one
/// ([`ud_root_proto::rootread::PathDigest::of`]): its entries' compared
/// fields, from the desk's own manifest.
fn kept_digest(k: &ud_xfer::proto::KeptPath) -> ud_root_proto::rootread::PathDigest {
    let entries: Vec<ud_root_proto::rootread::TreeEntry<'_>> = k
        .entries
        .iter()
        .map(|e| ud_root_proto::rootread::TreeEntry {
            rel: &e.rel,
            kind: e.kind,
            mode: e.mode,
            uid: e.uid,
            gid: e.gid,
            size: e.size,
            sha256: e.sha256.as_deref(),
            target: e.target.as_deref(),
        })
        .collect();
    ud_root_proto::rootread::PathDigest::of(&k.path, &entries)
}

/// The run's Stop check (`Desk::check_run`) from its store and id alone,
/// so the account's version read can ask it before each of its requests
/// (review P273-C1): `Err` if the run is uncertain, stopped or gone.
fn run_admits(store: &Store, run_id: &str) -> Result<(), Halt> {
    let Some(run) = store.run(run_id)? else {
        return Err(Halt::Store(StoreError::Invalid("the run vanished".into())));
    };
    if run.state == ud_store::RUN_UNCERTAIN {
        return Err(Halt::Uncertain(run.detail.unwrap_or_default()));
    }
    if run.stop_requested_at.is_some() {
        return Err(Halt::Stopped);
    }
    Ok(())
}

impl<'a> Desk<'a> {
    fn new(d: &'a RunDeps<'a>, plan: &'a ItemPlan<'a>, run_id: &'a str) -> Self {
        let item_paths = match plan.account {
            ItemAccount::User(_) => user_paths(plan).unwrap_or_default(),
            ItemAccount::Root(_) => Vec::new(),
        };
        let patterns = reader_patterns(d.cmd.store, plan.item).map_err(|e| e.to_string());
        Desk {
            item_paths,
            npm_backed_bins: None,
            process_path: ud_core::checker::process_path(plan.sections),
            capture_end: None,
            root_check: None,
            fell_back: None,
            version: version_check(plan, &patterns),
            read_patterns: patterns.ok().flatten(),
            version_fell_back: None,
            recorded_label: None,
            identity: std::sync::OnceLock::new(),
            taken_machine: None,
            tx: crate::held::HeldTransport::new(
                d.cmd.transport,
                d.cmd.store,
                plan.batch_id,
                plan.item,
                plan.host,
                match plan.account {
                    ItemAccount::User(a) => Some(a.as_str()),
                    ItemAccount::Root(_) => None,
                },
            ),
            backup_source: None,
            d,
            plan,
            run_id,
            covered: None,
            desk_calls: 0,
            recovery: 0,
            row_restore: false,
            mismatch: None,
            changed_since_click: None,
            restore_skipped_command: None,
            coverage_note: None,
            last_desk: None,
            open_until: None,
            calls: Vec::new(),
            kept_other: 0,
            not_kept: 0,
            touched: false,
            ctl: Arc::new(StepControl::default()),
        }
    }

    fn store(&self) -> &Store {
        self.d.cmd.store
    }

    fn now(&self) -> DateTime<Utc> {
        self.d.cmd.clock.now_utc()
    }

    fn elapsed_since(&self, started: std::time::Instant) -> Duration {
        self.d
            .cmd
            .clock
            .monotonic()
            .saturating_duration_since(started)
    }

    fn late(&self, until: DateTime<Utc>, started: std::time::Instant) -> bool {
        self.now() > until || self.elapsed_since(started) > LAST_LOOK
    }

    /// The run a command goes to, admitted only before `not_after` (the
    /// driver's window for its calls, a verification's for its status;
    /// `None` for the desk's other steps: review P205-C2), which is also
    /// the latest its deadline may be. With `None` two bounds remain:
    /// admission is gated by the run's budget, and execution by the
    /// command's limit from admission ([`CommandDeps::limit`]), its
    /// deadline not capped to the budget's end (P207's note).
    fn target(&self, not_after: Option<DateTime<Utc>>) -> RunTarget<'_> {
        RunTarget {
            run_id: self.run_id,
            batch_id: self.plan.batch_id,
            item: self.plan.item,
            host: self.plan.host,
            systemd: self.plan.systemd,
            not_after,
            held: self.held(),
        }
    }

    /// The identity the run accepted for its per-user account, as a command
    /// through that account's login is held to it; `None` for a system
    /// item, before the run accepted one, or once the run lost it.
    fn held(&self) -> Option<commands::Held<'_>> {
        let ItemAccount::User(account) = self.plan.account else {
            return None;
        };
        if self.tx.lost().is_some() {
            return None;
        }
        self.identity.get().map(|id| commands::Held {
            host_id: &self.plan.item.host_id,
            account,
            machine: &id.machine,
            login_key_id: &id.login_key_id,
        })
    }

    /// The run scope every root verb is signed in: the snapshot card's
    /// sections, the host's record, and the run's covered set.
    fn scope(&self) -> Scope<'_> {
        Scope {
            context: Context::Run {
                run_id: self.run_id,
                item: self.plan.item,
            },
            update: &self.plan.sections.update,
            capability: self.plan.capability,
            installed: &[],
            covered: self.covered.as_ref(),
            account_homes: self.plan.account_homes,
            upstream: Some(&self.plan.sections.upstream),
            npm: None,
            health_unit: self.plan.sections.health.unit.as_deref(),
            health_process: self.process_path.as_deref(),
            health_account: Some(self.plan.account),
            item_paths: &self.item_paths,
            reader: Some(ScopeReader {
                installed: &self.plan.sections.installed,
                held: held_of(self.read_patterns.as_deref()),
            }),
        }
    }

    fn step(&self, kind: &str, detail: serde_json::Value) -> Result<(), StoreError> {
        // Review P329's ruling (a), the follow-up: what the transport noted
        // (the desk's reads use it too) goes on the record first.
        crate::transport_events::record(self.store(), &self.tx, self.run_id, None, self.now())?;
        self.store()
            .record_run_step(self.run_id, kind, &detail.to_string(), self.now())?;
        Ok(())
    }

    /// Records the covered set as the desk now holds it: `null` when it
    /// holds none (a pending first backup that did not commit), so the
    /// record's latest `covered` row is never a set the desk dropped.
    fn record_covered(&self) -> Result<(), StoreError> {
        let v = match &self.covered {
            Some(c) => serde_json::to_value(StoredCovered {
                source_machine: self.backup_source.clone(),
                ..StoredCovered::of(c)
            })
            .map_err(|e| StoreError::Invalid(e.to_string()))?,
            None => serde_json::Value::Null,
        };
        self.step(STEP_COVERED, v)
    }

    /// Why a driver's call is refused before the ledger, if it is.
    fn closed(&self, tool_call_id: &str) -> Option<String> {
        if tool_call_id.starts_with(DESK_CALL_PREFIX) {
            return Some(format!(
                "tool-call ids starting with {DESK_CALL_PREFIX:?} are the desk's own"
            ));
        }
        if let Some(why) = self.ctl.ended() {
            return Some(why);
        }
        match self.open_until {
            None => Some("the item is not in its update or fix step".into()),
            Some(until) if self.now() >= until => Some(STEP_TIME_OVER.into()),
            Some(_) => None,
        }
    }

    /// Keeps a call and its answer in the step's record. Every call whose
    /// answer names a command not yet kept in the step is kept; of the
    /// others (refusals, invalid calls, repeats answered from the ledger)
    /// only the first [`KEPT_OTHER_CALLS`], the rest counted (review
    /// P209-C2), so a driver repeating a refused call grows the record by
    /// a counter only.
    fn keep(&mut self, tool_call_id: &str, tool: &str, request: String, answer: &ToolAnswer) {
        let new_command = command_of(answer)
            .is_some_and(|id| !self.calls.iter().any(|c| command_of(&c.answer) == Some(id)));
        if !new_command {
            if self.kept_other >= KEPT_OTHER_CALLS {
                self.not_kept += 1;
                return;
            }
            self.kept_other += 1;
        }
        self.calls.push(ToolCall {
            tool_call_id: bounded(tool_call_id, 128),
            tool: tool.to_owned(),
            request: self.shown(&request, RECORD_TEXT_LIMIT),
            answer: answer.clone(),
        });
    }

    /// `text` as the run's record keeps a driver's text: redacted whole
    /// (DESIGN 9.4), then cut to `limit` bytes.
    fn shown(&self, text: &str, limit: usize) -> String {
        bounded(&self.d.cmd.redactor.redact(text), limit)
    }

    /// Answers the driver's calls, one at a time, until the step's handle
    /// is gone and every call handed over is answered (review P207-C1).
    /// The desk polls this itself, beside the driver's future and whatever
    /// the driver does with its own: each call's admission, launch and
    /// follower run here, so a driver that drops or stops polling a call
    /// cancels or stalls nothing. A call is the desk's while it is
    /// answered, until its answer is handed over (the driver may have
    /// stopped awaiting it). The first store failure is returned, and ends
    /// the step: the desk then answers nothing more (**designer's call**).
    async fn serve(&mut self, requests: &mut mpsc::Receiver<Request>) -> Option<StoreError> {
        let mut failed: Option<StoreError> = None;
        while let Some(r) = requests.recv().await {
            let answer = match r.call {
                ToolRequest::Host {
                    tool_call_id,
                    command,
                } => self.serve_host(&tool_call_id, &command).await,
                ToolRequest::Root {
                    tool_call_id,
                    verb,
                    effect_set,
                } => self.serve_root(&tool_call_id, verb, effect_set).await,
                ToolRequest::Refused {
                    tool_call_id,
                    tool,
                    request,
                    reason,
                } => {
                    // The driver's own refusal: kept like the desk's
                    // (PLAN Task 28 Part C2), nothing admitted or sent.
                    let a = ToolAnswer::Refused(reason);
                    self.keep(&tool_call_id, &tool, request, &a);
                    Ok(a)
                }
            };
            let answer = answer.map_err(|e| {
                let why = e.to_string();
                self.ctl
                    .end(format!("the desk could not keep the run's record: {why}"));
                failed.get_or_insert(e);
                StoreError::Invalid(why)
            });
            // The driver may have dropped its await: the answer is kept in
            // the step's calls and the ledger either way.
            let _ = r.reply.send(Answered {
                answer,
                covered: self.covered.clone(),
            });
            self.ctl.answered.fetch_add(1, Ordering::SeqCst);
        }
        failed
    }

    /// `ud_host_run` on the desk's side: one command line as the item's
    /// account (Part A's [`commands::host_command`]), during the driver's
    /// step only.
    async fn serve_host(
        &mut self,
        tool_call_id: &str,
        command: &str,
    ) -> Result<ToolAnswer, StoreError> {
        // `ud_host_run`'s mistake-catcher (14.4 item 3; Part C): a command
        // line that asks for root, reboots the host or removes a package is
        // refused before anything is admitted, and kept in the step's
        // record like any refusal.
        let screened = crate::screen::host_command(command);
        let refused = self.account_refusal()?;
        let a = match (self.closed(tool_call_id), screened, refused) {
            (Some(why), _, _) => ToolAnswer::Refused(why),
            (None, Some(s), _) => ToolAnswer::Refused(s.reason().to_owned()),
            (None, None, Some(why)) => {
                ToolAnswer::Refused(format!("{}: {why}", commands::NEXT_REQUEST_WITHHELD))
            }
            (None, None, None) => {
                // Admitted only within the step's window, and stopped at
                // its end (review P205-C2, C4).
                let target = self.target(self.open_until);
                ToolAnswer::Command(
                    commands::host_command(&self.d.cmd, &target, tool_call_id, command).await?,
                )
            }
        };
        self.keep(tool_call_id, "host", command.to_owned(), &a);
        Ok(a)
    }

    /// `ud_root` on the desk's side ([`RunTools::root`]).
    async fn serve_root(
        &mut self,
        tool_call_id: &str,
        verb: Verb,
        effect_set: Option<Vec<Effect>>,
    ) -> Result<ToolAnswer, StoreError> {
        let request = format!("{} {}", verb.name(), verb.args().join(" "));
        let a = match self.closed(tool_call_id) {
            Some(why) => ToolAnswer::Refused(why),
            None => match self.root_inner(tool_call_id, verb, effect_set).await {
                Ok(a) => a,
                Err(Halt::Store(e)) => return Err(e),
                Err(Halt::Uncertain(reason)) => ToolAnswer::Refused(format!(
                    "the desk's backup before this verb ended uncertain: {reason}"
                )),
                Err(Halt::Stopped) => ToolAnswer::Refused("the owner stopped this item".into()),
            },
        };
        self.keep(tool_call_id, "root", request, &a);
        Ok(a)
    }

    async fn root_inner(
        &mut self,
        tool_call_id: &str,
        verb: Verb,
        effect_set: Option<Vec<Effect>>,
    ) -> Result<ToolAnswer, Halt> {
        // A user-level item's account has no sudo (14.4 item 1): root
        // verbs are only for an item that runs as the host's dedicated
        // account (Part A's note; Part C).
        if let ItemAccount::User(account) = self.plan.account {
            return Ok(ToolAnswer::Refused(format!(
                "`ud_root` is only for system items: this item runs as `{account}`, a \
                 user-level account with no root access; use `ud_host_run`"
            )));
        }
        if matches!(verb.name(), "backup" | "restore" | "discard-replaced") {
            return Ok(ToolAnswer::Refused(format!(
                "`{}` is the desk's own step: it backs up before the update and restores if \
                 verification fails",
                verb.name()
            )));
        }
        // 14.5 *Coverage*: cover first, then admit.
        let probe = ud_adapters::root::ActRequest {
            id: RequestId::random()
                .map_err(|_| StoreError::Invalid("no random request id could be made".into()))?,
            verb: verb.clone(),
            effect_set: effect_set.clone(),
            approval_id: None,
            origins: None,
            vector: None,
        };
        let missing = uncovered(&probe, self.covered.as_ref());
        if !missing.is_empty()
            && let Err(why) = self.back_up(&missing, false, verb.name()).await?
        {
            return Ok(ToolAnswer::Refused(why));
        }
        // Review P205-C2: the coverage backup runs on the desk's own
        // budget and may outlast the step; the verb is then refused here,
        // and the ledger enforces the step's window again at admission,
        // after its write lock.
        if let Some(why) = self.closed(tool_call_id) {
            return Ok(ToolAnswer::Refused(why));
        }
        // Review P328: after a mismatch, nothing that changes the host is
        // sent; every apt-workflow mutation carries the state the desk
        // expects, taken after the coverage backup above.
        if let Some(why) = self.mismatch_gate(&verb) {
            return Ok(ToolAnswer::Refused(why));
        }
        // Review P331 (the sweep, finding 1's class): the driver's calls
        // meet the same bar as the desk's own (`desk_root_with`): no change
        // over a unit action whose end is not established.
        if !read_only(&verb)
            && let Err(why) = self.quiescent().await?
        {
            return Ok(ToolAnswer::Refused(format!("not sent: {why}")));
        }
        let vector = match self.guard_vector(&verb)? {
            Ok(v) => v,
            Err(why) => return Ok(ToolAnswer::Refused(why)),
        };
        let guarded = vector.is_some();
        let unit_step = unit_or_path_step(&verb);
        let rd = RootDeps {
            signer: self.d.signer,
        };
        let scope = self.scope();
        let answer = commands::root_command(
            &self.d.cmd,
            &rd,
            &self.target(self.open_until),
            &scope,
            tool_call_id,
            verb,
            effect_set,
            vector,
        )
        .await?;
        if let CommandAnswer::Finished { result, .. } = &answer
            && let CommandResult::Root(r) = result.as_ref()
        {
            self.note_mismatch(tool_call_id, guarded && unit_step, r);
        }
        Ok(ToolAnswer::Command(answer))
    }

    /// The next desk call id: `desk:<what>:<n>`, and in the owner's
    /// recovery `r` `desk:r<r>:<what>:<n>` (PLAN Task 33 Batch 2).
    fn desk_call(&mut self, what: &str) -> String {
        self.desk_calls += 1;
        if self.recovery > 0 {
            format!(
                "{DESK_CALL_PREFIX}r{}:{what}:{}",
                self.recovery, self.desk_calls
            )
        } else {
            format!("{DESK_CALL_PREFIX}{what}:{}", self.desk_calls)
        }
    }

    /// One wrapper verb of the desk's own, in the run's ledger under a
    /// desk call id. A failure to run it is `Ok(Err(why))`; an uncertain
    /// end or a Stop halts the state machine.
    async fn desk_root(
        &mut self,
        what: &str,
        verb: Verb,
        not_after: Option<DateTime<Utc>>,
    ) -> Result<Result<RootResult, String>, Halt> {
        self.desk_root_with(what, verb, not_after, None, None).await
    }

    /// [`Desk::desk_root`], the message carrying `effect_set` and `vector`
    /// (reviews P325-C2, P326-C3 and P328: a restore's expected restore, and
    /// the host's state a mutation starts from). Without `vector`, an
    /// apt-workflow mutation carries the state the desk's ledger has
    /// established ([`Desk::guard_vector`]); after a mismatch, only reads
    /// are sent.
    async fn desk_root_with(
        &mut self,
        what: &str,
        verb: Verb,
        not_after: Option<DateTime<Utc>>,
        effect_set: Option<Vec<Effect>>,
        vector: Option<ud_root_proto::message::Vector>,
    ) -> Result<Result<RootResult, String>, Halt> {
        if let ItemAccount::User(_) = self.plan.account {
            if commands::control_read(&verb) && effect_set.is_none() && vector.is_none() {
                return self.desk_root_read(what, verb, not_after).await;
            }
            return Ok(Err(format!("not sent: {ACCOUNT_ROOT_REFUSED}")));
        }
        if let Some(why) = self.mismatch_gate(&verb) {
            return Ok(Err(why));
        }
        // Review P330 (the sweep, after finding 2): no change at all, not
        // only a restore, is sent over a unit action of this run whose end
        // is not established (the backup's start after a stop whose request
        // was stopped, say) until that unit's manager job is gone.
        if !read_only(&verb)
            && let Err(why) = Box::pin(self.quiescent()).await?
        {
            return Ok(Err(format!("not sent: {why}")));
        }
        let vector = match vector {
            Some(v) => Some(v),
            None => match self.guard_vector(&verb)? {
                Ok(v) => v,
                Err(why) => return Ok(Err(why)),
            },
        };
        let guarded = vector.is_some();
        let unit_step = unit_or_path_step(&verb);
        let call = self.desk_call(what);
        let rd = RootDeps {
            signer: self.d.signer,
        };
        let scope = self.scope();
        let target = self.target(not_after);
        let answer = commands::root_command(
            &self.d.cmd,
            &rd,
            &target,
            &scope,
            &call,
            verb,
            effect_set,
            vector,
        )
        .await?;
        match answer {
            CommandAnswer::Finished { command_id, result } => match *result {
                CommandResult::Root(r) => {
                    // The command id is the request id.
                    self.last_desk = RequestId::parse(&command_id);
                    self.note_mismatch(&call, guarded && unit_step, &r);
                    Ok(Ok(r))
                }
                CommandResult::Host(_) => Ok(Err("not a root command".into())),
            },
            CommandAnswer::Uncertain { reason, .. } => Err(Halt::Uncertain(reason)),
            CommandAnswer::Refused(ud_store::CommandRefusal::Stopped) => Err(Halt::Stopped),
            CommandAnswer::Refused(r) => Ok(Err(format!("not admitted: {r}"))),
            CommandAnswer::Invalid(s) => Ok(Err(format!("invalid: {s}"))),
            CommandAnswer::StillRunning { command_id } => Ok(Err(format!(
                "the ledger answered {command_id} as still running"
            ))),
        }
    }

    /// A root read of the user-level item's paths (PLAN Task 28 Part B2d),
    /// in the run's ledger under a desk call id, sent through the host's
    /// dedicated account's login ([`commands::root_read_command`]). As
    /// [`Self::desk_root`]: a failure to run it is `Ok(Err(why))`, an
    /// uncertain end or a Stop halts the state machine.
    async fn desk_root_read(
        &mut self,
        what: &str,
        verb: Verb,
        not_after: Option<DateTime<Utc>>,
    ) -> Result<Result<RootResult, String>, Halt> {
        let call = self.desk_call(what);
        let rd = RootDeps {
            signer: self.d.signer,
        };
        let scope = self.scope();
        let target = self.target(not_after);
        let answer =
            commands::root_read_command(&self.d.cmd, &rd, &target, &scope, &call, verb).await?;
        match answer {
            CommandAnswer::Finished { command_id, result } => match *result {
                CommandResult::Root(r) => {
                    self.last_desk = RequestId::parse(&command_id);
                    Ok(Ok(r))
                }
                CommandResult::Host(_) => Ok(Err("not a root command".into())),
            },
            CommandAnswer::Uncertain { reason, .. } => Err(Halt::Uncertain(reason)),
            CommandAnswer::Refused(ud_store::CommandRefusal::Stopped) => Err(Halt::Stopped),
            CommandAnswer::Refused(r) => Ok(Err(format!("not admitted: {r}"))),
            CommandAnswer::Invalid(s) => Ok(Err(format!("invalid: {s}"))),
            CommandAnswer::StillRunning { command_id } => Ok(Err(format!(
                "the ledger answered {command_id} as still running"
            ))),
        }
    }

    /// Owner decisions 49 and 50, decided once, before anything is done on
    /// the host for the item ([`RootCheck`]), from the click snapshot
    /// alone: its capability record and the owner's host setting. Kept in
    /// the run record; a label that applies from the start is recorded as
    /// the run's evidence (review P234-C4).
    fn classify(&mut self, kind: &str) -> Result<(), StoreError> {
        let check = match no_working_wrapper(self.plan.capability) {
            Some(why) => RootCheck::NoWrapper(why),
            None if self.plan.item.user_files_on_network => RootCheck::NetworkStorage,
            None => RootCheck::Required,
        };
        let (mode, why) = match &check {
            RootCheck::NoWrapper(why) => ("account_evidence", Some(*why)),
            RootCheck::Required => ("required", None),
            RootCheck::NetworkStorage => ("network_storage", None),
        };
        // PLAN Task 28 Part B2d, second slice: the version's class, from
        // the same snapshot, beside it.
        let version = match &self.version {
            Some(VersionCheck::Root { read, ticked }) => json!({
                "mode": if *ticked { "network_storage" } else { "required" },
                "reads": read.named(),
            }),
            Some(VersionCheck::Account(why)) => json!({ "mode": "account_evidence", "why": why }),
            None => serde_json::Value::Null,
        };
        self.step(
            kind,
            json!({ "root_read": { "mode": mode, "why": why }, "version_read": version }),
        )?;
        self.root_check = Some(check);
        self.note_label(kind)
    }

    /// Records the run's label (owner decisions 49 and 50; review P234-C4)
    /// in a step of `kind` when it is new or changed since the last one
    /// recorded, so that a restarted desk or an adoption finds the latest.
    fn note_label(&mut self, kind: &str) -> Result<(), StoreError> {
        let label = self.account_evidence();
        if label.is_some() && label != self.recorded_label {
            self.step(kind, json!({ EVIDENCE_LABEL_KEY: label }))?;
            self.recorded_label = label;
        }
        Ok(())
    }

    /// The root read of the item's paths (the snapshot card's, and an npm
    /// item's `<prefix>/bin/<name>` links), compared with the copy `m` (Task 28
    /// Part B2d): each path's kind, entry count, file bytes and record
    /// digest ([`kept_digest`]) must be exactly the copy's. `Ok(Err(why))`
    /// on a mismatch, a refused or failed read, or a path missing on either
    /// side; an unverified answer makes the command, and so the run,
    /// uncertain. On a ticked host (owner decision 50) a sealed refusal of
    /// the read itself ([`READ_REFUSALS`]) is `Ok(Ok(()))` instead, the
    /// result then labelled the account's evidence. No read without a
    /// working wrapper. Kept in the run record under `kind`.
    async fn confirm_as_root(
        &mut self,
        m: &ud_xfer::desk::Manifest,
        kind: &str,
        what: &str,
    ) -> Result<Result<(), String>, Halt> {
        let Some(check) = self.root_check.clone() else {
            return Ok(Err(
                "the run did not decide how to confirm the item's paths".into(),
            ));
        };
        if let RootCheck::NoWrapper(_) = check {
            return Ok(Ok(()));
        }
        let paths = self.item_paths.clone();
        if !ud_root_proto::rootread::read_paths_ok(&paths) {
            return Ok(Err(
                "the item's paths cannot be named to the root wrapper's read".into(),
            ));
        }
        self.check_run()?;
        let r = self
            .desk_root_read(what, Verb::PathRead(paths.clone()), None)
            .await?;
        // A sealed refusal of the read itself, in a request whose step
        // ended as a refusal ends, exit 1 (review P235-C1): a step that
        // failed after writing it (its outcome's directory sync, say) is a
        // wrapper failure, which fails.
        let refusal = r.as_ref().ok().and_then(|r| {
            let f = r.outcome.as_deref()?.refused.as_ref()?;
            (unit_exited(r, "1") && READ_REFUSALS.contains(&f.code)).then(|| {
                format!(
                    "the root wrapper refused the read: {}{}",
                    f.code.as_str(),
                    f.detail
                        .as_deref()
                        .map(|d| format!(" ({d})"))
                        .unwrap_or_default()
                )
            })
        });
        if let (RootCheck::NetworkStorage, Some(why)) = (&check, &refusal) {
            self.step(
                kind,
                json!({ "root_read": { "read": false, "fell_back": true, "error": why } }),
            )?;
            if self.fell_back.is_none() {
                self.fell_back = Some(format!(
                    "the host's user files are on network storage, and {why}"
                ));
                self.note_label(kind)?;
            }
            return Ok(Ok(()));
        }
        // A record only from a step that finished, exit 0 (review
        // P235-C1): one written before a later failure confirms nothing.
        let reads = match r.and_then(|r| {
            let o = verb_ok(&r)?;
            if !unit_exited(&r, "0") {
                return Err("its unit did not end successfully".into());
            }
            o.reads
                .clone()
                .ok_or_else(|| "it reported no record".to_owned())
        }) {
            Ok(v) => v,
            Err(why) => {
                self.step(
                    kind,
                    json!({ "root_read": { "read": false, "error": why } }),
                )?;
                return Ok(Err(format!("the root read failed: {why}")));
            }
        };
        let mut differ = Vec::new();
        if reads.len() != paths.len() {
            differ.push("the read did not report each path once".to_owned());
        }
        for p in &paths {
            let want = m.paths.iter().find(|k| &k.path == p).map(kept_digest);
            let got = reads.iter().find(|d| &d.path == p);
            match (want, got) {
                (Some(w), Some(g)) if w == *g => {}
                (None, _) => differ.push(format!("{p} is not in the desk's kept copy")),
                (_, None) => differ.push(format!("{p} was not read")),
                (Some(w), Some(g)) => differ.push(format!(
                    "{p} differs: {} entries and {} bytes as root reads it, {} and {} in the \
                     desk's copy",
                    g.entries, g.size, w.entries, w.size
                )),
            }
        }
        self.step(
            kind,
            json!({ "root_read": { "read": true, "matched": differ.is_empty(), "differ": differ } }),
        )?;
        if differ.is_empty() {
            Ok(Ok(()))
        } else {
            Ok(Err(differ.join("; ")))
        }
    }

    /// The page's label (owner decisions 49 and 50): the result rests on
    /// the account's own evidence, and why; `None` when the item's paths
    /// were confirmed as root, or it has none.
    fn account_evidence(&self) -> Option<String> {
        let mut why: Vec<String> = Vec::new();
        match (&self.root_check, &self.fell_back) {
            (Some(RootCheck::NoWrapper(w)), _) => why.push((*w).to_owned()),
            (_, Some(w)) => why.push(w.clone()),
            _ => {}
        }
        // PLAN Task 28 Part B2d, second slice: the version's own reason,
        // once (no working wrapper is the paths' reason too); a class's from
        // the moment the run is classed, as the paths' is, so an item that
        // ends before its backup step began says nothing it did not rest on.
        let version = match (&self.version, &self.version_fell_back) {
            (_, Some(w)) => Some(w.clone()),
            (Some(VersionCheck::Account(w)), _) if self.root_check.is_some() => Some(w.clone()),
            _ => None,
        };
        if let Some(v) = version
            && !why.contains(&v)
        {
            why.push(v);
        }
        (!why.is_empty()).then(|| format!("{ACCOUNT_EVIDENCE_LABEL}: {}", why.join("; ")))
    }

    /// PLAN Task 28 Part B2d, second slice: a user-level item's version
    /// check on the reader's file read as root (`file-read`, the verb the
    /// snapshot card gives: [`VersionCheck::Root`]), sealed, through the
    /// host's dedicated account's login, parsed by the desk with the card's
    /// parser and held to `expect` as the account's read is; and, since the
    /// account's reader reads the same file, the two must agree. A
    /// disagreement fails the check: the update toward its fix and restore,
    /// a restore toward *not restored* and quarantine; never toward
    /// *updated* (review P226's rule). A refused or failed read fails the
    /// check; on a ticked host (decision 50) a sealed refusal of the read
    /// itself, in a step that ended as a refusal ends (exit 1: reviews P235
    /// and P236), leaves the account's read to decide, labelled. An
    /// unverified answer makes the run uncertain. Nothing for any other
    /// item, nor (review P238-C2) when the account's own read failed, which
    /// fails the sample already. `account` is the account's read of the
    /// sample. What the reads
    /// found is in the verification's failures (the run record's `verify`
    /// steps) and the ledger; a fallback is recorded in a step of `kind`.
    async fn user_root_version(
        &mut self,
        expect: Expect<'_>,
        not_after: Option<DateTime<Utc>>,
        account: &Result<Option<String>, String>,
        kind: &str,
    ) -> Result<Vec<String>, Halt> {
        let Some(VersionCheck::Root { read, ticked }) = self.version.clone() else {
            return Ok(Vec::new());
        };
        // Review P238-C2: no root read after the account's own read failed:
        // the sample fails on that failure alone, and root reads nothing
        // the account did not just read itself.
        if account.is_err() {
            return Ok(Vec::new());
        }
        self.check_run()?;
        // Review P246-C4: a held read carries the owner's patterns as they
        // stand now, as the account's read just used them (review P244-C5),
        // and is signed with them. Patterns the read can no longer carry
        // (the owner added them during the run) leave this conclusion to
        // the account's read, labelled, as a ticked host's refusal does.
        let read = match read {
            FileRead::DistInfo { held: Some(_), .. } => {
                let ItemAccount::User(name) = self.plan.account else {
                    return Ok(Vec::new());
                };
                let now = reader_patterns(self.store(), self.plan.item)?.unwrap_or_default();
                match ud_adapters::root::version_file_read(
                    &self.plan.sections.installed,
                    &self.plan.sections.update,
                    name,
                    ReadHeld::Assistant(&now),
                ) {
                    Ok(r) => {
                        self.read_patterns = Some(now);
                        r
                    }
                    Err(why) => {
                        self.step(
                            kind,
                            json!({ "version_read": { "read": false, "fell_back": true, "error": why } }),
                        )?;
                        if self.version_fell_back.is_none() {
                            self.version_fell_back = Some(why);
                            self.note_label(kind)?;
                        }
                        return Ok(Vec::new());
                    }
                }
            }
            r => r,
        };
        let r = self
            .desk_root_read("version", Verb::FileRead(read.clone()), not_after)
            .await?;
        let refusal = r.as_ref().ok().and_then(|r| {
            let f = r.outcome.as_deref()?.refused.as_ref()?;
            (unit_exited(r, "1") && READ_REFUSALS.contains(&f.code)).then(|| {
                format!(
                    "the root wrapper refused the read of the item's version: {}{}",
                    f.code.as_str(),
                    f.detail
                        .as_deref()
                        .map(|d| format!(" ({d})"))
                        .unwrap_or_default()
                )
            })
        });
        if let (true, Some(why)) = (ticked, refusal) {
            self.step(
                kind,
                json!({ "version_read": { "read": false, "fell_back": true, "error": why } }),
            )?;
            if self.version_fell_back.is_none() {
                self.version_fell_back = Some(format!(
                    "the host's user files are on network storage, and {why}"
                ));
                self.note_label(kind)?;
            }
            return Ok(Vec::new());
        }
        let content = r.and_then(|r| {
            let o = verb_ok(&r)?;
            if !unit_exited(&r, "0") {
                return Err("its unit did not end successfully".into());
            }
            let c = o
                .file
                .clone()
                .ok_or_else(|| "it reported no file".to_owned())?;
            if c.path != read.named() {
                return Err(format!("it read {}, not {}", c.path, read.named()));
            }
            Ok(c)
        });
        let root = match content.and_then(|c| {
            let redactor = self.d.cmd.redactor.clone();
            root_reader_version(&self.plan.sections.installed, &c, &move |s: &str| {
                redactor.redact(s)
            })
        }) {
            Ok(v) => v,
            Err(why) => {
                return Ok(vec![format!(
                    "the item's version could not be read as root: {why}"
                )]);
            }
        };
        let mut failures = Vec::new();
        if let Err(why) =
            verify::version_verdict(&self.plan.sections.upstream, expect, root.as_deref())
        {
            failures.push(format!("the item's version, read as root: {why}"));
        }
        // Neither value is said (owner decision 53): this reaches Pi.
        if let Ok(acct) = account
            && *acct != root
        {
            failures.push(
                "the account's read of the item's version and the root wrapper's read of its \
                 file disagree"
                    .to_owned(),
            );
        }
        Ok(failures)
    }

    /// Adds `names` (packages, or paths when `paths`) to the run's backup,
    /// in requests of at most 61, each extending the covered set, which the
    /// record keeps. `Ok(Err(why))` if one is refused, said as the refusal
    /// of `for_verb` (the verb that needed it: [`uncoverable`]): the
    /// covered set is what the host's manifest says up to it.
    async fn back_up(
        &mut self,
        names: &[String],
        paths: bool,
        for_verb: &'static str,
    ) -> Result<Result<(), String>, Halt> {
        if let Err(why) = self.reconcile().await? {
            return Ok(Err(why));
        }
        let per = if paths {
            MAX_BACKUP_PATHS
        } else {
            MAX_BACKUP_PACKAGES
        };
        for chunk in names.chunks(per) {
            let key = self.plan.item.item_key.clone();
            let prev = self.covered.as_ref().map(|c| c.manifest_sha256.clone());
            let verb = if paths {
                Verb::BackupPath {
                    key,
                    prev,
                    paths: chunk.to_vec(),
                }
            } else {
                Verb::BackupApt {
                    key,
                    prev,
                    packages: chunk.to_vec(),
                }
            };
            let r = match self.desk_root("backup", verb, None).await? {
                Ok(r) => r,
                Err(why) => return Ok(Err(format!("the backup did not run: {why}"))),
            };
            let Some(id) = self.last_desk.clone() else {
                return Ok(Err("the backup's request id is not known".into()));
            };
            let Some(reply) = reply_of(&id, &r) else {
                return Ok(Err(format!(
                    "the backup did not run: {}",
                    r.detail.as_deref().unwrap_or(&r.state)
                )));
            };
            if let Some(o) = reply.outcome.as_ref().filter(|o| o.refused.is_some()) {
                return Ok(Err(uncoverable(for_verb, o).to_string()));
            }
            match CoveredSet::after_backup(self.covered.as_ref(), chunk, &id, Ok(&reply)) {
                Ok(next) => self.covered = next,
                Err(SignError::Unresolved) => {
                    return Ok(Err("the backup's result could not be read".into()));
                }
                Err(e) => return Ok(Err(e.to_string())),
            }
            self.record_covered()?;
            if let Some(why) = self.guard_moved(chunk)? {
                return Ok(Err(why));
            }
            if let Err(why) = self.reconcile().await? {
                return Ok(Err(why));
            }
            let all = chunk.iter().all(|n| {
                self.covered.as_ref().is_some_and(|c| {
                    if paths {
                        c.paths.contains_key(n)
                    } else {
                        c.covers(n)
                    }
                })
            });
            if !all && r.state != "ended" {
                return Ok(Err(format!("the backup did not finish ({})", r.state)));
            }
            if !all {
                return Ok(Err(
                    "the backup's manifest does not cover what was asked".into()
                ));
            }
        }
        Ok(Ok(()))
    }

    /// `compose-status` of the item's compose file and `services`, one of
    /// the desk's own wrapper verbs (admitted only before `not_after`): what
    /// it read, or why not.
    async fn compose_status(
        &mut self,
        what: &str,
        file: &str,
        services: &[String],
        not_after: Option<DateTime<Utc>>,
    ) -> Result<Result<ud_root_proto::ComposeReport, String>, Halt> {
        let verb = Verb::ComposeStatus {
            file: file.to_owned(),
            services: services.to_vec(),
        };
        let r = self.desk_root(what, verb, not_after).await?;
        Ok(r.and_then(|r| {
            let o = verb_ok(&r)?;
            o.compose
                .clone()
                .ok_or_else(|| "it carried no compose report".to_owned())
        }))
    }

    /// A container item's `backup compose` (PLAN Task 28 Part B2c; 14.5's
    /// `container` row), once its compose file and env inputs are covered:
    /// the effective configuration, each service's image reference and id,
    /// and the images tagged to stay local, in the run's manifest, which
    /// the covered set then names (`CoveredSet::after_compose_backup`: the
    /// file, exactly the card's services, and every input within a covered
    /// path).
    async fn back_up_compose(
        &mut self,
        file: &str,
        services: &[String],
    ) -> Result<Result<(), String>, Halt> {
        if let Err(why) = self.reconcile().await? {
            return Ok(Err(why));
        }
        let verb = Verb::BackupCompose {
            key: self.plan.item.item_key.clone(),
            prev: self.covered.as_ref().map(|c| c.manifest_sha256.clone()),
            file: file.to_owned(),
            services: services.to_vec(),
        };
        let r = match self.desk_root("backup", verb, None).await? {
            Ok(r) => r,
            Err(why) => return Ok(Err(format!("the compose backup did not run: {why}"))),
        };
        let Some(id) = self.last_desk.clone() else {
            return Ok(Err("the compose backup's request id is not known".into()));
        };
        let Some(reply) = reply_of(&id, &r) else {
            return Ok(Err(format!(
                "the compose backup did not run: {}",
                r.detail.as_deref().unwrap_or(&r.state)
            )));
        };
        if let Some(f) = reply.outcome.as_ref().and_then(|o| o.refused.as_ref()) {
            return Ok(Err(format!(
                "the compose backup was refused: {}{}",
                f.code.as_str(),
                f.detail
                    .as_deref()
                    .map(|d| format!(" ({d})"))
                    .unwrap_or_default()
            )));
        }
        match CoveredSet::after_compose_backup(
            self.covered.as_ref(),
            &id,
            file,
            services,
            Ok(&reply),
        ) {
            Ok(next) => self.covered = next,
            Err(SignError::Unresolved) => {
                return Ok(Err("the compose backup's result could not be read".into()));
            }
            Err(e) => return Ok(Err(e.to_string())),
        }
        self.record_covered()?;
        if let Err(why) = self.reconcile().await? {
            return Ok(Err(why));
        }
        if self.covered.as_ref().is_none_or(|c| c.compose.is_none()) {
            return Ok(Err(
                "the backup's manifest does not hold the compose kind asked for".into(),
            ));
        }
        Ok(Ok(()))
    }

    /// Resolves a pending covered set through its `backup` request's
    /// `status` (review P169-C2), asked up to `settle_polls` + 1 times.
    async fn reconcile(&mut self) -> Result<Result<(), String>, Halt> {
        let mut tries = self.d.cmd.settle_polls.saturating_add(1);
        loop {
            let Some(set) = self.covered.clone() else {
                return Ok(Ok(()));
            };
            let Some(p) = set.pending.clone() else {
                return Ok(Ok(()));
            };
            if tries == 0 {
                return Ok(Err(
                    "the run's last backup could not be confirmed on the host".into(),
                ));
            }
            tries -= 1;
            let Some(login) = commands::login_for(self.plan.host, &self.plan.item.account) else {
                return Ok(Err(
                    "the host card has no login for the item's account".into()
                ));
            };
            let msg = RunMessage::Status {
                id: &p.request,
                output_from: None,
            };
            let signed = match self.d.signer.sign_run(msg, &self.scope()) {
                Ok(s) => s,
                Err(e) => return Ok(Err(e.to_string())),
            };
            let mut log = OutputLog::with_limit(self.d.cmd.redactor.clone(), COMMAND_OUTPUT_LIMIT);
            let reply =
                ud_adapters::root::send(&self.tx, &login, &signed, &mut log, &self.d.cmd.redactor)
                    .await;
            match set.reconcile(reply.as_ref()) {
                Ok(next) => {
                    let changed = next != self.covered;
                    self.covered = next;
                    if changed {
                        self.record_covered()?;
                    }
                }
                Err(SignError::Unresolved) => {}
                Err(e) => return Ok(Err(e.to_string())),
            }
            if self.covered.as_ref().is_some_and(|c| c.pending.is_some()) {
                tokio::time::sleep(self.d.cmd.poll).await;
            }
        }
    }

    /// The health unit, if the wrapper may act on it: a system item's.
    fn root_unit(&self) -> Option<String> {
        match self.plan.account {
            ItemAccount::Root(_) => self.plan.sections.health.unit.clone(),
            ItemAccount::User(_) => None,
        }
    }

    /// The `process` check's path for a system item, read by the wrapper's
    /// `proc-read` in the run (PLAN Task 33 Batch 3; a user-level item's
    /// waits for Batch 5, as its runs do).
    fn root_process(&self) -> Option<String> {
        match self.plan.account {
            ItemAccount::Root(_) => self.process_path.clone(),
            ItemAccount::User(_) => None,
        }
    }

    /// PLAN Task 33 Batch 3 (DESIGN 15.2.8 *Backups kept*): one sample of
    /// a system item's checks before its backup, so the backup records
    /// whether the item worked when it was taken: the step's detail, the
    /// checks that failed apart from those whose read found nothing. Its
    /// findings never stop the run (a lost reply makes it uncertain, as
    /// any root command's does); a Restore from the row is offered only
    /// from a backup whose checks passed. `None`: the item has no such
    /// check.
    async fn pre_backup_checks(&mut self) -> Result<Option<serde_json::Value>, Halt> {
        if let Some(sys) = self.plan.item.system.clone() {
            let end = self.now() + chrono::Duration::seconds(PRE_BACKUP_CHECK_SECS);
            let c = self.tracked_checks(&sys, "pre-backup", end, None).await?;
            return Ok(Some(json!({
                "phase": "checks",
                "passed": c.failures.is_empty() && c.unavailable.is_empty(),
                "failures": c.failures,
                "unavailable": c.unavailable,
                "tracked": c.results,
            })));
        }
        let process = self.root_process();
        if self.root_unit().is_none() && process.is_none() {
            return Ok(None);
        }
        let end = self.now() + chrono::Duration::seconds(PRE_BACKUP_CHECK_SECS);
        // A check that failed, and one whose read found nothing, apart: a
        // read that found nothing says nothing of the item.
        let (mut failures, mut unavailable) = (Vec::new(), Vec::new());
        if let Some(unit) = self.root_unit() {
            let r = self
                .desk_root(
                    "pre-backup",
                    Verb::Service {
                        action: ServiceAction::Status,
                        unit,
                    },
                    Some(end),
                )
                .await?;
            match r.and_then(|r| verb_ok(&r).cloned()) {
                Ok(o) => match o.service {
                    Some(r) => {
                        if let Err(why) = verify::unit_verdict(&r) {
                            failures.push(why);
                        }
                    }
                    None => unavailable.push("the unit's status carried no report".to_owned()),
                },
                Err(why) => unavailable.push(format!("the unit's status could not be read: {why}")),
            }
        }
        if let Some(path) = process {
            let r = self
                .desk_root("pre-backup", Verb::ProcRead(path.clone()), Some(end))
                .await?;
            match r.and_then(|r| verb_ok(&r).cloned()) {
                Ok(o) => match o.process.filter(|p| p.path == path) {
                    Some(p) => {
                        if let ud_core::checker::CheckRead::Fail { reason } =
                            ud_core::checker::process_read(&path, &p.pids)
                        {
                            failures.push(reason);
                        }
                    }
                    None => unavailable.push("the process read carried no report".to_owned()),
                },
                Err(why) => unavailable.push(format!("the process could not be read: {why}")),
            }
        }
        Ok(Some(json!({
            "phase": "checks",
            "passed": failures.is_empty() && unavailable.is_empty(),
            "failures": failures,
            "unavailable": unavailable,
        })))
    }

    /// PLAN Task 33 Batch 3 (DESIGN 15.2.8 *Backups kept*): after a
    /// successful update, the wrapper's `backup-keep` marks this run's
    /// backup as the item's last successful update's, so the last-3-runs
    /// rule keeps it for a Restore from the row. The update stands either
    /// way; the step records whether the mark was made. Review P324-C4: a
    /// mark that failed is said in the run's end (`Some(why)`), and the
    /// item's next run makes it before it backs anything up
    /// ([`Desk::keep_earlier`]), so nothing prunes that backup meanwhile.
    async fn keep_backup(&mut self) -> Result<Option<String>, Halt> {
        if self.covered.is_none() || !matches!(self.plan.account, ItemAccount::Root(_)) {
            return Ok(None);
        }
        let verb = Verb::BackupKeep {
            key: self.plan.item.item_key.clone(),
            run: self.run_id.to_owned(),
        };
        let r = self.desk_root("backup-keep", verb, None).await?;
        let (detail, why) = match r.and_then(|r| verb_ok(&r).map(|_| ())) {
            Ok(()) => (json!({ "phase": "kept", "ok": true }), None),
            Err(why) => (
                json!({ "phase": "kept", "ok": false, "error": why }),
                Some(why),
            ),
        };
        self.step(STEP_BACKUP, detail)?;
        Ok(why)
    }

    /// Review P325-C1, P326-C1: after a verified update, the state every
    /// package the run's backup covers must now be in, bound to the update
    /// the run verified, never read off the host: a package of the
    /// update's accepted effect set (its `apt-upgrade`'s, as the ledger
    /// recorded it) at its candidate, any other at its backed-up state
    /// (absent included). Then dpkg's record of each, read as root in
    /// requests of at most 64 names, must be exactly that; a read that
    /// fails, finds anything else, or sees two chunks disagree with it is
    /// recorded as drift, and a Restore from the row is then refused. The
    /// wrapper compares the same baseline again under apt's lock before a
    /// Restore changes anything (P326-C3).
    async fn record_baseline(&mut self) -> Result<Result<(), String>, Halt> {
        // Review P329-1 and P329-11: the state the verified update left is
        // the one the ledger establishes (the accepted operation over the
        // backup), never what a read observes. The read only confirms it:
        // a confirmed difference is a mismatch (the caller captures and
        // quarantines); a read that is not available is recorded as such,
        // and a Restore from the row is then refused for want of it.
        if !matches!(self.plan.account, ItemAccount::Root(_))
            || self.covered.as_ref().is_none_or(|c| c.packages.is_empty())
        {
            return Ok(Ok(()));
        }
        let expected = match self.expectation()? {
            Expectation::Known(m) => m,
            Expectation::NotApt => return Ok(Ok(())),
            Expectation::Partial { why, .. } | Expectation::Unknown(why) => {
                self.step(
                    STEP_BACKUP,
                    json!({ "phase": "baseline", "unavailable": format!("the update's outcome is not established: {why}") }),
                )?;
                return Ok(Ok(()));
            }
        };
        let names: Vec<String> = expected.keys().cloned().collect();
        // Review P330-6: each package the read observed is compared, even
        // when a later chunk was not available: an observed difference
        // wins; only then is the rest recorded unavailable.
        let (read, unavailable) = self
            .read_dpkg_partial("baseline", &names, None, true)
            .await?;
        for (p, want) in &expected {
            let (version, status) = match read.get(p) {
                Some(Some((v, st))) => (v.clone(), st.clone()),
                Some(None) => (None, "un ".into()),
                None => continue,
            };
            let state = match ud_root_proto::message::settled_status(status.as_bytes()) {
                Some(true) => version.clone(),
                Some(false) => None,
                None => {
                    let why = format!("after the verified update, dpkg records {p} as {status:?}");
                    self.step(
                        STEP_BACKUP,
                        json!({ "phase": "baseline", "different": why }),
                    )?;
                    return Ok(Err(why));
                }
            };
            if state != *want {
                let why = format!(
                    "after the verified update, {p} is {} on the host, not {}, as the update left \
                     it",
                    state.as_deref().unwrap_or("absent"),
                    want.as_deref().unwrap_or("absent")
                );
                self.step(
                    STEP_BACKUP,
                    json!({ "phase": "baseline", "different": why }),
                )?;
                return Ok(Err(why));
            }
        }
        if let Some(why) = unavailable {
            self.step(
                STEP_BACKUP,
                json!({ "phase": "baseline", "unavailable": why }),
            )?;
            return Ok(Ok(()));
        }
        self.step(
            STEP_BACKUP,
            json!({ "phase": "baseline", "packages": expected }),
        )?;
        Ok(Ok(()))
    }

    /// Review P325-C1, P326-C1 and C3: the restore a Restore from the row
    /// expects: the baseline this run recorded after its verified update
    /// (every covered package, unchanged and absent ones included), and the
    /// restore from it to the backup, as the wrapper's own plan writes it
    /// (sorted; a package already at its backed-up state is none). `Err`:
    /// the baseline was not recorded whole, or drifted.
    #[allow(clippy::type_complexity)]
    fn expected_restore(
        &self,
    ) -> Result<Result<(Vec<Effect>, Vec<ud_root_proto::message::Expected>), String>, Halt> {
        let Some(covered) = self.covered.as_ref() else {
            return Ok(Err("the run recorded no backup".into()));
        };
        let baseline = self
            .store()
            .run_steps(self.run_id)?
            .into_iter()
            .rev()
            .filter(|st| st.kind == STEP_BACKUP)
            .filter_map(|st| serde_json::from_str::<serde_json::Value>(&st.detail_json).ok())
            .find(|v| v["phase"] == "baseline");
        // Review P329-1: the recorded baseline must be the state the ledger
        // reconstructs from the accepted operation and the backup; a
        // baseline that is not (an older run's observation, say), or a
        // history that does not reconstruct, refuses.
        let established = match self.expectation()? {
            Expectation::Known(m) => m,
            Expectation::NotApt => return Ok(Err("not a package backup".into())),
            Expectation::Partial { why, .. } | Expectation::Unknown(why) => {
                return Ok(Err(format!(
                    "the update's outcome cannot be reconstructed ({why}), so a restore cannot \
                     start from it"
                )));
            }
        };
        let Some(packages) = baseline.as_ref().and_then(|v| v["packages"].as_object()) else {
            return Ok(Err(
                match baseline.as_ref().and_then(|v| {
                    v["error"]
                        .as_str()
                        .or(v["unavailable"].as_str())
                        .or(v["different"].as_str())
                }) {
                    Some(why) => format!(
                        "the host was not as the verified update left it ({why}), so a restore \
                     cannot start from it"
                    ),
                    None => "the host's state after the update was not recorded whole, so it \
                         cannot be compared with the host now"
                        .into(),
                },
            ));
        };
        let recorded: BTreeMap<String, Option<String>> = packages
            .iter()
            .map(|(p, v)| (p.clone(), v.as_str().map(str::to_owned)))
            .collect();
        if recorded != established {
            return Ok(Err(
                "the recorded state after the update is not the one its accepted operation and \
                 backup give, so a restore cannot start from it"
                    .into(),
            ));
        }
        let mut effects = Vec::new();
        let mut expected = Vec::new();
        for (package, backed_up) in &covered.packages {
            let Some(after) = packages.get(package) else {
                return Ok(Err(format!(
                    "the host's state after the update does not name {package}"
                )));
            };
            let after = after.as_str().map(str::to_owned);
            expected.push(ud_root_proto::message::Expected {
                package: package.clone(),
                version: after.clone(),
                architecture: covered.architecture_at(package, after.as_deref()),
            });
            if after == *backed_up {
                continue;
            }
            effects.push(Effect {
                package: package.clone(),
                installed: after,
                candidate: backed_up.clone(),
            });
        }
        effects.sort_by(|a, b| a.package.cmp(&b.package));
        expected.sort();
        Ok(Ok((effects, expected)))
    }

    /// Review P324-C4: before anything of this run is backed up (a backup
    /// prunes the item's older runs), the item's last successful run whose
    /// mark failed is marked now. A backup the wrapper no longer has
    /// (`backup_gone`) cannot be: the step says so, and the run goes
    /// on. Review P325-C4: only `backup_gone`, the wrapper's positive
    /// proof that the backup no longer exists, is that; any other failure
    /// (an unreadable or unusable backup among them) ends the run *not
    /// started*: nothing is backed up, so nothing is pruned, until the mark
    /// is made. `Some(run)` ended.
    async fn keep_earlier(&mut self) -> Result<Option<ItemRun>, Halt> {
        if !matches!(self.plan.account, ItemAccount::Root(_)) {
            return Ok(None);
        }
        let Some(earlier) = self.store().unkept_update(&self.plan.item.item_key)? else {
            return Ok(None);
        };
        let verb = Verb::BackupKeep {
            key: self.plan.item.item_key.clone(),
            run: earlier.clone(),
        };
        let r = self.desk_root("backup-keep", verb, None).await?;
        let gone = r.as_ref().ok().is_some_and(|r| {
            r.outcome
                .as_deref()
                .and_then(|o| o.refused.as_ref())
                .is_some_and(|f| f.code == ud_root_proto::Refusal::BackupGone)
        });
        match r.and_then(|r| verb_ok(&r).map(|_| ())) {
            Ok(()) => {
                self.step(
                    STEP_BACKUP,
                    json!({ "phase": "kept", "run": earlier, "ok": true }),
                )?;
                Ok(None)
            }
            Err(why) if gone => {
                self.step(
                    STEP_BACKUP,
                    json!({ "phase": "kept", "run": earlier, "ok": false, "gone": true, "error": why }),
                )?;
                Ok(None)
            }
            Err(why) => {
                self.step(
                    STEP_BACKUP,
                    json!({ "phase": "kept", "run": earlier, "ok": false, "error": why }),
                )?;
                let detail = format!(
                    "not started: the backup of the item's last successful update (run \
                     {earlier}) could not be kept: {why}; nothing is backed up, so nothing is \
                     pruned, until it is"
                );
                self.end(
                    crate::prestart::NOT_STARTED,
                    &detail,
                    false,
                    false,
                    json!({}),
                )
                .map(Some)
            }
        }
    }

    /// The `process` check's failure, if any: the wrapper's `proc-read` of
    /// `path` within `end`, judged by step 8's classifier
    /// ([`ud_core::checker::process_read`]). A read that found nothing is a
    /// failure here: the verification needs the check to pass.
    async fn process_check(
        &mut self,
        what: &str,
        path: &str,
        end: DateTime<Utc>,
    ) -> Result<ud_core::checker::CheckRead, Halt> {
        use ud_core::checker::CheckRead;
        let r = self
            .desk_root(what, Verb::ProcRead(path.to_owned()), Some(end))
            .await?;
        Ok(match r.and_then(|r| verb_ok(&r).cloned()) {
            Ok(o) => match o.process.filter(|p| p.path == path) {
                Some(p) => ud_core::checker::process_read(path, &p.pids),
                None => CheckRead::Unavailable {
                    reason: "the process read carried no report".into(),
                },
            },
            Err(why) => CheckRead::Unavailable {
                reason: format!("the process could not be read: {why}"),
            },
        })
    }

    /// The health unit's status read within `end`, and whether the wrapper
    /// refused it with a transient code ([`TRANSIENT_UNIT_REFUSALS`]).
    async fn service_status(
        &mut self,
        end: DateTime<Utc>,
    ) -> Result<(Result<Outcome, String>, bool), Halt> {
        let Some(unit) = self.root_unit() else {
            return Ok((Err("the item has no system health unit".into()), false));
        };
        let r = self
            .desk_root(
                "health",
                Verb::Service {
                    action: ServiceAction::Status,
                    unit,
                },
                Some(end),
            )
            .await?;
        let transient = r
            .as_ref()
            .ok()
            .and_then(|r| r.outcome.as_deref())
            .and_then(|o| o.refused.as_ref())
            .is_some_and(|f| TRANSIENT_UNIT_REFUSALS.contains(&f.code));
        Ok((r.and_then(|r| verb_ok(&r).cloned()), transient))
    }

    /// Moves the run's budget ahead of a desk step.
    fn extend(&self, minutes: i64) -> Result<(), StoreError> {
        self.store()
            .extend_run_budget(self.run_id, minutes, self.d.cmd.clock)?;
        Ok(())
    }

    /// Stops the state machine if the run is uncertain or stopped.
    fn check_run(&self) -> Result<(), Halt> {
        run_admits(self.store(), self.run_id)
    }

    /// The verification's failure once the run lost the identity it held
    /// for a per-user login: its reads through that login are not used, so
    /// no check passes on them.
    fn unheld_failure(&self) -> Option<String> {
        self.tx
            .lost()
            .map(|why| format!("the reads through the account's login are not used: {why}"))
    }

    /// The account's own read of the installed version through `login`
    /// ([`ItemReads::installed`]), cut to `left` when given (a
    /// verification's window), with the run's Stop check ([`run_admits`])
    /// asked immediately before each request the read sends (review
    /// P273-C1): `pip_metadata`'s listings and its `METADATA` read, a
    /// registry reader's program search and its version program, and each
    /// read helper's hash check and request. A refusal sends nothing more;
    /// its `Halt` is this call's, whatever the read then answered or the
    /// window's end, so a Stop is the run's stopped outcome, never a failed
    /// version read.
    async fn account_version(
        &self,
        login: &HostSpec,
        left: Option<Duration>,
    ) -> Result<Result<Option<String>, String>, Halt> {
        let refused: Mutex<Option<Halt>> = Mutex::new(None);
        let unheld: Mutex<Option<String>> = Mutex::new(None);
        let read = {
            let (store, run_id, tx) = (self.store(), self.run_id, &self.tx);
            let admit = || {
                let why = match run_admits(store, run_id) {
                    Ok(()) => match tx.refusal(login) {
                        Ok(None) => return true,
                        Ok(Some(why)) => {
                            unheld
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .get_or_insert(why);
                            return false;
                        }
                        Err(e) => Halt::Store(e),
                    },
                    Err(halt) => halt,
                };
                refused
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .get_or_insert(why);
                false
            };
            let read =
                self.plan
                    .reads
                    .installed(login, &admit, ReadBinding::Run(self.identity.get()));
            match left {
                Some(left) => match tokio::time::timeout(left, read).await {
                    Ok(r) => r,
                    Err(_) => Err(WINDOW_ENDED.into()),
                },
                None => read.await,
            }
        };
        if let Some(halt) = refused
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
        {
            return Err(halt);
        }
        if let Some(why) = unheld
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
        {
            return Ok(Err(format!("{}: {why}", commands::NEXT_REQUEST_WITHHELD)));
        }
        Ok(match read {
            Ok(v) => match self.tx.refusal(login)? {
                Some(why) => Err(format!(
                    "the read through the account's login is not used: {why}"
                )),
                None => Ok(v),
            },
            Err(e) => Err(e),
        })
    }

    /// Step 4 (14.5): every check, sampled until all pass in one sample, at
    /// most `verify_rounds` samples, all within [`VERIFY_WINDOW`] on the
    /// desk's clock (review P205-C6): a sample starts only inside the
    /// window, each of its reads gets only what is left of it (the
    /// `service status` as a ledger command whose deadline is the window's
    /// end, so Part A cancels and reconciles it rather than the desk
    /// dropping it), a success completed after the window fails, and no
    /// poll is slept that would end at or past the window. The Stop is
    /// checked before each sample (review P205-C3). The failures of the
    /// last sample; empty, it passed.
    ///
    /// A container item's *compose* check (PLAN Task 28 Part B2c, DESIGN
    /// 14.13) watches its containers through the window instead: every
    /// sample is taken (it does not end at the first that passes), the
    /// first sample's containers are the baseline, any later sample that
    /// shows one replaced, restarted, stopped, missing or new, or whose
    /// compose status cannot be read, fails the check at once, and the
    /// window's last sample must pass every check (the image, the health
    /// checks, the version and `http`).
    async fn verify(&mut self, expect: Expect<'_>) -> Result<Vec<String>, Halt> {
        self.extend(DESK_STEP_MINUTES)?;
        let start = self.now();
        let end = start + chrono::Duration::from_std(VERIFY_WINDOW).unwrap_or_default();
        let poll = chrono::Duration::from_std(self.d.verify_poll).unwrap_or_default();
        let mut watch = self.compose_watch(expect);
        let mut round = 0;
        let mut previous: Option<Vec<String>> = None;
        let failures = loop {
            self.check_run()?;
            // Review P317-C6: the read-admission margin, on the clock read
            // immediately before a sample is admitted, and only for a
            // sample after the first that reads the host's state without a
            // container watch, whose own two-minute observation stands: a
            // sample too near the window's end to start its root reads in
            // time is not admitted, and the previous sample's findings
            // stand.
            if let Some(p) = previous.take() {
                let margin = chrono::Duration::seconds(VERIFY_SAMPLE_MARGIN_SECS);
                if watch.is_none() && self.now() + margin >= end {
                    break p;
                }
            }
            round += 1;
            let mut failures = self.sample(expect, end, watch.as_mut()).await?;
            let now = self.now();
            let last = round >= self.d.verify_rounds.max(1) || now + poll >= end;
            if watch.as_ref().is_some_and(|w| w.broken) {
                break failures;
            }
            if failures.is_empty() && (watch.is_none() || last) {
                if now > end {
                    failures.push(format!(
                        "the checks passed only after the verification's {} seconds had ended",
                        VERIFY_WINDOW.as_secs()
                    ));
                }
                break failures;
            }
            if last {
                break failures;
            }
            tokio::time::sleep(self.d.verify_poll).await;
            previous = Some(failures);
        };
        let mut failures = failures;
        failures.extend(self.unheld_failure());
        self.step(
            STEP_VERIFY,
            json!({
                "expect": match expect {
                    Expect::Target(t) => json!({"target": t}),
                    Expect::Restored(v) => json!({"restored": v}),
                },
                "samples": round,
                "passed": failures.is_empty(),
                "failures": failures,
                "skipped": self.restore_skipped_command,
            }),
        )?;
        Ok(failures)
    }

    /// The *compose* check's state for a container item's verification
    /// (PLAN Task 28 Part B2c); `None` for every other kind. A restore's
    /// confirmation holds the containers to the images the run's backup
    /// kept.
    fn compose_watch(&self, expect: Expect<'_>) -> Option<ComposeWatch> {
        let Update::Container {
            compose_file,
            services,
        } = &self.plan.sections.update
        else {
            return None;
        };
        // Review P225-C1: what the update must have installed, from the
        // click's snapshot alone: the item's `target_version`, frozen at the
        // click from the desk's own registry read (the checker's upstream
        // observation; the run gate holds the item to the snapshot), under
        // the snapshot card's `container_registry` repository. Neither Pi
        // nor the host can write it. A container card is always that
        // adapter under `docker_digest` (the checker's steps 4 and 6); any
        // other fails the check.
        let target = match (
            &self.plan.sections.upstream.source,
            self.plan.sections.upstream.scheme,
        ) {
            (UpstreamSource::ContainerRegistry { image, .. }, Scheme::DockerDigest) => {
                Ok((image.clone(), self.plan.item.target_version.clone()))
            }
            _ => Err(
                "a container item's target must be a container_registry digest \
                      (docker_digest), so the image it installed cannot be checked"
                    .to_owned(),
            ),
        };
        Some(ComposeWatch {
            file: compose_file.clone(),
            services: services.clone(),
            target,
            kept: match expect {
                Expect::Target(_) => None,
                Expect::Restored(_) => Some(
                    self.covered
                        .as_ref()
                        .and_then(|c| c.compose.as_ref())
                        .map(|c| c.images.clone())
                        .unwrap_or_default(),
                ),
            },
            baseline: None,
            broken: false,
        })
    }

    /// What is left of a verification's window ending at `end`; `None`
    /// once it has ended.
    fn left(&self, end: DateTime<Utc>) -> Option<Duration> {
        (end - self.now()).to_std().ok().filter(|l| !l.is_zero())
    }

    /// One sample; each read bounded by what is left of the window ending
    /// at `end`. The version read and the `http` fetch only read, so one
    /// cut at the window's end is dropped.
    async fn sample(
        &mut self,
        expect: Expect<'_>,
        end: DateTime<Utc>,
        watch: Option<&mut ComposeWatch>,
    ) -> Result<Vec<String>, Halt> {
        let s = self.plan.sections;
        let mut failures = Vec::new();
        let read = match commands::checked_login(
            self.d.cmd.store,
            self.plan.batch_id,
            self.plan.item,
            self.plan.host,
        )? {
            // Review P273-C1: the Stop is checked before each of the
            // read's requests, and a refusal ends the sample stopped.
            Ok(login) => match self.left(end) {
                Some(left) => self.account_version(&login, Some(left)).await?,
                None => Err(WINDOW_ENDED.into()),
            },
            Err(why) => Err(format!("the item's login was not checked: {why}")),
        };
        let account = read.clone();
        match read {
            Ok(v) => {
                if let Err(why) = verify::version_verdict(&s.upstream, expect, v.as_deref()) {
                    failures.push(why);
                }
            }
            Err(e) => failures.push(format!("the version read failed: {e}")),
        }
        // Review P226: an apt item's version is dpkg's record, read as root
        // by the wrapper and sealed; the account's read above is only a
        // cross-check, which must agree.
        if matches!(s.update, Update::Apt { .. }) {
            failures.extend(self.root_version(expect, Some(end), &account).await?);
        }
        // PLAN Task 28 Part B2d, second slice: a user-level item's version
        // file, read as root likewise, where its reader reads files.
        failures.extend(
            self.user_root_version(expect, Some(end), &account, STEP_VERIFY)
                .await?,
        );
        let mut unit: Option<SystemServiceReport> = None;
        if self.root_unit().is_some() {
            // Review P320 (the verification retries): the wrapper refuses a
            // status read while the host's unit graph changes under its
            // walk (`unit_query_failed`, `unit_view_stale`); such a read is
            // tried again, with a bounded backoff, inside the window. Stop
            // and uncertainty halt as ever; success needs a fresh good
            // read, and retries that run out are this sample's failure.
            let mut tries = 0u32;
            let read = loop {
                // Review P321-C6: the wrapper's typed refusal code decides,
                // never the text of an error.
                let (r, transient) = self.service_status(end).await?;
                let pause = self
                    .d
                    .verify_poll
                    .min(Duration::from_secs(1 << tries.min(4)));
                let room = chrono::Duration::from_std(pause).unwrap_or(chrono::Duration::MAX);
                if !transient || tries >= UNIT_READ_RETRIES || self.now() + room >= end {
                    break r;
                }
                tries += 1;
                tokio::time::sleep(pause).await;
                self.check_run()?;
            };
            match read {
                Ok(o) => match o.service {
                    Some(r) => {
                        if let Err(why) = verify::unit_verdict(&r) {
                            failures.push(why);
                        }
                        unit = Some(r);
                    }
                    None => failures.push("the unit's status carried no report".into()),
                },
                Err(why) => failures.push(format!("the unit's status could not be read: {why}")),
            }
        } else if let Some(name) = self.user_unit() {
            // A user-level unit, read as the account (PLAN Task 28 Part
            // B2): cut to what is left of the window, as the version read.
            let read = match self.left(end) {
                Some(left) => match tokio::time::timeout(left, self.user_unit_state(&name)).await {
                    Ok(r) => r?,
                    Err(_) => Err(WINDOW_ENDED.into()),
                },
                None => Err(WINDOW_ENDED.into()),
            };
            match read {
                Ok((active, sub)) => {
                    if let ud_core::checker::CheckRead::Fail { reason } =
                        ud_core::checker::service_read(&name, &active, &sub)
                    {
                        failures.push(reason);
                    }
                }
                Err(why) => failures.push(format!("the unit's status could not be read: {why}")),
            }
        }
        // PLAN Task 33 Batch 3 (DESIGN 15.2.7): the `process` check, read
        // through the wrapper's `proc-read` as a ledger command whose
        // deadline is the window's end, judged as step 8 judged it.
        if let Some(path) = self.root_process() {
            match self.process_check("health", &path, end).await? {
                ud_core::checker::CheckRead::Pass => {}
                ud_core::checker::CheckRead::Fail { reason }
                | ud_core::checker::CheckRead::Unavailable { reason } => failures.push(reason),
            }
        }
        if let Some(cmd) = &s.health.command {
            let lapsed = match expect {
                Expect::Restored(_) => self.command_lapse()?,
                Expect::Target(_) => None,
            };
            match lapsed {
                Some(why) => {
                    self.restore_skipped_command =
                        Some(format!("the command check was skipped: {why}"));
                }
                None => match self.command_check(&cmd.argv, end).await? {
                    ud_core::checker::CheckRead::Pass => {}
                    ud_core::checker::CheckRead::Fail { reason }
                    | ud_core::checker::CheckRead::Unavailable { reason } => failures.push(reason),
                },
            }
        }
        // The *compose* check (14.13), read as a ledger command whose
        // deadline is the window's end, as the unit's status is.
        let mut compose: Option<ud_root_proto::ComposeReport> = None;
        if let Some(w) = watch {
            let (file, services) = (w.file.clone(), w.services.clone());
            match self
                .compose_status("health", &file, &services, Some(end))
                .await?
            {
                Ok(report) => {
                    match verify::compose_stability(&report, &services, w.baseline.as_deref()) {
                        Ok(seen) => {
                            w.baseline.get_or_insert(seen);
                        }
                        Err(why) => {
                            failures.push(why);
                            w.broken = true;
                        }
                    }
                    let images = match (&w.kept, &w.target) {
                        (Some(k), _) => Ok(verify::ComposeImages::Kept(k)),
                        (None, Ok((repository, digest))) => {
                            Ok(verify::ComposeImages::Installed { repository, digest })
                        }
                        (None, Err(why)) => Err(why.clone()),
                    };
                    match images {
                        Ok(images) => {
                            failures.extend(verify::compose_readiness(&report, &services, images));
                        }
                        Err(why) => failures.push(why),
                    }
                    compose = Some(report);
                }
                Err(why) => {
                    // Stability cannot be shown across a sample not read.
                    failures.push(format!("the compose status could not be read: {why}"));
                    w.broken = true;
                }
            }
        }
        if let Some(h) = &s.health.http {
            if let Update::Container { services, .. } = &s.update {
                // A container item's port is a binding one of its
                // services publishes over the destination (14.13), read
                // again from this sample.
                match &compose {
                    Some(report) => {
                        if let Err(why) = verify::compose_binding(
                            report,
                            services,
                            h.port,
                            destination_ip(&self.plan.item.destination),
                        ) {
                            failures.push(why);
                        }
                    }
                    None => failures.push(format!(
                        "whether a service publishes port {} could not be read",
                        h.port
                    )),
                }
            } else if let Some(name) = self.user_unit() {
                // Audit A-M6: a user-level unit's listener, read as the
                // account, as step 7 read it (14.2): the wrapper's report
                // covers system units only.
                match self.user_listens(&name, h.port, end).await? {
                    Ok(true) => {}
                    Ok(false) => failures.push(format!(
                        "the health unit does not listen on TCP port {}",
                        h.port
                    )),
                    Err(why) => failures.push(format!(
                        "whether the health unit listens on port {} could not be read: {why}",
                        h.port
                    )),
                }
            } else {
                match &unit {
                    Some(u) if verify::listens(u, h.port) => {}
                    Some(_) => failures.push(format!(
                        "the health unit does not listen on TCP port {}",
                        h.port
                    )),
                    None => failures.push(format!(
                        "whether the health unit listens on port {} could not be read",
                        h.port
                    )),
                }
            }
            // Review P272-C1: no fetch after a Stop. The listener's
            // evidence, read, missing or failed, is behind it, and a Stop
            // given during its last command (or during an `ss` that found
            // nothing to read further) is seen here, before the request
            // starts, as the run's stopped outcome.
            self.check_run()?;
            let address = match &self.plan.item.destination {
                Destination::Ssh { address, .. } => address.clone(),
                // **Designer's call**: a local host's check goes to the
                // loopback.
                Destination::Local => "127.0.0.1".to_owned(),
            };
            let got = match self.left(end) {
                Some(left) => {
                    match tokio::time::timeout(
                        left,
                        self.plan.reads.http_get(&address, h.port, &h.path),
                    )
                    .await
                    {
                        Ok(r) => r,
                        Err(_) => Err(WINDOW_ENDED.into()),
                    }
                }
                None => Err(WINDOW_ENDED.into()),
            };
            match got {
                Ok(a) => {
                    if let Err(why) = verify::http_verdict(&a, &h.expect) {
                        failures.push(why);
                    }
                }
                Err(e) => failures.push(format!("the health URL did not answer: {e}")),
            }
        }
        Ok(failures)
    }

    /// The package an apt item's version is dpkg's record of: its card's
    /// `apt_candidate` package, which the checker holds to one of the
    /// update's packages.
    fn apt_package(&self) -> Option<String> {
        match (
            &self.plan.sections.update,
            &self.plan.sections.upstream.source,
        ) {
            (Update::Apt { .. }, UpstreamSource::AptCandidate { package }) => Some(package.clone()),
            _ => None,
        }
    }

    /// dpkg's record of `package`, read as root by the wrapper
    /// (`deb-installed`, review P226) and sealed: its version when dpkg
    /// says it is installed and healthy (`ii `); `None` when dpkg does not
    /// know it or it is not installed (`n`, `c`); any other state, or a
    /// failed read, `Err`.
    async fn root_installed(
        &mut self,
        what: &str,
        package: &str,
        not_after: Option<DateTime<Utc>>,
    ) -> Result<Result<Option<String>, String>, Halt> {
        let verb = Verb::DebInstalled(vec![package.to_owned()]);
        let r = self.desk_root(what, verb, not_after).await?;
        Ok(r.and_then(|r| {
            let o = verb_ok(&r)?;
            let e = o
                .installed
                .as_deref()
                .and_then(|v| v.iter().find(|e| e.package == package))
                .ok_or_else(|| format!("the wrapper's read does not name {package}"))?;
            if let Some(v) = e.healthy_version() {
                return Ok(Some(v.to_owned()));
            }
            match e.status.as_deref() {
                None => Ok(None),
                Some(st) if matches!(st.as_bytes().get(1), Some(b'n' | b'c')) => Ok(None),
                Some(st) => Err(format!(
                    "dpkg records {package} as {st:?}, not installed and healthy"
                )),
            }
        }))
    }

    /// Review P226: an apt item's version check on dpkg's record, read as
    /// root ([`Desk::root_installed`]), held to `expect` as the account's
    /// read is; and, when the card's reader is `dpkg_version` of the same
    /// package (the same record, so the same string), the two must agree.
    /// A disagreement fails the check: the update toward its fix and
    /// restore, a restore toward *not restored* and quarantine; never
    /// toward *updated*. `account` is the account's read of the sample.
    async fn root_version(
        &mut self,
        expect: Expect<'_>,
        not_after: Option<DateTime<Utc>>,
        account: &Result<Option<String>, String>,
    ) -> Result<Vec<String>, Halt> {
        let Some(package) = self.apt_package() else {
            return Ok(vec![
                "an apt item's version must be its apt_candidate package's, which the wrapper \
                 reads as root"
                    .into(),
            ]);
        };
        let root = match self
            .root_installed("installed", &package, not_after)
            .await?
        {
            Ok(v) => v,
            Err(why) => {
                return Ok(vec![format!(
                    "dpkg's record of {package} could not be read as root: {why}"
                )]);
            }
        };
        let mut failures = Vec::new();
        if let Err(why) =
            verify::version_verdict(&self.plan.sections.upstream, expect, root.as_deref())
        {
            failures.push(format!("dpkg's record of {package}, read as root: {why}"));
        }
        let same_record = matches!(
            &self.plan.sections.installed,
            InstalledReader::Template(Template::DpkgVersion { package: p }) if *p == package
        );
        // Neither value is said (owner decision 53): this reaches Pi.
        if same_record
            && let Ok(acct) = account
            && *acct != root
        {
            failures.push(format!(
                "the account's read of {package} and dpkg's record of it read as root disagree"
            ));
        }
        Ok(failures)
    }

    /// Review P226: the pre-start check found a system item's installed
    /// version at the target or newer by the account's read alone, which
    /// the account can change, so the run confirms it first, before
    /// anything runs: through dpkg's record read as root for an apt item
    /// (and the account's read again, which must agree), through Docker's
    /// sealed record for a container item (each reference on the target
    /// digest, every container running it, healthy where it has a health
    /// check). Confirmed, the run ends *already up to date*; not, it ends
    /// *not started*, nothing having run, saying why (**designer's
    /// call**: the safe direction at the start, where nothing changed; the
    /// lock is released). PLAN Task 28 Part B2d, second slice: a user-level
    /// item whose reader's file root reads ([`VersionCheck::Root`]) through
    /// that file read as root, which the account's read must agree with
    /// ([`Desk::user_root_version`]; on a ticked host a refused read falls
    /// back, labelled). Any other kind has no root read of its version: it
    /// is not concluded *already up to date*, and the run goes on (its
    /// backup refuses the kinds not built).
    async fn confirm_up_to_date(&mut self) -> Result<Option<ItemRun>, Halt> {
        let target = self.plan.item.target_version.clone();
        let user = matches!(self.version, Some(VersionCheck::Root { .. }));
        let failures = match &self.plan.sections.update {
            Update::Apt { .. } => {
                let (account, mut f) = self.account_at(&target).await?;
                f.extend(
                    self.root_version(Expect::Target(&target), None, &account)
                        .await?,
                );
                f
            }
            // PLAN Task 28 Part B2d, second slice: a user-level item whose
            // reader's file root reads, as an apt item's dpkg record.
            _ if user => {
                let (account, mut f) = self.account_at(&target).await?;
                f.extend(
                    self.user_root_version(Expect::Target(&target), None, &account, STEP_VERIFY)
                        .await?,
                );
                f
            }
            Update::Container { .. } => {
                let watch = self.compose_watch(Expect::Target(&target));
                match watch {
                    Some(ComposeWatch {
                        file,
                        services,
                        target: Ok((repository, digest)),
                        ..
                    }) => match self.compose_status("start", &file, &services, None).await? {
                        Ok(report) => verify::compose_readiness(
                            &report,
                            &services,
                            verify::ComposeImages::Installed {
                                repository: &repository,
                                digest: &digest,
                            },
                        ),
                        Err(why) => vec![format!("the compose status could not be read: {why}")],
                    },
                    Some(ComposeWatch {
                        target: Err(why), ..
                    }) => vec![why],
                    _ => vec!["the item is not a container item".into()],
                }
            }
            _ => return Ok(None),
        };
        let mut failures = failures;
        failures.extend(self.unheld_failure());
        self.step(
            STEP_VERIFY,
            json!({
                "expect": { "already_up_to_date": target },
                "samples": 1,
                "passed": failures.is_empty(),
                "failures": failures,
            }),
        )?;
        if failures.is_empty() {
            // On a ticked host's fallback the account's read decided, and
            // the end says so (its label).
            let detail = if self.version_fell_back.is_some() {
                format!("installed {target} or newer, on the account's read")
            } else {
                format!("installed {target} or newer, confirmed by the root wrapper's sealed read")
            };
            return self
                .end(
                    crate::prestart::ALREADY_UP_TO_DATE,
                    &detail,
                    false,
                    false,
                    json!({}),
                )
                .map(Some);
        }
        self.end(
            crate::prestart::NOT_STARTED,
            &format!(
                "not started: the account's read said the target {target} or newer, but the \
                 root wrapper's sealed read does not confirm it ({}); nothing ran",
                failures.join("; ")
            ),
            false,
            false,
            json!({}),
        )
        .map(Some)
    }

    /// The account's read of the installed version, through the item's
    /// checked login, and its verdict against the target `target`; the
    /// Stop checked before each of the read's requests (review P273-C1).
    async fn account_at(
        &self,
        target: &str,
    ) -> Result<(Result<Option<String>, String>, Vec<String>), Halt> {
        let account = match commands::checked_login(
            self.d.cmd.store,
            self.plan.batch_id,
            self.plan.item,
            self.plan.host,
        )? {
            Ok(login) => self.account_version(&login, None).await?,
            Err(why) => Err(format!("the item's login was not checked: {why}")),
        };
        let mut f = Vec::new();
        match &account {
            Ok(v) => {
                if let Err(why) = verify::version_verdict(
                    &self.plan.sections.upstream,
                    Expect::Target(target),
                    v.as_deref(),
                ) {
                    f.push(why);
                }
            }
            Err(e) => f.push(format!("the version read failed: {e}")),
        }
        Ok((account, f))
    }

    /// The account's package inventory, for an apt item; recorded.
    async fn inventory(&self, when: &str) -> Result<Option<BTreeMap<String, String>>, StoreError> {
        if !matches!(self.plan.sections.update, Update::Apt { .. }) {
            return Ok(None);
        }
        match self.plan.reads.packages().await {
            Ok(m) => {
                self.step(STEP_INVENTORY, json!({ "when": when, "packages": m.len() }))?;
                Ok(Some(m))
            }
            Err(e) => {
                self.step(STEP_INVENTORY, json!({ "when": when, "error": e }))?;
                Ok(None)
            }
        }
    }

    /// Step 2.
    /// Review P329-2: the backup's version of the card's package (a
    /// `dpkg_version` reader's) against the installed version the click
    /// froze; `Some(why)` when they differ.
    fn frozen_installed_moved(&self) -> Option<String> {
        if self.plan.item.system.is_some() {
            return None;
        }
        let ud_core::machine::InstalledReader::Template(
            ud_core::templates::Template::DpkgVersion { package },
        ) = &self.plan.sections.installed
        else {
            return None;
        };
        let backed_up = self.covered.as_ref()?.packages.get(package)?.clone();
        let frozen = &self.plan.item.installed.version;
        (backed_up.as_deref() != Some(frozen.as_str())).then(|| {
            format!(
                "changed since the click: {package} is {} on the host, not the {frozen} the click \
                 saw; nothing was changed",
                backed_up.as_deref().unwrap_or("absent")
            )
        })
    }

    async fn backup_step(&mut self) -> Result<Result<(), (String, bool)>, Halt> {
        let (packages, mut paths, compose, on_desk) =
            match restore_material(self.plan, self.d.account_helper.is_some()) {
                Ok(Material::Wrapper {
                    packages,
                    paths,
                    compose,
                }) => (packages, paths, compose, false),
                Ok(Material::Desk { paths }) => (Vec::new(), paths, None, true),
                Err(why) => return Ok(Err((why, false))),
            };
        let mut npm_bins = None;
        if on_desk && let Update::Npm { package, prefix } = &self.plan.sections.update {
            match self.npm_bin_links(package, prefix).await? {
                Ok((links, names, backed)) => {
                    paths.extend(links);
                    paths = outermost(paths);
                    self.item_paths = paths.clone();
                    self.npm_backed_bins = Some(backed);
                    npm_bins = Some(names);
                }
                Err(why) => return Ok(Err((why, false))),
            }
        }
        let mut begun = json!({ "phase": "begun", "packages": packages, "paths": paths });
        if let Some(names) = npm_bins {
            begun["npm_bins"] = names;
        }
        if on_desk {
            begun["kept_on_desk"] = json!(true);
        }
        if let Some((file, services)) = &compose {
            begun["compose"] = json!({ "file": file, "services": services });
        }
        self.step(STEP_BACKUP, begun)?;
        // PLAN Task 33 Batch 3: whether the item worked when its backup was
        // taken, sampled before anything is stopped. Never blocking.
        if let Some(sample) = self.pre_backup_checks().await? {
            self.step(STEP_BACKUP, sample)?;
        }
        // Owner decision 49: how the item's paths are confirmed is decided
        // first, before the helper or the unit is touched, and kept for
        // the run.
        if on_desk {
            self.classify(STEP_BACKUP)?;
        }
        // The installed helper is checked before anything on the host is
        // touched, the unit's stop included (PLAN Task 28 Part B2b): a
        // missing or other helper ends the item *not started* with nothing
        // done.
        if on_desk && let Err(why) = self.desk_release().await? {
            self.step(
                STEP_BACKUP,
                json!({ "phase": "ended", "ok": false, "error": why }),
            )?;
            return Ok(Err((why, false)));
        }
        // Review P329-2: an apt item's package backup comes first, before
        // any unit is touched: it establishes the state every later step
        // compares against. Its version of the card's package must be the
        // one the click froze; another is *changed since the click*, with
        // nothing touched.
        let apt_first = !packages.is_empty() && !on_desk;
        if apt_first {
            if let Err(why) = self.back_up(&packages, false, "backup").await? {
                self.step(
                    STEP_BACKUP,
                    json!({ "phase": "ended", "ok": false, "error": why }),
                )?;
                return Ok(Err((why, false)));
            }
            if let Some(why) = self.frozen_installed_moved() {
                self.step(
                    STEP_BACKUP,
                    json!({ "phase": "ended", "ok": false, "changed_since_click": why }),
                )?;
                self.changed_since_click = Some(why.clone());
                return Ok(Err((why, false)));
            }
        }
        let stop_unit = self.plan.sections.backup.stop_unit && self.has_unit();
        let mut result = Ok(());
        if stop_unit {
            self.touched = true;
            if let Err(why) = self.unit_action("backup-stop", ServiceAction::Stop).await? {
                // Nothing is copied from a unit that may still run; whatever
                // the stop did, the unit is started again below.
                result = Err(format!(
                    "the health unit could not be stopped for the copy: {why}"
                ));
            }
        }
        if result.is_ok() && !packages.is_empty() && !apt_first {
            result = self.back_up(&packages, false, "backup").await?;
        }
        // A container item (PLAN Task 28 Part B2c): the compose file and
        // every env input its configuration names, the sibling `.env`
        // even when absent, are covered as paths first, as `backup compose`
        // requires (14.4 *As built (Part D2b)*).
        if result.is_ok()
            && let Some((file, services)) = &compose
        {
            match self.compose_status("status", file, services, None).await? {
                Ok(report) => {
                    paths.push(file.clone());
                    paths.extend(report.env_files);
                    paths = outermost(paths);
                    self.step(STEP_BACKUP, json!({ "compose_paths": paths }))?;
                }
                Err(why) => {
                    result = Err(format!(
                        "the compose file's inputs could not be read: {why}"
                    ));
                }
            }
        }
        if result.is_ok() && !paths.is_empty() {
            result = if on_desk {
                self.desk_backup(&paths).await?
            } else {
                self.back_up(&paths, true, "backup").await?
            };
        }
        if result.is_ok()
            && let Some((file, services)) = &compose
        {
            result = self.back_up_compose(file, services).await?;
        }
        if stop_unit
            && let Err(why) = self
                .unit_action("backup-start", ServiceAction::Start)
                .await?
        {
            return Ok(Err((
                format!(
                    "the health unit did not start again after the backup: {why}{}",
                    result
                        .as_ref()
                        .err()
                        .map(|b| format!("; the backup also failed: {b}"))
                        .unwrap_or_default()
                ),
                true,
            )));
        }
        self.step(
            STEP_BACKUP,
            json!({ "phase": "ended", "ok": result.is_ok(), "error": result.as_ref().err() }),
        )?;
        Ok(result.map_err(|w| (w, false)))
    }

    /// A user-level item's health unit, in its account's user manager
    /// (PLAN Task 28 Part B2): read, stopped and started as the account.
    fn user_unit(&self) -> Option<String> {
        match self.plan.account {
            ItemAccount::User(_) => self.plan.sections.health.unit.clone(),
            ItemAccount::Root(_) => None,
        }
    }

    /// Whether the item has a health unit the desk can act on.
    fn has_unit(&self) -> bool {
        self.root_unit().is_some() || self.user_unit().is_some()
    }

    /// The item's checked login (the snapshot's destination), or why not.
    fn login(&self) -> Result<Result<HostSpec, String>, StoreError> {
        commands::checked_login(
            self.d.cmd.store,
            self.plan.batch_id,
            self.plan.item,
            self.plan.host,
        )
    }

    async fn read_as(
        &self,
        login: &HostSpec,
        argv: &[&str],
        limit: usize,
    ) -> Result<Result<String, String>, Halt> {
        self.check_run()?;
        let argv: Vec<String> = argv.iter().map(|s| (*s).to_owned()).collect();
        match self
            .tx
            .run(login, &argv, self.d.cmd.env, limit, self.d.cmd.call_timeout)
            .await
        {
            Ok(o) if o.code == Some(0) => Ok(Ok(o.stdout)),
            Ok(o) => Ok(Err(format!("{} exited {:?}", argv.join(" "), o.code))),
            Err(e) => Ok(Err(e.to_string())),
        }
    }

    /// Why no request may go through a tracked account's login now: the
    /// run's machine decision for them refused, or the host's recorded
    /// machine id is no longer the one it accepted.
    async fn tracked_admission(&self) -> Result<Option<String>, Halt> {
        if self.tx.tracked().is_none() {
            self.check_run()?;
            let decided = check_machine(
                self.d.cmd.store,
                &self.tx,
                self.d.cmd.env,
                self.d.cmd.call_timeout,
                self.plan.batch_id,
                self.plan.item,
                self.plan.host,
                None,
            )
            .await?
            .map(|c| c.machine);
            self.tx.decide_tracked(decided);
        }
        Ok(match self.tx.tracked() {
            Some(Ok(machine)) => {
                let now = self.store().current_machine_id(&self.plan.item.host_id)?;
                (now.as_deref() != Some(machine.as_str())).then(|| MACHINE_MOVED.to_owned())
            }
            Some(Err(why)) => Some(why.clone()),
            None => Some(NO_RUN_IDENTITY.to_owned()),
        })
    }

    async fn tracked_login(&self, account: &str) -> Result<Result<HostSpec, String>, Halt> {
        if let Some(why) = self.tracked_admission().await? {
            return Ok(Err(format!("{}: {why}", commands::NEXT_REQUEST_WITHHELD)));
        }
        let Some(login) = commands::login_for(self.plan.host, account) else {
            return Ok(Err(format!("the host card has no login for {account}")));
        };
        let to = match commands::destination_of(&login) {
            Ok(to) => to,
            Err(why) => return Ok(Err(why)),
        };
        if let Some(why) = self.store().check_tracked_send_to(
            self.plan.batch_id,
            self.plan.item,
            account,
            &to.send_to(&login.id),
        )? {
            return Ok(Err(why.to_string()));
        }
        Ok(Ok(login))
    }

    async fn tracked_user_unit(
        &self,
        account: &str,
        unit: &str,
    ) -> Result<Result<String, String>, Halt> {
        let login = match self.tracked_login(account).await? {
            Ok(l) => l,
            Err(why) => return Ok(Err(why)),
        };
        let argv = [
            "sh",
            "-c",
            USER_SYSTEMCTL,
            "sh",
            "show",
            "--property=ActiveState,SubState",
            "--",
            unit,
        ];
        Ok(self.read_as(&login, &argv, 4096).await?.map(|o| {
            let mut lines: Vec<&str> = o.lines().filter(|l| !l.is_empty()).collect();
            lines.sort_unstable();
            lines.join("\n")
        }))
    }

    async fn identity_refusal(&self) -> Result<Option<String>, Halt> {
        let ItemAccount::User(account) = self.plan.account else {
            return Ok(None);
        };
        let login = match self.login()? {
            Ok(l) => l,
            Err(why) => return Ok(Some(format!("the item's login was not checked: {why}"))),
        };
        self.check_run()?;
        let expected = self
            .identity
            .get()
            .map(|id| id.machine.as_str())
            .or(self.taken_machine.as_deref());
        let checked = match check_machine(
            self.d.cmd.store,
            &self.tx,
            self.d.cmd.env,
            self.d.cmd.call_timeout,
            self.plan.batch_id,
            self.plan.item,
            self.plan.host,
            expected,
        )
        .await?
        {
            Ok(c) => c,
            Err(why) => return Ok(Some(why)),
        };
        self.tx.decided(&checked.machine);
        let (control_login, control) = (checked.control_login, checked.control);
        let reported = match self.read_as(&login, &["id", "-u"], 64).await? {
            Ok(o) => match ud_core::identity::parse_uid(&o) {
                Some(u) => u,
                None => return Ok(Some("the account's login did not report a uid".into())),
            },
            Err(why) => return Ok(Some(format!("the account's uid could not be read: {why}"))),
        };
        let passwd = match self
            .read_as(
                &control_login,
                &["getent", "passwd"],
                ud_core::identity::PASSWD_LIMIT,
            )
            .await?
        {
            Ok(o) => match ud_core::identity::parse_passwd(&o) {
                Some(p) => p,
                None => return Ok(Some("the host's accounts could not be read whole".into())),
            },
            Err(why) => {
                return Ok(Some(format!(
                    "the host's accounts could not be read: {why}"
                )));
            }
        };
        let refused = ud_core::identity::refusal(&ud_core::identity::Judged {
            account,
            reported,
            passwd: &passwd,
            control: &control,
        });
        if refused.is_none() {
            let _ = self.identity.set(RunIdentity {
                machine: checked.machine,
                login_key_id: self.plan.item.login_key_id.clone(),
            });
        }
        Ok(refused)
    }

    /// Why a per-user account's backup kept on the desk may not be put back
    /// on the host now: the backup's record names no
    /// source machine, or another machine than the host's current one or
    /// the one the run's identity check accepted. Read before anything is
    /// sent. `None` for a system item, while the run has no backup, or on a
    /// host not known to be another machine than the desk's, which the
    /// identity check refuses before anything is sent.
    fn provenance_refusal(&self) -> Result<Option<String>, StoreError> {
        if !matches!(self.plan.account, ItemAccount::User(_)) || self.covered.is_none() {
            return Ok(None);
        }
        if self
            .store()
            .desk_machine(
                &self.plan.item.host_id,
                self.plan.item.destination == Destination::Local,
            )?
            .refusal()
            .is_some()
        {
            return Ok(None);
        }
        let Some(source) = self.backup_source.as_deref() else {
            return Ok(Some(ud_store::BACKUP_NO_SOURCE.into()));
        };
        let current = self.store().current_machine_id(&self.plan.item.host_id)?;
        let accepted = self.identity.get().map(|id| id.machine.as_str());
        Ok(
            (current.as_deref() != Some(source) || accepted.is_some_and(|a| a != source))
                .then(|| ud_store::BACKUP_OTHER_SOURCE.into()),
        )
    }

    fn archives_refusal(&self) -> Option<String> {
        let package = self.covered.as_ref()?.unrecorded()?;
        Some(ud_store::archives_unrecorded(
            package,
            &self.plan.item.item_key,
            self.run_id,
        ))
    }

    /// Why nothing may be sent through the per-user account's login now:
    /// the run accepted no identity for it, the
    /// host's recorded machine id is no longer the one it accepted (moved,
    /// or no longer current after a probe), or the host's enrolment no
    /// longer names the login key it accepted. `None` for a system item.
    fn account_refusal(&self) -> Result<Option<String>, StoreError> {
        if !matches!(self.plan.account, ItemAccount::User(_)) {
            return Ok(None);
        }
        if let Some(why) = self.tx.lost() {
            return Ok(Some(why.to_owned()));
        }
        let Some(held) = self.held() else {
            return Ok(Some(NO_RUN_IDENTITY.into()));
        };
        Ok(commands::held_refusal(self.store(), &held)?.map(|why| self.tx.lose(why)))
    }

    /// The item's checked login, for a per-user account's item only while
    /// the run's accepted identity holds ([`Self::account_refusal`]).
    fn account_login(&self) -> Result<Result<HostSpec, String>, StoreError> {
        if let Some(why) = self.account_refusal()? {
            return Ok(Err(format!("{}: {why}", commands::NEXT_REQUEST_WITHHELD)));
        }
        self.login()
    }

    /// Why the run's account may not be read through its login now: the
    /// run accepted no identity for it, or the host's recorded machine id
    /// is no longer the one it accepted.
    fn identity_moved(&self) -> Result<Option<&'static str>, StoreError> {
        let Some(id) = self.identity.get() else {
            return Ok(Some(NO_RUN_IDENTITY));
        };
        let now = self.store().current_machine_id(&self.plan.item.host_id)?;
        Ok((now.as_deref() != Some(id.machine.as_str())).then_some(MACHINE_MOVED))
    }

    /// Why the approval of the card's `command` check that the click froze
    /// no longer covers it, or `None` while it does (DESIGN 15.2.3). Only
    /// that approval counts: a click that froze none has none, and a new
    /// approval of the same argv is not its.
    fn command_lapse(&self) -> Result<Option<String>, Halt> {
        let why = match &self.plan.item.command_approval {
            None => Some("no approval of the command check was frozen with the click".to_owned()),
            Some(a) => self.store().approval_lapse(a.approval_id, &a.digest)?,
        };
        Ok(why.map(|w| {
            let w = w.strip_prefix("the approval lapsed: ").unwrap_or(&w);
            format!("approval lapsed: {w}")
        }))
    }

    /// DESIGN 15.2.3: the approval of the card's `command` check, checked
    /// before anything runs and before the method's own step. Lapsed, the
    /// item ends *changed since the click*, with nothing run. `None` for a
    /// card without one, or while it is live.
    async fn command_approval_check(&mut self, phase: &str) -> Result<Option<ItemRun>, Halt> {
        if self.plan.sections.health.command.is_none() {
            return Ok(None);
        }
        self.check_run()?;
        let Some(why) = self.command_lapse()? else {
            return Ok(None);
        };
        self.step(
            STEP_ORIGIN,
            json!({ "phase": phase, "command_approval": why }),
        )?;
        self.end(
            crate::prestart::CHANGED_SINCE_CLICK,
            &format!("changed since the click: the command check's {why}; nothing was run"),
            false,
            false,
            json!({}),
        )
        .map(Some)
    }

    /// DESIGN 15.2.3, 15.2.7: the card's `command` check, run once as the
    /// item's account, only under the live approval of exactly its argv and
    /// after the account's identity and the host's machine id are read
    /// again, bounded on the host to
    /// [`ud_core::checker::COMMAND_SECS`] and on the desk to the window.
    /// Skipped, it is not a pass: it is a failure with its reason
    /// (**designer's call**), so a verification is not established by it.
    /// A restore's confirmation does not run it once its approval lapsed,
    /// and the restore names it skipped instead.
    async fn command_check(
        &self,
        argv: &[String],
        end: DateTime<Utc>,
    ) -> Result<ud_core::checker::CheckRead, Halt> {
        use ud_core::checker::{COMMAND_SECS, CheckRead, command_read};
        let skipped = |why: String| CheckRead::Unavailable {
            reason: format!("the command check was skipped: {why}"),
        };
        self.check_run()?;
        if let Some(why) = self.command_lapse()? {
            return Ok(skipped(why));
        }
        if let Some(why) = self.identity_refusal().await? {
            return Ok(skipped(why));
        }
        let login = match self.account_login()? {
            Ok(l) => l,
            Err(why) => return Ok(skipped(format!("the item's login was not checked: {why}"))),
        };
        let Some(left) = self.left(end) else {
            return Ok(skipped(WINDOW_ENDED.into()));
        };
        let bounded: Vec<String> = ["timeout", "-k", "2", &COMMAND_SECS.to_string()]
            .into_iter()
            .map(str::to_owned)
            .chain(argv.iter().cloned())
            .collect();
        self.check_run()?;
        let wait = left.min(Duration::from_secs(COMMAND_SECS + 5));
        Ok(
            match self
                .tx
                .run(&login, &bounded, self.d.cmd.env, 4096, wait)
                .await
            {
                Ok(o) => command_read(Ok(o.code.filter(|c| ![124, 137].contains(c)))),
                Err(TransportError::Timeout) => command_read(Ok(None)),
                Err(e) => command_read(Err(&e.to_string())),
            },
        )
    }

    async fn npm_origin_check(&mut self, phase: &str) -> Result<Option<ItemRun>, Halt> {
        let (Update::Npm { package, prefix }, Some(frozen)) =
            (&self.plan.sections.update, &self.plan.item.npm_origin)
        else {
            return Ok(None);
        };
        self.check_run()?;
        let lapse = match &frozen.approval {
            None => Some("no approval of the registry was frozen with the click".to_owned()),
            Some(a) => self.store().approval_lapse(a.approval_id, &a.digest)?,
        };
        if let Some(why) = lapse {
            self.step(STEP_ORIGIN, json!({ "phase": phase, "approval": why }))?;
            return self
                .end(
                    crate::driver::ORIGIN_CHANGED,
                    &format!("changed since the click: {why}; nothing was run"),
                    false,
                    false,
                    json!({}),
                )
                .map(Some);
        }
        let read = match self.account_login()? {
            Ok(login) => ud_adapters::checker::npm_registry_read(
                &self.tx,
                self.d.cmd.env,
                self.d.cmd.call_timeout,
                &login,
                package,
                prefix,
            )
            .await
            .map(|registry| match registry {
                Some(r) if r == frozen.registry => Ok(frozen.clone()),
                Some(r) => Err(format!(
                    "{package} now resolves from the registry {r}, not the approved {}",
                    frozen.registry
                )),
                None => Err(ud_core::npm_origin::unapproved(package, None)),
            }),
            Err(why) => Err(format!("the item's login was not checked: {why}")),
        };
        let now = match read {
            Ok(now) => now,
            Err(why) => {
                self.step(STEP_ORIGIN, json!({ "phase": phase, "error": why }))?;
                return self
                    .end(
                        crate::prestart::NOT_STARTED,
                        &format!("not started: the npm origin could not be read: {why}"),
                        false,
                        false,
                        json!({}),
                    )
                    .map(Some);
            }
        };
        if now.as_ref() == Ok(frozen) {
            self.step(STEP_ORIGIN, json!({ "phase": phase, "equivalent": true }))?;
            return Ok(None);
        }
        let why = match now {
            Ok(o) => format!("{package} now resolves from {}", o.registry),
            Err(why) => why,
        };
        self.step(
            STEP_ORIGIN,
            json!({ "phase": phase, "equivalent": false, "why": why }),
        )?;
        self.end(
            crate::driver::ORIGIN_CHANGED,
            &format!("origin changed since the click: {why}; nothing was run"),
            false,
            false,
            json!({}),
        )
        .map(Some)
    }

    async fn identity_prestart(&mut self) -> Result<Option<ItemRun>, Halt> {
        let Some(why) = self.identity_refusal().await? else {
            return Ok(None);
        };
        self.end(
            crate::prestart::NOT_STARTED,
            &format!("not started: {why}"),
            false,
            false,
            json!({ "identity": why }),
        )
        .map(Some)
    }

    /// `systemctl --user <args>` as the item's account; its output.
    async fn user_systemctl(&self, args: &[&str]) -> Result<Result<String, String>, Halt> {
        // No command after a Stop, as the ledger refuses the wrapper's.
        self.check_run()?;
        let login = match self.account_login()? {
            Ok(l) => l,
            Err(why) => return Ok(Err(format!("the item's login was not checked: {why}"))),
        };
        let mut argv: Vec<String> = ["sh", "-c", USER_SYSTEMCTL, "sh"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        argv.extend(args.iter().map(|s| (*s).to_owned()));
        match self
            .tx
            .run(
                &login,
                &argv,
                self.d.cmd.env,
                64 * 1024,
                self.d.cmd.call_timeout,
            )
            .await
        {
            Ok(o) if o.code == Some(0) => Ok(Ok(o.stdout)),
            Ok(o) => Ok(Err(format!(
                "systemctl --user {} exited {:?}",
                args.first().copied().unwrap_or_default(),
                o.code
            ))),
            Err(e) => Ok(Err(e.to_string())),
        }
    }

    /// Stops or starts the item's health unit: a system unit through the
    /// wrapper's `service` verb, a user-level one as the account.
    async fn unit_action(
        &mut self,
        what: &str,
        action: ServiceAction,
    ) -> Result<Result<(), String>, Halt> {
        self.unit_action_with(what, action, None).await
    }

    /// [`Desk::unit_action`], a system unit's carrying `vector` (review
    /// P328), or else the state the ledger establishes.
    async fn unit_action_with(
        &mut self,
        what: &str,
        action: ServiceAction,
        vector: Option<ud_root_proto::message::Vector>,
    ) -> Result<Result<(), String>, Halt> {
        if let Some(unit) = self.root_unit() {
            let r = self
                .desk_root_with(what, Verb::Service { action, unit }, None, None, vector)
                .await?;
            return Ok(r.and_then(|r| verb_ok(&r).map(|_| ())));
        }
        let Some(unit) = self.user_unit() else {
            return Ok(Err("the item has no health unit".into()));
        };
        let verb = match action {
            ServiceAction::Stop => "stop",
            ServiceAction::Start => "start",
            _ => return Ok(Err("not a stop or a start".into())),
        };
        // Outside the command ledger (the wrapper's `service` is in it as
        // `desk:<what>:<n>`): recorded in the step rows instead.
        let kind = if what.starts_with("restore") {
            STEP_RESTORE
        } else {
            STEP_BACKUP
        };
        let r = self.user_systemctl(&[verb, "--", &unit]).await?;
        self.step(
            kind,
            json!({ "user_unit": verb, "unit": unit, "ok": r.is_ok(), "error": r.as_ref().err() }),
        )?;
        Ok(r.map(|_| ()))
    }

    /// What the user-level health unit's manager says of it: its active
    /// and sub states.
    async fn user_unit_state(&self, unit: &str) -> Result<Result<(String, String), String>, Halt> {
        let out = match self
            .user_systemctl(&["show", "--property=ActiveState,SubState", "--", unit])
            .await?
        {
            Ok(o) => o,
            Err(why) => return Ok(Err(why)),
        };
        let get = |k: &str| {
            out.lines()
                .find_map(|l| l.strip_prefix(k).and_then(|r| r.strip_prefix('=')))
                .map(str::to_owned)
        };
        Ok(match (get("ActiveState"), get("SubState")) {
            (Some(a), Some(s)) => Ok((a, s)),
            _ => Err("its manager did not report its state".into()),
        })
    }

    /// Whether a process of the user-level health unit `unit` listens on
    /// TCP `port` (audit A-M6): the account's own sockets and their
    /// processes' control groups, read as the account through the item's
    /// checked login as step 7 reads them
    /// (`ud_adapters::checker::account_listener_facts`), judged by step 7's
    /// rule (`ud_core::checker::unit_listens`), and cut to what is left of
    /// the window ending at `end`. The account's own evidence, as the
    /// unit's state read through its user manager is. Review P271-C1: the
    /// shared reader asks the run's Stop check ([`Self::check_run`])
    /// before each of its commands, `ss` and every control-group read, so
    /// a Stop given while one is pending starts no other, and its `Halt`
    /// is this call's.
    async fn user_listens(
        &self,
        unit: &str,
        port: u16,
        end: DateTime<Utc>,
    ) -> Result<Result<bool, String>, Halt> {
        // No command after a Stop, as for the unit's state; and none
        // inside the read either (`admit`, below).
        self.check_run()?;
        let login = match self.account_login()? {
            Ok(l) => l,
            Err(why) => return Ok(Err(format!("the item's login was not checked: {why}"))),
        };
        self.listens_as(&login, unit, port, end).await
    }

    async fn tracked_user_listens(
        &self,
        account: &str,
        unit: &str,
        port: u16,
        end: DateTime<Utc>,
    ) -> Result<Result<bool, String>, Halt> {
        self.check_run()?;
        let login = match self.tracked_login(account).await? {
            Ok(l) => l,
            Err(why) => return Ok(Err(why)),
        };
        self.listens_as(&login, unit, port, end).await
    }

    async fn listens_as(
        &self,
        login: &HostSpec,
        unit: &str,
        port: u16,
        end: DateTime<Utc>,
    ) -> Result<Result<bool, String>, Halt> {
        let Some(left) = self.left(end) else {
            return Ok(Err(WINDOW_ENDED.into()));
        };
        let read = ud_adapters::checker::account_listener_facts(
            &self.tx,
            login,
            self.d.cmd.env,
            self.d.cmd.call_timeout.min(left),
            port,
            || {
                self.check_run().map_err(Gated::Halt)?;
                match self.tx.refusal(login) {
                    Ok(None) => Ok(()),
                    Ok(Some(why)) => Err(Gated::Unheld(why)),
                    Err(e) => Err(Gated::Halt(e.into())),
                }
            },
        );
        let read = match tokio::time::timeout(left, read).await {
            Ok(Ok(Some(l))) => Ok(ud_core::checker::unit_listens(&l, unit, port)),
            Ok(Ok(None)) => Err("the account's listening sockets could not be read".into()),
            Ok(Err(Gated::Halt(halt))) => return Err(halt),
            Ok(Err(Gated::Unheld(why))) => {
                Err(format!("{}: {why}", commands::NEXT_REQUEST_WITHHELD))
            }
            Err(_) => Err(WINDOW_ENDED.into()),
        };
        Ok(match self.tx.refusal(login)? {
            Some(why) => Err(format!(
                "the read through the account's login is not used: {why}"
            )),
            None => read,
        })
    }

    /// The account helper of this run, through the item's checked login.
    /// A request waits for the item's lock on the host at most the desk's
    /// per-call bound (**designer's call**, review P219-C2).
    fn xfer(&self, login: HostSpec) -> Xfer<'_> {
        Xfer {
            transport: &self.tx,
            login,
            env: self.d.cmd.env,
            run: self.run_id,
            item: ud_xfer::desk::key_dir(&self.plan.item.item_key).unwrap_or_default(),
            lock_wait: self.d.cmd.call_timeout.min(account_copy::LOCK_WAIT),
            timeout: account_copy::CALL_LIMIT,
        }
    }

    /// The installed account helper checked as the account against the
    /// desk's trusted release (PLAN Task 28 Part B2), then run once as the
    /// account with an empty request (review P223-C1), before anything is
    /// done on the host for a user-level item's backup (Part B2b).
    async fn desk_release(&mut self) -> Result<Result<(), String>, Halt> {
        let Some(helper) = self.d.account_helper else {
            return Ok(Err(NO_TRUSTED_HELPER.into()));
        };
        self.check_run()?;
        let login = match self.account_login()? {
            Ok(l) => l,
            Err(why) => return Ok(Err(format!("the item's login was not checked: {why}"))),
        };
        let x = self.xfer(login);
        if let Err(why) = x.check_release(helper).await {
            return Ok(Err(why));
        }
        // The verified program run once as the account, changing nothing
        // (review P223-C1): the hash, then the exec, then the unit's stop;
        // after a Stop, not even the probe is sent.
        self.check_run()?;
        if let Some(why) = self.account_refusal()? {
            return Ok(Err(format!("{}: {why}", commands::NEXT_REQUEST_WITHHELD)));
        }
        if let Err(why) = x.check_runs().await {
            return Ok(Err(why));
        }
        // A Stop during the awaited check admits nothing more (review
        // P219-C7): neither the unit's stop nor the backup's request, its
        // probe included, is sent.
        self.check_run()?;
        Ok(Ok(()))
    }

    /// A user-level item's backup, kept on the desk (PLAN Task 28 Part
    /// B2), once [`Self::desk_release`] has passed: the paths streamed into
    /// a fresh run directory of the desk's store, the manifest written
    /// last, and the covered set recorded (its `manifest_sha256` that
    /// manifest's); a failure keeps nothing.
    async fn npm_bin_links(
        &self,
        package: &str,
        prefix: &str,
    ) -> Result<Result<(Vec<String>, serde_json::Value, BTreeSet<String>), String>, Halt> {
        let Some(origin) = &self.plan.item.npm_origin else {
            return Ok(Err("the click froze no npm origin for the item".into()));
        };
        let login = match self.account_login()? {
            Ok(l) => l,
            Err(why) => return Ok(Err(format!("the item's login was not checked: {why}"))),
        };
        let installed = match self.npm_installed_bins(&login, package, prefix).await? {
            Ok(names) => names,
            Err(why) => return Ok(Err(why)),
        };
        let target = &self.plan.item.target_version;
        let url = match ud_core::npm_bins::version_document_url(&origin.registry, package, target) {
            Ok(url) => url,
            Err(why) => return Ok(Err(why)),
        };
        let candidate = match self
            .read_as(
                &login,
                &["sh", "-c", crate::driver::NPM_VERSION_DOCUMENT, "sh", &url],
                ud_core::npm_bins::MANIFEST_LIMIT,
            )
            .await?
        {
            Ok(text) => ud_core::npm_bins::candidate(package, target, &text),
            Err(_) => Err(format!(
                "the registry's document of {package}@{target} could not be read from {}{}",
                origin.registry,
                self.tx
                    .lost()
                    .map(|why| format!(": the read through the account's login is not used: {why}"))
                    .unwrap_or_default()
            )),
        };
        let candidate = match candidate {
            Ok(names) => names,
            Err(why) => return Ok(Err(why)),
        };
        let names = json!({ "installed": installed, "candidate": candidate });
        let backed: BTreeSet<String> = installed.into_iter().chain(candidate).collect();
        let links: Vec<String> = backed
            .iter()
            .map(|name| format!("{prefix}/bin/{name}"))
            .collect();
        Ok(Ok((links, names, backed)))
    }

    /// The bin names the installed manifest of `package` under `prefix`
    /// declares, read as the account ([`ud_core::npm_bins::installed`]).
    async fn npm_installed_bins(
        &self,
        login: &HostSpec,
        package: &str,
        prefix: &str,
    ) -> Result<Result<Vec<String>, String>, Halt> {
        let manifest = format!("{prefix}/lib/node_modules/{package}/package.json");
        Ok(
            match self
                .read_as(
                    login,
                    &["cat", "--", &manifest],
                    ud_core::npm_bins::MANIFEST_LIMIT,
                )
                .await?
            {
                Ok(text) => ud_core::npm_bins::installed(package, &text),
                Err(why) => Err(format!("{manifest} could not be read: {why}")),
            },
        )
    }

    /// DESIGN 15.2.10 safeguard 4 for an account npm item, after its
    /// install: every bin name the installed manifest declares must be one
    /// the backup holds a link of. A name outside it, or a manifest that
    /// cannot be read, is a failure: the item is changed beyond the backup,
    /// and is restored. `None` for any other item.
    async fn npm_bins_beyond_backup(&self) -> Result<Option<String>, Halt> {
        let (Some(backed), Update::Npm { package, prefix }) =
            (&self.npm_backed_bins, &self.plan.sections.update)
        else {
            return Ok(None);
        };
        if let Some(why) = self.identity_moved()? {
            return Ok(Some(format!(
                "the installed bin names were not read ({why}), so the change is not known to \
                 be within the backup"
            )));
        }
        let login = match self.account_login()? {
            Ok(l) => l,
            Err(why) => {
                return Ok(Some(format!(
                    "the installed bin names were not read (the item's login was not checked:                      {why}), so the change is not known to be within the backup"
                )));
            }
        };
        let names = match self.npm_installed_bins(&login, package, prefix).await? {
            Ok(names) => names,
            Err(why) => {
                return Ok(Some(format!(
                    "the installed bin names were not read ({why}), so the change is not known \
                     to be within the backup"
                )));
            }
        };
        let outside: Vec<String> = names
            .iter()
            .filter(|n| !backed.contains(*n))
            .map(|n| format!("{prefix}/bin/{n}"))
            .collect();
        self.step(
            STEP_BEYOND_BACKUP,
            json!({ "npm_bins": names, "outside": outside }),
        )?;
        Ok((!outside.is_empty()).then(|| {
            format!(
                "changed beyond the backup: the installed {package} declares the link {}, which \
                 the backup does not hold",
                outside.join(", ")
            )
        }))
    }

    async fn desk_backup(&mut self, paths: &[String]) -> Result<Result<(), String>, Halt> {
        self.check_run()?;
        let login = match self.account_login()? {
            Ok(l) => l,
            Err(why) => return Ok(Err(format!("the item's login was not checked: {why}"))),
        };
        let x = self.xfer(login);
        let (base, _) = self.store().user_backups()?;
        let key = &self.plan.item.item_key;
        let dir = match ud_xfer::desk::RunDir::create(base.as_fd(), key, self.run_id) {
            Ok(d) => d,
            Err(e) => return Ok(Err(format!("the desk could not keep the backup: {e}"))),
        };
        let created = self
            .now()
            .to_rfc3339_opts(chrono::SecondsFormat::Micros, true);
        let kept =
            account_copy::back_up(&x, &dir, paths, &self.plan.item.account, key, &created).await;
        let (m, sha) = match kept {
            Ok(k) => k,
            Err(why) => {
                let _ = dir.remove(base.as_fd(), key, self.run_id);
                return Ok(Err(format!("the user-level backup failed: {why}")));
            }
        };
        // Owner decision 49: the helper's `done` is the account's word; the
        // paths read as root now must be the copy the desk received, or the
        // backup is not good (before the unit is started again, so nothing
        // of the account's runs in the tree meanwhile).
        let confirmed = self.confirm_as_root(&m, STEP_BACKUP, "backup-read").await?;
        if let Err(why) = confirmed {
            let _ = dir.remove(base.as_fd(), key, self.run_id);
            return Ok(Err(format!(
                "the user-level backup was not confirmed as root: {why}"
            )));
        }
        self.backup_source = self.identity.get().map(|id| id.machine.clone());
        self.covered = Some(CoveredSet {
            manifest_sha256: sha,
            packages: BTreeMap::new(),
            architectures: BTreeMap::new(),
            paths: m
                .paths
                .iter()
                .map(|k| (k.path.clone(), k.covered()))
                .collect(),
            compose: None,
            pending: None,
        });
        self.record_covered()?;
        // The item's last 3 runs are kept; an older one is removed (a
        // failure to prune is noted, never the backup's).
        if let Err(e) = ud_xfer::desk::prune(base.as_fd(), key, self.run_id) {
            self.step(STEP_BACKUP, json!({ "prune_error": e.to_string() }))?;
        }
        Ok(Ok(()))
    }

    /// The desk's kept manifest of a user-level item's backup, checked
    /// before any part of a restore (review P348 finding 4): the manifest
    /// the run's covered set names, by its digest, keeping exactly the
    /// item's paths. `Ok(Err(why))`: nothing of it may be put back.
    fn desk_manifest(
        &self,
        covered: &CoveredSet,
    ) -> Result<Result<(ud_xfer::desk::RunDir, ud_xfer::desk::Manifest), String>, Halt> {
        let (base, _) = self.store().user_backups()?;
        let dir = match ud_xfer::desk::RunDir::open(
            base.as_fd(),
            &self.plan.item.item_key,
            self.run_id,
        ) {
            Ok(Some(d)) => d,
            Ok(None) => return Ok(Err("the run's backup is not on the desk".into())),
            Err(e) => return Ok(Err(e.to_string())),
        };
        let m = match dir.read_manifest() {
            Ok(Some((m, sha))) if sha == covered.manifest_sha256 => m,
            Ok(_) => {
                return Ok(Err(
                    "the desk's manifest is not the run's covered set".into()
                ));
            }
            Err(e) => return Ok(Err(e.to_string())),
        };
        let kept: BTreeSet<&str> = m.paths.iter().map(|k| k.path.as_str()).collect();
        let named: BTreeSet<&str> = self.item_paths.iter().map(String::as_str).collect();
        if kept != named {
            return Ok(Err(format!(
                "the backup keeps {}, not the item's paths {}, so nothing of it is put back: a \
                 backup of a whole bin directory, from before the desk kept only an npm \
                 package's own links, is not restored",
                kept.into_iter().collect::<Vec<_>>().join(", "),
                named.into_iter().collect::<Vec<_>>().join(", ")
            )));
        }
        Ok(Ok((dir, m)))
    }

    /// A user-level item's restore from the desk's backup (PLAN Task 28
    /// Part B2): the manifest [`Desk::desk_manifest`] checked, then each
    /// path by one rename as the account. The paths it changed;
    /// `Ok(Err(why))`: not restored.
    async fn desk_restore(
        &mut self,
        dir: &ud_xfer::desk::RunDir,
        m: &ud_xfer::desk::Manifest,
    ) -> Result<Result<Vec<String>, String>, Halt> {
        let login = match self.account_login()? {
            Ok(l) => l,
            Err(why) => return Ok(Err(format!("the item's login was not checked: {why}"))),
        };
        let tries = self.d.cmd.settle_polls.saturating_add(1);
        let x = self.xfer(login.clone());
        let mut gate = || self.transfer_gate(&login);
        let done = match account_copy::restore(&x, dir, m, tries, &mut gate).await {
            Ok(done) => done,
            Err(Gated::Halt(halt)) => return Err(halt),
            Err(Gated::Unheld(why)) => Err(format!("{}: {why}", commands::NEXT_REQUEST_WITHHELD)),
        };
        if let Ok(changed) = &done {
            self.step(
                STEP_RESTORE,
                json!({ "kept_on_desk": true, "changed": changed }),
            )?;
            // Owner decision 49: the helper's `restored` is the account's
            // word; only a root read matching the desk's copy concludes it,
            // before the unit is started again.
            if let Err(why) = self
                .confirm_as_root(m, STEP_RESTORE, "restore-read")
                .await?
            {
                return Ok(Err(format!("the restore was not confirmed as root: {why}")));
            }
        }
        Ok(done)
    }

    /// Removes what a user-level restore set aside on the host, the run's
    /// gate asked before each request (review P219-C7).
    async fn desk_discard(&self) -> Result<Result<(), String>, Halt> {
        self.check_run()?;
        let login = match self.account_login()? {
            Ok(l) => l,
            Err(why) => return Ok(Err(format!("the item's login was not checked: {why}"))),
        };
        let (base, _) = self.store().user_backups()?;
        let dir = match ud_xfer::desk::RunDir::open(
            base.as_fd(),
            &self.plan.item.item_key,
            self.run_id,
        ) {
            Ok(Some(d)) => d,
            Ok(None) => return Ok(Err("the run's backup is not on the desk".into())),
            Err(e) => return Ok(Err(e.to_string())),
        };
        let mut gate = || self.transfer_gate(&login);
        match account_copy::discard(&self.xfer(login.clone()), &dir, &mut gate).await {
            Ok(done) => Ok(done),
            Err(Gated::Halt(halt)) => Err(halt),
            Err(Gated::Unheld(why)) => {
                Ok(Err(format!("{}: {why}", commands::NEXT_REQUEST_WITHHELD)))
            }
        }
    }

    /// What a transfer asks before each request that changes the host:
    /// the run's Stop check, then the identity the run holds for `login`.
    fn transfer_gate(&self, login: &HostSpec) -> Result<(), Gated> {
        self.check_run().map_err(Gated::Halt)?;
        match self.tx.refusal(login) {
            Ok(None) => Ok(()),
            Ok(Some(why)) => Err(Gated::Unheld(why)),
            Err(e) => Err(Gated::Halt(e.into())),
        }
    }

    /// Step 6: the restore and its confirmation. `Ok(Err(why))`: not
    /// restored.
    async fn restore(&mut self) -> Result<Result<Vec<String>, String>, Halt> {
        self.check_run()?;
        self.extend(DESK_STEP_MINUTES)?;
        self.step(STEP_RESTORE, json!({ "phase": "begun" }))?;
        let mut notes = Vec::new();
        if matches!(self.plan.account, ItemAccount::User(_)) {
            if let Some(why) = self.provenance_refusal()? {
                return Ok(Err(format!("nothing was restored: {why}")));
            }
            if let Some(why) = self.identity_refusal().await? {
                return Ok(Err(format!("nothing was restored: {why}")));
            }
        }
        if let Err(why) = self.reconcile().await? {
            return Ok(Err(why));
        }
        // Review P330-2: no restore, the run's own or a recovery's, runs
        // over a unit action of the run whose end is not established (its
        // request stopped, timed out, or died after submitting): each such
        // unit's manager job must be gone first, nothing sent before.
        if let Err(why) = self.quiescent().await? {
            return Ok(Err(format!("nothing was restored: {why}")));
        }
        let Some(covered) = self.covered.clone() else {
            return Ok(Err("the run has no backup to restore".into()));
        };
        if let Some(why) = self.archives_refusal() {
            return Ok(Err(format!(
                "nothing was restored and no service was stopped: {why}"
            )));
        }
        let unit = self.has_unit();
        let on_desk = matches!(self.plan.account, ItemAccount::User(_));
        let kept = if on_desk {
            match self.desk_manifest(&covered)? {
                Ok(k) => Some(k),
                Err(why) => {
                    return Ok(Err(format!(
                        "nothing was restored and no service was stopped: {why}"
                    )));
                }
            }
        } else {
            None
        };
        // Review P328 (DESIGN 15.2.8): an apt item's restore starts from the
        // state the ledger establishes (or, after a partly completed package
        // operation, an exact selection read now), and every step of it
        // carries the state it expects: the unit's stop and the package
        // restore that start state, the path restore and the unit's start the
        // backed-up one. No state, no restore: nothing unguarded is sent.
        let apt = !covered.packages.is_empty() && matches!(self.plan.account, ItemAccount::Root(_));
        let start = if apt {
            match self.restore_start().await? {
                Ok(s) => Some(s),
                Err(why) => return Ok(Err(format!("nothing was restored: {why}"))),
            }
        } else {
            None
        };
        let start_vector = match start.as_ref() {
            Some((m, _)) => Some(self.with_excluded(vector_of(m, &covered))?),
            None => None,
        };
        let backup_vector = if apt {
            Some(self.with_excluded(vector_of(&covered.packages, &covered))?)
        } else {
            None
        };
        if unit
            && let Err(why) = self
                .unit_action_with("restore-stop", ServiceAction::Stop, start_vector.clone())
                .await?
        {
            if let Some(m) = &self.mismatch {
                return Ok(Err(format!("nothing was restored: {m}")));
            }
            notes.push(format!("the health unit was not stopped: {why}"));
        }
        let key = self.plan.item.item_key.clone();
        let mut failed: Option<String> = None;
        // **Designer's call**: packages first, then paths, so the paths
        // (the card's own backup paths among them) end as they were backed
        // up whatever a package's configuration step wrote. Review P326-C2:
        // a package restore with nothing left to do (a Restore from the row
        // restored them already) is not sent.
        let mut packages_failed = false;
        if let Some((_, effects)) = start.as_ref().filter(|(_, e)| !e.is_empty()) {
            let r = self
                .desk_root_with(
                    "restore",
                    Verb::RestoreApt {
                        key: key.clone(),
                        manifest: covered.manifest_sha256.clone(),
                    },
                    None,
                    Some(effects.clone()),
                    start_vector.clone(),
                )
                .await?;
            if let Err(why) = r.and_then(|r| verb_ok(&r).map(|_| ())) {
                failed = Some(format!("the packages were not restored: {why}"));
                packages_failed = true;
            }
        } else if apt {
            // Review P329-8: nothing left to restore is still checked: the
            // package restore with no change, which the wrapper performs as
            // a read-only check of the whole backed-up state under dpkg's
            // frontend lock, before anything confirms the recovery.
            let r = self
                .desk_root_with(
                    "restore-check",
                    Verb::RestoreApt {
                        key: key.clone(),
                        manifest: covered.manifest_sha256.clone(),
                    },
                    None,
                    Some(Vec::new()),
                    backup_vector.clone(),
                )
                .await?;
            if let Err(why) = r.and_then(|r| verb_ok(&r).map(|_| ())) {
                failed = Some(format!(
                    "the backed-up state was not confirmed under dpkg's lock: {why}"
                ));
                packages_failed = true;
            }
        }
        let mut paths_restored = false;
        if failed.is_none()
            && let Some((dir, m)) = &kept
        {
            match self.desk_restore(dir, m).await? {
                Ok(_) => paths_restored = true,
                Err(why) => failed = Some(format!("the paths were not restored: {why}")),
            }
        } else if failed.is_none() && !covered.paths.is_empty() {
            let r = self
                .desk_root_with(
                    "restore",
                    Verb::RestorePath {
                        key: key.clone(),
                        manifest: covered.manifest_sha256.clone(),
                    },
                    None,
                    None,
                    backup_vector.clone(),
                )
                .await?;
            match r.and_then(|r| verb_ok(&r).map(|_| ())) {
                Ok(()) => paths_restored = true,
                Err(why) => failed = Some(format!("the paths were not restored: {why}")),
            }
        }
        // A container item (PLAN Task 28 Part B2c): its files first, then
        // the kept images under their references and its services up on
        // them (14.4 *As built (Part D2b)*: `restore compose` checks the
        // restored files and configuration against the backup first).
        if failed.is_none() && covered.compose.is_some() {
            let r = self
                .desk_root(
                    "restore",
                    Verb::RestoreCompose {
                        key: key.clone(),
                        manifest: covered.manifest_sha256.clone(),
                    },
                    None,
                )
                .await?;
            if let Err(why) = r.and_then(|r| verb_ok(&r).map(|_| ())) {
                failed = Some(format!("the containers were not restored: {why}"));
            }
        }
        // Review P328: a mismatch sends nothing further, not even the
        // unit's start; nor does a package restore that failed, which
        // leaves no established state to start the unit from.
        if let Some(m) = &self.mismatch {
            return Ok(Err(match failed {
                Some(why) => format!("{why}; {m}"),
                None => m.clone(),
            }));
        }
        // The unit is started again whatever else happened (best effort
        // when the restore failed).
        if unit && apt && packages_failed {
            notes.push(
                "the health unit was not started: the packages are not in a state the desk \
                 has established"
                    .into(),
            );
        } else if unit
            && let Err(why) = self
                .unit_action_with("restore-start", ServiceAction::Start, backup_vector.clone())
                .await?
        {
            if let Some(m) = &self.mismatch {
                return Ok(Err(match failed {
                    Some(f) => format!("{f}; {m}"),
                    None => m.clone(),
                }));
            }
            let restart = format!("the health unit did not start after the restore: {why}");
            failed = Some(match failed {
                Some(f) => format!("{f}; {restart}"),
                None => restart,
            });
        }
        if let Some(why) = failed {
            return Ok(Err(why));
        }
        let before = self.plan.item.installed.version.clone();
        let f = match self.plan.item.system.clone() {
            Some(sys) => self.system_restored(&sys, &covered).await?,
            None => self.verify(Expect::Restored(&before)).await?,
        };
        let skipped = self.restore_skipped_command.take();
        if !f.is_empty() {
            return Ok(Err(format!(
                "the restore was not confirmed: {}",
                f.iter()
                    .chain(&skipped)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("; ")
            )));
        }
        notes.extend(skipped);
        notes.extend(self.store().coverage_note(self.run_id)?);
        if paths_restored && on_desk {
            let note = match self.desk_discard().await? {
                Ok(()) => json!({ "discarded": true }),
                Err(why) => {
                    notes.push(format!("Cleanup was not confirmed: {why}"));
                    json!({ "discarded": false, "error": why })
                }
            };
            self.step(STEP_DISCARD, note)?;
        } else if paths_restored {
            let r = self
                .desk_root(
                    "discard",
                    Verb::DiscardReplaced {
                        key,
                        manifest: covered.manifest_sha256.clone(),
                    },
                    None,
                )
                .await?;
            let note = match r.and_then(|r| verb_ok(&r).map(|_| ())) {
                Ok(()) => json!({ "discarded": true }),
                Err(why) => {
                    notes.push(format!("Cleanup was not confirmed: {why}"));
                    json!({ "discarded": false, "error": why })
                }
            };
            self.step(STEP_DISCARD, note)?;
        }
        self.step(
            STEP_RESTORE,
            json!({ "phase": "ended", "confirmed": true, "notes": notes }),
        )?;
        Ok(Ok(notes))
    }

    /// The driver's step: its calls are admitted until `until`. The desk,
    /// not the driver, ends it (review P205-C4), and the desk, not the
    /// driver's future, answers its calls (review P207-C1).
    ///
    /// The driver gets a [`RunTools`] that only hands each call to the
    /// desk; the desk answers them in its own future ([`Desk::serve`]),
    /// polled in the same `select!` as the driver's future and a watcher of
    /// the step's window, the owner's Stop and the run's state. So a call's
    /// admission, launch and follower never live in the driver's future:
    /// a driver that drops the call's future (a `select!` that went another
    /// way), or keeps it and never polls it again, neither cancels nor
    /// stalls the command, which Part A's follower takes to its end within
    /// its own bound (the step's end as its deadline, review P205-C2; the
    /// Stop as the run stores it).
    ///
    /// The `select!` is biased: the watcher, the desk's answering and its
    /// idle check, then the driver (review P209-C1). That gives the desk's
    /// branches priority over the driver within this `select!`, not a
    /// budget of their own (review P211's note): Tokio's cooperative
    /// budget is shared by everything the task polls, and a multi-threaded
    /// runtime may run the task again from its LIFO slot with what is left
    /// of it. What the order guarantees is that at every poll of the task
    /// the desk's branches are polled before the driver, so the driver
    /// cannot repeatedly spend a replenished budget before they see it
    /// (a stream of ready messages, each a Tokio operation, delays them by
    /// at most one poll). Polling a branch whose operation is still pending
    /// (a follower waiting for its next status) does not advance it; it
    /// advances when that operation is ready. The one thing this cannot
    /// survive is a driver whose poll never returns (a synchronous busy
    /// loop, a blocking call, or calls that are refused at once made one
    /// after another without an await that can be pending): [`UpdateDriver`]
    /// requires that each poll return promptly.
    ///
    /// Once the watcher ends the step, the handle refuses every further
    /// call itself, without handing it over (review P211-C1), so those
    /// refusals neither keep the desk answering nor hold the step open.
    /// The driver is dropped once the desk has answered every call it took
    /// and the bounded delivery grace is over ([`idle`]).
    /// On every exit of the driver (its report, its error, or the drop),
    /// the desk refuses what it is handed after it, waits until every call
    /// it took is answered, then makes any command of the run still
    /// *running* in the ledger uncertain (none should be: a store failure
    /// mid-call can leave one), all before the step's record ends and
    /// before anything else (a verification, a fix, the restore) runs.
    async fn driver_step<D: UpdateDriver + ?Sized>(
        &mut self,
        driver: &mut D,
        kind: &str,
        failure: Option<&Failure>,
        until: DateTime<Utc>,
    ) -> Result<(DriverReport, Vec<ToolCall>, Omitted), Halt> {
        let plan = self.plan;
        let compose_config = self
            .covered
            .as_ref()
            .and_then(|c| c.compose.as_ref())
            .map(|c| c.config_sha256.clone());
        let installed_shown = self
            .store()
            .installed_shown(plan.item.installed.observation)?;
        let brief = Brief {
            item: plan.item,
            sections: plan.sections,
            account: plan.account,
            compose_config: compose_config.as_deref(),
            installed_shown,
        };
        self.step(
            kind,
            json!({
                "phase": "begun",
                "until": until,
                "attempt": failure.map(|f| f.attempt),
                "desk_driver": !driver.fixes(),
            }),
        )?;
        self.calls.clear();
        self.kept_other = 0;
        self.not_kept = 0;
        self.open_until = Some(until);
        let ctl = Arc::new(StepControl::default());
        self.ctl = ctl.clone();
        let (d, run_id) = (self.d, self.run_id);
        let (handle, mut requests) = mpsc::channel(CALL_QUEUE);
        let mut tools = RunTools {
            desk: handle,
            ctl: ctl.clone(),
            item: plan.item,
            open_until: Some(until),
            covered: self.covered.clone(),
        };
        let (returned, ended_by, failed) = {
            let server = self.serve(&mut requests);
            tokio::pin!(server);
            // The desk's answering, should it end while the driver runs
            // (it cannot while the handle lives).
            let mut served: Option<Option<StoreError>> = None;
            let (returned, ended_by) = {
                let mut fut = match failure {
                    None => driver.update(&mut tools, &brief),
                    Some(f) => driver.fix(&mut tools, &brief, f),
                };
                // The driver's future, noting at each poll how many answers
                // the desk had handed back by then (the grace, [`idle`]).
                let driven = std::future::poll_fn(|cx| {
                    ctl.driver_saw
                        .store(ctl.answered.load(Ordering::SeqCst), Ordering::SeqCst);
                    std::future::Future::poll(fut.as_mut(), cx)
                });
                tokio::pin!(driven);
                let watch = watch_step(d, run_id, until);
                tokio::pin!(watch);
                let quiet = idle(d.cmd.poll, &ctl);
                tokio::pin!(quiet);
                let returned = loop {
                    // One `select!`, so the desk's answering is polled
                    // whichever branch is waited on; the desk's branches
                    // first and the driver's future last (review P209-C1),
                    // so the driver is never polled ahead of them.
                    let ended = ctl.ended().is_some();
                    tokio::select! {
                        biased;
                        why = &mut watch, if !ended => ctl.end(why),
                        out = &mut server, if served.is_none() => served = Some(out),
                        () = &mut quiet => break None,
                        r = &mut driven => break Some(r),
                    }
                };
                // What ended the step, if the desk did (the driver may
                // still have returned on its own after that).
                let ended_by = ctl.ended();
                if ended_by.is_none() {
                    ctl.end(STEP_RETURNED.into());
                }
                (returned, ended_by)
                // The driver's future is dropped here.
            };
            drop(tools);
            // Every call handed over is answered, and the desk's answering
            // ends, before anything else runs.
            let failed = match served {
                Some(out) => out,
                None => server.await,
            };
            (returned, ended_by, failed)
        };
        self.open_until = None;
        self.ctl = Arc::new(StepControl::default());
        let now = self.now();
        for c in self.store().run_commands(self.run_id)? {
            if c.state == ud_store::CMD_RUNNING {
                self.store().command_uncertain(
                    &c.command_id,
                    "the driver's step ended while this command was not established as finished",
                    now,
                )?;
            }
        }
        if let Some(e) = failed {
            return Err(Halt::Store(e));
        }
        let report = match returned {
            Some(r) => r?,
            // The driver did not report: the desk ended its step.
            None => DriverReport::default(),
        };
        // Pi's claim, kept as text only, redacted and bounded.
        let report = DriverReport {
            outcome: self.shown(&report.outcome, 64),
            summary: self.shown(&report.summary, RECORD_TEXT_LIMIT),
        };
        let calls = std::mem::take(&mut self.calls);
        // What the record does not keep, counted (reviews P209-C2, P211).
        let omitted = Omitted {
            calls_not_kept: self.not_kept,
            refused_unsent: ctl.unsent(),
        };
        self.step(
            kind,
            json!({
                "phase": "ended",
                // PLAN Task 33 Batch 1: the desk's own driver's report is
                // the desk's, not a model's claim.
                "desk_driver": !driver.fixes(),
                "report": report,
                "calls": calls,
                "calls_not_kept": omitted.calls_not_kept,
                "refused_unsent": omitted.refused_unsent,
                "ended_by": ended_by,
            }),
        )?;
        Ok((report, calls, omitted))
    }

    /// The owner's Restore (PLAN Task 33 Batch 2; DESIGN 15.2.5, 15.2.8
    /// step 7): the run the store reopened for recovery `self.recovery`
    /// restores the backup it recorded and confirms the version before the
    /// run and the health checks, as step 6 does. Restored and confirmed:
    /// *failed, restored*, the lock released. Not: *failed, not restored*,
    /// the lock quarantined again. Stop and uncertainty as in any run.
    /// The packages of a Restore from the row (review P325-C1 and C2),
    /// before anything else: `restore apt` signed with
    /// [`Desk::expected_restore`]. `Err(why)`: refused, nothing changed.
    /// Once the wrapper may have changed anything, the recovery is an
    /// unresolved host as any other, and a failure is the restore's.
    /// `Err(Err(why))`: refused, nothing changed; `Err(Ok(why))`: failed
    /// after it may have changed something.
    #[allow(clippy::type_complexity)]
    async fn row_packages(&mut self) -> Result<Result<(), Result<String, String>>, Halt> {
        let Some(covered) = self.covered.clone() else {
            return Ok(Err(Err("the run recorded no backup".into())));
        };
        if covered.packages.is_empty() {
            return Ok(Err(Err(
                "Restore from the row restores a package backup, and this run has none".into(),
            )));
        }
        let (expected, baseline) = match self.expected_restore()? {
            Ok(e) => e,
            Err(why) => return Ok(Err(Err(why))),
        };
        let verb = Verb::RestoreApt {
            key: self.plan.item.item_key.clone(),
            manifest: covered.manifest_sha256.clone(),
        };
        let r = self
            .desk_root_with(
                "restore-row",
                verb,
                None,
                Some(expected),
                Some(ud_root_proto::message::Vector::covered(baseline)),
            )
            .await?;
        let unchanged = r.as_ref().ok().is_some_and(|r| {
            r.outcome
                .as_deref()
                .is_some_and(|o| !o.changed && o.refused.is_some())
        });
        match r.and_then(|r| verb_ok(&r).map(|_| ())) {
            Ok(()) => {
                self.touched = true;
                // Review P326-C2: the packages are restored once; the
                // restore that follows does the rest, starting from the
                // backed-up state the ledger now establishes.
                Ok(Ok(()))
            }
            Err(why) if unchanged => Ok(Err(Err(format!(
                "the host is not as the run's update left it ({why})"
            )))),
            // It may have changed something: never restored again unsigned;
            // the host is unresolved, for the owner.
            Err(why) => {
                self.touched = true;
                Ok(Err(Ok(why)))
            }
        }
    }

    /// Review P328 (DESIGN 15.2.8 *On a mismatch*): after a mismatch, why a
    /// verb that is not a bounded read is not sent.
    fn mismatch_gate(&self, verb: &Verb) -> Option<String> {
        let why = self.mismatch.as_ref()?;
        (!read_only(verb)).then(|| {
            format!(
                "not sent: {why}; after a mismatch the desk sends no further change, only reads"
            )
        })
    }

    /// Review P328: the comparison vector an apt-workflow mutation carries,
    /// the state the desk's ledger has established ([`Desk::expectation`]);
    /// `Ok(None)` for any other verb or item. `Err(why)` when the state is
    /// not established: nothing is sent.
    fn guard_vector(
        &self,
        verb: &Verb,
    ) -> Result<Result<Option<ud_root_proto::message::Vector>, String>, Halt> {
        if !ud_root_proto::message::vector_verb(verb.name(), &verb.args()) {
            return Ok(Ok(None));
        }
        Ok(match self.expectation()? {
            Expectation::NotApt => Ok(None),
            Expectation::Known(m) => match &self.covered {
                Some(c) => Ok(Some(self.with_excluded(vector_of(&m, c))?)),
                None => Ok(None),
            },
            Expectation::Partial { why, .. } | Expectation::Unknown(why) => Err(format!(
                "not sent: the host's packages are not in a state the desk has established \
                 ({why}), so no change is made"
            )),
        })
    }

    fn with_excluded(
        &self,
        mut v: ud_root_proto::message::Vector,
    ) -> Result<ud_root_proto::message::Vector, Halt> {
        if let Some(sys) = &self.plan.item.system {
            let excluded = |p: &str| sys.selection.excluded.iter().any(|(x, _)| x == p);
            v.excluded = sys
                .selection
                .excluded
                .iter()
                .map(|(p, version)| ud_root_proto::message::Expected {
                    package: p.clone(),
                    version: Some(version.clone()),
                    architecture: None,
                })
                .collect();
            let tracked: Vec<ud_root_proto::message::Expected> = self
                .system_guard()?
                .into_iter()
                .filter(|(p, _)| !v.covered.iter().any(|e| e.package == *p) && !excluded(p))
                .map(|(package, version)| ud_root_proto::message::Expected {
                    package,
                    version,
                    architecture: None,
                })
                .collect();
            v.tracked = tracked;
        }
        Ok(v)
    }

    /// Review P328: a wrapper refusal that is a mismatch: `host_changed`,
    /// or, on a unit or path step the wrapper guards (`guarded`), the
    /// frontend lock held by another process.
    fn note_mismatch(&mut self, call: &str, guarded: bool, r: &RootResult) {
        let Some(f) = r.outcome.as_deref().and_then(|o| o.refused.as_ref()) else {
            return;
        };
        let mismatch = matches!(
            f.code,
            ud_root_proto::Refusal::HostChanged
                | ud_root_proto::Refusal::LockNotHeld
                | ud_root_proto::Refusal::ServiceJobUnsettled
                | ud_root_proto::Refusal::AcceptanceUnknown
        ) || (guarded && f.code == ud_root_proto::Refusal::AptLocked);
        if mismatch && self.mismatch.is_none() {
            let package = r
                .outcome
                .as_deref()
                .and_then(|o| o.package.as_deref())
                .map(|p| format!(" ({p})"))
                .unwrap_or_default();
            self.mismatch = Some(match &f.detail {
                Some(path) if f.code == ud_root_proto::Refusal::HostChanged => format!(
                    "the host's state could not be confirmed at {call}: {}, {path} could not be \
                     read",
                    f.code.as_str()
                ),
                _ => format!(
                    "the host is not in the state the desk expects at {call}: {}{package}; \
                     another package manager may have changed it",
                    f.code.as_str()
                ),
            });
        }
    }

    /// Review P328 (DESIGN 15.2.8 *The next Restore's admissible states*):
    /// the state of the run's covered packages the ledger establishes. It
    /// starts at the backed-up state; each package operation that ran
    /// moves it: one that succeeded, to its target (an upgrade's or an
    /// install's candidates, a restore's backed-up state); one that changed
    /// the host without succeeding, to *partial* (the state it started from,
    /// its signed vector where it carried one, or its target); one not
    /// known to have ended, to *unknown*. One refused, or never started,
    /// with nothing changed leaves it as it was.
    fn expectation(&self) -> Result<Expectation, Halt> {
        let Some(covered) = self.covered.as_ref().filter(|c| !c.packages.is_empty()) else {
            return Ok(Expectation::NotApt);
        };
        if !matches!(self.plan.account, ItemAccount::Root(_)) {
            return Ok(Expectation::NotApt);
        }
        let backup = covered.packages.clone();
        // Review P330-1: terminal mismatch evidence, of any verb (a guarded
        // unit or path step's `host_changed` or `lock_not_held` included),
        // or a baseline the desk found different, leaves no admissible
        // state, whatever the versions read later: the store's one answer.
        if let Some(why) = self.store().run_terminal_evidence(self.run_id)? {
            return Ok(Expectation::Unknown(why));
        }
        let mut e = Expectation::Known(backup.clone());
        for c in self.store().run_commands(self.run_id)? {
            if c.kind != ud_store::CommandKind::Root {
                continue;
            }
            // Review P330 (the sweep): a request or result that cannot be
            // read is unavailable evidence, never taken as absent.
            let Ok(req) = serde_json::from_str::<serde_json::Value>(&c.request_json) else {
                return Ok(Expectation::Unknown(format!(
                    "{}'s request cannot be read",
                    c.tool_call_id
                )));
            };
            if c.result_json
                .as_deref()
                .is_some_and(|r| serde_json::from_str::<serde_json::Value>(r).is_err())
            {
                return Ok(Expectation::Unknown(format!(
                    "{}'s result cannot be read",
                    c.tool_call_id
                )));
            }
            let verb = req["verb"].as_str().unwrap_or_default();
            // Review P329-7: a unit action whose job the wrapper could not
            // see end leaves the host unsettled: nothing is admissible.
            let unsettled = c
                .result_json
                .as_deref()
                .map(serde_json::from_str::<CommandResult>)
                .is_some_and(|r| match r {
                    Ok(CommandResult::Root(r)) => r
                        .outcome
                        .as_deref()
                        .and_then(|o| o.refused.as_ref())
                        .is_some_and(|f| f.code == ud_root_proto::Refusal::ServiceJobUnsettled),
                    _ => false,
                });
            if unsettled {
                e = Expectation::Unknown(format!(
                    "{}'s unit job did not reach an end the wrapper could confirm",
                    c.tool_call_id
                ));
                continue;
            }
            let restore = verb == "restore" && req["args"][0] == "apt";
            let installs = matches!(verb, "apt-upgrade" | "apt-install" | "apt-upgrade-system");
            if !restore && !installs && verb != "apt-repair" {
                continue;
            }
            let r = match c
                .result_json
                .as_deref()
                .map(serde_json::from_str::<CommandResult>)
            {
                Some(Ok(CommandResult::Root(r))) if c.state == "finished" => r,
                _ => {
                    e = Expectation::Unknown(format!(
                        "{} may still be running, or how it ended is unknown",
                        c.tool_call_id
                    ));
                    continue;
                }
            };
            // Review P329 (the advisor's sweep): an outside change the
            // wrapper detected (`host_changed`, `lock_not_held`) leaves no
            // admissible state: the next Restore is refused, Accept only.
            let detected = r
                .outcome
                .as_deref()
                .and_then(|o| o.refused.as_ref())
                .is_some_and(|f| {
                    matches!(
                        f.code,
                        ud_root_proto::Refusal::HostChanged | ud_root_proto::Refusal::LockNotHeld
                    )
                });
            if detected {
                e = Expectation::Unknown(format!(
                    "{} found the host changed by another package manager",
                    c.tool_call_id
                ));
                continue;
            }
            let started = r.state == "ended" || r.state == "stopped_after_start";
            let unchanged = !started
                || r.outcome
                    .as_deref()
                    .is_some_and(|o| !o.changed && o.refused.is_some());
            if unchanged {
                continue;
            }
            let signed: Option<BTreeMap<String, Option<String>>> =
                req["vector"]["covered"].as_array().map(|a| {
                    a.iter()
                        .filter_map(|x| {
                            Some((
                                x["package"].as_str()?.to_owned(),
                                x["version"].as_str().map(str::to_owned),
                            ))
                        })
                        .collect()
                });
            let before = match (signed, &e) {
                (Some(m), _) => m,
                (None, Expectation::Known(m)) => m.clone(),
                (None, _) => {
                    e = Expectation::Unknown(format!(
                        "{} changed the host from a state the desk had not established",
                        c.tool_call_id
                    ));
                    continue;
                }
            };
            let target = if restore {
                backup.clone()
            } else if installs {
                let effects = r
                    .outcome
                    .as_deref()
                    .and_then(|o| o.effect_set.clone())
                    .or_else(|| serde_json::from_value(req["effect_set"].clone()).ok())
                    .unwrap_or_default();
                let mut t = before.clone();
                for x in effects {
                    if let Some(v) = t.get_mut(&x.package) {
                        *v = x.candidate;
                    }
                }
                t
            } else {
                e = Expectation::Unknown(format!("{} (a repair) changed the host", c.tool_call_id));
                continue;
            };
            e = match verb_ok(&r) {
                Ok(_) => Expectation::Known(target),
                Err(why) => Expectation::Partial {
                    before,
                    after: target,
                    why: format!(
                        "{} changed the host and did not finish: {why}",
                        c.tool_call_id
                    ),
                },
            };
        }
        Ok(e)
    }

    /// Review P329-9: dpkg's record of `names`, read as root in requests of
    /// at most [`ud_root_proto::verb::MAX_LIST`] names: each package's
    /// version and status (`None`, not in dpkg's database). `Err`: the read
    /// was not available.
    #[allow(clippy::type_complexity)]
    async fn read_dpkg(
        &mut self,
        what: &str,
        names: &[String],
    ) -> Result<Result<BTreeMap<String, Option<(Option<String>, String)>>, String>, Halt> {
        self.read_dpkg_until(what, names, None).await
    }

    async fn read_dpkg_until(
        &mut self,
        what: &str,
        names: &[String],
        until: Option<DateTime<Utc>>,
    ) -> Result<Result<BTreeMap<String, Option<(Option<String>, String)>>, String>, Halt> {
        Ok(
            match self.read_dpkg_partial(what, names, until, false).await? {
                (read, None) => Ok(read),
                (_, Some(why)) => Err(why),
            },
        )
    }

    /// Review P330-6: [`Self::read_dpkg`], keeping what the chunks read
    /// before one failed: the packages observed, and why the rest is not
    /// (`None` when all were read). A caller that compares can then let an
    /// observed difference win over a later unavailable chunk.
    async fn read_dpkg_partial(
        &mut self,
        what: &str,
        names: &[String],
        until: Option<DateTime<Utc>>,
        noting: bool,
    ) -> Result<
        (
            BTreeMap<String, Option<(Option<String>, String)>>,
            Option<String>,
        ),
        Halt,
    > {
        let mut read = BTreeMap::new();
        for chunk in names.chunks(ud_root_proto::verb::MAX_LIST) {
            if until.is_some_and(|u| self.now() >= u) {
                return Ok((read, Some(WINDOW_ENDED.into())));
            }
            let r = self
                .desk_root(what, Verb::DebInstalled(chunk.to_vec()), until)
                .await?;
            let o = match r.and_then(|r| verb_ok(&r).cloned()) {
                Ok(o) => o,
                Err(why) => return Ok((read, Some(why))),
            };
            if !names_exactly(o.installed.as_deref(), chunk) {
                return Ok((read, Some(OTHER_PACKAGES.into())));
            }
            for p in chunk {
                let Some(x) = o
                    .installed
                    .as_deref()
                    .and_then(|v| v.iter().find(|x| x.package == *p))
                else {
                    return Ok((read, Some(format!("the wrapper's read does not name {p}"))));
                };
                read.insert(
                    p.clone(),
                    x.status.clone().map(|st| (x.version.clone(), st)),
                );
            }
            if noting {
                self.note_removed(&read)?;
            }
        }
        Ok((read, None))
    }

    /// Review P328, P329-9: every covered package's settled state, one
    /// classification with the wrapper's
    /// ([`ud_root_proto::message::settled_status`]): installed at its
    /// version, or not on disk; anything else, a half-configured package
    /// among them, is `Err`, as is a read that was not available.
    async fn read_covered(
        &mut self,
        what: &str,
    ) -> Result<Result<BTreeMap<String, Option<String>>, String>, Halt> {
        self.read_covered_until(what, None).await
    }

    async fn read_covered_until(
        &mut self,
        what: &str,
        until: Option<DateTime<Utc>>,
    ) -> Result<Result<BTreeMap<String, Option<String>>, String>, Halt> {
        let Some(covered) = self.covered.clone() else {
            return Ok(Err("the run recorded no backup".into()));
        };
        let names: Vec<String> = covered.packages.keys().cloned().collect();
        let raw = match self.read_dpkg_until(what, &names, until).await? {
            Ok(r) => r,
            Err(why) => return Ok(Err(why)),
        };
        let mut read = BTreeMap::new();
        for (p, x) in raw {
            let (version, status) = x.unwrap_or((None, "un ".into()));
            match ud_root_proto::message::settled_status(status.as_bytes()) {
                Some(true) => {
                    let Some(v) = version else {
                        return Ok(Err(format!("dpkg records no version of {p}")));
                    };
                    read.insert(p, Some(v));
                }
                Some(false) => {
                    read.insert(p, None);
                }
                None => {
                    return Ok(Err(format!(
                        "dpkg records {p} as {status:?}, not settled (a half-configured or \
                         unpacked package is never restored over)"
                    )));
                }
            }
        }
        Ok(Ok(read))
    }

    /// Review P328 (DESIGN 15.2.8 *The next Restore's admissible states*):
    /// the state a restore starts from and the restore it makes from it to
    /// the backup. After an established outcome, that state; after a
    /// partly completed package operation, a fresh read in which every
    /// covered package is at the state before that operation or after it,
    /// that exact selection; otherwise refused, and no unguarded restore is
    /// sent.
    async fn restore_start(
        &mut self,
    ) -> Result<Result<(BTreeMap<String, Option<String>>, Vec<Effect>), String>, Halt> {
        let Some(covered) = self.covered.clone() else {
            return Ok(Err("the run recorded no backup".into()));
        };
        let start = match self.expectation()? {
            Expectation::NotApt => return Ok(Err("not a package backup".into())),
            Expectation::Known(m) => m,
            Expectation::Unknown(why) => return Ok(Err(why)),
            Expectation::Partial { before, after, why } => {
                let read = match self.read_covered("restore-read").await? {
                    Ok(r) => r,
                    Err(e) => {
                        return Ok(Err(format!(
                            "after an incomplete package operation ({why}), the host's packages \
                             could not be read as settled: {e}"
                        )));
                    }
                };
                for (p, now) in &read {
                    if before.get(p) != Some(now) && after.get(p) != Some(now) {
                        let why = format!(
                            "after an incomplete package operation ({why}), {p} is {} on the \
                             host, neither its state before that operation nor after it",
                            now.as_deref().unwrap_or("absent")
                        );
                        // Review P330 (the sweep, finding 1's class): a state
                        // neither operation left is an outside change the desk
                        // detected: kept as terminal evidence, so a later
                        // recovery does not proceed if the version moves back.
                        self.step(
                            STEP_RESTORE,
                            json!({ "phase": "restore-read", "different": why }),
                        )?;
                        return Ok(Err(why));
                    }
                }
                read
            }
        };
        let effects: Vec<Effect> = covered
            .packages
            .iter()
            .filter_map(|(p, backed_up)| {
                let now = start.get(p).cloned().flatten();
                (now != *backed_up).then(|| Effect {
                    package: p.clone(),
                    installed: now,
                    candidate: backed_up.clone(),
                })
            })
            .collect();
        Ok(Ok((start, effects)))
    }

    /// Review P330-2: the units of this run's start, stop and restart
    /// requests whose end is not established: the request did not end with
    /// a complete outcome (stopped, timed out, uncertain, or its wrapper
    /// died after submitting), or its ledger row cannot be read.
    fn unsettled_units(&self) -> Result<Result<BTreeMap<String, Vec<String>>, String>, Halt> {
        let mut units: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for c in self.store().run_commands(self.run_id)? {
            if c.kind != ud_store::CommandKind::Root {
                continue;
            }
            // Review P330 (the sweep): a request that cannot be read may be
            // a unit action's: unavailable, never taken as absent.
            let Ok(req) = serde_json::from_str::<serde_json::Value>(&c.request_json) else {
                return Ok(Err(format!(
                    "whether {} was a unit action that ended cannot be read",
                    c.tool_call_id
                )));
            };
            if req["verb"] != "service"
                || !matches!(req["args"][0].as_str(), Some("start" | "stop" | "restart"))
            {
                continue;
            }
            let Some(unit) = req["args"][1].as_str() else {
                continue;
            };
            let result = c
                .result_json
                .as_deref()
                .map(serde_json::from_str::<CommandResult>);
            let outcome = match &result {
                Some(Ok(CommandResult::Root(r))) => r.outcome.as_deref(),
                _ => None,
            };
            // Review P333-1 (the owner's fix): a complete outcome is settled
            // only if it changed nothing, or recorded the units its action
            // reached (a success from before `job_units` was recorded did
            // not wait for them, so it is not shown settled: it falls to
            // the bar below, Accept only).
            let settled = c.state == "finished"
                && matches!(&result, Some(Ok(CommandResult::Root(r))) if r.state == "ended")
                && outcome.is_some_and(|o| o.complete && (!o.changed || !o.job_units.is_empty()));
            if settled {
                continue;
            }
            // Review P331-1: the walked units the wrapper recorded before
            // submitting, every one of whose jobs a recovery waits for.
            // None recorded: what the action reached is not known, and
            // nothing may be changed over it.
            let Some(reached) = outcome
                .map(|o| o.job_units.clone())
                .filter(|u| !u.is_empty())
            else {
                return Ok(Err(format!(
                    "the units an earlier action on {unit} ({}) could reach are not recorded, so \
                     whether their jobs ended cannot be established",
                    c.tool_call_id
                )));
            };
            units.entry(unit.to_owned()).or_default().extend(reached);
        }
        Ok(Ok(units))
    }

    /// Review P330-2 and P331-1: `Err` (why) while the manager still has a
    /// job on a unit of [`Self::unsettled_units`] (the action's target, or
    /// any walked unit it recorded: a helper it wants, unordered, can run
    /// on after the target ended), or the status cannot be read or does
    /// not say.
    async fn quiescent(&mut self) -> Result<Result<(), String>, Halt> {
        let units = match self.unsettled_units()? {
            Ok(u) => u,
            Err(why) => return Ok(Err(why)),
        };
        for (unit, reached) in units {
            let r = self
                .desk_root(
                    "quiescence",
                    Verb::Service {
                        action: ServiceAction::Status,
                        unit: unit.clone(),
                    },
                    None,
                )
                .await?;
            let unknown = |what: &str| {
                format!("whether an earlier action on {unit} ended cannot be read: {what}")
            };
            let report = match r.and_then(|r| verb_ok(&r).cloned()) {
                Ok(o) => match o.service {
                    Some(s) => s,
                    None => return Ok(Err(unknown("its status carried no report"))),
                },
                Err(why) => return Ok(Err(unknown(&why))),
            };
            match report.job.as_deref() {
                Some("") => {}
                Some(j) => {
                    return Ok(Err(format!(
                        "an earlier action on {unit} may still be running: the manager still \
                         has job {j} on it"
                    )));
                }
                // Review P330 (the sweep): a report that does not say
                // whether a job is pending is unknown, never "no job".
                None => {
                    return Ok(Err(unknown(
                        "its status does not say whether the manager has a job on it",
                    )));
                }
            }
            let Some(active) = report.active_jobs else {
                return Ok(Err(unknown(
                    "its status does not say which units the manager has jobs on",
                )));
            };
            if let Some(busy) = reached.iter().find(|u| active.contains(u)) {
                return Ok(Err(format!(
                    "an earlier action on {unit} may still be changing the host: the manager \
                     still has a job on {busy}, a unit that action reached"
                )));
            }
        }
        Ok(Ok(()))
    }

    /// Review P324-C1 and P325-C6: a Restore from the row that ends with
    /// nothing changed (`label`: refused, or stopped): the recovery records
    /// it, and the run keeps its own end, outcome and eligibility; the lock
    /// is released.
    fn unchanged_mismatch(&self, why: &str) -> Result<ItemRun, Halt> {
        let run = self.store().end_row_recovery_mismatch(
            self.run_id,
            self.recovery,
            "refused",
            why,
            self.now(),
        )?;
        Ok(ItemRun {
            run_id: self.run_id.to_owned(),
            outcome: ItemOutcome::Ended {
                outcome: run.outcome.unwrap_or_default(),
                detail: run.detail.unwrap_or_default(),
            },
            host_unknown: true,
        })
    }

    fn unchanged(&self, label: &str, why: &str) -> Result<ItemRun, Halt> {
        let run = self.store().end_row_recovery_unchanged(
            self.run_id,
            self.recovery,
            label,
            why,
            self.now(),
        )?;
        Ok(ItemRun {
            run_id: self.run_id.to_owned(),
            outcome: ItemOutcome::Ended {
                outcome: run.outcome.unwrap_or_default(),
                detail: run.detail.unwrap_or_default(),
            },
            host_unknown: false,
        })
    }

    async fn recover(&mut self) -> Result<ItemRun, Halt> {
        match self.store().run(self.run_id)?.map(|r| r.state).as_deref() {
            Some(ud_store::RUN_RUNNING) => {}
            _ => {
                return Err(Halt::Store(StoreError::Invalid(
                    "only a run reopened for recovery is restored".into(),
                )));
            }
        }
        self.coverage_note = self.store().coverage_note(self.run_id)?;
        // Review P320-C3: the host the run left is unresolved from the
        // start (set by [`recover_item`] before anything), so a Stop at any
        // point keeps the quarantine.
        self.check_run()?;
        let stored = self
            .store()
            .run_covered(self.run_id)?
            .as_deref()
            .and_then(|j| serde_json::from_str::<Option<StoredCovered>>(j).ok())
            .flatten();
        self.backup_source = stored.as_ref().and_then(|c| c.source_machine.clone());
        self.covered = stored.and_then(|c| c.to_set());
        if let ItemAccount::User(_) = self.plan.account {
            self.classify(STEP_RESTORE)?;
            if let (Update::Npm { prefix, .. }, Some(c)) =
                (&self.plan.sections.update, &self.covered)
            {
                let links = c.paths.keys().filter(|p| {
                    p.strip_prefix(prefix.as_str())
                        .and_then(|r| r.strip_prefix("/bin/"))
                        .is_some_and(ud_root_proto::kinds::npm_bin_name_ok)
                });
                self.item_paths = outermost(self.item_paths.iter().chain(links).cloned().collect());
            }
        }
        self.step(
            STEP_RESTORE,
            json!({ "phase": "recovery", "recovery": self.recovery }),
        )?;
        let report = json!({ "recovery": self.recovery });
        // Review P330-2 (and Batch 2's open requirement): no recovery runs
        // over a unit action of this run whose end is not established (its
        // request stopped, timed out, or died after submitting): before
        // anything is sent, each such unit's status is read, and its
        // manager job must be gone. A Restore from the row restores its
        // packages first, so it checks here; every restore checks again
        // first ([`Self::restore`]). A job still there, or a status that
        // cannot be read, refuses the recovery now, nothing sent; the next
        // one is offered as before.
        let refused = match self
            .provenance_refusal()?
            .or_else(|| self.archives_refusal())
        {
            Some(why) => Some(why),
            None => self.identity_refusal().await?,
        };
        if let Some(why) = refused {
            self.step(STEP_RESTORE, json!({ "phase": "refused", "error": why }))?;
            if self.row_restore {
                return self.unchanged("refused", &why);
            }
            let detail = format!(
                "the owner's Restore (recovery {}): not restored: {why}; no Restore request was \
                 sent",
                self.recovery
            );
            return self.end(FAILED_NOT_RESTORED, &detail, true, false, report);
        }
        if self.row_restore
            && let Err(why) = self.quiescent().await?
        {
            self.step(STEP_RESTORE, json!({ "phase": "refused", "error": why }))?;
            return self.unchanged("refused", &why);
        }
        // Review P324-C1, P325-C1 and C2: a Restore from the row first
        // restores the packages, signed with the restore it expects from
        // the host's state after the update; the wrapper refuses any other
        // before anything changes, and its hook holds the package step to
        // it under apt's lock. No unit is stopped before that; a refusal
        // ends the recovery with nothing changed.
        if self.row_restore {
            match self.row_packages().await? {
                Ok(()) => {}
                Err(Err(why)) => {
                    self.step(STEP_RESTORE, json!({ "phase": "refused", "error": why }))?;
                    // Review P328: refused because the host is not in the
                    // state the desk expects: the run keeps its end, and the
                    // host is quarantined for the owner.
                    if self.mismatch.is_some() {
                        return self.unchanged_mismatch(&why);
                    }
                    return self.unchanged("refused", &why);
                }
                Err(Ok(why)) => {
                    self.step(STEP_RESTORE, json!({ "phase": "failed", "error": why }))?;
                    let detail = format!(
                        "the owner's Restore from the row (recovery {}): not restored: the \
                         packages were not restored: {why}",
                        self.recovery
                    );
                    return self.end(FAILED_NOT_RESTORED, &detail, true, true, report);
                }
            }
        }
        match self.restore().await? {
            Ok(notes) => {
                let mut detail = format!(
                    "the owner's Restore (recovery {}): restored and confirmed",
                    self.recovery
                );
                if !notes.is_empty() {
                    detail.push_str("; ");
                    detail.push_str(&notes.join("; "));
                }
                // Review P324-C2 and C7: the restore's confirmation is the
                // row's health, published while the run still holds the
                // lock, and only for the card the run updated.
                if self.row_restore {
                    let health = json!({
                        "source": "restore",
                        "run": self.run_id,
                        "recovery": self.recovery,
                    });
                    if !self.store().publish_restore_health(
                        self.run_id,
                        &self.plan.item.record_id,
                        &health,
                        self.now(),
                    )? {
                        detail.push_str(
                            "; the row's health is not published: its card is no longer the \
                             one this run updated",
                        );
                    }
                }
                self.end(FAILED_RESTORED, &detail, false, false, report)
            }
            Err(why) => {
                self.step(STEP_RESTORE, json!({ "phase": "failed", "error": why }))?;
                let detail = format!(
                    "the owner's Restore (recovery {}): not restored: {why}",
                    self.recovery
                );
                self.end(FAILED_NOT_RESTORED, &detail, true, true, report)
            }
        }
    }

    async fn drive<D: UpdateDriver + ?Sized>(
        &mut self,
        driver: &mut D,
        confirm_up_to_date: bool,
    ) -> Result<ItemRun, Halt> {
        if self.plan.item.system.is_some() {
            return Box::pin(self.drive_system(driver)).await;
        }
        match self.store().run(self.run_id)?.map(|r| r.state).as_deref() {
            Some(ud_store::RUN_RUNNING | ud_store::RUN_UNCERTAIN) => {}
            _ => {
                return Err(Halt::Store(StoreError::Invalid(
                    "the state machine takes up only a running run".into(),
                )));
            }
        }
        self.check_run()?;
        if let Some(r) = self.identity_prestart().await? {
            return Ok(r);
        }
        // Review P226: a system item the pre-start check found at the
        // target by the account's read alone.
        if confirm_up_to_date && let Some(r) = self.confirm_up_to_date().await? {
            return Ok(r);
        }
        // PLAN Task 33 Batch 1 (DESIGN 15.2.2): the candidates' origins the
        // click froze, read again before anything runs.
        if let Some(r) = self.origin_prestart().await? {
            return Ok(r);
        }
        if let Some(r) = self.npm_origin_check("prestart").await? {
            return Ok(r);
        }
        if let Some(r) = self.command_approval_check("prestart").await? {
            return Ok(r);
        }
        if let Some(r) = self.keep_earlier().await? {
            return Ok(r);
        }
        let plan = self.plan;
        let before = self.inventory("before").await?;
        // 2. Back up.
        match self.backup_step().await? {
            Ok(()) => {}
            Err((why, true)) => {
                return self.end(
                    BACKUP_FAILED_SERVICE_NOT_RESTARTED,
                    &why,
                    true,
                    false,
                    json!({}),
                );
            }
            Err((why, false)) if self.changed_since_click.is_some() => {
                return self.end(
                    crate::prestart::CHANGED_SINCE_CLICK,
                    &why,
                    false,
                    false,
                    json!({}),
                );
            }
            Err((why, false)) => {
                return self.end(
                    BACKUP_FAILED,
                    &format!("not started: backup failed: {why}"),
                    false,
                    false,
                    json!({}),
                );
            }
        }
        self.check_run()?;
        if let Some(r) = self.npm_origin_check("before-install").await? {
            return Ok(r);
        }
        if let Some(r) = self.command_approval_check("before-install").await? {
            return Ok(r);
        }
        // 3. Update, within the run's budget as Part A started it.
        self.touched = true;
        let budget = self
            .store()
            .run(self.run_id)?
            .and_then(|r| r.budget_until)
            .unwrap_or_else(|| self.now());
        let (update_report, mut last_calls, mut last_omitted) =
            self.driver_step(driver, STEP_UPDATE, None, budget).await?;
        self.check_run()?;
        // Review P328 (DESIGN 15.2.8 *On a mismatch*): the wrapper found the
        // host not in the state the desk expects. Nothing more changes it:
        // the record is captured (bounded reads), and the host quarantined,
        // without a restore.
        if let Some(m) = self.mismatch.clone() {
            return self.end_mismatch(&m, &update_report, before).await;
        }
        // PLAN Task 33 Batch 1: the desk's own driver stopped before any
        // change (an origin that changed, a plan that failed), and the
        // step's record shows no command that may have changed the host:
        // the item ends so, with nothing to verify or restore.
        if let Some((outcome, detail)) = driver.stopped_before_change()
            && !last_calls.iter().any(crate::driver::may_have_changed)
        {
            self.touched = false;
            return self.end(
                &outcome,
                &detail,
                false,
                false,
                json!({ "update": update_report }),
            );
        }
        // 4. Verify.
        let target = plan.item.target_version.clone();
        let mut failures = self.verify(Expect::Target(&target)).await?;
        self.check_run()?;
        let bins_beyond = self.npm_bins_beyond_backup().await?;
        if let Some(why) = &bins_beyond {
            failures.insert(0, why.clone());
        }
        // Review P318-C1: a required step of the desk's own driver that
        // failed stays a failure, whatever the checks found, so the item is
        // captured and restored.
        if let Some(why) = driver.step_failed() {
            failures.insert(0, format!("the desk's update step failed: {why}"));
        }
        // 5. Fix: not with the desk's own driver (DESIGN 15.2.8).
        let mut fix_reports = Vec::new();
        if !failures.is_empty() && driver.fixes() && bins_beyond.is_none() {
            let until = self
                .store()
                .extend_run_budget(self.run_id, FIX_WINDOW_MINUTES, self.d.cmd.clock)?
                .ok_or_else(|| StoreError::Invalid("the run is not running".into()))?;
            let fix_until = self.now() + chrono::Duration::minutes(FIX_WINDOW_MINUTES);
            let until = until.min(fix_until);
            for attempt in 1..=FIX_ATTEMPTS {
                self.check_run()?;
                if self.now() >= until {
                    break;
                }
                let failure = Failure {
                    attempt,
                    checks: failures.clone(),
                    calls: last_calls.clone(),
                    omitted: last_omitted,
                    until,
                };
                let (report, calls, omitted) = self
                    .driver_step(driver, STEP_FIX, Some(&failure), until)
                    .await?;
                fix_reports.push(report);
                last_calls = calls;
                last_omitted = omitted;
                self.check_run()?;
                failures = self.verify(Expect::Target(&target)).await?;
                if failures.is_empty() {
                    break;
                }
            }
        }
        // 6. Restore.
        let report = json!({
            "update": update_report,
            "fixes": fix_reports,
            "failures": failures,
        });
        if failures.is_empty() {
            // Review P329-11: a confirmed difference after the verified
            // update is a mismatch: captured, quarantined, never *updated*.
            if let Err(why) = self.record_baseline().await? {
                let m = format!("the host is not in the state the desk expects: {why}");
                self.mismatch = Some(m.clone());
                return self.end_mismatch(&m, &update_report, before).await;
            }
            let after = match Box::pin(self.closing_inventory(before.as_ref())).await? {
                Closing::Passed(after) => after,
                Closing::Failed(f) => {
                    return Box::pin(self.end_lost(&f, &update_report, before)).await;
                }
            };
            let detail = match self.keep_backup().await? {
                None => "verified by the desk".to_owned(),
                Some(why) => format!(
                    "verified by the desk; its backup could not be kept ({why}): the item's \
                     next run keeps it before anything else"
                ),
            };
            return Box::pin(self.finish_closed(UPDATED, &detail, before, after, report)).await;
        }
        let broke = failures.join("; ");
        // 5. Capture (PLAN Task 33 Batch 1; DESIGN 15.2.8): with the desk's
        // own driver, the incident record is saved before anything
        // restores; if it cannot be, nothing restores.
        let mut incident = None;
        if !driver.fixes() {
            match self.capture(&failures, &update_report).await? {
                Ok(r) => incident = Some(r),
                Err(why) => {
                    let reason = format!(
                        "verification failed ({broke}); the incident record could not be \
                         saved ({why}), so nothing was restored"
                    );
                    self.step(STEP_CAPTURE, json!({ "phase": "not_saved", "error": why }))?;
                    self.store()
                        .run_uncertain(self.run_id, &reason, self.now())?;
                    return Err(Halt::Uncertain(reason));
                }
            }
        }
        match self.restore().await? {
            Ok(notes) => {
                let mut detail = format!("verification failed ({broke}); restored and confirmed");
                if !notes.is_empty() {
                    detail.push_str("; ");
                    detail.push_str(&notes.join("; "));
                }
                if let Some(r) = incident.take() {
                    self.finish_capture(r, "restored", &detail)?;
                }
                self.finish(FAILED_RESTORED, &detail, before, report).await
            }
            Err(why) => {
                self.step(STEP_RESTORE, json!({ "phase": "failed", "error": why }))?;
                let detail = format!("verification failed ({broke}); not restored: {why}");
                if let Some(r) = incident.take() {
                    self.finish_capture(r, "not_restored", &detail)?;
                }
                self.finish_quarantined(&detail, before, report).await
            }
        }
    }

    async fn drive_system<D: UpdateDriver + ?Sized>(
        &mut self,
        driver: &mut D,
    ) -> Result<ItemRun, Halt> {
        match self.store().run(self.run_id)?.map(|r| r.state).as_deref() {
            Some(ud_store::RUN_RUNNING | ud_store::RUN_UNCERTAIN) => {}
            _ => {
                return Err(Halt::Store(StoreError::Invalid(
                    "the state machine takes up only a running run".into(),
                )));
            }
        }
        self.check_run()?;
        let Some(sys) = self.plan.item.system.clone() else {
            return Err(Halt::Store(StoreError::Invalid(
                "not a system packages row's run".into(),
            )));
        };
        if let Some(r) = self.keep_earlier().await? {
            return Ok(r);
        }
        if let Some(r) = self.selected_held(&sys).await? {
            return Ok(r);
        }
        if let Some(r) = self.installed_set_before().await? {
            return Ok(r);
        }
        let before = self.inventory("before").await?;
        match self.backup_step().await? {
            Ok(()) => {}
            Err((why, true)) => {
                return self.end(
                    BACKUP_FAILED_SERVICE_NOT_RESTARTED,
                    &why,
                    true,
                    false,
                    json!({}),
                );
            }
            Err((why, false)) => {
                return self.end(
                    BACKUP_FAILED,
                    &format!("not started: backup failed: {why}"),
                    false,
                    false,
                    json!({}),
                );
            }
        }
        self.check_run()?;
        if let Some(why) = self.system_moved(&sys)? {
            return self.end(
                crate::prestart::CHANGED_SINCE_CLICK,
                &why,
                false,
                false,
                json!({}),
            );
        }
        if let Err(why) = self.record_guard(&sys).await? {
            return self.end(crate::prestart::NOT_STARTED, &why, false, false, json!({}));
        }
        self.touched = true;
        let budget = self
            .store()
            .run(self.run_id)?
            .and_then(|r| r.budget_until)
            .unwrap_or_else(|| self.now());
        let (update_report, last_calls, _) =
            self.driver_step(driver, STEP_UPDATE, None, budget).await?;
        self.check_run()?;
        if let Some(m) = self.mismatch.clone() {
            return self.end_mismatch(&m, &update_report, before).await;
        }
        if let Some((outcome, detail)) = driver.stopped_before_change()
            && !last_calls.iter().any(crate::driver::may_have_changed)
        {
            self.touched = false;
            return self.end(
                &outcome,
                &detail,
                false,
                false,
                json!({ "update": update_report, "blocked": driver.blocked() }),
            );
        }
        let mut failures = self.verify_system(&sys).await?;
        self.check_run()?;
        if let Some(why) = driver.step_failed() {
            failures.insert(0, format!("the desk's update step failed: {why}"));
        }
        if failures.is_empty() {
            if let Err(why) = self.record_baseline().await? {
                let m = format!("the host is not in the state the desk expects: {why}");
                self.mismatch = Some(m.clone());
                return self.end_mismatch(&m, &update_report, before).await;
            }
            match Box::pin(self.closing_inventory(before.as_ref())).await? {
                Closing::Passed(after) => {
                    let detail = match self.keep_backup().await? {
                        None => "verified by the desk (15.2.6's post-checks)".to_owned(),
                        Some(why) => format!(
                            "verified by the desk (15.2.6's post-checks); its backup could not be \
                             kept ({why}): the row's next run keeps it before anything else"
                        ),
                    };
                    let report = json!({ "update": update_report, "failures": failures });
                    return Box::pin(self.finish_closed(UPDATED, &detail, before, after, report))
                        .await;
                }
                Closing::Failed(f) => failures = f,
            }
        }
        let report = json!({ "update": update_report, "failures": failures });
        let broke = failures.join("; ");
        let (_, lost) = self.store().run_removals(self.run_id)?;
        let restore = if lost.is_empty() {
            "Restore puts the kept packages back".to_owned()
        } else {
            format!(
                "Restore puts the kept packages back, but cannot bring back {}: removed during \
                 the run, outside what its backup covers",
                lost.join(", ")
            )
        };
        match self.capture(&failures, &update_report).await? {
            Ok(r) => {
                let detail = format!(
                    "verification failed ({broke}); not restored: the system packages row has no \
                     automatic restore, and {restore}"
                );
                self.finish_capture(r, "not_restored", &detail)?;
                self.finish_quarantined(&detail, before, report).await
            }
            Err(why) => {
                let reason = format!(
                    "verification failed ({broke}); the incident record could not be saved \
                     ({why})"
                );
                self.step(STEP_CAPTURE, json!({ "phase": "not_saved", "error": why }))?;
                self.store()
                    .run_uncertain(self.run_id, &reason, self.now())?;
                Err(Halt::Uncertain(reason))
            }
        }
    }

    async fn selected_held(
        &mut self,
        sys: &ud_core::click::SystemClick,
    ) -> Result<Option<ItemRun>, Halt> {
        let mut names = sys.selection.selected_names();
        names.extend(sys.selection.excluded.iter().map(|(p, _)| p.clone()));
        names.sort();
        let read = match self.read_dpkg("held", &names).await? {
            Ok(r) => r,
            Err(why) => {
                return self
                    .end(
                        crate::prestart::NOT_STARTED,
                        &format!("not started: dpkg's state could not be read: {why}"),
                        false,
                        false,
                        json!({}),
                    )
                    .map(Some);
            }
        };
        let state_of = |p: &str| read.get(p).and_then(|r| r.clone());
        for (x, v) in &sys.selection.excluded {
            let found = state_of(x);
            let why = match &found {
                None => Some("absent".to_owned()),
                Some((ver, _)) if ver.as_ref() != Some(v) => {
                    Some(ver.clone().unwrap_or_else(|| "absent".into()))
                }
                Some((_, st))
                    if ud_root_proto::message::settled_status(st.as_bytes()) != Some(true) =>
                {
                    Some(format!("at {v} but not installed (dpkg's status {st:?})"))
                }
                Some(_) => None,
            };
            if let Some(found) = why {
                return self
                    .end(
                        crate::prestart::CHANGED_SINCE_CLICK,
                        &format!(
                            "changed since the click: the excluded {x} is {found} on the host, \
                             not the {v} the click froze; nothing was changed"
                        ),
                        false,
                        false,
                        json!({}),
                    )
                    .map(Some);
            }
        }
        let selected: BTreeSet<String> = sys.selection.selected_names().into_iter().collect();
        let held: Vec<String> = read
            .iter()
            .filter(|(p, _)| selected.contains(*p))
            .filter(|(_, x)| {
                x.as_ref()
                    .is_some_and(|(_, st)| st.as_bytes().first() == Some(&b'h'))
            })
            .map(|(p, _)| p.clone())
            .collect();
        if held.is_empty() {
            return Ok(None);
        }
        let blocked = ud_root_proto::Blocked {
            remove: Vec::new(),
            held_back: held,
        };
        self.end(
            crate::driver::NEEDS_DECISION,
            &format!(
                "needs your decision: dpkg holds {}; nothing was changed",
                blocked.held_back.join(", ")
            ),
            false,
            false,
            json!({ "blocked": blocked }),
        )
        .map(Some)
    }

    async fn installed_set_before(&mut self) -> Result<Option<ItemRun>, Halt> {
        match self.read_installed_set("installed-set", None).await? {
            Ok(set) => {
                let on_disk = ud_core::system::on_disk(&set);
                self.step(
                    STEP_INVENTORY,
                    json!({ "when": "before", "installed_set": on_disk }),
                )?;
                Ok(None)
            }
            Err(why) => self
                .end(
                    crate::prestart::NOT_STARTED,
                    &format!(
                        "not started: the host's installed packages could not be read whole: \
                         {why}; nothing was changed"
                    ),
                    false,
                    false,
                    json!({}),
                )
                .map(Some),
        }
    }

    async fn read_installed_set(
        &mut self,
        what: &str,
        until: Option<DateTime<Utc>>,
    ) -> Result<Result<Vec<ud_root_proto::InstalledDeb>, String>, Halt> {
        if until.is_some_and(|u| self.now() >= u) {
            return Ok(Err(WINDOW_ENDED.into()));
        }
        let r = self
            .desk_root(what, Verb::DebInstalled(Vec::new()), until)
            .await?;
        Ok(r.and_then(|r| verb_ok(&r).cloned()).and_then(|o| {
            o.installed
                .ok_or_else(|| "the wrapper's read carried no installed set".to_owned())
        }))
    }

    fn installed_before(&self) -> Result<Option<BTreeSet<String>>, Halt> {
        Ok(self
            .store()
            .run_steps(self.run_id)?
            .iter()
            .filter(|s| s.kind == ud_store::STEP_INVENTORY)
            .filter_map(|s| serde_json::from_str::<serde_json::Value>(&s.detail_json).ok())
            .find(|v| v["when"] == "before" && v.get("installed_set").is_some())
            .and_then(|v| serde_json::from_value(v["installed_set"].clone()).ok()))
    }

    fn removed_in(
        &self,
        read: &BTreeMap<String, Option<(Option<String>, String)>>,
    ) -> Result<Vec<String>, Halt> {
        let Some(before) = self.installed_before()? else {
            return Ok(Vec::new());
        };
        Ok(read
            .iter()
            .filter(|(p, x)| {
                before.contains(*p)
                    && !x
                        .as_ref()
                        .is_some_and(|(_, st)| ud_core::system::status_on_disk(st))
            })
            .map(|(p, _)| p.clone())
            .collect())
    }

    fn note_removed(
        &mut self,
        read: &BTreeMap<String, Option<(Option<String>, String)>>,
    ) -> Result<Vec<String>, Halt> {
        let (known, _) = self.store().run_removals(self.run_id)?;
        let fresh: Vec<String> = self
            .removed_in(read)?
            .into_iter()
            .filter(|p| !known.contains(p))
            .collect();
        self.record_removed(&fresh)?;
        Ok(fresh)
    }

    fn record_removed(&mut self, removed: &[String]) -> Result<(), Halt> {
        if !removed.is_empty() {
            self.step(
                STEP_INVENTORY,
                json!({ "when": "after", "removed": removed }),
            )?;
        }
        Ok(())
    }

    async fn record_guard(
        &mut self,
        sys: &ud_core::click::SystemClick,
    ) -> Result<Result<(), String>, Halt> {
        let covered: BTreeSet<String> = self
            .covered
            .as_ref()
            .map(|c| c.packages.keys().cloned().collect())
            .unwrap_or_default();
        let names: Vec<String> = ud_core::system::guarded_packages(&sys.tracked, &sys.restart)
            .into_iter()
            .filter(|p| !covered.contains(p) && !sys.selection.excluded.iter().any(|(x, _)| x == p))
            .collect();
        let mut expect: BTreeMap<String, Option<String>> = BTreeMap::new();
        if !names.is_empty() {
            let read = match self.read_dpkg("guard", &names).await? {
                Ok(r) => r,
                Err(why) => {
                    return Ok(Err(format!(
                        "not started: the tracked units' packages could not be read: {why}"
                    )));
                }
            };
            for (p, x) in read {
                let (version, status) = x.unwrap_or((None, "un ".into()));
                match ud_root_proto::message::settled_status(status.as_bytes()) {
                    Some(true) => {
                        expect.insert(p, version);
                    }
                    Some(false) => {
                        expect.insert(p, None);
                    }
                    None => {
                        return Ok(Err(format!(
                            "not started: {p}, a package of a unit the update may restart, is \
                             not settled ({status:?})"
                        )));
                    }
                }
            }
        }
        self.step(STEP_BACKUP, json!({ "phase": "guard", "packages": expect }))?;
        Ok(Ok(()))
    }

    fn guard_moved(&self, names: &[String]) -> Result<Option<String>, Halt> {
        if self.plan.item.system.is_none() {
            return Ok(None);
        }
        let guard = self.system_guard()?;
        for p in names {
            let Some(expected) = guard.get(p) else {
                continue;
            };
            let now = self
                .covered
                .as_ref()
                .and_then(|c| c.packages.get(p).cloned())
                .flatten();
            if now != *expected {
                return Ok(Some(format!(
                    "{p} is {} on the host, not the {} recorded before the update for a unit \
                     it may restart; nothing was changed",
                    now.as_deref().unwrap_or("absent"),
                    expected.as_deref().unwrap_or("absence")
                )));
            }
        }
        Ok(None)
    }

    fn system_guard(&self) -> Result<BTreeMap<String, Option<String>>, Halt> {
        Ok(self
            .store()
            .run_steps(self.run_id)?
            .iter()
            .rev()
            .filter(|s| s.kind == ud_store::STEP_BACKUP)
            .filter_map(|s| serde_json::from_str::<serde_json::Value>(&s.detail_json).ok())
            .find(|v| v["phase"] == "guard")
            .and_then(|v| serde_json::from_value(v["packages"].clone()).ok())
            .unwrap_or_default())
    }

    fn system_moved(&self, sys: &ud_core::click::SystemClick) -> Result<Option<String>, Halt> {
        let Some(v) = self.store().system_vector(sys.selection.vector)? else {
            return Ok(Some(
                "changed since the click: the vector the click was made from is not stored; \
                 nothing was changed"
                    .into(),
            ));
        };
        let Some(covered) = self.covered.as_ref() else {
            return Ok(Some(
                "not started: the backup recorded no packages; nothing was changed".into(),
            ));
        };
        for (p, _) in &sys.selection.selected {
            let frozen = v.vector.get(p).map(|x| x.installed.as_str());
            let now = covered.packages.get(p).cloned().flatten();
            if frozen.is_none() || now.as_deref() != frozen {
                return Ok(Some(format!(
                    "changed since the click: {p} is {} on the host, not the {} the click saw; \
                     nothing was changed",
                    now.as_deref().unwrap_or("absent"),
                    frozen.unwrap_or("version it was pending from")
                )));
            }
        }
        Ok(None)
    }

    fn system_effects(&self) -> Result<Vec<Effect>, Halt> {
        let commands = self.store().run_commands(self.run_id)?;
        Ok(commands
            .iter()
            .rev()
            .filter(|c| c.kind == ud_store::CommandKind::Root)
            .filter_map(|c| serde_json::from_str::<serde_json::Value>(&c.request_json).ok())
            .find(|r| r["verb"] == "apt-upgrade-system")
            .and_then(|r| serde_json::from_value(r["effect_set"].clone()).ok())
            .unwrap_or_default())
    }

    async fn verify_system(
        &mut self,
        sys: &ud_core::click::SystemClick,
    ) -> Result<Vec<String>, Halt> {
        self.extend(DESK_STEP_MINUTES)?;
        let effects = self.system_effects()?;
        let end = self.now() + chrono::Duration::from_std(VERIFY_WINDOW).unwrap_or_default();
        let window = self.d.cmd.clock.monotonic();
        let poll = chrono::Duration::from_std(self.d.verify_poll).unwrap_or_default();
        let mut round = 0;
        let mut previous: Option<Vec<String>> = None;
        let mut last_tracked = Vec::new();
        let watched = sys.tracked.iter().any(|t| t.compose.is_some());
        let mut watch = ComposeBaselines::default();
        let mut failures = loop {
            self.check_run()?;
            if let Some(p) = previous.take()
                && self.now() + chrono::Duration::seconds(VERIFY_SAMPLE_MARGIN_SECS) >= end
            {
                break p;
            }
            round += 1;
            let SystemSample {
                mut failures,
                tracked,
                decisive,
            } = self.system_sample(sys, &effects, end, &mut watch).await?;
            last_tracked = tracked;
            let now = self.now();
            let last = decisive
                || watch.broken
                || round >= self.d.verify_rounds.max(1)
                || now + poll >= end;
            if (failures.is_empty() && !watched) || last {
                if failures.is_empty() && now > end {
                    failures.push(format!(
                        "the checks passed only after the verification's {} seconds had ended",
                        VERIFY_WINDOW.as_secs()
                    ));
                }
                break failures;
            }
            tokio::time::sleep(self.d.verify_poll).await;
            previous = Some(failures);
        };
        if watched && failures.is_empty() && round < 2 {
            failures.push(ONE_COMPOSE_SAMPLE.into());
        }
        let mut last_look = Vec::new();
        if watched && failures.is_empty() {
            let c = self
                .last_compose_look(sys, "post-health-last", &mut watch, window)
                .await?;
            last_look = c.results;
            failures.extend(c.failures);
            failures.extend(c.unavailable);
        }
        if failures.is_empty() {
            failures.extend(self.last_package_look(sys, &effects).await?);
        }
        self.step(
            STEP_VERIFY,
            json!({
                "expect": { "system_vector": sys.selection.vector },
                "samples": round,
                "passed": failures.is_empty(),
                "failures": failures,
                "tracked": last_tracked,
                "last_look": last_look,
                "removed": self.store().run_removals(self.run_id)?.0,
            }),
        )?;
        Ok(failures)
    }

    async fn system_sample(
        &mut self,
        sys: &ud_core::click::SystemClick,
        effects: &[Effect],
        end: DateTime<Utc>,
        watch: &mut ComposeBaselines,
    ) -> Result<SystemSample, Halt> {
        let mut failures = Vec::new();
        if effects.is_empty() {
            failures.push("no apt-upgrade-system was sent: nothing was upgraded".into());
        }
        let (mut removed, unverified) = match self.installed_before()? {
            None => (
                Vec::new(),
                Some(
                    "nothing removed is not verified: the installed set before the upgrade is \
                     not recorded"
                        .to_owned(),
                ),
            ),
            Some(before) => match self
                .read_installed_set("post-installed-set", Some(end))
                .await?
            {
                Ok(after) => (ud_core::system::removed(&before, &after), None),
                Err(why) => (
                    Vec::new(),
                    Some(format!(
                        "nothing removed is not verified: the installed set could not be read \
                         whole: {why}"
                    )),
                ),
            },
        };
        let mut names: Vec<String> = effects
            .iter()
            .map(|e| e.package.clone())
            .chain(sys.selection.selected.iter().map(|(p, _)| p.clone()))
            .chain(sys.selection.excluded.iter().map(|(p, _)| p.clone()))
            .collect();
        names.sort();
        names.dedup();
        if !removed.is_empty() || unverified.is_some() {
            self.step(
                STEP_INVENTORY,
                json!({ "when": "after", "removed": removed, "unverified": unverified }),
            )?;
        }
        let (read, rest) = self
            .read_dpkg_partial("post-check", &names, Some(end), true)
            .await?;
        removed.extend(self.removed_in(&read)?);
        removed.sort();
        removed.dedup();
        let named = match rest {
            None => Ok(read),
            Some(why) => Err(why),
        };
        failures.extend(unverified);
        failures.extend(
            removed
                .iter()
                .map(|p| format!("{p} is no longer installed: it was when the run began")),
        );
        let mut after: BTreeMap<String, ud_core::system::After> = BTreeMap::new();
        match named {
            Ok(read) => {
                for (p, x) in read {
                    let (version, status) = x.unwrap_or((None, "un ".into()));
                    after.insert(
                        p,
                        ud_core::system::After {
                            version,
                            status: Some(dpkg_status_text(&status)),
                        },
                    );
                }
            }
            Err(why) => failures.push(format!("dpkg's record could not be read: {why}")),
        }
        let audit = match self
            .desk_root("post-audit", Verb::HostFacts, Some(end))
            .await?
            .and_then(|r| verb_ok(&r).map(|o| o.host.clone()))
        {
            Ok(Some(h)) => match h.dpkg_audit {
                Some(t) if !t.cut => t.text,
                Some(_) => {
                    failures.push("dpkg --audit's output was cut".into());
                    String::new()
                }
                None => {
                    failures.push("dpkg --audit could not be read".into());
                    String::new()
                }
            },
            Ok(None) => {
                failures.push("dpkg --audit could not be read: no host facts".into());
                String::new()
            }
            Err(why) => {
                failures.push(format!("dpkg --audit could not be read: {why}"));
                String::new()
            }
        };
        if after.len() == names.len() {
            failures.extend(ud_core::system::post_checks(
                &sys.selection,
                effects,
                &after,
                &audit,
            ));
        }
        let decisive = !failures.is_empty();
        let c = self
            .tracked_checks(sys, "post-health", end, Some(watch))
            .await?;
        failures.extend(c.failures);
        failures.extend(c.unavailable);
        Ok(SystemSample {
            failures,
            tracked: c.results,
            decisive,
        })
    }

    async fn tracked_checks(
        &mut self,
        sys: &ud_core::click::SystemClick,
        what: &str,
        end: DateTime<Utc>,
        mut watch: Option<&mut ComposeBaselines>,
    ) -> Result<TrackedChecks, Halt> {
        let mut out = TrackedChecks::default();
        for t in &sys.tracked {
            let id = &t.record_id;
            let mut report: Option<SystemServiceReport> = None;
            let mut compose: Option<ud_root_proto::ComposeReport> = None;
            if let (Some(unit), Some(account)) = (&t.unit, &t.account) {
                match self.tracked_user_unit(account, unit).await? {
                    Ok(state) => out.read(
                        id,
                        "service",
                        (state != "ActiveState=active\nSubState=running").then(|| {
                            format!(
                                "the unit {unit} of {account} is {}, not active and running",
                                state.replace('\n', ", ")
                            )
                        }),
                    ),
                    Err(why) => out.unavailable(
                        id,
                        "service",
                        &format!("its status could not be read: {why}"),
                    ),
                }
            } else if let Some(unit) = &t.unit {
                let verb = Verb::Service {
                    action: ServiceAction::Status,
                    unit: unit.clone(),
                };
                match self
                    .desk_root(what, verb, Some(end))
                    .await?
                    .and_then(|r| verb_ok(&r).map(|o| o.service.clone()))
                {
                    Ok(Some(r)) => {
                        out.read(id, "service", verify::unit_verdict(&r).err());
                        report = Some(r);
                    }
                    Ok(None) => out.unavailable(id, "service", "its status carried no report"),
                    Err(why) => out.unavailable(
                        id,
                        "service",
                        &format!("its status could not be read: {why}"),
                    ),
                }
            }
            if let Some(path) = &t.process {
                match self.process_check(what, path, end).await? {
                    ud_core::checker::CheckRead::Pass => out.read(id, "process", None),
                    ud_core::checker::CheckRead::Fail { reason } => {
                        out.read(id, "process", Some(reason));
                    }
                    ud_core::checker::CheckRead::Unavailable { reason } => {
                        out.unavailable(id, "process", &reason);
                    }
                }
            }
            if let Some(c) = &t.compose {
                match self
                    .compose_status(what, &c.file, &c.services, Some(end))
                    .await?
                {
                    Ok(r) => {
                        let baseline = watch.as_deref().and_then(|w| w.seen.get(id));
                        let verdict = match verify::compose_stability(
                            &r,
                            &c.services,
                            baseline.map(Vec::as_slice),
                        ) {
                            Ok(seen) => {
                                if let Some(w) = watch.as_deref_mut() {
                                    w.seen.entry(id.clone()).or_insert(seen);
                                }
                                verify::compose_health(&r, &c.services)
                            }
                            Err(why) => {
                                if let Some(w) = watch.as_deref_mut() {
                                    w.broken = true;
                                }
                                Some(why)
                            }
                        };
                        out.read(id, "compose", verdict);
                        compose = Some(r);
                    }
                    Err(why) => {
                        if let Some(w) = watch.as_deref_mut() {
                            w.broken = true;
                        }
                        out.unavailable(
                            id,
                            "compose",
                            &format!("its status could not be read: {why}"),
                        );
                    }
                }
            }
            if let Some(h) = &t.http {
                if let Some(c) = &t.compose {
                    match &compose {
                        Some(r) => {
                            if let Err(why) = verify::compose_binding(
                                r,
                                &c.services,
                                h.port,
                                destination_ip(&self.plan.item.destination),
                            ) {
                                out.read(id, "http", Some(why));
                                continue;
                            }
                        }
                        None => {
                            out.unavailable(
                                id,
                                "http",
                                &format!(
                                    "whether a service publishes port {} could not be read",
                                    h.port
                                ),
                            );
                            continue;
                        }
                    }
                }
                match (&report, &t.unit, &t.account) {
                    (_, Some(unit), Some(account)) => {
                        match self
                            .tracked_user_listens(account, unit, h.port, end)
                            .await?
                        {
                            Ok(true) => {}
                            Ok(false) => out.read(
                                id,
                                "http",
                                Some(format!(
                                    "the unit {unit} of {account} does not listen on TCP port {}",
                                    h.port
                                )),
                            ),
                            Err(why) => out.unavailable(
                                id,
                                "http",
                                &format!(
                                    "whether the unit {unit} of {account} listens on port {} could \
                                     not be read: {why}",
                                    h.port
                                ),
                            ),
                        }
                    }
                    (Some(r), _, _) if verify::listens(r, h.port) => {}
                    (Some(_), _, _) => out.read(
                        id,
                        "http",
                        Some(format!(
                            "the health unit does not listen on TCP port {}",
                            h.port
                        )),
                    ),
                    (None, Some(_), _) => out.unavailable(
                        id,
                        "http",
                        &format!(
                            "whether a unit listens on port {} could not be read",
                            h.port
                        ),
                    ),
                    (None, None, _) => {}
                }
                self.check_run()?;
                let address = match &self.plan.item.destination {
                    Destination::Ssh { address, .. } => address.clone(),
                    Destination::Local => "127.0.0.1".to_owned(),
                };
                let got = match self.left(end) {
                    Some(left) => match tokio::time::timeout(
                        left,
                        self.plan.reads.http_get(&address, h.port, &h.path),
                    )
                    .await
                    {
                        Ok(r) => r,
                        Err(_) => Err(WINDOW_ENDED.into()),
                    },
                    None => Err(WINDOW_ENDED.into()),
                };
                match got {
                    Ok(a) => out.read(id, "http", verify::http_verdict(&a, &h.expect()).err()),
                    Err(e) => out.unavailable(id, "http", &format!("the URL did not answer: {e}")),
                }
            }
        }
        Ok(out)
    }

    async fn system_restored(
        &mut self,
        sys: &ud_core::click::SystemClick,
        covered: &CoveredSet,
    ) -> Result<Vec<String>, Halt> {
        let mut failures = self.covered_kept(covered, "restore-check", None).await?;
        let end = self.now() + chrono::Duration::from_std(VERIFY_WINDOW).unwrap_or_default();
        let window = self.d.cmd.clock.monotonic();
        let poll = chrono::Duration::from_std(self.d.verify_poll).unwrap_or_default();
        let watched = sys.tracked.iter().any(|t| t.compose.is_some());
        let mut watch = ComposeBaselines::default();
        let mut round = 0;
        let mut previous: Option<TrackedChecks> = None;
        let c = loop {
            self.check_run()?;
            if let Some(p) = previous.take()
                && self.now() + chrono::Duration::seconds(VERIFY_SAMPLE_MARGIN_SECS) >= end
            {
                break p;
            }
            round += 1;
            let c = self
                .tracked_checks(sys, "restore-health", end, Some(&mut watch))
                .await?;
            let last = !watched
                || watch.broken
                || round >= self.d.verify_rounds.max(1)
                || self.now() + poll >= end;
            if last {
                break c;
            }
            tokio::time::sleep(self.d.verify_poll).await;
            previous = Some(c);
        };
        let passed = c.failures.is_empty() && c.unavailable.is_empty();
        failures.extend(c.failures);
        failures.extend(c.unavailable);
        if watched && passed && round < 2 {
            failures.push(ONE_COMPOSE_SAMPLE.into());
        }
        let mut last_look = Vec::new();
        if watched && failures.is_empty() {
            let c = self
                .last_compose_look(sys, "restore-health-last", &mut watch, window)
                .await?;
            last_look = c.results;
            failures.extend(c.failures);
            failures.extend(c.unavailable);
        }
        if failures.is_empty() {
            let until = self.now() + chrono::Duration::seconds(LAST_LOOK_SECS);
            failures.extend(
                self.covered_kept(covered, "restore-check-last", Some(until))
                    .await?,
            );
        }
        self.step(
            STEP_VERIFY,
            json!({
                "expect": { "system_restored": sys.selection.vector },
                "samples": round,
                "passed": failures.is_empty(),
                "failures": failures,
                "tracked": c.results,
                "last_look": last_look,
            }),
        )?;
        Ok(failures)
    }

    async fn covered_kept(
        &mut self,
        covered: &CoveredSet,
        what: &str,
        until: Option<DateTime<Utc>>,
    ) -> Result<Vec<String>, Halt> {
        let mut failures = Vec::new();
        let started = self.d.cmd.clock.monotonic();
        let read = self.read_covered_until(what, until).await?;
        if until.is_some_and(|u| self.late(u, started)) {
            failures.push(format!("the restored packages' read {LATE_EVIDENCE}"));
            return Ok(failures);
        }
        match read {
            Ok(now) => {
                for (p, kept) in &covered.packages {
                    if now.get(p) != Some(kept) {
                        failures.push(format!(
                            "{p} is {} after the restore, not the kept {}",
                            now.get(p)
                                .cloned()
                                .flatten()
                                .unwrap_or_else(|| "absent".into()),
                            kept.as_deref().unwrap_or("absence")
                        ));
                    }
                }
            }
            Err(why) => failures.push(format!("the restored packages could not be read: {why}")),
        }
        Ok(failures)
    }

    async fn last_compose_look(
        &mut self,
        sys: &ud_core::click::SystemClick,
        what: &str,
        watch: &mut ComposeBaselines,
        window: std::time::Instant,
    ) -> Result<TrackedChecks, Halt> {
        let mut only = sys.clone();
        only.tracked.retain(|t| t.compose.is_some());
        loop {
            self.check_run()?;
            let started = self.d.cmd.clock.monotonic();
            let last = self.elapsed_since(window) >= VERIFY_WINDOW;
            let until = self.now() + chrono::Duration::seconds(LAST_LOOK_SECS);
            let mut c = self.tracked_checks(&only, what, until, Some(watch)).await?;
            if let Some(t) = only
                .tracked
                .iter()
                .find(|t| !watch.seen.contains_key(&t.record_id))
            {
                c.unavailable.push(format!(
                    "tracked item {} (compose): no first observation to hold the last one to",
                    t.record_id
                ));
            }
            if self.late(until, started) {
                c.unavailable
                    .push(format!("the tracked containers' last look {LATE_EVIDENCE}"));
            }
            if !c.failures.is_empty() || !c.unavailable.is_empty() || last {
                return Ok(c);
            }
            tokio::time::sleep(self.d.verify_poll).await;
        }
    }

    async fn last_package_look(
        &mut self,
        sys: &ud_core::click::SystemClick,
        effects: &[Effect],
    ) -> Result<Vec<String>, Halt> {
        let mut names: Vec<String> = effects
            .iter()
            .map(|e| e.package.clone())
            .chain(sys.selection.selected.iter().map(|(p, _)| p.clone()))
            .chain(sys.selection.excluded.iter().map(|(p, _)| p.clone()))
            .collect();
        names.sort();
        names.dedup();
        let started = self.d.cmd.clock.monotonic();
        let until = self.now() + chrono::Duration::seconds(LAST_LOOK_SECS);
        let (read, rest) = self
            .read_dpkg_partial("post-check-last", &names, Some(until), true)
            .await?;
        if self.late(until, started) {
            return Ok(vec![format!(
                "the packages' read again before the verdict {LATE_EVIDENCE}"
            )]);
        }
        let mut failures: Vec<String> = self
            .removed_in(&read)?
            .iter()
            .map(|p| {
                format!("before the verdict: {p} is no longer installed: it was when the run began")
            })
            .collect();
        if let Some(why) = rest {
            failures.push(format!(
                "the packages could not be read again before the verdict: {why}"
            ));
            return Ok(failures);
        }
        let after: BTreeMap<String, ud_core::system::After> = read
            .into_iter()
            .map(|(p, x)| {
                let (version, status) = x.unwrap_or((None, "un ".into()));
                (
                    p,
                    ud_core::system::After {
                        version,
                        status: Some(dpkg_status_text(&status)),
                    },
                )
            })
            .collect();
        failures.extend(
            ud_core::system::post_checks(&sys.selection, effects, &after, "")
                .into_iter()
                .map(|f| format!("before the verdict: {f}")),
        );
        Ok(failures)
    }

    /// Review P328: the end of a run after a mismatch: the incident record
    /// captured (bounded reads only) and the host quarantined, nothing
    /// restored. A record that cannot be saved leaves the run uncertain.
    async fn end_mismatch(
        &mut self,
        m: &str,
        update_report: &DriverReport,
        before: Option<BTreeMap<String, String>>,
    ) -> Result<ItemRun, Halt> {
        let failures = vec![m.to_owned()];
        let detail = format!("{m}; nothing more was run, and nothing was restored");
        let report = json!({ "update": update_report, "failures": failures });
        match self.capture(&failures, update_report).await? {
            Ok(r) => self.finish_capture(r, "not_restored", &detail)?,
            Err(why) => {
                let reason = format!("{detail}; the incident record could not be saved ({why})");
                self.step(STEP_CAPTURE, json!({ "phase": "not_saved", "error": why }))?;
                self.store()
                    .run_uncertain(self.run_id, &reason, self.now())?;
                return Err(Halt::Uncertain(reason));
            }
        }
        self.step(STEP_RESTORE, json!({ "phase": "not_sent", "mismatch": m }))?;
        self.finish_quarantined(&detail, before, report).await
    }

    /// PLAN Task 33 Batch 1 (DESIGN 15.2.2): an apt item whose click froze
    /// its candidates' origins reads them again through the wrapper's plan
    /// before anything runs. A difference ends it *origin changed since
    /// the click*, a plan that fails *not started*; nothing ran either way.
    async fn origin_prestart(&mut self) -> Result<Option<ItemRun>, Halt> {
        let Update::Apt { packages } = &self.plan.sections.update else {
            return Ok(None);
        };
        if self.plan.item.apt_origins.is_empty() {
            return Ok(None);
        }
        let packages = packages.clone();
        let r = self
            .desk_root("origin", Verb::AptPlan(packages.clone()), None)
            .await?;
        let planned = r.and_then(|r| {
            verb_ok(&r).map(|o| {
                (
                    o.origins.clone().unwrap_or_default(),
                    o.effect_set.clone().unwrap_or_default(),
                )
            })
        });
        // Review P317-C1: every card package the plan would install has a
        // frozen origin.
        if let Ok((_, effects)) = &planned
            && let Err(package) = ud_root_proto::origin::covered(
                &self.plan.item.apt_origins,
                &crate::driver::installing(&packages, effects),
            )
        {
            self.step(
                STEP_ORIGIN,
                json!({ "phase": "prestart", "covered": false, "package": package }),
            )?;
            return self
                .end(
                    crate::prestart::CHANGED_SINCE_CLICK,
                    &format!(
                        "changed since the click: {package} became upgradable after it and has \
                         no frozen origin; nothing was run"
                    ),
                    false,
                    false,
                    json!({}),
                )
                .map(Some);
        }
        let now = match planned.map(|(o, _)| o) {
            Ok(o) => o,
            Err(why) => {
                self.step(STEP_ORIGIN, json!({ "phase": "prestart", "error": why }))?;
                return self
                    .end(
                        crate::prestart::NOT_STARTED,
                        &format!("not started: the pre-start plan did not finish: {why}"),
                        false,
                        false,
                        json!({}),
                    )
                    .map(Some);
            }
        };
        let frozen = &self.plan.item.apt_origins;
        match ud_root_proto::origin::compare(frozen, &now) {
            Ok(()) => {
                let renewed: Vec<&str> = frozen
                    .iter()
                    .filter(|f| {
                        now.iter()
                            .any(|n| n.package == f.package && ud_root_proto::origin::renewed(f, n))
                    })
                    .map(|f| f.package.as_str())
                    .collect();
                self.step(
                    STEP_ORIGIN,
                    json!({ "phase": "prestart", "equivalent": true, "renewed": renewed }),
                )?;
                Ok(None)
            }
            Err((package, why)) => {
                self.step(
                    STEP_ORIGIN,
                    json!({ "phase": "prestart", "equivalent": false, "package": package, "why": why }),
                )?;
                self.end(
                    crate::driver::ORIGIN_CHANGED,
                    &format!("origin changed since the click: {package}: {why}; nothing was run"),
                    false,
                    false,
                    json!({}),
                )
                .map(Some)
            }
        }
    }

    /// DESIGN 15.2.8 step 5 (PLAN Task 33 Batch 1): the incident record,
    /// each part collected, failed or not attempted, within its time
    /// bounds, saved before anything restores. `Ok(Err(why))`: it could not
    /// be saved.
    async fn capture(
        &mut self,
        failures: &[String],
        update: &DriverReport,
    ) -> Result<Result<IncidentRecord, String>, Halt> {
        use ud_core::incident::Part;
        let started = self.now();
        self.capture_end = Some(started + chrono::Duration::seconds(CAPTURE_TOTAL_SECS));
        let item = self.plan.item;
        let mut halt = None;
        let mut r = IncidentRecord::new(
            &format!("inc-{}", self.run_id),
            (
                item.host_id.as_str(),
                self.plan.batch_id,
                item.item_id.as_str(),
                self.run_id,
            ),
            started,
        );
        r.put(Part::collected(
            "incident",
            json!({
                "id": r.incident_id, "host": item.host_id, "item": item.item_id,
                "batch": self.plan.batch_id, "run": self.run_id, "opened_by": "desk",
                "opened_at": started, "state": "captured",
            }),
        ));
        if let Some(sys) = item.system.clone() {
            let (removed, lost) = self.store().run_removals(self.run_id)?;
            let restore = if lost.is_empty() {
                "the kept packages, by the owner's Restore".to_owned()
            } else {
                format!(
                    "the kept packages, by the owner's Restore, which cannot bring back {}: \
                     removed during the run, outside what the backup covers",
                    lost.join(", ")
                )
            };
            r.put(Part::collected(
                "card",
                json!({
                    "record": item.record_id, "kind": "system",
                    "method": "apt-upgrade-system of the click's selected packages",
                    "restore": restore,
                    "removed": removed,
                    "not_restorable": lost,
                    "automatic_restore": false,
                    "origins": item.apt_origins,
                    "selected": sys.selection.selected, "excluded": sys.selection.excluded,
                    "restart": sys.restart, "tracked": sys.tracked,
                }),
            ));
            let (versions, stopped) = self.system_capture_versions(&sys).await?;
            r.put(versions_part(versions));
            if stopped.is_some() {
                halt = stopped;
            }
            self.capture_ledger(&mut r, failures, update);
            match self.system_capture_journal(&sys, started).await? {
                Ok(part) => r.put(part),
                Err((part, h)) => {
                    r.put(part);
                    halt = Some(h);
                }
            }
            return self.capture_rest(r, halt).await;
        }
        let mut card = json!({
            "record": item.record_id, "catalog_rev": item.catalog_rev,
            "card_sha256": item.card_sha256,
            "method": ud_core::update_row::method_text(self.plan.sections),
            "restore": ud_core::update_row::restore_text(self.plan.sections),
            "automatic_restore": true,
            "origins": item.apt_origins,
        });
        let (removed, lost) = self.store().run_removals(self.run_id)?;
        if !removed.is_empty() {
            card["removed"] = json!(removed);
            card["not_restorable"] = json!(lost);
        }
        r.put(Part::collected("card", card));
        // The version after the update, read as root, bounded.
        let after: Result<serde_json::Value, String> = match self.apt_package() {
            Some(_) if self.capture_over() => Err(CAPTURE_OVER.into()),
            Some(package) => {
                let until = self.capture_until();
                match self
                    .root_installed("capture-version", &package, until)
                    .await
                {
                    Ok(Ok(v)) => Ok(json!(v)),
                    Ok(Err(why)) => Err(why),
                    Err(h @ Halt::Store(_)) => return Err(h),
                    Err(h) => {
                        halt = Some(h);
                        Err("the read did not end: the run is uncertain or stopped".into())
                    }
                }
            }
            None => Err(NO_APT_PACKAGE.into()),
        };
        let mut versions = json!({
            "before": item.installed.version,
            "target": item.target_version,
            "pre_run_candidate": item.apt_origins.iter()
                .map(|o| json!({ "package": o.package, "version": o.version }))
                .collect::<Vec<_>>(),
        });
        match &after {
            Ok(v) => versions["after_update"] = v.clone(),
            Err(why) if why == NO_APT_PACKAGE || why == CAPTURE_OVER => {
                versions["after_update_not_attempted"] = json!(why);
            }
            Err(why) => versions["after_update_error"] = json!(why),
        }
        r.put(versions_part(versions));
        self.capture_ledger(&mut r, failures, update);
        // The journal of the health unit, since the run started.
        let unit = self.root_unit();
        let since = self
            .store()
            .run(self.run_id)?
            .and_then(|x| x.started_at)
            .unwrap_or(started)
            .timestamp()
            .max(1);
        match unit {
            None => r.put(Part::not_attempted(
                "journal",
                "the card names no system health unit",
            )),
            Some(_) if self.capture_over() => r.put(Part::not_attempted("journal", CAPTURE_OVER)),
            Some(unit) => {
                let verb = Verb::JournalRead {
                    unit: unit.clone(),
                    since,
                };
                let until = self.capture_until();
                match self.desk_root("capture-journal", verb, until).await {
                    Ok(Ok(res)) => match verb_ok(&res).map(|o| o.journal.clone()) {
                        Ok(Some(j)) => {
                            let text = self.shown(&j.text, ud_root_proto::MAX_JOURNAL_BYTES);
                            r.put(
                                Part::collected(
                                    "journal",
                                    json!({ "unit": j.unit, "since": j.since, "text": text }),
                                )
                                .text(!j.cut),
                            );
                        }
                        Ok(None) => r.put(Part::failed(
                            "journal",
                            "the wrapper's read returned no text",
                        )),
                        Err(why) => r.put(Part::failed("journal", &why)),
                    },
                    Ok(Err(why)) => r.put(Part::failed("journal", &why)),
                    Err(Halt::Uncertain(why)) => {
                        r.put(Part::failed("journal", &format!("uncertain: {why}")));
                        halt = Some(Halt::Uncertain(why));
                    }
                    Err(Halt::Stopped) => {
                        r.put(Part::failed("journal", "the owner stopped the item"));
                        halt = Some(Halt::Stopped);
                    }
                    Err(h @ Halt::Store(_)) => return Err(h),
                }
            }
        }
        self.capture_rest(r, halt).await
    }

    async fn system_capture_versions(
        &mut self,
        sys: &ud_core::click::SystemClick,
    ) -> Result<(serde_json::Value, Option<Halt>), Halt> {
        let vector = self.store().system_vector(sys.selection.vector)?;
        let before: BTreeMap<String, Option<String>> = sys
            .selection
            .selected
            .iter()
            .map(|(p, _)| {
                (
                    p.clone(),
                    vector
                        .as_ref()
                        .and_then(|v| v.vector.get(p))
                        .map(|x| x.installed.clone()),
                )
            })
            .chain(
                sys.selection
                    .excluded
                    .iter()
                    .map(|(p, v)| (p.clone(), Some(v.clone()))),
            )
            .collect();
        let effects = self.system_effects()?;
        let mut names: Vec<String> = before
            .keys()
            .cloned()
            .chain(effects.iter().map(|e| e.package.clone()))
            .collect();
        names.sort();
        names.dedup();
        let mut versions = json!({
            "before": before,
            "target": sys.selection.selected,
            "effect_set": effects,
        });
        if self.capture_over() {
            versions["after_update_not_attempted"] = json!(CAPTURE_OVER);
            return Ok((versions, None));
        }
        let until = self.capture_until();
        match self.read_dpkg_until("capture-version", &names, until).await {
            Ok(Ok(read)) => {
                let after: BTreeMap<String, serde_json::Value> = read
                    .into_iter()
                    .map(|(p, x)| {
                        (
                            p,
                            match x {
                                Some((v, st)) => json!({ "version": v, "status": st }),
                                None => json!(null),
                            },
                        )
                    })
                    .collect();
                versions["after_update"] = json!(after);
            }
            Ok(Err(why)) => versions["after_update_error"] = json!(why),
            Err(h @ Halt::Store(_)) => return Err(h),
            Err(h) => {
                versions["after_update_error"] =
                    json!("the read did not end: the run is uncertain or stopped");
                return Ok((versions, Some(h)));
            }
        }
        Ok((versions, None))
    }

    async fn system_capture_journal(
        &mut self,
        sys: &ud_core::click::SystemClick,
        started: DateTime<Utc>,
    ) -> Result<Result<ud_core::incident::Part, (ud_core::incident::Part, Halt)>, Halt> {
        use ud_core::incident::Part;
        let units = self.journal_order(sys)?;
        if units.is_empty() {
            return Ok(Ok(Part::not_attempted(
                "journal",
                "no tracked item on the host names a health unit",
            )));
        }
        let since = self
            .store()
            .run(self.run_id)?
            .and_then(|x| x.started_at)
            .unwrap_or(started)
            .timestamp()
            .max(1);
        let mut read = Vec::new();
        let mut whole = true;
        let mut failed = Vec::new();
        let mut omitted: Vec<String> = units.iter().skip(CAPTURE_JOURNAL_UNITS).cloned().collect();
        for (i, unit) in units.iter().take(CAPTURE_JOURNAL_UNITS).enumerate() {
            if self.capture_over() {
                let mut left: Vec<String> =
                    units[i..units.len().min(CAPTURE_JOURNAL_UNITS)].to_vec();
                left.append(&mut omitted);
                omitted = left;
                break;
            }
            let verb = Verb::JournalRead {
                unit: unit.clone(),
                since,
            };
            let until = self.capture_until();
            match self.desk_root("capture-journal", verb, until).await {
                Ok(Ok(res)) => match verb_ok(&res).map(|o| o.journal.clone()) {
                    Ok(Some(j)) => {
                        whole &= !j.cut;
                        let text = self.shown(&j.text, ud_root_proto::MAX_JOURNAL_BYTES);
                        read.push(json!({ "unit": j.unit, "since": j.since, "text": text }));
                    }
                    Ok(None) => failed.push(format!("{unit}: the wrapper's read returned no text")),
                    Err(why) => failed.push(format!("{unit}: {why}")),
                },
                Ok(Err(why)) => failed.push(format!("{unit}: {why}")),
                Err(h @ Halt::Store(_)) => return Err(h),
                Err(h) => {
                    let part = Part {
                        data: json!({ "units": read }),
                        ..Part::failed("journal", "the item was stopped or became uncertain")
                    };
                    return Ok(Err((part, h)));
                }
            }
        }
        let data = json!({ "units": read, "omitted": omitted });
        Ok(Ok(if !failed.is_empty() {
            Part {
                data,
                ..Part::failed("journal", &failed.join("; "))
            }
        } else if read.is_empty() {
            Part {
                data,
                ..Part::not_attempted("journal", CAPTURE_OVER)
            }
        } else {
            Part::collected("journal", data).text(whole && omitted.is_empty())
        }))
    }

    fn journal_order(&self, sys: &ud_core::click::SystemClick) -> Result<Vec<String>, Halt> {
        let failed: BTreeSet<String> = self
            .store()
            .run_steps(self.run_id)?
            .iter()
            .rev()
            .filter(|s| s.kind == ud_store::STEP_VERIFY)
            .filter_map(|s| serde_json::from_str::<serde_json::Value>(&s.detail_json).ok())
            .find(|v| v["expect"].get("system_vector").is_some())
            .and_then(|v| v["tracked"].as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter(|x| x["ok"] != true)
            .filter_map(|x| x["record"].as_str().map(str::to_owned))
            .collect();
        let mut units: Vec<(u8, String)> = sys
            .tracked
            .iter()
            .filter_map(|t| {
                let unit = t.unit.clone()?;
                let rank = if failed.contains(&t.record_id) {
                    0
                } else if sys.restart.contains(&unit) {
                    1
                } else {
                    2
                };
                Some((rank, unit))
            })
            .collect();
        units.sort();
        let mut seen = BTreeSet::new();
        Ok(units
            .into_iter()
            .filter(|(_, u)| seen.insert(u.clone()))
            .map(|(_, u)| u)
            .collect())
    }

    fn capture_ledger(&self, r: &mut IncidentRecord, failures: &[String], update: &DriverReport) {
        use ud_core::incident::Part;
        // The ledger: every command, bounded.
        match self.store().run_commands(self.run_id) {
            Ok(cmds) => {
                let mut whole = true;
                let log: Vec<serde_json::Value> = cmds
                    .iter()
                    .map(|c| {
                        let result = c.result_json.as_deref().unwrap_or("");
                        let shown = self.shown(result, CAPTURE_COMMAND_BYTES);
                        whole &= result.len() <= CAPTURE_COMMAND_BYTES;
                        json!({
                            "call": c.tool_call_id, "request": self.shown(&c.request_json, 2048),
                            "state": c.state, "admitted_at": c.admitted_at,
                            "finished_at": c.finished_at, "result": shown,
                        })
                    })
                    .collect();
                r.put(
                    Part::collected("update_log", json!({ "commands": log, "driver": update }))
                        .text(whole),
                );
            }
            Err(e) => r.put(Part::failed("update_log", &e.to_string())),
        }
        r.put(Part::collected(
            "health",
            json!({ "after_update": failures }),
        ));
    }

    async fn capture_rest(
        &mut self,
        mut r: IncidentRecord,
        mut halt: Option<Halt>,
    ) -> Result<Result<IncidentRecord, String>, Halt> {
        use ud_core::incident::Part;
        let item = self.plan.item;
        let checks = self
            .store()
            .run_steps(self.run_id)?
            .iter()
            .filter(|s| s.kind == ud_store::STEP_BACKUP)
            .filter_map(|s| serde_json::from_str::<serde_json::Value>(&s.detail_json).ok())
            .find(|v| v["phase"] == "checks");
        r.put(Part::collected(
            "backups",
            json!({
                "covered": self.covered.as_ref().map(StoredCovered::of),
                "checks_when_taken": checks.unwrap_or_else(|| {
                    json!("no check was recorded before the backup: the item names none the \
                           desk reads")
                }),
            }),
        ));
        // PLAN Task 33 Batch 2: the host part, through the wrapper's
        // `host-facts`, with the wrapper as enrolled.
        if item.wrapper.is_none() {
            r.put(Part {
                data: json!({ "wrapper": item.wrapper }),
                ..Part::not_attempted("host", "the host has no root wrapper to read it")
            });
        } else if halt.is_some() {
            r.put(Part {
                data: json!({ "wrapper": item.wrapper }),
                ..Part::not_attempted("host", "the item was stopped or became uncertain first")
            });
        } else if self.capture_over() {
            r.put(Part {
                data: json!({ "wrapper": item.wrapper }),
                ..Part::not_attempted("host", CAPTURE_OVER)
            });
        } else {
            let until = self.capture_until();
            match self.desk_root("capture-host", Verb::HostFacts, until).await {
                Ok(Ok(res)) => match verb_ok(&res).map(|o| o.host.clone()) {
                    Ok(Some(h)) => {
                        let complete = !h.os_release.as_ref().is_some_and(|t| t.cut)
                            && !h.dpkg_audit.as_ref().is_some_and(|t| t.cut);
                        let os = h
                            .os_release
                            .as_ref()
                            .map(|t| self.shown(&t.text, ud_root_proto::MAX_HOST_FACT_BYTES));
                        let audit = h
                            .dpkg_audit
                            .as_ref()
                            .map(|t| self.shown(&t.text, ud_root_proto::MAX_HOST_FACT_BYTES));
                        let data = json!({
                            "wrapper": item.wrapper,
                            "os_release": os,
                            "kernel": h.kernel,
                            "boot_id": h.boot_id,
                            "root_free_bytes": h.root_free_bytes,
                            "var_free_bytes": h.var_free_bytes,
                            "dpkg_audit": audit,
                            "failed": h.failed,
                        });
                        // Review P320-C7: a fact not collected makes the
                        // part failed, naming each with its reason; the
                        // facts collected are kept.
                        if h.failed.is_empty() {
                            r.put(Part::collected("host", data).text(complete));
                        } else {
                            let why = h
                                .failed
                                .iter()
                                .map(|f| format!("{}: {}", f.fact, self.shown(&f.reason, 256)))
                                .collect::<Vec<_>>()
                                .join("; ");
                            r.put(
                                Part {
                                    data,
                                    ..Part::failed("host", &format!("not collected: {why}"))
                                }
                                .text(complete),
                            );
                        }
                    }
                    Ok(None) => r.put(Part::failed("host", "the wrapper's read returned no facts")),
                    Err(why) => r.put(Part::failed("host", &why)),
                },
                Ok(Err(why)) => r.put(Part::failed("host", &why)),
                Err(Halt::Uncertain(why)) => {
                    r.put(Part::failed("host", &format!("uncertain: {why}")));
                    halt = Some(Halt::Uncertain(why));
                }
                Err(Halt::Stopped) => {
                    r.put(Part::failed("host", "the owner stopped the item"));
                    halt = Some(Halt::Stopped);
                }
                Err(h @ Halt::Store(_)) => return Err(h),
            }
        }
        let saved = serde_json::to_string(&r)
            .map_err(|e| e.to_string())
            .and_then(|j| {
                self.store()
                    .save_incident(&r.incident_id, self.run_id, &j, self.now())
                    .map_err(|e| e.to_string())
            });
        if let Err(why) = saved {
            return Ok(Err(why));
        }
        let parts: Vec<serde_json::Value> = r
            .parts
            .iter()
            .map(|p| json!({ "part": p.name, "state": p.state, "reason": p.reason }))
            .collect();
        self.step(
            STEP_CAPTURE,
            json!({ "phase": "saved", "incident": r.incident_id, "partial": r.partial(), "parts": parts }),
        )?;
        if let Some(h) = halt {
            return Err(h);
        }
        Ok(Ok(r))
    }

    /// The end of one capture source's window.
    fn capture_until(&self) -> Option<DateTime<Utc>> {
        let own = self.now() + chrono::Duration::seconds(CAPTURE_SOURCE_SECS);
        Some(self.capture_end.map_or(own, |end| own.min(end)))
    }

    fn capture_over(&self) -> bool {
        self.capture_end.is_some_and(|end| {
            !ud_adapters::root::go_in_time(self.now(), self.capture_until().unwrap_or(end).min(end))
        })
    }

    /// The incident record made final with how the restore ended.
    fn finish_capture(
        &self,
        mut r: IncidentRecord,
        state: &str,
        detail: &str,
    ) -> Result<(), StoreError> {
        r.state = state.to_owned();
        if let Some(p) = r.parts.iter_mut().find(|p| p.name == "versions") {
            p.data["after_restore"] = json!({ "state": state, "detail": detail });
        }
        if let Some(p) = r.parts.iter_mut().find(|p| p.name == "health") {
            p.data["after_restore"] = json!(state == "restored");
        }
        let j = serde_json::to_string(&r).map_err(|e| StoreError::Invalid(e.to_string()))?;
        if !self.store().finish_incident(self.run_id, &j, self.now())? {
            self.step(STEP_CAPTURE, json!({ "phase": "not_finished" }))?;
        }
        Ok(())
    }

    async fn beyond(
        &self,
        before: Option<BTreeMap<String, String>>,
    ) -> Result<Vec<String>, StoreError> {
        let after = self.inventory("after").await?;
        self.beyond_of(before, after, &[])
    }

    fn beyond_of(
        &self,
        before: Option<BTreeMap<String, String>>,
        after: Option<BTreeMap<String, String>>,
        found: &[String],
    ) -> Result<Vec<String>, StoreError> {
        let Some(before) = before else {
            if matches!(self.plan.sections.update, Update::Apt { .. }) {
                self.step(
                    STEP_BEYOND_BACKUP,
                    json!({ "unknown": "the inventory before the run was not read" }),
                )?;
            }
            return Ok(Vec::new());
        };
        let Some(after) = after else {
            self.step(
                STEP_BEYOND_BACKUP,
                json!({ "unknown": "the inventory after the run was not read" }),
            )?;
            return Ok(Vec::new());
        };
        let list = beyond_backup(&before, &after, self.covered.as_ref());
        if !found.is_empty() {
            self.step(
                STEP_BEYOND_BACKUP,
                json!({ "changed": list, "found_installed": found_note(found) }),
            )?;
        } else if !list.is_empty() {
            self.step(STEP_BEYOND_BACKUP, json!({ "changed": list }))?;
        }
        Ok(list)
    }

    async fn closing_inventory(
        &mut self,
        before: Option<&BTreeMap<String, String>>,
    ) -> Result<Closing, Halt> {
        let after = self.inventory("after").await?;
        let Some(now) = &after else {
            return Ok(Closing::Passed(Closed {
                after,
                found: Vec::new(),
            }));
        };
        let start: BTreeSet<String> = match self.installed_before()? {
            Some(set) => set,
            None => before
                .into_iter()
                .flatten()
                .filter(|(_, v)| inventory_on_disk(v))
                .map(|(p, _)| p.clone())
                .collect(),
        };
        let gone: Vec<String> = start
            .iter()
            .filter(|p| !now.get(*p).is_some_and(|v| inventory_on_disk(v)))
            .cloned()
            .collect();
        if gone.is_empty() {
            return Ok(Closing::Passed(Closed {
                after,
                found: Vec::new(),
            }));
        }
        self.step(
            STEP_INVENTORY,
            json!({ "when": "after", "closing": true, "reported_gone": gone }),
        )?;
        let started = self.d.cmd.clock.monotonic();
        let until = self.now() + chrono::Duration::seconds(LAST_LOOK_SECS);
        let mut unavailable: Vec<String> = Vec::new();
        let mut found: Vec<String> = Vec::new();
        let mut removed: Vec<String> = Vec::new();
        if self.plan.item.system.is_some() {
            match self
                .read_installed_set("closing-installed-set", Some(until))
                .await?
            {
                Ok(set) => {
                    removed = ud_core::system::removed(&start, &set);
                    found.extend(gone.iter().filter(|p| !removed.contains(p)).cloned());
                }
                Err(why) => unavailable.push(why),
            }
        } else {
            let (readable, outside): (Vec<String>, Vec<String>) =
                gone.iter().cloned().partition(|p| self.may_read_package(p));
            if !outside.is_empty() {
                unavailable.push(format!(
                    "{} cannot be read as root in this run",
                    outside.join(", ")
                ));
            }
            for chunk in readable.chunks(ud_root_proto::verb::MAX_LIST) {
                let (read, rest) = self
                    .read_dpkg_partial("closing-check", chunk, Some(until), false)
                    .await?;
                let mut off = Vec::new();
                for (p, x) in read {
                    if x.is_some_and(|(_, st)| ud_core::system::status_on_disk(&st)) {
                        found.push(p);
                    } else {
                        off.push(p);
                    }
                }
                self.record_removed(&off)?;
                removed.extend(off);
                if let Some(why) = rest {
                    unavailable.push(why);
                    break;
                }
            }
        }
        let late = self.late(until, started);
        if late {
            unavailable.push(format!("the root read {LATE_EVIDENCE}"));
        }
        self.step(
            STEP_INVENTORY,
            json!({
                "when": "after",
                "closing": true,
                "reported_gone": gone,
                "removed": removed,
                "found_installed": found,
                "unavailable": unavailable,
            }),
        )?;
        if removed.is_empty() && unavailable.is_empty() {
            return Ok(Closing::Passed(Closed { after, found }));
        }
        let mut failures: Vec<String> = Vec::new();
        if !late {
            failures.extend(removed.iter().map(|p| {
                format!(
                    "before the verdict: {p} is no longer installed: it was when the run began \
                     (read again as root)"
                )
            }));
        }
        let unconfirmed: Vec<String> = gone
            .iter()
            .filter(|p| late || !(removed.contains(p) || found.contains(p)))
            .cloned()
            .collect();
        if !unavailable.is_empty() {
            failures.push(format!(
                "before the verdict, the account's inventory reported {} gone, and that could \
                 not be confirmed as root: {}",
                unconfirmed.join(", "),
                unavailable.join("; ")
            ));
        }
        self.step(
            STEP_VERIFY,
            json!({
                "expect": { "closing_inventory": true },
                "passed": false,
                "failures": failures,
                "removed": self.store().run_removals(self.run_id)?.0,
            }),
        )?;
        Ok(Closing::Failed(failures))
    }

    fn may_read_package(&self, p: &str) -> bool {
        self.covered
            .as_ref()
            .is_some_and(|c| c.packages.contains_key(p))
            || matches!(&self.plan.sections.update, Update::Apt { packages } if packages.iter().any(|x| x == p))
    }

    async fn end_lost(
        &mut self,
        failures: &[String],
        update_report: &DriverReport,
        before: Option<BTreeMap<String, String>>,
    ) -> Result<ItemRun, Halt> {
        let broke = failures.join("; ");
        let (_, lost) = self.store().run_removals(self.run_id)?;
        let mut detail = format!(
            "verification failed ({broke}); not restored: a change outside the run is the \
             owner's to decide"
        );
        if !lost.is_empty() {
            detail.push_str(&format!(
                "; Restore cannot bring back {}: removed during the run, outside what the backup \
                 covers",
                lost.join(", ")
            ));
        }
        let report = json!({ "update": update_report, "failures": failures });
        match self.capture(failures, update_report).await? {
            Ok(r) => self.finish_capture(r, "not_restored", &detail)?,
            Err(why) => {
                let reason = format!(
                    "verification failed ({broke}); the incident record could not be saved \
                     ({why})"
                );
                self.step(STEP_CAPTURE, json!({ "phase": "not_saved", "error": why }))?;
                self.store()
                    .run_uncertain(self.run_id, &reason, self.now())?;
                return Err(Halt::Uncertain(reason));
            }
        }
        self.step(STEP_RESTORE, json!({ "phase": "not_sent", "lost": broke }))?;
        self.finish_quarantined(&detail, before, report).await
    }

    async fn finish(
        &mut self,
        outcome: &str,
        detail: &str,
        before: Option<BTreeMap<String, String>>,
        report: serde_json::Value,
    ) -> Result<ItemRun, Halt> {
        self.check_run()?;
        let beyond = self.beyond(before).await?;
        let detail = with_beyond(detail, &beyond);
        // The end yields to a Stop stored meanwhile (review P205-C3).
        self.end(outcome, &detail, false, false, report)
    }

    async fn finish_closed(
        &mut self,
        outcome: &str,
        detail: &str,
        before: Option<BTreeMap<String, String>>,
        closed: Closed,
        report: serde_json::Value,
    ) -> Result<ItemRun, Halt> {
        self.check_run()?;
        let beyond = self.beyond_of(before, closed.after, &closed.found)?;
        let mut detail = with_beyond(detail, &beyond);
        if !closed.found.is_empty() {
            detail.push_str("; ");
            detail.push_str(&found_note(&closed.found));
        }
        self.end(outcome, &detail, false, false, report)
    }

    async fn finish_quarantined(
        &mut self,
        detail: &str,
        before: Option<BTreeMap<String, String>>,
        report: serde_json::Value,
    ) -> Result<ItemRun, Halt> {
        let beyond = self.beyond(before).await?;
        let detail = with_beyond(detail, &beyond);
        self.end(FAILED_NOT_RESTORED, &detail, true, true, report)
    }

    /// Records the report and ends the run, its lock released or, when
    /// `quarantine`, kept quarantined, in one transaction with the stored
    /// Stop (review P205-C3): an end that would release the lock yields to
    /// a Stop stored before it commits ([`Halt::Stopped`]: the stopped
    /// path, which quarantines once the host may have changed). An end
    /// that quarantines (*failed, not restored*; *backup failed, service
    /// not restarted*) keeps its outcome, which says more than *stopped*,
    /// and holds the lock for the owner either way (**designer's call**).
    fn end(
        &self,
        outcome: &str,
        detail: &str,
        quarantine: bool,
        host_unknown: bool,
        report: serde_json::Value,
    ) -> Result<ItemRun, Halt> {
        let noted = self.with_coverage_note(detail);
        let detail = noted.as_str();
        // Owner decision 49: a result resting on the account's own
        // evidence says so.
        let labelled;
        let detail = match self.account_evidence() {
            Some(label) => {
                labelled = format!("{detail} ({label})");
                labelled.as_str()
            }
            None => detail,
        };
        // Review P329 (the advisor's sweep): once a mismatch was seen the
        // lock is never released by this end, whatever ends the run.
        let quarantine = quarantine || self.mismatch.is_some();
        let host_unknown = host_unknown || self.mismatch.is_some();
        // Review P329's ruling (a), the follow-up: a fallback the transport
        // noted goes on the record, and its label on this end, as the
        // evidence label does (and on every later end of the run).
        crate::transport_events::record(self.store(), &self.tx, self.run_id, None, self.now())?;
        let fell_back = self
            .store()
            .run_steps(self.run_id)?
            .iter()
            .any(|s| s.kind == ud_store::STEP_TRANSPORT);
        let with_transport;
        let detail = if fell_back && !detail.contains(ud_store::TRANSPORT_LABEL) {
            with_transport = format!("{detail} ({})", ud_store::TRANSPORT_LABEL);
            with_transport.as_str()
        } else {
            detail
        };
        let report = json!({ "outcome": outcome, "detail": detail, "steps": report });
        match self.store().conclude_run(
            self.run_id,
            outcome,
            detail,
            &report.to_string(),
            quarantine,
            !quarantine,
            self.now(),
        )? {
            RunConclusion::Ended => Ok(ItemRun {
                run_id: self.run_id.to_owned(),
                outcome: ItemOutcome::Ended {
                    outcome: outcome.to_owned(),
                    detail: detail.to_owned(),
                },
                host_unknown,
            }),
            RunConclusion::Stopped => Err(Halt::Stopped),
            RunConclusion::NotEnded => {
                self.check_run()?;
                Err(Halt::Store(StoreError::Invalid(format!(
                    "the run {} could not be ended",
                    self.run_id
                ))))
            }
        }
    }

    fn with_coverage_note(&self, detail: &str) -> String {
        match &self.coverage_note {
            Some(n) if !detail.contains(n.as_str()) => format!("{detail}; {n}"),
            _ => detail.to_owned(),
        }
    }

    /// The owner's Stop, as met between steps, by a refused command, by
    /// the watcher of a driver's step, or by the end of the run (review
    /// P205-C3). Before anything could change the host: *stopped*, the
    /// lock released. After: *stopped after change*, the lock quarantined,
    /// and the host left unknown to this batch and any later pass over it
    /// (review P205-C5).
    fn stopped(&self) -> Result<ItemRun, StoreError> {
        let (outcome, detail, quarantine) = if self.touched {
            (
                STOPPED_AFTER_CHANGE,
                "the owner stopped the item after the host may have changed; it was not \
                 restored, and its lock stays quarantined until the owner decides",
                true,
            )
        } else {
            (
                STOPPED,
                "the owner stopped the item before anything changed",
                false,
            )
        };
        let noted = self.with_coverage_note(detail);
        let detail = noted.as_str();
        // Review P233's note: a stopped item on a labelled path says so.
        let labelled;
        let detail = match self.account_evidence() {
            Some(label) => {
                labelled = format!("{detail} ({label})");
                labelled.as_str()
            }
            None => detail,
        };
        if let Some(run) = self.store().run(self.run_id)?
            && run.state == ud_store::RUN_RUNNING
        {
            self.store().record_run_step(
                self.run_id,
                STEP_STOPPED,
                &json!({ "touched": self.touched }).to_string(),
                self.now(),
            )?;
        }
        let report = json!({
            "outcome": outcome,
            "detail": detail,
            "steps": { "stopped": true, "touched": self.touched },
        });
        let ended = self.store().conclude_run(
            self.run_id,
            outcome,
            detail,
            &report.to_string(),
            quarantine,
            false,
            self.now(),
        )?;
        if ended != RunConclusion::Ended && self.store().run_is_uncertain(self.run_id)? {
            if let Some(label) = self.account_evidence() {
                self.store().note_uncertain_run(self.run_id, &label)?;
            }
            return Ok(self.uncertain_run(
                self.store()
                    .run(self.run_id)?
                    .and_then(|r| r.detail)
                    .unwrap_or_default(),
            ));
        }
        if ended != RunConclusion::Ended {
            return Err(StoreError::Invalid(format!(
                "the stopped run {} could not be ended",
                self.run_id
            )));
        }
        Ok(ItemRun {
            run_id: self.run_id.to_owned(),
            outcome: ItemOutcome::Ended {
                outcome: outcome.to_owned(),
                detail: detail.to_owned(),
            },
            host_unknown: quarantine,
        })
    }

    fn uncertain_run(&self, reason: String) -> ItemRun {
        ItemRun {
            run_id: self.run_id.to_owned(),
            outcome: ItemOutcome::Uncertain { reason },
            host_unknown: true,
        }
    }
}

/// A container item's *compose* check across one verification (PLAN Task
/// 28 Part B2c; DESIGN 14.13).
struct ComposeWatch {
    file: String,
    services: Vec<String>,
    /// After the update or a fix: the card's repository and the click's
    /// target digest, which Docker must record for the image each
    /// reference names (review P225-C1); or why there is none.
    target: Result<(String, String), String>,
    /// A restore's confirmation: the images the run's backup kept; `None`
    /// after the update or a fix (the image each reference names now).
    kept: Option<Vec<ud_root_proto::CoveredImage>>,
    /// The containers of the window's first sample.
    baseline: Option<Vec<verify::ContainerIdentity>>,
    /// A sample showed a container replaced, restarted, stopped, missing
    /// or new, or could not be read: the check has failed.
    broken: bool,
}

/// The snapshot's destination as the `http` fetch reaches it, as an
/// address (a local host's: the loopback, as the fetch's **designer's
/// call**); `None` for a name.
fn destination_ip(d: &Destination) -> Option<std::net::IpAddr> {
    match d {
        Destination::Local => Some(std::net::IpAddr::from([127, 0, 0, 1])),
        Destination::Ssh { address, .. } => address.parse().ok(),
    }
}

/// The most of one driver text (a command line, Pi's summary) the run's
/// record keeps (**designer's call**); the ledger keeps the command whole.
pub const RECORD_TEXT_LIMIT: usize = 4096;

/// `s` cut to at most `limit` bytes, on a character boundary.
fn bounded(s: &str, limit: usize) -> String {
    if s.len() <= limit {
        return s.to_owned();
    }
    let mut end = limit;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_owned()
}

fn inventory_on_disk(line: &str) -> bool {
    line.split("; ").any(|e| {
        e.rsplit(' ')
            .next()
            .is_some_and(ud_core::system::status_on_disk)
    })
}

fn found_note(found: &[String]) -> String {
    format!(
        "the account's inventory reported {} gone, and the root read found {} installed",
        found.join(", "),
        if found.len() == 1 { "it" } else { "them" }
    )
}

fn with_beyond(detail: &str, beyond: &[String]) -> String {
    if beyond.is_empty() {
        detail.to_owned()
    } else {
        format!("{detail}; changed beyond the backup: {}", beyond.join(", "))
    }
}

/// Runs one clicked item whose run is *running* (taken up by
/// [`crate::prestart::take_item`]) through the steps of DESIGN 14.5 (see
/// the module's comment), with `driver` choosing the update's commands.
pub async fn run_item<D: UpdateDriver + ?Sized>(
    d: &RunDeps<'_>,
    plan: &ItemPlan<'_>,
    run_id: &str,
    driver: &mut D,
) -> Result<ItemRun, StoreError> {
    run_item_confirming(d, plan, run_id, driver, false).await
}

/// As [`run_item_confirming`], for an item the pre-start check took up
/// after accepting the recorded machine id `machine` for its account
/// ([`Taken::Started`]): the run's first identity check must find it still
/// recorded.
pub async fn run_item_taken<D: UpdateDriver + ?Sized>(
    d: &RunDeps<'_>,
    plan: &ItemPlan<'_>,
    run_id: &str,
    driver: &mut D,
    confirm_up_to_date: bool,
    machine: Option<String>,
) -> Result<ItemRun, StoreError> {
    let mut tools = Desk::new(d, plan, run_id);
    tools.taken_machine = machine;
    drive_tools(&mut tools, driver, confirm_up_to_date, run_id).await
}

/// As [`run_item`]; `confirm_up_to_date` (review P226): the pre-start
/// check found a system item at the target by the account's read alone
/// ([`Taken::Started`]), so the run first confirms it through the root
/// wrapper, ending *already up to date* only on the sealed root read.
pub async fn run_item_confirming<D: UpdateDriver + ?Sized>(
    d: &RunDeps<'_>,
    plan: &ItemPlan<'_>,
    run_id: &str,
    driver: &mut D,
    confirm_up_to_date: bool,
) -> Result<ItemRun, StoreError> {
    let mut tools = Desk::new(d, plan, run_id);
    drive_tools(&mut tools, driver, confirm_up_to_date, run_id).await
}

async fn drive_tools<D: UpdateDriver + ?Sized>(
    tools: &mut Desk<'_>,
    driver: &mut D,
    confirm_up_to_date: bool,
    run_id: &str,
) -> Result<ItemRun, StoreError> {
    match tools.drive(driver, confirm_up_to_date).await {
        Ok(r) => Ok(r),
        Err(Halt::Store(e)) => Err(e),
        Err(Halt::Uncertain(reason)) => {
            // Review P233's note: an uncertain user-level item on a path
            // resting on the account's evidence still says so.
            let reason = match tools.account_evidence() {
                Some(label) => {
                    tools.d.cmd.store.note_uncertain_run(run_id, &label)?;
                    format!("{reason} ({label})")
                }
                None => reason,
            };
            Ok(tools.uncertain_run(reason))
        }
        Err(Halt::Stopped) => tools.stopped(),
    }
}

/// Drives the owner's Restore of run `run_id`, which the store reopened
/// for recovery `recovery` ([`ud_store::Store::take_over`]; PLAN Task 33
/// Batch 2). As [`run_item_confirming`], an uncertain end or a Stop ends it
/// as any run's.
pub async fn recover_item(
    d: &RunDeps<'_>,
    plan: &ItemPlan<'_>,
    run_id: &str,
    recovery: i64,
) -> Result<ItemRun, StoreError> {
    let mut tools = Desk::new(d, plan, run_id);
    tools.recovery = recovery;
    // Review P320-C3: recovery inherits the quarantined run's unresolved
    // host before its first Stop check: a Stop at any point ends it
    // *stopped after change*, its lock quarantined again, never released.
    // Only a confirmed restore, or the owner's Accept, releases it. A
    // Restore from the row (PLAN Task 33 Batch 3) reopens a run that left
    // the host as it updated it: nothing is unresolved until the restore
    // itself begins.
    tools.row_restore = d.cmd.store.row_recovery(run_id, recovery)?;
    tools.touched = !tools.row_restore;
    match tools.recover().await {
        Ok(r) => Ok(r),
        Err(Halt::Store(e)) => Err(e),
        Err(Halt::Uncertain(reason)) => {
            let reason = match &tools.coverage_note {
                Some(n) => {
                    tools.d.cmd.store.note_uncertain_run(run_id, n)?;
                    format!("{reason} ({n})")
                }
                None => reason,
            };
            Ok(tools.uncertain_run(reason))
        }
        // Review P325-C6: a Restore from the row stopped before anything
        // changed keeps the run as its update ended it.
        Err(Halt::Stopped) if tools.row_restore && !tools.touched => tools
            .unchanged("stopped", "the owner stopped it before anything changed")
            .map_err(|h| match h {
                Halt::Store(e) => e,
                _ => StoreError::Invalid("the stopped recovery could not end".into()),
            }),
        Err(Halt::Stopped) => tools.stopped(),
    }
}

/// Whether `run` leaves its host in a state the desk does not know: it is
/// uncertain, or ended *failed, not restored* or *stopped after change*
/// (the predicate of [`ItemRun::host_unknown`], read from the store; review
/// P205-C5). The caller that dispatches a batch reads it too (PLAN Task 28
/// Part C2).
pub fn leaves_host_unknown(run: &ud_store::RunRow) -> bool {
    run.state == ud_store::RUN_UNCERTAIN
        || matches!(
            run.outcome.as_deref(),
            Some(FAILED_NOT_RESTORED | STOPPED_AFTER_CHANGE)
        )
}

/// Whether an item of `items` (the batch's) on `item`'s host ended *failed,
/// not restored* or *stopped after change*, or is uncertain: the same
/// predicate as [`ItemRun::host_unknown`], read from the store, so a caller
/// that takes up a waiting item again, or a desk that restarted, skips it
/// as the first pass would have (review P205-C5).
fn host_left_unknown(
    store: &Store,
    items: &[BatchItem<'_>],
    item: &ClickItem,
) -> Result<bool, StoreError> {
    for other in items
        .iter()
        .filter(|o| o.plan.item.host_id == item.host_id && o.plan.item.item_id != item.item_id)
    {
        if let Some(r) = store.item_run(other.plan.batch_id, &other.plan.item.item_id)?
            && leaves_host_unknown(&r)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// One item of a batch, as [`run_batch`] takes it up.
pub struct BatchItem<'a> {
    pub plan: ItemPlan<'a>,
    /// From the snapshot card: the resources recorded with the run.
    pub locks: &'a ItemLocks,
    pub scheme: Scheme,
    /// The wrapper's identity check before the start, when the item uses
    /// the root wrapper.
    pub probe: Option<&'a dyn ProbeSigner>,
}

/// What became of one item of a batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BatchEntry {
    /// It started and ran: how.
    Ran(ItemRun),
    /// Taken up but not started (Part A's pre-start outcomes).
    NotStarted {
        run_id: String,
        outcome: String,
        detail: String,
    },
    /// Its lock is held, or quarantined, by another item: nothing changed;
    /// the caller takes it up again later.
    Waiting { resource: String, quarantined: bool },
    /// It already had a run.
    AlreadyTaken { state: String },
    /// Skipped: an earlier item on its host left the host in a state the
    /// desk does not know (14.5 step 6).
    Skipped { run_id: String },
}

/// Runs a batch's items one at a time (14.5 *Order*), in host order (each
/// host where its first item stands in `items`) and then item order
/// (**designer's call**, as in DESIGN). A failed item does not stop the
/// others (step 8). After a failed restore, or a run left uncertain, on a
/// host, its remaining items are skipped (step 6; the uncertain case is a
/// **designer's call**: the host's state is as unknown), judged from the
/// store too, so `items` should be all the batch's items each time the
/// caller takes up waiting ones again. An item whose lock another holds is
/// returned as waiting.
pub async fn run_batch<D: UpdateDriver + ?Sized>(
    d: &RunDeps<'_>,
    pre: &PreStartDeps<'_>,
    items: &[BatchItem<'_>],
    driver: &mut D,
) -> Result<Vec<(String, BatchEntry)>, StoreError> {
    let mut hosts: Vec<&str> = Vec::new();
    for it in items {
        if !hosts.contains(&it.plan.item.host_id.as_str()) {
            hosts.push(&it.plan.item.host_id);
        }
    }
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by_key(|&i| {
        (
            hosts
                .iter()
                .position(|h| *h == items[i].plan.item.host_id)
                .unwrap_or(usize::MAX),
            i,
        )
    });
    let mut unknown: BTreeSet<String> = BTreeSet::new();
    let mut out = Vec::new();
    for i in order {
        let it = &items[i];
        let item = it.plan.item;
        if !unknown.contains(&item.host_id) && host_left_unknown(pre.store, items, item)? {
            unknown.insert(item.host_id.clone());
        }
        if unknown.contains(&item.host_id) {
            let run_id = RequestId::random()
                .map_err(|_| StoreError::Invalid("no random run id could be made".into()))?
                .as_str()
                .to_owned();
            let detail = SKIPPED_HOST_DETAIL;
            // The run stored ended keeps its own id (review P218-C3).
            if let Some(run_id) = pre.store.skip_item(
                it.plan.batch_id,
                &item.item_id,
                &run_id,
                SKIPPED_HOST,
                detail,
                pre.clock.now_utc(),
            )? {
                out.push((item.item_id.clone(), BatchEntry::Skipped { run_id }));
            } else {
                let state = pre
                    .store
                    .item_run(it.plan.batch_id, &item.item_id)?
                    .map(|r| r.state)
                    .unwrap_or_default();
                out.push((item.item_id.clone(), BatchEntry::AlreadyTaken { state }));
            }
            continue;
        }
        let target = ItemTarget {
            batch_id: it.plan.batch_id,
            item,
            host: it.plan.host,
            locks: it.locks,
            scheme: it.scheme,
            wrapper: it.probe.map(|signer| WrapperCheck {
                signer,
                redactor: d.cmd.redactor.clone(),
            }),
            user_version: user_up_to_date(
                &it.plan,
                &reader_patterns(d.cmd.store, item).map_err(|e| e.to_string()),
            ),
            user_account: matches!(it.plan.account, ItemAccount::User(_)),
        };
        let (reads, store, card) = (it.plan.reads, pre.store, it.plan.host);
        // The pre-start check's read is not stopped by a Stop
        // (**designer's call**, review P273-C1): the run is only claimed,
        // nothing has changed on the host, and a Stop given meanwhile is
        // met at the run's first check once it starts (*stopped*, before
        // anything changed). Each of its requests through a per-user
        // account's login is held to the identity the check accepted, and
        // its answer is used only if that identity still holds when it
        // returns.
        let taken = crate::prestart::take_item(
            pre,
            &target,
            |login: HostSpec, id: Option<RunIdentity>| async move {
                let unheld: Mutex<Option<String>> = Mutex::new(None);
                let admit = || {
                    let why = match &id {
                        _ if login.transport == card.transport => return true,
                        None => commands::NOT_HELD.to_owned(),
                        Some(id) => {
                            let held = commands::Held {
                                host_id: &item.host_id,
                                account: &item.account,
                                machine: &id.machine,
                                login_key_id: &id.login_key_id,
                            };
                            match commands::held_refusal(store, &held) {
                                Ok(None) => return true,
                                Ok(Some(why)) => why.to_owned(),
                                Err(e) => format!("the run's binding could not be read: {e}"),
                            }
                        }
                    };
                    unheld
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .get_or_insert(why);
                    false
                };
                let read = reads
                    .installed(&login, &admit, ReadBinding::Run(id.as_ref()))
                    .await;
                if let Some(why) = unheld
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone()
                {
                    return Err(format!(
                        "nothing more was read through the account's login: {why}"
                    ));
                }
                if !admit() {
                    let why = unheld
                        .into_inner()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .unwrap_or_default();
                    return Err(format!(
                        "the read through the account's login is not used: {why}"
                    ));
                }
                read
            },
        )
        .await?;
        let entry = match taken {
            Taken::Started {
                run_id,
                confirm_up_to_date,
                machine,
            } => {
                let r = run_item_taken(d, &it.plan, &run_id, driver, confirm_up_to_date, machine)
                    .await?;
                if r.host_unknown {
                    unknown.insert(item.host_id.clone());
                }
                BatchEntry::Ran(r)
            }
            Taken::Ended {
                run_id,
                outcome,
                detail,
            } => BatchEntry::NotStarted {
                run_id,
                outcome,
                detail,
            },
            Taken::Waiting {
                resource,
                quarantined,
            } => BatchEntry::Waiting {
                resource,
                quarantined,
            },
            Taken::AlreadyTaken { state } => BatchEntry::AlreadyTaken { state },
        };
        out.push((item.item_id.clone(), entry));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;
    use std::task::{Context, Poll, Waker};
    use ud_core::click::ObservedVersion;

    /// Every request the state machine sends goes through its held
    /// transport ([`crate::held`]): the run's own transport is read once,
    /// where the held one is made around it.
    #[test]
    fn the_run_reads_its_own_transport_only_to_hold_it() {
        let code: String = include_str!("run.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap()
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        let others = ["login.transport", "card.transport", "host.transport"]
            .iter()
            .map(|field| code.matches(field).count())
            .sum::<usize>();
        assert_eq!(code.matches(".transport").count(), others + 1);
        assert_eq!(code.matches("cmd.transport").count(), 1);
        assert!(code.contains("tx:crate::held::HeldTransport::new(d.cmd.transport,"));
    }

    fn item() -> ClickItem {
        let seen = |v: &str| ObservedVersion {
            observation: 1,
            version: v.into(),
        };
        ClickItem {
            item_id: "i1".into(),
            item_key: "demo-key".into(),
            host_id: "demo-remote".into(),
            enrolment_rev: 1,
            destination: Destination::Local,
            host_key: None,
            account: "update-desk".into(),
            login_key_id: "k1".into(),
            record_id: "demo-agent".into(),
            catalog_rev: 1,
            card_sha256: "00".repeat(32),
            installed: seen("1.2.0"),
            upstream: seen("1.3.0"),
            target_version: "1.3.0".into(),
            wrapper: None,
            user_files_on_network: false,
            apt_origins: Vec::new(),
            npm_origin: None,
            command_approval: None,
            system: None,
        }
    }

    /// Polls `fut` once, with a waker that does nothing.
    fn poll_once<F: Future>(fut: std::pin::Pin<&mut F>) -> Poll<F::Output> {
        fut.poll(&mut Context::from_waker(Waker::noop()))
    }

    /// Review P211-C1: once the step has ended, the handle refuses a call
    /// itself, at its first poll, with the step's end as the reason: the
    /// call is not put on the desk's queue, is not counted as handed over
    /// (so it cannot hold the step's drain open), and is counted apart.
    /// The same call while the step is open is handed over and waits for
    /// the desk. Deterministic: the test does every poll itself; with the
    /// handle's check of the step's end disabled, the ended step's calls
    /// are handed over and stay pending, and this fails.
    #[test]
    fn a_call_after_the_step_ends_is_refused_before_the_queue() {
        let item = item();
        let ctl = Arc::new(StepControl::default());
        let (desk, mut requests) = mpsc::channel(CALL_QUEUE);
        let mut tools = RunTools {
            desk,
            ctl: ctl.clone(),
            item: &item,
            open_until: Some(Utc::now()),
            covered: None,
        };
        {
            // Open: handed over, pending on the desk's answer.
            let fut = std::pin::pin!(tools.host_run("open", "true"));
            assert!(poll_once(fut).is_pending());
        }
        assert_eq!(ctl.accepted.load(Ordering::SeqCst), 1);
        assert!(requests.try_recv().is_ok());
        ctl.end(STEP_TIME_OVER.into());
        {
            let fut = std::pin::pin!(tools.host_run("late", "true"));
            match poll_once(fut) {
                Poll::Ready(Ok(ToolAnswer::Refused(why))) => assert_eq!(why, STEP_TIME_OVER),
                other => panic!("{other:?}"),
            }
        }
        {
            let fut = std::pin::pin!(tools.root(
                "late-root",
                Verb::AptUpgrade(vec!["demo-agent".into()]),
                None
            ));
            match poll_once(fut) {
                Poll::Ready(Ok(ToolAnswer::Refused(why))) => assert_eq!(why, STEP_TIME_OVER),
                other => panic!("{other:?}"),
            }
        }
        assert!(matches!(
            requests.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
        assert_eq!(ctl.accepted.load(Ordering::SeqCst), 1);
        assert_eq!(ctl.answered.load(Ordering::SeqCst), 0);
        assert_eq!(
            ctl.unsent(),
            RefusedUnsent {
                queue_full: 0,
                oversized: 0,
                after_end: 2,
            }
        );
    }

    #[test]
    fn a_named_read_must_name_exactly_what_was_asked() {
        let deb = |p: &str| ud_root_proto::InstalledDeb {
            package: p.into(),
            status: Some("ii ".into()),
            version: Some("1.0".into()),
        };
        let asked = vec!["demo-a".to_owned(), "demo-b".to_owned()];
        assert!(super::names_exactly(
            Some(&[deb("demo-a"), deb("demo-b")]),
            &asked
        ));
        for answer in [
            vec![deb("demo-a")],
            vec![deb("demo-a"), deb("demo-c")],
            vec![deb("demo-a"), deb("demo-b"), deb("demo-c")],
        ] {
            assert!(!super::names_exactly(Some(&answer), &asked), "{answer:?}");
        }
        assert!(!super::names_exactly(None, &asked));
    }

    #[test]
    fn dpkg_query_1_22_inventory_lines() {
        let out = "aa\tall\t1.2\tii \nlib\tamd64\t1.0\tii \nlib\ti386\t1.0\tiW \nman\tall\t2.13.1-1\tit \nold\tall\t1.0\trc \nrel\tamd64\t2:1.0~rc1-1\tiU \n";
        let m = parse_dpkg_inventory(out).unwrap();
        assert_eq!(m["lib"], "amd64 1.0 ii; i386 1.0 iW");
        assert_eq!(m["man"], "all 2.13.1-1 it");
        assert_eq!(m["old"], "all 1.0 rc");
        assert_eq!(m["rel"], "amd64 2:1.0~rc1-1 iU");
    }
}
