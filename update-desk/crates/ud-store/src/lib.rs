//! Update Desk store: SQLite in WAL mode with immutable revisions,
//! append-only evidence and publication by start order (DESIGN 3.2–3.5).
//!
//! One process may use a state directory at a time: `Store::open` takes an
//! exclusive `flock` on `<state>/instance.lock`. Within that process,
//! [`Store::connection`] opens further connections to the same database.

mod adopt;
mod approvals;
mod assistant;
mod auth;
mod backup;
mod batches;
mod card_checks;
mod checks;
mod clicks;
mod config;
mod discovery;
mod enrolments;
mod system;
pub use system::{StoredVector, SystemRunFacts};
mod exec;
pub mod faults;
mod host_lock;
mod incidents;
mod observations;
mod plans;
mod read_helpers;
mod recovery;
mod retirements;
mod revisions;
mod root;
mod run_record;
mod runs;
mod schedule;
mod scope;
mod suggestions;
mod supervised;
mod transcript;
mod vfs;

#[cfg(test)]
mod durable_tests;

use std::fs::{self, File};
use std::os::fd::{AsFd, BorrowedFd, IntoRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{Connection, OpenFlags};

pub use adopt::{ADOPTION_REASON, AdoptionPlan, StateEvent};
pub use assistant::{Draft, DraftItem, ReleaseNote};
pub use auth::{CheckSummary, FirstPassword, HostIdentity, HostKey, OpenSession, Session};
pub use backup::{BackupReport, PRIVATE_PREFIX, PRIVATE_SUFFIX};
pub use batches::{ApproveError, BatchSummary, NON_TERMINAL, new_batch_id};
pub use card_checks::{
    AnswerWithObservations, CardCheckOrigin, Claim, ClaimRefusal, FinishOutcome,
    HOST_SETTINGS_CHANGED, MAX_ATTEMPTS, NotTracked, OnPass, RUNNING_WINDOW_MINUTES,
    SCHEDULED_KEPT, StoredCardCheck,
};
pub use checks::{CheckHandle, CheckScope};
pub use clicks::{ClickOutcome, ClickRequest, ClickRequestItem, ClickWrite, SystemClickRequest};
pub use config::{ConfigFields, ConfigRevision, KeyChange, OpMove, SqlJournal, StoredCredential};
pub use discovery::{
    Budget, DiscoveryEntry, DiscoveryHost, DiscoveryOpened, DiscoveryResource, DiscoverySession,
    REFUSALS_LOGGED_MAX, REFUSED_BEFORE_CHECKER, RESOURCES_MAX, Reservation, SUSPENDED,
};
pub use enrolments::CardHistory;
pub use enrolments::{StoredEnrolment, TrustChange, TrustedWrapper};
pub use exec::{
    Advisory, ClaimOutcome, DispatchRefusal, DispatchRequest, Hold, ItemRow, LIFT_ATTESTATION,
    LiftError, ResumeState,
};
pub use host_lock::{Continuity, DRAIN_SECS, LeftRequest, NewRequest, ReadEnd, desk_machine_id};
pub use incidents::StoredIncident;
pub use observations::TransportEvidence;
pub use plans::{PlanInputs, SavePlanError, StoredPlan, new_plan_id};
pub use read_helpers::{AccountBinding, BoundHelper, ReadHelper, RunHelper, StagePublication};
pub use recovery::{
    ACCEPT_ATTESTATION, ACCEPTED_AS_IS, BACKUP_NO_SOURCE, BACKUP_OTHER_SOURCE, RESTORE_ATTESTATION,
    ROW_RESTORE_ATTESTATION, Recovery, RecoveryKind, RowOffer, RowRestore, TERMINAL_REFUSALS,
    TakenOver, archives_unrecorded,
};
pub use revisions::{
    BindingPlan, InstallSnapshot, preview_binding_retirements, preview_machine_replacements,
    spec_hash,
};
pub use run_record::{
    ACCOUNT_EVIDENCE_LABEL, ADMISSION_LABEL_KEY, ADOPTED_COMMAND_REASON,
    ADOPTED_NOT_STARTED_DETAIL, ADOPTED_REASON, ClickBatchStop, EVIDENCE_LABEL_KEY, EXPIRED_DETAIL,
    INTERRUPTED_NOT_STARTED, INTERRUPTED_REASON, InterruptedRun, RESTORED_NOT_STARTED_DETAIL,
    RESUMES_DETAIL, RunConclusion, RunStep, STEP_BACKUP, STEP_BEYOND_BACKUP, STEP_CAPTURE,
    STEP_COVERED, STEP_DISCARD, STEP_FIX, STEP_INTERRUPTED, STEP_INVENTORY, STEP_ORIGIN,
    STEP_REPORT, STEP_RESTORE, STEP_STOPPED, STEP_TRANSPORT, STEP_UPDATE, STEP_VERIFY,
    STOPPED_NOT_STARTED, STOPPED_NOT_STARTED_DETAIL, TRANSPORT_LABEL, TRANSPORT_LABEL_KEY,
};
pub use runs::{
    CMD_FINISHED, CMD_RUNNING, CMD_UNCERTAIN, CommandAdmission, CommandCall, CommandKind,
    CommandRefusal, CommandRow, EXPIRED_NOT_STARTED, EXPIRY_HOURS, OUTSTANDING_REASON, Outstanding,
    RUN_CLAIMED, RUN_ENDED, RUN_RUNNING, RUN_UNCERTAIN, RunClaim, RunGate, RunRow, RunStart,
    SendTo, Signing,
};
pub use schedule::{Schedule, ScheduleRun, ScheduleSpec};
pub use scope::{Scope, ScopeSet};
pub use suggestions::{RemedyFor, StoredSuggestion};
pub use supervised::{
    ACTIVE, Admission, AdmitRefusal, BindRefusal, HandBack, LAPSED, OpenRequest, Ownership,
    REPORTED, ReadyOutcome, ReportOutcome, SUPERVISION_DEADLINE_MINUTES, StopKind, SupervisedLink,
    batch_state,
};
pub use transcript::{Conversation, Role, TranscriptRow};

const MIGRATIONS: &[&str] = &[
    include_str!("migrations/0001_init.sql"),
    include_str!("migrations/0002_auth.sql"),
    include_str!("migrations/0003_hosts.sql"),
    include_str!("migrations/0004_suggestions.sql"),
    include_str!("migrations/0005_schedule_runs.sql"),
    include_str!("migrations/0006_proposed.sql"),
    include_str!("migrations/0007_plans.sql"),
    include_str!("migrations/0008_batches.sql"),
    include_str!("migrations/0009_insert_guards.sql"),
    include_str!("migrations/0010_executor.sql"),
    include_str!("migrations/0011_quarantine.sql"),
    include_str!("migrations/0012_executor_guards.sql"),
    include_str!("migrations/0013_hold_replace_guard.sql"),
    include_str!("migrations/0014_config.sql"),
    include_str!("migrations/0015_assistant.sql"),
    include_str!("migrations/0016_transcript.sql"),
    include_str!("migrations/0017_release_notes_source.sql"),
    include_str!("migrations/0018_discovery.sql"),
    include_str!("migrations/0019_discovery_consent_use.sql"),
    include_str!("migrations/0020_discovery_resources.sql"),
    include_str!("migrations/0021_supervised.sql"),
    include_str!("migrations/0022_remedies.sql"),
    include_str!("migrations/0023_retirements.sql"),
    include_str!("migrations/0024_state_identity.sql"),
    include_str!("migrations/0025_read_helpers.sql"),
    include_str!("migrations/0026_enrolments_and_clicks.sql"),
    include_str!("migrations/0027_session_last_seen.sql"),
    include_str!("migrations/0028_snapshot_parents_guarded.sql"),
    include_str!("migrations/0029_card_checks.sql"),
    include_str!("migrations/0030_card_check_hashes.sql"),
    include_str!("migrations/0031_card_check_context.sql"),
    include_str!("migrations/0032_host_settings.sql"),
    include_str!("migrations/0033_host_request_keys.sql"),
    include_str!("migrations/0034_card_check_observations.sql"),
    include_str!("migrations/0035_trusted_wrapper.sql"),
    include_str!("migrations/0036_item_runs.sql"),
    include_str!("migrations/0037_run_steps.sql"),
    include_str!("migrations/0038_trusted_xfer.sql"),
    include_str!("migrations/0039_signed_acts.sql"),
    include_str!("migrations/0040_two_phase.sql"),
    include_str!("migrations/0041_user_files_on_network.sql"),
    include_str!("migrations/0042_observation_provenance.sql"),
    include_str!("migrations/0043_wrapperless_user_work.sql"),
    include_str!("migrations/0044_admission_policy.sql"),
    include_str!("migrations/0045_observation_evidence.sql"),
    include_str!("migrations/0046_origin_incidents.sql"),
    include_str!("migrations/0047_host_lock.sql"),
    include_str!("migrations/0048_step8.sql"),
    include_str!("migrations/0049_run_transport.sql"),
    include_str!("migrations/0050_system_vector.sql"),
    include_str!("migrations/0051_npm_origin.sql"),
    include_str!("migrations/0052_retire_admission_policy.sql"),
    include_str!("migrations/0053_machine_id_current.sql"),
    include_str!("migrations/0054_machine_id_bound.sql"),
    include_str!("migrations/0055_card_approvals.sql"),
    include_str!("migrations/0056_account_read_helpers.sql"),
    include_str!("migrations/0057_enrolment_withdrawals.sql"),
    include_str!("migrations/0058_account_helper_machine.sql"),
    include_str!("migrations/0059_approval_lapse.sql"),
    include_str!("migrations/0060_legacy_enrolment_withdrawals.sql"),
    include_str!("migrations/0061_discovery_resource_record.sql"),
    include_str!("migrations/0062_request_key_retirements.sql"),
    include_str!("migrations/0063_machine_replacements.sql"),
    include_str!("migrations/0064_health_result_checks.sql"),
    include_str!("migrations/0065_consent_requests_unobserved.sql"),
    include_str!("migrations/0066_host_reset_notices.sql"),
    include_str!("migrations/0067_reset_notice_ids.sql"),
];

/// The schema version whose migration also runs
/// [`enrolments::withdraw_unproven_in`], in its transaction.
const LEGACY_WITHDRAWALS: usize = 60;

/// The schema version whose migration also runs
/// [`discovery::owner_rows_a_record_names_in`], in its transaction.
const RECORD_RESOURCES: usize = 61;

/// The schema version whose migration also runs
/// [`revisions::retire_unproven_bindings_in`], in its transaction.
const HOST_BINDINGS: usize = 62;
/// The schema whose step retires the bindings of hosts whose enrolment
/// history shows a machine replaced at the same destination (review P416).
const MACHINE_REPLACEMENTS: usize = 63;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("another Update Desk instance is already running with this state directory")]
    AlreadyRunning,
    #[error("state directory {0} must be private (mode 0700)")]
    InsecureStateDir(PathBuf),
    /// An ancestor of the state directory another account could replace
    /// (DESIGN 5.7, review P88-C7).
    #[error(
        "{0} could be replaced by another account; it must be owned by you or root (if \
         another account owns it, choose another path or have it given to you) and not \
         writable by group or others (for example: chmod go-w {0})"
    )]
    UntrustedAncestor(PathBuf),
    #[error("revision conflict: expected {expected}, current is {current}")]
    Conflict { expected: i64, current: i64 },
    #[error("no catalog has been saved")]
    NoCatalog,
    #[error("scope has not been saved")]
    ScopeNotSaved,
    #[error("invalid: {0}")]
    Invalid(String),
    #[error("stored data is corrupt: {0}")]
    Corrupt(String),
    /// The state directory's database files fail a rule of DESIGN 5.7;
    /// nothing was changed.
    #[error("state refused: {0}")]
    Refused(String),
    #[error("database: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("state directory: {0}")]
    Io(#[from] std::io::Error),
}

/// Who made a change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Actor {
    Owner,
    System,
    /// The card checker accepted a card (DESIGN 14.2 *Results*).
    Checker,
}

impl Actor {
    fn as_str(self) -> &'static str {
        match self {
            Actor::Owner => "owner",
            Actor::System => "system",
            Actor::Checker => "checker",
        }
    }
}

/// The user-level backups' directory in the state root.
const USER_BACKUPS: &str = "user-backups";

/// The state root and what lives in it, shared by every connection of
/// one store. The root stays registered with the VFS, and its descriptor
/// open, until no connection holds a name in it (review P93-C1).
struct Shared {
    registration: Option<vfs::RootRegistration>,
    root: Option<OwnedFd>,
    evidence: OwnedFd,
    artifacts: OwnedFd,
    /// The root's identity (DESIGN 5.7).
    identity: String,
    /// Shown in messages, and used in argv that runs from `/`.
    evidence_path: PathBuf,
    artifacts_path: PathBuf,
    /// Released last.
    _lock: File,
}

impl Drop for Shared {
    fn drop(&mut self) {
        if let Some(r) = self.registration.take()
            && !r.release()
        {
            // A connection that failed to close still holds a name: the
            // descriptor stays open, and registered, for the process.
            if let Some(fd) = self.root.take() {
                let _ = fd.into_raw_fd();
            }
        }
    }
}

impl Shared {
    fn root(&self) -> BorrowedFd<'_> {
        self.root
            .as_ref()
            .expect("the root is held until the store is dropped")
            .as_fd()
    }

    fn registration(&self) -> &vfs::RootRegistration {
        self.registration
            .as_ref()
            .expect("the root is registered until the store is dropped")
    }
}

/// Lower-case hex SHA-512.
pub fn sha512_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha512};
    Sha512::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A store's connection. It is taken out only in `Drop`, to be closed
/// explicitly before its name is released.
pub(crate) struct Conn(Option<Connection>);

impl std::ops::Deref for Conn {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.0
            .as_ref()
            .expect("the connection is open until the store drops")
    }
}

impl std::ops::DerefMut for Conn {
    fn deref_mut(&mut self) -> &mut Connection {
        self.0
            .as_mut()
            .expect("the connection is open until the store drops")
    }
}

pub struct Store {
    /// Closed explicitly in `Drop`, before `name` is released.
    conn: Mutex<Conn>,
    /// This connection's reservation of `desk.db` in the VFS.
    name: Option<vfs::NameGuard>,
    shared: Arc<Shared>,
    /// Test seam: runs once just before the next catalog save opens its
    /// write transaction. See [`Store::set_catalog_write_hook`].
    catalog_write_hook: Mutex<Option<CatalogWriteHook>>,
    /// See [`Store::set_destination_write_hook`].
    destination_write_hook: Mutex<Option<CatalogWriteHook>>,
    /// See [`Store::set_read_hook`].
    read_hook: Mutex<Option<(&'static str, CatalogWriteHook)>>,
}

impl Drop for Store {
    fn drop(&mut self) {
        let slot = self.conn.get_mut().unwrap_or_else(|p| p.into_inner());
        let Some(conn) = slot.0.take() else { return };
        // `sqlite3_close`, never its deferred `_v2` form: it closes the files
        // before returning, or refuses and leaves them open.
        if let Err((conn, e)) = conn.close() {
            // `sqlite3_close` refused, so SQLite still has the files open:
            // the name stays registered for the rest of the process
            // (review P93-C1).
            eprintln!("update-desk: a database connection could not close: {e}");
            std::mem::forget(conn);
            if let Some(g) = self.name.take() {
                std::mem::forget(g);
            }
        }
    }
}

type CatalogWriteHook = Box<dyn FnOnce() + Send>;

/// Lower-case hex SHA-256.
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Fixed-width UTC text, so lexical order is time order.
pub(crate) fn ts(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Micros, true)
}

pub(crate) fn parse_ts(s: &str) -> Result<DateTime<Utc>, StoreError> {
    DateTime::parse_from_rfc3339(s)
        .map(|d| d.with_timezone(&Utc))
        .map_err(|_| StoreError::Corrupt(format!("timestamp {s:?}")))
}

/// `PRAGMA application_id` of an Update Desk database ("UDK1").
pub const APPLICATION_ID: i32 = 0x5544_4B31;

/// Opens `name` in the registered root through the desk's VFS, with the
/// settings every connection uses. `name` must already be reserved.
fn open_conn(
    reg: &vfs::RootRegistration,
    name: &str,
    flags: OpenFlags,
) -> Result<Connection, StoreError> {
    let conn = Connection::open_with_flags_and_vfs(reg.path(name), flags, vfs::VFS_NAME)?;
    conn.busy_timeout(Duration::from_secs(10))?;
    // A committed dispatch record must survive power loss before its step
    // starts (DESIGN 5.7); NORMAL can lose the last commits.
    conn.pragma_update(None, "synchronous", "FULL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    // No unnamed temporary files: the VFS refuses them.
    conn.pragma_update(None, "temp_store", "MEMORY")?;
    // Diagnostics only: the system-call layer is what binds the file.
    let shown = vfs::db_filename(&conn).unwrap_or_default();
    if !shown.starts_with(&reg.path("")) {
        return Err(StoreError::Refused(format!(
            "SQLite reports the database as {shown:?}, not through the held state directory"
        )));
    }
    Ok(conn)
}

/// The checks made before any change, read-only and again under
/// `BEGIN IMMEDIATE` (DESIGN 5.7): the schema is not newer than this
/// build, a version-0 file has no tables, and the product marker is there.
/// Older databases have no `application_id` yet; their marker is a schema
/// version of 1 or more with the `meta` table.
fn check_schema(conn: &Connection) -> Result<(), StoreError> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let app: i32 = conn.query_row("PRAGMA application_id", [], |r| r.get(0))?;
    let tables: i64 = conn.query_row("SELECT count(*) FROM sqlite_schema", [], |r| r.get(0))?;
    let meta: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'meta')",
        [],
        |r| r.get(0),
    )?;
    match usize::try_from(version) {
        Ok(v) if v <= MIGRATIONS.len() => {}
        _ => {
            return Err(StoreError::Corrupt(format!(
                "database schema {version} is newer than this build supports"
            )));
        }
    }
    if version == 0 && tables > 0 {
        return Err(StoreError::Refused(
            "desk.db has tables but no schema version; it is not an Update Desk database".into(),
        ));
    }
    let marked = app == APPLICATION_ID || (app == 0 && version >= 1 && meta);
    if !marked {
        return Err(StoreError::Refused(
            "desk.db does not carry the Update Desk marker".into(),
        ));
    }
    Ok(())
}

/// SQLite changes `foreign_keys` only outside a transaction, and its
/// table rebuild needs them off while other tables refer to the table: a
/// migration that starts with this line runs alone, with them off.
const FOREIGN_KEYS_OFF: &str = "-- ud-migration: foreign-keys-off";

/// Runs the migrations this database lacks, with the enrollment of the
/// root's identity when the identity migration is among them (review
/// P89-C6).
fn migrate(conn: &mut Connection, identity: &str) -> Result<(), StoreError> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let version =
        usize::try_from(version).map_err(|_| StoreError::Corrupt("user_version".into()))?;
    if version > MIGRATIONS.len() {
        return Err(StoreError::Corrupt(format!(
            "database schema {version} is newer than this build supports"
        )));
    }
    let mut next = version;
    loop {
        let alone = MIGRATIONS
            .get(next)
            .is_some_and(|m| m.starts_with(FOREIGN_KEYS_OFF));
        if alone {
            conn.pragma_update(None, "foreign_keys", "OFF")?;
        }
        let ran = (|| -> Result<bool, StoreError> {
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Exclusive)?;
            while let Some(sql) = MIGRATIONS.get(next) {
                if sql.starts_with(FOREIGN_KEYS_OFF) != alone {
                    break;
                }
                tx.execute_batch(sql)?;
                next += 1;
                if next == LEGACY_WITHDRAWALS {
                    enrolments::withdraw_unproven_in(&tx, Utc::now())?;
                }
                if next == RECORD_RESOURCES {
                    discovery::owner_rows_a_record_names_in(&tx)?;
                }
                if next == HOST_BINDINGS {
                    revisions::retire_unproven_bindings_in(&tx, Utc::now())?;
                }
                if next == MACHINE_REPLACEMENTS {
                    revisions::retire_replaced_machines_in(&tx, Utc::now())?;
                }
                tx.pragma_update(
                    None,
                    "user_version",
                    i64::try_from(next).unwrap_or(i64::MAX),
                )?;
                if alone {
                    break;
                }
            }
            if alone {
                let broken: i64 =
                    tx.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
                        r.get(0)
                    })?;
                if broken > 0 {
                    return Err(StoreError::Corrupt(format!(
                        "migration {next} leaves {broken} broken foreign key reference(s)"
                    )));
                }
            }
            let last = next == MIGRATIONS.len();
            if last {
                adopt::enroll(&tx, version, identity, Utc::now())?;
                tx.pragma_update(None, "application_id", APPLICATION_ID)?;
            }
            tx.commit()?;
            Ok(last)
        })();
        if alone {
            conn.pragma_update(None, "foreign_keys", "ON")?;
        }
        if ran? {
            return Ok(());
        }
    }
}

fn random_hex(bytes: usize) -> Result<String, StoreError> {
    let mut b = vec![0u8; bytes];
    getrandom::fill(&mut b).map_err(|e| StoreError::Io(std::io::Error::other(e.to_string())))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// Builds a new database under a private name and publishes it as
/// `desk.db` (DESIGN 5.7). The private file is removed on failure.
fn build_database(
    shared_root: BorrowedFd<'_>,
    reg: &vfs::RootRegistration,
    identity: &str,
) -> Result<(), StoreError> {
    let name = format!("{}.new-{}", root::DB, random_hex(8)?);
    let built = (|| {
        let guard = reg.reserve(&name);
        let f = nix::fcntl::openat(
            shared_root,
            name.as_str(),
            nix::fcntl::OFlag::O_RDWR
                | nix::fcntl::OFlag::O_CREAT
                | nix::fcntl::OFlag::O_EXCL
                | nix::fcntl::OFlag::O_NOFOLLOW
                | nix::fcntl::OFlag::O_CLOEXEC,
            nix::sys::stat::Mode::from_bits_truncate(0o600),
        )
        .map_err(|e| StoreError::Io(e.into()))?;
        drop(f);
        let mut conn = open_conn(reg, &name, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        migrate(&mut conn, identity)?;
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        if let Err((conn, e)) = conn.close() {
            std::mem::forget(conn);
            std::mem::forget(guard);
            return Err(e.into());
        }
        drop(guard);
        faults::failpoint("build.before_publish");
        root::publish_build(shared_root, &name)
    })();
    if built.is_err() {
        root::abandon_build(shared_root, &name);
    }
    built
}

impl Store {
    /// Opens (creating if needed) the state directory, takes the instance
    /// lock and opens `desk.db` through the held directory (DESIGN 5.7).
    /// A product backup, or a database whose recorded identity is not this
    /// directory's, is refused until it is adopted.
    pub fn open(state_dir: &Path) -> Result<Store, StoreError> {
        Store::open_mode(state_dir, false)
    }

    /// [`Store::open`] for `update-desk state adopt`: the identity and
    /// pending-adoption checks are left to [`Store::adopt`]. Every other
    /// rule still applies, and the instance lock is taken, so a running
    /// desk refuses it.
    pub fn open_for_adoption(state_dir: &Path) -> Result<Store, StoreError> {
        Store::open_mode(state_dir, true)
    }

    fn open_mode(state_dir: &Path, adopting: bool) -> Result<Store, StoreError> {
        vfs::install().map_err(StoreError::Refused)?;
        // Paths derived from the state directory end up in plans and argv
        // that run from `/`, so they must be absolute (review P15-C3).
        let state_dir = &std::path::absolute(state_dir)?;
        let chain = root::open_root(state_dir)?;
        let root = chain.root;
        let lock = root::open_private_file(&root, "instance.lock")?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => return Err(StoreError::AlreadyRunning),
            Err(fs::TryLockError::Error(e)) => return Err(e.into()),
        }
        vfs::check_proc(root.as_fd()).map_err(StoreError::Refused)?;
        let evidence_path = state_dir.join("evidence");
        let evidence = root::private_subdir(&root, "evidence", &evidence_path)?;
        let artifacts_path = state_dir.join("artifacts");
        let artifacts = root::private_subdir(&root, "artifacts", &artifacts_path)?;
        // The chain is made durable before anything is dispatched.
        for fd in chain.ancestors.iter().chain([&root, &evidence, &artifacts]) {
            root::sync_dir(fd)?;
        }
        drop(chain.ancestors);
        let registration = vfs::RootRegistration::new(root.as_fd())?;
        let identity = root::identity(&root)?;
        let shared = Arc::new(Shared {
            identity,
            registration: Some(registration),
            root: Some(root),
            evidence,
            artifacts,
            evidence_path,
            artifacts_path,
            _lock: lock,
        });
        if let root::DbOnDisk::Absent = root::inspect_files(shared.root())? {
            build_database(shared.root(), shared.registration(), &shared.identity)?;
        }
        let root::DbOnDisk::Present { size } = root::inspect_files(shared.root())? else {
            return Err(StoreError::Refused("desk.db was not created".into()));
        };
        if size == 0 {
            return Err(StoreError::Refused(
                "desk.db is empty; it is not an Update Desk database".into(),
            ));
        }
        // Read-only inspection: no locks, no side files, no recovery.
        {
            let guard = shared.registration().reserve(root::DB);
            let uri = format!("file:{}?immutable=1", shared.registration().path(root::DB));
            let conn = Connection::open_with_flags_and_vfs(
                &uri,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
                vfs::VFS_NAME,
            )?;
            check_schema(&conn)?;
            if let Err((conn, e)) = conn.close() {
                std::mem::forget(conn);
                std::mem::forget(guard);
                return Err(e.into());
            }
            drop(guard);
        }
        faults::failpoint("open.before_write");
        let name = shared.registration().reserve(root::DB);
        let mut conn = open_conn(
            shared.registration(),
            root::DB,
            OpenFlags::SQLITE_OPEN_READ_WRITE,
        )?;
        // WAL recovery may rebuild -shm; nothing changes the main file
        // until the checks pass again under the write lock.
        conn.set_db_config(
            rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
            true,
        )?;
        conn.pragma_update(None, "wal_autocheckpoint", 0)?;
        {
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            check_schema(&tx)?;
            if !adopting {
                adopt::check_identity(&tx, &shared.identity)?;
            }
            tx.commit()?;
        }
        conn.pragma_update(None, "journal_mode", "WAL")?;
        migrate(&mut conn, &shared.identity)?;
        conn.pragma_update(None, "wal_autocheckpoint", 1000)?;
        conn.set_db_config(
            rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
            false,
        )?;
        {
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            revisions::reconcile(&tx)?;
            tx.commit()?;
        }
        Ok(Store {
            conn: Mutex::new(Conn(Some(conn))),
            name: Some(name),
            shared,
            catalog_write_hook: Mutex::new(None),
            destination_write_hook: Mutex::new(None),
            read_hook: Mutex::new(None),
        })
    }

    /// Another connection to the same database, sharing the instance lock.
    pub fn connection(&self) -> Result<Store, StoreError> {
        let name = self.shared.registration().reserve(root::DB);
        let conn = open_conn(
            self.shared.registration(),
            root::DB,
            OpenFlags::SQLITE_OPEN_READ_WRITE,
        )?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        Ok(Store {
            conn: Mutex::new(Conn(Some(conn))),
            name: Some(name),
            shared: Arc::clone(&self.shared),
            catalog_write_hook: Mutex::new(None),
            destination_write_hook: Mutex::new(None),
            read_hook: Mutex::new(None),
        })
    }

    /// Test seam: `hook` runs once, on the saving thread, after a caller
    /// has done its reads and just before the next catalog save (plain or
    /// as part of accepting a suggestion) opens its write transaction. Tests
    /// use it to place a competing write deterministically in that window.
    #[doc(hidden)]
    pub fn set_catalog_write_hook(&self, hook: CatalogWriteHook) {
        *self
            .catalog_write_hook
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some(hook);
    }

    /// Test seam (review P412): `hook` runs once, on the writing thread,
    /// just before the next write a page's destination binds (a host's
    /// request key, its discovery settings) opens its transaction. Tests
    /// use it to move the host's card in that window.
    #[doc(hidden)]
    pub fn set_destination_write_hook(&self, hook: CatalogWriteHook) {
        *self
            .destination_write_hook
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some(hook);
    }

    /// Test seam (reviews P417, P422): `hook` runs once, on the reading
    /// thread, when a page or an answer reaches the read named `at`: the
    /// install page or its download, a discovery session's consents. Tests
    /// use it to change what the page reads in that window.
    #[doc(hidden)]
    pub fn set_read_hook(&self, at: &'static str, hook: CatalogWriteHook) {
        *self.read_hook.lock().unwrap_or_else(|p| p.into_inner()) = Some((at, hook));
    }

    /// Runs the read hook set for `at`, if any.
    #[doc(hidden)]
    pub fn run_read_hook(&self, at: &str) {
        let hook = {
            let mut slot = self.read_hook.lock().unwrap_or_else(|p| p.into_inner());
            match slot.take() {
                Some((label, h)) if label == at => Some(h),
                other => {
                    *slot = other;
                    None
                }
            }
        };
        if let Some(h) = hook {
            h();
        }
    }

    pub(crate) fn run_destination_write_hook(&self) {
        let hook = self
            .destination_write_hook
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        if let Some(h) = hook {
            h();
        }
    }

    pub(crate) fn run_catalog_write_hook(&self) {
        let hook = self
            .catalog_write_hook
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        if let Some(h) = hook {
            h();
        }
    }

    /// This connection's `PRAGMA synchronous` (2 is `FULL`).
    #[doc(hidden)]
    pub fn synchronous_level(&self) -> Result<i64, StoreError> {
        Ok(self
            .conn()
            .query_row("PRAGMA synchronous", [], |r| r.get(0))?)
    }

    pub(crate) fn conn(&self) -> MutexGuard<'_, Conn> {
        self.conn.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Stores already-redacted raw output under `evidence/` and returns its
    /// SHA-256, which observations reference as `raw_sha256`.
    pub fn put_evidence(&self, redacted: &[u8]) -> Result<String, StoreError> {
        let sha = sha256_hex(redacted);
        let dir = self.shared.evidence.as_fd();
        match root::stat_at(dir, &sha)? {
            Some(st) if root::is_regular_file(&st) => return Ok(sha),
            Some(_) => {
                return Err(StoreError::InsecureStateDir(
                    self.shared.evidence_path.join(&sha),
                ));
            }
            None => {}
        }
        root::write_atomic(dir, &sha, redacted)?;
        Ok(sha)
    }

    /// Stores a downloaded artifact under `artifacts/<sha512>.<ext>` and
    /// returns its hex SHA-512 and absolute path. An existing file of that
    /// name is kept only if its bytes still hash to the name; otherwise it
    /// is replaced atomically.
    pub fn put_artifact(&self, bytes: &[u8], ext: &str) -> Result<(String, PathBuf), StoreError> {
        if ext.is_empty() || !ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(StoreError::Invalid("artifact extension".into()));
        }
        let sha = sha512_hex(bytes);
        let name = format!("{sha}.{ext}");
        let path = self.shared.artifacts_path.join(&name);
        let dir = self.shared.artifacts.as_fd();
        match root::stat_at(dir, &name)? {
            Some(st) if root::is_regular_file(&st) => {
                if sha512_hex(&root::read_plain(dir, &name, &path)?) == sha {
                    return Ok((sha, path));
                }
            }
            Some(_) => return Err(StoreError::InsecureStateDir(path)),
            None => {}
        }
        root::write_atomic(dir, &name, bytes)?;
        Ok((sha, path))
    }

    /// The user-level backups the desk keeps for its runs (DESIGN 14.5
    /// *Backups*; PLAN Task 28 Part B2): `<state>/user-backups`, the
    /// desk's own, mode 0700, made if missing, opened through the held root
    /// without following a link. A new descriptor of it, and its path for
    /// messages; what lies beneath is `ud_xfer::desk`'s.
    pub fn user_backups(&self) -> Result<(OwnedFd, PathBuf), StoreError> {
        let path = self.shared.evidence_path.with_file_name(USER_BACKUPS);
        let fd = root::own_dir(self.shared.root(), USER_BACKUPS, &path)?;
        Ok((fd, path))
    }

    /// The artifacts directory, `<state>/artifacts`.
    pub fn artifacts_dir(&self) -> &Path {
        &self.shared.artifacts_path
    }

    /// Reads stored evidence by SHA-256. Symlinks are refused.
    pub fn evidence(&self, sha: &str) -> Result<Vec<u8>, StoreError> {
        if sha.len() != 64 || !sha.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return Err(StoreError::Invalid("evidence id".into()));
        }
        root::read_plain(
            self.shared.evidence.as_fd(),
            sha,
            &self.shared.evidence_path.join(sha),
        )
    }

    /// The newest wall time the application has relied on (DESIGN 3.5).
    pub fn clock_high_water(&self) -> Result<Option<DateTime<Utc>>, StoreError> {
        let v: Option<String> = self
            .conn()
            .query_row(
                "SELECT value FROM meta WHERE key = 'clock_high_water'",
                [],
                |r| r.get(0),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                e => Err(e),
            })?;
        v.as_deref().map(parse_ts).transpose()
    }

    /// Raises the high-water mark to `t` if `t` is newer; returns the mark.
    pub fn bump_clock_high_water(&self, t: DateTime<Utc>) -> Result<DateTime<Utc>, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO meta(key, value) VALUES ('clock_high_water', ?1)
             ON CONFLICT(key) DO UPDATE SET value = max(value, excluded.value)",
            [ts(t)],
        )?;
        let v: String = tx.query_row(
            "SELECT value FROM meta WHERE key = 'clock_high_water'",
            [],
            |r| r.get(0),
        )?;
        tx.commit()?;
        parse_ts(&v)
    }
}
