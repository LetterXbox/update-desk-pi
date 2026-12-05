//! What a version-2 card's row shows before the click, and whether it
//! offers **Update** (DESIGN 14.1 items 2 and 3; PLAN Task 27b).
//!
//! [`evaluate`] is a pure function of the card, the host's current
//! enrolment revision, the checker run the row's answer comes from (the
//! one [Task 25's rule](crate::checker) shows: this card, this enrolment
//! revision, these host settings, saved or a scheduled re-check) and the
//! two observations that run recorded. The Inventory row renders it, and
//! the click transaction evaluates it again under the click's own clock
//! before it writes a snapshot, so both decide with this one function.
//!
//! [`observations_of`] is how a checker run's two reads become
//! observations (PLAN Task 27b, box 4).

use chrono::{DateTime, Duration, Utc};

use crate::catalog::Record;
use crate::checker::{
    CheckInput, CheckResult, Evidence, InstalledOutcome, ItemAccount, UpstreamOutcome, class,
    item_account,
};
use crate::click::{self, ClickItem, ObservedVersion};
use crate::enrolment::{Destination, HostEnrolment, WrapperInstall};
use crate::evidence::{Axis, NewObservation, ObsState, Observation};
use crate::machine::{MachineSections, Update};
use crate::reliability;
use crate::status::Freshness;
use crate::version;

/// The error class of an installed observation whose item the reader
/// found not installed (**designer's call**: no observation state says
/// *not installed*, so it is `unknown` with this class).
pub const NOT_INSTALLED: &str = "not_installed";

/// An item not started this long after its click ends *expired, not
/// started* (DESIGN 14.1 item 6, a designer's call there). Task 28's
/// executor applies it; the batch page states it.
pub fn expiry() -> Duration {
    Duration::hours(6)
}

/// The installed and upstream observations of a checker run's reads, as
/// the run's evidence holds them, finished at `at`. An axis the run did
/// not read gives none. The upstream observation's version is the newest
/// release the card's channel and pin allow: the target (14.1 item 2).
pub fn observations_of(
    record_id: &str,
    m: &MachineSections,
    ev: &Evidence,
    at: DateTime<Utc>,
) -> Vec<NewObservation> {
    let mut out = Vec::new();
    if let Some(r) = &ev.installed {
        let (state, version, class) = match &r.outcome {
            // A value that does not parse under the card's scheme is not a
            // version, and is never shown as one (owner decision 53).
            InstalledOutcome::Version { version }
                if crate::version::validate(m.upstream.scheme, version).is_err() =>
            {
                (
                    ObsState::Unknown,
                    None,
                    Some(crate::checker::class::INSTALLED_UNPARSED.to_owned()),
                )
            }
            InstalledOutcome::Version { version } => (ObsState::Verified, Some(version), None),
            InstalledOutcome::NotInstalled => {
                (ObsState::Unknown, None, Some(NOT_INSTALLED.to_owned()))
            }
            InstalledOutcome::Failed { class } => (ObsState::Unknown, None, Some(class.clone())),
        };
        let mut o = NewObservation::new(record_id, Axis::Installed, state, at);
        o.adapter = m.installed.name().to_owned();
        o.target.clone_from(&r.target);
        o.parsed_version = version.cloned();
        o.error_class = class;
        out.push(o);
    }
    if let Some(r) = &ev.upstream {
        let (state, version, class) = match &r.outcome {
            UpstreamOutcome::Fetched { eligible, .. } => {
                (ObsState::Fetched, eligible.clone(), None)
            }
            UpstreamOutcome::Failed { class } => (ObsState::FetchFailed, None, Some(class.clone())),
        };
        let mut o = NewObservation::new(record_id, Axis::Upstream, state, at);
        o.adapter.clone_from(&r.adapter);
        o.target.clone_from(&r.target);
        o.parsed_version = version;
        o.error_class = class;
        out.push(o);
    }
    out
}

/// The checker run a row's answer comes from, and its observations.
#[derive(Debug, Clone, Copy)]
pub struct RunFacts<'a> {
    /// The run's recorded state (`accepted`, `monitor_only`, `failed`).
    pub state: &'a str,
    /// Its stored result, if it parses.
    pub result: Option<&'a CheckResult>,
    /// Its stored input, if it parses.
    pub input: Option<&'a CheckInput>,
    /// The observations it recorded, after any adoption of the state
    /// directory (DESIGN 5.7).
    pub installed: Option<&'a Observation>,
    pub upstream: Option<&'a Observation>,
}

/// What [`evaluate`] reads.
#[derive(Debug, Clone, Copy)]
pub struct RowInputs<'a> {
    pub record: &'a Record,
    /// The record is in the saved scope (DESIGN 3.4).
    pub in_scope: bool,
    /// The host's current enrolment revision.
    pub enrolment: Option<(i64, &'a HostEnrolment)>,
    /// Whether the host is the desk's own machine (DESIGN 15.2.4), its
    /// recorded machine id against the desk's own.
    pub desk_machine: crate::identity::DeskMachine,
    pub run: Option<RunFacts<'a>>,
    /// The record's live approvals (DESIGN 15.2.3), each still to bind the
    /// record as the row sees it.
    pub approvals: &'a [crate::approval::Approval],
    /// Read immediately before the decision.
    pub now: DateTime<Utc>,
    pub fresh: Freshness,
}

/// One observation as the row shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservedFact {
    pub observation: i64,
    pub state: ObsState,
    pub version: Option<String>,
    pub at: DateTime<Utc>,
}

/// What the click would fix for this item, apart from its ids: everything
/// [`ClickItem`] holds that the row decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Basis {
    pub item_key: String,
    pub enrolment_rev: i64,
    pub destination: Destination,
    pub host_key: Option<String>,
    pub account: String,
    pub login_key_id: String,
    pub card_sha256: String,
    pub installed: ObservedVersion,
    pub upstream: ObservedVersion,
    pub target_version: String,
    pub wrapper: Option<WrapperInstall>,
    /// An apt item's candidates' origins, every one established (PLAN Task
    /// 33 Batch 1).
    pub apt_origins: Vec<click::AptOrigin>,
    /// An account npm item's established origin (PLAN Task 33 Batch 5).
    pub npm_origin: Option<crate::npm_origin::NpmOrigin>,
    /// The approval of the card's `command` check, frozen with the click.
    pub command_approval: Option<crate::approval::Frozen>,
}

impl Basis {
    /// The snapshot item for record `record_id` in catalog revision
    /// `catalog_rev`.
    pub fn item(
        &self,
        item_id: &str,
        host_id: &str,
        record_id: &str,
        catalog_rev: i64,
    ) -> ClickItem {
        ClickItem {
            item_id: item_id.to_owned(),
            item_key: self.item_key.clone(),
            host_id: host_id.to_owned(),
            enrolment_rev: self.enrolment_rev,
            destination: self.destination.clone(),
            host_key: self.host_key.clone(),
            account: self.account.clone(),
            login_key_id: self.login_key_id.clone(),
            record_id: record_id.to_owned(),
            catalog_rev,
            card_sha256: self.card_sha256.clone(),
            installed: self.installed.clone(),
            upstream: self.upstream.clone(),
            target_version: self.target_version.clone(),
            wrapper: self.wrapper.clone(),
            user_files_on_network: false,
            apt_origins: self.apt_origins.clone(),
            npm_origin: self.npm_origin.clone(),
            command_approval: self.command_approval.clone(),
            system: None,
        }
    }
}

/// What the row offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Control {
    /// **Update**, with what the click would fix.
    Update(Box<Basis>),
    /// The evidence is missing, stale or not comparable: **Re-check**
    /// instead (14.1 item 2, as 4.3 gate 1).
    Recheck(String),
    /// No control, and why: the desk cannot perform or undo the update
    /// (14.3), or there is nothing to update.
    Nothing(String),
}

/// A row's facts (14.1 item 2) and its control.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateRow {
    pub host: String,
    /// The account the update runs as, when the run's facts establish it.
    pub account: Option<String>,
    /// Whether root actions are needed, through the host's wrapper.
    pub root_actions: Option<bool>,
    /// The update method, in one line.
    pub method: String,
    /// What a restore would put back.
    pub restore: String,
    pub installed: Option<ObservedFact>,
    /// The upstream observation; its version is the target.
    pub upstream: Option<ObservedFact>,
    pub control: Control,
    /// The installed version is the target or newer: nothing to update.
    pub up_to_date: bool,
}

/// Why an item that is up to date has no Update control.
pub const UP_TO_DATE: &str = "Up to date: no newer version in the card's channel and pin.";

/// Why a row whose method Stage 1 does not perform has no Update control
/// (PLAN Task 33 Batch 1; DESIGN 15.5 *Applicability gates*). `POST
/// /updates` refuses it with the same words, since the click decides with
/// [`evaluate`] again.
pub const NOT_AVAILABLE_YET: &str =
    "Not available: the desk performs only apt and account npm updates.";

/// Why an apt row whose candidates' origins were not read offers Re-check
/// (PLAN Task 33 Batch 1).
pub const ORIGIN_NOT_READ: &str = "The candidates' origins were not read: Re-check reads them \
                                   through the host's wrapper.";

fn list(v: &[String]) -> String {
    v.join(", ")
}

/// The update method in one line, from the card (14.1 item 2). The health
/// unit is named, since the run checks it (**designer's call**: the card
/// does not say whether the update restarts it, so the line says what it
/// knows).
pub fn method_text(m: &MachineSections) -> String {
    let mut s = match &m.update {
        Update::Apt { packages } if packages.len() == 1 => format!("apt package {}", packages[0]),
        Update::Apt { packages } => format!("apt packages {}", list(packages)),
        Update::Npm { package, prefix } => format!("npm package {package} in {prefix}"),
        Update::Pip { package, venv } => format!("pip package {package} in the venv {venv}"),
        Update::Brew { formula } => format!("Homebrew formula {formula}"),
        Update::Container {
            compose_file,
            services,
        } => format!("compose services {} of {compose_file}", list(services)),
        Update::SelfUpdate { install_root } => format!("self-updating app in {install_root}"),
        Update::Script { install_root } => format!("update script in {install_root}"),
    };
    if let Some(u) = &m.health.unit {
        s.push_str(&format!(", health unit {u}"));
    }
    s
}

/// What a restore would put back (14.5 *Restore material, by kind*, and
/// the card's backup paths).
pub fn restore_text(m: &MachineSections) -> String {
    let kind = match &m.update {
        Update::Apt { .. } => "the previous package files",
        Update::Npm { .. } => "the package's directory and its bin links",
        Update::Pip { .. } => "the venv",
        Update::Brew { .. } => "the previous kegs and their opt links",
        Update::Container { .. } => "the compose file, its env files and the previous images",
        Update::SelfUpdate { .. } | Update::Script { .. } => "the install root",
    };
    match m.backup.paths.len() {
        0 => kind.to_owned(),
        1 => format!("{kind} and 1 more path"),
        n => format!("{kind} and {n} more paths"),
    }
}

/// An age, coarsely: `less than a minute`, `5 minutes`, `3 hours`, `2 days`
/// (**designer's call**).
pub fn age_text(d: Duration) -> String {
    let unit = |n: i64, one: &str| {
        if n == 1 {
            format!("1 {one}")
        } else {
            format!("{n} {one}s")
        }
    };
    if d < Duration::zero() {
        "in the future".to_owned()
    } else if d < Duration::minutes(1) {
        "less than a minute".to_owned()
    } else if d < Duration::hours(1) {
        unit(d.num_minutes(), "minute")
    } else if d < Duration::days(2) {
        unit(d.num_hours(), "hour")
    } else {
        unit(d.num_days(), "day")
    }
}

fn fact(o: &Observation) -> ObservedFact {
    ObservedFact {
        observation: o.seq,
        state: o.obs.state,
        version: o.obs.parsed_version.clone(),
        at: o.obs.finished_at,
    }
}

/// The row's facts and control. A record that is not a version-2 card
/// offers nothing.
pub fn evaluate(i: &RowInputs<'_>) -> UpdateRow {
    let r = i.record;
    let mut row = UpdateRow {
        host: r.host.clone(),
        account: None,
        root_actions: None,
        method: String::new(),
        restore: String::new(),
        installed: None,
        upstream: None,
        control: Control::Nothing("Not a version-2 card.".to_owned()),
        up_to_date: false,
    };
    let Some(m) = &r.machine else {
        return row;
    };
    row.method = method_text(m);
    row.restore = restore_text(m);
    let run = i.run.as_ref();
    row.installed = run.and_then(|x| x.installed).map(fact);
    row.upstream = run.and_then(|x| x.upstream).map(fact);
    // The account, from the run's host facts under the current enrolment.
    let account = match (run.and_then(|x| x.input), i.enrolment) {
        (Some(input), Some((_, e))) => input
            .evidence
            .host
            .as_ref()
            .and_then(|h| item_account(m, h, e).ok()),
        _ => None,
    };
    if let Some(a) = &account {
        let (name, root) = match a {
            ItemAccount::Root(n) => (n, true),
            ItemAccount::User(n) => (n, false),
        };
        row.account = Some(name.clone());
        row.root_actions = Some(root);
    }
    row.control = control(i, m, run, account.as_ref());
    row.up_to_date = matches!(&row.control, Control::Nothing(s) if s == UP_TO_DATE);
    // Review P246-C2: an assistant card's value recorded under a checker
    // before the provenance rule is not shown; the evidence is kept.
    let author = run
        .and_then(|x| x.input)
        .map_or_else(|| crate::checker::Author::of(r), |i| i.authored_by);
    let checker = run
        .and_then(|x| x.result)
        .map_or("", |r| r.checker_version.as_str());
    if !crate::checker::installed_shown(author.as_str(), checker)
        && let Some(f) = row.installed.as_mut()
        && f.version.is_some()
    {
        f.version = Some(crate::checker::MASKED_INSTALLED.to_owned());
    }
    row
}

/// The checker's classes for evidence its run could not establish (reviews
/// P195-C3, P197-C1): the upstream read failed or timed out (step 3), the
/// installed reader failed (step 5), evidence a step needed was not
/// acquired, the installed version read does not parse under the card's
/// scheme (step 5), or the two versions read cannot be compared (step 6).
/// `upstream_no_version` is one of these only when the run's evidence does
/// not show a verified absence ([`no_kind`]). Every other class is about
/// the card, the method or the restore.
pub const EVIDENCE_FAILURES: [&str; 5] = [
    class::UPSTREAM_UNREADABLE,
    class::INSTALLED_UNREADABLE,
    class::NOT_ACQUIRED,
    class::INSTALLED_UNPARSED,
    class::NOT_COMPARABLE,
];

/// What a *No* verdict means for the row (reviews P195-C3, P197-C1, C2).
/// The Inventory row's control and Monitoring's explanation both come
/// from it, so the two pages say one thing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoKind {
    /// The run could not establish usable evidence: Re-check (14.1 item
    /// 2). The verdict stays *No*.
    Evidence,
    /// The upstream read succeeded, every release it listed parsed, and
    /// none is in the card's channel: nothing to update to, so no control.
    NoRelease,
    /// The desk has no way to perform or undo the update (14.3): no
    /// control, with Task 26's reason.
    Desk(reliability::NoUpdate),
    /// PLAN Task 33 Batch 3 (step 8): one of the card's checks failed, or
    /// its read found nothing, when the card was checked: Re-check once
    /// the item works again.
    Checks,
    /// PLAN Task 33 Batch 3 (step 8): the card has a command check, which
    /// never runs before the owner approves it (`approval`), or never
    /// runs at all, for an item that runs as root.
    Command { approval: bool },
    /// PLAN Task 33 Batch 6: the installed read was refused before it was
    /// sent (a program reader in system context, DESIGN 15.3; an install
    /// root whose account cannot be established, 15.2.4), with its fixed
    /// reason. `retry` when staging the account's helper, or a read that
    /// may succeed next time, can change it: Re-check; otherwise no
    /// control, since Re-check reads nothing new.
    Refused { why: &'static str, retry: bool },
}

/// Monitoring's explanation for a step-8 check that did not pass.
pub const CHECKS_TEXT: &str = "No Update control: the card's checks did not pass when it was \
                               checked. The reason is the item's health, not the update \
                               method; Re-check once it works again.";

/// Monitoring's explanation for a command check awaiting approval.
pub const APPROVAL_TEXT: &str = "Needs your approval: the card's command check runs only after \
                                 you approve it on the card; then Re-check runs it once. The \
                                 reason is the card, not the update method.";

/// Monitoring's explanation for a command check that can never run.
pub const COMMAND_AS_ROOT_TEXT: &str = "No Update control: the card's command check would run as \
                                        root, which it never does. The reason is the card, not \
                                        the update method.";

/// Monitoring's explanation for an evidence failure (review P197-C2).
pub const EVIDENCE_TEXT: &str = "No Update control: this check could not establish usable \
                                 evidence. The reason is the row's evidence, not the update \
                                 method; Re-check on the Inventory reads the evidence again.";

/// Monitoring's explanation for a verified absence of a release
/// (**designer's call**).
pub const NO_RELEASE_TEXT: &str = "No Update control: the upstream lists no release in the \
                                   card's channel, so there is nothing to update to. The \
                                   reason is the upstream, not the update method.";

impl NoKind {
    /// The explanation Monitoring shows. A desk failure keeps Task 26's.
    pub fn text(self) -> &'static str {
        match self {
            NoKind::Evidence => EVIDENCE_TEXT,
            NoKind::NoRelease => NO_RELEASE_TEXT,
            NoKind::Desk(n) => n.text(),
            NoKind::Checks => CHECKS_TEXT,
            NoKind::Command { approval: true } => APPROVAL_TEXT,
            NoKind::Command { approval: false } => COMMAND_AS_ROOT_TEXT,
            NoKind::Refused { why, .. } => why,
        }
    }
}

/// What the *No* verdict `v` means for a card with machine sections `m`,
/// whose run read `input`; `None` for *Yes*. Decided by the checker's
/// class and the run's structured evidence, never its text, and only for
/// a well-formed result: one that is not is a desk failure, as Task 26
/// has it.
///
/// `upstream_no_version` covers two cases. The run's upstream read
/// fetched releases, every one parsed under the card's scheme and none is
/// in its channel: a verified absence, [`NoKind::NoRelease`], and only
/// when the stored read says so consistently ([`verified_absence`]). A
/// value that does not parse (`unparsed` above 0, or a version that fails
/// the scheme), a read whose fields contradict each other, a digest read
/// that cannot tell an absence from several digests, or a run whose input
/// does not show the read: [`NoKind::Evidence`] (**designer's call**:
/// Re-check only reads, so the uncertain case offers it). An `opaque`
/// scheme never chooses a release, so it is the card: [`NoKind::Desk`].
pub fn no_kind(
    v: &reliability::Reliability,
    m: &MachineSections,
    input: Option<&CheckInput>,
) -> Option<NoKind> {
    let n = v.no_update?;
    let Some(f) = v.failed.as_ref().filter(|_| v.well_formed) else {
        return Some(NoKind::Desk(n));
    };
    let c = f.class.as_str();
    if let Some(InstalledOutcome::Failed { class: why }) = input
        .and_then(|i| i.evidence.installed.as_ref())
        .map(|r| &r.outcome)
        && c == class::INSTALLED_UNREADABLE
        && let Some(reason) = crate::checker::refused_read_reason(why)
    {
        let retry = [
            class::ACCOUNT_READER_UNSTAGED,
            class::ACCOUNT_HOMES_UNREAD,
            class::ACCOUNT_READER_FAILED,
            class::ACCOUNT_MACHINE,
            class::ACCOUNT_LOGIN_KEY,
        ]
        .contains(&why.as_str());
        return Some(NoKind::Refused { why: reason, retry });
    }
    if EVIDENCE_FAILURES.contains(&c) {
        return Some(NoKind::Evidence);
    }
    if c == class::CHECK_FAILS || c == class::CHECK_UNAVAILABLE {
        return Some(NoKind::Checks);
    }
    if c == class::NEEDS_APPROVAL || c == class::COMMAND_AS_ROOT {
        return Some(NoKind::Command {
            approval: c == class::NEEDS_APPROVAL,
        });
    }
    if c != class::UPSTREAM_NO_VERSION {
        return Some(NoKind::Desk(n));
    }
    if m.upstream.scheme == version::Scheme::Opaque {
        return Some(NoKind::Desk(n));
    }
    let read = input
        .and_then(|i| i.evidence.upstream.as_ref())
        .map(|u| &u.outcome);
    Some(match read {
        Some(o) if verified_absence(m.upstream.scheme, o) => NoKind::NoRelease,
        _ => NoKind::Evidence,
    })
}

/// Whether a stored upstream read shows, consistently, that the card's
/// channel holds no release (review P199-C1): fetched, with no version, no
/// eligible version and no release that failed to parse. Anything else is
/// not a verified absence: an eligible version without a version
/// contradicts the selector, which only narrows `version` by the pin.
///
/// Under `docker_digest` the selector ([`version::eligible`]) names a
/// channel's digest only when it holds exactly one, so two or more
/// distinct digests in the channel read the same as none, and the stored
/// read keeps only the number of releases listed, not how many were in
/// the channel. With fewer than two releases nothing can be ambiguous;
/// with two or more the read cannot tell an absence from an ambiguity,
/// so it is not verified (**designer's call**: Re-check only reads). The
/// production registry reader lists one digest, so this stays a
/// safeguard.
pub fn verified_absence(scheme: version::Scheme, read: &UpstreamOutcome) -> bool {
    let UpstreamOutcome::Fetched {
        version: None,
        eligible: None,
        releases,
        unparsed: 0,
    } = read
    else {
        return false;
    };
    scheme != version::Scheme::DockerDigest || *releases < 2
}

fn control(
    i: &RowInputs<'_>,
    m: &MachineSections,
    run: Option<&RunFacts<'_>>,
    account: Option<&ItemAccount>,
) -> Control {
    let nothing = |s: &str| Control::Nothing(s.to_owned());
    let recheck = |s: &str| Control::Recheck(s.to_owned());
    if !i.in_scope {
        return nothing("Not monitored: the record is not in the saved scope.");
    }
    let Some((enrolment_rev, e)) = i.enrolment else {
        return nothing("The host has no enrolment record yet: re-check the host.");
    };
    let Some(run) = run else {
        return recheck("Not checked for the current card and host settings.");
    };
    // DESIGN 15.2.4: an account the identity rule refuses is refused
    // whatever else the check found, before any approval is asked for.
    if let Some(Err(why)) = run
        .input
        .and_then(|i| i.evidence.host.as_ref())
        .and_then(|h| h.item_identity.as_ref())
    {
        return Control::Nothing(format!("Not available: {why}."));
    }
    let container = matches!(m.update, Update::Container { .. });
    let v = reliability::of_stored(run.state, run.result, container);
    if !v.yes {
        // Evidence the run could not establish (a read that failed, timed
        // out or was not made, or a value that does not parse or compare)
        // is evidence the next check can read again: Re-check (14.1 item
        // 2, Q1; reviews P195-C3, P197-C1). A verified absence of a
        // release, and a method or restore the desk does not have, give no
        // control (14.3).
        return match no_kind(&v, m, run.input) {
            Some(NoKind::Evidence) => Control::Recheck(format!(
                "{}. Re-check reads the evidence again.",
                v.summary()
            )),
            Some(NoKind::NoRelease) => Control::Nothing(format!(
                "{}. No release in the card's channel: nothing to update to.",
                v.summary()
            )),
            Some(NoKind::Desk(n)) => Control::Nothing(format!("{}. {}", v.summary(), n.text())),
            // PLAN Task 33 Batch 3: the item's health is evidence the next
            // check reads again.
            Some(NoKind::Checks) => Control::Recheck(format!(
                "{}. Re-check once the item works again.",
                v.summary()
            )),
            Some(k @ NoKind::Command { approval: true }) => match command_approved(i) {
                CommandApproved::ForObserved => Control::Recheck(COMMAND_APPROVED.to_owned()),
                CommandApproved::AccountUnread => {
                    Control::Recheck(COMMAND_ACCOUNT_UNREAD.to_owned())
                }
                CommandApproved::No => Control::Nothing(format!("{}. {}", v.summary(), k.text())),
            },
            Some(k @ NoKind::Command { .. }) => {
                Control::Nothing(format!("{}. {}", v.summary(), k.text()))
            }
            Some(NoKind::Refused { why, retry: false }) => {
                Control::Nothing(format!("Not available: {why}."))
            }
            Some(NoKind::Refused { why, retry: true }) => Control::Recheck(format!(
                "Not available yet: {why}. Re-check once it is resolved."
            )),
            None => Control::Nothing(v.summary()),
        };
    }
    let (Some(inst), Some(up)) = (run.installed, run.upstream) else {
        return recheck("The latest check recorded no installed or upstream reading.");
    };
    for o in [inst, up] {
        let age = i.now - o.obs.finished_at;
        if age < Duration::zero() {
            return recheck("The evidence was recorded in the future: check the clocks.");
        }
        if age > i.fresh.approval {
            return Control::Recheck(format!(
                "The evidence is older than {} hours.",
                i.fresh.approval.num_hours()
            ));
        }
    }
    let installed = match (inst.obs.state, &inst.obs.parsed_version) {
        (ObsState::Verified, Some(v)) => v,
        _ if inst.obs.error_class.as_deref() == Some(NOT_INSTALLED) => {
            return nothing("Not installed on the host.");
        }
        _ => return recheck("The installed version could not be read."),
    };
    let target = match (up.obs.state, &up.obs.parsed_version) {
        (ObsState::Fetched, Some(v)) => v,
        (ObsState::Fetched, None) => {
            return nothing("No release in the card's channel and pin.");
        }
        _ => return recheck("The upstream version could not be read."),
    };
    let scheme = m.upstream.scheme;
    match version::compare(scheme, installed, target) {
        Ok(std::cmp::Ordering::Less) => {}
        Ok(_) => return nothing(UP_TO_DATE),
        // A digest differs from the target: the update is to the target.
        Err(version::VersionError::Unordered) if !scheme.is_ordered() => {}
        Err(e) => return Control::Recheck(format!("The versions are not comparable: {e}.")),
    }
    // PLAN Task 33 Batch 1 (DESIGN 15.5): only the methods the desk
    // performs; a run does not go further than its click.
    let packages = match &m.update {
        Update::Apt { packages } => Some(packages),
        Update::Npm { .. } => None,
        _ => return nothing(NOT_AVAILABLE_YET),
    };
    let Some(account) = account else {
        return recheck("The latest check did not establish the item's account.");
    };
    let name = match account {
        ItemAccount::Root(n) | ItemAccount::User(n) => n,
    };
    let Some(enrolled) = e.account(name) else {
        return nothing("The item's account is not enrolled on the host.");
    };
    if matches!(account, ItemAccount::User(_)) {
        let machine = match e.destination {
            Destination::Local => crate::identity::DeskMachine::Same,
            Destination::Ssh { .. } => i.desk_machine,
        };
        match machine {
            crate::identity::DeskMachine::Different => {}
            crate::identity::DeskMachine::Same => return nothing(LOCAL_ACCOUNT),
            crate::identity::DeskMachine::Unknown => return nothing(MACHINE_UNKNOWN),
        }
    }
    // Root actions go only through a wrapper that is the desk's trusted
    // release (review P194-C1), whatever the run said.
    if matches!(account, ItemAccount::Root(_)) && e.capability.actionable_wrapper().is_none() {
        return Control::Nothing(match e.capability.wrapper {
            None => "Monitor only: needs root and the host has no wrapper.".to_owned(),
            Some(_) => "Monitor only: needs root, and the installed wrapper is not the desk's \
                        current release; run the install command again."
                .to_owned(),
        });
    }
    // DESIGN 15.2.2: the update comes from an established source; the
    // plan's candidate is the target the row shows.
    let (apt_origins, npm_origin) = match packages {
        Some(packages) => match apt_origins(m, run, packages, target) {
            Ok(o) => (o, None),
            Err(c) => return c,
        },
        None => match npm_origin(i, enrolment_rev, m, e, account, run) {
            Ok(o) => (Vec::new(), Some(o)),
            Err(c) => return c,
        },
    };
    let mut command_frozen = None;
    if let Some(cmd) = &m.health.command {
        let now = crate::approval::Binding {
            record_id: i.record.id.clone(),
            card_sha256: click::card_sha256(i.record),
            host_id: i.record.host.clone(),
            enrolment_rev,
            account: name.clone(),
        };
        match command_approval(i.approvals, &now, &cmd.argv) {
            Some(a) => command_frozen = Some(a.frozen()),
            None => return Control::Nothing(COMMAND_LAPSED.to_owned()),
        }
    }
    Control::Update(Box::new(Basis {
        item_key: m.identity(&i.record.host).key(),
        enrolment_rev,
        destination: e.destination.clone(),
        host_key: e.host_key.clone(),
        account: name.clone(),
        login_key_id: enrolled.login_key_id.clone(),
        card_sha256: click::card_sha256(i.record),
        installed: ObservedVersion {
            observation: inst.seq,
            version: installed.clone(),
        },
        upstream: ObservedVersion {
            observation: up.seq,
            version: target.clone(),
        },
        target_version: target.clone(),
        wrapper: e.capability.wrapper.clone(),
        apt_origins,
        npm_origin,
        command_approval: command_frozen,
    }))
}

/// The live approval of exactly `argv` as the card's `command` check
/// among `approvals`, bound to `now` (DESIGN 15.2.3): the one test the
/// row, the click and the check runner share.
pub fn command_approval<'a>(
    approvals: &'a [crate::approval::Approval],
    now: &crate::approval::Binding,
    argv: &[String],
) -> Option<&'a crate::approval::Approval> {
    approvals.iter().find(|a| {
        a.binds(now)
            && matches!(&a.inputs, crate::approval::Inputs::Command { argv: v } if v == argv)
    })
}

/// DESIGN 15.1's honest limits of the desk's own updater, shown on each
/// host's page.
pub const UPDATER_LIMITS: [&str; 5] = [
    "Package maintainer scripts, npm install scripts and image entry points run with the \
     authority of the identity that installs them, root included. The desk does not confine or \
     certify them.",
    "Kernel, authentication and service vulnerabilities are outside the desk's checks.",
    "Verification establishes the version rule and the card's typed health checks, not every \
     behaviour of the application.",
    "A restore puts back what its method declares, not data a new version migrated elsewhere.",
    "The origin guarantee covers the top-level package. Its dependencies resolve at install \
     time from the configured sources.",
];

/// What a row whose card's command check is approved, and not yet run
/// under that approval, offers: Re-check runs it once (DESIGN 15.2.7).
pub const COMMAND_APPROVED: &str = "You approved the card's command check; Re-check runs it once \
                                    and judges the card again.";

/// What a row whose card's command check is approved, and the item's
/// account was not established by the latest check, offers: Re-check, with
/// no promise that the command runs (DESIGN 15.2.3, 15.2.7).
pub const COMMAND_ACCOUNT_UNREAD: &str = "Re-check required: the item's account is not \
                                          established, and the approved command runs only as \
                                          that account.";

/// How the live approvals of the card's `command` check stand.
enum CommandApproved {
    /// One covers the argv, card and enrolment, for the account the latest
    /// check established.
    ForObserved,
    /// One covers the argv, card and enrolment, and the latest check did not
    /// establish the item's account.
    AccountUnread,
    /// None covers them, or none for the account established.
    No,
}

/// Whether a live approval covers the card's `command` check, its argv,
/// card and enrolment (DESIGN 15.2.3), and the exact account the latest
/// check established, when it established one.
fn command_approved(i: &RowInputs<'_>) -> CommandApproved {
    let (Some(m), Some((enrolment_rev, e))) = (i.record.machine.as_ref(), i.enrolment) else {
        return CommandApproved::No;
    };
    let Some(cmd) = m.health.command.as_ref() else {
        return CommandApproved::No;
    };
    let card = click::card_sha256(i.record);
    let live: Vec<&crate::approval::Approval> = i
        .approvals
        .iter()
        .filter(|a| {
            let b = &a.binding;
            b.record_id == i.record.id
                && b.card_sha256 == card
                && b.host_id == i.record.host
                && b.enrolment_rev == enrolment_rev
                && a.binds(b)
                && matches!(&a.inputs, crate::approval::Inputs::Command { argv } if argv == &cmd.argv)
        })
        .collect();
    if live.is_empty() {
        return CommandApproved::No;
    }
    let observed = i
        .run
        .as_ref()
        .and_then(|r| r.input)
        .and_then(|input| input.evidence.host.as_ref())
        .filter(|h| matches!(h.item_identity, Some(Ok(()))))
        .and_then(|h| item_account(m, h, e).ok());
    match observed {
        None => CommandApproved::AccountUnread,
        Some(ItemAccount::User(name)) if live.iter().any(|a| a.binding.account == name) => {
            CommandApproved::ForObserved
        }
        Some(_) => CommandApproved::No,
    }
}

/// The record as a `command` check's approval binds it, with the card's
/// argv: for an enrolled per-user account whose identity the check
/// accepted.
fn command_offer_binding<'a>(
    i: &RowInputs<'a>,
) -> Option<(crate::approval::Binding, &'a [String])> {
    let m = i.record.machine.as_ref()?;
    let cmd = m.health.command.as_ref()?;
    let (enrolment_rev, e) = i.enrolment?;
    let h = i.run.as_ref()?.input?.evidence.host.as_ref()?;
    let ItemAccount::User(name) = item_account(m, h, e).ok()? else {
        return None;
    };
    if !matches!(h.item_identity, Some(Ok(()))) {
        return None;
    }
    Some((
        crate::approval::Binding {
            record_id: i.record.id.clone(),
            card_sha256: click::card_sha256(i.record),
            host_id: i.record.host.clone(),
            enrolment_rev,
            account: name,
        },
        &cmd.argv,
    ))
}

/// Why a row whose card's command check was approved has no Update
/// control once that approval lapsed (DESIGN 15.2.3).
pub const COMMAND_LAPSED: &str = "Needs your approval: the approval of the card's command check \
                                  lapsed or was withdrawn (a new card revision, an enrolment \
                                  change or your withdrawal); approve it again and Re-check.";

/// Why an account row on the desk's own machine has no Update control
/// (DESIGN 15.2.4, 15.5).
pub const LOCAL_ACCOUNT: &str = "Not available: account updates on the desk's own machine wait until its state is protected (Part 3).";

/// Why an account row on a host not known to be another machine than the
/// desk's has no Update control (DESIGN 15.2.4).
pub const MACHINE_UNKNOWN: &str = "Not available: the desk cannot establish that this host is not its own machine (a machine identity is not recorded), and account updates on the desk's own machine wait until its state is protected (Part 3).";

/// Why a root-owned npm row has no Update control (DESIGN 15.2.1: stage
/// *next*).
pub const ROOT_NPM: &str =
    "Not available: the desk does not perform npm updates in a root-owned prefix.";

/// An account item whose check did not judge its account's identity
/// (DESIGN 15.2.4).
pub const IDENTITY_NOT_READ: &str = "The account's identity was not judged: Re-check judges it \
                                     through the account's own login.";

/// What every account item's row says (DESIGN 15.2.4).
pub const AUTHORITY_NOT_CHECKED: &str =
    "This account's own authority was not checked; package scripts run with it.";

/// An account npm row's established origin (DESIGN 15.2.2), or the control
/// it offers instead.
fn npm_origin(
    i: &RowInputs<'_>,
    enrolment_rev: i64,
    m: &MachineSections,
    e: &HostEnrolment,
    account: &ItemAccount,
    run: &RunFacts<'_>,
) -> Result<crate::npm_origin::NpmOrigin, Control> {
    let Update::Npm { package, prefix } = &m.update else {
        return Err(Control::Nothing(NOT_AVAILABLE_YET.to_owned()));
    };
    let ItemAccount::User(name) = account else {
        return Err(Control::Nothing(ROOT_NPM.to_owned()));
    };
    let control = e
        .accounts
        .iter()
        .find(|a| a.dedicated)
        .map(|a| a.name.as_str());
    let pi = control.and_then(ud_root_proto::accounts::pi_account_for);
    if name == "root" || Some(name.as_str()) == control || pi.as_deref() == Some(name.as_str()) {
        return Err(Control::Nothing(format!(
            "Not available: the account {name} may not run account updates (it is root, the \
             control account or Pi's)."
        )));
    }
    let host = run.input.and_then(|i| i.evidence.host.as_ref());
    match host.and_then(|h| h.item_identity.as_ref()) {
        None => return Err(Control::Recheck(IDENTITY_NOT_READ.to_owned())),
        Some(Err(why)) => return Err(Control::Nothing(format!("Not available: {why}."))),
        Some(Ok(())) => {}
    }
    let needs = |why: &str| {
        Control::Nothing(format!(
            "{NEEDS_APPROVAL_PREFIX} the origin of {package} is unresolved ({why}); the desk \
             offers no update until you approve it on the card (DESIGN 15.2.3)."
        ))
    };
    let observed = match host.and_then(|h| h.npm_origin.as_ref()) {
        None => return Err(Control::Recheck(ORIGIN_NOT_READ.to_owned())),
        Some(Err(why)) => return Err(needs(why)),
        Some(Ok(o)) if &o.package == package => o,
        Some(Ok(_)) => return Err(Control::Recheck(ORIGIN_NOT_READ.to_owned())),
    };
    let now = crate::approval::Binding {
        record_id: i.record.id.clone(),
        card_sha256: click::card_sha256(i.record),
        host_id: i.record.host.clone(),
        enrolment_rev,
        account: name.clone(),
    };
    let Some(a) = crate::approval::live(i.approvals, crate::approval::Kind::Origin, &now) else {
        return Err(needs(&crate::npm_origin::unapproved(
            package,
            Some(&observed.registry),
        )));
    };
    match &a.inputs {
        crate::approval::Inputs::Origin {
            package: p,
            prefix: x,
            registry,
        } if p == package && x == prefix => {
            if registry != &observed.registry {
                return Err(Control::Nothing(format!(
                    "Not available: the account's npm configuration now names the registry {} \
                     for {package}, not the approved {registry}; approve the registry it names \
                     or restore its configuration (DESIGN 15.2.3).",
                    observed.registry
                )));
            }
            Ok(crate::npm_origin::NpmOrigin {
                package: package.clone(),
                registry: registry.clone(),
                approval: Some(a.frozen()),
            })
        }
        _ => Err(needs(&crate::npm_origin::unapproved(
            package,
            Some(&observed.registry),
        ))),
    }
}

/// The approvals a row offers the owner (DESIGN 15.2.3): the npm origin's
/// and the `command` check's. An approval never replaces the Update click.
pub fn approval_offers(i: &RowInputs<'_>) -> Vec<crate::approval::Offer> {
    origin_offer(i)
        .into_iter()
        .chain(command_offer(i))
        .collect()
}

/// The approval of the card's `command` check a row offers (DESIGN
/// 15.2.3): its exact argv, as the enrolled per-user account whose identity
/// the check accepted, unless a live approval already covers it.
fn command_offer(i: &RowInputs<'_>) -> Option<crate::approval::Offer> {
    let (binding, argv) = command_offer_binding(i)?;
    if command_approval(i.approvals, &binding, argv).is_some() {
        return None;
    }
    Some(crate::approval::Offer {
        binding,
        inputs: crate::approval::Inputs::Command {
            argv: argv.to_vec(),
        },
    })
}

/// The approval an account npm row offers: the registry its check observed
/// for the package, in the card's prefix, as the enrolled account whose
/// identity the check accepted, unless a live approval already covers
/// exactly that.
fn origin_offer(i: &RowInputs<'_>) -> Option<crate::approval::Offer> {
    let m = i.record.machine.as_ref()?;
    let Update::Npm { package, prefix } = &m.update else {
        return None;
    };
    let (enrolment_rev, e) = i.enrolment?;
    let h = i.run.as_ref()?.input?.evidence.host.as_ref()?;
    let ItemAccount::User(name) = item_account(m, h, e).ok()? else {
        return None;
    };
    if !matches!(h.item_identity, Some(Ok(()))) {
        return None;
    }
    let observed = h.npm_origin.as_ref()?.as_ref().ok()?;
    if &observed.package != package {
        return None;
    }
    let binding = crate::approval::Binding {
        record_id: i.record.id.clone(),
        card_sha256: click::card_sha256(i.record),
        host_id: i.record.host.clone(),
        enrolment_rev,
        account: name,
    };
    let inputs = crate::approval::Inputs::Origin {
        package: package.clone(),
        prefix: prefix.clone(),
        registry: observed.registry.clone(),
    };
    if crate::approval::live(i.approvals, crate::approval::Kind::Origin, &binding)
        .is_some_and(|a| a.inputs == inputs)
    {
        return None;
    }
    Some(crate::approval::Offer { binding, inputs })
}

/// How a row that waits for the owner's approval begins (DESIGN 15.2.3).
pub const NEEDS_APPROVAL_PREFIX: &str = "Needs your approval:";

/// An apt row's candidates' origins, from the plan its check ran through the
/// host's wrapper (PLAN Task 33 Batch 1; DESIGN 15.2.2): the card's
/// packages that have a candidate, the upstream package's at the target,
/// and every one established; otherwise the control the row offers
/// instead.
fn apt_origins(
    m: &MachineSections,
    run: &RunFacts<'_>,
    packages: &[String],
    target: &str,
) -> Result<Vec<click::AptOrigin>, Control> {
    let Some(plan) = run
        .input
        .and_then(|i| i.evidence.host.as_ref())
        .and_then(|h| h.apt_plan.as_ref())
    else {
        return Err(Control::Recheck(ORIGIN_NOT_READ.to_owned()));
    };
    let crate::machine::UpstreamSource::AptCandidate { package } = &m.upstream.source else {
        return Err(Control::Nothing(
            "Not available yet: an apt item's target comes from its apt candidate.".to_owned(),
        ));
    };
    let mine: Vec<click::AptOrigin> = plan
        .origins
        .iter()
        .filter(|o| packages.contains(&o.package))
        .cloned()
        .collect();
    let Some(up) = mine.iter().find(|o| &o.package == package) else {
        return Err(Control::Recheck(format!(
            "The wrapper's plan has no candidate for {package}: Re-check."
        )));
    };
    if up.version != target {
        return Err(Control::Recheck(format!(
            "The wrapper's plan resolves {package} {}, not the target {target}: Re-check.",
            up.version
        )));
    }
    if let Some(o) = mine.iter().find(|o| !o.established()) {
        return Err(Control::Nothing(format!(
            "Origin unresolved for {} ({}): the update's source is not established, so the desk \
             does not offer it.",
            o.package,
            o.unresolved.join(", ")
        )));
    }
    if !click::origins_ok(&mine) {
        return Err(Control::Recheck(
            "The wrapper's plan gave origins the desk cannot read: Re-check.".to_owned(),
        ));
    }
    Ok(mine)
}
