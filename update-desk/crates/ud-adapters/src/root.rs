//! The desk's side of the root wrapper (DESIGN 14.4 §2; PLAN Task 27 Part
//! B): the signer, and a small client that sends a signed message through
//! the host's transport as `sudo -n /usr/local/libexec/update-desk/ud-root`
//! with no arguments, the message on standard input.
//!
//! **The signer** signs a message only for one item of a click, its host,
//! run and item ids from the item's snapshot, or, for a verb that changes
//! nothing on the host, for one check of a record outside a run (the
//! checker of 14.2 step 7, a scheduled check): [`Scope`] and [`Context`].
//! It refuses when the host's recorded clock offset is above 2 minutes, or
//! when the host has no wrapper. An `act` takes a verb-typed
//! [`ActRequest`], which [`sign_act`] checks against the item's snapshot
//! ([`within_snapshot`], DESIGN 14.4's *Signed only for* column). Part C2a
//! fills the apt verbs it performs: `apt-refresh` for an apt item,
//! `apt-plan` for the item's `update.packages`, both also outside a run;
//! Part C2b the install and repair verbs and `apt-keep`. Part D1 adds the
//! coverage gate of 14.5 *Coverage*: `apt-upgrade`, `apt-install` and
//! `apt-repair` are signed only when every package they change (and, for
//! the repair, every pending one) is within the run's covered set
//! ([`CoveredSet`], from the run's `backup` outcomes), else refused naming
//! the packages ([`SignError::Uncovered`]), which the caller first adds
//! to the backup (a `backup` request, [`CoveredSet::after_backup`]) or, if
//! that is impossible, reports to Pi ([`uncoverable`]). `backup` and
//! `restore` are signed only for the run's own manifest. Part D2a adds
//! their path kind and `discard-replaced`, for the run's own manifest, and
//! extends the covered set to paths ([`CoveredSet::paths`]); a path is
//! signed for backup only outside the
//! refused paths and the host's account homes. Part D2b adds npm's exact
//! version, target/pin and directory/bin coverage gates, and compose file,
//! service and image-coverage limits. Part D2c adds the health-unit limit
//! for `service` and item-package limit for `deb-inventory`.
//!
//! **Two signed invocations per root action** (PLAN Task 28 review P229).
//! An `act` only claims its request id; the wrapper answers *claimed* with
//! a claim nonce, and only a `go` naming that nonce ([`sign_go`]) starts
//! the unit. The desk signs a `go` only after a sealed *claimed* for its
//! own request; in a run, the run gate records it, with its expiry, before
//! the frame can leave the desk.
//!
//! **The client** reads only a reply sealed for the message it sent
//! (review P226-C1; [`ud_root_proto::seal`]): its HMAC under the message's
//! reply key, which [`Signed`] carries, and the kind, request, host, run
//! and item it names. Anything else, a refusal the wrapper could not bind
//! to the message included, is [`ClientError::Unverified`], never a
//! refusal, *not run* or a failure, and no field of it is read; the
//! transport's exit status and standard error are never evidence. It
//! then checks every field the host supplies against its grammar; what is free text after that (the result's
//! strings, a refusal's path) passes the desk's redactor, since the
//! wrapper does not redact (DESIGN 9.4, review P145-C5). The action's
//! output never leaves the client raw: [`send`] feeds it to the request's
//! [`OutputLog`], which checks it continues what the desk holds and shows
//! it only redacted from byte 0 (review P146). It refuses an answer from a
//! wrapper built with test hooks, and reports transport failures by class
//! only (as review P143 asked of the other probes).

use std::collections::BTreeMap;
use std::time::Duration;

use chrono::{DateTime, Utc};
use ud_core::checker::PackageFact;
use ud_core::click::ClickItem;
use ud_core::enrolment::{HostCapability, WrapperInstall};
use ud_core::hosts::HostSpec;
use ud_core::machine::{InstalledReader, Update};
use ud_core::redact::Redactor;
use ud_root_proto::grammar::{detail_path_ok, path_id_ok, request_id_ok, wrapper_version_ok};
use ud_root_proto::paths::within;
use ud_root_proto::{
    Act, CoveredPath, Effect, GO_MIN_LIFETIME_SECS, Kind, LIFETIME_SECS, MAX_CLOCK_OFFSET_MS,
    Message, Outcome, Refusal, Reply, ReplyKey, RequestMac, State, Verb, WRAPPER_PATH,
};

pub use crate::root_output::OutputLog;
use crate::transport::{FixedEnv, Transport, TransportError};

/// A request id: 128 random bits as 32 lower-case hex digits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestId(String);

impl RequestId {
    /// A fresh id from the operating system's CSPRNG.
    pub fn random() -> Result<RequestId, SignError> {
        let mut b = [0u8; 16];
        getrandom::fill(&mut b).map_err(|_| SignError::Random)?;
        Ok(RequestId(b.iter().map(|x| format!("{x:02x}")).collect()))
    }

    /// An id recorded earlier (to ask its status or cancel it).
    pub fn parse(s: &str) -> Option<RequestId> {
        request_id_ok(s).then(|| RequestId(s.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Why a message was not signed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SignError {
    #[error(
        "the host's clock differs from the desk's by {0} ms, more than 2 minutes: correct the \
         host's clock, then re-check the host"
    )]
    ClockOffset(i64),
    #[error("the host has no root wrapper installed, so its root-needing items are monitor only")]
    NoWrapper,
    /// Review P196-C1: the scope's enrolment revision or wrapper is no
    /// longer the host's latest record and the desk's trusted release
    /// ([`scope_current`]); nothing is signed. The caller stops (its facts
    /// unavailable) and never retries with the same scope.
    #[error("stale_host_scope: {0}; nothing was signed")]
    StaleHostScope(&'static str),
    #[error("`{0}` cannot be signed yet")]
    NotYetSignable(&'static str),
    #[error("`{0}` names something outside the item's snapshot: {1}")]
    NotWithinItem(&'static str, &'static str),
    #[error("`{0}` changes the host, so it is signed only during the item's run")]
    OutsideRun(&'static str),
    #[error("service_requires_system_unit: the health unit's manager is user-scoped or unknown")]
    ServiceRequiresSystemUnit,
    /// DESIGN 14.5 *Coverage* (PLAN Task 27 Part D1): the packages the
    /// verb would change, or repair, that the run's backup does not cover
    /// yet, sorted. The caller adds them to the backup first (a `backup`
    /// request) and signs again.
    #[error(
        "`{verb}` changes packages the run's backup does not cover yet ({}); they are added to \
         the backup first (DESIGN 14.5 Coverage)",
        packages.join(", ")
    )]
    Uncovered {
        verb: &'static str,
        packages: Vec<String>,
    },
    /// A package could not be added to the run's backup, so the verb that
    /// needed it is refused ([`uncoverable`]): what Pi is told.
    #[error("`{verb}` is refused: {package} cannot be added to the run's backup: {reason}")]
    Uncoverable {
        verb: &'static str,
        package: String,
        reason: String,
    },
    /// Review P168-C4, P169-C2: the run's covered set is pending (its last
    /// `backup` reported a commit not yet confirmed). Nothing is signed for
    /// the run's backup or packages until the desk reconciles it through
    /// that request's `status` ([`CoveredSet::reconcile`]).
    #[error(
        "`{0}` is not signed yet: the run's last backup is not confirmed; the desk reconciles it \
         through that backup request's status first"
    )]
    Unconfirmed(&'static str),
    /// The host's answer about the run's backup cannot be reconciled with
    /// the desk's record (`backup_unusable`, or a `manifest_changed` the
    /// desk did not expect): nothing more is signed on the run's backup;
    /// the owner looks at the host.
    #[error(
        "the run's backup on the host cannot be reconciled with the desk's record ({0}); \
         nothing more is signed on it"
    )]
    Unreconciled(&'static str),
    /// A `backup` request's `status` could not be read (the call failed,
    /// an unreadable outcome included, review P170-C1), or the request has
    /// not ended: nothing is concluded from it; the covered set stays as it
    /// is (a pending set pending, an in-flight backup unresolved), and the
    /// desk asks its `status` again.
    #[error("the backup request's status is not known yet; its status is asked again")]
    Unresolved,
    /// PLAN Task 28 Part A: a run-scoped message outside what the run's
    /// ledger admitted ([`run_current`]); nothing is signed.
    #[error("run_gate: {0}; nothing was signed")]
    RunGate(&'static str),
    #[error("the request is malformed: {0}")]
    Invalid(&'static str),
    #[error("the host's request key cannot sign")]
    Key,
    #[error("no random request id could be made")]
    Random,
    /// Review P230-C1: the command's deadline (a check's own bound) leaves
    /// a `go` less than its least life; nothing is signed, and the
    /// request, claimed and inert, is cancelled instead.
    #[error("the request's deadline has passed, or is too near, to start it; nothing was signed")]
    PastDeadline,
}

/// Where a message is signed.
#[derive(Debug, Clone, Copy)]
pub enum Context<'a> {
    /// An item of a click, during its run: its ids come from the snapshot.
    Run {
        run_id: &'a str,
        item: &'a ClickItem,
    },
    /// One check of a record outside a run (the checker of 14.2 step 7, or
    /// a scheduled check): `check_id` stands where a run id would, the
    /// record's id where an item id would. Only verbs that change nothing
    /// on the host (but apt's cache) are signed here.
    Check {
        check_id: &'a str,
        host_id: &'a str,
        record_id: &'a str,
        /// The host's enrolment revision the check was prepared under,
        /// whose capability record `Scope::capability` is: the application
        /// signer signs only while it is the host's latest
        /// ([`scope_current`], review P196-C1).
        enrolment_rev: i64,
    },
    /// A check of the host itself, bound to no record (DESIGN 15.2.6): the
    /// daily read of its system packages vector. Signs only
    /// `apt-refresh`, `host-facts` and `apt-plan-system` with no package;
    /// its item id is [`ud_core::system::SYSTEM_RECORD`].
    Host {
        check_id: &'a str,
        host_id: &'a str,
        enrolment_rev: i64,
    },
}

/// The candidates' origins the run's click froze (PLAN Task 33 Batch 1;
/// DESIGN 15.2.2): what an `apt-upgrade` of the item carries, so the
/// wrapper compares them inside the call. `None` outside a run, or for an
/// item whose click froze none.
pub fn frozen_origins(scope: &Scope<'_>) -> Option<Vec<ud_root_proto::origin::AptOrigin>> {
    match scope.context {
        Context::Run { item, .. } if !item.apt_origins.is_empty() => Some(item.apt_origins.clone()),
        _ => None,
    }
}

/// What a message is for: its [`Context`], the `[update]` section of the
/// card it acts for (for a run, the card the item's snapshot pins by
/// `card_sha256`; the caller passes that card's section), and the host's
/// capability record (Task 27 Part A).
pub struct Scope<'a> {
    pub context: Context<'a>,
    pub update: &'a Update,
    pub capability: &'a HostCapability,
    /// The item's packages as dpkg last showed them (`HostFacts::packages`,
    /// `dpkg-query` read by the checker or a scheduled check): what
    /// `apt-keep` may name (PLAN Task 27 Part C2b).
    pub installed: &'a [PackageFact],
    /// The run's covered set (PLAN Task 27 Part D1): what the run's apt
    /// backup covers, from its last finished `backup`; `None` before the
    /// first. The run's record keeps it; storing it is Task 28's, which owns
    /// that record.
    pub covered: Option<&'a CoveredSet>,
    /// The home directory of every account on the host, from its enrolment
    /// record (`HostEnrolment::account_homes`; PLAN Task 27 Part D2a): no
    /// path a `backup path` names may be or contain one. `None`: the
    /// account database could not be read completely, so no path is
    /// signed for backup.
    pub account_homes: Option<&'a [String]>,
    /// The snapshot card's parsed upstream policy. Required for the item's
    /// own npm package; absent policy never means an unpinned card.
    pub upstream: Option<&'a ud_core::machine::MachineUpstream>,
    /// Desk-acquired bin names for this exact package/version, including
    /// existing links and links the candidate declares. Never Pi's list.
    /// Task 28 supplies and persists this evidence before signing.
    pub npm: Option<&'a NpmEffect>,
    /// Health unit from the checked card (the snapshot card in a run).
    pub health_unit: Option<&'a str>,
    /// PLAN Task 33 Batch 3: the card's `process { exe }` check's path, or
    /// its install root written with a final `/` (`proc-read`'s only
    /// argument).
    pub health_process: Option<&'a str>,
    /// Checker-established manager and account identity. A user manager,
    /// even with the same unit name, is never addressed by the root wrapper.
    pub health_account: Option<&'a ud_core::checker::ItemAccount>,
    /// A user-level item's paths, from the snapshot card (PLAN Task 28
    /// Part B2d): the kind's own install root or venv and the card's
    /// `backup.paths`, outermost, as the desk keeps them. The only paths
    /// `path-read` may name; empty for any other scope.
    pub item_paths: &'a [String],
    /// The snapshot card's installed reader (PLAN Task 28 Part B2d, second
    /// slice) and the policy its read is held to: the one file `file-read`
    /// may name is the one it reads ([`version_file_read`]); `None` for any
    /// other scope.
    pub reader: Option<ScopeReader<'a>>,
}

/// A run scope's version reader (review P246-C4).
#[derive(Debug, Clone, Copy)]
pub struct ScopeReader<'a> {
    pub installed: &'a InstalledReader,
    pub held: ReadHeld<'a>,
}

/// The policy a user-level item's root version read is held to (review
/// P246-C4), as the account's read is (`checker::reader_policy`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadHeld<'a> {
    /// An owner's card: no denylist, as for its account's read.
    Owner,
    /// An assistant card (or one whose author cannot be read): the
    /// built-in patterns and the owner's patterns for the host, as they
    /// stand at the read.
    Assistant(&'a [String]),
}

/// Why an assistant `pip_metadata` item's version is not confirmed as root
/// (review P246-C4): the owner's denylist for the host cannot be carried
/// by the wrapper's held read ([`ud_root_proto::rootread::held_patterns`]).
pub const PIP_PATTERNS_UNCARRIED: &str = "the owner's denylist for the host has more patterns, \
     or longer ones, than the root wrapper's read can carry, so the item's version is not read \
     as root";

/// The root read that confirms a user-level item's version (PLAN Task 28
/// Part B2d, second slice; DESIGN 14.5 *As built (PLAN Task 28 Part B2d,
/// second slice)*), from the snapshot alone: the card's reader and its
/// install root, and the item's user-level `account` (review P238: the
/// wrapper reads only as far as that account could read itself). Shared
/// by the desk, which sends it, and the signer, which signs no other
/// `file-read`, so neither takes a path or an account from an answer.
///
/// - `file_version { root, path, parser }`: `file-read file <account>
///   <install-root> <root>/<path>`;
/// - `pip_metadata { venv, package }`: `file-read dist-info <account>
///   <venv> <venv> <package>` for an owner's card; for an assistant card
///   (review P246-C4) `file-read dist-info-held …` with the owner's
///   patterns (`held`), so the wrapper holds its own derivation to the
///   denylist the account's read was held to; patterns it cannot carry
///   are `Err` ([`PIP_PATTERNS_UNCARRIED`]).
///
/// `Err(why)` for every other reader, which root cannot confirm without
/// running a program (`registry_version`, `npm_global_version`,
/// `pip_version`, `dpkg_version`, `docker_image_digest`, a custom command)
/// or asking the item's own service (`http_json_version`), or which reads
/// several files root does not read yet (`runtime_state_version`,
/// `release_link_version`, `brew_formula_version`, `brew_cask_version`);
/// for a kind with no install root here (Homebrew's is the box's later
/// item); and for a path the read's grammar cannot name
/// ([`ud_root_proto::rootread::FileRead::valid`]). Its result then rests
/// on the account's own evidence, labelled (owner decision 49).
pub fn version_file_read(
    reader: &InstalledReader,
    update: &Update,
    account: &str,
    held: ReadHeld<'_>,
) -> Result<ud_root_proto::rootread::FileRead, String> {
    use ud_core::templates::Template;
    use ud_root_proto::rootread::FileRead;
    let owner = match update {
        Update::Npm { prefix, .. } => prefix,
        Update::Pip { venv, .. } => venv,
        Update::SelfUpdate { install_root } | Update::Script { install_root } => install_root,
        Update::Brew { .. } | Update::Apt { .. } | Update::Container { .. } => {
            return Err(format!(
                "the root wrapper does not read a {} item's version yet",
                update.kind().as_str()
            ));
        }
    };
    let f = match reader {
        InstalledReader::FileVersion { root, path, .. } => FileRead::File {
            account: account.to_owned(),
            owner: owner.clone(),
            path: format!("{root}/{path}"),
        },
        // Review P246-C4: the wrapper derives the `dist-info` path itself,
        // so an assistant card's read carries the owner's patterns, and the
        // wrapper holds its derivation to them and the built-in ones.
        InstalledReader::PipMetadata { venv, package } => FileRead::DistInfo {
            account: account.to_owned(),
            owner: owner.clone(),
            venv: venv.clone(),
            package: package.clone(),
            held: match held {
                ReadHeld::Owner => None,
                ReadHeld::Assistant(p) => Some(
                    ud_root_proto::rootread::held_patterns(p)
                        .ok_or_else(|| PIP_PATTERNS_UNCARRIED.to_owned())?,
                ),
            },
        },
        InstalledReader::Template(t @ Template::HttpJsonVersion { .. }) => {
            return Err(format!(
                "the version comes from the item's own service ({}), not a file root reads",
                t.name()
            ));
        }
        InstalledReader::Template(
            t @ (Template::RuntimeStateVersion { .. }
            | Template::ReleaseLinkVersion { .. }
            | Template::BrewFormulaVersion { .. }
            | Template::BrewCaskVersion { .. }),
        ) => {
            return Err(format!(
                "the root wrapper does not read this version reader's files yet ({})",
                t.name()
            ));
        }
        InstalledReader::Template(t) if t.is_custom() => {
            return Err(
                "the version reader is an owner-trusted command run as the account, which \
                 root never runs"
                    .to_owned(),
            );
        }
        InstalledReader::Template(t) => {
            return Err(format!(
                "the version reader runs a program as the account ({}), which root never \
                 runs on its behalf",
                t.name()
            ));
        }
    };
    if f.valid() {
        Ok(f)
    } else {
        Err(
            "the version reader's file, or the item's account, is not one the root wrapper's \
             read can name"
                .into(),
        )
    }
}

/// Fixed effect of an exact npm install, acquired by the desk. `bins`
/// includes old and candidate bin names, so removed links are covered too.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NpmEffect {
    pub package: String,
    pub version: String,
    pub bins: Vec<String>,
}
impl NpmEffect {
    pub fn paths(&self) -> Option<Vec<String>> {
        if !ud_root_proto::grammar::npm_version_ok(&self.version)
            || self.bins.len() > ud_root_proto::reply::MAX_BIN_LINKS
        {
            return None;
        }
        ud_root_proto::kinds::npm_paths(&self.package, &self.bins)
    }
}

/// Paths npm reported after running that were not covered before it.
/// Task 28 records these as changed beyond the backup, regardless of the
/// installed-version result. Lifecycle scripts remain an honest limit.
pub fn npm_uncovered(report: &ud_root_proto::NpmReport, covered: &CoveredSet) -> Vec<String> {
    let mut paths = report.bin_links.clone();
    if let Some(p) = ud_root_proto::kinds::npm_package_dir(&report.package) {
        paths.push(p);
    }
    paths.retain(|p| !covered.covers_path(p));
    paths.sort();
    paths.dedup();
    paths
}

/// The run's covered set (DESIGN 14.5 *Coverage*; PLAN Task 27 Part D1):
/// the packages the run's apt backup covers, each with its version before
/// the run or `None` for *absent* (newly installed by the run, so a
/// restore removes it), and the SHA-256 of the manifest that says so, which
/// the next `backup` and the `restore` name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoveredSet {
    pub manifest_sha256: String,
    pub packages: BTreeMap<String, Option<String>>,
    /// Of the packages with a version, the architecture installed when each
    /// was covered, as the wrapper's report gives it. An earlier build's
    /// record has none.
    pub architectures: BTreeMap<String, String>,
    /// The paths the run's backup covers (PLAN Task 27 Part D2a), each as
    /// its report says: what it was before the run (or *absent*), its
    /// entries and bytes.
    pub paths: BTreeMap<String, CoveredPath>,
    pub compose: Option<ud_root_proto::CoveredCompose>,
    /// Set while the manifest's commit is not confirmed (review P168-C4,
    /// P169-C2): nothing is signed on the run's backup or packages until
    /// [`CoveredSet::reconcile`] resolves it.
    pub pending: Option<PendingCommit>,
}

/// An unconfirmed commit of the run's manifest (review P169-C2): the
/// `backup` request that reported it, whose `status` reconciles it with the
/// host, and the set before it, which the desk falls back to if the commit
/// did not happen or did not survive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingCommit {
    pub request: RequestId,
    /// `None` before the run's first backup.
    pub prior: Option<Box<CoveredSet>>,
}

/// What a `backup`'s outcome says of the run's manifest.
enum Said<'a> {
    /// A report (the client has checked it against [`Outcome::valid`]).
    Report(&'a ud_root_proto::BackupReport),
    /// Unchanged: a refusal, or no outcome at all for a request that
    /// ended, was stopped, interrupted or cancelled before start (it writes
    /// its intent record before any rename, so none happened).
    Unchanged,
    /// No outcome yet for a request still claimed or running, or unknown.
    NotEnded,
}

/// What the `status` call for a `backup` request says (review P170-C1):
/// a failed call (`Err`, an unreadable outcome on the host included) or a
/// request not yet ended that carries no outcome concludes nothing
/// ([`SignError::Unresolved`]); an outcome is read whatever the state, the
/// step writing its final one last (review P171 note); only
/// a request that ended **with no outcome at all** reads as unchanged, the
/// wrapper having told a genuinely absent outcome from an unreadable one.
fn said<'a>(status: Result<&'a Reply, &ClientError>) -> Result<Said<'a>, SignError> {
    let reply = status.map_err(|_| SignError::Unresolved)?;
    let Some(o) = reply.outcome.as_ref() else {
        return Ok(match reply.state {
            State::Ended
            | State::StoppedAfterStart
            | State::Interrupted
            | State::CancelledBeforeStart => Said::Unchanged,
            State::Unknown
            | State::Claimed
            | State::Started
            | State::Running
            | State::Uncertain => Said::NotEnded,
        });
    };
    if o.verb != "backup" {
        return Err(SignError::Invalid("not a backup's outcome"));
    }
    match (&o.backup, &o.refused) {
        (Some(r), None) if r.valid() => Ok(Said::Report(r)),
        // The host has a manifest the desk cannot account for.
        (None, Some(f)) if f.code == Refusal::BackupUnusable => {
            Err(SignError::Unreconciled("backup_unusable"))
        }
        (None, Some(f)) if f.code == Refusal::ManifestChanged => {
            Err(SignError::Unreconciled("manifest_changed"))
        }
        (None, Some(_)) => Ok(Said::Unchanged),
        _ => Err(SignError::Invalid("not a backup's outcome")),
    }
}

fn architectures(report: &ud_root_proto::BackupReport) -> BTreeMap<String, String> {
    report
        .packages
        .iter()
        .filter_map(|c| {
            let a = c.deb.as_ref()?.architecture.clone()?;
            Some((c.package.clone(), a))
        })
        .collect()
}

impl CoveredSet {
    pub fn covers(&self, package: &str) -> bool {
        self.packages.contains_key(package)
    }

    /// The first package kept with no recorded architecture: its file is
    /// neither relied on nor restored.
    pub fn unrecorded(&self) -> Option<&str> {
        self.packages
            .iter()
            .find(|(p, v)| v.is_some() && !self.architectures.contains_key(*p))
            .map(|(p, _)| p.as_str())
    }

    fn relied_on(&self, package: &str) -> bool {
        self.packages
            .get(package)
            .is_some_and(|v| v.is_none() || self.architectures.contains_key(package))
    }

    /// `package`'s recorded architecture, where `version` is the one it was
    /// covered at.
    pub fn architecture_at(&self, package: &str, version: Option<&str>) -> Option<String> {
        version?;
        (self.packages.get(package)?.as_deref() == version)
            .then(|| self.architectures.get(package).cloned())?
    }

    /// Whether `path` is one of the covered paths or lies within one
    /// (PLAN Task 27 Part D2a): restoring that path puts it back.
    pub fn covers_path(&self, path: &str) -> bool {
        self.paths.keys().any(|k| within(path, k))
    }

    /// The run's covered set after the `backup` request `request` of
    /// `asked` (the packages, or for `backup path` the paths, it named),
    /// which extended `prior` (`None` before the run's first),
    /// from the result of its last `status` call (review P170-C1: a failed
    /// call, or a request not ended, is [`SignError::Unresolved`], and the
    /// caller keeps what it had; a request ended with no outcome at all
    /// renamed nothing, since it writes its intent record before the
    /// rename):
    /// - a report: it must cover every package or path asked for, and every
    ///   package and path `prior` covered with the same record (each is
    ///   recorded once), else [`SignError::Invalid`]; marked `unconfirmed`,
    ///   the set is pending on `request`, keeping `prior`;
    /// - any refusal but those below, or no outcome: `prior`, unchanged;
    /// - `backup_unusable` or `manifest_changed`:
    ///   [`SignError::Unreconciled`]. A `manifest_changed` is never taken
    ///   as leave to adopt the host's digest.
    pub fn after_backup(
        prior: Option<&CoveredSet>,
        asked: &[String],
        request: &RequestId,
        status: Result<&Reply, &ClientError>,
    ) -> Result<Option<CoveredSet>, SignError> {
        if prior.is_some_and(|p| p.pending.is_some()) {
            return Err(SignError::Unconfirmed("backup"));
        }
        let report = match said(status)? {
            Said::Unchanged => return Ok(prior.cloned()),
            Said::NotEnded => return Err(SignError::Unresolved),
            Said::Report(r) => r,
        };
        let next = CoveredSet {
            manifest_sha256: report.manifest_sha256.clone(),
            packages: report
                .packages
                .iter()
                .map(|c| (c.package.clone(), c.version.clone()))
                .collect(),
            architectures: architectures(report),
            paths: report
                .paths
                .iter()
                .map(|p| (p.path.clone(), p.clone()))
                .collect(),
            compose: report.compose.clone(),
            pending: report.unconfirmed.then(|| PendingCommit {
                request: request.clone(),
                prior: prior.cloned().map(Box::new),
            }),
        };
        let kept = prior.is_none_or(|p| {
            p.packages
                .iter()
                .all(|(k, v)| next.packages.get(k) == Some(v))
                && p.architectures
                    .iter()
                    .all(|(k, v)| next.architectures.get(k) == Some(v))
                && p.paths.iter().all(|(k, v)| next.paths.get(k) == Some(v))
                && p.compose
                    .as_ref()
                    .is_none_or(|c| next.compose.as_ref() == Some(c))
        });
        // A package name never starts with `/`; a path always does.
        let asked_ok = asked.iter().all(|a| {
            if a.starts_with('/') {
                next.paths.contains_key(a)
            } else {
                next.covers(a)
            }
        });
        if !kept || !asked_ok {
            return Err(SignError::Invalid(
                "the backup's manifest does not cover what the run's covered set and the request \
                 name",
            ));
        }
        Ok(Some(next))
    }

    /// Adopt a compose backup only when it names the requested file and
    /// exactly the requested services, preserving every earlier record.
    pub fn after_compose_backup(
        prior: Option<&CoveredSet>,
        request: &RequestId,
        file: &str,
        services: &[String],
        status: Result<&Reply, &ClientError>,
    ) -> Result<Option<CoveredSet>, SignError> {
        if let Said::Report(r) = said(status)? {
            let c = r
                .compose
                .as_ref()
                .ok_or(SignError::Invalid("no compose backup report"))?;
            let mut names = services.to_vec();
            names.sort();
            if c.file != file
                || c.images.iter().map(|i| &i.service).ne(names.iter())
                || c.paths()
                    .iter()
                    .any(|p| !r.paths.iter().any(|k| within(p, &k.path)))
            {
                return Err(SignError::Invalid(
                    "compose backup does not cover the request",
                ));
            }
        }
        Self::after_backup(prior, &[], request, status)
    }

    /// A pending set reconciled through the `status` of the request that
    /// reported it (review P169-C2), `status` being that call's result (a
    /// failed call is [`SignError::Unresolved`]: the set stays pending,
    /// review P170-C1): the
    /// same report confirmed is this set confirmed; still unconfirmed, it
    /// stays pending; a refusal (the manifest unchanged: the rename never
    /// happened or did not survive) rebinds the set before it (`None`
    /// before the run's first backup); `backup_unusable` blocks
    /// ([`SignError::Unreconciled`]); a report of another manifest, or no
    /// outcome, is [`SignError::Invalid`]: a request that wrote a report
    /// keeps an outcome. A set not pending is returned as it is.
    pub fn reconcile(
        &self,
        status: Result<&Reply, &ClientError>,
    ) -> Result<Option<CoveredSet>, SignError> {
        let Some(p) = &self.pending else {
            return Ok(Some(self.clone()));
        };
        let reply = status.map_err(|_| SignError::Unresolved)?;
        if reply.outcome.is_none() {
            return Err(SignError::Invalid(
                "a pending backup's request has no outcome",
            ));
        }
        match said(Ok(reply))? {
            Said::Unchanged => Ok(p.prior.as_deref().cloned()),
            Said::NotEnded => Err(SignError::Unresolved),
            Said::Report(r) if r.manifest_sha256 == self.manifest_sha256 => {
                let same = r.packages.len() == self.packages.len()
                    && r.packages
                        .iter()
                        .all(|c| self.packages.get(&c.package) == Some(&c.version))
                    && architectures(r) == self.architectures
                    && r.paths.len() == self.paths.len()
                    && r.paths.iter().all(|p| self.paths.get(&p.path) == Some(p))
                    && r.compose == self.compose;
                if !same {
                    return Err(SignError::Invalid("the reconciled report is another set"));
                }
                Ok(Some(CoveredSet {
                    pending: if r.unconfirmed {
                        self.pending.clone()
                    } else {
                        None
                    },
                    ..self.clone()
                }))
            }
            Said::Report(_) => Err(SignError::Invalid(
                "the reconciled report names another manifest",
            )),
        }
    }
}

/// The packages `req` would change, or repair, that `covered` does not
/// cover with a file the wrapper has checked against the installed
/// architecture, sorted, each once (DESIGN 14.5 *Coverage*): for `apt-upgrade`,
/// `apt-install` and `apt-repair`, every package of the effect set, and for
/// `apt-repair` every pending package too; nothing for any other verb.
pub fn uncovered(req: &ActRequest, covered: Option<&CoveredSet>) -> Vec<String> {
    let mut names: Vec<&str> = match &req.verb {
        Verb::AptUpgrade(_)
        | Verb::AptUpgradeSystem(_)
        | Verb::AptInstall(_)
        | Verb::AptRepair(_) => req
            .effect_set
            .iter()
            .flatten()
            .map(|e| e.package.as_str())
            .collect(),
        _ => Vec::new(),
    };
    if let Verb::AptRepair(pending) = &req.verb {
        names.extend(pending.iter().map(|(p, _)| p.as_str()));
    }
    names.sort_unstable();
    names.dedup();
    names
        .into_iter()
        .filter(|p| !covered.is_some_and(|c| c.relied_on(p)))
        .map(str::to_owned)
        .collect()
}

/// Why `verb` is refused when its packages could not be added to the
/// run's backup: the refused `backup`'s outcome, as Pi is told it (DESIGN
/// 14.5 *Coverage*: "the verb is refused, and Pi is told why").
pub fn uncoverable(verb: &'static str, backup: &Outcome) -> SignError {
    let code = backup.refused.as_ref().map(|r| r.code);
    let reason = match code {
        Some(Refusal::NoRestoreMaterial) => {
            "no .deb of its installed version can be kept: none saved, none in apt's cache, none \
             offered by a configured repository, and no dpkg-repack rebuild (or it is installed \
             for two architectures)"
        }
        Some(Refusal::BackupLimit) => {
            "the item's backup for this run would exceed 2 GiB, 1024 packages, 128 paths or \
             100000 path entries (or a tree deeper than 128 directories)"
        }
        Some(Refusal::NotInstalled) => {
            "it is on disk but not installed and configured, so its version before the run \
             cannot be recorded"
        }
        Some(Refusal::ManifestChanged) => {
            "the run's manifest on the host is not the one the desk holds"
        }
        Some(Refusal::BackupUnusable) => "the run's backup on the host cannot be read",
        Some(Refusal::ArchitectureUnrecorded) => {
            "the run's backup was taken by an earlier build, which did not record its \
             architecture, so nothing of it is relied on: start a new update"
        }
        // PLAN Task 27 Part D2a: the path kind.
        Some(Refusal::PathRefused) => {
            "it is a refused path (DESIGN 14.5), holds one (a .ssh directory beneath it, say), \
             names a component reserved for the root wrapper (.ud-probe-), or overlaps a path \
             the run's backup already covers"
        }
        Some(Refusal::EntryUnsupported) => {
            "it holds an entry the backup cannot keep and restore exactly (a FIFO, socket or \
             device, a file with more than one link, another file system, or a name or \
             attribute out of bounds)"
        }
        Some(Refusal::PathParentUnusable) => {
            "a directory above it is a link, or not root's alone, so it is not a root path"
        }
        Some(Refusal::RestoreUnsupported) => {
            "its parent's file system lacks the atomic renames a restore needs \
             (RENAME_EXCHANGE, RENAME_NOREPLACE)"
        }
        Some(Refusal::StagingEntry) => {
            "a name the backup's probe uses beside it is taken (left by a stopped request, or \
             another entry); the owner removes it"
        }
        Some(other) => other.as_str(),
        None => "the backup did not finish",
    };
    let named = backup
        .package
        .clone()
        .or_else(|| backup.refused.as_ref().and_then(|r| r.detail.clone()));
    SignError::Uncoverable {
        verb,
        package: named.unwrap_or_else(|| "a package".into()),
        reason: reason.to_owned(),
    }
}

impl Scope<'_> {
    pub fn ids(&self) -> (&str, &str, &str) {
        match self.context {
            Context::Run { run_id, item } => (&item.host_id, run_id, &item.item_id),
            Context::Check {
                check_id,
                host_id,
                record_id,
                ..
            } => (host_id, check_id, record_id),
            Context::Host {
                check_id, host_id, ..
            } => (host_id, check_id, ud_core::system::SYSTEM_RECORD),
        }
    }

    /// The host's enrolment revision the scope was built under: the
    /// snapshot's in a run, the prepared check's outside one.
    pub fn enrolment_rev(&self) -> i64 {
        match self.context {
            Context::Run { item, .. } => item.enrolment_rev,
            Context::Check { enrolment_rev, .. } | Context::Host { enrolment_rev, .. } => {
                enrolment_rev
            }
        }
    }

    fn in_run(&self) -> bool {
        matches!(self.context, Context::Run { .. })
    }
}

/// A verb-typed `act`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActRequest {
    pub id: RequestId,
    pub verb: Verb,
    /// For the verbs that take one ([`Verb::takes_effect_set`]).
    pub effect_set: Option<Vec<Effect>>,
    /// For an approved action (DESIGN 14.6); no verb takes one yet.
    pub approval_id: Option<String>,
    /// `apt-upgrade` of an item whose click froze its candidates' origins
    /// (PLAN Task 33 Batch 1): exactly that set, which the wrapper checks
    /// again inside the call. The desk attaches it from the snapshot
    /// ([`frozen_origins`]); the signer refuses any other.
    pub origins: Option<Vec<ud_root_proto::origin::AptOrigin>>,
    /// Review P328 (DESIGN 15.2.8 *The comparison vector*): the state the
    /// host must be in before this mutation, which the wrapper compares
    /// under dpkg's frontend lock and holds through it. Required on every
    /// mutation of a run whose backup covers packages ([`sign_act`]).
    pub vector: Option<ud_root_proto::message::Vector>,
}

/// A signed message, ready to send. It holds the HMAC, never the request
/// key: only the reply key derived from the HMAC (review P226-C1), which
/// opens the wrapper's reply to this one message and signs nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signed {
    pub request_id: String,
    pub host_id: String,
    pub run_id: String,
    pub item_id: String,
    pub kind: Kind,
    /// The output offset signed in a `status` or `cancel`.
    pub output_from: Option<u64>,
    pub frame: Vec<u8>,
    /// Opens the reply to this message ([`ud_root_proto::seal::open`]).
    pub reply_key: ReplyKey,
    /// When it was signed, Unix seconds on the desk's clock (review
    /// P230-C1: the run gate holds a `go`'s to its command's deadline).
    pub signed_at: i64,
    /// When the message expires, Unix seconds on the desk's clock: the
    /// host refuses it from then on. The run gate records it for an `act`
    /// before the frame can leave the desk (review P228-C1).
    pub expires_at: i64,
}

/// The frame of `msg` under `key`, and its reply key.
fn frame_of(msg: &Message, key: &dyn RequestMac) -> Result<(Vec<u8>, ReplyKey), SignError> {
    let (frame, mac) = ud_root_proto::encode_with_mac(msg, key).map_err(|e| match e {
        Refusal::KeyUnusable => SignError::Key,
        other => SignError::Invalid(other.as_str()),
    })?;
    let reply_key = ReplyKey::derive(key, &mac).ok_or(SignError::Key)?;
    Ok((frame, reply_key))
}

/// The checks every message passes before it is signed.
fn host_ready(scope: &Scope<'_>) -> Result<(), SignError> {
    let offset = scope.capability.clock_offset_ms;
    if offset.unsigned_abs() > MAX_CLOCK_OFFSET_MS.unsigned_abs() {
        return Err(SignError::ClockOffset(offset));
    }
    // Only a wrapper that is the desk's trusted release is signed for, and
    // in a run, only the one the item's snapshot names (review P194-C1).
    let Some(trusted) = scope.capability.actionable_wrapper() else {
        return Err(SignError::NoWrapper);
    };
    let item_wrapper = match scope.context {
        Context::Run { item, .. } => item.wrapper.as_ref() == Some(trusted),
        Context::Check { .. } | Context::Host { .. } => true,
    };
    if !item_wrapper {
        return Err(SignError::NoWrapper);
    }
    Ok(())
}

/// Whether `scope` is still current (review P196-C1): `latest` is the
/// host's latest stored enrolment revision with its capability record, and
/// `trusted` the desk's trusted wrapper release, both as the store holds
/// them now. The scope's revision must be the latest, and the latest record
/// must hold an actionable wrapper ([`HostCapability::actionable_wrapper`])
/// that is the scope's own and the trusted release, with a clock offset
/// still within the window. [`host_ready`] checks the scope's own
/// capability; this checks it has not been replaced since.
pub fn scope_current(
    scope: &Scope<'_>,
    latest: Option<(i64, &HostCapability)>,
    trusted: Option<&WrapperInstall>,
) -> Result<(), SignError> {
    let Some((rev, capability)) = latest else {
        return Err(SignError::StaleHostScope(
            "the host has no enrolment record",
        ));
    };
    if rev != scope.enrolment_rev() {
        return Err(SignError::StaleHostScope(
            "the host's enrolment record changed since this scope was taken; re-check the host",
        ));
    }
    let Some(wrapper) = capability.actionable_wrapper() else {
        return Err(SignError::StaleHostScope(
            "the host's latest record holds no trusted wrapper",
        ));
    };
    if scope.capability.actionable_wrapper() != Some(wrapper) {
        return Err(SignError::StaleHostScope(
            "the scope's wrapper is not the one the host's latest record holds",
        ));
    }
    if trusted.is_none_or(|t| t.sha256 != wrapper.sha256) {
        return Err(SignError::StaleHostScope(
            "the host's wrapper is not the desk's trusted release",
        ));
    }
    if capability.clock_offset_ms.unsigned_abs() > MAX_CLOCK_OFFSET_MS.unsigned_abs() {
        return Err(SignError::StaleHostScope(
            "the host's latest clock offset is more than 2 minutes",
        ));
    }
    Ok(())
}

/// The application signer's gate (review P196-C1): runs `sign` only if
/// `scope` is current ([`scope_current`]) against the store's latest
/// enrolment revision for the scope's host and its trusted release, read in
/// the same `BEGIN IMMEDIATE` transaction `sign` runs within
/// ([`ud_store::Store::with_latest_enrolment`]). Every capability write
/// (`record_host_enrolment*`, `trust_wrapper_release`) takes the same
/// write lock, so one committed before the gate began is seen, and one not
/// yet committed commits only after the signature exists. `sign` must not
/// use the store. A store failure refuses too.
pub fn under_current_scope<R>(
    store: &ud_store::Store,
    scope: &Scope<'_>,
    sign: impl FnOnce() -> Result<R, SignError>,
) -> Result<R, SignError> {
    let (host_id, _, _) = scope.ids();
    store
        .with_latest_enrolment(host_id, |latest, trusted| {
            scope_current(
                scope,
                latest.map(|l| (l.rev, &l.enrolment.capability)),
                trusted.map(|t| &t.release),
            )?;
            sign()
        })
        .unwrap_or(Err(SignError::StaleHostScope(
            "the host's record could not be read",
        )))
}

/// A run-scoped message (PLAN Task 28 Part A): an `act` for a command the
/// run's ledger admitted, the `go` that starts it (review P229), or a
/// `status` or `cancel` of one.
#[derive(Debug, Clone, Copy)]
pub enum RunMessage<'a> {
    Act(&'a ActRequest),
    /// Review P229: the claim nonce of the sealed *claimed* answer; and
    /// (review P230-C1) the command's deadline, which caps its expiry.
    Go {
        id: &'a RequestId,
        nonce: &'a str,
        not_after: DateTime<Utc>,
    },
    Status {
        id: &'a RequestId,
        output_from: Option<u64>,
    },
    Cancel {
        id: &'a RequestId,
        output_from: Option<u64>,
    },
}

impl RunMessage<'_> {
    /// The request id, which is the ledger command's id.
    pub fn id(&self) -> &RequestId {
        match self {
            RunMessage::Act(r) => &r.id,
            RunMessage::Go { id, .. }
            | RunMessage::Status { id, .. }
            | RunMessage::Cancel { id, .. } => id,
        }
    }
}

/// The ledger's text of a root command (PLAN Task 28 Part A): its verb,
/// arguments and effect set as canonical JSON. The run's ledger stores it
/// at admission, and the run gate signs an `act` only for a command whose
/// stored text is exactly this.
pub fn ledger_request(req: &ActRequest) -> String {
    let mut v = serde_json::json!({
        "verb": req.verb.name(),
        "args": req.verb.args(),
        "effect_set": req.effect_set,
    });
    // PLAN Task 33 Batch 1: the frozen origins an `apt-upgrade` carries
    // are part of what the ledger admitted; a request without them keeps
    // its earlier text.
    if let Some(o) = &req.origins {
        v["origins"] = serde_json::json!(o);
    }
    // Review P328: the comparison vector likewise.
    if let Some(b) = &req.vector {
        v["vector"] = serde_json::json!(b);
    }
    ud_core::canonical::canonical_json(&v)
        .ok()
        .and_then(|b| String::from_utf8(b).ok())
        .unwrap_or_else(|| v.to_string())
}

/// Whether a run-scoped `msg` lies within what the run's ledger admitted
/// (PLAN Task 28 Part A; DESIGN 14.5 *Commands*: commands only through the
/// desk, during an update the owner started, each recorded before it is
/// sent). `gate` is read in the same transaction as the signature
/// ([`ud_store::Store::with_run_gate_recording`]). Required:
/// - the scope is a run's, and the run exists with that id;
/// - the scope's item is the run's item exactly as its click snapshot
///   holds it;
/// - for an `act`: the run is *running* and not stopped, and the request id
///   names a root command of this run's ledger that is *running*, whose
///   stored text is the request's ([`ledger_request`]);
/// - for a `go` (review P229): the same run and command conditions, the
///   command's `act` signed, and no `go` signed for it yet: at most one
///   `go` per command. The nonce is the sealed *claimed* answer's, which
///   the caller read; a wrong one starts nothing (`nonce_mismatch`). Review
///   P230-C1: its `not_after` is no later than the command's deadline, and
///   [`under_current_run`] holds the signed `go` to that deadline too;
/// - for a `status` or `cancel` (**designer's call**): the request id
///   names a root command of this run's ledger in any state, the run in
///   any state (review P228-C1: before a quarantine is lifted the desk
///   asks and closes a run's outstanding requests, whose run may have
///   ended *failed, not restored* or *stopped after change*). They start
///   nothing: they are how the desk learns whether a command ended, and a
///   `cancel` only bars a request that never started.
pub fn run_current(
    scope: &Scope<'_>,
    msg: &RunMessage<'_>,
    gate: &ud_store::RunGate,
) -> Result<(), SignError> {
    let Context::Run { run_id, item } = scope.context else {
        return Err(SignError::RunGate("the scope is not a run's"));
    };
    let Some(run) = gate.run.as_ref().filter(|r| r.run_id == run_id) else {
        return Err(SignError::RunGate("the run is unknown"));
    };
    if gate.item.as_ref() != Some(item) {
        return Err(SignError::RunGate(
            "the scope's item is not the run's item as its click snapshot holds it",
        ));
    }
    let Some(cmd) = gate
        .command
        .as_ref()
        .filter(|c| c.command_id == msg.id().as_str() && c.kind == ud_store::CommandKind::Root)
    else {
        return Err(SignError::RunGate(
            "the request id names no root command of the run's ledger",
        ));
    };
    match msg {
        RunMessage::Act(req) => {
            if run.state != ud_store::RUN_RUNNING || run.stop_requested_at.is_some() {
                return Err(SignError::RunGate("the run is not running"));
            }
            if cmd.state != ud_store::CMD_RUNNING {
                return Err(SignError::RunGate("the ledger command is not running"));
            }
            if cmd.request_json != ledger_request(req) {
                return Err(SignError::RunGate(
                    "the request is not the command the ledger admitted",
                ));
            }
        }
        RunMessage::Go { .. } => {
            if run.state != ud_store::RUN_RUNNING || run.stop_requested_at.is_some() {
                return Err(SignError::RunGate("the run is not running"));
            }
            if cmd.state != ud_store::CMD_RUNNING {
                return Err(SignError::RunGate("the ledger command is not running"));
            }
            if !gate.act_signed {
                return Err(SignError::RunGate("the command's act was never signed"));
            }
            if gate.go_signed {
                return Err(SignError::RunGate("the command's go was signed already"));
            }
            if let RunMessage::Go { not_after, .. } = msg
                && *not_after > cmd.deadline_at
            {
                return Err(SignError::RunGate(
                    "the go would outlive the command's deadline",
                ));
            }
        }
        RunMessage::Status { .. } | RunMessage::Cancel { .. } => {}
    }
    Ok(())
}

/// The application signer's gate for a run (PLAN Task 28 Part A): runs
/// `sign` only if the scope is current ([`scope_current`], with the
/// snapshot's enrolment revision and wrapper) and the message is within
/// the run's ledger ([`run_current`]), both read in one `BEGIN IMMEDIATE`
/// transaction within which `sign` runs. `sign` must not use the store. A
/// store failure refuses too. Review P228-C1: a signed `act` is recorded,
/// with its expiry, in the same transaction
/// ([`ud_store::Store::with_run_gate_recording`]); if that write or its
/// commit fails, the frame is dropped and nothing is sent. Review P229:
/// so is a signed `go`, which is what starts the request, and what makes
/// it outstanding until a sealed answer shows it terminal.
pub fn under_current_run(
    store: &ud_store::Store,
    scope: &Scope<'_>,
    msg: &RunMessage<'_>,
    sign: impl FnOnce() -> Result<Signed, SignError>,
) -> Result<Signed, SignError> {
    let Context::Run { run_id, item } = scope.context else {
        return Err(SignError::RunGate("the scope is not a run's"));
    };
    let recorded = matches!(msg, RunMessage::Act(_) | RunMessage::Go { .. });
    let is_go = matches!(msg, RunMessage::Go { .. });
    store
        .with_run_gate_recording(
            &item.host_id,
            run_id,
            msg.id().as_str(),
            |latest, trusted, gate| {
                let signed = scope_current(
                    scope,
                    latest.map(|l| (l.rev, &l.enrolment.capability)),
                    trusted.map(|t| &t.release),
                )
                .and_then(|()| run_current(scope, msg, gate))
                .and_then(|()| sign())
                .and_then(|s| go_within_deadline(s, is_go, gate));
                let expires = match &signed {
                    Ok(s) if recorded => DateTime::from_timestamp(s.expires_at, 0),
                    _ => None,
                };
                if recorded && signed.is_ok() && expires.is_none() {
                    return (
                        Err(SignError::Invalid("the message's expiry is not a time")),
                        None,
                    );
                }
                let signing = expires.map(|at| {
                    if is_go {
                        ud_store::Signing::Go(at)
                    } else {
                        ud_store::Signing::Act(at)
                    }
                });
                (signed, signing)
            },
        )
        .unwrap_or(Err(SignError::StaleHostScope(
            "the host's record could not be read",
        )))
}

/// Review P230-C1, the run gate's own rule: a signed `go` is kept (and
/// recorded) only when it was signed at least the least life before, and
/// expires no later than, its command's deadline as the ledger holds it
/// ([`go_expiry`]), whatever the caller asked. So no `go`
/// leaves the desk late, nor lives past the deadline on the host's clock.
fn go_within_deadline(
    s: Signed,
    is_go: bool,
    gate: &ud_store::RunGate,
) -> Result<Signed, SignError> {
    if !is_go {
        return Ok(s);
    }
    let Some(deadline) = gate.command.as_ref().map(|c| c.deadline_at.timestamp()) else {
        return Err(SignError::RunGate(
            "the request id names no root command of the run's ledger",
        ));
    };
    if s.expires_at > deadline || s.expires_at.saturating_sub(s.signed_at) < GO_MIN_LIFETIME_SECS {
        return Err(SignError::RunGate(
            "the command's deadline leaves no time to start it",
        ));
    }
    Ok(s)
}

/// Signs `msg` for the run in `scope` (no gate: the caller holds it).
pub fn sign_run_message(
    key: &dyn RequestMac,
    msg: &RunMessage<'_>,
    scope: &Scope<'_>,
    now: DateTime<Utc>,
) -> Result<Signed, SignError> {
    match *msg {
        RunMessage::Act(req) => sign_act(key, req, scope, now),
        RunMessage::Go {
            id,
            nonce,
            not_after,
        } => sign_go(key, id, nonce, not_after, scope, now),
        RunMessage::Status { id, output_from } => sign_status(key, id, output_from, scope, now),
        RunMessage::Cancel { id, output_from } => sign_cancel(key, id, output_from, scope, now),
    }
}

/// The signer of run-scoped messages (PLAN Task 28 Part A). The
/// application's (`AppState`) signs only under [`under_current_run`].
pub trait RunSigner: Send + Sync {
    fn sign_run(&self, msg: RunMessage<'_>, scope: &Scope<'_>) -> Result<Signed, SignError>;
}

/// The item's Debian packages, if it is an apt item.
fn apt_packages(update: &Update) -> Option<&[String]> {
    match update {
        Update::Apt { packages } => Some(packages),
        _ => None,
    }
}

/// `packages` all among the item's apt packages.
fn within_packages(
    name: &'static str,
    packages: &[String],
    scope: &Scope<'_>,
) -> Result<(), SignError> {
    let item =
        apt_packages(scope.update).ok_or(SignError::NotWithinItem(name, "not an apt item"))?;
    if packages.iter().all(|p| item.contains(p)) {
        Ok(())
    } else {
        Err(SignError::NotWithinItem(
            name,
            "a package that is not one of the item's update.packages",
        ))
    }
}

fn system_click<'a>(scope: &Scope<'a>) -> Option<&'a ud_core::click::SystemClick> {
    match scope.context {
        Context::Run { item, .. } => item.system.as_ref(),
        _ => None,
    }
}

fn system_selection<'a>(
    name: &'static str,
    scope: &Scope<'a>,
) -> Result<&'a ud_core::system::Selection, SignError> {
    match scope.context {
        Context::Run { item, .. } => item
            .system
            .as_ref()
            .map(|s| &s.selection)
            .ok_or(SignError::NotWithinItem(name, "not a system row's run")),
        _ => Err(SignError::OutsideRun(name)),
    }
}

fn system_operation(v: &Verb) -> bool {
    matches!(
        v,
        Verb::AptRefresh
            | Verb::AptPlanSystem(_)
            | Verb::AptUpgradeSystem(_)
            | Verb::DebInstalled(_)
            | Verb::BackupApt { .. }
            | Verb::BackupKeep { .. }
            | Verb::RestoreApt { .. }
            | Verb::HostFacts
            | Verb::JournalRead { .. }
            | Verb::ProcRead(_)
            | Verb::Service { .. }
            | Verb::ComposeStatus { .. }
    )
}

/// Whether `req` lies within the item's snapshot (DESIGN 14.4, *Signed
/// only for*). Each verb's arm is filled by the part that performs it:
/// Part C2a `apt-refresh`, `apt-plan` and `apt-upgrade`'s package limit,
/// Part C2b the other apt verbs, Part D the compose, npm and service verbs
/// and the coverage gate (14.5).
///
/// - `apt-refresh`: an apt item; in a run or outside one.
/// - `apt-plan <pkg>…`: each package one of the item's `update.packages`;
///   in a run or outside one.
/// - `apt-upgrade <pkg>…`: during the item's run, each package one of its
///   `update.packages`, an effect set with no removal, every package of it
///   covered ([`uncovered`]; else [`SignError::Uncovered`], PLAN Task 27
///   Part D1).
/// - `apt-plan-install <pkg>…`, `apt-plan-repair` (Part C2b): during the
///   item's run, any package of the grammar (owner decision 40).
/// - `apt-install <pkg>…`, `apt-repair <pkg>=<ver>…`: during the run, a
///   planned set with no removal, covered as `apt-upgrade`'s is (for the
///   repair, its pending packages too).
/// - `apt-keep <pkg>=<ver>…`: in a run or outside one, each package one of
///   the item's `update.packages` and installed at exactly that version in
///   [`Scope::installed`].
/// - `backup apt <key> <prev> <pkg>…` and `restore apt <key> <manifest>`
///   (Part D1): only for the run's own manifest: during the item's run,
///   whose id can name the run's backup directory, `key` the item's
///   `item_key`, and the manifest named the one the run's covered set
///   holds (`prev` none exactly before the first backup; a restore needs
///   one). `backup` names only packages the run's backup does not cover
///   yet, of any name (an `apt-install` during a fix may bring any).
/// - `backup path <key> <prev> <path>…`, `restore path <key> <manifest>`
///   and `discard-replaced <key> <manifest>` (Part D2a): only for the
///   run's own manifest, as the apt kind. `backup path` names only paths
///   the run's backup does not cover (none within or holding a covered
///   one), none a refused path (`ud_core::machine::backup_path_refusal`,
///   the wrapper's own rule) and none that is or holds one of the host's
///   account homes ([`Scope::account_homes`]; unknown homes refuse every
///   path). The two others need a covered path. Part D2b's npm gate uses
///   the directory and bin paths in `NpmEffect`; compose mutations require
///   saved images and the compose/env paths in `CoveredSet::compose`.
/// - With a pending covered set (review P168-C4, P169-C2), none of
///   `apt-upgrade`, `apt-install`, `apt-repair`, `backup`, `restore` and
///   `discard-replaced` is signed ([`SignError::Unconfirmed`]): the desk
///   reconciles it first.
pub fn within_snapshot(req: &ActRequest, scope: &Scope<'_>) -> Result<(), SignError> {
    let name = req.verb.name();
    if let Context::Host { .. } = scope.context {
        return match &req.verb {
            Verb::AptRefresh | Verb::HostFacts => Ok(()),
            Verb::AptPlanSystem(p) if p.is_empty() => Ok(()),
            _ => Err(SignError::NotWithinItem(
                name,
                "not a read of the host's system packages",
            )),
        };
    }
    if system_click(scope).is_some() && !system_operation(&req.verb) {
        return Err(SignError::NotWithinItem(
            name,
            "not an operation of the system packages row",
        ));
    }
    match &req.verb {
        Verb::AptRefresh => within_packages(name, &[], scope),
        Verb::AptPlan(p) => within_packages(name, p, scope),
        Verb::AptPlanSystem(p) if p.is_empty() => match scope.context {
            Context::Run { item, .. } if item.system.is_some() => Ok(()),
            Context::Run { .. } => Err(SignError::NotWithinItem(name, "not a system row's run")),
            Context::Check { .. } | Context::Host { .. } => Err(SignError::NotWithinItem(
                name,
                "the vector is read in the host's own check",
            )),
        },
        Verb::AptPlanSystem(p) => {
            let sel = system_selection(name, scope)?;
            if !p.iter().all(|x| sel.selected.iter().any(|(s, _)| s == x)) {
                return Err(SignError::NotWithinItem(
                    name,
                    "a package outside the selected set",
                ));
            }
            Ok(())
        }
        Verb::AptUpgradeSystem(p) => {
            let sel = system_selection(name, scope)?;
            if *p != sel.selected_names() {
                return Err(SignError::NotWithinItem(
                    name,
                    "not the frozen selected set",
                ));
            }
            if req.origins != frozen_origins(scope) {
                return Err(SignError::NotWithinItem(
                    name,
                    "not the candidates' origins the click froze",
                ));
            }
            let effects = req.effect_set.as_deref().unwrap_or_default();
            let fits = |e: &ud_root_proto::Effect| match sel
                .selected
                .iter()
                .find(|(s, _)| *s == e.package)
            {
                Some((_, frozen)) => e.candidate.as_deref() == Some(frozen.as_str()),
                None => {
                    e.installed.is_none()
                        && e.candidate.is_some()
                        && !sel.excluded.iter().any(|(x, _)| *x == e.package)
                }
            };
            if effects.is_empty() || !effects.iter().all(fits) {
                return Err(SignError::Invalid(
                    "apt-upgrade-system needs a planned effect set within the frozen selection",
                ));
            }
            covered(name, req, scope)
        }
        Verb::AptUpgrade(p) => {
            if !scope.in_run() {
                return Err(SignError::OutsideRun(name));
            }
            within_packages(name, p, scope)?;
            // PLAN Task 33 Batch 1 (DESIGN 15.2.2): exactly the origins the
            // click froze, or none for an item that froze none.
            if req.origins != frozen_origins(scope) {
                return Err(SignError::NotWithinItem(
                    name,
                    "not the candidates' origins the click froze",
                ));
            }
            let effects = req.effect_set.as_deref().unwrap_or_default();
            if effects.is_empty() || effects.iter().any(|e| e.candidate.is_none()) {
                return Err(SignError::Invalid(
                    "apt-upgrade needs a planned effect set with no removal",
                ));
            }
            covered(name, req, scope)
        }
        // PLAN Task 27 Part C2b. The plans change nothing but apt's cache;
        // owner decision 40 allows them, and the installs, during the
        // item's run for any package matching the pattern.
        Verb::AptPlanInstall(_) | Verb::AptPlanRepair => {
            if scope.in_run() {
                Ok(())
            } else {
                Err(SignError::OutsideRun(name))
            }
        }
        Verb::AptInstall(_) => {
            if !scope.in_run() {
                return Err(SignError::OutsideRun(name));
            }
            let effects = req.effect_set.as_deref().unwrap_or_default();
            if effects.is_empty() || effects.iter().any(|e| e.candidate.is_none()) {
                return Err(SignError::Invalid(
                    "apt-install needs a planned effect set with no removal",
                ));
            }
            covered(name, req, scope)
        }
        Verb::AptRepair(pending) => {
            if !scope.in_run() {
                return Err(SignError::OutsideRun(name));
            }
            let effects = req.effect_set.as_deref().unwrap_or_default();
            if effects.iter().any(|e| e.candidate.is_none())
                || (effects.is_empty() && pending.is_empty())
            {
                return Err(SignError::Invalid(
                    "apt-repair needs a planned pending set or effect set, with no removal",
                ));
            }
            covered(name, req, scope)
        }
        Verb::AptKeep(pairs) => {
            let item = apt_packages(scope.update)
                .ok_or(SignError::NotWithinItem(name, "not an apt item"))?;
            let installed = |p: &String, v: &String| {
                scope.installed.iter().any(|f| {
                    f.name == *p && f.installed && f.version.as_deref() == Some(v.as_str())
                })
            };
            if pairs
                .iter()
                .all(|(p, v)| item.contains(p) && installed(p, v))
            {
                Ok(())
            } else {
                Err(SignError::NotWithinItem(
                    name,
                    "a package that is not one of the item's, or not installed at that version",
                ))
            }
        }
        Verb::BackupApt {
            key,
            prev,
            packages,
        } => {
            not_pending(name, scope)?;
            own_manifest(name, key, prev.as_deref(), scope)?;
            if packages
                .iter()
                .any(|p| scope.covered.is_some_and(|c| c.relied_on(p)))
            {
                return Err(SignError::NotWithinItem(
                    name,
                    "a package the run's backup already covers",
                ));
            }
            Ok(())
        }
        Verb::RestoreApt { key, manifest } => {
            let Some(covered) = scope.covered else {
                return Err(SignError::NotWithinItem(name, "the run has no backup"));
            };
            not_pending(name, scope)?;
            // Review P325-C2: an expected restore names only packages the
            // backup covers, each to its backed-up state.
            if let Some(expected) = req.effect_set.as_deref() {
                let fits = |e: &ud_root_proto::Effect| {
                    covered.packages.get(&e.package) == Some(&e.candidate)
                };
                if !expected.iter().all(fits) {
                    return Err(SignError::NotWithinItem(
                        name,
                        "an expected restore outside the run's backup",
                    ));
                }
            }
            own_manifest(name, key, Some(manifest), scope)
        }
        Verb::BackupPath { key, prev, paths } => {
            not_pending(name, scope)?;
            own_manifest(name, key, prev.as_deref(), scope)?;
            let homes = scope.account_homes.ok_or(SignError::NotWithinItem(
                name,
                "the host's account homes are not known",
            ))?;
            for p in paths {
                if ud_core::machine::backup_path_refusal(p).is_some() {
                    return Err(SignError::NotWithinItem(name, "a refused backup path"));
                }
                if homes.iter().any(|h| within(h, p)) {
                    return Err(SignError::NotWithinItem(
                        name,
                        "a path that is or holds an account's home directory",
                    ));
                }
                let overlaps = scope
                    .covered
                    .is_some_and(|c| c.covers_path(p) || c.paths.keys().any(|k| within(k, p)));
                if overlaps {
                    return Err(SignError::NotWithinItem(
                        name,
                        "a path the run's backup already covers, or one holding it",
                    ));
                }
            }
            Ok(())
        }
        Verb::RestorePath { key, manifest } | Verb::DiscardReplaced { key, manifest } => {
            if !scope.covered.is_some_and(|c| !c.paths.is_empty()) {
                return Err(SignError::NotWithinItem(
                    name,
                    "the run's backup covers no path",
                ));
            }
            not_pending(name, scope)?;
            own_manifest(name, key, Some(manifest), scope)
        }
        Verb::NpmGlobal { package, version } => {
            let Context::Run { item, .. } = scope.context else {
                return Err(SignError::OutsideRun(name));
            };
            not_pending(name, scope)?;
            if let Update::Npm {
                package: own,
                prefix,
            } = scope.update
                && own == package
            {
                if prefix != ud_root_proto::NPM_PREFIX {
                    return Err(SignError::NotWithinItem(name, "not the root global prefix"));
                }
                let policy = scope
                    .upstream
                    .ok_or(SignError::Invalid("npm policy is unavailable"))?;
                if policy.scheme != ud_core::version::Scheme::Semver
                    || !ud_core::version::compare(policy.scheme, version, &item.target_version)
                        .is_ok_and(|o| o.is_ge())
                    || !policy
                        .pin
                        .as_ref()
                        .is_none_or(|p| p.matches(version).unwrap_or(false))
                {
                    return Err(SignError::NotWithinItem(
                        name,
                        "npm version is below target or outside the pin",
                    ));
                }
            }
            let effect = scope
                .npm
                .filter(|n| n.package == *package && n.version == *version)
                .ok_or(SignError::Invalid(
                    "exact npm bin-link evidence is unavailable",
                ))?;
            let paths = effect
                .paths()
                .ok_or(SignError::Invalid("invalid npm effect"))?;
            require_paths(name, &paths, scope)
        }
        Verb::ComposeStatus { file, services } if system_click(scope).is_some() => {
            let sys = system_click(scope).unwrap_or_else(|| unreachable!());
            if sys.tracked.iter().any(|t| {
                t.compose
                    .as_ref()
                    .is_some_and(|c| c.file == *file && c.services == *services)
            }) {
                Ok(())
            } else {
                Err(SignError::NotWithinItem(
                    name,
                    "not a tracked item's compose file and services",
                ))
            }
        }
        Verb::ComposeStatus { file, services } => compose_item(name, file, services, scope),
        Verb::ComposePull {
            file,
            config_sha256,
            services,
        }
        | Verb::ComposeUp {
            file,
            config_sha256,
            services,
        } => {
            if !scope.in_run() {
                return Err(SignError::OutsideRun(name));
            }
            not_pending(name, scope)?;
            compose_item(name, file, services, scope)?;
            let c =
                scope
                    .covered
                    .and_then(|c| c.compose.as_ref())
                    .ok_or(SignError::NotWithinItem(
                        name,
                        "compose images are not covered",
                    ))?;
            if c.file != *file
                || c.config_sha256 != *config_sha256
                || services
                    .iter()
                    .any(|s| !c.images.iter().any(|i| i.service == *s))
            {
                return Err(SignError::NotWithinItem(
                    name,
                    "compose services are not covered",
                ));
            }
            require_paths(name, &c.paths(), scope)
        }
        Verb::BackupCompose {
            key,
            prev,
            file,
            services,
        } => {
            not_pending(name, scope)?;
            own_manifest(name, key, prev.as_deref(), scope)?;
            compose_item(name, file, services, scope)?;
            if scope.covered.is_some_and(|c| c.compose.is_some()) {
                return Err(SignError::NotWithinItem(
                    name,
                    "compose backup already exists",
                ));
            }
            // The wrapper also checks every discovered env file is an
            // backed-up path, unchanged, before tagging images.
            require_paths(name, std::slice::from_ref(file), scope)
        }
        Verb::RestoreCompose { key, manifest } => {
            not_pending(name, scope)?;
            own_manifest(name, key, Some(manifest), scope)?;
            let c =
                scope
                    .covered
                    .and_then(|c| c.compose.as_ref())
                    .ok_or(SignError::NotWithinItem(
                        name,
                        "the run has no compose backup",
                    ))?;
            let services: Vec<String> = c.images.iter().map(|i| i.service.clone()).collect();
            compose_item(name, &c.file, &services, scope)?;
            require_paths(name, &c.paths(), scope)
        }
        // Review P226: dpkg's record of the item's packages, read as root.
        Verb::DebInventory(p) => within_packages(name, p, scope),
        // Review P325-C3: during a run, dpkg's record of any package its
        // backup covers (the effect set's dependencies among them, for the
        // baseline the run records after its update), and otherwise only
        // the card's packages.
        Verb::DebInstalled(p) if p.is_empty() => match system_click(scope) {
            Some(_) => Ok(()),
            None => Err(SignError::NotWithinItem(
                name,
                "the whole installed set outside a system packages run",
            )),
        },
        Verb::DebInstalled(p) if system_click(scope).is_some() => {
            let sys = system_click(scope).unwrap_or_else(|| unreachable!());
            let known = |x: &String| {
                sys.selection.selected.iter().any(|(s, _)| s == x)
                    || sys.selection.excluded.iter().any(|(s, _)| s == x)
                    || sys.tracked.iter().any(|t| t.packages.contains(x))
                    || scope.covered.is_some_and(|c| c.packages.contains_key(x))
            };
            if p.iter().all(known) {
                Ok(())
            } else {
                Err(SignError::NotWithinItem(
                    name,
                    "a package outside the system run's sets",
                ))
            }
        }
        Verb::DebInstalled(p) => match (scope.in_run(), scope.covered) {
            (true, Some(c)) if p.iter().all(|x| c.packages.contains_key(x)) => Ok(()),
            _ => within_packages(name, p, scope),
        },
        // PLAN Task 28 Part B2d: a user-level item's own paths, read as
        // root during its run, and no other path.
        Verb::PathRead(paths) => {
            if !scope.in_run() {
                return Err(SignError::OutsideRun(name));
            }
            if !matches!(scope.health_account, Some(ud_core::checker::ItemAccount::User(a)) if !a.is_empty())
            {
                return Err(SignError::NotWithinItem(name, "not a user-level item"));
            }
            if paths.iter().all(|p| scope.item_paths.contains(p)) {
                Ok(())
            } else {
                Err(SignError::NotWithinItem(
                    name,
                    "a path that is not one of the user-level item's paths",
                ))
            }
        }
        // PLAN Task 28 Part B2d, second slice: during a user-level item's
        // run, the one file its snapshot card's reader reads, and no other.
        Verb::FileRead(f) => {
            if !scope.in_run() {
                return Err(SignError::OutsideRun(name));
            }
            let Some(ud_core::checker::ItemAccount::User(account)) = scope.health_account else {
                return Err(SignError::NotWithinItem(name, "not a user-level item"));
            };
            match scope
                .reader
                .map(|r| version_file_read(r.installed, scope.update, account, r.held))
            {
                Some(Ok(want)) if want == *f => Ok(()),
                _ => Err(SignError::NotWithinItem(
                    name,
                    "not the file the user-level item's version reader reads",
                )),
            }
        }
        // PLAN Task 33 Batch 1 (DESIGN 15.2.8 step 5): the journal of the
        // item's own system health unit, during its run, for the incident
        // record.
        Verb::JournalRead { unit, .. } if system_click(scope).is_some() => {
            let sys = system_click(scope).unwrap_or_else(|| unreachable!());
            if sys.tracked.iter().any(|t| t.unit.as_ref() == Some(unit)) {
                Ok(())
            } else {
                Err(SignError::NotWithinItem(name, "not a tracked unit"))
            }
        }
        Verb::JournalRead { unit, .. } => {
            if !scope.in_run() {
                return Err(SignError::OutsideRun(name));
            }
            if scope.health_unit != Some(unit.as_str()) {
                return Err(SignError::NotWithinItem(name, "another health unit"));
            }
            if !matches!(
                scope.health_account,
                Some(ud_core::checker::ItemAccount::Root(account)) if !account.is_empty()
            ) {
                return Err(SignError::ServiceRequiresSystemUnit);
            }
            Ok(())
        }
        // PLAN Task 33 Batch 3 (DESIGN 15.2.7): the card's own `process`
        // check only. Only reads.
        Verb::ProcRead(path) if system_click(scope).is_some() => {
            let sys = system_click(scope).unwrap_or_else(|| unreachable!());
            if sys.tracked.iter().any(|t| t.process.as_ref() == Some(path)) {
                Ok(())
            } else {
                Err(SignError::NotWithinItem(
                    name,
                    "not a tracked process check",
                ))
            }
        }
        Verb::ProcRead(path) => {
            if scope.health_process != Some(path.as_str()) {
                return Err(SignError::NotWithinItem(
                    name,
                    "not the card's process check",
                ));
            }
            Ok(())
        }
        // PLAN Task 33 Batch 3 (DESIGN 15.2.8 *Backups kept*): during a run,
        // of its own item: the run's own backup, once it recorded one; or
        // (review P324-C4) an earlier run's, only before this run recorded
        // a backup of its own (the store names the item's last successful
        // run whose mark failed).
        Verb::BackupKeep { key, run } => {
            let Context::Run { run_id, item } = scope.context else {
                return Err(SignError::OutsideRun(name));
            };
            if *key != item.item_key {
                return Err(SignError::NotWithinItem(name, "another item's backup"));
            }
            match (run.as_str() == run_id, scope.covered.is_some()) {
                (true, true) | (false, false) => Ok(()),
                (true, false) => Err(SignError::NotWithinItem(name, "the run recorded no backup")),
                (false, true) => Err(SignError::NotWithinItem(
                    name,
                    "an earlier run's backup, after this run's own",
                )),
            }
        }
        // PLAN Task 33 Batch 2 (DESIGN 15.2.8 step 5): the host's facts, only
        // during a run, for its incident record. Only reads.
        Verb::HostFacts => {
            if !scope.in_run() {
                return Err(SignError::OutsideRun(name));
            }
            Ok(())
        }
        Verb::Service { action, unit } if system_click(scope).is_some() => {
            let sys = system_click(scope).unwrap_or_else(|| unreachable!());
            let ok = match action {
                ud_root_proto::ServiceAction::Restart
                | ud_root_proto::ServiceAction::RestartCheck => sys.restart.contains(unit),
                ud_root_proto::ServiceAction::Status => {
                    sys.tracked.iter().any(|t| t.unit.as_ref() == Some(unit))
                }
                _ => false,
            };
            if ok {
                Ok(())
            } else {
                Err(SignError::NotWithinItem(
                    name,
                    "not a unit the system click covers",
                ))
            }
        }
        Verb::Service { action, unit } => {
            if *action != ud_root_proto::ServiceAction::Status && !scope.in_run() {
                return Err(SignError::OutsideRun(name));
            }
            if scope.health_unit != Some(unit.as_str()) {
                return Err(SignError::NotWithinItem(name, "another health unit"));
            }
            if !matches!(
                scope.health_account,
                Some(ud_core::checker::ItemAccount::Root(account)) if !account.is_empty()
            ) {
                return Err(SignError::ServiceRequiresSystemUnit);
            }
            Ok(())
        }
    }
}

fn compose_item(
    name: &'static str,
    file: &str,
    services: &[String],
    scope: &Scope<'_>,
) -> Result<(), SignError> {
    match scope.update {
        Update::Container {
            compose_file,
            services: allowed,
        } if compose_file == file && services.iter().all(|s| allowed.contains(s)) => Ok(()),
        _ => Err(SignError::NotWithinItem(
            name,
            "another compose file or service",
        )),
    }
}
fn require_paths(name: &'static str, paths: &[String], scope: &Scope<'_>) -> Result<(), SignError> {
    if paths
        .iter()
        .all(|p| scope.covered.is_some_and(|c| c.covers_path(p)))
    {
        Ok(())
    } else {
        Err(SignError::NotWithinItem(
            name,
            "paths are not covered; back them up first",
        ))
    }
}

/// The coverage gate (DESIGN 14.5 *Coverage*, PLAN Task 27 Part D1): every
/// package `req` changes or repairs within the run's covered set.
fn covered(name: &'static str, req: &ActRequest, scope: &Scope<'_>) -> Result<(), SignError> {
    not_pending(name, scope)?;
    let packages = uncovered(req, scope.covered);
    if packages.is_empty() {
        Ok(())
    } else {
        Err(SignError::Uncovered {
            verb: name,
            packages,
        })
    }
}

/// Nothing on the run's backup or packages is signed while its covered set
/// is pending (review P169-C2).
fn not_pending(name: &'static str, scope: &Scope<'_>) -> Result<(), SignError> {
    if scope.covered.is_some_and(|c| c.pending.is_some()) {
        Err(SignError::Unconfirmed(name))
    } else {
        Ok(())
    }
}

/// "The run's own manifest" (DESIGN 14.4's table, PLAN Task 27 Part D1):
/// during the item's run, its run id one plain path component, `key` the
/// item's key, and `manifest` the one the run's covered set holds (`None`
/// exactly when it holds none).
fn own_manifest(
    name: &'static str,
    key: &str,
    manifest: Option<&str>,
    scope: &Scope<'_>,
) -> Result<(), SignError> {
    let Context::Run { run_id, item } = scope.context else {
        return Err(SignError::OutsideRun(name));
    };
    if !path_id_ok(run_id) {
        return Err(SignError::Invalid(
            "the run id cannot name the run's backup directory",
        ));
    }
    if key != item.item_key {
        return Err(SignError::NotWithinItem(name, "another item's key"));
    }
    if manifest != scope.covered.map(|c| c.manifest_sha256.as_str()) {
        return Err(SignError::NotWithinItem(name, "not the run's own manifest"));
    }
    Ok(())
}

fn sign(
    key: &dyn RequestMac,
    kind: Kind,
    id: &RequestId,
    act: Option<Act>,
    output_from: Option<u64>,
    scope: &Scope<'_>,
    now: DateTime<Utc>,
) -> Result<Signed, SignError> {
    sign_with_nonce(key, kind, id, act, output_from, None, None, scope, now)
}

#[allow(clippy::too_many_arguments)]
fn sign_with_nonce(
    key: &dyn RequestMac,
    kind: Kind,
    id: &RequestId,
    act: Option<Act>,
    output_from: Option<u64>,
    nonce: Option<&str>,
    expires_by: Option<i64>,
    scope: &Scope<'_>,
    now: DateTime<Utc>,
) -> Result<Signed, SignError> {
    host_ready(scope)?;
    let t = now.timestamp();
    let full = t.saturating_add(LIFETIME_SECS);
    let (host_id, run_id, item_id) = scope.ids();
    let msg = Message {
        kind,
        request_id: id.0.clone(),
        host_id: host_id.to_owned(),
        run_id: run_id.to_owned(),
        item_id: item_id.to_owned(),
        act,
        output_from,
        nonce: nonce.map(str::to_owned),
        signed_at: t,
        expires_at: expires_by.map_or(full, |by| by.min(full)),
    };
    let (frame, reply_key) = frame_of(&msg, key)?;
    Ok(Signed {
        request_id: msg.request_id,
        host_id: msg.host_id,
        run_id: msg.run_id,
        item_id: msg.item_id,
        kind,
        output_from,
        frame,
        reply_key,
        signed_at: msg.signed_at,
        expires_at: msg.expires_at,
    })
}

/// When a `go` for a command due at `not_after` must expire (PLAN Task 28
/// review P230-C1, **designer's call**): at that deadline, so the host
/// itself refuses a `go` that arrives later, on its own clock; `None` when
/// that leaves less than [`GO_MIN_LIFETIME_SECS`] from `now`, and no `go`
/// may be signed. (No margin for the host's clock is taken: the
/// verification's reads have windows of 2 minutes, shorter than the
/// signer's clock window; DESIGN 14.4 states the residual.)
pub fn go_expiry(now: DateTime<Utc>, not_after: DateTime<Utc>) -> Option<i64> {
    let by = not_after.timestamp();
    (by.checked_sub(now.timestamp())? >= GO_MIN_LIFETIME_SECS).then_some(by)
}

/// Whether a `go` for a command due at `not_after` may still be signed at
/// `now` ([`go_expiry`]).
pub fn go_in_time(now: DateTime<Utc>, not_after: DateTime<Utc>) -> bool {
    go_expiry(now, not_after).is_some()
}

/// Signs an `act` for the item in `scope`, if `req` lies within its
/// snapshot.
pub fn sign_act(
    key: &dyn RequestMac,
    req: &ActRequest,
    scope: &Scope<'_>,
    now: DateTime<Utc>,
) -> Result<Signed, SignError> {
    // The verb as the wrapper will read it.
    if Verb::parse(req.verb.name(), &req.verb.args()).as_ref() != Ok(&req.verb) {
        return Err(SignError::Invalid(
            "the verb's arguments break their grammar",
        ));
    }
    if (req.verb.takes_effect_set() && req.effect_set.is_none())
        || (req.effect_set.is_some() && !req.verb.may_take_effect_set())
        || req.approval_id.is_some()
    {
        return Err(SignError::Invalid(
            "an effect set or approval where the verb takes none, or none where it needs one",
        ));
    }
    if req.origins.is_some() && !matches!(req.verb, Verb::AptUpgrade(_) | Verb::AptUpgradeSystem(_))
    {
        return Err(SignError::Invalid("origins where the verb takes none"));
    }
    // Review P329-10: `apt-repair` has no guard of its own yet: never
    // signed in an apt item's run.
    if scope.in_run()
        && apt_packages(scope.update).is_some()
        && matches!(req.verb, Verb::AptRepair(_))
    {
        return Err(SignError::NotWithinItem(
            req.verb.name(),
            "apt-repair in an apt item's run: refused until it has a guard of its own",
        ));
    }
    within_snapshot(req, scope)?;
    vector_gate(req, scope)?;
    let act = Act {
        verb: req.verb.name().to_owned(),
        args: req.verb.args(),
        effect_set: req.effect_set.clone(),
        approval_id: req.approval_id.clone(),
        origins: req.origins.clone(),
        vector: req.vector.clone(),
    };
    sign(key, Kind::Act, &req.id, Some(act), None, scope, now)
}

/// Review P328 (DESIGN 15.2.8): the comparison vector's gate.
/// - Only the apt workflows' mutating verbs carry one
///   ([`ud_root_proto::message::vector_verb`]), and only in a run whose
///   backup covers packages; its covered part is exactly those packages,
///   each at its recorded architecture where it is expected as backed up
///   (Batch 4 adds the excluded and tracked parts; until then they are
///   refused).
/// - In such a run every one of those verbs needs one, and `restore apt`
///   also its expected restore: no unguarded mutation, no unguarded
///   restore, is signed.
fn vector_gate(req: &ActRequest, scope: &Scope<'_>) -> Result<(), SignError> {
    let name = req.verb.name();
    let mutating = ud_root_proto::message::vector_verb(name, &req.verb.args());
    let covered = scope
        .covered
        .filter(|c| scope.in_run() && !c.packages.is_empty());
    // Review P329-2 and P329-10: a run whose card is an apt item is an apt
    // workflow from its start, before its first backup: none of its
    // mutations is signed until the package backup established what it
    // compares against, and `apt-repair`, which has no guard of its own
    // yet, not at all.
    let apt_run = scope.in_run() && apt_packages(scope.update).is_some();
    if apt_run && mutating && covered.is_none() {
        return Err(SignError::NotWithinItem(
            name,
            "an apt workflow's mutation before its package backup",
        ));
    }
    match (&req.vector, mutating, covered) {
        (None, true, Some(_)) => Err(SignError::NotWithinItem(
            name,
            "an apt workflow's mutation without its comparison vector",
        )),
        (Some(_), false, _) | (Some(_), true, None) => Err(SignError::Invalid(
            "a comparison vector where the verb or the run takes none",
        )),
        (Some(v), true, Some(c)) => {
            let (excluded, tracked) = match system_click(scope) {
                Some(sys) => {
                    let x: Vec<ud_root_proto::message::Expected> = sys
                        .selection
                        .excluded
                        .iter()
                        .map(|(p, v)| ud_root_proto::message::Expected {
                            package: p.clone(),
                            version: Some(v.clone()),
                            architecture: None,
                        })
                        .collect();
                    let required: std::collections::BTreeSet<String> =
                        ud_core::system::guarded_packages(&sys.tracked, &sys.restart)
                            .into_iter()
                            .filter(|p| {
                                !c.packages.contains_key(p)
                                    && !sys.selection.excluded.iter().any(|(e, _)| e == p)
                            })
                            .collect();
                    let given: std::collections::BTreeSet<String> =
                        v.tracked.iter().map(|e| e.package.clone()).collect();
                    (
                        v.excluded == x,
                        given == required && given.len() == v.tracked.len(),
                    )
                }
                None => (v.excluded.is_empty(), v.tracked.is_empty()),
            };
            if !v.ok()
                || !excluded
                || !tracked
                || !v.covered.iter().map(|e| &e.package).eq(c.packages.keys())
                || !v
                    .covered
                    .iter()
                    .all(|e| e.architecture == c.architecture_at(&e.package, e.version.as_deref()))
            {
                return Err(SignError::NotWithinItem(
                    name,
                    "a comparison vector that is not the run's backup's packages",
                ));
            }
            if matches!(req.verb, Verb::RestoreApt { .. }) && req.effect_set.is_none() {
                return Err(SignError::NotWithinItem(
                    name,
                    "a package restore without the restore it expects",
                ));
            }
            Ok(())
        }
        _ => {
            if matches!(req.verb, Verb::RestoreApt { .. }) {
                return Err(SignError::NotWithinItem(
                    name,
                    "a package restore without its comparison vector",
                ));
            }
            Ok(())
        }
    }
}

/// Signs the `go` that starts request `id` of the item in `scope` (PLAN
/// Task 28 review P229): `nonce` is the claim nonce of the wrapper's sealed
/// *claimed* answer for that request, to its `act` or to a `status`. It
/// carries its own expiry, whenever its `act` was signed: 15 minutes from
/// now, capped (review P230-C1) at [`go_expiry`] of `not_after`, the
/// command's deadline (a check's own bound), so the host itself refuses a
/// `go` that arrives late. Refused ([`SignError::PastDeadline`]) when the
/// cap leaves less than the least life; signed only for a nonce within its
/// grammar.
pub fn sign_go(
    key: &dyn RequestMac,
    id: &RequestId,
    nonce: &str,
    not_after: DateTime<Utc>,
    scope: &Scope<'_>,
    now: DateTime<Utc>,
) -> Result<Signed, SignError> {
    if !ud_root_proto::grammar::nonce_ok(nonce) {
        return Err(SignError::Invalid("the claim nonce breaks its grammar"));
    }
    let by = go_expiry(now, not_after).ok_or(SignError::PastDeadline)?;
    sign_with_nonce(
        key,
        Kind::Go,
        id,
        None,
        None,
        Some(nonce),
        Some(by),
        scope,
        now,
    )
}

/// Signs a `status` for request `id` of the item in `scope`, asking for
/// output from `output_from` (the request's [`OutputLog::next_from`]).
pub fn sign_status(
    key: &dyn RequestMac,
    id: &RequestId,
    output_from: Option<u64>,
    scope: &Scope<'_>,
    now: DateTime<Utc>,
) -> Result<Signed, SignError> {
    sign(key, Kind::Status, id, None, output_from, scope, now)
}

/// Signs a `cancel` for request `id` of the item in `scope`. Only its
/// answer *cancelled before start* means the action did not run.
pub fn sign_cancel(
    key: &dyn RequestMac,
    id: &RequestId,
    output_from: Option<u64>,
    scope: &Scope<'_>,
    now: DateTime<Utc>,
) -> Result<Signed, SignError> {
    sign(key, Kind::Cancel, id, None, output_from, scope, now)
}

/// What a capability probe's `status` carries where an item id would
/// (PLAN Task 27 Part E); the wrapper's own constant since PLAN Task 28b.
pub use ud_root_proto::PROBE_ITEM_ID;

/// Signs the capability probe's `status` (DESIGN 14.4 *As built (Part
/// E)*): for a fresh request id `id` on `host_id`, with that id where a
/// run id would stand and [`PROBE_ITEM_ID`] where an item id would. It
/// asks the wrapper who it is (its version and SHA-256, in every `status`
/// answer) and changes nothing on the host: `status` never creates a
/// request file. Unlike [`sign_status`], it needs no recorded wrapper and
/// no recorded clock offset, since it is what establishes the wrapper;
/// the host still refuses a message outside its own clock's window.
pub fn sign_probe_status(
    key: &dyn RequestMac,
    id: &RequestId,
    host_id: &str,
    now: DateTime<Utc>,
) -> Result<Signed, SignError> {
    let t = now.timestamp();
    let msg = Message {
        kind: Kind::Status,
        request_id: id.0.clone(),
        host_id: host_id.to_owned(),
        run_id: id.0.clone(),
        item_id: PROBE_ITEM_ID.to_owned(),
        act: None,
        output_from: None,
        nonce: None,
        signed_at: t,
        expires_at: t.saturating_add(LIFETIME_SECS),
    };
    let (frame, reply_key) = frame_of(&msg, key)?;
    Ok(Signed {
        request_id: msg.request_id,
        host_id: msg.host_id,
        run_id: msg.run_id,
        item_id: msg.item_id,
        kind: Kind::Status,
        output_from: None,
        frame,
        reply_key,
        signed_at: msg.signed_at,
        expires_at: msg.expires_at,
    })
}

/// The command the client runs on the host: the sudo rule allows exactly
/// this, with no arguments.
pub fn sudo_argv() -> Vec<String> {
    vec!["sudo".into(), "-n".into(), WRAPPER_PATH.into()]
}

/// The most of an answer the client reads.
pub const ANSWER_LIMIT: usize = 1024 * 1024;

/// Why the client has no reply.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ClientError {
    #[error("the message is for another host")]
    WrongHost,
    /// The transport failure's class only: what `ssh` or `sudo` printed is
    /// never kept.
    #[error("the host's root wrapper could not be reached ({0})")]
    Transport(&'static str),
    #[error("the host's root wrapper refused the request ({})", .code.as_str())]
    Refused {
        code: Refusal,
        detail: Option<String>,
    },
    #[error("the host's root wrapper gave no answer (exit {0:?})")]
    NoAnswer(Option<i32>),
    /// Review P226-C1: an answer not sealed for the message sent (a
    /// missing or wrong HMAC, another request, host, run or item, a
    /// malformed body, or a refusal before the wrapper authenticated the
    /// message). Never a refusal, *not run* or a failure: no field of it
    /// is read, and the caller treats it as a lost answer.
    #[error(
        "the host's root wrapper gave no answer the desk can verify: run the install command \
         again (the host's request key may differ from the desk's, or an older wrapper is \
         installed)"
    )]
    Unverified,
    #[error("the host's root wrapper is a test build; install the release wrapper")]
    TestBuild,
    /// A field of the answer breaks its grammar; nothing of it is kept.
    #[error("the host's root wrapper gave a malformed answer")]
    BadAnswer,
}

fn class(e: &TransportError) -> &'static str {
    match e {
        TransportError::HostKey => "host_key",
        TransportError::AuthDenied => "auth",
        TransportError::Connect(_) => "connect",
        TransportError::Timeout => "timeout",
        TransportError::NotFound => "not_found",
        TransportError::PermissionDenied => "permission_denied",
        TransportError::Refused(_) => "refused",
        TransportError::OutputTooLarge | TransportError::Io(_) => "io",
    }
}

/// Sends `signed` to `host` through `transport` and returns the wrapper's
/// reply. Its output goes to `log`, the request's, and is never returned
/// (`Reply::output` is always `None`): [`OutputLog::render`] shows it.
pub async fn send(
    transport: &dyn Transport,
    host: &HostSpec,
    signed: &Signed,
    log: &mut OutputLog,
    redactor: &Redactor,
) -> Result<Reply, ClientError> {
    send_identified(transport, host, signed, log, redactor)
        .await
        .map(|(_, r)| r)
}

/// As [`send`], with the transport call's timeout cut to at most `within`
/// (review P204-C3): what is left of the caller's own bound, so a `cancel`
/// that stalls cannot outlast it.
pub async fn send_within(
    transport: &dyn Transport,
    host: &HostSpec,
    signed: &Signed,
    log: &mut OutputLog,
    redactor: &Redactor,
    within: Duration,
) -> Result<Reply, ClientError> {
    send_capped(transport, host, signed, log, redactor, Some(within))
        .await
        .map(|(_, r, _)| r)
}

/// The timeout of one call carrying `kind`.
pub fn call_timeout(kind: Kind) -> Duration {
    // `cancel` waits for `systemctl stop`, which waits for the unit; a
    // `go` for `systemd-run`, at most 60 s.
    Duration::from_secs(match kind {
        Kind::Cancel => 420,
        Kind::Act | Kind::Go | Kind::Status => 120,
    })
}

/// As [`send`], with the wrapper that answered (its version, and in a
/// `status` answer its SHA-256), checked against their grammars: what the
/// capability probe records (PLAN Task 27 Part E).
pub async fn send_identified(
    transport: &dyn Transport,
    host: &HostSpec,
    signed: &Signed,
    log: &mut OutputLog,
    redactor: &Redactor,
) -> Result<(ud_root_proto::WrapperId, Reply), ClientError> {
    send_capped(transport, host, signed, log, redactor, None)
        .await
        .map(|(w, r, _)| (w, r))
}

/// What the wrapper's answer to the capability probe's `status` carries
/// beside its reply: Part 1's accounts check and Part 2's separation check
/// (PLAN Task 28b).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProbeChecks {
    pub accounts: Option<ud_root_proto::accounts::AccountsCheck>,
    pub separation: Option<ud_root_proto::reply::SeparationCheck>,
}

/// As [`send_identified`], for the capability probe's `status`
/// ([`sign_probe_status`]): with the wrapper's accounts check (PLAN Task
/// 28b Part 1), when its answer carries one that keeps its grammar
/// ([`ud_root_proto::accounts::AccountsCheck::valid`]), its detail
/// redacted. A check outside its grammar is no check. And with its
/// separation check (Part 2 Batch 1), as sealed, every detail redacted;
/// the capability probe judges it
/// (`crate::capability::validate_separation`), its grammar included.
pub async fn send_probe(
    transport: &dyn Transport,
    host: &HostSpec,
    signed: &Signed,
    log: &mut OutputLog,
    redactor: &Redactor,
) -> Result<(ud_root_proto::WrapperId, Reply, ProbeChecks), ClientError> {
    send_capped(transport, host, signed, log, redactor, None).await
}

async fn send_capped(
    transport: &dyn Transport,
    host: &HostSpec,
    signed: &Signed,
    log: &mut OutputLog,
    redactor: &Redactor,
    within: Option<Duration>,
) -> Result<(ud_root_proto::WrapperId, Reply, ProbeChecks), ClientError> {
    if host.id != signed.host_id {
        return Err(ClientError::WrongHost);
    }
    let timeout = within.map_or(call_timeout(signed.kind), |w| {
        call_timeout(signed.kind).min(w)
    });
    let out = transport
        .run_with_input(
            host,
            &sudo_argv(),
            &FixedEnv::standard(None),
            &signed.frame,
            ANSWER_LIMIT,
            timeout,
        )
        .await
        .map_err(|e| ClientError::Transport(class(&e)))?;
    // Review P226-C1: only the sealed body counts. The exit status is kept
    // for the message of an empty answer alone, standard error never.
    let Some(line) = out.stdout.lines().next().filter(|l| !l.is_empty()) else {
        return Err(ClientError::NoAnswer(out.code));
    };
    let sealed = ud_root_proto::seal::open(line.as_bytes(), &signed.reply_key)
        .map_err(|_| ClientError::Unverified)?;
    if sealed.kind != signed.kind
        || sealed.request_id != signed.request_id
        || sealed.host_id != signed.host_id
        || sealed.run_id != signed.run_id
        || sealed.item_id != signed.item_id
    {
        return Err(ClientError::Unverified);
    }
    let answer = sealed.answer;
    if answer.test_hooks {
        return Err(ClientError::TestBuild);
    }
    let w = &answer.wrapper;
    let hash_ok = w
        .sha256
        .as_deref()
        .is_none_or(ud_core::enrolment::sha256_hex_ok);
    if !wrapper_version_ok(&w.version) || !hash_ok {
        return Err(ClientError::BadAnswer);
    }
    match (answer.reply, answer.refused) {
        (Some(r), None) => {
            if r.request_id != signed.request_id {
                return Err(ClientError::Unverified);
            }
            let mut r = checked_reply(r, redactor)?;
            log.accept(signed.output_from, r.output.take().as_ref());
            let accounts = answer.accounts.filter(|c| c.valid()).map(|mut c| {
                c.detail = c.detail.map(|d| redactor.redact_keys(&d));
                c
            });
            let separation = answer.separation.map(|mut c| {
                for r in c.refusals.iter_mut().flatten() {
                    r.detail = r.detail.take().map(|d| redactor.redact_keys(&d));
                }
                for e in c.enrolled.iter_mut().flatten() {
                    if let Some(ud_root_proto::reply::AdmissionFact::CheckedAuthority {
                        detail,
                        ..
                    }) = &mut e.admission
                    {
                        *detail = detail.take().map(|d| redactor.redact_keys(&d));
                    }
                }
                c
            });
            Ok((
                answer.wrapper,
                r,
                ProbeChecks {
                    accounts,
                    separation,
                },
            ))
        }
        (None, Some(f)) => Err(ClientError::Refused {
            code: f.code,
            // Only a path, and then redacted; anything else is dropped.
            detail: f
                .detail
                .filter(|d| detail_path_ok(d))
                .map(|d| redactor.redact_keys(&d)),
        }),
        _ => Err(ClientError::BadAnswer),
    }
}

/// `r` with every host-supplied field checked and every string redacted.
///
/// An apt verb's outcome (PLAN Task 27 Part C2a) must read as the step
/// writes one ([`ud_root_proto::Outcome::valid`], each verb's writer's
/// invariants, review P158-C3); its refusal's detail is redacted like any.
/// Its effect set, its pending set and `apt-keep` results (PLAN Task 27
/// Part C2b), a `backup`'s report (Part D1), and the package a refusal
/// names, are data the desk acts on, so they are never altered: an answer where a saved key appears in
/// them is refused whole (**designer's call**), as one where a field
/// breaks its grammar.
fn checked_reply(mut r: Reply, redactor: &Redactor) -> Result<Reply, ClientError> {
    // Review P229: a claim nonce only with *claimed*, within its grammar,
    // and with no saved key in it (it is what a `go` names).
    if let Some(n) = r.nonce.as_deref()
        && (r.state != State::Claimed
            || !ud_root_proto::grammar::nonce_ok(n)
            || redactor.redact_keys(n) != n)
    {
        return Err(ClientError::BadAnswer);
    }
    if let Some(o) = r.outcome.as_mut() {
        if !o.valid() {
            return Err(ClientError::BadAnswer);
        }
        let keyless = |s: &str| redactor.redact_keys(s) == s;
        let effects_keyless = o.effect_set.iter().flatten().all(|e| {
            keyless(&e.package)
                && e.installed.as_deref().is_none_or(keyless)
                && e.candidate.as_deref().is_none_or(keyless)
        });
        let pending_keyless = o
            .pending
            .iter()
            .flatten()
            .all(|p| keyless(&p.package) && keyless(&p.version));
        let kept_keyless = o.kept.iter().flatten().all(|k| {
            keyless(&k.package) && keyless(&k.version) && k.sha256.as_deref().is_none_or(keyless)
        });
        // PLAN Task 27 Part D1: the covered set comes from it.
        let backup_keyless = o.backup.as_ref().is_none_or(|b| {
            keyless(&b.manifest_sha256)
                && b.packages.iter().all(|c| {
                    keyless(&c.package)
                        && c.version.as_deref().is_none_or(keyless)
                        && c.deb.as_ref().is_none_or(|d| keyless(&d.sha256))
                })
        });
        let d2b_keyless = [
            &o.npm.as_ref().map(serde_json::to_string),
            &o.compose.as_ref().map(serde_json::to_string),
            &o.backup
                .as_ref()
                .and_then(|b| b.compose.as_ref())
                .map(serde_json::to_string),
            &o.services.as_ref().map(serde_json::to_string),
            &o.service.as_ref().map(serde_json::to_string),
            &o.saved_debs.as_ref().map(serde_json::to_string),
        ]
        .into_iter()
        .all(|v| {
            v.as_ref()
                .is_none_or(|v| v.as_ref().is_ok_and(|s| keyless(s)))
        });
        if !d2b_keyless
            || !effects_keyless
            || !pending_keyless
            || !kept_keyless
            || !backup_keyless
            || !o.package.as_deref().is_none_or(keyless)
        {
            return Err(ClientError::BadAnswer);
        }
        if let Some(f) = o.refused.as_mut() {
            f.detail = f.detail.take().map(|d| redactor.redact_keys(&d));
        }
    }
    if let Some(res) = r.result.as_mut() {
        if !res.valid() {
            return Err(ClientError::BadAnswer);
        }
        // A saved key can match a grammar too.
        res.service_result = redactor.redact_keys(&res.service_result);
        for v in [&mut res.exit_code, &mut res.exit_status]
            .into_iter()
            .flatten()
        {
            *v = redactor.redact_keys(v);
        }
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    use ud_core::click::ObservedVersion;
    use ud_core::enrolment::{Destination, WrapperInstall};
    use ud_core::redact::SecretMatcher;
    use ud_root_proto::verb::MAX_BACKUP_PACKAGES;
    use ud_root_proto::{Answer, KeyBytes, State};

    use crate::transport::{CmdOutput, FakeTransport};

    const KEY: [u8; 32] = [0x42; 32];

    /// The wrapper's list of systemd's shutdown and special-boot units
    /// (`ud_root_proto`, which the wrapper links) is the checker's
    /// (`ud_core::machine`): DESIGN 14.13 names one list.
    #[test]
    fn special_units_are_the_checkers() {
        assert_eq!(
            ud_root_proto::SYSTEMD_SPECIAL_UNITS,
            ud_core::machine::SYSTEMD_SPECIAL_UNITS
        );
        for t in ud_root_proto::REBOOT_TARGETS {
            assert!(ud_core::checker::special_unit(t), "{t}");
        }
    }

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-11-01T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    fn wrapper() -> WrapperInstall {
        WrapperInstall {
            version: "0.1.0".into(),
            sha256: "ab".repeat(32),
        }
    }

    fn item() -> ClickItem {
        ClickItem {
            item_id: "item-1".into(),
            item_key: format!("item1-sha256:{}", "0c".repeat(32)),
            host_id: "demo-web".into(),
            enrolment_rev: 1,
            destination: Destination::Local,
            host_key: None,
            account: "update-desk".into(),
            login_key_id: "local".into(),
            record_id: "demo-tool".into(),
            catalog_rev: 1,
            card_sha256: "cd".repeat(32),
            installed: ObservedVersion {
                observation: 1,
                version: "1.0-1".into(),
            },
            upstream: ObservedVersion {
                observation: 2,
                version: "1.1-1".into(),
            },
            target_version: "1.1-1".into(),
            wrapper: Some(wrapper()),
            user_files_on_network: false,
            apt_origins: Vec::new(),
            npm_origin: None,
            command_approval: None,
            system: None,
        }
    }

    fn capability(offset_ms: i64) -> HostCapability {
        HostCapability {
            systemd: true,
            wrapper: Some(wrapper()),
            wrapper_trusted: true,
            dpkg_repack: true,
            clock_offset_ms: offset_ms,
            observed_at: now(),
            separation: None,
            separation_result: None,
        }
    }

    /// The items' card section: an apt item of two packages.
    fn apt_update() -> &'static Update {
        static U: std::sync::OnceLock<Update> = std::sync::OnceLock::new();
        U.get_or_init(|| Update::Apt {
            packages: vec!["demo-tool".into(), "libdemo1".into()],
        })
    }

    fn run_scope<'a>(item: &'a ClickItem, cap: &'a HostCapability) -> Scope<'a> {
        Scope {
            context: Context::Run {
                run_id: "run-1",
                item,
            },
            update: apt_update(),
            capability: cap,
            installed: &[],
            covered: None,
            account_homes: None,
            upstream: None,
            npm: None,
            health_unit: None,
            health_process: None,
            health_account: None,
            item_paths: &[],
            reader: None,
        }
    }

    fn id() -> RequestId {
        RequestId::parse("0123456789abcdef0123456789abcdef").unwrap()
    }

    fn host() -> HostSpec {
        HostSpec::local("demo-web", "Demo web").unwrap()
    }

    /// Below the snapshot check: the act path's encoding, for the client
    /// tests (no verb is signable through [`sign_act`] in Part B).
    fn signed_act(verb: Verb) -> Signed {
        let (item, cap) = (item(), capability(0));
        let scope = run_scope(&item, &cap);
        let act = Act {
            verb: verb.name().into(),
            args: verb.args(),
            effect_set: None,
            approval_id: None,
            origins: None,
            vector: None,
        };
        sign(
            &KeyBytes(KEY),
            Kind::Act,
            &id(),
            Some(act),
            None,
            &scope,
            now(),
        )
        .unwrap()
    }

    #[test]
    fn signed_messages_decode_as_the_wrapper_reads_them() {
        let (item, cap) = (item(), capability(-119_000));
        let scope = run_scope(&item, &cap);
        for (kind, s) in [
            (
                Kind::Status,
                sign_status(&KeyBytes(KEY), &id(), Some(0), &scope, now()).unwrap(),
            ),
            (
                Kind::Cancel,
                sign_cancel(&KeyBytes(KEY), &id(), Some(0), &scope, now()).unwrap(),
            ),
        ] {
            let m = ud_root_proto::decode(&s.frame, &KEY).unwrap();
            assert_eq!(m.kind, kind);
            assert_eq!(
                (m.host_id.as_str(), m.run_id.as_str(), m.item_id.as_str()),
                ("demo-web", "run-1", "item-1")
            );
            assert_eq!(m.request_id, id().as_str());
            assert_eq!(m.signed_at, now().timestamp());
            assert_eq!(m.expires_at, now().timestamp() + 900);
            assert_eq!(m.check_time(now().timestamp()), Ok(()));
            assert_eq!(
                ud_root_proto::decode(&s.frame, &[0x43; 32]),
                Err(Refusal::BadMac)
            );
        }
    }

    #[test]
    fn signer_refuses_a_host_clock_more_than_two_minutes_off() {
        let item = item();
        for (offset, ok) in [
            (0, true),
            (120_000, true),
            (-120_000, true),
            (120_001, false),
            (-120_001, false),
            (i64::MIN, false),
        ] {
            let cap = capability(offset);
            let scope = run_scope(&item, &cap);
            let r = sign_status(&KeyBytes(KEY), &id(), Some(0), &scope, now());
            if ok {
                assert!(r.is_ok(), "{offset}");
            } else {
                assert_eq!(r, Err(SignError::ClockOffset(offset)));
            }
        }
    }

    #[test]
    fn signer_refuses_a_host_without_wrapper() {
        let mut item = item();
        let mut cap = capability(0);
        cap.wrapper = None;
        let scope = run_scope(&item, &cap);
        assert_eq!(
            sign_status(&KeyBytes(KEY), &id(), Some(0), &scope, now()),
            Err(SignError::NoWrapper)
        );
        item.wrapper = None;
        let cap = capability(0);
        let scope = run_scope(&item, &cap);
        assert_eq!(
            sign_cancel(&KeyBytes(KEY), &id(), Some(0), &scope, now()),
            Err(SignError::NoWrapper)
        );
        // Review P194-C1: an observed wrapper that is not the desk's
        // trusted release is not signed for, in a run or a check; nor is a
        // snapshot naming another wrapper than the trusted one.
        let item = self::item();
        let mut cap = capability(0);
        cap.wrapper_trusted = false;
        let scope = run_scope(&item, &cap);
        assert_eq!(
            sign_status(&KeyBytes(KEY), &id(), Some(0), &scope, now()),
            Err(SignError::NoWrapper)
        );
        let scope = check_scope(&cap, &[]);
        assert_eq!(
            sign_status(&KeyBytes(KEY), &id(), Some(0), &scope, now()),
            Err(SignError::NoWrapper)
        );
        let mut other = self::item();
        other.wrapper.as_mut().unwrap().sha256 = "ef".repeat(32);
        let cap = capability(0);
        let scope = run_scope(&other, &cap);
        assert_eq!(
            sign_status(&KeyBytes(KEY), &id(), Some(0), &scope, now()),
            Err(SignError::NoWrapper)
        );
    }

    /// Review P196-C1: a scope is current only while its revision is the
    /// host's latest, the latest record holds the scope's wrapper as
    /// actionable, that wrapper is the trusted release, and the latest
    /// clock offset is within the window; in a run, the revision is the
    /// snapshot's.
    #[test]
    fn scope_is_current_only_against_the_latest_record_and_trusted_release() {
        let cap = capability(0);
        let trusted = wrapper();
        let item = self::item();
        let stale = |r: Result<(), SignError>| matches!(r, Err(SignError::StaleHostScope(_)));
        for scope in [check_scope(&cap, &[]), run_scope(&item, &cap)] {
            assert_eq!(scope.enrolment_rev(), 1);
            assert_eq!(
                scope_current(&scope, Some((1, &cap)), Some(&trusted)),
                Ok(())
            );
            // No record, or a newer revision.
            assert!(stale(scope_current(&scope, None, Some(&trusted))));
            assert!(stale(scope_current(
                &scope,
                Some((2, &cap)),
                Some(&trusted)
            )));
            // The latest record no longer trusts the wrapper, or holds none.
            let mut untrusted = capability(0);
            untrusted.wrapper_trusted = false;
            assert!(stale(scope_current(
                &scope,
                Some((1, &untrusted)),
                Some(&trusted)
            )));
            let mut none = capability(0);
            none.wrapper = None;
            none.wrapper_trusted = false;
            assert!(stale(scope_current(
                &scope,
                Some((1, &none)),
                Some(&trusted)
            )));
            // It holds another wrapper.
            let mut other = capability(0);
            other.wrapper.as_mut().unwrap().sha256 = "ef".repeat(32);
            assert!(stale(scope_current(
                &scope,
                Some((1, &other)),
                Some(&trusted)
            )));
            // The trusted release is another, or there is none.
            let mut replaced = wrapper();
            replaced.sha256 = "ef".repeat(32);
            assert!(stale(scope_current(
                &scope,
                Some((1, &cap)),
                Some(&replaced)
            )));
            assert!(stale(scope_current(&scope, Some((1, &cap)), None)));
            // The same revision observed again with a clock out of window.
            let drift = capability(MAX_CLOCK_OFFSET_MS + 1);
            assert!(stale(scope_current(
                &scope,
                Some((1, &drift)),
                Some(&trusted)
            )));
        }
        let mut later = self::item();
        later.enrolment_rev = 3;
        let scope = run_scope(&later, &cap);
        assert_eq!(
            scope_current(&scope, Some((3, &cap)), Some(&trusted)),
            Ok(())
        );
        assert!(stale(scope_current(
            &scope,
            Some((1, &cap)),
            Some(&trusted)
        )));
    }

    /// Review P328: [`sign_act`] with the comparison vector a run whose
    /// backup covers packages needs on its mutations (the covered
    /// packages at their backed-up states), and a package restore's
    /// expected restore (none) where it has none.
    fn sign_guarded(
        key: &dyn RequestMac,
        req: &ActRequest,
        scope: &Scope<'_>,
        now: DateTime<Utc>,
    ) -> Result<Signed, SignError> {
        let mut r = req.clone();
        if let Some(c) = scope.covered.filter(|c| !c.packages.is_empty())
            && ud_root_proto::message::vector_verb(r.verb.name(), &r.verb.args())
        {
            r.vector = Some(ud_root_proto::message::Vector::covered(
                c.packages
                    .iter()
                    .map(|(p, v)| ud_root_proto::message::Expected {
                        package: p.clone(),
                        version: v.clone(),
                        architecture: c.architecture_at(p, v.as_deref()),
                    })
                    .collect(),
            ));
            if matches!(r.verb, Verb::RestoreApt { .. }) && r.effect_set.is_none() {
                r.effect_set = Some(Vec::new());
            }
        }
        sign_act(key, &r, scope, now)
    }

    fn req(verb: Verb) -> ActRequest {
        ActRequest {
            id: id(),
            effect_set: verb.takes_effect_set().then(Vec::new),
            verb,
            approval_id: None,
            origins: None,
            vector: None,
        }
    }

    fn pkgs(p: &[&str]) -> Vec<String> {
        p.iter().map(|x| (*x).to_owned()).collect()
    }

    fn upgrade_effects() -> Vec<Effect> {
        vec![
            Effect {
                package: "demo-tool".into(),
                installed: Some("1.0-1".into()),
                candidate: Some("1.1-1".into()),
            },
            Effect {
                package: "libdemo2".into(),
                installed: None,
                candidate: Some("2.0-1".into()),
            },
        ]
    }

    /// PLAN Task 28 Part B2d: `path-read` is signed only
    /// during a user-level item's run, for its own paths (the scope's
    /// `item_paths`, from the snapshot card); a path outside them, a system
    /// item, or a check is refused.
    #[test]
    fn root_reads_are_signed_only_for_the_user_level_items_own_paths() {
        let (item, cap) = (item(), capability(0));
        let paths = pkgs(&["/home/demo/app", "/home/demo/cfg"]);
        let user = ud_core::checker::ItemAccount::User("demo".into());
        let mut scope = run_scope(&item, &cap);
        scope.item_paths = &paths;
        scope.health_account = Some(&user);
        for v in [
            Verb::PathRead(pkgs(&["/home/demo/app", "/home/demo/cfg"])),
            Verb::PathRead(pkgs(&["/home/demo/app"])),
            Verb::PathRead(pkgs(&["/home/demo/cfg"])),
        ] {
            assert_eq!(within_snapshot(&req(v.clone()), &scope), Ok(()), "{v:?}");
        }
        for v in [
            Verb::PathRead(pkgs(&["/home/demo/other"])),
            Verb::PathRead(pkgs(&["/home/demo/app", "/home/demo/zzz"])),
            Verb::PathRead(pkgs(&["/home/demo/app/sub"])),
            Verb::PathRead(pkgs(&["/etc/update-desk"])),
        ] {
            assert!(
                matches!(
                    within_snapshot(&req(v.clone()), &scope),
                    Err(SignError::NotWithinItem(..))
                ),
                "{v:?}"
            );
        }
        let read = req(Verb::PathRead(pkgs(&["/home/demo/app"])));
        let root = ud_core::checker::ItemAccount::Root("update-desk".into());
        let mut system = run_scope(&item, &cap);
        system.item_paths = &paths;
        system.health_account = Some(&root);
        assert!(within_snapshot(&read, &system).is_err(), "a system item");
        let mut none = run_scope(&item, &cap);
        none.health_account = Some(&user);
        assert!(within_snapshot(&read, &none).is_err(), "no item paths");
        let check = Scope {
            context: Context::Check {
                check_id: "check-7",
                host_id: "demo-web",
                record_id: "demo-tool",
                enrolment_rev: 1,
            },
            ..scope
        };
        assert!(matches!(
            within_snapshot(&read, &check),
            Err(SignError::OutsideRun(_))
        ));
    }

    /// PLAN Task 28 Part B2d, second slice: `file-read` is signed only
    /// during a user-level item's run, for the one file its snapshot card's
    /// reader reads ([`version_file_read`]): a path outside the card's
    /// reader path, another install root, another form or package, a
    /// system item, a reader root does not read, or a check is refused.
    #[test]
    fn a_version_file_read_is_signed_only_for_the_cards_reader_path() {
        use ud_core::machine::FileParser;
        use ud_root_proto::rootread::FileRead;
        let (item, cap) = (item(), capability(0));
        let user = ud_core::checker::ItemAccount::User("demo".into());
        let update = Update::SelfUpdate {
            install_root: "/home/demo/app".into(),
        };
        let reader = InstalledReader::FileVersion {
            root: "/home/demo".into(),
            path: "app/VERSION".into(),
            parser: FileParser::FirstLine,
        };
        let mut scope = run_scope(&item, &cap);
        scope.update = &update;
        scope.health_account = Some(&user);
        scope.reader = Some(ScopeReader {
            installed: &reader,
            held: ReadHeld::Owner,
        });
        let file_as = |account: &str, owner: &str, path: &str| {
            req(Verb::FileRead(FileRead::File {
                account: account.into(),
                owner: owner.into(),
                path: path.into(),
            }))
        };
        let file = |owner: &str, path: &str| file_as("demo", owner, path);
        assert_eq!(
            within_snapshot(&file("/home/demo/app", "/home/demo/app/VERSION"), &scope),
            Ok(())
        );
        let pip = |venv: &str, package: &str| {
            req(Verb::FileRead(FileRead::DistInfo {
                account: "demo".into(),
                owner: "/home/demo/app".into(),
                venv: venv.into(),
                package: package.into(),
                held: None,
            }))
        };
        for r in [
            // Review P238: the read is the item's account's, no other's.
            file_as("other", "/home/demo/app", "/home/demo/app/VERSION"),
            file_as("update-desk", "/home/demo/app", "/home/demo/app/VERSION"),
            file("/home/demo/app", "/home/demo/app/OTHER"),
            file("/home/demo/app", "/home/demo/VERSION"),
            file("/home/demo/other", "/home/demo/app/VERSION"),
            file("/home/demo/app", "/home/other/app/VERSION"),
            pip("/home/demo/app", "demo-tool"),
        ] {
            assert!(
                matches!(
                    within_snapshot(&r, &scope),
                    Err(SignError::NotWithinItem(..))
                ),
                "{r:?}"
            );
        }
        // A pip_metadata reader (review P246-C4): an owner's card's plain
        // `dist-info` read of its own venv and package, and an assistant
        // card's held read carrying the owner's patterns as they stand,
        // canonical; no other.
        let venv = Update::Pip {
            package: "demo-tool".into(),
            venv: "/home/demo/venv".into(),
        };
        let metadata = InstalledReader::PipMetadata {
            venv: "/home/demo/venv".into(),
            package: "demo-tool".into(),
        };
        let mut pips = run_scope(&item, &cap);
        pips.update = &venv;
        pips.health_account = Some(&user);
        pips.reader = Some(ScopeReader {
            installed: &metadata,
            held: ReadHeld::Owner,
        });
        let dist_held = |owner: &str, package: &str, held: Option<&[&str]>| {
            req(Verb::FileRead(FileRead::DistInfo {
                account: "demo".into(),
                owner: owner.into(),
                venv: "/home/demo/venv".into(),
                package: package.into(),
                held: held.map(|h| h.iter().map(|p| (*p).to_owned()).collect()),
            }))
        };
        let dist = |owner: &str, package: &str| dist_held(owner, package, None);
        let canonical: &[&str] = &["demo-1.3.0.dist-info", "private"];
        assert_eq!(
            within_snapshot(&dist("/home/demo/venv", "demo-tool"), &pips),
            Ok(())
        );
        for r in [
            dist("/home/demo/venv", "other-tool"),
            dist("/home/demo/app", "demo-tool"),
            dist_held("/home/demo/venv", "demo-tool", Some(canonical)),
            file("/home/demo/venv", "/home/demo/venv/lib"),
        ] {
            assert!(within_snapshot(&r, &pips).is_err(), "{r:?}");
        }
        let owner_patterns: Vec<String> = ["Private/", "demo-1.3.0.dist-info", "private"]
            .iter()
            .map(|p| (*p).to_owned())
            .collect();
        pips.reader = Some(ScopeReader {
            installed: &metadata,
            held: ReadHeld::Assistant(&owner_patterns),
        });
        assert_eq!(
            within_snapshot(
                &dist_held("/home/demo/venv", "demo-tool", Some(canonical)),
                &pips
            ),
            Ok(())
        );
        for r in [
            // The unheld form, or other patterns than the owner's now.
            dist("/home/demo/venv", "demo-tool"),
            dist_held("/home/demo/venv", "demo-tool", Some(&[])),
            dist_held("/home/demo/venv", "demo-tool", Some(&["private"])),
            dist_held("/home/demo/venv", "other-tool", Some(canonical)),
        ] {
            assert!(within_snapshot(&r, &pips).is_err(), "{r:?}");
        }
        // Patterns the read cannot carry: no root read at all, and why.
        let many: Vec<String> = (0..=ud_root_proto::rootread::MAX_HELD_PATTERNS)
            .map(|i| format!("p{i}"))
            .collect();
        assert_eq!(
            version_file_read(&metadata, &venv, "demo", ReadHeld::Assistant(&many)),
            Err(PIP_PATTERNS_UNCARRIED.to_owned())
        );
        pips.reader = Some(ScopeReader {
            installed: &metadata,
            held: ReadHeld::Assistant(&many),
        });
        assert!(within_snapshot(&dist("/home/demo/venv", "demo-tool"), &pips).is_err());
        // A reader that runs a program: nothing is signed.
        let program = InstalledReader::Template(ud_core::templates::Template::RegistryVersion {
            program: "demo".into(),
            path: None,
        });
        let mut registry = run_scope(&item, &cap);
        registry.update = &update;
        registry.health_account = Some(&user);
        registry.reader = Some(ScopeReader {
            installed: &program,
            held: ReadHeld::Owner,
        });
        assert!(version_file_read(&program, &update, "demo", ReadHeld::Owner).is_err());
        assert!(
            version_file_read(&reader, &update, "", ReadHeld::Owner).is_err(),
            "no account name"
        );
        let read = file("/home/demo/app", "/home/demo/app/VERSION");
        assert!(
            within_snapshot(&read, &registry).is_err(),
            "registry_version"
        );
        let root = ud_core::checker::ItemAccount::Root("update-desk".into());
        let mut system = run_scope(&item, &cap);
        system.update = &update;
        system.health_account = Some(&root);
        system.reader = Some(ScopeReader {
            installed: &reader,
            held: ReadHeld::Owner,
        });
        assert!(within_snapshot(&read, &system).is_err(), "a system item");
        let mut none = run_scope(&item, &cap);
        none.update = &update;
        none.health_account = Some(&user);
        assert!(within_snapshot(&read, &none).is_err(), "no reader");
        let check = Scope {
            context: Context::Check {
                check_id: "check-7",
                host_id: "demo-web",
                record_id: "demo-tool",
                enrolment_rev: 1,
            },
            ..scope
        };
        assert!(matches!(
            within_snapshot(&read, &check),
            Err(SignError::OutsideRun(_))
        ));
    }

    /// `apt-refresh` and `apt-plan` (PLAN Task 27 Part C2a) are signed for
    /// an apt item's `update.packages` only, during its run or outside one;
    /// the message carries the scope's ids.
    #[test]
    fn apt_plan_and_refresh_signed_only_within_the_items_packages() {
        let (item, cap) = (item(), capability(0));
        let run = run_scope(&item, &cap);
        let check = Scope {
            context: Context::Check {
                check_id: "check-7",
                host_id: "demo-web",
                record_id: "demo-tool",
                enrolment_rev: 1,
            },
            update: apt_update(),
            capability: &cap,
            installed: &[],
            covered: None,
            account_homes: None,
            upstream: None,
            npm: None,
            health_unit: None,
            health_process: None,
            health_account: None,
            item_paths: &[],
            reader: None,
        };
        for (scope, ids) in [
            (&run, ("demo-web", "run-1", "item-1")),
            (&check, ("demo-web", "check-7", "demo-tool")),
        ] {
            for verb in [
                Verb::AptRefresh,
                Verb::AptPlan(pkgs(&["demo-tool"])),
                Verb::AptPlan(pkgs(&["demo-tool", "libdemo1"])),
                Verb::AptPlan(pkgs(&["libdemo1"])),
            ] {
                let s = sign_act(&KeyBytes(KEY), &req(verb.clone()), scope, now())
                    .unwrap_or_else(|e| panic!("{verb:?}: {e}"));
                let m = ud_root_proto::decode(&s.frame, &KEY).unwrap();
                assert_eq!(
                    (m.host_id.as_str(), m.run_id.as_str(), m.item_id.as_str()),
                    ids
                );
                let a = m.act.unwrap();
                assert_eq!((a.verb.as_str(), a.args), (verb.name(), verb.args()));
                assert_eq!(a.effect_set, None);
            }
            for p in [&["demo-other"][..], &["demo-tool", "demo-other"]] {
                assert_eq!(
                    sign_act(&KeyBytes(KEY), &req(Verb::AptPlan(pkgs(p))), scope, now()),
                    Err(SignError::NotWithinItem(
                        "apt-plan",
                        "a package that is not one of the item's update.packages"
                    )),
                    "{p:?}"
                );
            }
        }
        // Not an apt item: neither verb.
        let npm = Update::Npm {
            package: "demo-cli".into(),
            prefix: "/usr/local".into(),
        };
        let scope = Scope {
            context: Context::Run {
                run_id: "run-1",
                item: &item,
            },
            update: &npm,
            capability: &cap,
            installed: &[],
            covered: None,
            account_homes: None,
            upstream: None,
            npm: None,
            health_unit: None,
            health_process: None,
            health_account: None,
            item_paths: &[],
            reader: None,
        };
        for verb in [Verb::AptRefresh, Verb::AptPlan(pkgs(&["demo-tool"]))] {
            let name = verb.name();
            assert_eq!(
                sign_act(&KeyBytes(KEY), &req(verb), &scope, now()),
                Err(SignError::NotWithinItem(name, "not an apt item"))
            );
        }
        // A verb built around its grammar is refused before anything else.
        let bad = req(Verb::AptPlan(pkgs(&["-oAPT::Update::Pre-Invoke::=sh"])));
        assert!(matches!(
            sign_act(&KeyBytes(KEY), &bad, &run, now()),
            Err(SignError::Invalid(_))
        ));
        // The host checks still come first outside a run.
        let mut off = capability(0);
        off.wrapper = None;
        let check = Scope {
            capability: &off,
            installed: &[],
            ..check
        };
        assert_eq!(
            sign_act(&KeyBytes(KEY), &req(Verb::AptRefresh), &check, now()),
            Err(SignError::NoWrapper)
        );
    }

    /// `apt-upgrade` is held to the item's packages and a planned set with
    /// no removal, and then to the run's covered set (14.5 *Coverage*, PLAN
    /// Task 27 Part D1): with no backup yet, every package of its set is
    /// uncovered. Outside a run it is never signed.
    #[test]
    fn apt_upgrade_held_to_the_items_packages_and_its_coverage() {
        let (item, cap) = (item(), capability(0));
        let run = run_scope(&item, &cap);
        let mut up = req(Verb::AptUpgrade(pkgs(&["demo-tool"])));
        up.effect_set = Some(upgrade_effects());
        assert_eq!(
            sign_act(&KeyBytes(KEY), &up, &run, now()),
            Err(SignError::Uncovered {
                verb: "apt-upgrade",
                packages: pkgs(&["demo-tool", "libdemo2"])
            })
        );
        let mut outside = up.clone();
        outside.verb = Verb::AptUpgrade(pkgs(&["demo-other"]));
        assert!(matches!(
            sign_act(&KeyBytes(KEY), &outside, &run, now()),
            Err(SignError::NotWithinItem("apt-upgrade", _))
        ));
        let mut removal = up.clone();
        removal.effect_set.as_mut().unwrap()[1].candidate = None;
        removal.effect_set.as_mut().unwrap()[1].installed = Some("1.9-1".into());
        assert!(matches!(
            sign_act(&KeyBytes(KEY), &removal, &run, now()),
            Err(SignError::Invalid(_))
        ));
        let empty = req(Verb::AptUpgrade(pkgs(&["demo-tool"])));
        assert!(matches!(
            sign_act(&KeyBytes(KEY), &empty, &run, now()),
            Err(SignError::Invalid(_))
        ));
        let mut none = up.clone();
        none.effect_set = None;
        assert!(matches!(
            sign_act(&KeyBytes(KEY), &none, &run, now()),
            Err(SignError::Invalid(_))
        ));
        let check = Scope {
            context: Context::Check {
                check_id: "check-7",
                host_id: "demo-web",
                record_id: "demo-tool",
                enrolment_rev: 1,
            },
            update: apt_update(),
            capability: &cap,
            installed: &[],
            covered: None,
            account_homes: None,
            upstream: None,
            npm: None,
            health_unit: None,
            health_process: None,
            health_account: None,
            item_paths: &[],
            reader: None,
        };
        assert_eq!(
            sign_act(&KeyBytes(KEY), &up, &check, now()),
            Err(SignError::OutsideRun("apt-upgrade"))
        );
    }

    fn check_scope<'a>(cap: &'a HostCapability, installed: &'a [PackageFact]) -> Scope<'a> {
        Scope {
            context: Context::Check {
                check_id: "check-7",
                host_id: "demo-web",
                record_id: "demo-tool",
                enrolment_rev: 1,
            },
            update: apt_update(),
            capability: cap,
            installed,
            covered: None,
            account_homes: None,
            upstream: None,
            npm: None,
            health_unit: None,
            health_process: None,
            health_account: None,
            item_paths: &[],
            reader: None,
        }
    }

    /// PLAN Task 27 Part C2b: the install and repair plans are signed in a
    /// run only, for any package of the grammar; `apt-install` and
    /// `apt-repair` are held to a planned set without a removal and then to
    /// the run's covered set (Part D1; the repair's pending packages too),
    /// and never outside a run.
    #[test]
    fn apt_install_and_repair_held_to_a_planned_set_and_its_coverage() {
        let (item, cap) = (item(), capability(0));
        let run = run_scope(&item, &cap);
        let check = check_scope(&cap, &[]);
        for verb in [
            Verb::AptPlanInstall(pkgs(&["demo-new", "libdemo-extra1"])),
            Verb::AptPlanRepair,
        ] {
            let s = sign_act(&KeyBytes(KEY), &req(verb.clone()), &run, now()).unwrap();
            let a = ud_root_proto::decode(&s.frame, &KEY).unwrap().act.unwrap();
            assert_eq!((a.verb.as_str(), a.args), (verb.name(), verb.args()));
            assert_eq!(
                sign_act(&KeyBytes(KEY), &req(verb.clone()), &check, now()),
                Err(SignError::OutsideRun(verb.name()))
            );
        }
        let mut install = req(Verb::AptInstall(pkgs(&["demo-new"])));
        install.effect_set = Some(upgrade_effects());
        let mut repair = req(Verb::AptRepair(vec![("libpend1".into(), "1.0-1".into())]));
        repair.effect_set = Some(vec![]);
        // Review P329-10: in an apt item's run, `apt-repair` is refused
        // outright, before its coverage is looked at.
        let no_repair = Err(SignError::NotWithinItem(
            "apt-repair",
            "apt-repair in an apt item's run: refused until it has a guard of its own",
        ));
        for (r, uncovered) in [
            (&install, pkgs(&["demo-tool", "libdemo2"])),
            (&repair, pkgs(&["libpend1"])),
        ] {
            let name = r.verb.name();
            let want = if name == "apt-repair" {
                no_repair.clone()
            } else {
                Err(SignError::Uncovered {
                    verb: name,
                    packages: uncovered,
                })
            };
            assert_eq!(sign_act(&KeyBytes(KEY), r, &run, now()), want);
            assert_eq!(
                sign_act(&KeyBytes(KEY), r, &check, now()),
                Err(SignError::OutsideRun(name))
            );
        }
        // An empty or removing set; a repair of nothing.
        let mut removal = install.clone();
        removal.effect_set.as_mut().unwrap()[0].candidate = None;
        let mut empty = install.clone();
        empty.effect_set = Some(vec![]);
        let mut nothing = repair.clone();
        nothing.verb = Verb::AptRepair(vec![]);
        let mut removing_repair = repair.clone();
        removing_repair.effect_set = removal.effect_set.clone();
        for bad in [removal, empty] {
            assert!(
                matches!(
                    sign_act(&KeyBytes(KEY), &bad, &run, now()),
                    Err(SignError::Invalid(_))
                ),
                "{bad:?}"
            );
        }
        for bad in [nothing, removing_repair] {
            assert_eq!(
                sign_act(&KeyBytes(KEY), &bad, &run, now()),
                no_repair,
                "{bad:?}"
            );
        }
    }

    const DIGEST_A: &str = "aa00000000000000000000000000000000000000000000000000000000000000";
    const DIGEST_B: &str = "bb00000000000000000000000000000000000000000000000000000000000000";
    const DIGEST_C: &str = "cc00000000000000000000000000000000000000000000000000000000000000";

    fn covered_set(digest: &str, entries: &[(&str, Option<&str>)]) -> CoveredSet {
        CoveredSet {
            manifest_sha256: digest.into(),
            packages: entries
                .iter()
                .map(|(p, v)| ((*p).to_owned(), v.map(str::to_owned)))
                .collect(),
            architectures: entries
                .iter()
                .filter(|(_, v)| v.is_some())
                .map(|(p, _)| ((*p).to_owned(), "amd64".to_owned()))
                .collect(),
            paths: BTreeMap::new(),
            compose: None,
            pending: None,
        }
    }

    /// A finished `backup`'s outcome reporting `entries` under `digest`.
    fn backed_up(digest: &str, entries: &[(&str, Option<&str>)]) -> Outcome {
        let packages = entries
            .iter()
            .map(|(p, v)| ud_root_proto::Covered {
                package: (*p).into(),
                version: v.map(Into::into),
                deb: v.map(|_| ud_root_proto::KeptDeb {
                    sha256: "cd".repeat(32),
                    size: 10_240,
                    source: ud_root_proto::DebSource::Saved,
                    architecture: Some("amd64".into()),
                }),
            })
            .collect();
        Outcome {
            verb: "backup".into(),
            effect_set: None,
            changed: false,
            complete: true,
            refused: None,
            parser_mismatch: false,
            package: None,
            pending: None,
            kept: None,
            backup: Some(ud_root_proto::BackupReport {
                manifest_sha256: digest.into(),
                packages,
                paths: Vec::new(),
                compose: None,
                unconfirmed: false,
            }),
            paths: None,
            npm: None,
            compose: None,
            services: None,
            service: None,
            saved_debs: None,
            installed: None,
            reads: None,
            file: None,
            origins: None,
            journal: None,
            host: None,
            process: None,
            retries: Vec::new(),
            job_units: Vec::new(),
            blocked: None,
            restart: None,
        }
    }

    #[test]
    fn a_covered_set_of_no_recorded_architecture_signs_no_package_change() {
        let (item, cap) = (item(), capability(0));
        let mut up = req(Verb::AptUpgrade(pkgs(&["demo-tool"])));
        up.effect_set = Some(upgrade_effects());
        let all = covered_set(
            DIGEST_A,
            &[("demo-tool", Some("1.0-1")), ("libdemo2", None)],
        );
        let legacy = CoveredSet {
            architectures: BTreeMap::new(),
            ..all.clone()
        };
        assert_eq!(uncovered(&up, Some(&all)), Vec::<String>::new());
        assert_eq!(uncovered(&up, Some(&legacy)), pkgs(&["demo-tool"]));
        assert_eq!(
            (all.unrecorded(), legacy.unrecorded()),
            (None, Some("demo-tool"))
        );
        let mut run = run_scope(&item, &cap);
        run.covered = Some(&legacy);
        assert!(matches!(
            sign_guarded(&KeyBytes(KEY), &up, &run, now()),
            Err(SignError::Uncovered { packages, .. }) if packages == pkgs(&["demo-tool"])
        ));
        let again = |covered: &CoveredSet| {
            let mut run = run_scope(&item, &cap);
            run.covered = Some(covered);
            let b = req(Verb::BackupApt {
                key: item.item_key.clone(),
                prev: Some(DIGEST_A.into()),
                packages: pkgs(&["demo-tool"]),
            });
            sign_guarded(&KeyBytes(KEY), &b, &run, now()).is_ok()
        };
        assert!(again(&legacy) && !again(&all));
        let mut o = backed_up(DIGEST_A, &[]);
        o.backup = None;
        o.refused = Some(ud_root_proto::Refused {
            code: Refusal::ArchitectureUnrecorded,
            detail: None,
        });
        o.package = Some("demo-tool".into());
        assert_eq!(
            CoveredSet::after_backup(
                Some(&legacy),
                &pkgs(&["demo-tool"]),
                &id(),
                Ok(&ended(Some(&o)))
            ),
            Ok(Some(legacy.clone()))
        );
        let why = uncoverable("apt-upgrade", &o).to_string();
        assert!(
            why.contains("demo-tool") && why.contains("did not record its architecture"),
            "{why}"
        );
        let mut moved = backed_up(
            DIGEST_B,
            &[("demo-tool", Some("1.0-1")), ("libdemo2", None)],
        );
        for architecture in [None, Some("i386".to_owned())] {
            moved.backup.as_mut().unwrap().packages[0]
                .deb
                .as_mut()
                .unwrap()
                .architecture = architecture;
            assert!(matches!(
                CoveredSet::after_backup(
                    Some(&all),
                    &pkgs(&["demo-tool"]),
                    &id(),
                    Ok(&ended(Some(&moved)))
                ),
                Err(SignError::Invalid(_))
            ));
        }
    }

    /// DESIGN 14.5 *Coverage* (PLAN Task 27 Part D1): a covered effect set
    /// is signed; an uncovered package is named, added through the
    /// `backup` the desk signs for it, and the verb then signed; a package
    /// that cannot be added refuses the verb with the reason Pi is told.
    #[test]
    fn coverage_gate_covered_uncovered_then_added_and_impossible() {
        let (item, cap) = (item(), capability(0));
        let mut up = req(Verb::AptUpgrade(pkgs(&["demo-tool"])));
        up.effect_set = Some(upgrade_effects());
        // Covered: signed, the effect set as planned.
        let all = covered_set(
            DIGEST_A,
            &[("demo-tool", Some("1.0-1")), ("libdemo2", None)],
        );
        let mut run = run_scope(&item, &cap);
        run.covered = Some(&all);
        let s = sign_guarded(&KeyBytes(KEY), &up, &run, now()).unwrap();
        let a = ud_root_proto::decode(&s.frame, &KEY).unwrap().act.unwrap();
        assert_eq!(a.effect_set, Some(upgrade_effects()));
        // Uncovered: the new dependency is named.
        let part = covered_set(DIGEST_A, &[("demo-tool", Some("1.0-1"))]);
        run.covered = Some(&part);
        let missing = match sign_guarded(&KeyBytes(KEY), &up, &run, now()) {
            Err(SignError::Uncovered { verb, packages }) => {
                assert_eq!(verb, "apt-upgrade");
                packages
            }
            other => panic!("{other:?}"),
        };
        assert_eq!(missing, pkgs(&["libdemo2"]));
        assert_eq!(uncovered(&up, Some(&part)), missing);
        // It is added first: the `backup` names the item's key, the run's
        // manifest and the missing package, and is signed.
        let b = req(Verb::BackupApt {
            key: item.item_key.clone(),
            prev: Some(part.manifest_sha256.clone()),
            packages: missing.clone(),
        });
        let s = sign_guarded(&KeyBytes(KEY), &b, &run, now()).unwrap();
        let a = ud_root_proto::decode(&s.frame, &KEY).unwrap().act.unwrap();
        assert_eq!(
            (a.verb.as_str(), a.args),
            (
                "backup",
                vec![
                    "apt".to_owned(),
                    item.item_key.clone(),
                    DIGEST_A.to_owned(),
                    "libdemo2".to_owned()
                ]
            )
        );
        let o = backed_up(
            DIGEST_B,
            &[("demo-tool", Some("1.0-1")), ("libdemo2", None)],
        );
        let next = CoveredSet::after_backup(Some(&part), &missing, &id(), Ok(&ended(Some(&o))))
            .unwrap()
            .unwrap();
        assert_eq!(
            next,
            covered_set(
                DIGEST_B,
                &[("demo-tool", Some("1.0-1")), ("libdemo2", None)]
            )
        );
        run.covered = Some(&next);
        assert!(sign_guarded(&KeyBytes(KEY), &up, &run, now()).is_ok());
        // A report that does not cover what was asked, or that changes a
        // package's record, is no basis to sign on.
        for bad in [
            backed_up(DIGEST_B, &[("demo-tool", Some("1.0-1"))]),
            backed_up(
                DIGEST_B,
                &[("demo-tool", Some("0.9-1")), ("libdemo2", None)],
            ),
            backed_up(DIGEST_B, &[("libdemo2", None)]),
        ] {
            assert!(matches!(
                CoveredSet::after_backup(Some(&part), &missing, &id(), Ok(&ended(Some(&bad)))),
                Err(SignError::Invalid(_))
            ));
        }
        // Impossible: the backup refused, so the verb is refused, and Pi is
        // told why.
        let refused = Outcome {
            refused: Some(ud_root_proto::Refused {
                code: Refusal::NoRestoreMaterial,
                detail: None,
            }),
            package: Some("libdemo2".into()),
            backup: None,
            ..o.clone()
        };
        assert!(refused.valid());
        // Refused: the manifest is unchanged, the set as it was.
        assert_eq!(
            CoveredSet::after_backup(Some(&part), &missing, &id(), Ok(&ended(Some(&refused)))),
            Ok(Some(part.clone()))
        );
        let e = uncoverable("apt-upgrade", &refused);
        let SignError::Uncoverable {
            verb,
            package,
            reason,
        } = &e
        else {
            panic!("{e:?}");
        };
        assert_eq!((*verb, package.as_str()), ("apt-upgrade", "libdemo2"));
        assert!(
            reason.contains("no .deb of its installed version"),
            "{reason}"
        );
        assert!(e.to_string().contains("libdemo2 cannot be added"), "{e}");
        let limit = Outcome {
            refused: Some(ud_root_proto::Refused {
                code: Refusal::BackupLimit,
                detail: None,
            }),
            ..refused.clone()
        };
        assert!(
            uncoverable("apt-install", &limit)
                .to_string()
                .contains("2 GiB")
        );
        // A repair: its pending packages count as well as its set.
        let mut repair = req(Verb::AptRepair(vec![("libpend1".into(), "1.0-1".into())]));
        repair.effect_set = Some(vec![Effect {
            package: "libdep1".into(),
            installed: None,
            candidate: Some("2.0-1".into()),
        }]);
        let dep_only = covered_set(DIGEST_A, &[("libdep1", None)]);
        assert_eq!(uncovered(&repair, Some(&dep_only)), pkgs(&["libpend1"]));
        assert_eq!(uncovered(&repair, None), pkgs(&["libdep1", "libpend1"]));
        // Other verbs change nothing the gate covers.
        assert!(uncovered(&req(Verb::AptPlan(pkgs(&["demo-tool"]))), None).is_empty());
        // `MAX_BACKUP_PACKAGES` in one request are signed.
        let many: Vec<String> = (0..MAX_BACKUP_PACKAGES)
            .map(|i| format!("demo-{i:03}"))
            .collect();
        let b = req(Verb::BackupApt {
            key: item.item_key.clone(),
            prev: None,
            packages: many,
        });
        assert!(sign_guarded(&KeyBytes(KEY), &b, &run_scope(&item, &cap), now()).is_ok());
    }

    /// Review P328 (DESIGN 15.2.8): in a run whose backup covers packages,
    /// every apt-workflow mutation is signed only with a comparison vector
    /// of exactly the covered packages, and a package restore only with its
    /// expected restore too; Batch 4's parts are refused until Batch 4; a
    /// read never carries one.
    #[test]
    fn the_comparison_vector_gate() {
        use ud_root_proto::message::{Expected, Vector};
        let (item, cap) = (item(), capability(0));
        let held = covered_set(
            DIGEST_A,
            &[("demo-tool", Some("1.0-1")), ("libdemo2", None)],
        );
        let mut run = run_scope(&item, &cap);
        run.covered = Some(&held);
        let exp = |p: &str, v: Option<&str>| Expected {
            package: p.into(),
            version: v.map(Into::into),
            architecture: v.map(|_| "amd64".into()),
        };
        let right = Vector::covered(vec![exp("demo-tool", Some("1.0-1")), exp("libdemo2", None)]);
        let mut up = req(Verb::AptUpgrade(pkgs(&["demo-tool"])));
        up.effect_set = Some(upgrade_effects());
        let mut restore = req(Verb::RestoreApt {
            key: item.item_key.clone(),
            manifest: DIGEST_A.into(),
        });
        restore.effect_set = Some(Vec::new());
        let unguarded = |n| {
            Err(SignError::NotWithinItem(
                n,
                "an apt workflow's mutation without its comparison vector",
            ))
        };
        // Every mutation of the run needs one.
        assert_eq!(
            sign_act(&KeyBytes(KEY), &up, &run, now()),
            unguarded("apt-upgrade")
        );
        assert_eq!(
            sign_act(&KeyBytes(KEY), &restore, &run, now()),
            unguarded("restore")
        );
        // With it, signed, and the wrapper gets it.
        let mut g = up.clone();
        g.vector = Some(right.clone());
        let s = sign_act(&KeyBytes(KEY), &g, &run, now()).unwrap();
        let a = ud_root_proto::decode(&s.frame, &KEY).unwrap().act.unwrap();
        assert_eq!(a.vector, Some(right.clone()));
        // Not the run's backup's packages; Batch 4's parts not yet.
        let wrong = |v: Vector| {
            let mut g = up.clone();
            g.vector = Some(v);
            sign_act(&KeyBytes(KEY), &g, &run, now())
        };
        let not_backup = Err(SignError::NotWithinItem(
            "apt-upgrade",
            "a comparison vector that is not the run's backup's packages",
        ));
        assert_eq!(
            wrong(Vector::covered(vec![exp("demo-tool", Some("1.0-1"))])),
            not_backup
        );
        let mut more = right.clone();
        more.excluded = vec![Expected {
            architecture: None,
            ..exp("libother", Some("1.0"))
        }];
        assert_eq!(wrong(more), not_backup);
        for (version, architecture) in [
            ("1.0-1", None),
            ("1.0-1", Some("i386")),
            ("1.1-1", Some("amd64")),
        ] {
            let mut other = right.clone();
            other.covered[0].version = Some(version.into());
            other.covered[0].architecture = architecture.map(Into::into);
            assert_eq!(wrong(other), not_backup, "{version} {architecture:?}");
        }
        let mut moved = right.clone();
        moved.covered[0].version = Some("1.1-1".into());
        moved.covered[0].architecture = None;
        assert!(wrong(moved).is_ok());
        // A package restore needs its expected restore too.
        let mut r = restore.clone();
        r.vector = Some(right.clone());
        assert!(sign_act(&KeyBytes(KEY), &r, &run, now()).is_ok());
        r.effect_set = None;
        assert_eq!(
            sign_act(&KeyBytes(KEY), &r, &run, now()),
            Err(SignError::NotWithinItem(
                "restore",
                "a package restore without the restore it expects"
            ))
        );
        // Review P329-2: before the run's first backup, no mutation of an
        // apt item's run (here a unit's stop), vector or not.
        let mut early = run_scope(&item, &cap);
        early.covered = None;
        let account = ud_core::checker::ItemAccount::Root("update-desk".into());
        early.health_account = Some(&account);
        early.health_unit = Some("demo.service");
        let stop = req(Verb::Service {
            action: ud_root_proto::ServiceAction::Stop,
            unit: "demo.service".into(),
        });
        assert_eq!(
            sign_act(&KeyBytes(KEY), &stop, &early, now()),
            Err(SignError::NotWithinItem(
                "service",
                "an apt workflow's mutation before its package backup"
            ))
        );
        // Review P329-10: `apt-repair` in an apt item's run, refused.
        let mut repair = req(Verb::AptRepair(vec![("libpend1".into(), "1.0-1".into())]));
        repair.effect_set = Some(Vec::new());
        assert_eq!(
            sign_act(&KeyBytes(KEY), &repair, &run, now()),
            Err(SignError::NotWithinItem(
                "apt-repair",
                "apt-repair in an apt item's run: refused until it has a guard of its own"
            ))
        );
        // Never on a read.
        let mut read = req(Verb::DebInstalled(pkgs(&["demo-tool"])));
        read.vector = Some(right);
        assert!(matches!(
            sign_act(&KeyBytes(KEY), &read, &run, now()),
            Err(SignError::Invalid(_))
        ));
    }

    /// `backup` and `restore` are signed only for the run's own manifest
    /// (DESIGN 14.4's table; PLAN Task 27 Part D1): in the item's run, the
    /// item's key, the manifest the run's covered set holds, and for
    /// `backup` only packages not yet covered.
    #[test]
    fn backup_and_restore_signed_only_for_the_runs_own_manifest() {
        let (item, cap) = (item(), capability(0));
        let key = item.item_key.clone();
        let other_key = format!("item1-sha256:{}", "0d".repeat(32));
        let backup = |key: &str, prev: Option<&str>, p: &[&str]| {
            req(Verb::BackupApt {
                key: key.into(),
                prev: prev.map(Into::into),
                packages: pkgs(p),
            })
        };
        let restore = |key: &str, m: &str| {
            req(Verb::RestoreApt {
                key: key.into(),
                manifest: m.into(),
            })
        };
        let not_own = |name| Err(SignError::NotWithinItem(name, "not the run's own manifest"));
        // Before the run's first backup.
        let run = run_scope(&item, &cap);
        let s = sign_act(
            &KeyBytes(KEY),
            &backup(&key, None, &["demo-tool"]),
            &run,
            now(),
        )
        .unwrap();
        let a = ud_root_proto::decode(&s.frame, &KEY).unwrap().act.unwrap();
        assert_eq!(a.args, ["apt", key.as_str(), "none", "demo-tool"]);
        assert_eq!(
            sign_act(
                &KeyBytes(KEY),
                &backup(&key, Some(DIGEST_A), &["demo-tool"]),
                &run,
                now()
            ),
            not_own("backup")
        );
        assert_eq!(
            sign_guarded(&KeyBytes(KEY), &restore(&key, DIGEST_A), &run, now()),
            Err(SignError::NotWithinItem("restore", "the run has no backup"))
        );
        // With a manifest.
        let held = covered_set(DIGEST_A, &[("demo-tool", Some("1.0-1"))]);
        let mut run = run_scope(&item, &cap);
        run.covered = Some(&held);
        assert!(
            sign_act(
                &KeyBytes(KEY),
                &backup(&key, Some(DIGEST_A), &["libdemo2"]),
                &run,
                now()
            )
            .is_ok()
        );
        let s = sign_guarded(&KeyBytes(KEY), &restore(&key, DIGEST_A), &run, now()).unwrap();
        let a = ud_root_proto::decode(&s.frame, &KEY).unwrap().act.unwrap();
        assert_eq!(
            (a.verb.as_str(), a.args, a.effect_set),
            (
                "restore",
                vec!["apt".to_owned(), key.clone(), DIGEST_A.to_owned()],
                Some(Vec::new())
            )
        );
        for (r, want) in [
            (backup(&key, None, &["libdemo2"]), not_own("backup")),
            (
                backup(&key, Some(DIGEST_B), &["libdemo2"]),
                not_own("backup"),
            ),
            (restore(&key, DIGEST_B), not_own("restore")),
            (
                backup(&other_key, Some(DIGEST_A), &["libdemo2"]),
                Err(SignError::NotWithinItem("backup", "another item's key")),
            ),
            (
                restore(&other_key, DIGEST_A),
                Err(SignError::NotWithinItem("restore", "another item's key")),
            ),
            (
                backup(&key, Some(DIGEST_A), &["libdemo2", "demo-tool"]),
                Err(SignError::NotWithinItem(
                    "backup",
                    "a package the run's backup already covers",
                )),
            ),
        ] {
            assert_eq!(sign_guarded(&KeyBytes(KEY), &r, &run, now()), want, "{r:?}");
        }
        // Outside a run, and a run id that cannot name a directory.
        let mut check = check_scope(&cap, &[]);
        check.covered = Some(&held);
        let dots = Scope {
            context: Context::Run {
                run_id: "..",
                item: &item,
            },
            update: apt_update(),
            capability: &cap,
            installed: &[],
            covered: Some(&held),
            account_homes: None,
            upstream: None,
            npm: None,
            health_unit: None,
            health_process: None,
            health_account: None,
            item_paths: &[],
            reader: None,
        };
        for r in [
            backup(&key, Some(DIGEST_A), &["libdemo2"]),
            restore(&key, DIGEST_A),
        ] {
            assert_eq!(
                sign_guarded(&KeyBytes(KEY), &r, &check, now()),
                Err(SignError::OutsideRun(r.verb.name()))
            );
            assert!(matches!(
                sign_guarded(&KeyBytes(KEY), &r, &dots, now()),
                Err(SignError::Invalid(_))
            ));
        }
    }

    /// PLAN Task 27 Part D2a: a covered path, as a backup's report gives it.
    fn covered_path(path: &str, kind: Option<ud_root_proto::PathKind>) -> CoveredPath {
        CoveredPath {
            path: path.into(),
            kind,
            entries: u64::from(kind.is_some()),
            size: 0,
        }
    }

    fn with_paths(mut c: CoveredSet, paths: &[&str]) -> CoveredSet {
        for p in paths {
            c.paths.insert(
                (*p).to_owned(),
                covered_path(p, Some(ud_root_proto::PathKind::File)),
            );
        }
        c
    }

    /// PLAN Task 27 Part D2a: `backup path`, `restore path` and
    /// `discard-replaced` are signed only for the run's own manifest, as
    /// the apt kind; `backup path` only for paths outside the refused ones
    /// and the host's account homes, not covered yet and holding none that
    /// is; the two others only once a path is covered.
    #[test]
    fn path_verbs_signed_only_for_the_runs_own_manifest_and_root_paths() {
        let (item, cap) = (item(), capability(0));
        let key = item.item_key.clone();
        let homes = ["/home/alice".to_owned(), "/srv/svc-home".to_owned()];
        let backup = |prev: Option<&str>, p: &[&str]| {
            req(Verb::BackupPath {
                key: key.clone(),
                prev: prev.map(Into::into),
                paths: pkgs(p),
            })
        };
        let restore = |m: &str| {
            req(Verb::RestorePath {
                key: key.clone(),
                manifest: m.into(),
            })
        };
        let discard = |m: &str| {
            req(Verb::DiscardReplaced {
                key: key.clone(),
                manifest: m.into(),
            })
        };
        let sign = |r: &ActRequest, s: &Scope<'_>| sign_guarded(&KeyBytes(KEY), r, s, now());
        let refused = |name, why| Err(SignError::NotWithinItem(name, why));
        // Before the run's first backup.
        let mut run = run_scope(&item, &cap);
        run.account_homes = Some(&homes);
        let s = sign(&backup(None, &["/opt/demo", "/srv/stack/.env"]), &run).unwrap();
        let a = ud_root_proto::decode(&s.frame, &KEY).unwrap().act.unwrap();
        assert_eq!(
            a.args,
            ["path", key.as_str(), "none", "/opt/demo", "/srv/stack/.env"]
        );
        for (r, want) in [
            (
                backup(Some(DIGEST_A), &["/opt/demo"]),
                refused("backup", "not the run's own manifest"),
            ),
            (
                backup(None, &["/etc"]),
                refused("backup", "a refused backup path"),
            ),
            (
                backup(None, &["/run/demo"]),
                refused("backup", "a refused backup path"),
            ),
            (
                backup(None, &["/opt/app/.ssh"]),
                refused("backup", "a refused backup path"),
            ),
            (
                backup(None, &["/srv/svc-home"]),
                refused(
                    "backup",
                    "a path that is or holds an account's home directory",
                ),
            ),
            (
                backup(None, &["/opt/demo", "/srv"]),
                refused(
                    "backup",
                    "a path that is or holds an account's home directory",
                ),
            ),
            (
                restore(DIGEST_A),
                refused("restore", "the run's backup covers no path"),
            ),
            (
                discard(DIGEST_A),
                refused("discard-replaced", "the run's backup covers no path"),
            ),
        ] {
            assert_eq!(sign(&r, &run), want, "{r:?}");
        }
        // A path outside the wrapper's grammar is never signed.
        assert!(matches!(
            sign(&backup(None, &["/opt/de mo"]), &run),
            Err(SignError::Invalid(_))
        ));
        // The host's account homes unknown: no path is signed.
        let unknown = run_scope(&item, &cap);
        assert_eq!(
            sign(&backup(None, &["/opt/demo"]), &unknown),
            refused("backup", "the host's account homes are not known")
        );
        // A run's backup covering packages only: no path to restore.
        let apt_only = covered_set(DIGEST_A, &[("demo-tool", Some("1.0-1"))]);
        run.covered = Some(&apt_only);
        assert_eq!(
            sign(&restore(DIGEST_A), &run),
            refused("restore", "the run's backup covers no path")
        );
        assert!(sign(&backup(Some(DIGEST_A), &["/opt/demo"]), &run).is_ok());
        // Covering `/opt/demo`.
        let held = with_paths(apt_only.clone(), &["/opt/demo"]);
        run.covered = Some(&held);
        for r in [
            backup(Some(DIGEST_A), &["/opt/other"]),
            restore(DIGEST_A),
            discard(DIGEST_A),
        ] {
            assert!(sign(&r, &run).is_ok(), "{r:?}");
        }
        let s = sign(&discard(DIGEST_A), &run).unwrap();
        let a = ud_root_proto::decode(&s.frame, &KEY).unwrap().act.unwrap();
        assert_eq!(
            (a.verb.as_str(), a.args),
            ("discard-replaced", vec![key.clone(), DIGEST_A.to_owned()])
        );
        for (r, want) in [
            (
                backup(Some(DIGEST_A), &["/opt/demo/bin"]),
                refused(
                    "backup",
                    "a path the run's backup already covers, or one holding it",
                ),
            ),
            (
                backup(Some(DIGEST_A), &["/opt"]),
                refused(
                    "backup",
                    "a path the run's backup already covers, or one holding it",
                ),
            ),
            (
                restore(DIGEST_B),
                refused("restore", "not the run's own manifest"),
            ),
            (
                discard(DIGEST_B),
                refused("discard-replaced", "not the run's own manifest"),
            ),
        ] {
            assert_eq!(sign(&r, &run), want, "{r:?}");
        }
        // A pending set: none of them.
        let mut pending = held.clone();
        pending.pending = Some(PendingCommit {
            request: id(),
            prior: None,
        });
        run.covered = Some(&pending);
        for r in [
            backup(Some(DIGEST_A), &["/opt/other"]),
            restore(DIGEST_A),
            discard(DIGEST_A),
        ] {
            assert_eq!(
                sign(&r, &run),
                Err(SignError::Unconfirmed(r.verb.name())),
                "{r:?}"
            );
        }
        // Outside a run.
        let mut check = check_scope(&cap, &[]);
        check.covered = Some(&held);
        check.account_homes = Some(&homes);
        for r in [
            backup(Some(DIGEST_A), &["/opt/other"]),
            restore(DIGEST_A),
            discard(DIGEST_A),
        ] {
            assert_eq!(sign(&r, &check), Err(SignError::OutsideRun(r.verb.name())));
        }
    }

    /// PLAN Task 27 Part D2a: the covered set extends to paths. A path
    /// backup's report covers what was asked, keeps every earlier package
    /// and path as it was, and reconciles like a package backup's; a
    /// path the host could not keep is what Pi is told.
    #[test]
    fn covered_set_extends_to_paths() {
        use ud_root_proto::PathKind;
        let report = |digest: &str, packages: &[(&str, Option<&str>)], paths: Vec<CoveredPath>| {
            let mut o = backed_up(digest, packages);
            if let Some(b) = o.backup.as_mut() {
                b.paths = paths;
            }
            o
        };
        let prior = covered_set(DIGEST_A, &[("demo-tool", Some("1.0-1"))]);
        let asked = pkgs(&["/opt/demo", "/srv/new"]);
        let paths = vec![
            covered_path("/opt/demo", Some(PathKind::Directory)),
            covered_path("/srv/new", None),
        ];
        let o = report(DIGEST_B, &[("demo-tool", Some("1.0-1"))], paths.clone());
        let next = CoveredSet::after_backup(Some(&prior), &asked, &id(), Ok(&ended(Some(&o))))
            .unwrap()
            .unwrap();
        assert_eq!(next.manifest_sha256, DIGEST_B);
        assert!(next.covers("demo-tool") && next.covers_path("/opt/demo/bin"));
        assert!(next.covers_path("/srv/new") && !next.covers_path("/opt"));
        assert_eq!(next.paths.len(), 2);
        // A path asked for and not reported, or an earlier record changed.
        let missing = report(
            DIGEST_B,
            &[("demo-tool", Some("1.0-1"))],
            paths[..1].to_vec(),
        );
        let changed = report(
            DIGEST_C,
            &[("demo-tool", Some("1.0-1"))],
            vec![
                covered_path("/opt/demo", Some(PathKind::File)),
                covered_path("/srv/new", None),
                covered_path("/srv/x", None),
            ],
        );
        assert!(matches!(
            CoveredSet::after_backup(Some(&prior), &asked, &id(), Ok(&ended(Some(&missing)))),
            Err(SignError::Invalid(_))
        ));
        assert!(matches!(
            CoveredSet::after_backup(
                Some(&next),
                &pkgs(&["/srv/x"]),
                &id(),
                Ok(&ended(Some(&changed)))
            ),
            Err(SignError::Invalid(_))
        ));
        // Unconfirmed, then reconciled through its request: the same paths
        // confirm it; other paths are another set.
        let mut unconfirmed = o.clone();
        if let Some(b) = unconfirmed.backup.as_mut() {
            b.unconfirmed = true;
        }
        let pending =
            CoveredSet::after_backup(Some(&prior), &asked, &id(), Ok(&ended(Some(&unconfirmed))))
                .unwrap()
                .unwrap();
        let p = pending.pending.as_ref().expect("the commit is pending");
        assert_eq!(p.request.as_str(), id().as_str());
        assert_eq!(p.prior.as_deref(), Some(&prior));
        assert_eq!(
            pending.reconcile(Ok(&ended(Some(&o)))).unwrap(),
            Some(next.clone())
        );
        let other = report(
            DIGEST_B,
            &[("demo-tool", Some("1.0-1"))],
            paths[1..].to_vec(),
        );
        assert!(matches!(
            pending.reconcile(Ok(&ended(Some(&other)))),
            Err(SignError::Invalid(_))
        ));
        // A path that cannot be kept names itself.
        let refused = Outcome {
            backup: None,
            refused: Some(ud_root_proto::Refused {
                code: Refusal::EntryUnsupported,
                detail: Some("/opt/demo/fifo".into()),
            }),
            ..backed_up(DIGEST_B, &[])
        };
        let SignError::Uncoverable {
            package, reason, ..
        } = uncoverable("backup", &refused)
        else {
            panic!()
        };
        assert_eq!(package, "/opt/demo/fifo");
        assert!(
            reason.contains("cannot keep and restore exactly"),
            "{reason}"
        );
    }

    /// The reply of a `status` of an ended request carrying `o`.
    fn ended(o: Option<&Outcome>) -> Reply {
        let mut r = reply(id().as_str(), State::Ended);
        r.outcome = o.cloned();
        r
    }

    /// Review P170-C1: a `status` that failed (an unreadable outcome on
    /// the host is one) concludes nothing about a backup: an in-flight
    /// backup stays unresolved (neither the set before it nor a new one),
    /// a pending set stays pending; so does a request not yet ended. Only
    /// a request ended with no outcome at all leaves the set before it.
    #[test]
    fn a_failed_backup_status_concludes_nothing() {
        let r1 = RequestId::parse("11111111111111111111111111111111").unwrap();
        let before = covered_set(DIGEST_A, &[("demo-tool", Some("1.0-1"))]);
        let failed = ClientError::Refused {
            code: Refusal::Io,
            detail: Some("/var/lib/update-desk/requests/x.outcome".into()),
        };
        let asked = pkgs(&["libdemo2"]);
        for status in [Err(&failed), Err(&ClientError::Transport("timeout"))] {
            assert_eq!(
                CoveredSet::after_backup(Some(&before), &asked, &r1, status),
                Err(SignError::Unresolved)
            );
        }
        for state in [
            State::Running,
            State::Claimed,
            State::Started,
            State::Unknown,
        ] {
            let r = reply(id().as_str(), state);
            assert_eq!(
                CoveredSet::after_backup(Some(&before), &asked, &r1, Ok(&r)),
                Err(SignError::Unresolved),
                "{state:?}"
            );
        }
        for state in [
            State::Ended,
            State::StoppedAfterStart,
            State::Interrupted,
            State::CancelledBeforeStart,
        ] {
            let r = reply(id().as_str(), state);
            assert_eq!(
                CoveredSet::after_backup(Some(&before), &asked, &r1, Ok(&r)),
                Ok(Some(before.clone())),
                "{state:?}"
            );
        }
        // A pending set: a failed status leaves it pending (the caller keeps
        // it); a later one that reads the confirmed report binds it.
        let entries = [("demo-tool", Some("1.0-1")), ("libdemo2", None)];
        let mut unconfirmed = backed_up(DIGEST_B, &entries);
        unconfirmed.backup.as_mut().unwrap().unconfirmed = true;
        let pending =
            CoveredSet::after_backup(Some(&before), &asked, &r1, Ok(&ended(Some(&unconfirmed))))
                .unwrap()
                .unwrap();
        assert_eq!(pending.reconcile(Err(&failed)), Err(SignError::Unresolved));
        let confirmed = backed_up(DIGEST_B, &entries);
        assert_eq!(
            pending.reconcile(Ok(&ended(Some(&confirmed)))),
            Ok(Some(covered_set(DIGEST_B, &entries)))
        );
    }

    /// Review P168-C4, P169-C2: a backup reporting its commit unconfirmed
    /// makes the run's set pending on that request, keeping the set before
    /// it; nothing on the run's backup or packages is signed until the
    /// request's `status` reconciles it: confirmed, the set is bound;
    /// unchanged, the set before it is rebound; `backup_unusable` blocks.
    #[test]
    fn pending_backup_reconciles_through_its_request() {
        let (item, cap) = (item(), capability(0));
        let r1 = RequestId::parse("11111111111111111111111111111111").unwrap();
        let before = covered_set(DIGEST_A, &[("demo-tool", Some("1.0-1"))]);
        let entries = [("demo-tool", Some("1.0-1")), ("libdemo2", None)];
        let mut unconfirmed = backed_up(DIGEST_B, &entries);
        unconfirmed.backup.as_mut().unwrap().unconfirmed = true;
        assert!(unconfirmed.valid());
        let pending = CoveredSet::after_backup(
            Some(&before),
            &pkgs(&["libdemo2"]),
            &r1,
            Ok(&ended(Some(&unconfirmed))),
        )
        .unwrap()
        .unwrap();
        assert_eq!(pending.manifest_sha256, DIGEST_B);
        let p = pending.pending.as_ref().unwrap();
        assert_eq!((&p.request, p.prior.as_deref()), (&r1, Some(&before)));
        // Nothing is signed: the mutating verbs, a backup, a restore, with
        // either manifest.
        let mut run = run_scope(&item, &cap);
        run.covered = Some(&pending);
        let mut up = req(Verb::AptUpgrade(pkgs(&["demo-tool"])));
        up.effect_set = Some(upgrade_effects());
        let mut blocked = vec![up.clone()];
        for digest in [DIGEST_A, DIGEST_B] {
            blocked.push(req(Verb::RestoreApt {
                key: item.item_key.clone(),
                manifest: digest.into(),
            }));
            blocked.push(req(Verb::BackupApt {
                key: item.item_key.clone(),
                prev: Some(digest.into()),
                packages: pkgs(&["demo-new"]),
            }));
        }
        for r in &blocked {
            assert_eq!(
                sign_guarded(&KeyBytes(KEY), r, &run, now()),
                Err(SignError::Unconfirmed(r.verb.name())),
                "{r:?}"
            );
        }
        // Nor is another backup taken on it.
        assert_eq!(
            CoveredSet::after_backup(Some(&pending), &[], &id(), Ok(&ended(None))),
            Err(SignError::Unconfirmed("backup"))
        );
        // Still unconfirmed: still pending.
        assert_eq!(
            pending.reconcile(Ok(&ended(Some(&unconfirmed)))),
            Ok(Some(pending.clone()))
        );
        // Confirmed: bound, and the gate lifts.
        let confirmed = backed_up(DIGEST_B, &entries);
        let bound = pending
            .reconcile(Ok(&ended(Some(&confirmed))))
            .unwrap()
            .unwrap();
        assert_eq!(bound, covered_set(DIGEST_B, &entries));
        run.covered = Some(&bound);
        assert!(sign_guarded(&KeyBytes(KEY), &up, &run, now()).is_ok());
        // Unchanged (the rename never happened or did not survive): the set
        // before it is rebound; before the run's first backup, none.
        let unchanged = Outcome {
            backup: None,
            refused: Some(ud_root_proto::Refused {
                code: Refusal::Io,
                detail: Some("/var/lib/update-desk/backup/x/run-1/manifest.json".into()),
            }),
            ..confirmed.clone()
        };
        assert!(unchanged.valid());
        assert_eq!(
            pending.reconcile(Ok(&ended(Some(&unchanged)))),
            Ok(Some(before.clone()))
        );
        let first = CoveredSet::after_backup(
            None,
            &pkgs(&["libdemo2"]),
            &r1,
            Ok(&ended(Some(&unconfirmed))),
        )
        .unwrap()
        .unwrap();
        assert_eq!(first.reconcile(Ok(&ended(Some(&unchanged)))), Ok(None));
        // `backup_unusable` blocks; another manifest, or no outcome, is no
        // basis to bind anything.
        let unusable = Outcome {
            refused: Some(ud_root_proto::Refused {
                code: Refusal::BackupUnusable,
                detail: None,
            }),
            ..unchanged.clone()
        };
        assert_eq!(
            pending.reconcile(Ok(&ended(Some(&unusable)))),
            Err(SignError::Unreconciled("backup_unusable"))
        );
        let other = backed_up(DIGEST_A, &entries);
        assert!(matches!(
            pending.reconcile(Ok(&ended(Some(&other)))),
            Err(SignError::Invalid(_))
        ));
        assert!(matches!(
            pending.reconcile(Ok(&ended(None))),
            Err(SignError::Invalid(_))
        ));
        // A backup ended or interrupted with no outcome renamed nothing: the
        // set before it. A `manifest_changed` is never adopted.
        assert_eq!(
            CoveredSet::after_backup(Some(&before), &pkgs(&["libdemo2"]), &r1, Ok(&ended(None))),
            Ok(Some(before.clone()))
        );
        let changed = Outcome {
            refused: Some(ud_root_proto::Refused {
                code: Refusal::ManifestChanged,
                detail: None,
            }),
            ..unusable.clone()
        };
        assert_eq!(
            CoveredSet::after_backup(
                Some(&before),
                &pkgs(&["libdemo2"]),
                &r1,
                Ok(&ended(Some(&changed)))
            ),
            Err(SignError::Unreconciled("manifest_changed"))
        );
    }

    /// The wrapper's item-key grammar is the catalog's.
    #[test]
    fn item_keys_are_the_catalogs() {
        for k in [
            format!("item1-sha256:{}", "0c".repeat(32)),
            format!("item1-sha256:{}", "0C".repeat(32)),
            format!("item2-sha256:{}", "0c".repeat(32)),
            "apt:demo-tool".to_owned(),
            String::new(),
        ] {
            assert_eq!(
                ud_root_proto::grammar::item_key_ok(&k),
                ud_core::machine::item_key_ok(&k),
                "{k}"
            );
        }
        assert!(ud_root_proto::grammar::item_key_ok(&item().item_key));
    }

    fn fact(name: &str, installed: bool, version: &str) -> PackageFact {
        PackageFact {
            name: name.into(),
            installed,
            version: Some(version.into()),
            architecture: Some("amd64".into()),
            status: if installed {
                "install ok installed"
            } else {
                "deinstall ok config-files"
            }
            .into(),
        }
    }

    /// `apt-keep` is signed, in a run or outside one, only for the item's
    /// packages at the versions dpkg shows installed.
    #[test]
    fn apt_keep_signed_only_for_installed_versions() {
        let (item, cap) = (item(), capability(0));
        let facts = [
            fact("demo-tool", true, "1.0-1"),
            fact("libdemo1", false, "0.9"),
            fact("demo-other", true, "3.0"),
        ];
        let mut run = run_scope(&item, &cap);
        run.installed = &facts;
        let check = check_scope(&cap, &facts);
        let keep = |p: &[(&str, &str)]| {
            req(Verb::AptKeep(
                p.iter()
                    .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
                    .collect(),
            ))
        };
        for scope in [&run, &check] {
            assert!(
                sign_act(
                    &KeyBytes(KEY),
                    &keep(&[("demo-tool", "1.0-1")]),
                    scope,
                    now()
                )
                .is_ok()
            );
            for bad in [
                // Another version, a version not installed, a package
                // outside the item, a package with no fact.
                &[("demo-tool", "1.1-1")][..],
                &[("libdemo1", "0.9")],
                &[("demo-other", "3.0")],
                &[("demo-tool", "1.0-1"), ("libdemo1", "1.0")],
            ] {
                assert!(
                    matches!(
                        sign_act(&KeyBytes(KEY), &keep(bad), scope, now()),
                        Err(SignError::NotWithinItem("apt-keep", _))
                    ),
                    "{bad:?}"
                );
            }
        }
        // No facts, nothing signed.
        let bare = check_scope(&cap, &[]);
        assert!(
            sign_act(
                &KeyBytes(KEY),
                &keep(&[("demo-tool", "1.0-1")]),
                &bare,
                now()
            )
            .is_err()
        );
    }

    /// A service needs the checked card's health unit.
    #[test]
    fn service_without_card_health_unit_is_not_signable() {
        let (item, cap) = (item(), capability(0));
        let scope = run_scope(&item, &cap);
        {
            let verb = Verb::Service {
                action: ud_root_proto::ServiceAction::Status,
                unit: "demo.service".into(),
            };
            let name = verb.name();
            assert_eq!(
                sign_act(&KeyBytes(KEY), &req(verb), &scope, now()),
                Err(SignError::NotWithinItem(name, "another health unit"))
            );
        }
    }

    #[test]
    fn request_ids_are_random_and_strict() {
        let a = RequestId::random().unwrap();
        let b = RequestId::random().unwrap();
        assert_ne!(a, b);
        assert!(request_id_ok(a.as_str()));
        assert_eq!(RequestId::parse("0123"), None);
        assert_eq!(RequestId::parse(&"A".repeat(32)), None);
    }

    #[test]
    fn wrapper_path_is_the_enrolment_probes() {
        assert_eq!(WRAPPER_PATH, ud_core::enrolment::WRAPPER_PATH);
    }

    fn answer(
        reply: Option<Reply>,
        refused: Option<ud_root_proto::Refused>,
        hooks: bool,
    ) -> String {
        let a = Answer {
            wrapper: ud_root_proto::WrapperId {
                version: "0.1.0".into(),
                sha256: None,
            },
            test_hooks: hooks,
            accounts: None,
            separation: None,
            reply,
            refused,
        };
        format!("{}\n", serde_json::to_string(&a).unwrap())
    }

    fn reply(id: &str, state: State) -> Reply {
        Reply {
            request_id: id.into(),
            state,
            cancel_requested: false,
            submit_failed: false,
            result: None,
            output: None,
            outcome: None,
            nonce: None,
        }
    }

    type Seen = Arc<Mutex<Vec<(Vec<String>, Vec<u8>)>>>;

    /// A wrapper that answers `stdout`: an [`answer`] line is sealed for
    /// the message received, as the wrapper seals it (review P226-C1);
    /// anything else is written as it is.
    fn fake(stdout: String, code: i32) -> (FakeTransport, Seen) {
        fake_as(stdout, code, |line| line)
    }

    /// As [`fake`], with the sealed line passed through `forge` on its way
    /// back, as a shell function in the account's login could.
    fn fake_as(
        stdout: String,
        code: i32,
        forge: impl Fn(String) -> String + Send + Sync + 'static,
    ) -> (FakeTransport, Seen) {
        let seen: Seen = Arc::default();
        let s = seen.clone();
        let t = FakeTransport::new(|_, _| Err(TransportError::Refused("no input".into())))
            .with_input_handler(move |_, argv, input| {
                s.lock().unwrap().push((argv.to_vec(), input.to_vec()));
                let stdout = match serde_json::from_str::<Answer>(stdout.trim_end()) {
                    Ok(a) => {
                        let line = ud_root_proto::seal::seal_for(input, &KEY, &a).unwrap();
                        format!("{}\n", forge(String::from_utf8(line).unwrap()))
                    }
                    Err(_) => stdout.clone(),
                };
                Ok(CmdOutput {
                    code: Some(code),
                    stdout,
                    stderr: "sudo: a password is required".into(),
                    program_path: None,
                })
            });
        (t, seen)
    }

    fn redactor() -> Arc<Redactor> {
        Arc::new(Redactor::new(Arc::new(ud_core::clock::SystemClock)))
    }

    #[tokio::test]
    async fn client_sends_the_frame_on_stdin_through_sudo_with_no_arguments() {
        let s = signed_status(Some(0));
        let file = format!("E: secret-value-123 failed\n{}\n", "x".repeat(400));
        let (t, seen) = fake(
            answer(Some(with_output(State::Ended, &file, 0)), None, false),
            0,
        );
        let red = redactor();
        red.add(SecretMatcher::new("secret-value-123"));
        let mut log = OutputLog::new(red.clone());
        let got = send(&t, &host(), &s, &mut log, &red).await.unwrap();
        assert_eq!(got.state, State::Ended);
        assert_eq!(got.output, None, "raw output never leaves the client");
        let shown = log.render();
        assert!(shown.text.starts_with("E: [REDACTED] failed"), "{shown:?}");
        assert!(!shown.text.contains("secret-value-123"));
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(
            seen[0].0,
            ["sudo", "-n", "/usr/local/libexec/update-desk/ud-root"]
        );
        assert_eq!(seen[0].1, s.frame);
    }

    #[tokio::test]
    async fn client_refuses_test_builds_mismatches_and_other_hosts() {
        let s = signed_act(Verb::AptRefresh);
        let red = redactor();
        let (t, _) = fake(
            answer(Some(reply(id().as_str(), State::Started)), None, true),
            0,
        );
        assert_eq!(
            send(&t, &host(), &s, &mut OutputLog::new(red.clone()), &red).await,
            Err(ClientError::TestBuild)
        );
        let other = "fedcba9876543210fedcba9876543210";
        let (t, _) = fake(answer(Some(reply(other, State::Started)), None, false), 0);
        assert_eq!(
            send(&t, &host(), &s, &mut OutputLog::new(red.clone()), &red).await,
            Err(ClientError::Unverified)
        );
        let (t, seen) = fake(answer(None, None, false), 0);
        let elsewhere = HostSpec::local("demo-db", "Demo db").unwrap();
        assert_eq!(
            send(&t, &elsewhere, &s, &mut OutputLog::new(red.clone()), &red).await,
            Err(ClientError::WrongHost)
        );
        assert!(seen.lock().unwrap().is_empty(), "nothing was sent");
    }

    #[tokio::test]
    async fn client_reports_refusals_and_silence_without_quoting_the_host() {
        let s = signed_act(Verb::AptRefresh);
        let red = redactor();
        let refused = ud_root_proto::Refused {
            code: Refusal::InsecurePath,
            detail: Some("/usr/bin".into()),
        };
        let (t, _) = fake(answer(None, Some(refused), false), 2);
        assert_eq!(
            send(&t, &host(), &s, &mut OutputLog::new(red.clone()), &red).await,
            Err(ClientError::Refused {
                code: Refusal::InsecurePath,
                detail: Some("/usr/bin".into())
            })
        );
        let (t, _) = fake(String::new(), 1);
        let e = send(&t, &host(), &s, &mut OutputLog::new(red.clone()), &red)
            .await
            .unwrap_err();
        assert_eq!(e, ClientError::NoAnswer(Some(1)));
        assert!(!e.to_string().contains("password"), "{e}");
        let t = FakeTransport::new(|_, _| {
            Ok(CmdOutput {
                code: Some(0),
                stdout: String::new(),
                stderr: String::new(),
                program_path: None,
            })
        })
        .with_input_handler(|_, _, _| Err(TransportError::Connect("ssh: secret detail".into())));
        let e = send(&t, &host(), &s, &mut OutputLog::new(red.clone()), &red)
            .await
            .unwrap_err();
        assert_eq!(e, ClientError::Transport("connect"));
        assert!(!e.to_string().contains("secret detail"));
    }

    /// Review P226-C1: the client reads only a reply sealed for the
    /// message it sent. A body rewritten on the way back (its request id
    /// kept), an unsealed answer (an older wrapper's, or a refusal the
    /// wrapper could not bind to the message), a genuine reply to another
    /// message, and a reply naming another item are all no answer: never a
    /// refusal, *not run* or a failure. The exit status is no evidence
    /// either way.
    #[tokio::test]
    async fn client_reads_only_a_reply_sealed_for_its_message() {
        let red = redactor();
        let s = signed_act(Verb::AptRefresh);
        let started = || answer(Some(reply(id().as_str(), State::Started)), None, false);
        let send_to = |t: FakeTransport| {
            let (red, s) = (red.clone(), s.clone());
            async move { send(&t, &host(), &s, &mut OutputLog::new(red.clone()), &red).await }
        };
        // A genuine sealed reply counts whatever the exit status says.
        for code in [0, 1, 2, 255] {
            let (t, _) = fake(started(), code);
            assert_eq!(
                send_to(t).await.map(|r| r.state),
                Ok(State::Started),
                "{code}"
            );
        }
        // Rewritten on the way back, the request id and the HMAC kept,
        // whatever the exit status.
        for code in [0, 2] {
            let (t, _) = fake_as(started(), code, |l| {
                l.replace("\"started\"", "\"cancelled_before_start\"")
            });
            assert_eq!(send_to(t).await, Err(ClientError::Unverified), "{code}");
        }
        // A sealed refusal is a refusal; the same refusal unsealed (as the
        // wrapper writes one before it authenticates a message, or a
        // forger writes any) is no answer.
        let refused = || {
            answer(
                None,
                Some(ud_root_proto::Refused {
                    code: Refusal::Reused,
                    detail: None,
                }),
                false,
            )
        };
        let (t, _) = fake(refused(), 2);
        assert!(matches!(
            send_to(t).await,
            Err(ClientError::Refused {
                code: Refusal::Reused,
                ..
            })
        ));
        for plain in [refused(), started()] {
            let t = FakeTransport::new(|_, _| Err(TransportError::Refused("no input".into())))
                .with_input_handler(move |_, _, _| {
                    Ok(CmdOutput {
                        code: Some(0),
                        stdout: plain.clone(),
                        stderr: String::new(),
                        program_path: None,
                    })
                });
            assert_eq!(send_to(t).await, Err(ClientError::Unverified));
        }
        // A genuine reply to another message: another request's `act`,
        // and the same request's `status`, replayed against this one.
        let other = {
            let (item, cap) = (item(), capability(0));
            let scope = run_scope(&item, &cap);
            let act = Act {
                verb: "apt-refresh".into(),
                args: vec![],
                effect_set: None,
                approval_id: None,
                origins: None,
                vector: None,
            };
            let other = RequestId::parse("fedcba9876543210fedcba9876543210").unwrap();
            let k = KeyBytes(KEY);
            sign(&k, Kind::Act, &other, Some(act), None, &scope, now()).unwrap()
        };
        let status = signed_status(None);
        assert_eq!(status.request_id, s.request_id);
        for replayed in [other.frame.clone(), status.frame.clone()] {
            let a: Answer = serde_json::from_str(started().trim_end()).unwrap();
            let line = ud_root_proto::seal::seal_for(&replayed, &KEY, &a).unwrap();
            let line = format!("{}\n", String::from_utf8(line).unwrap());
            let t = FakeTransport::new(|_, _| Err(TransportError::Refused("no input".into())))
                .with_input_handler(move |_, _, _| {
                    Ok(CmdOutput {
                        code: Some(0),
                        stdout: line.clone(),
                        stderr: String::new(),
                        program_path: None,
                    })
                });
            assert_eq!(send_to(t).await, Err(ClientError::Unverified));
        }
        // Sealed under this message's own reply key, but naming another
        // item, run, host or kind: the wrapper never writes it, and the
        // client reads none of it.
        let (msg, mac) = ud_root_proto::decode_with_mac(&s.frame, &KEY).unwrap();
        let key = ReplyKey::derive(&KeyBytes(KEY), &mac).unwrap();
        let a: Answer = serde_json::from_str(started().trim_end()).unwrap();
        let base = ud_root_proto::Sealed {
            kind: msg.kind,
            request_id: msg.request_id.clone(),
            host_id: msg.host_id.clone(),
            run_id: msg.run_id.clone(),
            item_id: msg.item_id.clone(),
            answer: a,
        };
        let variants = [
            ud_root_proto::Sealed {
                item_id: "item-other".into(),
                ..base.clone()
            },
            ud_root_proto::Sealed {
                run_id: "run-other".into(),
                ..base.clone()
            },
            ud_root_proto::Sealed {
                host_id: "demo-db".into(),
                ..base.clone()
            },
            ud_root_proto::Sealed {
                kind: Kind::Status,
                ..base.clone()
            },
            ud_root_proto::Sealed {
                request_id: "fedcba9876543210fedcba9876543210".into(),
                ..base.clone()
            },
        ];
        for v in [base.clone()].into_iter().chain(variants) {
            let ok = v == base;
            let line = ud_root_proto::seal::seal(&v, &key).unwrap();
            let line = format!("{}\n", String::from_utf8(line).unwrap());
            let t = FakeTransport::new(|_, _| Err(TransportError::Refused("no input".into())))
                .with_input_handler(move |_, _, _| {
                    Ok(CmdOutput {
                        code: Some(0),
                        stdout: line.clone(),
                        stderr: String::new(),
                        program_path: None,
                    })
                });
            let got = send_to(t).await;
            if ok {
                assert_eq!(got.map(|r| r.state), Ok(State::Started));
            } else {
                assert_eq!(got, Err(ClientError::Unverified), "{v:?}");
            }
        }
        assert!(
            ClientError::Unverified
                .to_string()
                .contains("run the install command again")
        );
    }

    /// A status signed for output from `from`.
    fn signed_status(from: Option<u64>) -> Signed {
        let (item, cap) = (item(), capability(0));
        let scope = run_scope(&item, &cap);
        sign_status(&KeyBytes(KEY), &id(), from, &scope, now()).unwrap()
    }

    /// A reply carrying `file[from..]` as the wrapper would send it.
    fn with_output(state: State, file: &str, from: usize) -> Reply {
        let mut r = reply(id().as_str(), state);
        let end = file.len().min(from + ud_root_proto::MAX_OUTPUT_BYTES);
        r.output = Some(ud_root_proto::Output {
            from: from as u64,
            bytes: ud_root_proto::message::hex_encode(&file.as_bytes()[from..end]),
            total: file.len() as u64,
        });
        r
    }

    /// Answers the host forges cannot make the desk show more: not a
    /// claimed end, not a moved offset or a short file (review P146-C3).
    #[tokio::test]
    async fn forged_offsets_and_states_change_nothing_shown() {
        const K: &str = "Kq7vT2mX9pL4sR8wZ1nB6yH3cF5gJ0dQ";
        let red = redactor();
        red.add(SecretMatcher::new(K));
        let file = format!("{}\nkey {}", "a".repeat(3000), &K[..20]);
        let mut log = OutputLog::new(red.clone());
        let s = signed_status(log.next_from());
        let (t, _) = fake(
            answer(Some(with_output(State::Running, &file, 0)), None, false),
            0,
        );
        send(&t, &host(), &s, &mut log, &red).await.unwrap();
        let before = log.render();
        assert!(!before.text.contains(&K[..6]) && before.withheld_bytes > 0);
        // Claiming the end lifts nothing.
        for state in [State::Ended, State::StoppedAfterStart, State::Interrupted] {
            let s = signed_status(log.next_from());
            let from = s.output_from.unwrap() as usize;
            let (t, _) = fake(
                answer(Some(with_output(state, &file, from)), None, false),
                0,
            );
            send(&t, &host(), &s, &mut log, &red).await.unwrap();
            assert_eq!(log.render(), before, "{state:?}");
        }
        // A moved offset, a shrunk file, a wrong length, bad hex: each
        // makes it discontinuous, and nothing more is shown.
        let forgeries: [fn(&mut ud_root_proto::Output); 5] = [
            |o| o.from = 0,
            |o| o.total = 100,
            |o| o.total += 7,
            |o| o.bytes.push_str("zz"),
            |o| o.bytes.truncate(o.bytes.len() - 2),
        ];
        for forge in forgeries {
            let mut log = OutputLog::new(red.clone());
            let s = signed_status(log.next_from());
            let (t, _) = fake(
                answer(Some(with_output(State::Running, &file, 0)), None, false),
                0,
            );
            send(&t, &host(), &s, &mut log, &red).await.unwrap();
            let shown = log.render();
            let longer = format!("{file}{}\nmore", &K[20..]);
            let s = signed_status(log.next_from());
            let mut r = with_output(State::Ended, &longer, s.output_from.unwrap() as usize);
            forge(r.output.as_mut().unwrap());
            let (t, _) = fake(answer(Some(r), None, false), 0);
            send(&t, &host(), &s, &mut log, &red).await.unwrap();
            let after = log.render();
            assert!(after.discontinuous, "{after:?}");
            assert_eq!(after.text, shown.text);
            assert_eq!(log.next_from(), None, "it asks for nothing more");
        }
        // Output for an `act`, which asked for none, is not taken either.
        let mut log = OutputLog::new(red.clone());
        let (t, _) = fake(
            answer(Some(with_output(State::Started, &file, 0)), None, false),
            0,
        );
        send(&t, &host(), &signed_act(Verb::AptRefresh), &mut log, &red)
            .await
            .unwrap();
        assert!(log.render().discontinuous);
    }

    /// A saved key in every string the host returns: each is redacted, and
    /// a field that breaks its grammar refuses the answer (review P145-C5).
    #[tokio::test]
    async fn saved_keys_in_returned_fields_are_redacted() {
        let s = signed_act(Verb::AptRefresh);
        let red = redactor();
        let (in_result, in_code, in_status, in_path) = (
            "saved-key-for-result",
            "savedkeyforcode",
            "SAVEDKEY4STATUS",
            "savedkeyinpath",
        );
        for k in [in_result, in_code, in_status, in_path] {
            red.add(SecretMatcher::new(k));
        }
        let mut r = reply(id().as_str(), State::Ended);
        r.result = Some(ud_root_proto::ResultRecord {
            service_result: in_result.into(),
            exit_code: Some(in_code.into()),
            exit_status: Some(in_status.into()),
        });
        let (t, _) = fake(answer(Some(r), None, false), 0);
        let got = send(&t, &host(), &s, &mut OutputLog::new(red.clone()), &red)
            .await
            .unwrap();
        let text = format!("{:?}", got.result.unwrap());
        for k in [in_result, in_code, in_status] {
            assert!(!text.contains(k), "{text}");
        }
        let refused = ud_root_proto::Refused {
            code: Refusal::InsecurePath,
            detail: Some(format!("/var/lib/{in_path}")),
        };
        let (t, _) = fake(answer(None, Some(refused), false), 2);
        match send(&t, &host(), &s, &mut OutputLog::new(red.clone()), &red).await {
            Err(ClientError::Refused {
                detail: Some(d), ..
            }) => {
                assert!(!d.contains(in_path), "{d}");
            }
            other => panic!("{other:?}"),
        }
        // Free text where a grammar is expected.
        let mut r = reply(id().as_str(), State::Ended);
        r.result = Some(ud_root_proto::ResultRecord {
            service_result: format!("failed: {in_result}"),
            exit_code: None,
            exit_status: None,
        });
        let (t, _) = fake(answer(Some(r), None, false), 0);
        assert_eq!(
            send(&t, &host(), &s, &mut OutputLog::new(red.clone()), &red).await,
            Err(ClientError::BadAnswer)
        );
        let refused = ud_root_proto::Refused {
            code: Refusal::Io,
            detail: Some(format!("could not read {in_path}")),
        };
        let (t, _) = fake(answer(None, Some(refused), false), 2);
        assert_eq!(
            send(&t, &host(), &s, &mut OutputLog::new(red.clone()), &red).await,
            Err(ClientError::Refused {
                code: Refusal::Io,
                detail: None
            })
        );
        let bad_version = answer(Some(reply(id().as_str(), State::Ended)), None, false)
            .replace("\"0.1.0\"", "\"0.1.0 savedkeyinpath\"");
        let (t, _) = fake(bad_version, 0);
        assert_eq!(
            send(&t, &host(), &s, &mut OutputLog::new(red.clone()), &red).await,
            Err(ClientError::BadAnswer)
        );
    }

    /// A unit check's refusal detail may now hold `@`, `:` and `\` (PLAN
    /// Task 27 Part C1): a saved key beside them, or written with a JSON
    /// escape they allow, still comes out redacted, through the whole
    /// client path (review P150 note).
    #[tokio::test]
    async fn unit_path_details_are_redacted_through_the_client() {
        let s = signed_act(Verb::AptRefresh);
        let red = redactor();
        let key = "savedunitkey42";
        red.add(SecretMatcher::new(key));
        for detail in [
            format!("/run/systemd/generator/dev-disk-by\\x2d{key}.swap"),
            format!("/etc/systemd/system/getty@{key}.service.d/x.conf"),
            format!("/etc/systemd/system/a:{key}\\x2db.socket"),
            "/etc/systemd/system/\\u0073avedunitkey42.service".to_owned(),
        ] {
            assert!(detail_path_ok(&detail), "{detail}");
            let refused = ud_root_proto::Refused {
                code: Refusal::UnitRebootAction,
                detail: Some(detail.clone()),
            };
            let (t, _) = fake(answer(None, Some(refused), false), 2);
            match send(&t, &host(), &s, &mut OutputLog::new(red.clone()), &red).await {
                Err(ClientError::Refused {
                    code: Refusal::UnitRebootAction,
                    detail: Some(d),
                }) => {
                    assert!(!d.contains(key) && !d.contains("avedunitkey42"), "{d}");
                    assert_ne!(d, detail);
                }
                other => panic!("{detail}: {other:?}"),
            }
        }
    }

    /// An apt verb's outcome (PLAN Task 27 Part C2a) reaches the desk only
    /// as the step writes one: its refusal's path redacted, its effect set
    /// unaltered, and an answer refused whole when a saved key sits in the
    /// effect set or the outcome breaks its shape.
    #[tokio::test]
    async fn apt_outcomes_are_checked_and_redacted() {
        let s = signed_status(Some(0));
        let red = redactor();
        let key = "savedkeyinoutcome";
        red.add(SecretMatcher::new(key));
        let planned = ud_root_proto::Outcome {
            verb: "apt-plan".into(),
            effect_set: Some(upgrade_effects()),
            changed: false,
            complete: true,
            refused: Some(ud_root_proto::Refused {
                code: Refusal::UnitRebootAction,
                detail: Some(format!("/usr/lib/systemd/system/{key}.service")),
            }),
            parser_mismatch: false,
            package: None,
            pending: None,
            kept: None,
            backup: None,
            paths: None,
            npm: None,
            compose: None,
            services: None,
            service: None,
            saved_debs: None,
            installed: None,
            reads: None,
            file: None,
            origins: None,
            journal: None,
            host: None,
            process: None,
            retries: Vec::new(),
            job_units: Vec::new(),
            blocked: None,
            restart: None,
        };
        let mut r = reply(id().as_str(), State::Ended);
        r.outcome = Some(planned.clone());
        let (t, _) = fake(answer(Some(r), None, false), 0);
        let got = send(&t, &host(), &s, &mut OutputLog::new(red.clone()), &red)
            .await
            .unwrap();
        let o = got.outcome.unwrap();
        assert_eq!(o.effect_set, Some(upgrade_effects()));
        let d = o.refused.unwrap().detail.unwrap();
        assert!(!d.contains(key), "{d}");
        // A key where a version would be, and an outcome no step writes.
        let mut keyed = planned.clone();
        keyed.effect_set.as_mut().unwrap()[0].candidate = Some(format!("1.{key}"));
        let mut changed_plan = planned.clone();
        changed_plan.changed = true;
        let mut keyed_package = planned.clone();
        keyed_package.package = Some(format!("lib{key}"));
        let keyed_pending = ud_root_proto::Outcome {
            verb: "apt-plan-repair".into(),
            pending: Some(vec![ud_root_proto::PackageVersion {
                package: format!("lib{key}"),
                version: "1.0".into(),
            }]),
            effect_set: Some(vec![]),
            refused: None,
            ..planned.clone()
        };
        // Review P158-C3: records no writer makes, fields omitted.
        let impossible: Vec<ud_root_proto::Outcome> = [
            r#"{"verb":"apt-upgrade","complete":true}"#,
            r#"{"verb":"apt-upgrade","changed":true,"complete":true}"#,
            r#"{"verb":"apt-upgrade","changed":true,"complete":true,"effect_set":[{"package":"demo-tool","installed":"1.0-1"}]}"#,
            r#"{"verb":"apt-plan","complete":true}"#,
            r#"{"verb":"apt-refresh"}"#,
        ]
        .iter()
        .map(|j| serde_json::from_str(j).unwrap())
        .collect();
        // Review P161-C3: one package and version kept twice.
        let one = ud_root_proto::Kept {
            package: "demo-tool".into(),
            version: "1.0-1".into(),
            result: ud_root_proto::KeepResult::Saved,
            sha256: Some("ab".repeat(32)),
        };
        let twice = ud_root_proto::Outcome {
            verb: "apt-keep".into(),
            effect_set: None,
            refused: None,
            kept: Some(vec![
                one.clone(),
                ud_root_proto::Kept {
                    result: ud_root_proto::KeepResult::NoRoom,
                    sha256: None,
                    ..one.clone()
                },
            ]),
            ..planned.clone()
        };
        let mut once = twice.clone();
        once.kept.as_mut().unwrap().truncate(1);
        assert!(once.valid(), "{once:?}");
        // PLAN Task 27 Part D1: a backup's report passes as it is, and is
        // refused whole with a saved key in it.
        let report = backed_up(DIGEST_A, &[("demo-tool", Some("1.0-1"))]);
        let mut r = reply(id().as_str(), State::Ended);
        r.outcome = Some(report.clone());
        let (t, _) = fake(answer(Some(r), None, false), 0);
        let got = send(&t, &host(), &s, &mut OutputLog::new(red.clone()), &red)
            .await
            .unwrap();
        assert_eq!(got.outcome, Some(report));
        let keyed_backup = backed_up(DIGEST_A, &[(&format!("lib{key}"), Some("1.0-1"))]);
        for bad in [
            keyed,
            changed_plan,
            keyed_package,
            keyed_pending,
            twice,
            keyed_backup,
        ]
        .into_iter()
        .chain(impossible)
        {
            let mut r = reply(id().as_str(), State::Ended);
            r.outcome = Some(bad);
            let (t, _) = fake(answer(Some(r), None, false), 0);
            assert_eq!(
                send(&t, &host(), &s, &mut OutputLog::new(red.clone()), &red).await,
                Err(ClientError::BadAnswer)
            );
        }
    }
    fn npm_policy() -> ud_core::machine::MachineUpstream {
        use ud_core::version::{Channel, Constraint, Scheme};
        ud_core::machine::MachineUpstream {
            source: ud_core::machine::UpstreamSource::NpmRegistry {
                package: "demo-cli".into(),
            },
            scheme: Scheme::Semver,
            channel: Channel::Stable,
            pin: Some(Constraint::parse(Scheme::Semver, ">=1.0.0, <2.0.0").unwrap()),
            expect: None,
        }
    }
    #[test]
    fn npm_signer_enforces_target_pin_exact_effect_and_coverage() {
        let mut item = item();
        item.target_version = "1.2.0".into();
        let cap = capability(0);
        let update = Update::Npm {
            package: "demo-cli".into(),
            prefix: ud_root_proto::NPM_PREFIX.into(),
        };
        let policy = npm_policy();
        let mut effect = NpmEffect {
            package: "demo-cli".into(),
            version: "1.3.0".into(),
            bins: pkgs(&["demo"]),
        };
        let paths = effect.paths().unwrap();
        let covered = with_paths(
            covered_set(&"ab".repeat(32), &[]),
            &paths.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        let request = |p: &str, v: &str| {
            req(Verb::NpmGlobal {
                package: p.into(),
                version: v.into(),
            })
        };
        let mut scope = run_scope(&item, &cap);
        scope.update = &update;
        scope.upstream = Some(&policy);
        scope.npm = Some(&effect);
        scope.covered = Some(&covered);
        assert!(sign_act(&KeyBytes(KEY), &request("demo-cli", "1.3.0"), &scope, now()).is_ok());
        for version in ["1.1.0", "2.0.0", "latest", "^1.3.0", "1.3.1"] {
            assert!(
                sign_act(&KeyBytes(KEY), &request("demo-cli", version), &scope, now()).is_err(),
                "{version}"
            );
        }
        scope.covered = None;
        assert!(within_snapshot(&request("demo-cli", "1.3.0"), &scope).is_err());
        scope.covered = Some(&covered);
        scope.upstream = None;
        assert!(within_snapshot(&request("demo-cli", "1.3.0"), &scope).is_err());
        // Decision 40: an exact other package, even during an apt item.
        effect.package = "fix-tool".into();
        effect.version = "9.0.0".into();
        let paths = effect.paths().unwrap();
        let covered = with_paths(
            covered_set(&"ab".repeat(32), &[]),
            &paths.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        let mut scope = run_scope(&item, &cap);
        scope.npm = Some(&effect);
        scope.covered = Some(&covered);
        assert!(sign_act(&KeyBytes(KEY), &request("fix-tool", "9.0.0"), &scope, now()).is_ok());
        scope.context = Context::Check {
            check_id: "check-1",
            host_id: "demo-web",
            record_id: "demo-cli",
            enrolment_rev: 1,
        };
        assert!(matches!(
            within_snapshot(&request("fix-tool", "9.0.0"), &scope),
            Err(SignError::OutsideRun(_))
        ));
        assert_eq!(
            npm_uncovered(
                &ud_root_proto::NpmReport {
                    package: "fix-tool".into(),
                    version: "9.0.0".into(),
                    bin_links: pkgs(&["/usr/local/bin/extra"])
                },
                &covered
            ),
            pkgs(&["/usr/local/bin/extra"])
        );
    }
    fn compose_coverage() -> CoveredSet {
        let mut c = with_paths(
            covered_set(&"ab".repeat(32), &[]),
            &["/srv/stack/compose.yaml", "/srv/stack/web.env"],
        );
        c.compose = Some(ud_root_proto::CoveredCompose {
            file: "/srv/stack/compose.yaml".into(),
            config_sha256: "ab".repeat(32),
            env_files: pkgs(&["/srv/stack/web.env"]),
            images: vec![ud_root_proto::CoveredImage {
                service: "web".into(),
                reference: "demo/web:1".into(),
                image_id: format!("sha256:{}", "a".repeat(64)),
            }],
        });
        c
    }
    #[test]
    fn compose_signer_limits_file_services_coverage_and_outside_run() {
        let (item, cap) = (item(), capability(0));
        let file = "/srv/stack/compose.yaml";
        let update = Update::Container {
            compose_file: file.into(),
            services: pkgs(&["web"]),
        };
        let mut scope = run_scope(&item, &cap);
        scope.update = &update;
        let status = req(Verb::ComposeStatus {
            file: file.into(),
            services: pkgs(&["web"]),
        });
        assert!(sign_act(&KeyBytes(KEY), &status, &scope, now()).is_ok());
        for (f, svc) in [
            ("/srv/other.yaml", "web"),
            (file, "other"),
            (file, "--build"),
        ] {
            let r = req(Verb::ComposeStatus {
                file: f.into(),
                services: pkgs(&[svc]),
            });
            assert!(sign_act(&KeyBytes(KEY), &r, &scope, now()).is_err());
        }
        let up = req(Verb::ComposeUp {
            file: file.into(),
            config_sha256: "ab".repeat(32),
            services: pkgs(&["web"]),
        });
        assert!(within_snapshot(&up, &scope).is_err());
        let c = compose_coverage();
        scope.covered = Some(&c);
        assert!(sign_act(&KeyBytes(KEY), &up, &scope, now()).is_ok());
        for verb in [
            Verb::ComposeUp {
                file: file.into(),
                config_sha256: "cd".repeat(32),
                services: pkgs(&["web"]),
            },
            Verb::ComposePull {
                file: file.into(),
                config_sha256: "cd".repeat(32),
                services: pkgs(&["web"]),
            },
        ] {
            assert!(sign_act(&KeyBytes(KEY), &req(verb), &scope, now()).is_err());
        }
        let restore = req(Verb::RestoreCompose {
            key: item.item_key.clone(),
            manifest: c.manifest_sha256.clone(),
        });
        assert!(sign_act(&KeyBytes(KEY), &restore, &scope, now()).is_ok());
        scope.context = Context::Check {
            check_id: "check-1",
            host_id: "demo-web",
            record_id: "demo-stack",
            enrolment_rev: 1,
        };
        assert!(sign_act(&KeyBytes(KEY), &status, &scope, now()).is_ok());
        for r in [&up, &restore] {
            assert!(within_snapshot(r, &scope).is_err());
        }
        let mut pending = c.clone();
        pending.pending = Some(PendingCommit {
            request: id(),
            prior: None,
        });
        scope = run_scope(&item, &cap);
        scope.update = &update;
        scope.covered = Some(&pending);
        assert!(matches!(
            within_snapshot(&up, &scope),
            Err(SignError::Unconfirmed(_))
        ));
    }
    #[test]
    fn compose_backup_report_adoption_checks_identity_and_prior_records() {
        let c = compose_coverage();
        let mut o = backed_up(&c.manifest_sha256, &[]);
        let b = o.backup.as_mut().unwrap();
        b.paths = c.paths.values().cloned().collect();
        b.compose = c.compose.clone();
        let reply = ended(Some(&o));
        let accepted = CoveredSet::after_compose_backup(
            None,
            &id(),
            "/srv/stack/compose.yaml",
            &pkgs(&["web"]),
            Ok(&reply),
        )
        .unwrap()
        .unwrap();
        assert_eq!(accepted.compose, c.compose);
        assert!(
            CoveredSet::after_compose_backup(
                None,
                &id(),
                "/srv/other.yaml",
                &pkgs(&["web"]),
                Ok(&reply)
            )
            .is_err()
        );
        assert!(
            CoveredSet::after_compose_backup(
                None,
                &id(),
                "/srv/stack/compose.yaml",
                &pkgs(&["other"]),
                Ok(&reply)
            )
            .is_err()
        );
        let mut prior = accepted.clone();
        prior.compose.as_mut().unwrap().images[0].image_id = format!("sha256:{}", "b".repeat(64));
        assert!(CoveredSet::after_backup(Some(&prior), &[], &id(), Ok(&reply)).is_err());
    }
    #[test]
    fn service_signer_limits_unit_and_mutations_to_a_run() {
        let (item, cap) = (item(), capability(0));
        // Review P329-2: an apt item's run signs a unit's action once its
        // package backup exists, with its comparison vector.
        let held = covered_set(DIGEST_A, &[("demo-tool", Some("1.0-1"))]);
        let mut run = run_scope(&item, &cap);
        run.covered = Some(&held);
        let mut check = check_scope(&cap, &[]);
        let account = ud_core::checker::ItemAccount::Root("update-desk".into());
        for scope in [&mut run, &mut check] {
            scope.health_account = Some(&account);
            scope.health_unit = Some("demo.service");
        }
        for action in [
            ud_root_proto::ServiceAction::Status,
            ud_root_proto::ServiceAction::Start,
            ud_root_proto::ServiceAction::Stop,
            ud_root_proto::ServiceAction::Restart,
            ud_root_proto::ServiceAction::RestartCheck,
        ] {
            let request = req(Verb::Service {
                action,
                unit: "demo.service".into(),
            });
            assert!(sign_guarded(&KeyBytes(KEY), &request, &run, now()).is_ok());
            assert_eq!(
                sign_act(&KeyBytes(KEY), &request, &check, now()).is_ok(),
                action == ud_root_proto::ServiceAction::Status
            );
            let wrong = req(Verb::Service {
                action,
                unit: "other.service".into(),
            });
            assert!(sign_act(&KeyBytes(KEY), &wrong, &run, now()).is_err());
            assert!(sign_act(&KeyBytes(KEY), &wrong, &check, now()).is_err());
        }
        for unit in [
            "systemd-reboot.service",
            "demo@.service",
            "demo.target",
            "--all",
        ] {
            run.health_unit = Some(unit);
            assert!(
                sign_act(
                    &KeyBytes(KEY),
                    &req(Verb::Service {
                        action: ud_root_proto::ServiceAction::Status,
                        unit: unit.into()
                    }),
                    &run,
                    now()
                )
                .is_err()
            );
        }
    }
    #[test]
    fn service_signer_distinguishes_same_name_in_system_user_and_unknown_managers() {
        use ud_core::checker::ItemAccount;
        let (item, cap) = (item(), capability(0));
        let system = ItemAccount::Root("update-desk".into());
        let user = ItemAccount::User("demo-user".into());
        let unknown_account = ItemAccount::Root(String::new());
        let held = covered_set(DIGEST_A, &[("demo-tool", Some("1.0-1"))]);
        let mut scope = run_scope(&item, &cap);
        scope.covered = Some(&held);
        scope.health_unit = Some("demo.service");
        for action in [
            ud_root_proto::ServiceAction::Status,
            ud_root_proto::ServiceAction::Start,
            ud_root_proto::ServiceAction::Stop,
            ud_root_proto::ServiceAction::Restart,
            ud_root_proto::ServiceAction::RestartCheck,
        ] {
            let request = req(Verb::Service {
                action,
                unit: "demo.service".into(),
            });
            scope.health_account = Some(&system);
            assert!(sign_guarded(&KeyBytes(KEY), &request, &scope, now()).is_ok());
            for account in [Some(&user), Some(&unknown_account), None] {
                scope.health_account = account;
                assert_eq!(
                    sign_guarded(&KeyBytes(KEY), &request, &scope, now()),
                    Err(SignError::ServiceRequiresSystemUnit)
                );
            }
        }
    }
    #[test]
    fn deb_inventory_is_signable_only_for_the_items_packages() {
        let cap = capability(0);
        let check = check_scope(&cap, &[]);
        assert!(
            sign_act(
                &KeyBytes(KEY),
                &req(Verb::DebInventory(pkgs(&["demo-tool"]))),
                &check,
                now()
            )
            .is_ok()
        );
        for packages in [vec![], pkgs(&["demo-other"]), pkgs(&["--all"])] {
            assert!(
                sign_act(
                    &KeyBytes(KEY),
                    &req(Verb::DebInventory(packages)),
                    &check,
                    now()
                )
                .is_err()
            );
        }
    }

    fn system_item() -> ClickItem {
        use ud_core::system::{Pending, Selection, Tracked, Vector};
        let origin = |p: &str| -> ud_root_proto::origin::AptOrigin {
            serde_json::from_value(serde_json::json!({
                "package": p,
                "version": "1.1",
                "index": {
                    "repo_uri": "copy:/srv/demo/repo/",
                    "base_uri": "copy:/srv/demo/repo/dists/stable/",
                    "meta_key": "main/binary-amd64/Packages",
                    "origin": "demo", "label": "demo", "suite": "stable", "codename": "stable",
                    "component": "main", "architecture": "amd64",
                    "sourcesentry": "/etc/apt/sources.list.d/demo.sources:1",
                },
                "packages": { "sha256": "a".repeat(64), "size": 471 },
                "stanza_sha256": "b".repeat(64),
                "signer": {
                    "policy": "source_keyring",
                    "keyring": [{ "path": "/usr/share/keyrings/demo.pgp", "sha256": "c".repeat(64) }],
                },
                "verified": ["9A52AEE7BE6F96EEADFB71466C1326368F1F9D6C"],
                "release": { "date": 1_794_787_200, "sha256": "d".repeat(64) },
            }))
            .unwrap()
        };
        let pending = |p: &str| Pending {
            package: p.into(),
            installed: "1.0".into(),
            candidate: "1.1".into(),
            origin: origin(p),
        };
        let v = Vector {
            pending: vec![pending("sys-app"), pending("sys-base"), pending("sys-lib")],
        };
        let sel = Selection::of(1, &v, &["sys-base".into()]).unwrap();
        let tracked = vec![
            Tracked {
                record_id: "demo".into(),
                packages: vec!["sys-app".into(), "demo-helper".into()],
                unit: Some("demo.service".into()),
                process: Some("/usr/bin/demo".into()),
                http: None,
                compose: None,
                account: None,
            },
            Tracked {
                record_id: "other".into(),
                packages: vec!["other".into()],
                unit: Some("other.service".into()),
                process: None,
                http: None,
                compose: None,
                account: None,
            },
            Tracked {
                record_id: "stack".into(),
                packages: Vec::new(),
                unit: None,
                process: None,
                http: None,
                compose: Some(ud_core::system::TrackedCompose {
                    file: "/srv/stack/compose.yaml".into(),
                    services: vec!["web".into()],
                }),
                account: None,
            },
        ];
        let restart = ud_core::system::restartable_of(&sel, &tracked);
        ClickItem {
            apt_origins: sel.selected.iter().map(|(p, _)| origin(p)).collect(),
            npm_origin: None,
            command_approval: None,
            system: Some(ud_core::click::SystemClick {
                selection: sel,
                restart,
                tracked,
            }),
            ..item()
        }
    }

    #[test]
    fn a_system_run_signs_only_its_frozen_selection() {
        use ud_root_proto::message::{Expected, Vector};
        let (item, cap) = (system_item(), capability(0));
        let held = covered_set(
            DIGEST_A,
            &[("sys-app", Some("1.0")), ("sys-lib", Some("1.0"))],
        );
        let mut run = run_scope(&item, &cap);
        run.covered = Some(&held);
        let exp = |p: &str, v: &str| Expected {
            package: p.into(),
            version: Some(v.into()),
            architecture: None,
        };
        let covered = |p: &str, v: &str| Expected {
            architecture: Some("amd64".into()),
            ..exp(p, v)
        };
        let vector = Vector {
            covered: vec![covered("sys-app", "1.0"), covered("sys-lib", "1.0")],
            excluded: vec![exp("sys-base", "1.0")],
            tracked: vec![exp("demo-helper", "2.0")],
        };
        let eff = |p: &str, i: Option<&str>, c: Option<&str>| Effect {
            package: p.into(),
            installed: i.map(Into::into),
            candidate: c.map(Into::into),
        };
        let selected = vec![
            eff("sys-app", Some("1.0"), Some("1.1")),
            eff("sys-lib", Some("1.0"), Some("1.1")),
        ];
        let up = |packages: &[&str], effects: Vec<Effect>| {
            let mut r = req(Verb::AptUpgradeSystem(pkgs(packages)));
            r.effect_set = Some(effects);
            r.origins = frozen_origins(&run);
            r.vector = Some(vector.clone());
            r
        };
        let sign = |r: &ActRequest| sign_act(&KeyBytes(KEY), r, &run, now());
        assert_eq!(
            sign(&up(&["sys-app", "sys-lib"], selected.clone())).err(),
            None
        );
        assert!(matches!(
            sign(&up(&["sys-app"], selected.clone())),
            Err(SignError::NotWithinItem("apt-upgrade-system", _))
        ));
        for bad in [
            eff("sys-base", Some("1.0"), Some("1.1")),
            eff("sys-lib", Some("1.0"), None),
            eff("sys-lib", Some("1.0"), Some("1.2")),
        ] {
            let mut e: Vec<Effect> = selected
                .iter()
                .filter(|x| x.package != bad.package)
                .cloned()
                .collect();
            e.push(bad.clone());
            e.sort_by(|a, b| a.package.cmp(&b.package));
            assert!(
                matches!(
                    sign(&up(&["sys-app", "sys-lib"], e)),
                    Err(SignError::Invalid(_))
                ),
                "{bad:?}"
            );
        }
        let mut with_new = selected.clone();
        with_new.push(eff("sys-new", None, Some("1.0")));
        assert_eq!(
            sign(&up(&["sys-app", "sys-lib"], with_new)),
            Err(SignError::Uncovered {
                verb: "apt-upgrade-system",
                packages: pkgs(&["sys-new"]),
            })
        );
        let mut unfrozen = up(&["sys-app", "sys-lib"], selected.clone());
        unfrozen.origins = None;
        assert!(matches!(
            sign(&unfrozen),
            Err(SignError::NotWithinItem("apt-upgrade-system", _))
        ));
        let mut no_x = up(&["sys-app", "sys-lib"], selected.clone());
        no_x.vector.as_mut().unwrap().excluded.clear();
        assert!(matches!(
            sign(&no_x),
            Err(SignError::NotWithinItem("apt-upgrade-system", _))
        ));
        let mut no_helper = up(&["sys-app", "sys-lib"], selected.clone());
        no_helper.vector.as_mut().unwrap().tracked.clear();
        assert!(matches!(
            sign(&no_helper),
            Err(SignError::NotWithinItem("apt-upgrade-system", _))
        ));
        let mut extra = up(&["sys-app", "sys-lib"], selected.clone());
        extra
            .vector
            .as_mut()
            .unwrap()
            .tracked
            .push(exp("other", "1.0"));
        assert!(matches!(
            sign(&extra),
            Err(SignError::NotWithinItem("apt-upgrade-system", _))
        ));
        for verb in [
            Verb::AptUpgrade(pkgs(&["sys-app"])),
            Verb::AptInstall(pkgs(&["unrelated"])),
            Verb::AptPlan(pkgs(&["sys-app"])),
        ] {
            let mut r = req(verb.clone());
            if verb.takes_effect_set() {
                r.effect_set = Some(selected.clone());
                r.vector = Some(vector.clone());
            }
            assert_eq!(
                sign(&r),
                Err(SignError::NotWithinItem(
                    verb.name(),
                    "not an operation of the system packages row"
                )),
                "{verb:?}"
            );
        }
        assert!(sign(&req(Verb::ProcRead("/usr/bin/demo".into()))).is_ok());
        assert!(matches!(
            sign(&req(Verb::ProcRead("/usr/bin/other".into()))),
            Err(SignError::NotWithinItem("proc-read", _))
        ));
        let journal = |unit: &str| {
            req(Verb::JournalRead {
                unit: unit.into(),
                since: 1,
            })
        };
        assert!(sign(&journal("other.service")).is_ok());
        assert!(matches!(
            sign(&journal("unknown.service")),
            Err(SignError::NotWithinItem("journal-read", _))
        ));
        assert!(sign(&req(Verb::AptPlanSystem(Vec::new()))).is_ok());
        assert!(sign(&req(Verb::AptPlanSystem(pkgs(&["sys-app"])))).is_ok());
        assert!(matches!(
            sign(&req(Verb::AptPlanSystem(pkgs(&["sys-base"])))),
            Err(SignError::NotWithinItem("apt-plan-system", _))
        ));
        assert!(
            sign(&req(Verb::DebInstalled(pkgs(&[
                "sys-base", "sys-app", "other"
            ]))))
            .is_ok()
        );
        assert!(matches!(
            sign(&req(Verb::DebInstalled(pkgs(&["unrelated"])))),
            Err(SignError::NotWithinItem("deb-installed", _))
        ));
        assert!(sign(&req(Verb::DebInstalled(Vec::new()))).is_ok());
        let compose = |file: &str, services: &[&str]| {
            req(Verb::ComposeStatus {
                file: file.into(),
                services: pkgs(services),
            })
        };
        assert!(sign(&compose("/srv/stack/compose.yaml", &["web"])).is_ok());
        for (file, services) in [
            ("/srv/other/compose.yaml", &["web"][..]),
            ("/srv/stack/compose.yaml", &["db"][..]),
            ("/srv/stack/compose.yaml", &["db", "web"][..]),
        ] {
            assert!(
                matches!(
                    sign(&compose(file, services)),
                    Err(SignError::NotWithinItem("compose-status", _))
                ),
                "{file} {services:?}"
            );
        }
        use ud_root_proto::ServiceAction::{Restart, RestartCheck, Status, Stop};
        let service = |action: ud_root_proto::ServiceAction, unit: &str| {
            let guarded = !matches!(action, Status | RestartCheck);
            let mut r = req(Verb::Service {
                action,
                unit: unit.into(),
            });
            if guarded {
                r.vector = Some(vector.clone());
            }
            r
        };
        assert!(sign(&service(Restart, "demo.service")).is_ok());
        assert!(sign(&service(RestartCheck, "demo.service")).is_ok());
        assert!(sign(&service(Status, "other.service")).is_ok());
        for (action, unit) in [
            (Restart, "other.service"),
            (RestartCheck, "other.service"),
            (Stop, "demo.service"),
            (Status, "unknown.service"),
        ] {
            assert!(
                matches!(
                    sign(&service(action, unit)),
                    Err(SignError::NotWithinItem("service", _))
                ),
                "{action:?} {unit}"
            );
        }
    }

    #[test]
    fn the_system_verbs_stay_out_of_other_runs() {
        let (item, cap) = (item(), capability(0));
        let run = run_scope(&item, &cap);
        let sign = |r: &ActRequest| sign_act(&KeyBytes(KEY), r, &run, now());
        assert!(matches!(
            sign(&req(Verb::AptPlanSystem(Vec::new()))),
            Err(SignError::NotWithinItem("apt-plan-system", _))
        ));
        assert!(matches!(
            sign(&req(Verb::AptPlanSystem(pkgs(&["demo-tool"])))),
            Err(SignError::NotWithinItem("apt-plan-system", _))
        ));
        let mut up = req(Verb::AptUpgradeSystem(pkgs(&["demo-tool"])));
        up.effect_set = Some(upgrade_effects());
        assert!(matches!(
            sign(&up),
            Err(SignError::NotWithinItem("apt-upgrade-system", _))
        ));
        let held = covered_set(DIGEST_A, &[("demo-tool", Some("1.0"))]);
        let mut covered = run_scope(&item, &cap);
        covered.covered = Some(&held);
        let check = check_scope(&cap, &[]);
        for scope in [&run, &covered, &check] {
            for verb in [
                Verb::AptPlanSystem(Vec::new()),
                Verb::DebInstalled(Vec::new()),
            ] {
                assert!(
                    matches!(
                        sign_act(&KeyBytes(KEY), &req(verb.clone()), scope, now()),
                        Err(SignError::NotWithinItem(..))
                    ),
                    "{verb:?}"
                );
            }
        }
    }

    #[test]
    fn the_hosts_own_check_signs_only_the_vectors_reads() {
        let cap = capability(0);
        let mut host = check_scope(&cap, &[]);
        host.context = Context::Host {
            check_id: "check-7",
            host_id: "demo-web",
            enrolment_rev: 1,
        };
        assert_eq!(
            host.ids(),
            ("demo-web", "check-7", ud_core::system::SYSTEM_RECORD)
        );
        for verb in [
            Verb::AptRefresh,
            Verb::HostFacts,
            Verb::AptPlanSystem(Vec::new()),
        ] {
            assert!(
                sign_act(&KeyBytes(KEY), &req(verb.clone()), &host, now()).is_ok(),
                "{verb:?}"
            );
        }
        for verb in [
            Verb::AptPlan(pkgs(&["demo-tool"])),
            Verb::AptPlanSystem(pkgs(&["demo-tool"])),
            Verb::AptUpgradeSystem(pkgs(&["demo-tool"])),
            Verb::AptUpgrade(pkgs(&["demo-tool"])),
            Verb::AptInstall(pkgs(&["demo-tool"])),
            Verb::AptKeep(vec![("demo-tool".into(), "1.0".into())]),
            Verb::DebInventory(pkgs(&["demo-tool"])),
            Verb::DebInstalled(Vec::new()),
            Verb::DebInstalled(pkgs(&["demo-tool"])),
            Verb::ProcRead("/usr/bin/demo".into()),
            Verb::JournalRead {
                unit: "demo.service".into(),
                since: 1,
            },
            Verb::Service {
                action: ud_root_proto::ServiceAction::Status,
                unit: "demo.service".into(),
            },
        ] {
            assert_eq!(
                within_snapshot(&req(verb.clone()), &host),
                Err(SignError::NotWithinItem(
                    verb.name(),
                    "not a read of the host's system packages"
                )),
                "{verb:?}"
            );
        }
    }
}
