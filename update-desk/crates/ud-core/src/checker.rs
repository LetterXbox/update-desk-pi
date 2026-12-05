//! The card checker's evaluation (DESIGN 14.2; PLAN Task 25).
//!
//! The checker does two things. **Acquisition** (in `ud-adapters`) reads
//! the live evidence: one upstream read, one installed read, and the host
//! facts steps 2, 4 and 7 consult. **Evaluation**, here, is a pure function
//! of a [`CheckInput`]: the card as submitted, the host's enrolment
//! revision, who wrote the card, the links the owner or the host's
//! deterministic evidence supplied, and that evidence. It never asks a
//! model and does no I/O, so re-running it on a stored input gives the
//! same [`CheckResult`]; a new acquisition may not, because the world
//! changes.
//!
//! Steps run in order and the first failure ends the run. Each failure
//! has a stable class ([`class`]). A card that passes steps 1 to 6 but not
//! step 7 is accepted as *monitor only*, with step 7's first reason; every
//! step 7 check is listed with its own answer, so the row can say why.
//!
//! A fact that was not acquired is `None`, which is never read as a
//! negative answer: step 7 then says which facts are not available. Facts
//! that need the root wrapper (listening ports of a system unit, every
//! compose fact, the saved `.deb` store) arrive with Task 27; until then
//! the cards that need them are monitor only.
//!
//! Evaluation works on partial evidence: when a step needs evidence that
//! is absent, [`needs`] names it, and acquisition gathers it and asks
//! again. So a reader never runs before step 2 has passed and nothing is
//! fetched for a card that does not parse.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::net::IpAddr;

use serde::{Deserialize, Serialize};

use crate::catalog::{Catalog, Record};
use crate::enrolment::{Destination, HostEnrolment};
use crate::machine::{
    self, InstalledReader, MachineSections, SYSTEMD_SPECIAL_UNITS, Update, UpstreamSource,
    path_within,
};
use crate::templates::{ProbeRegistry, Template};
use crate::version::{self, Scheme};

/// The evaluation's version. Bump it with any change to what a stored
/// input evaluates to.
pub const CHECKER_VERSION: &str = "checker-18";

/// The largest card the checker reads (**designer's call**).
pub const MAX_CARD_BYTES: usize = 64 * 1024;

/// The most units step 7 follows from one item (**designer's call**).
pub const MAX_UNITS: usize = 512;

/// The most symbolic links one path walk follows.
pub const MAX_LINKS: usize = 16;

/// The host's fixed `PATH`, searched for a registry program (DESIGN 14.2
/// step 2). It equals the transports' fixed `PATH`.
pub const FIXED_PATH: [&str; 3] = ["/usr/local/bin", "/usr/bin", "/bin"];

/// Where `dpkg-repack` is looked for (DESIGN 14.13).
pub const REPACK_PATH: [&str; 6] = [
    "/usr/local/sbin",
    "/usr/local/bin",
    "/usr/sbin",
    "/usr/bin",
    "/sbin",
    "/bin",
];

/// The most service units step 7 lists for membership (**designer's
/// call**).
pub const MAX_SERVICES: usize = 1024;

/// The targets a unit of an item may never pull in (DESIGN 14.2 step 7).
pub const REBOOT_TARGETS: [&str; 4] = [
    "reboot.target",
    "poweroff.target",
    "halt.target",
    "kexec.target",
];

/// Stable failure classes. Each step's failures are stable strings, so a
/// stored result, a tool reply and the row all name the same thing.
pub mod class {
    // Step 1.
    pub const FORMAT: &str = "format";
    pub const CARD_TOO_LARGE: &str = "card_too_large";
    pub const NOT_VERSION_2: &str = "not_version_2";
    pub const WRONG_HOST: &str = "wrong_host";
    // Step 2.
    pub const HOST_NOT_ENROLLED: &str = "host_not_enrolled";
    pub const CUSTOM_READER: &str = "custom_reader";
    pub const FILE_ROOT_NOT_ENROLLED: &str = "file_root_not_enrolled";
    pub const BACKUP_PATH_NOT_ENROLLED: &str = "backup_path_not_enrolled";
    pub const BACKUP_PATH_HOME: &str = "backup_path_home";
    pub const REGISTRY_FACTS_UNAVAILABLE: &str = "registry_facts_unavailable";
    pub const REGISTRY_NOT_FOUND: &str = "registry_executable_not_found";
    pub const REGISTRY_NOT_ROOT_OWNED: &str = "registry_executable_not_root_owned";
    // Step 2, an assistant card's reader (owner decision 53).
    pub const READER_NOT_ALLOWED: &str = "installed_reader_not_allowed";
    pub const READER_ROOT_NOT_ENROLLED: &str = "reader_root_not_enrolled";
    pub const READER_PATH_DENIED: &str = "reader_path_denied";
    pub const READER_FILE_NOT_METADATA: &str = "reader_file_not_metadata";
    pub const READER_SCHEME_NOT_ALLOWED: &str = "reader_scheme_not_allowed";
    // Step 3.
    pub const UPSTREAM_UNREADABLE: &str = "upstream_unreadable";
    /// Review P320-C6: apt could not refresh its lists under the host's
    /// maintenance, so the candidate is not a fresh reading.
    pub const REFRESH_FAILED: &str = "refresh_failed";
    pub const UPSTREAM_NO_VERSION: &str = "upstream_no_version";
    // Step 4.
    pub const UPSTREAM_NOT_LINKED: &str = "upstream_not_linked";
    /// The installed reader does not read the `update` identity (owner
    /// decision 53; audit A-M8).
    pub const INSTALLED_NOT_LINKED: &str = "installed_not_linked";
    // Step 5.
    pub const INSTALLED_UNREADABLE: &str = "installed_unreadable";
    pub const INSTALLED_UNPARSED: &str = "installed_unparsed";
    /// The installed reader's classes for an install root in an enrolled
    /// per-user account's home (DESIGN 15.2.4 *Finding the account*):
    /// read through that account's own login and read helper, or refused
    /// with [`super::refused_read_reason`].
    pub const ACCOUNT_HOMES_UNREAD: &str = "account_homes_unread";
    pub const ACCOUNT_AMBIGUOUS: &str = "account_ambiguous";
    pub const ACCOUNT_HOME_OWNER: &str = "account_home_owner";
    pub const ACCOUNT_NO_LOGIN: &str = "account_no_login";
    pub const ACCOUNT_REFUSED: &str = "account_refused";
    pub const ACCOUNT_PI: &str = "account_pi";
    pub const ACCOUNT_READER_UNSTAGED: &str = "account_reader_unstaged";
    pub const ACCOUNT_READER_FAILED: &str = "account_reader_failed";
    pub const ACCOUNT_ROOT_OWNER: &str = "account_root_owner";
    pub const ACCOUNT_MACHINE: &str = "account_machine";
    pub const ACCOUNT_LOGIN_KEY: &str = "account_login_key";
    /// A program reader in system context (DESIGN 15.3's reader boundary).
    pub const PROGRAM_SYSTEM_CONTEXT: &str = "program_system_context";
    /// A `docker_image_digest` reader with no root wrapper's compose read
    /// to take it from: the docker CLI never runs through the control login
    /// (DESIGN 15.3's reader boundary).
    pub const IMAGE_DIGEST_SYSTEM_CONTEXT: &str = "image_digest_system_context";
    /// An owner-trusted custom command reader through the control login:
    /// a command runs only as an item's enrolled account, once approved
    /// (DESIGN 15.2.9's table).
    pub const CUSTOM_SYSTEM_CONTEXT: &str = "custom_system_context";
    /// A stored reading (installed or upstream) without its acquisition
    /// source (reviews P304, P305): the reading is dropped and the check
    /// recorded as refused.
    pub const READING_SOURCE_UNKNOWN: &str = "reading_source_unknown";
    // Step 6.
    pub const SCHEME_UNFIT: &str = "scheme_unfit";
    pub const NOT_COMPARABLE: &str = "not_comparable";
    // Evidence a step needed and acquisition did not supply.
    pub const NOT_ACQUIRED: &str = "evidence_not_acquired";
    // Step 8 (PLAN Task 33 Batch 3; DESIGN 15.2.7): a typed check that
    // fails now rejects the card; one whose read was unavailable, and a
    // command check awaiting the owner's approval, leave it monitor only.
    pub const CHECK_FAILS: &str = "check_fails";
    pub const CHECK_UNAVAILABLE: &str = "check_unavailable";
    pub const NEEDS_APPROVAL: &str = "needs_approval";
    pub const COMMAND_AS_ROOT: &str = "command_as_root";
    // Step 7: monitor only.
    pub const FACTS_UNAVAILABLE: &str = "facts_unavailable";
    pub const IDENTITY_MISSING: &str = "identity_missing";
    pub const ACCOUNT: &str = "account";
    pub const NO_WRAPPER: &str = "no_wrapper";
    pub const NO_USER_MANAGER: &str = "no_user_manager";
    pub const HEALTH_UNIT: &str = "health_unit";
    pub const REBOOT: &str = "reboot_capable";
    pub const SERVICE_NEEDS_HEALTH: &str = "service_needs_health";
    pub const SERVICE_UNRESOLVED: &str = "service_unresolved";
    pub const PORT: &str = "health_port";
    pub const RESTORE: &str = "restore_material";
    pub const CONTAINER_FACTS: &str = "container_facts_unavailable";
    pub const CONTAINER: &str = "container";
}

// ---------------------------------------------------------------------------
// Inputs

/// The first checker version under the provenance rule (review P246): an
/// assistant card's installed value recorded under an earlier one is not
/// shown on any page or to Pi, since it may hold what no exploration
/// operation would have returned.
pub const PROVENANCE_SINCE: u32 = 14;

/// What is shown instead of such a value.
pub const MASKED_INSTALLED: &str = "recorded under an earlier checker; check the card again";

/// Whether an installed value a run with `checker_version`, authored by
/// `authored_by`, recorded may be shown (review P246-C2): an owner's card's
/// always; an assistant card's only from [`PROVENANCE_SINCE`]. A version
/// that does not read as `checker-<n>` is not shown.
pub fn installed_shown(authored_by: &str, checker_version: &str) -> bool {
    authored_by == Author::Owner.as_str()
        || checker_version
            .strip_prefix("checker-")
            .and_then(|n| n.parse::<u32>().ok())
            .is_some_and(|n| n >= PROVENANCE_SINCE)
}

/// `text`, or [`MASKED_INSTALLED`] when what it came from may not be shown
/// ([`installed_shown`]): the one masking every page, tool and prompt
/// applies to a value or a text a check stored (review P248-C2).
pub fn shown_or_masked(shown: bool, text: impl Into<String>) -> String {
    if shown {
        text.into()
    } else {
        MASKED_INSTALLED.to_owned()
    }
}

/// Who wrote the card. Owner cards have no attempt limit and are recorded
/// `authored_by: owner` (DESIGN 14.2 *Results*).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Author {
    Assistant,
    Owner,
}

impl Author {
    /// Who wrote a catalog record's card, as its re-checks and its runs
    /// judge it: the owner when any section is the owner's, else the
    /// assistant.
    pub fn of(record: &Record) -> Author {
        if record
            .provenance
            .values()
            .any(|p| p.source == crate::card::Source::Owner)
        {
            Author::Owner
        } else {
            Author::Assistant
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Author::Assistant => "assistant",
            Author::Owner => "owner",
        }
    }
}

/// Everything evaluation reads. Stored with the result, so the result can
/// be evaluated again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckInput {
    pub checker_version: String,
    /// Each parser that produced evidence, with its version.
    pub parsers: BTreeMap<String, String>,
    /// The record document as submitted.
    pub card: String,
    pub host_id: String,
    /// The host's enrolment revision and its revision content
    /// ([`HostEnrolment::revision_content`]); `None` for a host that has
    /// no enrolment record.
    pub enrolment: Option<EnrolmentRef>,
    pub authored_by: Author,
    /// URLs the host's deterministic evidence (structured extraction) or
    /// the owner supplied (DESIGN 14.2 step 4).
    pub linked: Vec<String>,
    /// The owner's own exploration denylist patterns for the host, beyond
    /// the built-in ones ([`crate::denylist`]): an assistant card's reader
    /// reads no path either matches (owner decision 53). Empty in an input
    /// stored before checker-10.
    #[serde(default)]
    pub denylist: Vec<String>,
    pub evidence: Evidence,
}

/// An enrolment revision as the checker saw it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnrolmentRef {
    pub rev: i64,
    pub content: String,
}

impl CheckInput {
    pub fn new(
        card: &str,
        host_id: &str,
        enrolment: Option<(i64, &HostEnrolment)>,
        authored_by: Author,
        linked: Vec<String>,
    ) -> CheckInput {
        CheckInput {
            checker_version: CHECKER_VERSION.to_owned(),
            parsers: BTreeMap::new(),
            card: card.to_owned(),
            host_id: host_id.to_owned(),
            enrolment: enrolment.map(|(rev, e)| EnrolmentRef {
                rev,
                content: e.revision_content(),
            }),
            authored_by,
            linked,
            denylist: Vec::new(),
            evidence: Evidence::default(),
        }
    }

    /// Records that `parser` (at `version`) produced evidence.
    pub fn parser(&mut self, parser: &str, version: &str) {
        self.parsers.insert(parser.to_owned(), version.to_owned());
    }
}

/// The evidence; `None` is "not acquired".
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    /// The registry executable's path facts (step 2, `registry_version`).
    #[serde(default)]
    pub executable: Option<ExecutableFacts>,
    #[serde(default)]
    pub upstream: Option<UpstreamRead>,
    #[serde(default)]
    pub installed: Option<InstalledRead>,
    #[serde(default)]
    pub host: Option<HostFacts>,
}

/// What a no-follow `stat` saw at one path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathKind {
    File,
    Dir,
    Symlink,
    /// A FIFO, socket or device.
    Other,
    Missing,
    Unreadable,
}

/// One path's facts, read through the read contract (3.7.0) without
/// following a link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathFact {
    pub path: String,
    pub kind: PathKind,
    #[serde(default)]
    pub uid: Option<u32>,
    /// The permission bits (`st_mode & 0o7777`).
    #[serde(default)]
    pub mode: Option<u32>,
    /// A link's text.
    #[serde(default)]
    pub target: Option<String>,
}

impl PathFact {
    /// Owned by root and not writable by group or others (a link's own
    /// mode means nothing; only root can own one in a root-owned,
    /// non-writable directory).
    pub fn root_owned(&self) -> bool {
        self.uid == Some(0)
            && match self.kind {
                PathKind::Symlink => true,
                PathKind::File | PathKind::Dir => self.mode.is_some_and(|m| m & 0o022 == 0),
                _ => false,
            }
    }
}

/// The registry executable (DESIGN 14.2 step 2): the fixed `PATH` searched
/// and the facts of every path the search and its links touched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutableFacts {
    pub search_path: Vec<String>,
    pub paths: Vec<PathFact>,
    /// Why the facts could not be read, if they could not.
    #[serde(default)]
    pub error: Option<String>,
}

/// One upstream body, by its hash; the body itself is not kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BodyHash {
    pub url: String,
    pub sha256: String,
    pub bytes: u64,
}

/// The upstream read (step 3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpstreamRead {
    pub adapter: String,
    pub target: String,
    pub bodies: Vec<BodyHash>,
    pub outcome: UpstreamOutcome,
    /// Where the reader that performed this read acquired it (review
    /// P305-C1): the desk's own fetch for a registry or web source, the
    /// host's login for `apt_candidate` (`apt-cache policy` on the host),
    /// with the policy revision fixed before the read. Part of the reading,
    /// as [`InstalledRead::source`] is; not an input to the verdict.
    pub source: crate::evidence::ReadingSource,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case", deny_unknown_fields)]
pub enum UpstreamOutcome {
    /// The greatest release in the card's channel (`version`) and the
    /// greatest within its pin, as the scheme orders them.
    Fetched {
        version: Option<String>,
        eligible: Option<String>,
        releases: u64,
        unparsed: u64,
    },
    Failed {
        class: String,
    },
}

impl UpstreamOutcome {
    /// The outcome of an upstream read that listed `releases`, as the
    /// card's scheme, channel and pin select them
    /// ([`version::eligible`]). The checker's acquisition records exactly
    /// this, so a test that builds the outcome here sees what a run
    /// stores (review P199-C1).
    pub fn fetched(up: &machine::MachineUpstream, releases: &[version::Release]) -> Self {
        let e = version::eligible(up.scheme, &up.channel, up.pin.as_ref(), releases);
        UpstreamOutcome::Fetched {
            version: e.latest_upstream,
            eligible: e.latest_eligible,
            releases: releases.len() as u64,
            unparsed: e.unparsed as u64,
        }
    }
}

/// The installed read (step 5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstalledRead {
    pub target: String,
    /// The program run, for a reader that runs one.
    #[serde(default)]
    pub program: Option<String>,
    /// The reader's output, redacted, then capped.
    pub output: String,
    pub outcome: InstalledOutcome,
    /// Where the reader that performed this read acquired it, with the
    /// policy revision fixed before the read started (review P304): part
    /// of the reading itself, so the two cannot disagree. Not an input to
    /// the verdict. Required: a stored reading without it does not parse
    /// as one (the store then drops it and records the check as refused,
    /// `class::READING_SOURCE_UNKNOWN`).
    pub source: crate::evidence::ReadingSource,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case", deny_unknown_fields)]
pub enum InstalledOutcome {
    Version { version: String },
    NotInstalled,
    Failed { class: String },
}

/// The host facts of step 7 (and step 4's compose image). Each `None` was
/// not acquired; `acquired` says acquisition ran.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostFacts {
    pub acquired: bool,
    /// The account the facts were read as (`id -un`).
    #[serde(default)]
    pub transport_account: Option<String>,
    /// Each enrolled account's uid (`getent passwd`).
    #[serde(default)]
    pub accounts: Option<Vec<AccountFact>>,
    /// Each enrolled account other than the transport account, and whom
    /// its own login reads the host as (`id -un` through it, PLAN Task 27).
    #[serde(default)]
    pub logins: Option<Vec<LoginFact>>,
    /// The identity paths: the npm package directory and prefix, the venv,
    /// install root or keg.
    #[serde(default)]
    pub paths: Option<Vec<PathFact>>,
    /// `dpkg-query -W` of the update's apt packages.
    #[serde(default)]
    pub packages: Option<Vec<PackageFact>>,
    /// The unit files each apt package ships or extends (`dpkg-query -L`).
    #[serde(default)]
    pub package_units: Option<Vec<PackageUnits>>,
    /// The instances the system manager has loaded of the templates among
    /// them, by any of their names; `None` when not listed, or where there
    /// is no template.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template_instances: Option<Vec<String>>,
    /// `systemctl show` in the system manager: a system item's health
    /// unit, every unit the packages ship, every system service of the item,
    /// and their dependencies, followed transitively.
    #[serde(default)]
    pub units: Option<UnitFacts>,
    /// A user-level item's health unit, in the user manager of the item's
    /// account, read as that account: the transport account, or another
    /// enrolled account through its own login (`UnitFacts::account`).
    #[serde(default)]
    pub user_units: Option<UnitFacts>,
    /// `dpkg-query -S` of unit fragment paths.
    #[serde(default)]
    pub unit_owners: Option<Vec<PathOwner>>,
    /// Files `dpkg --verify systemd` reports changed or missing.
    #[serde(default)]
    pub systemd_modified: Option<Vec<String>>,
    /// Listening sockets and their processes' control groups.
    #[serde(default)]
    pub listeners: Option<ListenerFacts>,
    /// Restore material for each apt package (DESIGN 14.13).
    #[serde(default)]
    pub apt_restore: Option<Vec<AptRestoreFact>>,
    /// Every service unit of the system manager and of the user managers of
    /// the transport account and every enrolled account (loaded, running or
    /// not, template instances included, and enabled ones), for which
    /// services belong to the item (review P133-C2, C3).
    #[serde(default)]
    pub services: Option<Vec<ServiceFacts>>,
    /// The desk's saved `.deb` copies (`apt-keep`, Task 27).
    #[serde(default)]
    pub saved_debs: Option<Vec<SavedDeb>>,
    /// The compose facts (`compose-status`, Task 27).
    #[serde(default)]
    pub compose: Option<ComposeFacts>,
    /// The wrapper's plan of an apt item's packages, with their
    /// candidates' origins (PLAN Task 33 Batch 1; DESIGN 15.2.2). Read by
    /// the owner's check and Re-check only, not by a scheduled one until
    /// the host-operation lock exists (Batch 2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apt_plan: Option<AptPlanFact>,
    /// Review P320-C6: the wrapper's `apt-refresh` under the host's apt
    /// maintenance, before the plan: `Ok`, or why it failed. `None`: no
    /// refresh was run (a read-only check).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apt_refresh: Option<Result<(), String>>,
    /// PLAN Task 33 Batch 3: step 8's reads of the card's typed checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<CheckFacts>,
    /// An account npm item's installation record (DESIGN 15.2.2), read
    /// through the account's own login: its origin, or why it is
    /// unresolved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub npm_origin: Option<Result<crate::npm_origin::NpmOrigin, String>>,
    /// An account npm item's account under DESIGN 15.2.4's identity rule
    /// ([`crate::identity::refusal`]), judged at the check from the uid its
    /// own login reports and the host's accounts as the control login reads
    /// them: `Err` says why it is refused. The run judges it again before
    /// it starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_identity: Option<Result<(), String>>,
}

/// What the wrapper's `apt-plan` of an apt item's packages answered (PLAN
/// Task 33 Batch 1): its effect set and each package's candidate origin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AptPlanFact {
    pub effect_set: Vec<ud_root_proto::Effect>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub origins: Vec<ud_root_proto::origin::AptOrigin>,
}

/// The service units of one manager: `system`, or `user:<account>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceFacts {
    pub scope: String,
    /// The manager answered. Another account's user manager answers only
    /// to that account, so it is inspected through the account's own
    /// enrolled login (PLAN Task 27), and only when that login reads the
    /// host as the account ([`HostFacts::logins`]).
    pub inspected: bool,
    pub units: Vec<ServiceUnit>,
    /// False when [`MAX_SERVICES`] was reached, or a launch's path facts
    /// were too many to read.
    pub complete: bool,
}

/// One service unit as stored: its name, its state, and the evidence
/// acquisition derived for the card from its launch inputs. The inputs
/// themselves (unit-file text, environment values, scripts) are never
/// stored or returned (review P135-C7); see [`LaunchInputs`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceUnit {
    pub name: String,
    pub active_state: String,
    pub unit_file_state: String,
    /// `User=`, for a system unit run as an account.
    #[serde(default)]
    pub user: Option<String>,
    /// Whether the unit belongs to the card's installation; `None` when
    /// acquisition derived nothing (an apt item, whose services are its
    /// packages' units).
    #[serde(default)]
    pub evidence: Option<UnitEvidence>,
}

/// A unit's membership in the card's installation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnitClass {
    Member,
    Unrelated,
    Unresolved,
}

/// The fixed reasons for a unit's membership (review P135): no reason
/// carries a value read from the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnitReason {
    /// An Exec program, path argument or interpreter script resolves into
    /// the installation.
    ExecPath,
    /// `WorkingDirectory=` lies in the installation.
    WorkingDirectory,
    /// A unit file, environment file or executed script names the
    /// installation.
    Mention,
    /// A path named in an executed script resolves into the installation.
    ScriptPath,
    /// A root, image or bind-mount source lies in or contains the
    /// installation.
    MountSource,
    /// Nothing ties the unit to the installation.
    NoEvidence,
    /// A unit file systemd reports could not be read.
    UnitFileUnreadable,
    /// An Exec program, interpreter script or working directory could not
    /// be resolved.
    LaunchPathUnreadable,
}

impl UnitReason {
    pub fn class(self) -> UnitClass {
        match self {
            UnitReason::ExecPath
            | UnitReason::WorkingDirectory
            | UnitReason::Mention
            | UnitReason::ScriptPath
            | UnitReason::MountSource => UnitClass::Member,
            UnitReason::NoEvidence => UnitClass::Unrelated,
            UnitReason::UnitFileUnreadable | UnitReason::LaunchPathUnreadable => {
                UnitClass::Unresolved
            }
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            UnitReason::ExecPath => "exec_path",
            UnitReason::WorkingDirectory => "working_directory",
            UnitReason::Mention => "mention",
            UnitReason::ScriptPath => "script_path",
            UnitReason::MountSource => "mount_source",
            UnitReason::NoEvidence => "no_evidence",
            UnitReason::UnitFileUnreadable => "unit_file_unreadable",
            UnitReason::LaunchPathUnreadable => "launch_path_unreadable",
        }
    }
}

/// The durable evidence for one unit: its class, a fixed reason, and for
/// a member the path inside the installation that ties it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnitEvidence {
    pub class: UnitClass,
    pub reason: UnitReason,
    #[serde(default)]
    pub path: Option<String>,
}

impl UnitEvidence {
    pub fn new(reason: UnitReason, path: Option<String>) -> UnitEvidence {
        UnitEvidence {
            class: reason.class(),
            reason,
            path,
        }
    }
}

// The launch inputs below are deliberately neither `Serialize` nor
// `Deserialize`: acquisition derives [`UnitEvidence`] from them and drops
// them, so no stored input or tool answer can carry them (review P135-C7).

/// One Exec command as systemd reports it: the program it resolved, and
/// the argv.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExecCommand {
    pub path: String,
    pub argv: Vec<String>,
}

/// One `EnvironmentFile=`: its path (perhaps a glob), and whether a
/// missing one is ignored (`-`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnvFileRef {
    pub path: String,
    pub optional: bool,
}

/// What a launch input is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputKind {
    Fragment,
    DropIn,
    Environment,
    Script,
}

/// How reading a launch input ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadState {
    Read,
    Missing,
    Unreadable,
    TooLarge,
    NotText,
}

/// One launch input as read, at the path systemd or the launch named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputFile {
    pub path: String,
    pub kind: InputKind,
    pub state: ReadState,
    pub text: Option<String>,
}

/// One service's launch inputs, as acquisition reads them: what
/// `systemctl show` reports, and the files read through the read contract.
/// Never stored (review P135-C7).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaunchInputs {
    /// Every Exec directive's commands ([`EXEC_DIRECTIVES`]).
    pub exec: Vec<ExecCommand>,
    pub working_directory: Option<String>,
    /// `Environment=` entries, `KEY=VALUE`.
    pub environment: Vec<String>,
    pub fragment_path: Option<String>,
    /// `DropInPaths=`, in the order systemd applies them.
    pub drop_in_paths: Vec<String>,
    pub environment_files: Vec<EnvFileRef>,
    /// The source paths of [`MOUNT_DIRECTIVES`], as systemd reports them.
    pub mount_sources: Vec<String>,
    pub files: Vec<InputFile>,
    /// The entries of each directory an `EnvironmentFile=` glob names,
    /// by the directory as written; `None`: it could not be listed.
    pub listings: Vec<(String, Option<Vec<String>>)>,
}

impl ServiceUnit {
    /// Running, or set to start.
    pub fn runs(&self) -> bool {
        matches!(
            self.active_state.as_str(),
            "active" | "activating" | "reloading" | "deactivating"
        ) || matches!(
            self.unit_file_state.as_str(),
            "enabled" | "enabled-runtime" | "linked" | "linked-runtime" | "indirect" | "alias"
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountFact {
    pub name: String,
    pub uid: u32,
}

/// An enrolled account's own login (PLAN Task 27) and whom `id -un`
/// through it named, as a fixed status: what the login printed is never
/// kept (review P142-C3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginFact {
    pub account: String,
    pub state: LoginState,
}

/// What an account's own login answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoginState {
    /// `id -un` named exactly the account.
    ReadsAsAccount,
    /// It answered with something else.
    Mismatch,
    /// It did not answer (or failed).
    Unavailable,
    /// The host card has no login for the account.
    NoLogin,
}

/// One package's state per `dpkg-query`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageFact {
    pub name: String,
    /// `install ok installed` and nothing else counts as installed.
    pub installed: bool,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub architecture: Option<String>,
    /// The status as dpkg wrote it, for the reason.
    pub status: String,
}

/// The unit files a package ships or extends, by unit name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageUnits {
    pub package: String,
    /// System unit names it defines (a unit file).
    pub defines: Vec<String>,
    /// System unit names it extends (a drop-in).
    pub extends: Vec<String>,
    /// Every unit file and drop-in path, as dpkg lists them.
    pub files: Vec<String>,
}

/// `systemctl show` of every unit step 7 followed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnitFacts {
    /// `system` or `user`: the manager the health unit was read from.
    pub scope: String,
    /// For a user manager read through another account's own login, that
    /// account (PLAN Task 27); `None` for the system manager and the
    /// transport account's own.
    #[serde(default)]
    pub account: Option<String>,
    pub units: Vec<UnitFact>,
    /// False when [`MAX_UNITS`] was reached before the closure ended, or
    /// when a dependency name the acquisition refuses (a leading `-` other
    /// than systemd's root units, or a name outside the unit-name grammar)
    /// was left unqueried. Step 7 then refuses the facts.
    pub complete: bool,
}

/// What a stored unit-file path becomes when it lies outside systemd's
/// standard unit directories (review P136-C1): such a path is never
/// stored, never looked up in the package database, and never exempt.
pub const OUTSIDE_UNIT_DIRS: &str = "outside_unit_dirs";

/// systemd's standard unit directories of the system manager.
pub const SYSTEM_UNIT_DIRS: [&str; 9] = [
    "/etc/systemd/system",
    "/run/systemd/system",
    "/run/systemd/transient",
    "/run/systemd/generator",
    "/run/systemd/generator.early",
    "/run/systemd/generator.late",
    "/usr/local/lib/systemd/system",
    "/usr/lib/systemd/system",
    "/lib/systemd/system",
];

/// Whether `path` is a unit file or drop-in in one of systemd's standard
/// unit directories: the system manager's, or for a user manager
/// (`user`: the account's home and uid) the user ones, the account's
/// `~/.config/systemd/user` included. A path with a `.` or `..`
/// component is not.
pub fn standard_unit_path(path: &str, user: Option<(&str, u32)>) -> bool {
    if !path.starts_with('/') || path.split('/').any(|c| c == "." || c == "..") {
        return false;
    }
    let dirs: Vec<String> = match user {
        None => SYSTEM_UNIT_DIRS.iter().map(|d| (*d).to_owned()).collect(),
        Some((home, uid)) => {
            let home = home.trim_end_matches('/');
            let mut v: Vec<String> = [
                "/etc/systemd/user",
                "/etc/xdg/systemd/user",
                "/run/systemd/user",
                "/usr/local/share/systemd/user",
                "/usr/share/systemd/user",
                "/usr/local/lib/systemd/user",
                "/usr/lib/systemd/user",
                "/lib/systemd/user",
            ]
            .iter()
            .map(|d| (*d).to_owned())
            .collect();
            for d in [
                "user",
                "transient",
                "generator",
                "generator.early",
                "generator.late",
            ] {
                v.push(format!("/run/user/{uid}/systemd/{d}"));
            }
            if home.starts_with('/') && home.len() > 1 {
                v.push(format!("{home}/.config/systemd/user"));
                v.push(format!("{home}/.local/share/systemd/user"));
            }
            v
        }
    };
    dirs.iter().any(|d| {
        path.strip_prefix(d.as_str())
            .is_some_and(|r| r.starts_with('/') && r.len() > 1)
    })
}

/// A unit-file path as stored: itself in a standard unit directory,
/// [`OUTSIDE_UNIT_DIRS`] otherwise.
pub fn stored_unit_path(path: &str, user: Option<(&str, u32)>) -> String {
    if standard_unit_path(path, user) {
        path.to_owned()
    } else {
        OUTSIDE_UNIT_DIRS.to_owned()
    }
}

/// One unit, as `systemctl show` reports it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnitFact {
    /// The name it was asked by.
    pub name: String,
    /// `Names=`: its own name and every alias.
    pub names: Vec<String>,
    pub load_state: String,
    pub active_state: String,
    /// `SubState=` (PLAN Task 33 Batch 3): step 8's service check reads
    /// the health unit's. `None` when not read (evidence from before).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub_state: Option<String>,
    /// The unit file, in a standard unit directory, or
    /// [`OUTSIDE_UNIT_DIRS`] (review P136-C1).
    #[serde(default)]
    pub fragment_path: Option<String>,
    /// Each drop-in, likewise.
    #[serde(default)]
    pub drop_in_paths: Vec<String>,
    pub success_action: String,
    pub failure_action: String,
    pub start_limit_action: String,
    pub job_timeout_action: String,
    #[serde(default)]
    pub requires: Vec<String>,
    #[serde(default)]
    pub wants: Vec<String>,
    #[serde(default)]
    pub binds_to: Vec<String>,
    #[serde(default)]
    pub on_failure: Vec<String>,
    #[serde(default)]
    pub on_success: Vec<String>,
}

impl UnitFact {
    /// The four actions, by property name, that are not `none`.
    pub fn actions(&self) -> Vec<(&'static str, &str)> {
        [
            ("SuccessAction", self.success_action.as_str()),
            ("FailureAction", self.failure_action.as_str()),
            ("StartLimitAction", self.start_limit_action.as_str()),
            ("JobTimeoutAction", self.job_timeout_action.as_str()),
        ]
        .into_iter()
        .filter(|(_, v)| !matches!(*v, "" | "none"))
        .collect()
    }

    /// Every unit it pulls in through the dependencies step 7 follows.
    pub fn dependencies(&self) -> impl Iterator<Item = &String> {
        self.requires
            .iter()
            .chain(&self.wants)
            .chain(&self.binds_to)
            .chain(&self.on_failure)
            .chain(&self.on_success)
    }

    fn all_names(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.name.as_str()).chain(self.names.iter().map(String::as_str))
    }

    /// One of systemd's own shutdown and special-boot units, under any of
    /// its names (DESIGN 14.13).
    pub fn special(&self) -> bool {
        self.all_names().any(special_unit)
    }
}

/// Whether `name` is one of systemd's shutdown and special-boot units.
pub fn special_unit(name: &str) -> bool {
    SYSTEMD_SPECIAL_UNITS.contains(&name)
}

/// The packages `dpkg-query -S` names for a path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathOwner {
    pub path: String,
    pub packages: Vec<String>,
}

/// Listening sockets, the processes holding them, and each process's
/// control group (DESIGN 14.2 step 7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListenerFacts {
    /// `account` (read as the item's account) or `wrapper` (the wrapper's
    /// `service status`, Task 27).
    pub source: String,
    /// For `account`: the account read as, when it is not the transport
    /// account but another enrolled account through its own login (PLAN
    /// Task 27).
    #[serde(default)]
    pub account: Option<String>,
    pub listeners: Vec<Listener>,
    pub cgroups: Vec<PidCgroup>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Listener {
    /// `tcp` or `udp`.
    pub protocol: String,
    pub address: String,
    pub port: u16,
    pub pids: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PidCgroup {
    pub pid: u32,
    pub cgroup: String,
}

/// Where an apt package's installed version could be kept from (DESIGN
/// 14.13). The saved copy is [`HostFacts::saved_debs`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AptRestoreFact {
    pub package: String,
    pub version: String,
    /// The installed version's `.deb` is in `/var/cache/apt/archives`.
    pub in_cache: bool,
    /// A configured repository offers it (`apt-cache policy`).
    pub in_repository: bool,
    /// What `dpkg --verify` reports missing; `None` when it was not run.
    #[serde(default)]
    pub missing_files: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedDeb {
    pub package: String,
    pub version: String,
    pub sha256: String,
}

/// What `compose-status` reports for the card's services (DESIGN 14.4,
/// 14.13): the effective configuration and every container, stopped ones
/// included. Acquired by Task 27.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComposeFacts {
    /// The compose file and every directory above it are root-owned and
    /// not writable by group or others.
    pub file_root_owned: bool,
    /// The host's Compose supports `up --pull never`.
    pub pull_never: bool,
    pub services: Vec<ComposeService>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComposeService {
    pub name: String,
    /// The image reference in the effective configuration.
    #[serde(default)]
    pub image: Option<String>,
    /// The service has `build:`.
    pub build: bool,
    /// `deploy.replicas` in the effective configuration.
    #[serde(default)]
    pub deploy_replicas: Option<u32>,
    /// `scale` in the effective configuration.
    #[serde(default)]
    pub scale: Option<u32>,
    pub containers: Vec<ContainerFact>,
}

impl ComposeService {
    /// The expected container count: `deploy.replicas`, else `scale`,
    /// else 1 (DESIGN 14.13).
    pub fn expected_replicas(&self) -> u32 {
        self.deploy_replicas.or(self.scale).unwrap_or(1)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContainerFact {
    pub id: String,
    pub state: String,
    pub image_id: String,
    pub bindings: Vec<Binding>,
}

/// A published port: host address, host port and protocol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub host_ip: String,
    pub host_port: u16,
    /// `tcp` or `udp`.
    pub protocol: String,
}

// ---------------------------------------------------------------------------
// Results

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case", deny_unknown_fields)]
pub enum StepOutcome {
    Pass,
    Fail { class: String, reason: String },
    MonitorOnly { class: String, reason: String },
    NotRun,
}

/// One step 7 check, for the row's list of checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubCheck {
    pub name: String,
    pub ok: bool,
    #[serde(default)]
    pub class: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepResult {
    pub step: u8,
    pub name: String,
    pub outcome: StepOutcome,
    /// Step 7's checks, each with its own answer.
    #[serde(default)]
    pub checks: Vec<SubCheck>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "snake_case", deny_unknown_fields)]
pub enum Verdict {
    /// Steps 1 to 7 passed: the desk can perform and undo the update.
    Accepted,
    /// Steps 1 to 6 passed; step 7 did not.
    MonitorOnly { class: String, reason: String },
    Failed {
        step: u8,
        class: String,
        reason: String,
    },
}

impl Verdict {
    pub fn state(&self) -> &'static str {
        match self {
            Verdict::Accepted => "accepted",
            Verdict::MonitorOnly { .. } => "monitor_only",
            Verdict::Failed { .. } => "failed",
        }
    }

    /// Whether the card is accepted, updatable or not.
    pub fn passed(&self) -> bool {
        !matches!(self, Verdict::Failed { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckResult {
    pub checker_version: String,
    pub verdict: Verdict,
    pub steps: Vec<StepResult>,
}

/// Step 7's sub-check names (DESIGN 14.2 step 7), as the stored result
/// and the row's list of checks name them. [`step7_checks`] says which a
/// result lists, and step 7 lists exactly those, in that order.
pub mod sub_check {
    pub const IDENTITY: &str = "update identity exists on the host";
    pub const ACCOUNT: &str = "item account";
    pub const READS_AS: &str = "the desk reads the host as the item's account";
    pub const WRAPPER: &str = "root actions covered by the wrapper";
    pub const USER_MANAGER: &str = "account commands under the user manager";
    pub const COMPOSE: &str = "compose services";
    pub const HEALTH_UNIT: &str = "health unit belongs to the item";
    pub const SERVICE_HEALTH: &str = "a service of the item has a health unit";
    pub const REBOOT: &str = "no service of the item can reboot the host";
    pub const PORT: &str = "health port belongs to the unit";
    pub const RESTORE: &str = super::RESTORE_CHECK;
}

/// The step 7 sub-check that says whether the update could be undone
/// (DESIGN 14.3 *Selectable rows*).
pub const RESTORE_CHECK: &str = "restore material can be prepared";

/// The sub-checks step 7 lists, in order, for a `container` card or any
/// other kind. When the item's account cannot be established
/// (`account_ok` false), the three checks that need it are not listed.
pub fn step7_checks(container: bool, account_ok: bool) -> Vec<&'static str> {
    use sub_check::*;
    let mut v = vec![IDENTITY, ACCOUNT];
    if account_ok {
        v.extend([READS_AS, WRAPPER, USER_MANAGER]);
    }
    if container {
        v.push(COMPOSE);
    } else {
        v.extend([HEALTH_UNIT, SERVICE_HEALTH, REBOOT, PORT]);
    }
    v.push(RESTORE);
    v
}

/// The step names, in order.
pub const STEPS: [&str; 8] = [
    "format",
    "allowed readers",
    "upstream is real",
    "upstream is this software's",
    "installed version is real",
    "versions are comparable",
    "update method fits the host",
    "the card's checks pass now",
];

/// Step 8's sub-check names (PLAN Task 33 Batch 3), one per typed check the
/// card has, in this order.
pub mod check8 {
    pub const SERVICE: &str = "service";
    pub const PROCESS: &str = "process";
    pub const HTTP: &str = "http";
    pub const COMPOSE: &str = "compose";
    pub const COMMAND: &str = "command";
}

/// What one typed check's read found (PLAN Task 33 Batch 3; DESIGN
/// 15.2.7): the one classifier step 8, the run's verification, the daily
/// health run and the pre-backup sample share. *Unavailable* is a read
/// that found nothing (a transport failure, a wrapper refusal), never a
/// failure of the check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "outcome", deny_unknown_fields)]
pub enum CheckRead {
    Pass,
    Fail { reason: String },
    Unavailable { reason: String },
}

/// Step 8's reads, acquired once on the installed version: through the
/// wrapper, a system unit's `service` check (its sealed `service status`),
/// the `process` check (`proc-read`) and a container item's *compose*
/// check (`compose-status`); by the desk, the `http` fetch. A `service` check the wrapper
/// does not read (a user-level unit, which the wrapper never addresses, or
/// a host without the wrapper) is judged on step 7's unit facts
/// (**designer's call**).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckFacts {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<CheckRead>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<CheckRead>,
    /// The `http` check: the desk's own fetch of the card's URL at the
    /// host's address (14.5 step 4), once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http: Option<CheckRead>,
    /// A container item's *compose* check, on the wrapper's one
    /// `compose-status` read (14.13).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compose: Option<CheckRead>,
    /// The card's `command` check, run once under the owner's live
    /// approval of exactly its argv (DESIGN 15.2.3, 15.2.7); `None` when it
    /// did not run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<CommandFact>,
}

/// One run of an approved `command` check: the argv the approval covered,
/// the approval, and what the run found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandFact {
    pub argv: Vec<String>,
    pub approval_id: i64,
    pub read: CheckRead,
}

/// How long one `command` check may run (DESIGN 15.2.7, **designer's
/// call**), on the desk and on the host alike.
pub const COMMAND_SECS: u64 = 10;

/// The `command` check's one classifier (DESIGN 15.2.7): it exits 0 within
/// [`COMMAND_SECS`]. Its output is never the reason, since it is the
/// command's, not the desk's: only how it ended.
pub fn command_read(exit: Result<Option<i32>, &str>) -> CheckRead {
    match exit {
        Ok(Some(0)) => CheckRead::Pass,
        Ok(Some(code)) => CheckRead::Fail {
            reason: format!("the command check exited with status {code}"),
        },
        Ok(None) => CheckRead::Fail {
            reason: format!(
                "the command check did not exit within {COMMAND_SECS} seconds, or was killed"
            ),
        },
        Err(why) => CheckRead::Unavailable {
            reason: format!("the command check could not be run: {why}"),
        },
    }
}

/// The `service` check's one classifier (DESIGN 15.2.7): the unit is
/// active and running. Step 8, the run's verification and the daily
/// health run judge a unit's states with it.
pub fn service_read(unit: &str, active: &str, sub: &str) -> CheckRead {
    if active == "active" && sub == "running" {
        CheckRead::Pass
    } else {
        CheckRead::Fail {
            reason: format!("the unit {unit} is {active} ({sub}), not active and running"),
        }
    }
}

/// The `process` check's one classifier (DESIGN 15.2.7): a process of the
/// host's own root runs the executable `path`, or one under it.
pub fn process_read(path: &str, pids: &[u32]) -> CheckRead {
    if pids.is_empty() {
        CheckRead::Fail {
            reason: if path.ends_with('/') {
                format!("no process of the host runs an executable under {path}")
            } else {
                format!("no process of the host runs {path}")
            },
        }
    } else {
        CheckRead::Pass
    }
}

/// The `proc-read` path of `m`'s `process` check (PLAN Task 33 Batch 3):
/// the executable, or the install root with a final `/`.
pub fn process_path(m: &MachineSections) -> Option<String> {
    match m.health.process.as_ref()? {
        crate::machine::ProcessCheck::Exe(e) => Some(e.clone()),
        crate::machine::ProcessCheck::InstallRoot => install_root(m).map(|r| format!("{r}/")),
    }
}

/// Evidence a step needs and acquisition has not supplied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    Executable,
    Upstream,
    Installed,
    HostFacts,
}

impl Need {
    pub fn as_str(self) -> &'static str {
        match self {
            Need::Executable => "registry executable facts",
            Need::Upstream => "upstream read",
            Need::Installed => "installed read",
            Need::HostFacts => "host facts",
        }
    }
}

enum Stop {
    Fail(&'static str, String),
    Need(Need),
}

fn fail<T>(class: &'static str, reason: impl Into<String>) -> Result<T, Stop> {
    Err(Stop::Fail(class, reason.into()))
}

// ---------------------------------------------------------------------------
// The parsed card and its context

/// The card as step 1 parsed it, with the host's enrolment.
pub struct Parsed {
    pub record: Record,
    pub machine: MachineSections,
    pub enrolment: Option<(i64, HostEnrolment)>,
}

/// Step 1: the card parses as one version-2 record of this host.
pub fn parse_card(input: &CheckInput, reg: &ProbeRegistry) -> Result<Parsed, (String, String)> {
    let f = |c: &str, r: String| (c.to_owned(), r);
    if input.card.len() > MAX_CARD_BYTES {
        return Err(f(
            class::CARD_TOO_LARGE,
            format!("the card is larger than {MAX_CARD_BYTES} bytes"),
        ));
    }
    let record =
        Catalog::parse_record(&input.card, reg).map_err(|e| f(class::FORMAT, e.to_string()))?;
    let Some(machine) = record.machine.clone() else {
        return Err(f(
            class::NOT_VERSION_2,
            "the checker accepts version-2 cards (card_version = 2); a version-1 card keeps \
             the owner's acceptance"
                .into(),
        ));
    };
    if record.host != input.host_id {
        return Err(f(
            class::WRONG_HOST,
            format!(
                "the card is for host {:?}, not {:?}",
                record.host, input.host_id
            ),
        ));
    }
    let enrolment = match &input.enrolment {
        None => None,
        Some(r) => Some((
            r.rev,
            HostEnrolment::from_revision_content(
                &r.content,
                0,
                chrono::DateTime::<chrono::Utc>::UNIX_EPOCH,
            )
            .map_err(|e| f(class::FORMAT, format!("stored enrolment: {e}")))?,
        )),
    };
    Ok(Parsed {
        record,
        machine,
        enrolment,
    })
}

// ---------------------------------------------------------------------------
// Evaluation

/// Evaluates the input. Evidence a step needed and did not get fails that
/// step with [`class::NOT_ACQUIRED`].
pub fn evaluate(input: &CheckInput, reg: &ProbeRegistry) -> CheckResult {
    run(input, reg).0
}

/// The first evidence evaluation needs and lacks, if any.
pub fn needs(input: &CheckInput, reg: &ProbeRegistry) -> Option<Need> {
    run(input, reg).1
}

fn run(input: &CheckInput, reg: &ProbeRegistry) -> (CheckResult, Option<Need>) {
    let mut steps: Vec<StepResult> = Vec::new();
    let mut need = None;
    let mut verdict = None;
    let parsed = match parse_card(input, reg) {
        Ok(p) => {
            steps.push(step(1, StepOutcome::Pass));
            Some(p)
        }
        Err((c, r)) => {
            steps.push(step(
                1,
                StepOutcome::Fail {
                    class: c.clone(),
                    reason: r.clone(),
                },
            ));
            verdict = Some(Verdict::Failed {
                step: 1,
                class: c,
                reason: r,
            });
            None
        }
    };
    if let Some(p) = &parsed {
        let ctx = Ctx { input, p };
        let checks: [(u8, StepFn); 5] =
            [(2, step2), (3, step3), (4, step4), (5, step5), (6, step6)];
        for (n, f) in checks {
            match f(&ctx) {
                Ok(()) => steps.push(step(n, StepOutcome::Pass)),
                Err(stop) => {
                    let (c, r) = match stop {
                        Stop::Fail(c, r) => (c.to_owned(), r),
                        Stop::Need(nd) => {
                            need = Some(nd);
                            (
                                class::NOT_ACQUIRED.to_owned(),
                                format!("the {} was not acquired", nd.as_str()),
                            )
                        }
                    };
                    steps.push(step(
                        n,
                        StepOutcome::Fail {
                            class: c.clone(),
                            reason: r.clone(),
                        },
                    ));
                    verdict = Some(Verdict::Failed {
                        step: n,
                        class: c,
                        reason: r,
                    });
                    break;
                }
            }
        }
        if verdict.is_none() {
            match step7(&ctx) {
                Err(nd) => {
                    need = Some(nd);
                    let r = format!("the {} was not acquired", nd.as_str());
                    steps.push(step(
                        7,
                        StepOutcome::Fail {
                            class: class::NOT_ACQUIRED.into(),
                            reason: r.clone(),
                        },
                    ));
                    verdict = Some(Verdict::Failed {
                        step: 7,
                        class: class::NOT_ACQUIRED.into(),
                        reason: r,
                    });
                }
                Ok(checks) => {
                    let first = checks.iter().find(|c| !c.ok).map(|c| {
                        (
                            c.class.clone().unwrap_or_default(),
                            c.reason.clone().unwrap_or_default(),
                        )
                    });
                    let (outcome, v) = match first {
                        None => (StepOutcome::Pass, Verdict::Accepted),
                        Some((class, reason)) => (
                            StepOutcome::MonitorOnly {
                                class: class.clone(),
                                reason: reason.clone(),
                            },
                            Verdict::MonitorOnly { class, reason },
                        ),
                    };
                    let mut s = step(7, outcome);
                    s.checks = checks;
                    steps.push(s);
                    verdict = Some(v);
                }
            }
        }
    }
    // Step 8 (PLAN Task 33 Batch 3; DESIGN 15.2.7), only after step 7
    // passed: each typed check once, on the installed version.
    if let (Some(p), Some(Verdict::Accepted) | None) = (&parsed, &verdict) {
        let ctx = Ctx { input, p };
        let (outcome, v, checks) = step8(&ctx);
        let mut s = step(8, outcome);
        s.checks = checks;
        steps.push(s);
        verdict = Some(v);
    }
    for n in (steps.len() + 1)..=STEPS.len() {
        steps.push(step(n as u8, StepOutcome::NotRun));
    }
    (
        CheckResult {
            checker_version: CHECKER_VERSION.to_owned(),
            verdict: verdict.unwrap_or(Verdict::Accepted),
            steps,
        },
        need,
    )
}

/// Step 8: each typed check of the card, read once (`checks` facts). A
/// failing check rejects the card with its reason; an unavailable read, or
/// a command check (never run before the owner approves it, and never for
/// an item that runs as root), leaves it monitor only.
fn step8(c: &Ctx) -> (StepOutcome, Verdict, Vec<SubCheck>) {
    let m = c.m();
    let facts = c
        .ev()
        .host
        .as_ref()
        .and_then(|h| h.checks.clone())
        .unwrap_or_default();
    let mut subs = Vec::new();
    let mut judge = |name: &str, read: Option<CheckRead>| {
        let (ok, class, reason) = match read {
            Some(CheckRead::Pass) => (true, None, None),
            Some(CheckRead::Fail { reason }) => (false, Some(class::CHECK_FAILS), Some(reason)),
            Some(CheckRead::Unavailable { reason }) => {
                (false, Some(class::CHECK_UNAVAILABLE), Some(reason))
            }
            None => (
                false,
                Some(class::CHECK_UNAVAILABLE),
                Some(format!("the {name} check was not read")),
            ),
        };
        subs.push(SubCheck {
            name: name.to_owned(),
            ok,
            class: class.map(str::to_owned),
            reason,
        });
    };
    if let Some(name) = &m.health.unit {
        judge(
            check8::SERVICE,
            facts.service.clone().or_else(|| service_fact(c, name)),
        );
    }
    if m.health.process.is_some() {
        judge(check8::PROCESS, facts.process);
    }
    if m.health.http.is_some() {
        judge(check8::HTTP, facts.http);
    }
    if matches!(m.update, Update::Container { .. }) {
        judge(check8::COMPOSE, facts.compose);
    }
    let ran = m.health.command.as_ref().and_then(|cmd| {
        facts
            .command
            .as_ref()
            .filter(|f| f.argv == cmd.argv)
            .map(|f| f.read.clone())
    });
    if m.health.command.is_some() {
        let root = c
            .ev()
            .host
            .as_ref()
            .and_then(|h| c.enrolment().map(|e| item_account(m, h, e)))
            .is_none_or(|a| !matches!(a, Ok(ItemAccount::User(_))));
        if let (false, Some(read)) = (root, ran) {
            judge(check8::COMMAND, Some(read));
        } else {
            subs.push(SubCheck {
                name: check8::COMMAND.into(),
                ok: false,
                class: Some(
                    if root {
                        class::COMMAND_AS_ROOT
                    } else {
                        class::NEEDS_APPROVAL
                    }
                    .into(),
                ),
                reason: Some(if root {
                    "a command check runs as the item's enrolled account, never root, and this item \
                     has none: it never runs"
                        .into()
                } else {
                    "Needs your approval: the command check runs only after you approve it on the \
                     card, and it has not run"
                        .into()
                }),
            });
        }
    }
    let fail = subs
        .iter()
        .find(|s| s.class.as_deref() == Some(class::CHECK_FAILS))
        .or_else(|| {
            subs.iter()
                .find(|s| s.class.as_deref() == Some(class::COMMAND_AS_ROOT))
        });
    if let Some(f) = fail {
        let (class, reason) = (
            f.class.clone().unwrap_or_default(),
            f.reason.clone().unwrap_or_default(),
        );
        return (
            StepOutcome::Fail {
                class: class.clone(),
                reason: reason.clone(),
            },
            Verdict::Failed {
                step: 8,
                class,
                reason,
            },
            subs,
        );
    }
    match subs.iter().find(|s| !s.ok) {
        None => (StepOutcome::Pass, Verdict::Accepted, subs),
        Some(f) => {
            let (class, reason) = (
                f.class.clone().unwrap_or_default(),
                f.reason.clone().unwrap_or_default(),
            );
            (
                StepOutcome::MonitorOnly {
                    class: class.clone(),
                    reason: reason.clone(),
                },
                Verdict::MonitorOnly { class, reason },
                subs,
            )
        }
    }
}

/// The `service` check's read on step 7's unit facts: the health unit's
/// states in the manager step 7 read it from (the system manager for a
/// system item, the account's own for a user-level one).
fn service_fact(c: &Ctx, name: &str) -> Option<CheckRead> {
    let h = c.ev().host.as_ref()?;
    let account = item_account(c.m(), h, c.enrolment()?).ok()?;
    let units = match &account {
        ItemAccount::Root(_) => h.units.as_ref()?,
        ItemAccount::User(n) => h.user_units.as_ref().filter(|u| {
            if h.transport_account.as_deref() == Some(n.as_str()) {
                u.account.is_none()
            } else {
                u.account.as_deref() == Some(n.as_str()) && reads_as(h, n)
            }
        })?,
    };
    let u = unit_fact(units, name)?;
    Some(match &u.sub_state {
        Some(sub) => service_read(name, &u.active_state, sub),
        None => CheckRead::Unavailable {
            reason: format!("the sub-state of {name} was not read"),
        },
    })
}

fn step(n: u8, outcome: StepOutcome) -> StepResult {
    StepResult {
        step: n,
        name: STEPS[usize::from(n - 1)].to_owned(),
        outcome,
        checks: Vec::new(),
    }
}

type StepFn = fn(&Ctx<'_>) -> Result<(), Stop>;

struct Ctx<'a> {
    input: &'a CheckInput,
    p: &'a Parsed,
}

impl Ctx<'_> {
    fn m(&self) -> &MachineSections {
        &self.p.machine
    }

    fn ev(&self) -> &Evidence {
        &self.input.evidence
    }

    fn enrolment(&self) -> Option<&HostEnrolment> {
        self.p.enrolment.as_ref().map(|(_, e)| e)
    }
}

// --- step 2 ----------------------------------------------------------------

fn step2(c: &Ctx) -> Result<(), Stop> {
    let Some(e) = c.enrolment() else {
        return fail(
            class::HOST_NOT_ENROLLED,
            "the host has no enrolment record yet: enrol it (its accounts, exploration roots \
             and capabilities) before cards are checked",
        );
    };
    match &c.m().installed {
        InstalledReader::Template(Template::Custom(_)) => {
            return fail(
                class::CUSTOM_READER,
                "a custom command needs the owner's trust and is never accepted automatically",
            );
        }
        InstalledReader::Template(Template::RegistryVersion { path: Some(_), .. }) => {
            return fail(class::FORMAT, "a card cannot supply the program's path");
        }
        InstalledReader::FileVersion { root, .. } => {
            if !e.exploration_roots.contains(root) {
                return fail(
                    class::FILE_ROOT_NOT_ENROLLED,
                    format!(
                        "installed.root {root:?} is not one of the host's enrolled exploration \
                         roots"
                    ),
                );
            }
        }
        // Nothing of the venv is read before it is known to lie under an
        // enrolled root (review P133-C1).
        InstalledReader::PipMetadata { venv, .. } => {
            if !e.exploration_roots.iter().any(|r| path_within(venv, r)) {
                return fail(
                    class::FILE_ROOT_NOT_ENROLLED,
                    format!("installed.venv {venv:?} is not under an enrolled exploration root"),
                );
            }
        }
        InstalledReader::Template(_) => {}
    }
    if c.input.authored_by == Author::Assistant {
        assistant_reader(c, e)?;
    }
    if let Some(spec) = program_spec(c.m()) {
        let Some(facts) = &c.ev().executable else {
            return Err(Stop::Need(Need::Executable));
        };
        program_check(&spec, facts)?;
    }
    if let Err(e) = c.m().check_enrolled_roots(&e.exploration_roots) {
        return fail(class::BACKUP_PATH_NOT_ENROLLED, e.0);
    }
    // Every account's home, enrolled or not (PLAN Task 27). Homes the
    // record does not know refuse every backup path.
    match &e.account_homes {
        Some(homes) => {
            if let Err(e) = c.m().check_account_homes(homes) {
                return fail(class::BACKUP_PATH_HOME, e.0);
            }
        }
        None if !c.m().backup.paths.is_empty() => {
            return fail(
                class::BACKUP_PATH_HOME,
                "backup.paths: the host's account home directories are not known, so no \
                 backup path can be checked against them; re-check the host",
            );
        }
        None => {}
    }
    Ok(())
}

/// The roots a reader reads beneath and the paths it opens, as the card
/// names them (owner decision 53). The names a reader adds itself
/// (Homebrew's `Cellar/<formula>` and receipts, a venv's `*.dist-info`,
/// a release's directory) are not listed: they are fixed by the reader,
/// and a formula's name is not a file's (**designer's call**: a formula
/// such as `git-credential-manager` stays readable).
pub fn reader_paths(r: &InstalledReader) -> (Vec<String>, Vec<String>) {
    match r {
        InstalledReader::FileVersion { root, path, .. } => {
            (vec![root.clone()], vec![format!("{root}/{path}")])
        }
        InstalledReader::PipMetadata { venv, .. } => (vec![venv.clone()], vec![venv.clone()]),
        InstalledReader::Template(
            Template::BrewFormulaVersion { prefix, .. } | Template::BrewCaskVersion { prefix, .. },
        ) => (vec![prefix.clone()], vec![prefix.clone()]),
        InstalledReader::Template(Template::RuntimeStateVersion {
            state_root,
            state_file,
            versions_root,
            bin,
        }) => (
            vec![state_root.clone(), versions_root.clone()],
            vec![
                format!("{state_root}/{state_file}"),
                format!("{versions_root}/{bin}"),
            ],
        ),
        InstalledReader::Template(Template::ReleaseLinkVersion {
            prefix,
            manifest,
            launcher,
            ..
        }) => (
            vec![prefix.clone()],
            vec![
                format!("{prefix}/{manifest}"),
                format!("{prefix}/{launcher}"),
            ],
        ),
        InstalledReader::Template(_) => (Vec::new(), Vec::new()),
    }
}

/// Owner decision 53 (audit A-H2, A-H3, A-M9), for an assistant card: its
/// reader fetches nothing over the network, reads only beneath the host's
/// enrolled exploration roots and outside the exploration denylist, and a
/// `file_version` reads only a file whose output is a version field by
/// construction ([`metadata_reader`]). Nothing is read before this passes.
/// A refusal names the rule and the card's own path, never a byte read.
/// Owner cards keep the owner's trust (**designer's call**).
fn assistant_reader(c: &Ctx, e: &HostEnrolment) -> Result<(), Stop> {
    let installed = &c.m().installed;
    let name = installed.name();
    if matches!(
        installed,
        InstalledReader::Template(Template::HttpJsonVersion { .. })
    ) {
        return fail(
            class::READER_NOT_ALLOWED,
            "an assistant card cannot read the installed version with http_json_version: it asks \
             the item's own service, usually at a local address, and an assistant card's reader \
             fetches nothing; read a file or the package manager's record instead, or ask the \
             owner to add the card",
        );
    }
    let (roots, paths) = reader_paths(installed);
    // Review P244-C1: a file reader's value under `opaque` could be any
    // token of the file.
    if !roots.is_empty() && c.m().upstream.scheme == Scheme::Opaque {
        return fail(
            class::READER_SCHEME_NOT_ALLOWED,
            format!(
                "{name} reads a file, and an assistant card's file reader cannot use the opaque scheme"
            ),
        );
    }
    for r in &roots {
        if !e.exploration_roots.iter().any(|x| path_within(r, x)) {
            return fail(
                class::READER_ROOT_NOT_ENROLLED,
                format!(
                    "{name} reads beneath {r:?}, which is not under an enrolled exploration root"
                ),
            );
        }
    }
    let Ok(deny) = crate::denylist::Denylist::new(&c.input.denylist) else {
        return fail(
            class::READER_PATH_DENIED,
            "the host's own denylist patterns are not valid, so no reader path can be checked",
        );
    };
    for p in &paths {
        if deny.denies(std::path::Path::new(p)) {
            return fail(
                class::READER_PATH_DENIED,
                format!(
                    "{name} would read {p:?}, which the exploration denylist excludes (keys, \
                     credentials, histories, .env files and the like, or the owner's patterns)"
                ),
            );
        }
    }
    if let InstalledReader::FileVersion { path, parser, .. } = installed {
        metadata_reader(path, parser)?;
    }
    Ok(())
}

/// An assistant card's `file_version` reads a file whose output is a
/// version field by construction: `package.json` or `plugin.json` at the
/// pointer `/version`, or a `VERSION` file's first line (**designer's
/// call**). Exploration reads its other metadata files without consent
/// because it returns fixed fields only; a `first_line` or a
/// `version_regex` over them (a changelog, `SKILL.md`, `pyproject.toml`,
/// `Cargo.toml`, `METADATA`) could capture any token, and under a loose
/// scheme (`opaque`, `debian`) that token would be accepted and shown as
/// the installed version. A venv's `METADATA` is read with `pip_metadata`.
fn metadata_reader(path: &str, parser: &machine::FileParser) -> Result<(), Stop> {
    use crate::denylist::MetadataFile as M;
    use machine::FileParser as P;
    let kind = crate::denylist::metadata_file(std::path::Path::new(path));
    let ok = match (kind, parser) {
        (Some(M::PackageJson | M::PluginJson), P::JsonPointer { pointer }) => pointer == "/version",
        (Some(M::Version), P::FirstLine) => true,
        _ => false,
    };
    if ok {
        Ok(())
    } else {
        fail(
            class::READER_FILE_NOT_METADATA,
            format!(
                "file_version reads only package.json or plugin.json with json_pointer \
                 \"/version\", or a VERSION file with first_line, not {path:?} with this parser; \
                 read a venv with pip_metadata, and any other file needs the owner"
            ),
        )
    }
}

/// Where a path walk ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Walk {
    /// Every component had a fact. `end` is the last fact (its kind says
    /// whether the path exists); `visited` holds every fact the walk
    /// read, `/` and each link included.
    Done {
        visited: Vec<PathFact>,
        end: PathFact,
    },
    /// This path has no fact yet.
    NeedFact(String),
    /// A link loop, a file used as a directory, or an unreadable entry.
    Broken(String),
}

/// Resolves `path` as the kernel would, from the facts alone: `/`, each
/// component, each link's target. Acquisition calls it to learn which
/// path to read next; evaluation calls it on the stored facts.
pub fn walk(path: &str, facts: &[PathFact]) -> Walk {
    let fact = |p: &str| facts.iter().find(|f| f.path == p).cloned();
    let Some(root) = fact("/") else {
        return Walk::NeedFact("/".into());
    };
    let mut visited = vec![root.clone()];
    let mut end = root.clone();
    let mut cur: Vec<String> = Vec::new();
    let mut queue: VecDeque<String> = path
        .split('/')
        .filter(|c| !c.is_empty())
        .map(str::to_owned)
        .collect();
    let mut links = 0;
    while let Some(comp) = queue.pop_front() {
        match comp.as_str() {
            "." => continue,
            ".." => {
                // The walk is back at the parent, whose fact it read on
                // the way down.
                cur.pop();
                let parent = format!("/{}", cur.join("/"));
                end = fact(&parent).unwrap_or_else(|| root.clone());
                continue;
            }
            _ => {}
        }
        let next = format!(
            "/{}",
            cur.iter()
                .chain([&comp])
                .cloned()
                .collect::<Vec<_>>()
                .join("/")
        );
        let Some(f) = fact(&next) else {
            return Walk::NeedFact(next);
        };
        visited.push(f.clone());
        match f.kind {
            PathKind::Dir => {
                cur.push(comp);
                end = f;
            }
            PathKind::Symlink => {
                links += 1;
                if links > MAX_LINKS {
                    return Walk::Broken(format!("{next} has too many links"));
                }
                let Some(t) = &f.target else {
                    return Walk::Broken(format!("{next} is a link without a target"));
                };
                if t.starts_with('/') {
                    // An absolute target starts again at `/`; one of `/`
                    // alone ends there.
                    cur.clear();
                    end = root.clone();
                }
                for part in t.split('/').filter(|c| !c.is_empty()).rev() {
                    queue.push_front(part.to_owned());
                }
            }
            PathKind::File | PathKind::Other => {
                if !queue.is_empty() {
                    return Walk::Broken(format!("{next} is not a directory"));
                }
                end = f;
            }
            PathKind::Missing => {
                return Walk::Done { visited, end: f };
            }
            PathKind::Unreadable => return Walk::Broken(format!("{next} could not be read")),
        }
    }
    Walk::Done { visited, end }
}

/// What a search for a fixed program found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProgramSearch {
    /// The program's path as the search finds it (not its link target).
    Found(String),
    NotFound,
    NeedFact(String),
    /// A path the search went through, or the program, is not owned by an
    /// allowed owner or is writable by group or others.
    Unsafe(String),
    Broken(String),
}

/// Searches `search` in order for `program`, from path facts. Every
/// directory searched before it is found, the program and every link to
/// it must be owned by an owner `owner_ok` accepts and not be writable by
/// group or others (a link's own mode means nothing).
pub fn find_program(
    search: &[String],
    program: &str,
    facts: &[PathFact],
    owner_ok: &dyn Fn(u32) -> bool,
) -> ProgramSearch {
    let safe = |f: &PathFact| {
        f.uid.is_some_and(owner_ok)
            && match f.kind {
                PathKind::Symlink => true,
                PathKind::File | PathKind::Dir => f.mode.is_some_and(|m| m & 0o022 == 0),
                _ => false,
            }
    };
    for dir in search {
        let candidate = format!("{}/{program}", dir.trim_end_matches('/'));
        let (visited, end) = match walk(&candidate, facts) {
            Walk::NeedFact(p) => return ProgramSearch::NeedFact(p),
            Walk::Broken(why) => return ProgramSearch::Broken(why),
            Walk::Done { visited, end } => (visited, end),
        };
        let found = end.kind == PathKind::File && end.mode.is_some_and(|m| m & 0o111 != 0);
        let checked: &[PathFact] = if found {
            &visited
        } else {
            &visited[..visited.len().saturating_sub(1)]
        };
        if let Some(bad) = checked.iter().find(|f| !safe(f)) {
            return ProgramSearch::Unsafe(bad.path.clone());
        }
        if found {
            return ProgramSearch::Found(candidate);
        }
    }
    ProgramSearch::NotFound
}

/// The program a card's installed reader runs: a registry program on the
/// fixed `PATH`, owned by root. No other reader runs a program from the
/// host (review P133-C1).
pub struct ProgramSpec {
    pub search: Vec<String>,
    pub program: String,
}

pub fn program_spec(m: &MachineSections) -> Option<ProgramSpec> {
    match &m.installed {
        InstalledReader::Template(Template::RegistryVersion { program, .. }) => Some(ProgramSpec {
            search: FIXED_PATH.iter().map(|d| (*d).to_owned()).collect(),
            program: program.clone(),
        }),
        _ => None,
    }
}

/// The program the installed reader must run, from facts that passed
/// step 2.
pub fn bound_program(m: &MachineSections, facts: &ExecutableFacts) -> Option<String> {
    let spec = program_spec(m)?;
    match find_program(&spec.search, &spec.program, &facts.paths, &|u| u == 0) {
        ProgramSearch::Found(p) => Some(p),
        _ => None,
    }
}

fn program_check(spec: &ProgramSpec, facts: &ExecutableFacts) -> Result<(), Stop> {
    let program = &spec.program;
    if let Some(e) = &facts.error {
        return fail(
            class::REGISTRY_FACTS_UNAVAILABLE,
            format!("the reader's path facts could not be read: {e}"),
        );
    }
    if facts.search_path != spec.search {
        return fail(
            class::REGISTRY_FACTS_UNAVAILABLE,
            "the path facts are for another search path",
        );
    }
    match find_program(&spec.search, program, &facts.paths, &|u| u == 0) {
        ProgramSearch::Found(_) => Ok(()),
        ProgramSearch::NeedFact(p) => fail(
            class::REGISTRY_FACTS_UNAVAILABLE,
            format!("no fact for {p}"),
        ),
        ProgramSearch::Broken(why) => fail(class::REGISTRY_NOT_ROOT_OWNED, why),
        ProgramSearch::Unsafe(p) => fail(
            class::REGISTRY_NOT_ROOT_OWNED,
            format!(
                "{p} is not owned by root or is writable by group or others, so an account \
                 could plant {program}"
            ),
        ),
        ProgramSearch::NotFound => fail(
            class::REGISTRY_NOT_FOUND,
            format!("{program} is not on the host's fixed PATH"),
        ),
    }
}

// --- step 3 ----------------------------------------------------------------

fn step3(c: &Ctx) -> Result<(), Stop> {
    let Some(up) = &c.ev().upstream else {
        return Err(Stop::Need(Need::Upstream));
    };
    // Review P320-C6: a refresh that failed under maintenance leaves the
    // apt candidate a cached reading, never shown as a fresh check.
    if let Some(Err(why)) = c.ev().host.as_ref().and_then(|h| h.apt_refresh.as_ref()) {
        return fail(
            class::REFRESH_FAILED,
            format!("refresh failed: apt could not refresh its lists ({why})"),
        );
    }
    let scheme = c.m().upstream.scheme;
    match &up.outcome {
        UpstreamOutcome::Failed { class: why } => fail(
            class::UPSTREAM_UNREADABLE,
            format!("the upstream {} could not be read ({why})", up.adapter),
        ),
        UpstreamOutcome::Fetched { version: None, .. } => fail(
            class::UPSTREAM_NO_VERSION,
            format!(
                "the upstream {} gave no version in the card's channel that parses under {}",
                up.adapter,
                scheme_name(scheme)
            ),
        ),
        UpstreamOutcome::Fetched {
            version: Some(v), ..
        } => match version::validate(scheme, v) {
            Ok(()) => Ok(()),
            Err(_) => fail(
                class::UPSTREAM_NO_VERSION,
                format!("{v:?} does not parse under {}", scheme_name(scheme)),
            ),
        },
    }
}

fn scheme_name(s: Scheme) -> String {
    match serde_json::to_value(s) {
        Ok(serde_json::Value::String(v)) => v,
        _ => format!("{s:?}"),
    }
}

// --- step 4 ----------------------------------------------------------------

/// PEP 503 normalisation.
fn pep503(n: &str) -> String {
    let mut out = String::new();
    let mut sep = false;
    for ch in n.chars() {
        if matches!(ch, '-' | '_' | '.') {
            sep = true;
        } else {
            if sep && !out.is_empty() {
                out.push('-');
            }
            sep = false;
            out.push(ch.to_ascii_lowercase());
        }
    }
    out
}

/// An image reference's repository in canonical form: registry, path, no
/// tag or digest (`nginx` is `docker.io/library/nginx`).
pub fn image_repository(reference: &str) -> String {
    let no_digest = reference.split('@').next().unwrap_or(reference);
    let last_slash = no_digest.rfind('/').map_or(0, |i| i + 1);
    let no_tag = match no_digest[last_slash..].find(':') {
        Some(i) => &no_digest[..last_slash + i],
        None => no_digest,
    };
    let (first, rest) = match no_tag.split_once('/') {
        Some((f, r)) if f.contains('.') || f.contains(':') || f == "localhost" => (f, Some(r)),
        _ => ("docker.io", Some(no_tag)),
    };
    let first = if first == "index.docker.io" || first == "registry-1.docker.io" {
        "docker.io"
    } else {
        first
    };
    let path = rest.unwrap_or_default();
    let path = if first == "docker.io" && !path.contains('/') {
        format!("library/{path}")
    } else {
        path.to_owned()
    };
    format!("{}/{}", first.to_ascii_lowercase(), path)
}

fn url_key(u: &str) -> Option<String> {
    let mut p = url::Url::parse(u).ok()?;
    p.set_fragment(None);
    Some(p.to_string())
}

fn linked(c: &Ctx, url: &str) -> bool {
    if c.input.authored_by == Author::Owner {
        // The owner wrote or edited the card: the link is the owner's.
        return true;
    }
    let Some(k) = url_key(url) else {
        return false;
    };
    c.input
        .linked
        .iter()
        .any(|l| url_key(l).is_some_and(|lk| lk == k))
}

fn step4(c: &Ctx) -> Result<(), Stop> {
    upstream_linked(c)?;
    installed_linked(c)
}

/// The installed reader reads the `update` identity (owner decision 53;
/// audit A-M8), so the check, the click and the verification after an
/// update all read the item the card updates. npm and pip are tied by
/// [`upstream_linked`]. For every card: an apt item reads its
/// `apt_candidate` package with `dpkg_version`, a Homebrew item its
/// formula or cask (**designer's call**: an owner card with another
/// reader compared another package's version, so nothing it legitimately
/// says is lost). For an assistant card: a container item reads the image
/// its upstream names; a `script` or `self_update` item reads beneath its
/// install root with a file reader (review P244-C4: never a registry
/// program, whose binding rested on forgeable path facts). Owner cards of those kinds keep the
/// owner's choice of reader (an owner may read a service's own endpoint).
fn installed_linked(c: &Ctx) -> Result<(), Stop> {
    let m = c.m();
    let not_linked = |why: String| {
        fail(
            class::INSTALLED_NOT_LINKED,
            format!("the installed reader does not read the update's item: {why}"),
        )
    };
    let assistant = c.input.authored_by == Author::Assistant;
    match &m.update {
        Update::Apt { .. } => {
            let UpstreamSource::AptCandidate { package } = &m.upstream.source else {
                return Ok(());
            };
            match &m.installed {
                InstalledReader::Template(Template::DpkgVersion { package: p }) if p == package => {
                    Ok(())
                }
                _ => not_linked(format!(
                    "an apt item reads its apt_candidate package with dpkg_version {{ package = \
                     {package:?} }}"
                )),
            }
        }
        Update::Brew { formula } => match &m.installed {
            InstalledReader::Template(
                Template::BrewFormulaVersion { formula: f, .. }
                | Template::BrewCaskVersion { cask: f, .. },
            ) if f == formula => Ok(()),
            _ => not_linked(format!(
                "a Homebrew item reads {formula:?} with brew_formula_version or brew_cask_version"
            )),
        },
        Update::Container { .. } if assistant => {
            let UpstreamSource::ContainerRegistry { image, .. } = &m.upstream.source else {
                return Ok(());
            };
            match &m.installed {
                InstalledReader::Template(Template::DockerImageDigest { image: r })
                    if image_repository(r) == image_repository(image) =>
                {
                    Ok(())
                }
                _ => not_linked(format!(
                    "a container item reads {image:?} with docker_image_digest"
                )),
            }
        }
        Update::Script { install_root } | Update::SelfUpdate { install_root } if assistant => {
            let within = |p: &str| path_within(p, install_root);
            let bound = match &m.installed {
                InstalledReader::FileVersion { root, path, .. } => {
                    within(&format!("{root}/{path}"))
                }
                InstalledReader::PipMetadata { venv, .. } => within(venv),
                InstalledReader::Template(Template::RuntimeStateVersion {
                    versions_root, ..
                }) => within(versions_root),
                InstalledReader::Template(Template::ReleaseLinkVersion { prefix, .. }) => {
                    within(prefix)
                }
                // Review P244-C4: not a registry program. Its path facts
                // come from the control account, which can forge a link
                // into the install root, and the program run is the one
                // on the PATH whatever the facts said.
                _ => false,
            };
            if bound {
                Ok(())
            } else {
                not_linked(format!(
                    "a {} item reads beneath its install root {install_root:?}: with \
                     file_version, pip_metadata, runtime_state_version (its versions_root) or \
                     release_link_version",
                    m.update.kind().as_str()
                ))
            }
        }
        _ => Ok(()),
    }
}

fn upstream_linked(c: &Ctx) -> Result<(), Stop> {
    let m = c.m();
    let not_linked = |why: String| {
        fail(
            class::UPSTREAM_NOT_LINKED,
            format!("upstream not linked to the installed software: {why}"),
        )
    };
    match (&m.upstream.source, &m.update) {
        (UpstreamSource::NpmRegistry { package }, Update::Npm { package: p, prefix }) => {
            if package != p {
                return not_linked(format!(
                    "the npm package {package:?} is not the update's {p:?}"
                ));
            }
            let reads = match &m.installed {
                // `npm ls --global` reads the account's default prefix, not
                // necessarily this one (review P132-C1).
                InstalledReader::Template(Template::NpmGlobalVersion { .. }) => {
                    return not_linked(format!(
                        "npm_global_version reads the account's default npm prefix, not \
                         {prefix}; read {prefix}/lib/node_modules/{p}/package.json with \
                         file_version"
                    ));
                }
                InstalledReader::FileVersion { root, path, .. } => {
                    format!("{root}/{path}")
                        == format!("{prefix}/lib/node_modules/{p}/package.json")
                }
                _ => false,
            };
            if !reads {
                return not_linked(format!("the installed reader does not read {p:?}"));
            }
            Ok(())
        }
        (UpstreamSource::Pypi { package }, Update::Pip { package: p, venv }) => {
            if pep503(package) != pep503(p) {
                return not_linked(format!(
                    "the PyPI package {package:?} is not the update's {p:?}"
                ));
            }
            let reads = match &m.installed {
                // `pip_version` runs the account's default python3; nothing
                // is run from the venv either (review P133-C1).
                InstalledReader::Template(Template::PipVersion { .. }) => {
                    return not_linked(format!(
                        "pip_version runs the account's default python3, not {venv}; read the \
                         venv with pip_metadata"
                    ));
                }
                InstalledReader::PipMetadata {
                    venv: rv,
                    package: rp,
                } => rv == venv && pep503(rp) == pep503(p),
                InstalledReader::FileVersion { root, path, .. } => {
                    let full = format!("{root}/{path}");
                    path_within(&full, venv)
                        && full.split('/').any(|comp| {
                            comp.strip_suffix(".dist-info")
                                .and_then(|d| d.rsplit_once('-'))
                                .is_some_and(|(name, _)| pep503(name) == pep503(p))
                        })
                }
                _ => false,
            };
            if !reads {
                return not_linked(format!("the installed reader does not read {p:?}"));
            }
            Ok(())
        }
        (UpstreamSource::AptCandidate { package }, Update::Apt { packages }) => {
            if packages.contains(package) {
                Ok(())
            } else {
                not_linked(format!(
                    "apt_candidate names {package:?}, which is not one of the update's packages"
                ))
            }
        }
        (UpstreamSource::ContainerRegistry { image, .. }, Update::Container { services, .. }) => {
            container_image_linked(c, image, services)
        }
        (UpstreamSource::GithubReleases { owner, repo, .. }, _)
            if !matches!(m.update, Update::Container { .. } | Update::Apt { .. }) =>
        {
            let url = format!("https://github.com/{owner}/{repo}");
            if linked(c, &url) {
                Ok(())
            } else {
                not_linked(format!(
                    "{url} is not in the host's deterministic evidence and the owner did not add it"
                ))
            }
        }
        (UpstreamSource::HttpJsonVersion { url, .. }, _)
            if !matches!(m.update, Update::Container { .. } | Update::Apt { .. }) =>
        {
            if linked(c, url) {
                Ok(())
            } else {
                not_linked(format!(
                    "{url} is not in the host's deterministic evidence and the owner did not add it"
                ))
            }
        }
        (s, u) => not_linked(format!(
            "a {} upstream does not describe a {} update",
            s.name(),
            u.kind().as_str()
        )),
    }
}

/// `container_registry` names the image the card's services use in their
/// effective configuration (DESIGN 14.2 step 4). Until the compose facts
/// exist (Task 27), the installed reader must read that image instead;
/// step 7 keeps such a card monitor only (**designer's call**).
fn container_image_linked(c: &Ctx, image: &str, services: &[String]) -> Result<(), Stop> {
    let want = image_repository(image);
    let compose = c.ev().host.as_ref().and_then(|h| h.compose.as_ref());
    if let Some(cf) = compose {
        for s in services {
            let Some(svc) = cf.services.iter().find(|x| &x.name == s) else {
                return fail(
                    class::UPSTREAM_NOT_LINKED,
                    format!(
                        "upstream not linked to the installed software: service {s:?} is not in \
                         the effective compose configuration"
                    ),
                );
            };
            match &svc.image {
                Some(i) if image_repository(i) == want => {}
                // The image the host's configuration names is not said
                // (owner decision 53: no value read is repeated).
                Some(_) => {
                    return fail(
                        class::UPSTREAM_NOT_LINKED,
                        format!(
                            "upstream not linked to the installed software: service {s:?} uses \
                             another image than {image:?}"
                        ),
                    );
                }
                None => {
                    return fail(
                        class::UPSTREAM_NOT_LINKED,
                        format!(
                            "upstream not linked to the installed software: service {s:?} has no \
                             image in its effective configuration"
                        ),
                    );
                }
            }
        }
        return Ok(());
    }
    match &c.m().installed {
        InstalledReader::Template(Template::DockerImageDigest { image: r })
            if image_repository(r) == want =>
        {
            Ok(())
        }
        _ => fail(
            class::UPSTREAM_NOT_LINKED,
            format!(
                "upstream not linked to the installed software: without the compose facts the \
                 installed reader must be docker_image_digest of {image:?}"
            ),
        ),
    }
}

// --- step 5 ----------------------------------------------------------------

/// The fixed reason of an installed read refused before it was sent: while
/// finding the install root's account (DESIGN 15.2.4 *Finding the
/// account*), or a program reader in system context (15.3). `None` for any
/// other class. It holds nothing the host printed.
pub fn refused_read_reason(class: &str) -> Option<&'static str> {
    Some(match class {
        class::ACCOUNT_HOMES_UNREAD => {
            "the install root's owner cannot be established: the enrolled accounts' homes \
             could not be read"
        }
        class::ACCOUNT_AMBIGUOUS => {
            "the install root's owner cannot be established: more than one enrolled account's \
             home contains it"
        }
        class::ACCOUNT_HOME_OWNER => {
            "the install root's owner cannot be established: the home that contains it is a \
             link, or not owned by its account"
        }
        class::ACCOUNT_NO_LOGIN => {
            "the install root's account has no login on the host card, so its own read helper \
             cannot read it"
        }
        class::ACCOUNT_REFUSED => {
            "the install root's account is refused by the execution-identity rule (15.2.4)"
        }
        class::ACCOUNT_PI => {
            "the install root's account is refused by the execution-identity rule (15.2.4): it \
             is Pi's account"
        }
        class::ACCOUNT_READER_UNSTAGED => {
            "reader unavailable: the read helper is not staged in the install root's account \
             (Stage, on a host known to be another machine than the desk's)"
        }
        class::ACCOUNT_READER_FAILED => {
            "the install root's account's own read helper could not read it"
        }
        class::ACCOUNT_MACHINE => {
            "the install root's account was not read: the host's machine id, read again, is \
             unreadable or not the one its account's read helper was staged on (re-check the \
             host, then Stage)"
        }
        class::ACCOUNT_LOGIN_KEY => {
            "the install root's account was not read: the host card's login for it no longer \
             offers the key its read helper was staged under (enrol the host again, then Stage)"
        }
        class::ACCOUNT_ROOT_OWNER => {
            "the install root's owner cannot be established: the account's own read helper \
             does not read it as a directory of that account, reached without a link"
        }
        class::PROGRAM_SYSTEM_CONTEXT => crate::templates::SYSTEM_CONTEXT_REFUSAL,
        class::IMAGE_DIGEST_SYSTEM_CONTEXT => crate::templates::IMAGE_DIGEST_REFUSAL,
        class::CUSTOM_SYSTEM_CONTEXT => crate::templates::CUSTOM_REFUSAL,
        _ => return None,
    })
}

fn step5(c: &Ctx) -> Result<(), Stop> {
    let Some(r) = &c.ev().installed else {
        return Err(Stop::Need(Need::Installed));
    };
    let scheme = c.m().upstream.scheme;
    match &r.outcome {
        InstalledOutcome::NotInstalled => Ok(()),
        // Owner decision 53: no value the reader read is repeated. An
        // assistant card's failure is one class and one reason, so its
        // kind cannot probe the host; an owner card's names its class when
        // the class is a plain token, except a network reader's, which is
        // uniform too. The stored evidence keeps the class.
        InstalledOutcome::Failed { class: why } if refused_read_reason(why).is_some() => fail(
            class::INSTALLED_UNREADABLE,
            refused_read_reason(why).unwrap_or_default(),
        ),
        InstalledOutcome::Failed { class: why } => {
            let network = matches!(
                c.m().installed,
                InstalledReader::Template(Template::HttpJsonVersion { .. })
            );
            let plain = !why.is_empty()
                && why.len() <= 64
                && why
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
            if c.input.authored_by == Author::Owner && !network && plain {
                fail(
                    class::INSTALLED_UNREADABLE,
                    format!("the installed reader failed ({why})"),
                )
            } else {
                fail(class::INSTALLED_UNREADABLE, "the installed reader failed")
            }
        }
        InstalledOutcome::Version { version: v } => match version::validate(scheme, v) {
            Ok(()) => Ok(()),
            Err(_) => fail(
                class::INSTALLED_UNPARSED,
                format!(
                    "the installed version does not parse under {}",
                    scheme_name(scheme)
                ),
            ),
        },
    }
}

// --- step 6 ----------------------------------------------------------------

fn step6(c: &Ctx) -> Result<(), Stop> {
    let m = c.m();
    let scheme = m.upstream.scheme;
    let debian_reader = matches!(
        m.installed,
        InstalledReader::Template(Template::DpkgVersion { .. })
    ) || matches!(m.upstream.source, UpstreamSource::AptCandidate { .. });
    if debian_reader && scheme != Scheme::Debian {
        return fail(
            class::SCHEME_UNFIT,
            format!(
                "a dpkg reader or apt_candidate gives Debian versions, which are not compared \
                 under {} (a Debian revision is not a prerelease)",
                scheme_name(scheme)
            ),
        );
    }
    let digest_reader = matches!(
        m.installed,
        InstalledReader::Template(Template::DockerImageDigest { .. })
    ) || matches!(m.upstream.source, UpstreamSource::ContainerRegistry { .. });
    if digest_reader != (scheme == Scheme::DockerDigest) {
        return fail(
            class::SCHEME_UNFIT,
            "image digests use the docker_digest scheme, and only they do",
        );
    }
    let installed = match &c.ev().installed {
        Some(InstalledRead {
            outcome: InstalledOutcome::Version { version },
            ..
        }) => version,
        _ => return Ok(()),
    };
    let Some(UpstreamRead {
        outcome: UpstreamOutcome::Fetched {
            version: Some(up), ..
        },
        ..
    }) = &c.ev().upstream
    else {
        return Ok(());
    };
    match version::compare(scheme, installed, up) {
        Ok(_) => Ok(()),
        Err(version::VersionError::Unordered) if !scheme.is_ordered() => Ok(()),
        // Not `e`: it names the versions (owner decision 53).
        Err(_) => fail(
            class::NOT_COMPARABLE,
            format!(
                "the installed and upstream versions cannot be compared under {}",
                scheme_name(scheme)
            ),
        ),
    }
}

// --- step 7 ----------------------------------------------------------------

struct Checks(Vec<SubCheck>);

impl Checks {
    fn ok(&mut self, name: &str) {
        self.0.push(SubCheck {
            name: name.into(),
            ok: true,
            class: None,
            reason: None,
        });
    }

    fn no(&mut self, name: &str, class: &str, reason: impl Into<String>) {
        self.0.push(SubCheck {
            name: name.into(),
            ok: false,
            class: Some(class.into()),
            reason: Some(reason.into()),
        });
    }

    fn put(&mut self, name: &str, r: Result<(), (&'static str, String)>) {
        match r {
            Ok(()) => self.ok(name),
            Err((c, why)) => self.no(name, c, why),
        }
    }
}

type Answer = Result<(), (&'static str, String)>;

fn unavailable(what: &str) -> (&'static str, String) {
    (
        class::FACTS_UNAVAILABLE,
        format!("monitor only: {what} facts not available"),
    )
}

/// Who an item runs as (DESIGN 14.4 *Accounts*).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemAccount {
    /// A system item: root actions through the wrapper; account commands
    /// as the dedicated account.
    Root(String),
    /// A user-level item, as the account owning its install root.
    User(String),
}

impl ItemAccount {
    fn name(&self) -> &str {
        match self {
            ItemAccount::Root(n) | ItemAccount::User(n) => n,
        }
    }
}

fn step7(c: &Ctx) -> Result<Vec<SubCheck>, Need> {
    let Some(h) = &c.ev().host else {
        return Err(Need::HostFacts);
    };
    if !h.acquired {
        return Err(Need::HostFacts);
    }
    let e = c.enrolment().expect("step 2 passed");
    let m = c.m();
    let mut k = Checks(Vec::new());
    k.put(sub_check::IDENTITY, identity(c, h));
    let account = item_account(c.m(), h, e);
    match &account {
        Ok(a) => {
            k.ok(sub_check::ACCOUNT);
            k.put(sub_check::READS_AS, same_account(h, a));
            k.put(sub_check::WRAPPER, wrapper(e, a));
            k.put(sub_check::USER_MANAGER, user_manager(e, a));
        }
        Err(why) => {
            k.no(sub_check::ACCOUNT, why.0, why.1.clone());
        }
    }
    let is_container = matches!(&m.update, Update::Container { .. });
    if let Update::Container { services, .. } = &m.update {
        k.put(sub_check::COMPOSE, container(c, h, e, services));
    } else {
        let scope_ok = account.as_ref().ok();
        let ms = membership(m, h, e);
        k.put(sub_check::HEALTH_UNIT, health_unit(c, h, scope_ok, &ms));
        k.put(sub_check::SERVICE_HEALTH, service_health(c, &ms));
        k.put(sub_check::REBOOT, reboot(c, h, &ms, scope_ok));
        k.put(sub_check::PORT, port(c, h, scope_ok));
    }
    k.put(sub_check::RESTORE, restore(c, h, e));
    debug_assert_eq!(
        k.0.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
        step7_checks(is_container, account.is_ok()),
        "step 7 lists what step7_checks says"
    );
    Ok(k.0)
}

fn path_fact<'a>(h: &'a HostFacts, p: &str) -> Option<&'a PathFact> {
    h.paths.as_ref()?.iter().find(|f| f.path == p)
}

/// Whether `p` exists, following links, from the path facts.
fn exists(h: &HostFacts, p: &str) -> Option<bool> {
    let facts = h.paths.as_ref()?;
    match walk(p, facts) {
        Walk::Done { end, .. } => Some(!matches!(end.kind, PathKind::Missing)),
        _ => None,
    }
}

fn under_enrolled_root(e: &HostEnrolment, p: &str) -> bool {
    e.exploration_roots.iter().any(|r| path_within(p, r))
}

/// The paths whose existence identifies the item, and the install root
/// whose owner is its account (DESIGN 14.2 step 7). Shared with
/// acquisition, so it reads exactly these.
pub fn identity_paths(m: &MachineSections) -> Vec<String> {
    let mut v = Vec::new();
    match &m.update {
        Update::Npm { package, prefix } => {
            v.push(prefix.clone());
            v.push(format!("{prefix}/lib/node_modules/{package}"));
        }
        Update::Pip { venv, .. } => v.push(venv.clone()),
        Update::SelfUpdate { install_root } | Update::Script { install_root } => {
            v.push(install_root.clone());
        }
        Update::Brew { formula } => {
            if let Some(prefix) = brew_prefix(m) {
                v.push(format!("{prefix}/Cellar/{formula}"));
            }
        }
        Update::Apt { .. } | Update::Container { .. } => {}
    }
    v
}

/// A Homebrew item's prefix, from its reader.
fn brew_prefix(m: &MachineSections) -> Option<&str> {
    match &m.installed {
        InstalledReader::Template(
            Template::BrewFormulaVersion { prefix, .. } | Template::BrewCaskVersion { prefix, .. },
        ) => Some(prefix),
        _ => None,
    }
}

/// The install root whose owner the item runs as.
pub fn install_root(m: &MachineSections) -> Option<String> {
    match &m.update {
        Update::Npm { prefix, .. } => Some(prefix.clone()),
        Update::Pip { venv, .. } => Some(venv.clone()),
        Update::SelfUpdate { install_root } | Update::Script { install_root } => {
            Some(install_root.clone())
        }
        Update::Brew { formula } => brew_prefix(m).map(|p| format!("{p}/Cellar/{formula}")),
        Update::Apt { .. } | Update::Container { .. } => None,
    }
}

fn identity(c: &Ctx, h: &HostFacts) -> Answer {
    let m = c.m();
    let e = c.enrolment().expect("step 2 passed");
    match &m.update {
        Update::Apt { packages } => {
            let Some(facts) = &h.packages else {
                return Err(unavailable("package"));
            };
            for p in packages {
                match facts.iter().find(|f| &f.name == p) {
                    Some(f) if f.installed => {}
                    Some(f) => {
                        return Err((
                            class::IDENTITY_MISSING,
                            format!("monitor only: {p} is not installed ({})", f.status),
                        ));
                    }
                    None => return Err(unavailable("package")),
                }
            }
            Ok(())
        }
        Update::Container { .. } => {
            // The services' existence is the compose check's.
            Ok(())
        }
        Update::Brew { .. } if brew_prefix(m).is_none() => Err((
            class::IDENTITY_MISSING,
            "monitor only: a Homebrew item needs a brew reader naming its prefix".into(),
        )),
        _ => {
            let paths = identity_paths(m);
            if let Some(root) = install_root(m)
                && !under_enrolled_root(e, &root)
            {
                return Err((
                    class::IDENTITY_MISSING,
                    format!("monitor only: {root} is not under an enrolled exploration root"),
                ));
            }
            for p in paths {
                match exists(h, &p) {
                    Some(true) => {}
                    Some(false) => {
                        return Err((
                            class::IDENTITY_MISSING,
                            format!("monitor only: {p} does not exist on the host"),
                        ));
                    }
                    None => return Err(unavailable("path")),
                }
            }
            Ok(())
        }
    }
}

/// Shared account/manager classification for checking and wrapper signing.
pub fn item_account(
    m: &MachineSections,
    h: &HostFacts,
    e: &HostEnrolment,
) -> Result<ItemAccount, (&'static str, String)> {
    let dedicated = e
        .accounts
        .iter()
        .find(|a| a.dedicated)
        .map(|a| a.name.clone())
        .unwrap_or_default();
    let Some(root) = install_root(m) else {
        // apt and container: system items.
        return Ok(ItemAccount::Root(dedicated));
    };
    let Some(f) = path_fact(h, &root) else {
        return Err(unavailable("install root ownership"));
    };
    let Some(uid) = f.uid else {
        return Err(unavailable("install root ownership"));
    };
    if uid == 0 {
        return match m.update {
            // `npm-global` updates a root-owned prefix (14.4).
            Update::Npm { .. } => Ok(ItemAccount::Root(dedicated)),
            _ => Err((
                class::ACCOUNT,
                format!(
                    "monitor only: {root} is owned by root, and no wrapper verb updates a {} item",
                    m.update.kind().as_str()
                ),
            )),
        };
    }
    let Some(accounts) = &h.accounts else {
        return Err(unavailable("account"));
    };
    match accounts.iter().find(|a| a.uid == uid) {
        Some(a) if e.account(&a.name).is_some() => Ok(ItemAccount::User(a.name.clone())),
        _ => Err((
            class::ACCOUNT,
            format!("monitor only: the owner of {root} (uid {uid}) is not an enrolled account"),
        )),
    }
}

/// Whether the desk read the host as `account`: it is the transport
/// account, or another enrolled account whose own login read the host as
/// it (PLAN Task 27).
pub fn reads_as(h: &HostFacts, account: &str) -> bool {
    h.transport_account.as_deref() == Some(account)
        || h.logins
            .iter()
            .flatten()
            .any(|l| l.account == account && l.state == LoginState::ReadsAsAccount)
}

/// The desk reads and acts on an item as the item's account: the
/// transport account, or another enrolled account through its own login
/// (PLAN Task 27). An item of an account the desk cannot read as is
/// monitor only, whatever its health configuration (review P132-C4).
fn same_account(h: &HostFacts, a: &ItemAccount) -> Answer {
    let Some(t) = h.transport_account.as_deref() else {
        return Err(unavailable("transport account"));
    };
    if reads_as(h, a.name()) {
        return Ok(());
    }
    Err((
        class::ACCOUNT,
        format!(
            "monitor only: the item runs as {} but the desk reads this host as {t}, and no \
             enrolled login of {} reads it as that account",
            a.name(),
            a.name()
        ),
    ))
}

fn wrapper(e: &HostEnrolment, a: &ItemAccount) -> Answer {
    if matches!(a, ItemAccount::User(_)) {
        return Ok(());
    }
    if !e.capability.systemd {
        return Err((
            class::NO_WRAPPER,
            "monitor only: needs root and the host has no systemd for the wrapper".into(),
        ));
    }
    // An observed wrapper is not enough: it must be the desk's trusted
    // release (review P194-C1).
    match (&e.capability.wrapper, e.capability.actionable_wrapper()) {
        (None, _) => Err((
            class::NO_WRAPPER,
            "monitor only: needs root and the host has no wrapper".into(),
        )),
        (Some(_), None) => Err((class::NO_WRAPPER, WRAPPER_NOT_CURRENT.into())),
        (Some(_), Some(_)) => Ok(()),
    }
}

/// Why a root-needing item is monitor only on a host whose observed
/// wrapper is not the desk's trusted release (review P194-C1).
pub const WRAPPER_NOT_CURRENT: &str = "monitor only: needs root, and the installed wrapper is not \
                                       the desk's current release; run the install command again";

fn user_manager(e: &HostEnrolment, a: &ItemAccount) -> Answer {
    if !e.capability.systemd {
        // Account commands run under `setsid` (14.5 *Commands*).
        return Ok(());
    }
    match e.account(a.name()) {
        Some(acc) if acc.user_manager => Ok(()),
        Some(_) => Err((
            class::NO_USER_MANAGER,
            format!(
                "monitor only: systemctl --user does not answer as {} (lingering is off)",
                a.name()
            ),
        )),
        None => Err((
            class::ACCOUNT,
            format!("monitor only: {} is not an enrolled account", a.name()),
        )),
    }
}

/// The template of an instance's name (`sshd@x.service`: `sshd@.service`),
/// or of a template's own name.
pub fn template_of(name: &str) -> Option<String> {
    let (prefix, rest) = name.split_once('@')?;
    let (_, suffix) = rest.rsplit_once('.')?;
    Some(format!("{prefix}@.{suffix}"))
}

/// Whether `name` is a template's, which no manager loads or shows.
pub fn template_unit(name: &str) -> bool {
    template_of(name).as_deref() == Some(name)
}

fn unit_fact<'a>(units: &'a UnitFacts, name: &str) -> Option<&'a UnitFact> {
    units
        .units
        .iter()
        .find(|u| u.name == name || u.names.iter().any(|n| n == name))
}

/// The other spelling of a unit path on a merged-`/usr` host.
pub fn usr_alias(p: &str) -> Option<String> {
    if let Some(rest) = p.strip_prefix("/usr/lib/") {
        Some(format!("/lib/{rest}"))
    } else {
        p.strip_prefix("/lib/")
            .map(|rest| format!("/usr/lib/{rest}"))
    }
}

fn owners<'a>(h: &'a HostFacts, path: &str) -> Option<Vec<&'a str>> {
    let o = h.unit_owners.as_ref()?;
    let alias = usr_alias(path);
    let mut v: Vec<&str> = o
        .iter()
        .filter(|x| x.path == path || alias.as_deref() == Some(x.path.as_str()))
        .flat_map(|x| x.packages.iter().map(String::as_str))
        .collect();
    v.sort_unstable();
    v.dedup();
    Some(v)
}

fn health_unit(
    c: &Ctx,
    h: &HostFacts,
    account: Option<&ItemAccount>,
    ms: &Result<Members, (&'static str, String)>,
) -> Answer {
    let m = c.m();
    let Some(name) = &m.health.unit else {
        return Ok(());
    };
    let Some(account) = account else {
        return Err(unavailable("unit"));
    };
    // A system item's unit is the system manager's; a user-level item's
    // is its account's, read as that account.
    let (units, scope) = match account {
        ItemAccount::Root(_) => (h.units.as_ref(), "system".to_owned()),
        ItemAccount::User(n) => {
            // Read as the account: by the transport login, or by the
            // account's own login (PLAN Task 27).
            let own = h.user_units.as_ref().filter(|u| {
                if h.transport_account.as_deref() == Some(n.as_str()) {
                    u.account.is_none()
                } else {
                    u.account.as_deref() == Some(n.as_str()) && reads_as(h, n)
                }
            });
            if own.is_none() {
                return Err(unavailable("unit (the item account's own manager)"));
            }
            (own, format!("user:{n}"))
        }
    };
    let Some(units) = units else {
        return Err(unavailable("unit"));
    };
    let Some(u) = unit_fact(units, name) else {
        return Err(unavailable("unit"));
    };
    if u.special() {
        return Err((
            class::HEALTH_UNIT,
            format!(
                "monitor only: {name} is one of systemd's shutdown or special-boot units (by an \
                 alias) and is never a health unit"
            ),
        ));
    }
    if u.load_state != "loaded" {
        return Err((
            class::HEALTH_UNIT,
            format!("monitor only: {name} is not loaded ({})", u.load_state),
        ));
    }
    if !u.names.iter().any(|n| n.ends_with(".service")) && !name.ends_with(".service") {
        return Err((
            class::HEALTH_UNIT,
            format!("monitor only: {name} is not a .service unit"),
        ));
    }
    let belongs = match &m.update {
        Update::Apt { packages } => {
            let Some(frag) = &u.fragment_path else {
                return Err((
                    class::HEALTH_UNIT,
                    format!("monitor only: {name} has no unit file"),
                ));
            };
            if frag == OUTSIDE_UNIT_DIRS {
                // Outside the standard unit directories: no package's.
                false
            } else {
                let Some(own) = owners(h, frag) else {
                    return Err(unavailable("unit file ownership"));
                };
                own.iter()
                    .any(|o| packages.iter().any(|p| p.as_str() == *o))
            }
        }
        // Another kind's health unit must be one of its services.
        _ => match ms {
            Ok(ms) => ms.all.iter().any(|x| x.scope == scope && x.name == *name),
            Err(e) => return Err(e.clone()),
        },
    };
    if belongs {
        Ok(())
    } else {
        Err((
            class::HEALTH_UNIT,
            format!(
                "monitor only: {name} does not belong to the item (its unit file is not one of \
                 the item's packages, or it is not one of the item's services)"
            ),
        ))
    }
}

/// The units step 7's reboot rule reads as subjects, in the system
/// manager: a system item's health unit, every unit the item's packages
/// define or extend (a template stands for its instances listed as loaded,
/// and any other the facts show, by any of their names), and every system
/// service of the item.
/// `None` where the facts do not say.
fn subjects(
    m: &MachineSections,
    h: &HostFacts,
    ms: &Members,
    account: Option<&ItemAccount>,
) -> Option<Vec<String>> {
    let mut v: BTreeSet<String> = BTreeSet::new();
    if matches!(account, Some(ItemAccount::Root(_))) {
        v.extend(m.health.unit.iter().cloned());
    }
    if let Update::Apt { packages } = &m.update {
        let pu = h.package_units.as_ref()?;
        for p in packages {
            let units = pu.iter().find(|x| &x.package == p)?;
            v.extend(units.defines.iter().cloned());
            v.extend(units.extends.iter().cloned());
        }
    }
    v.extend(
        ms.all
            .iter()
            .filter(|x| x.scope == "system")
            .map(|x| x.name.clone()),
    );
    let templates: BTreeSet<String> = v.extract_if(.., |n| template_unit(n)).collect();
    if !templates.is_empty() {
        v.extend(h.template_instances.as_ref()?.iter().cloned());
        v.extend(
            h.units
                .iter()
                .flat_map(|u| &u.units)
                .filter(|u| !template_unit(&u.name))
                .filter(|u| {
                    u.all_names()
                        .any(|n| template_of(n).is_some_and(|t| templates.contains(&t)))
                })
                .map(|u| u.name.clone()),
        );
    }
    Some(v.into_iter().collect())
}

/// The directories an item's services run from, and the root under which
/// a program may link into them (an npm prefix's `bin`, a Homebrew
/// prefix's `bin`).
pub fn item_dirs(m: &MachineSections) -> (Vec<String>, Option<String>) {
    match &m.update {
        Update::Npm { package, prefix } => (
            vec![format!("{prefix}/lib/node_modules/{package}")],
            Some(prefix.clone()),
        ),
        Update::Pip { venv, .. } => (vec![venv.clone()], None),
        Update::SelfUpdate { install_root } | Update::Script { install_root } => {
            (vec![install_root.clone()], None)
        }
        Update::Brew { formula } => match brew_prefix(m) {
            Some(p) => (vec![format!("{p}/Cellar/{formula}")], Some(p.to_owned())),
            None => (Vec::new(), None),
        },
        Update::Apt { .. } | Update::Container { .. } => (Vec::new(), None),
    }
}

/// systemd's `PATH` for a service that sets none (the split-`/usr` form,
/// a superset of the merged one).
pub const SERVICE_PATH: [&str; 6] = [
    "/usr/local/sbin",
    "/usr/local/bin",
    "/usr/sbin",
    "/usr/bin",
    "/sbin",
    "/bin",
];

/// How deep nested launches are followed (`env` → `sh -c` → …).
pub const MAX_LAUNCH_DEPTH: usize = 4;

/// The Exec directives whose commands membership reads (review P135).
pub const EXEC_DIRECTIVES: [&str; 7] = [
    "ExecCondition",
    "ExecStartPre",
    "ExecStart",
    "ExecStartPost",
    "ExecReload",
    "ExecStop",
    "ExecStopPost",
];

/// The directives whose source paths become part of a service's view of
/// the file system (review P135, rule 4).
pub const MOUNT_DIRECTIVES: [&str; 6] = [
    "RootDirectory",
    "RootImage",
    "BindPaths",
    "BindReadOnlyPaths",
    "MountImages",
    "ExtensionImages",
];

/// The largest executed script read for evidence (review P135).
pub const SCRIPT_CAP: u64 = 64 * 1024;

const SHELLS: [&str; 7] = ["sh", "bash", "dash", "zsh", "ksh", "mksh", "ash"];

/// Programs whose first plain argument is a script they run.
fn interpreter(base: &str) -> bool {
    SHELLS.contains(&base)
        || base.starts_with("python")
        || matches!(
            base,
            "node" | "nodejs" | "perl" | "ruby" | "php" | "deno" | "bun"
        )
}

/// Shell words that are not commands.
const SHELL_WORDS: [&str; 18] = [
    "if", "then", "else", "elif", "fi", "do", "done", "for", "while", "until", "case", "esac",
    "in", "true", "false", "test", "[", "!",
];

fn basename(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

fn join_rel(wd: Option<&str>, rel: &str) -> String {
    format!("{}/{rel}", wd.unwrap_or("").trim_end_matches('/'))
}

/// What a unit's launch names, for evidence (review P135). Nothing here
/// decides membership by its absence: a construct the reader cannot
/// evaluate simply names nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Launch {
    /// The top-level programs of the Exec directives and their
    /// interpreters' scripts: a path here that cannot be resolved leaves
    /// the unit unresolved.
    pub strict: Vec<String>,
    /// Paths named elsewhere in the launch (arguments, nested commands):
    /// evidence only.
    pub loose: Vec<String>,
    /// Programs and interpreter scripts, read for a `#!` script.
    pub scripts: Vec<String>,
    /// The working directory, absolute.
    pub wd: Option<String>,
    /// The source paths of [`MOUNT_DIRECTIVES`].
    pub mounts: Vec<String>,
}

#[derive(Clone)]
struct LaunchCx {
    wd: Option<String>,
    path: Vec<String>,
    env: BTreeMap<String, String>,
}

#[derive(Default)]
struct Acc {
    strict: Vec<String>,
    loose: Vec<String>,
    scripts: Vec<String>,
}

/// `PATH` from a value: its absolute components.
fn path_value(v: &str) -> Vec<String> {
    v.split(':')
        .filter(|d| d.starts_with('/'))
        .map(str::to_owned)
        .collect()
}

fn lookup(cmd: &str, cx: &LaunchCx) -> Vec<String> {
    if cmd.starts_with('/') {
        vec![cmd.to_owned()]
    } else if cmd.contains('/') {
        vec![join_rel(cx.wd.as_deref(), cmd)]
    } else {
        cx.path.iter().map(|d| format!("{d}/{cmd}")).collect()
    }
}

/// A plain argument as a path: absolute, `--opt=/abs`, or relative with a
/// `/` (against the working directory).
fn arg_path(a: &str, wd: Option<&str>) -> Option<String> {
    if a.starts_with('/') {
        Some(a.to_owned())
    } else if let Some((_, v)) = a.split_once('=')
        && v.starts_with('/')
    {
        Some(v.to_owned())
    } else if !a.starts_with('-') && a.contains('/') {
        Some(join_rel(wd, a))
    } else {
        None
    }
}

/// A shell's arguments: the index of its first operand, and whether `-c`
/// was among its options. Options end at `--` or at the first argument
/// that is not one; a combined group (`-ec`) is read letter by letter,
/// and `-o`/`+o` take the next argument as an option name.
fn shell_operand(args: &[String]) -> (Option<usize>, bool) {
    let mut c = false;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            return ((i + 1 < args.len()).then_some(i + 1), c);
        }
        if a.starts_with("--") {
            // A long option (`--norc`, `--login`).
            i += 1;
            continue;
        }
        let Some(flags) = a.strip_prefix('-').or_else(|| a.strip_prefix('+')) else {
            return (Some(i), c);
        };
        if flags.is_empty() {
            // `-` alone ends the options too.
            return ((i + 1 < args.len()).then_some(i + 1), c);
        }
        c |= a.starts_with('-') && flags.contains('c');
        i += if flags.contains('o') { 2 } else { 1 };
    }
    (None, c)
}

/// One command: its program (resolved by systemd, or looked up), its
/// arguments, nested launches followed.
fn command(argv: &[String], program: Option<&str>, cx: &LaunchCx, depth: usize, acc: &mut Acc) {
    let Some(first) = argv.first() else {
        return;
    };
    if depth > MAX_LAUNCH_DEPTH {
        return;
    }
    let top = depth == 0;
    match program {
        Some(p) => {
            if top {
                acc.strict.push(p.to_owned());
            } else {
                acc.loose.push(p.to_owned());
            }
            acc.scripts.push(p.to_owned());
        }
        None => acc.loose.extend(lookup(first, cx)),
    }
    let base = basename(program.unwrap_or(first));
    let args = &argv[1..];
    // A shell's first operand, after its options: the command string
    // with `-c`, its script otherwise (review P137-C1).
    let shell = SHELLS.contains(&base).then(|| shell_operand(args));
    let shell_c = match shell {
        Some((Some(i), true)) => Some(i),
        _ => None,
    };
    // Every literal argument is evidence, whatever the program does with
    // it, before any program-specific handling (review P136-C3); only a
    // confirmed command string is not a path.
    for (k, a) in args.iter().enumerate() {
        if shell_c == Some(k) {
            continue;
        }
        if let Some(p) = arg_path(a, cx.wd.as_deref()) {
            acc.loose.push(p);
        }
    }
    if base == "env" {
        return env_command(args, cx, depth, acc);
    }
    if let Some(i) = shell_c {
        shell_script(&args[i], cx, depth, acc);
        return;
    }
    let script = match shell {
        Some((i, _)) => i.map(|i| &args[i]),
        None if interpreter(base) => args.iter().find(|a| !a.starts_with('-')),
        None => None,
    };
    if let Some(script) = script {
        // The script it runs (a shell's first operand, another
        // interpreter's first plain argument), resolved against the
        // working directory even when bare.
        let p = if script.starts_with('/') {
            script.clone()
        } else {
            join_rel(cx.wd.as_deref(), script)
        };
        if top {
            acc.strict.push(p.clone());
        } else {
            acc.loose.push(p.clone());
        }
        acc.scripts.push(p);
    }
}

fn env_command(args: &[String], cx: &LaunchCx, depth: usize, acc: &mut Acc) {
    let mut cx = cx.clone();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "-i" | "--ignore-environment" | "-" => {
                cx.env.clear();
                cx.path = SERVICE_PATH.iter().map(|d| (*d).to_owned()).collect();
                i += 1;
                continue;
            }
            "-u" | "--unset" => {
                if let Some(n) = args.get(i + 1) {
                    cx.env.remove(n);
                }
                i += 2;
                continue;
            }
            "-C" | "--chdir" => {
                if let Some(d) = args.get(i + 1)
                    && d.starts_with('/')
                {
                    cx.wd = Some(d.clone());
                }
                i += 2;
                continue;
            }
            _ => {}
        }
        if a.starts_with("-S") || a.starts_with("--split-string") {
            // `env -S` splits its own command line: not followed.
            return;
        }
        if let Some(d) = a.strip_prefix("--chdir=") {
            if d.starts_with('/') {
                cx.wd = Some(d.to_owned());
            }
            i += 1;
            continue;
        }
        if a.starts_with('-') {
            i += 1;
            continue;
        }
        if let Some((k, v)) = a.split_once('=')
            && !k.contains('/')
        {
            if k == "PATH" {
                cx.path = path_value(v);
            }
            cx.env.insert(k.to_owned(), v.to_owned());
            i += 1;
            continue;
        }
        return command(&args[i..], None, &cx, depth + 1, acc);
    }
}

enum Tok {
    Word(String),
    Sep,
}

/// Splits a `sh -c` script into words and separators with the shell's
/// quoting: `'…'` literal, `"…"` with `\` escapes, `\` outside quotes.
/// `$NAME` and `${NAME}` expand from the context when it defines them,
/// and to nothing otherwise; nothing else is evaluated (best effort, for
/// evidence only).
fn shell_tokens(script: &str, cx: &LaunchCx) -> Vec<Tok> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut started = false;
    let chars: Vec<char> = script.chars().collect();
    let mut i = 0;
    let push = |out: &mut Vec<Tok>, cur: &mut String, started: &mut bool| {
        if *started || !cur.is_empty() {
            out.push(Tok::Word(std::mem::take(cur)));
            *started = false;
        }
    };
    let expand = |chars: &[char], i: &mut usize, cur: &mut String| {
        // At `$`.
        match chars.get(*i + 1).copied() {
            Some('{') => {
                let Some(end) = chars[*i..].iter().position(|c| *c == '}') else {
                    *i = chars.len();
                    return;
                };
                let name: String = chars[*i + 2..*i + end].iter().collect();
                *i += end;
                var(&name, cx, cur);
            }
            Some(c) if c.is_ascii_alphabetic() || c == '_' => {
                let mut j = *i + 1;
                let mut name = String::new();
                while let Some(c) = chars.get(j)
                    && (c.is_ascii_alphanumeric() || *c == '_')
                {
                    name.push(*c);
                    j += 1;
                }
                *i = j - 1;
                var(&name, cx, cur);
            }
            _ => cur.push('$'),
        }
    };
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\'' => {
                started = true;
                let Some(end) = chars[i + 1..].iter().position(|c| *c == '\'') else {
                    break;
                };
                cur.extend(&chars[i + 1..i + 1 + end]);
                i += end + 1;
            }
            '"' => {
                started = true;
                i += 1;
                while let Some(&c) = chars.get(i) {
                    match c {
                        '"' => break,
                        '\\' => {
                            if let Some(&n) = chars.get(i + 1) {
                                if "\"\\$`".contains(n) {
                                    cur.push(n);
                                } else {
                                    cur.push('\\');
                                    cur.push(n);
                                }
                                i += 1;
                            }
                        }
                        '$' => expand(&chars, &mut i, &mut cur),
                        c => cur.push(c),
                    }
                    i += 1;
                }
            }
            '\\' => {
                if let Some(&n) = chars.get(i + 1) {
                    if n != '\n' {
                        cur.push(n);
                    }
                    i += 1;
                }
            }
            '$' => expand(&chars, &mut i, &mut cur),
            ';' | '&' | '|' | '(' | ')' | '\n' | '`' => {
                push(&mut out, &mut cur, &mut started);
                out.push(Tok::Sep);
            }
            '<' | '>' => {
                push(&mut out, &mut cur, &mut started);
                // The redirection's target is not a command.
                out.push(Tok::Sep);
                out.push(Tok::Word("\u{0}redirect".into()));
            }
            c if c.is_whitespace() => push(&mut out, &mut cur, &mut started),
            c => cur.push(c),
        }
        i += 1;
    }
    push(&mut out, &mut cur, &mut started);
    out
}

fn var(name: &str, cx: &LaunchCx, cur: &mut String) {
    if let Some(v) = cx.env.get(name) {
        cur.push_str(v);
    }
}

fn shell_script(script: &str, cx: &LaunchCx, depth: usize, acc: &mut Acc) {
    let toks = shell_tokens(script, cx);
    let mut words: Vec<String> = Vec::new();
    let run = |words: &mut Vec<String>, acc: &mut Acc| {
        let mut w: Vec<String> = std::mem::take(words);
        let mut cx = cx.clone();
        // Leading assignments, and words that only prefix a command.
        while let Some(first) = w.first() {
            if let Some((k, v)) = first.split_once('=')
                && !k.is_empty()
                && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                if k == "PATH" {
                    cx.path = path_value(v);
                }
                cx.env.insert(k.to_owned(), v.to_owned());
                w.remove(0);
            } else if matches!(first.as_str(), "exec" | "command" | "nohup" | "time")
                || SHELL_WORDS.contains(&first.as_str())
            {
                w.remove(0);
            } else {
                break;
            }
        }
        if w.first().is_some_and(|f| f.starts_with('\u{0}')) {
            return;
        }
        match w.first().map(String::as_str) {
            None => {}
            Some("cd" | "pushd" | "popd" | "eval" | "source" | ".") => {
                for a in &w[1..] {
                    if let Some(p) = arg_path(a, cx.wd.as_deref()) {
                        acc.loose.push(p);
                    }
                }
            }
            Some(_) => command(&w, None, &cx, depth + 1, acc),
        }
    };
    for t in toks {
        match t {
            Tok::Word(w) => words.push(w),
            Tok::Sep => run(&mut words, acc),
        }
    }
    run(&mut words, acc);
}

/// The values of `key=` in the `[Service]` section of unit files read in
/// order (the fragment, then each drop-in): a line continued with `\`,
/// comments skipped, an empty value resetting the list (systemd's own
/// rules for list settings).
pub fn service_values(texts: &[&str], key: &str) -> Vec<String> {
    let mut out = Vec::new();
    for text in texts {
        let mut section = String::new();
        let mut logical = String::new();
        let mut lines: Vec<String> = Vec::new();
        for raw in text.lines() {
            let t = raw.trim_start();
            if logical.is_empty() && (t.starts_with('#') || t.starts_with(';')) {
                continue;
            }
            let trimmed = raw.trim_end();
            if let Some(cont) = trimmed.strip_suffix('\\') {
                logical.push_str(cont);
                logical.push(' ');
                continue;
            }
            logical.push_str(trimmed);
            lines.push(std::mem::take(&mut logical));
        }
        if !logical.is_empty() {
            lines.push(logical);
        }
        for line in lines {
            let t = line.trim();
            if t.starts_with('[') && t.ends_with(']') {
                section = t[1..t.len() - 1].to_owned();
                continue;
            }
            if section != "Service" {
                continue;
            }
            if let Some((k, v)) = t.split_once('=')
                && k.trim() == key
            {
                let v = v.trim();
                if v.is_empty() {
                    out.clear();
                } else {
                    out.push(v.to_owned());
                }
            }
        }
    }
    out
}

/// One Exec value split as systemd does: the `@ - : + !` prefixes, `"…"`
/// and `'…'` quotes, C escapes. Specifiers (`%i`) stay as written. A value
/// systemd would refuse names nothing.
pub fn exec_words(value: &str) -> Result<(bool, Vec<String>), String> {
    let mut rest = value.trim_start();
    let mut at = false;
    while let Some(c) = rest.chars().next()
        && "@-:+!|".contains(c)
    {
        at |= c == '@';
        rest = &rest[1..];
    }
    let chars: Vec<char> = rest.chars().collect();
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut started = false;
    let mut quote: Option<char> = None;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '"' | '\'') => {
                quote = Some(c);
                started = true;
            }
            (_, '\\') => {
                let Some(&n) = chars.get(i + 1) else {
                    return Err("a trailing backslash".into());
                };
                i += 1;
                let e = match n {
                    'a' => '\u{7}',
                    'b' => '\u{8}',
                    'f' => '\u{c}',
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    'v' => '\u{b}',
                    's' => ' ',
                    '\\' | '"' | '\'' | ';' => n,
                    _ => return Err(format!("the escape \\{n}")),
                };
                cur.push(e);
            }
            (None, c) if c.is_whitespace() => {
                if started || !cur.is_empty() {
                    words.push(std::mem::take(&mut cur));
                    started = false;
                }
            }
            (_, c) => cur.push(c),
        }
        i += 1;
    }
    if quote.is_some() {
        return Err("an unterminated quote".into());
    }
    if started || !cur.is_empty() {
        words.push(cur);
    }
    if words.is_empty() || (at && words.len() < 2) {
        return Err("an empty command".into());
    }
    Ok((at, words))
}

/// systemd's own expansion in an Exec word: `$$` is a literal `$`;
/// `${NAME}` is replaced anywhere in a word; `$NAME` as a whole word is
/// replaced and split on blanks; an undefined name expands to nothing.
fn systemd_expand(word: &str, cx: &LaunchCx) -> Vec<String> {
    if !word.contains('$') {
        return vec![word.to_owned()];
    }
    if let Some(name) = word.strip_prefix('$')
        && !name.is_empty()
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        let mut cur = String::new();
        var(name, cx, &mut cur);
        return cur.split_whitespace().map(str::to_owned).collect();
    }
    let mut cur = String::new();
    let chars: Vec<char> = word.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' && chars.get(i + 1) == Some(&'$') {
            cur.push('$');
            i += 2;
            continue;
        }
        if chars[i] == '$'
            && chars.get(i + 1) == Some(&'{')
            && let Some(end) = chars[i..].iter().position(|c| *c == '}')
        {
            let name: String = chars[i + 2..i + end].iter().collect();
            var(&name, cx, &mut cur);
            i += end + 1;
            continue;
        }
        cur.push(chars[i]);
        i += 1;
    }
    vec![cur]
}

/// An environment file's assignments, best effort (systemd's syntax:
/// `NAME=value`, optionally quoted, `export` allowed; comments, blank and
/// other lines skipped).
pub fn env_assignments(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') || t.starts_with(';') {
            continue;
        }
        let t = t.strip_prefix("export ").unwrap_or(t);
        let Some((k, v)) = t.split_once('=') else {
            continue;
        };
        let k = k.trim();
        if k.is_empty()
            || !k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            || k.starts_with(|c: char| c.is_ascii_digit())
        {
            continue;
        }
        let v = v.trim();
        let v = if v.len() >= 2
            && ((v.starts_with('"') && v.ends_with('"'))
                || (v.starts_with('\'') && v.ends_with('\'')))
        {
            v[1..v.len() - 1].to_owned()
        } else {
            v.to_owned()
        };
        out.push((k.to_owned(), v));
    }
    out
}

/// Whether a name holds a glob character.
fn has_glob(s: &str) -> bool {
    s.contains(['*', '?', '['])
}

/// `glob(3)` matching of one component with `*` and `?`; a leading `.`
/// must be matched literally. A bracket expression is not supported and
/// matches nothing (**honest limit**).
pub fn glob_match(pattern: &str, name: &str) -> bool {
    if pattern.contains('[') {
        return false;
    }
    if name.starts_with('.') && !pattern.starts_with('.') {
        return false;
    }
    let p: Vec<char> = pattern.chars().collect();
    let n: Vec<char> = name.chars().collect();
    let (mut pi, mut ni) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ni));
            pi += 1;
        } else if let Some((sp, sn)) = star {
            pi = sp + 1;
            ni = sn + 1;
            star = Some((sp, sn + 1));
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// An `EnvironmentFile=` glob's directory, when its only glob characters
/// are in the last component (review P135); `None` for a plain path or a
/// glob elsewhere.
pub fn glob_dir(path: &str) -> Option<(&str, &str)> {
    if !has_glob(path) {
        return None;
    }
    let (dir, last) = path.rsplit_once('/')?;
    if has_glob(dir) || !path.starts_with('/') {
        return None;
    }
    Some((if dir.is_empty() { "/" } else { dir }, last))
}

/// The files an `EnvironmentFile=` names: the path itself, or for a glob
/// in its last component the matching entries of its directory as listed.
fn env_file_paths(li: &LaunchInputs, r: &EnvFileRef) -> Vec<String> {
    if !has_glob(&r.path) {
        return vec![r.path.clone()];
    }
    let Some((dir, pat)) = glob_dir(&r.path) else {
        return Vec::new();
    };
    let Some((_, Some(names))) = li.listings.iter().find(|(d, _)| d == dir) else {
        return Vec::new();
    };
    let mut v: Vec<String> = names
        .iter()
        .filter(|n| glob_match(pat, n))
        .map(|n| format!("{}/{n}", dir.trim_end_matches('/')))
        .collect();
    v.sort();
    v
}

fn input<'a>(li: &'a LaunchInputs, path: &str, kind: InputKind) -> Option<&'a InputFile> {
    li.files.iter().find(|f| f.path == path && f.kind == kind)
}

fn read_text<'a>(li: &'a LaunchInputs, path: &str, kind: InputKind) -> Option<&'a str> {
    input(li, path, kind)
        .filter(|f| f.state == ReadState::Read)
        .and_then(|f| f.text.as_deref())
}

/// The unit files systemd reports: the fragment, then each drop-in.
fn unit_files(li: &LaunchInputs) -> Vec<(&str, InputKind)> {
    li.fragment_path
        .iter()
        .map(|p| (p.as_str(), InputKind::Fragment))
        .chain(
            li.drop_in_paths
                .iter()
                .map(|p| (p.as_str(), InputKind::DropIn)),
        )
        .collect()
}

/// The unit's environment, best effort: `Environment=` as systemd reports
/// it, then each environment file read (later ones win).
fn unit_env(li: &LaunchInputs) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    for e in &li.environment {
        if let Some((k, v)) = e.split_once('=') {
            env.insert(k.to_owned(), v.to_owned());
        }
    }
    for r in &li.environment_files {
        for p in env_file_paths(li, r) {
            if let Some(t) = read_text(li, &p, InputKind::Environment) {
                env.extend(env_assignments(t));
            }
        }
    }
    env
}

/// The source paths of a mount directive's value: each word, without a
/// leading `-` or `+`, up to its first `:`.
pub fn mount_sources(value: &str) -> Vec<String> {
    value
        .split_whitespace()
        .filter_map(|w| {
            let w = w.trim_matches('"').trim_start_matches(['-', '+']);
            let src = w.split(':').next().unwrap_or("");
            src.starts_with('/').then(|| src.to_owned())
        })
        .collect()
}

/// What a unit's launch names (review P135): the commands of every Exec
/// directive, as systemd reports them and as its fragment and drop-ins
/// write them, with nested `env`, `sh -c` and interpreter launches
/// followed as far as the reader can; its working directory; and its
/// mount sources.
pub fn launch(li: &LaunchInputs) -> Launch {
    let mut acc = Acc::default();
    let wd = li
        .working_directory
        .as_deref()
        .map(|w| w.trim_start_matches(['-', '!']))
        .filter(|w| w.starts_with('/'))
        .map(str::to_owned);
    let env = unit_env(li);
    let path = match env.get("PATH") {
        Some(v) => path_value(v),
        None => SERVICE_PATH.iter().map(|d| (*d).to_owned()).collect(),
    };
    let cx = LaunchCx {
        wd: wd.clone(),
        path,
        env,
    };
    // What systemd reports.
    for c in &li.exec {
        let argv = if c.argv.is_empty() {
            vec![c.path.clone()]
        } else {
            c.argv.clone()
        };
        command(&argv, Some(&c.path), &cx, 0, &mut acc);
    }
    // What the unit's own files say.
    let texts: Vec<&str> = unit_files(li)
        .into_iter()
        .filter_map(|(p, k)| read_text(li, p, k))
        .collect();
    for d in EXEC_DIRECTIVES {
        for v in service_values(&texts, d) {
            let Ok((at, words)) = exec_words(&v) else {
                continue;
            };
            let mut expanded: Vec<String> = Vec::new();
            for w in &words {
                expanded.extend(systemd_expand(w, &cx));
            }
            let Some(program) = expanded.first().cloned() else {
                continue;
            };
            let mut argv: Vec<String> = if at {
                expanded[1..].to_vec()
            } else {
                expanded.clone()
            };
            if argv.is_empty() {
                argv.push(program.clone());
            }
            let resolved = program.starts_with('/').then_some(program.as_str());
            command(&argv, resolved, &cx, 0, &mut acc);
        }
    }
    let mut mounts: Vec<String> = li.mount_sources.clone();
    for d in MOUNT_DIRECTIVES {
        for v in service_values(&texts, d) {
            mounts.extend(mount_sources(&v));
        }
    }
    let tidy = |mut v: Vec<String>| {
        v.sort();
        v.dedup();
        v
    };
    Launch {
        strict: tidy(acc.strict),
        loose: tidy(acc.loose),
        scripts: tidy(acc.scripts),
        wd,
        mounts: tidy(mounts),
    }
}

/// The most path words of one executed script that are walked; the rest
/// give no evidence (review P135).
pub const SCRIPT_PATH_WORDS: usize = 256;

/// The path words of an executed script that are walked: the first
/// [`SCRIPT_PATH_WORDS`].
fn script_words(text: &str) -> Vec<String> {
    let mut v = path_words(text);
    v.truncate(SCRIPT_PATH_WORDS);
    v
}

/// Absolute path words of a text, in order of first appearance: each word
/// starting with `/`, cut at a quote, blank or shell operator.
pub fn path_words(text: &str) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for line in text.lines() {
        let t = line.trim_start();
        if t.starts_with('#') || t.starts_with(';') {
            continue;
        }
        let mut cur = String::new();
        let mut in_path = false;
        let mut prev = ' ';
        for c in line.chars().chain([' ']) {
            let boundary = c.is_whitespace() || "\"'`;|&()<>=,:".contains(c);
            if in_path {
                if boundary {
                    let w = std::mem::take(&mut cur);
                    if w.len() > 1 && seen.insert(w.clone()) {
                        out.push(w);
                    }
                    in_path = false;
                } else {
                    cur.push(c);
                }
            } else if c == '/' && (prev.is_whitespace() || "\"'`;|&()<>=,:".contains(prev)) {
                in_path = true;
                cur.push(c);
            }
            prev = c;
        }
    }
    out
}

/// Whether `text` names `dir` as a path: the directory, at the start of
/// the text or after a character that cannot be part of a path, followed
/// by `/`, the end, or anything that cannot continue a file name (review
/// P136-C5).
pub fn names_dir(text: &str, dir: &str) -> bool {
    let dir = dir.trim_end_matches('/');
    if dir.is_empty() {
        return false;
    }
    let path_char = |c: char| c.is_alphanumeric() || "._-+@~".contains(c);
    let mut from = 0;
    while let Some(i) = text[from..].find(dir) {
        let start = from + i;
        let end = start + dir.len();
        // Not inside a longer path: `/backup/srv/tool` is not `/srv/tool`.
        let before = text[..start]
            .chars()
            .next_back()
            .is_none_or(|c| !(path_char(c) || c == '/'));
        let after = text[end..].chars().next().is_none_or(|c| !path_char(c));
        if before && after {
            return true;
        }
        from = start + 1;
    }
    false
}

/// An executed script among a unit's inputs: read, and starting `#!`.
fn script_text<'a>(li: &'a LaunchInputs, path: &str) -> Option<&'a str> {
    read_text(li, path, InputKind::Script).filter(|t| t.starts_with("#!"))
}

/// Where a path resolves, from the facts: the path inside `dirs` that it
/// reaches (as written or through a link), proven elsewhere, or unknown
/// (an unreadable component, an unread link, a loop or a missing fact).
enum Place {
    Inside(String),
    Outside,
    Unknown,
}

fn place(p: &str, dirs: &[String], facts: &[PathFact]) -> Place {
    if dirs.iter().any(|d| path_within(p, d)) {
        return Place::Inside(p.to_owned());
    }
    match walk(p, facts) {
        Walk::Done { visited, end } => {
            let inside = |f: &&PathFact| dirs.iter().any(|d| path_within(&f.path, d));
            if inside(&&end) {
                Place::Inside(end.path.clone())
            } else if let Some(f) = visited.iter().find(inside) {
                Place::Inside(f.path.clone())
            } else {
                Place::Outside
            }
        }
        Walk::Broken(_) | Walk::NeedFact(_) => Place::Unknown,
    }
}

/// One read acquisition must make for a unit's launch: the input as
/// named, and the path to read it at (resolved through links by the
/// facts), or the state it is already known to have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadReq {
    pub kind: InputKind,
    pub named: String,
    /// `Some`: read this path. `None`: record `state` without reading.
    pub at: Option<String>,
    pub state: ReadState,
}

/// What acquisition must gather next for one unit's launch.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaunchNeeds {
    /// Paths whose facts are needed and count toward acquisition's path
    /// limit: unit files, environment files, programs, interpreter
    /// scripts, working directories and mount sources.
    pub facts: Vec<String>,
    /// Paths whose facts are needed but do not count: path arguments,
    /// nested commands, and executed scripts' path words (at most
    /// [`SCRIPT_PATH_WORDS`] each).
    pub uncounted: Vec<String>,
    pub reads: Vec<ReadReq>,
    /// `EnvironmentFile=` glob directories to list: as written, and the
    /// path to list them at (`None`: they cannot be listed).
    pub lists: Vec<(String, Option<String>)>,
}

impl LaunchNeeds {
    pub fn is_empty(&self) -> bool {
        self.facts.is_empty()
            && self.uncounted.is_empty()
            && self.reads.is_empty()
            && self.lists.is_empty()
    }
}

/// What acquisition must gather next for a unit's evidence (review P135),
/// in stages: its unit files; then its environment files (a glob in the
/// last component listed first); then the facts of every path its launch
/// names, and the executed scripts outside the installation; then the
/// facts of the paths those scripts name. Every file is read at the path
/// the facts resolve it to, so a reported path under a link (`/lib` on a
/// merged-`/usr` host) is read where the link leads. Empty when the
/// evidence can be derived.
pub fn launch_needs(dirs: &[String], li: &LaunchInputs, facts: &[PathFact]) -> LaunchNeeds {
    let mut n = LaunchNeeds::default();
    let file = |named: &str, kind: InputKind, n: &mut LaunchNeeds| {
        if input(li, named, kind).is_some() {
            return;
        }
        let (at, state) = match walk(named, facts) {
            Walk::NeedFact(_) => {
                n.facts.push(named.to_owned());
                return;
            }
            Walk::Broken(_) => (None, ReadState::Unreadable),
            Walk::Done { end, .. } => match end.kind {
                PathKind::File => (Some(end.path), ReadState::Read),
                PathKind::Missing => (None, ReadState::Missing),
                // A masked unit's file is a link to `/dev/null`: empty.
                PathKind::Other if end.path == "/dev/null" => (None, ReadState::Read),
                _ => (None, ReadState::Unreadable),
            },
        };
        n.reads.push(ReadReq {
            kind,
            named: named.to_owned(),
            at,
            state,
        });
    };
    for (p, k) in unit_files(li) {
        file(p, k, &mut n);
    }
    if !n.is_empty() {
        return tidy_needs(n);
    }
    for r in &li.environment_files {
        if let Some((dir, _)) = glob_dir(&r.path)
            && !li.listings.iter().any(|(d, _)| d == dir)
        {
            match walk(dir, facts) {
                Walk::NeedFact(_) => n.facts.push(dir.to_owned()),
                Walk::Done { end, .. } if end.kind == PathKind::Dir => {
                    n.lists.push((dir.to_owned(), Some(end.path)));
                }
                _ => n.lists.push((dir.to_owned(), None)),
            }
            continue;
        }
        for p in env_file_paths(li, r) {
            file(&p, InputKind::Environment, &mut n);
        }
    }
    if !n.is_empty() {
        return tidy_needs(n);
    }
    let l = launch(li);
    let need = |p: &str, counted: bool, n: &mut LaunchNeeds| {
        if let Walk::NeedFact(_) = walk(p, facts) {
            if counted {
                n.facts.push(p.to_owned());
            } else {
                n.uncounted.push(p.to_owned());
            }
        }
    };
    for p in l.strict.iter().chain(&l.mounts).chain(&l.wd) {
        need(p, true, &mut n);
    }
    for p in &l.loose {
        need(p, false, &mut n);
    }
    for s in &l.scripts {
        if let Place::Outside = place(s, dirs, facts)
            && let Walk::Done { end, .. } = walk(s, facts)
            && end.kind == PathKind::File
            && input(li, s, InputKind::Script).is_none()
        {
            n.reads.push(ReadReq {
                kind: InputKind::Script,
                named: s.clone(),
                at: Some(end.path),
                state: ReadState::Read,
            });
        }
    }
    if !n.is_empty() {
        return tidy_needs(n);
    }
    for s in &l.scripts {
        if let Some(t) = script_text(li, s) {
            for p in script_words(t) {
                need(&p, false, &mut n);
            }
        }
    }
    tidy_needs(n)
}

/// The paths of a unit in the roles that count toward acquisition's path
/// limit, whether or not their facts are already known (review P136-C7):
/// its unit files, its environment files (a glob's directory and the
/// matches listed), its programs and interpreter scripts, its working
/// directory and its mount sources.
pub fn counted_paths(li: &LaunchInputs) -> Vec<String> {
    let mut v: BTreeSet<String> = unit_files(li)
        .into_iter()
        .map(|(p, _)| p.to_owned())
        .collect();
    for r in &li.environment_files {
        if let Some((dir, _)) = glob_dir(&r.path) {
            v.insert(dir.to_owned());
        }
        v.extend(env_file_paths(li, r));
    }
    let l = launch(li);
    v.extend(l.strict);
    v.extend(l.mounts);
    v.extend(l.wd);
    v.into_iter().collect()
}

fn tidy_needs(mut n: LaunchNeeds) -> LaunchNeeds {
    n.facts.sort();
    n.facts.dedup();
    n.uncounted.sort();
    n.uncounted.dedup();
    n
}

/// A unit's evidence for the card's installation `dirs` (review P135).
/// A member when any of these holds:
///
/// 1. an Exec program, a path argument or an interpreter's script
///    resolves into the installation, through links;
/// 2. `WorkingDirectory=` lies in it;
/// 3. the fragment, a drop-in, a readable environment file or an executed
///    `#!` script names it as text, or a path such a script names (its
///    first [`SCRIPT_PATH_WORDS`]) resolves into it;
/// 4. a [`MOUNT_DIRECTIVES`] source lies in it or contains it.
///
/// Otherwise unresolved when a unit file systemd reports was not read, or
/// an Exec program, interpreter script or working directory cannot be
/// resolved; otherwise unrelated. An unreadable argument path or
/// environment file is no evidence either way.
pub fn unit_evidence(dirs: &[String], li: &LaunchInputs, facts: &[PathFact]) -> UnitEvidence {
    let l = launch(li);
    let member = |reason, path: String| UnitEvidence::new(reason, Some(path));
    if let Some(w) = &l.wd
        && let Place::Inside(p) = place(w, dirs, facts)
    {
        return member(UnitReason::WorkingDirectory, p);
    }
    for p in l.strict.iter().chain(&l.loose) {
        if let Place::Inside(q) = place(p, dirs, facts) {
            return member(UnitReason::ExecPath, q);
        }
    }
    for s in &l.mounts {
        // The source as written and as its links resolve (review
        // P136-C2), in either direction; `/` contains everything and says
        // nothing.
        // As written: in the installation or around it.
        let src = s.trim_end_matches('/');
        if !src.is_empty()
            && let Some(d) = dirs
                .iter()
                .find(|d| path_within(src, d) || path_within(d, src))
        {
            return member(UnitReason::MountSource, d.clone());
        }
        // Through links: any path the walk passes in the installation (a
        // link there), and the final target in it or around it (review
        // P137-C2); traversed ancestors are not "around" it.
        if let Place::Inside(q) = place(s, dirs, facts) {
            return member(UnitReason::MountSource, q);
        }
        if let Walk::Done { end, .. } = walk(s, facts)
            && end.kind != PathKind::Missing
        {
            let t = end.path.trim_end_matches('/');
            if !t.is_empty()
                && let Some(d) = dirs.iter().find(|d| path_within(d, t))
            {
                return member(UnitReason::MountSource, d.clone());
            }
        }
    }
    // Text that names the installation.
    let mut texts: Vec<&str> = unit_files(li)
        .into_iter()
        .filter_map(|(p, k)| read_text(li, p, k))
        .collect();
    texts.extend(
        li.files
            .iter()
            .filter(|f| f.kind == InputKind::Environment && f.state == ReadState::Read)
            .filter_map(|f| f.text.as_deref()),
    );
    let scripts: Vec<&str> = l
        .scripts
        .iter()
        .filter_map(|s| script_text(li, s))
        .collect();
    texts.extend(&scripts);
    texts.extend(li.environment.iter().map(String::as_str));
    texts.extend(li.exec.iter().flat_map(|c| &c.argv).map(String::as_str));
    for d in dirs {
        if texts.iter().any(|t| names_dir(t, d)) {
            return member(UnitReason::Mention, d.clone());
        }
    }
    for t in &scripts {
        for p in script_words(t) {
            if let Place::Inside(q) = place(&p, dirs, facts) {
                return member(UnitReason::ScriptPath, q);
            }
        }
    }
    // What leaves it unknown.
    if unit_files(li)
        .into_iter()
        .any(|(p, k)| input(li, p, k).is_none_or(|f| f.state != ReadState::Read))
    {
        return UnitEvidence::new(UnitReason::UnitFileUnreadable, None);
    }
    if l.strict
        .iter()
        .chain(&l.wd)
        .any(|p| matches!(place(p, dirs, facts), Place::Unknown))
    {
        return UnitEvidence::new(UnitReason::LaunchPathUnreadable, None);
    }
    UnitEvidence::new(UnitReason::NoEvidence, None)
}

/// One service of the item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberUnit {
    /// `system` or `user:<account>`.
    pub scope: String,
    pub name: String,
    pub runs: bool,
}

/// The item's services, in every manager the desk must inspect.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Members {
    pub all: Vec<MemberUnit>,
}

/// The managers whose services step 7 inspects (review P133-C3): the
/// system manager, and the user managers of the account the desk reads
/// as and of every enrolled account. Services of accounts that are not
/// enrolled are outside the desk's view (**honest limit**).
pub fn required_scopes(h: &HostFacts, e: &HostEnrolment) -> Option<Vec<String>> {
    let mut v = vec!["system".to_owned()];
    v.push(format!("user:{}", h.transport_account.as_ref()?));
    for a in &e.accounts {
        v.push(format!("user:{}", a.name));
    }
    v.dedup();
    let mut seen = BTreeSet::new();
    v.retain(|s| seen.insert(s.clone()));
    Some(v)
}

/// The item's services in every required manager (reviews P133-C2, C3,
/// P135). A unit counts when its apt packages define it (or its template),
/// or when acquisition found positive evidence that it uses the item's
/// installation ([`unit_evidence`]); an unresolved unit makes the item
/// monitor only, named with its fixed reason.
pub fn membership(
    m: &MachineSections,
    h: &HostFacts,
    e: &HostEnrolment,
) -> Result<Members, (&'static str, String)> {
    if matches!(m.update, Update::Container { .. }) || !e.capability.systemd {
        return Ok(Members::default());
    }
    let Some(scopes) = required_scopes(h, e) else {
        return Err(unavailable("transport account"));
    };
    let Some(services) = &h.services else {
        return Err(unavailable("service"));
    };
    let mut out = Members::default();
    let mut unresolved = Vec::new();
    for scope in &scopes {
        let Some(sf) = services.iter().find(|s| &s.scope == scope) else {
            return Err((
                class::FACTS_UNAVAILABLE,
                format!("monitor only: the services of {scope} cannot be inspected"),
            ));
        };
        if !sf.inspected || !sf.complete {
            return Err((
                class::FACTS_UNAVAILABLE,
                format!("monitor only: the services of {scope} cannot be inspected"),
            ));
        }
        for u in &sf.units {
            let member = if let Update::Apt { packages } = &m.update {
                let Some(pu) = h.package_units.as_ref() else {
                    return Err(unavailable("package unit"));
                };
                let template = u
                    .name
                    .split_once('@')
                    .map(|(pre, _)| format!("{pre}@.service"));
                pu.iter()
                    .filter(|x| packages.contains(&x.package))
                    .flat_map(|x| &x.defines)
                    .any(|d| *d == u.name || Some(d) == template.as_ref())
            } else {
                // Derived at acquisition (review P135); the reason is a
                // fixed code, never a value read from the host.
                let Some(ev) = &u.evidence else {
                    return Err(unavailable("service evidence"));
                };
                match ev.class {
                    UnitClass::Member => true,
                    UnitClass::Unrelated => false,
                    UnitClass::Unresolved => {
                        unresolved.push(format!("{scope}:{} ({})", u.name, ev.reason.as_str()));
                        false
                    }
                }
            };
            if member {
                out.all.push(MemberUnit {
                    scope: scope.clone(),
                    name: u.name.clone(),
                    runs: u.runs(),
                });
            }
        }
    }
    if !unresolved.is_empty() {
        return Err((
            class::SERVICE_UNRESOLVED,
            format!(
                "monitor only: cannot tell whether these services run from the item: {}",
                unresolved.join(", ")
            ),
        ));
    }
    Ok(out)
}

/// Whether `u` is reported masked (`LoadState=masked`): its unit file is
/// a link to `/dev/null` or empty, so it loads nothing and no job can
/// start it. The same test as the wrapper's live check (`show::loads`).
/// Step 7 uses it only for a subject on the 14.13 list (review P240-C1).
fn masked(u: &UnitFact) -> bool {
    u.load_state == "masked"
}

/// Whether `u`, read as one of the units the item's packages ship, is one
/// of systemd's own shutdown or special-boot units in its passive
/// exemption (DESIGN 14.13): by any of its names, its unit file owned by
/// the `systemd` package and unmodified, and no drop-in. A drop-in may
/// change an action or add a dependency, and `systemctl show` cannot say
/// which, so any drop-in ends the exemption (**designer's call**).
fn exempt_subject(u: &UnitFact, h: &HostFacts) -> Result<bool, (&'static str, String)> {
    if !u.special() {
        return Ok(false);
    }
    if !u.drop_in_paths.is_empty() {
        return Ok(false);
    }
    let Some(frag) = &u.fragment_path else {
        return Ok(false);
    };
    // Never exempt outside systemd's standard unit directories.
    if frag == OUTSIDE_UNIT_DIRS {
        return Ok(false);
    }
    let Some(own) = owners(h, frag) else {
        return Err(unavailable("unit file ownership"));
    };
    if own != ["systemd"] {
        return Ok(false);
    }
    let Some(modified) = &h.systemd_modified else {
        return Err(unavailable("systemd package verification"));
    };
    let alias = usr_alias(frag);
    Ok(!modified
        .iter()
        .any(|p| p == frag || alias.as_deref() == Some(p.as_str())))
}

fn reboot(
    c: &Ctx,
    h: &HostFacts,
    ms: &Result<Members, (&'static str, String)>,
    account: Option<&ItemAccount>,
) -> Answer {
    let m = c.m();
    let ms = ms.as_ref().map_err(Clone::clone)?;
    let Some(subjects) = subjects(m, h, ms, account) else {
        return Err(unavailable("package unit"));
    };
    if subjects.is_empty() {
        return Ok(());
    }
    let Some(units) = &h.units else {
        return Err(unavailable("unit"));
    };
    if !units.complete {
        return Err(unavailable("unit (closure incomplete)"));
    }
    let mut queue: VecDeque<(String, bool)> = VecDeque::new();
    for s in &subjects {
        let health = m.health.unit.as_deref() == Some(s.as_str());
        let Some(u) = unit_fact(units, s) else {
            return Err(unavailable("unit"));
        };
        // A masked subject named on the 14.13 list is passive, as the stock
        // exempt case (owner decision 54): a masked unit loads nothing and
        // can never start. Only by the name it is asked by, never by a
        // `Names=` entry, and never for another unit: these facts come
        // through the control account (review P240-C1), so a forged
        // `LoadState` may gain no more than the exemption a listed unit
        // already has. Never the health unit; as a dependency a name is
        // still judged.
        if !health && special_unit(s) && masked(u) {
            continue;
        }
        // Exempt only as a subject the packages ship, never as the
        // health unit (step 7 refuses it there by name).
        if !health && exempt_subject(u, h)? {
            continue;
        }
        queue.push_back((s.clone(), true));
    }
    let mut seen: BTreeSet<String> = BTreeSet::new();
    while let Some((name, subject)) = queue.pop_front() {
        if !seen.insert(name.clone()) {
            continue;
        }
        if seen.len() > MAX_UNITS {
            return Err(unavailable("unit (too many dependencies)"));
        }
        if REBOOT_TARGETS.contains(&name.as_str()) || special_unit(&name) {
            let role = if subject { "" } else { " as a dependency" };
            return Err((
                class::REBOOT,
                format!(
                    "monitor only: a service of this item can reboot the host (it pulls in \
                     {name}{role})"
                ),
            ));
        }
        let Some(u) = unit_fact(units, &name) else {
            return Err(unavailable("unit"));
        };
        if let Some(t) = u
            .names
            .iter()
            .find(|n| REBOOT_TARGETS.contains(&n.as_str()))
        {
            return Err((
                class::REBOOT,
                format!("monitor only: a service of this item can reboot the host ({name} is {t})"),
            ));
        }
        // systemd's shutdown and special-boot units, under any name, are
        // exempt only as subjects the packages ship, and those were skipped
        // above; anywhere else they count as unsafe (DESIGN 14.13, review
        // P132-C2).
        if let Some(sp) = u.all_names().find(|n| special_unit(n)) {
            let role = if subject { "" } else { "a dependency, " };
            return Err((
                class::REBOOT,
                format!(
                    "monitor only: a service of this item can reboot the host ({role}{name} is \
                     systemd's {sp})"
                ),
            ));
        }
        if let Some((prop, v)) = u.actions().first() {
            let role = if subject { "" } else { "a dependency, " };
            return Err((
                class::REBOOT,
                format!(
                    "monitor only: a service of this item can reboot the host ({role}{name} has \
                     {prop}={v})"
                ),
            ));
        }
        for d in u.dependencies() {
            queue.push_back((d.clone(), false));
        }
    }
    Ok(())
}

/// An item that runs a service needs a health unit (DESIGN 14.2
/// *health*): a member service, in any inspected manager, that runs or is
/// enabled, other than systemd's own special units, makes a card without
/// `health.unit` monitor only, with the reason returned to Pi (review
/// P132-C3).
fn service_health(c: &Ctx, ms: &Result<Members, (&'static str, String)>) -> Answer {
    let ms = ms.as_ref().map_err(Clone::clone)?;
    if c.m().health.unit.is_some() {
        return Ok(());
    }
    if let Some(u) = ms.all.iter().find(|u| u.runs && !special_unit(&u.name)) {
        return Err((
            class::SERVICE_NEEDS_HEALTH,
            format!(
                "monitor only: this item runs {} ({}); name it as health.unit so the update is \
                 checked by its service, not by its version alone",
                u.name, u.scope
            ),
        ));
    }
    Ok(())
}

/// The last control-group component that names a unit `unit`.
fn cgroup_has_unit(cgroup: &str, unit: &str) -> bool {
    cgroup.split('/').any(|comp| comp == unit)
}

/// Whether a process of `unit`'s control group listens on TCP `port`, by
/// `l`: step 7's port rule, and the run's verification of a user-level
/// health unit by the account's own read (audit A-M6), so the two judge
/// the same facts the same way.
pub fn unit_listens(l: &ListenerFacts, unit: &str, port: u16) -> bool {
    l.listeners
        .iter()
        .filter(|x| x.protocol == "tcp" && x.port == port)
        .flat_map(|x| &x.pids)
        .any(|pid| {
            l.cgroups
                .iter()
                .any(|g| g.pid == *pid && cgroup_has_unit(&g.cgroup, unit))
        })
}

fn port(c: &Ctx, h: &HostFacts, account: Option<&ItemAccount>) -> Answer {
    let m = c.m();
    let (Some(http), Some(unit)) = (&m.health.http, &m.health.unit) else {
        return Ok(());
    };
    let Some(account) = account else {
        return Err(unavailable("listening port"));
    };
    let Some(l) = &h.listeners else {
        return Err(match account {
            ItemAccount::Root(_) => unavailable("listening port (the wrapper's service status)"),
            ItemAccount::User(_) => unavailable("listening port"),
        });
    };
    let want_source = match account {
        ItemAccount::Root(_) => "wrapper",
        ItemAccount::User(_) => "account",
    };
    let same_account = match account {
        ItemAccount::Root(_) => true,
        ItemAccount::User(n) => {
            if h.transport_account.as_deref() == Some(n.as_str()) {
                l.account.is_none()
            } else {
                l.account.as_deref() == Some(n.as_str()) && reads_as(h, n)
            }
        }
    };
    if l.source != want_source || !same_account {
        return Err(unavailable("listening port"));
    }
    if unit_listens(l, unit, http.port) {
        Ok(())
    } else {
        Err((
            class::PORT,
            format!(
                "monitor only: no process of {unit}'s control group listens on TCP port {}",
                http.port
            ),
        ))
    }
}

/// The destination address the health fetch would use, as an IP address.
fn destination_ip(e: &HostEnrolment) -> Option<IpAddr> {
    match &e.destination {
        Destination::Local => Some(IpAddr::from([127, 0, 0, 1])),
        Destination::Ssh { address, .. } => address.parse().ok(),
    }
}

/// Whether a published binding covers `dest`: TCP, and its host address
/// is the destination or the wildcard of the same family (DESIGN 14.13).
pub fn binding_covers(b: &Binding, port: u16, dest: IpAddr) -> bool {
    if b.protocol != "tcp" || b.host_port != port {
        return false;
    }
    let Ok(ip) = b.host_ip.parse::<IpAddr>() else {
        return false;
    };
    let same_family = ip.is_ipv4() == dest.is_ipv4();
    same_family && (ip == dest || ip.is_unspecified())
}

fn container(c: &Ctx, h: &HostFacts, e: &HostEnrolment, services: &[String]) -> Answer {
    let Some(cf) = &h.compose else {
        return Err((
            class::CONTAINER_FACTS,
            "monitor only: container facts not available".into(),
        ));
    };
    if !cf.file_root_owned {
        return Err((
            class::CONTAINER,
            "monitor only: the compose file is not root-owned, so the containers are not \
             managed by a root-owned compose file"
                .into(),
        ));
    }
    if !cf.pull_never {
        return Err((
            class::CONTAINER,
            "monitor only: this Compose has no `up --pull never`, so a restore could not be held \
             to the kept image"
                .into(),
        ));
    }
    for s in services {
        let Some(svc) = cf.services.iter().find(|x| &x.name == s) else {
            return Err((
                class::CONTAINER,
                format!(
                    "monitor only: service {s:?} is not in the effective compose configuration"
                ),
            ));
        };
        if svc.build {
            return Err((
                class::CONTAINER,
                format!(
                    "monitor only: service {s:?} builds its image locally (build:), so its \
                     restore could not be held to the kept image"
                ),
            ));
        }
        let want = svc.expected_replicas();
        let have = u32::try_from(svc.containers.len()).unwrap_or(u32::MAX);
        if have != want {
            return Err((
                class::CONTAINER,
                format!(
                    "monitor only: service {s:?} has {have} containers; its effective \
                     configuration expects {want}"
                ),
            ));
        }
    }
    if let Some(http) = &c.m().health.http {
        let Some(dest) = destination_ip(e) else {
            return Err((
                class::CONTAINER,
                "monitor only: the host's destination is a name, so no binding can be shown to \
                 cover it"
                    .into(),
            ));
        };
        let covered = cf
            .services
            .iter()
            .filter(|s| services.contains(&s.name))
            .flat_map(|s| &s.containers)
            .flat_map(|ct| &ct.bindings)
            .any(|b| binding_covers(b, http.port, dest));
        if !covered {
            return Err((
                class::CONTAINER,
                format!(
                    "monitor only: no service of the card publishes TCP port {} on {dest} or the \
                     wildcard of its family",
                    http.port
                ),
            ));
        }
    }
    Ok(())
}

/// The `.deb` name a version has in apt's cache: an epoch's `:` is
/// written `%3a`.
pub fn deb_cache_name(package: &str, version: &str, arch: &str) -> String {
    format!("{package}_{}_{arch}.deb", version.replace(':', "%3a"))
}

/// Whether `dpkg-repack` is an executable regular file on [`REPACK_PATH`]
/// with root-owned, non-writable directories above it, from the path
/// facts read now. `None`: not read.
pub fn repack_present(h: &HostFacts) -> Option<bool> {
    let facts = h.paths.as_ref()?;
    let search: Vec<String> = REPACK_PATH.iter().map(|d| (*d).to_owned()).collect();
    match find_program(&search, "dpkg-repack", facts, &|u| u == 0) {
        ProgramSearch::Found(_) => Some(true),
        ProgramSearch::NeedFact(_) => None,
        ProgramSearch::NotFound | ProgramSearch::Unsafe(_) | ProgramSearch::Broken(_) => {
            Some(false)
        }
    }
}

fn restore(c: &Ctx, h: &HostFacts, _e: &HostEnrolment) -> Answer {
    let m = c.m();
    match &m.update {
        Update::Apt { packages } => {
            let Some(pk) = &h.packages else {
                return Err(unavailable("package"));
            };
            let Some(facts) = &h.apt_restore else {
                return Err(unavailable("restore material"));
            };
            for p in packages {
                let Some(installed) = pk.iter().find(|f| &f.name == p) else {
                    return Err(unavailable("package"));
                };
                let Some(version) = installed.version.as_deref().filter(|_| installed.installed)
                else {
                    // Not installed: identity already says so.
                    continue;
                };
                let saved = h
                    .saved_debs
                    .as_ref()
                    .is_some_and(|s| s.iter().any(|d| &d.package == p && d.version == version));
                if saved {
                    continue;
                }
                let Some(f) = facts
                    .iter()
                    .find(|f| &f.package == p && f.version == version)
                else {
                    return Err(unavailable("restore material"));
                };
                if f.in_cache || f.in_repository {
                    continue;
                }
                // Only what was read now counts: a failed read is unknown,
                // never an earlier positive capability (review P132-C7).
                let Some(repack) = repack_present(h) else {
                    return Err(unavailable("dpkg-repack"));
                };
                match &f.missing_files {
                    _ if !repack => {
                        return Err((
                            class::RESTORE,
                            format!(
                                "monitor only: previous package version not downloadable: \
                                 the installed version of {p} is not saved, cached or offered \
                                 by a configured repository, and dpkg-repack is not installed"
                            ),
                        ));
                    }
                    None => return Err(unavailable("package verification")),
                    Some(missing) if missing.is_empty() => {}
                    Some(missing) => {
                        return Err((
                            class::RESTORE,
                            format!(
                                "monitor only: the installed version of {p} cannot be rebuilt: {} of its files \
                                 are missing (first {})",
                                missing.len(),
                                missing[0]
                            ),
                        ));
                    }
                }
            }
            Ok(())
        }
        // The compose check holds the restore of a container item.
        Update::Container { .. } => Ok(()),
        // npm, pip, brew, self_update and script: their directories, which
        // the identity check found.
        _ => Ok(()),
    }
}

/// A host-facts answer for a scheduled check: the latest restore-material
/// answer of an apt card, from its step 7 checks.
pub fn restore_answer(r: &CheckResult) -> Option<&SubCheck> {
    r.steps
        .iter()
        .find(|s| s.step == 7)?
        .checks
        .iter()
        .find(|c| c.name == RESTORE_CHECK)
}

// ---------------------------------------------------------------------------
// Attempts and cards from the assistant

/// The attempt key of a card (DESIGN 14.2 *Attempts*): the item's key
/// when its `[update]` section parses, else one key per host for every
/// card the checker cannot identify (**designer's call**: a card that
/// names no item still counts against the session).
pub fn attempt_key(host: &str, card: &str) -> String {
    let update = card
        .parse::<toml::Table>()
        .ok()
        .and_then(|t| t.get("update").and_then(toml::Value::as_table).cloned())
        .and_then(|t| Update::from_table(t).ok());
    match update {
        Some(u) => machine::ItemIdentity::new(host, &u).key(),
        None => format!("unidentified:{host}"),
    }
}

/// JSON to TOML; `null` members are dropped.
pub fn json_to_toml(v: &serde_json::Value) -> Option<toml::Value> {
    use serde_json::Value;
    Some(match v {
        Value::Null => return None,
        Value::Bool(b) => toml::Value::Boolean(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => toml::Value::Integer(i),
            None => toml::Value::Float(n.as_f64()?),
        },
        Value::String(s) => toml::Value::String(s.clone()),
        Value::Array(a) => toml::Value::Array(a.iter().filter_map(json_to_toml).collect()),
        Value::Object(o) => toml::Value::Table(
            o.iter()
                .filter_map(|(k, v)| json_to_toml(v).map(|t| (k.clone(), t)))
                .collect(),
        ),
    })
}

/// The five machine sections a version-2 suggestion carries.
pub const CARD_SECTIONS: [&str; 5] = machine::V2_SECTIONS;

/// The record document of a version-2 card from the assistant: kind
/// `app`, the five machine sections from `sections`, `[about]`, and every
/// section labelled `assistant` from `at` with its evidence (3.6). Any
/// other key in `sections` is refused.
pub fn assistant_card(
    record_id: &str,
    name: &str,
    host: &str,
    sections: &serde_json::Map<String, serde_json::Value>,
    about: Option<&crate::card::About>,
    evidence: &[String],
    at: chrono::DateTime<chrono::Utc>,
) -> Result<String, String> {
    if let Some(k) = sections
        .keys()
        .find(|k| !CARD_SECTIONS.contains(&k.as_str()))
    {
        return Err(format!(
            "card has unknown section {k:?}: use installed, upstream, update, health and backup"
        ));
    }
    let mut t = toml::Table::new();
    t.insert("id".into(), record_id.into());
    t.insert("name".into(), name.into());
    t.insert("kind".into(), "app".into());
    t.insert("host".into(), host.into());
    t.insert("card_version".into(), machine::CARD_VERSION.into());
    let mut present = Vec::new();
    for s in CARD_SECTIONS {
        match sections.get(s).and_then(json_to_toml) {
            Some(toml::Value::Table(tt)) => {
                t.insert(s.into(), tt.into());
                present.push(s);
            }
            Some(_) => return Err(format!("card section {s} must be an object")),
            None => {}
        }
    }
    if let Some(a) = about {
        t.insert("about".into(), a.to_table().into());
        present.push("about");
    }
    let mut prov = toml::Table::new();
    for s in present {
        let mut e = crate::card::SectionProvenance::new(crate::card::Source::Assistant, at);
        e.evidence = evidence.to_vec();
        prov.insert(s.into(), e.to_table().into());
    }
    if !prov.is_empty() {
        t.insert("provenance".into(), prov.into());
    }
    toml::to_string(&t).map_err(|e| e.to_string())
}

/// The SHA-256 of a card's canonical form (the record as the catalog
/// writes it), or of its text when it does not parse: what a stored run
/// checked, compared with the current card before its answer is shown
/// (review P132-C6).
pub fn card_sha256(card: &str) -> String {
    use sha2::{Digest, Sha256};
    let canonical = Catalog::parse_record(card, &ProbeRegistry::builtin())
        .map(|r| r.to_toml())
        .unwrap_or_else(|_| card.to_owned());
    Sha256::digest(canonical.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
