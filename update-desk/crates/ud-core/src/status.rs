//! Two-axis status, display status and approval readiness (DESIGN 3.3).
//!
//! Pure functions of a record, its published observations and a decision
//! context. The wording never claims that software is "up to date"; the
//! strongest statement is *No newer in channel*, with its evidence time.

use std::cmp::Ordering;

use chrono::{DateTime, Duration, Utc};

use crate::catalog::{Kind, Record};
use crate::evidence::{Axis, ObsState, Observation};
use crate::version::{self, Scheme};

pub use crate::templates::Guarantee;

/// An observation further in the future than this is `clock_suspect`.
pub const CLOCK_TOLERANCE_MINUTES: i64 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Freshness {
    /// Evidence older than this is shown as stale.
    pub display: Duration,
    /// Evidence older than this cannot back an approval.
    pub approval: Duration,
}

impl Freshness {
    /// 36 h for display and 24 h before approval, labelled *product
    /// defaults* in the UI.
    pub fn product_default() -> Self {
        Freshness {
            display: Duration::hours(36),
            approval: Duration::hours(24),
        }
    }
}

/// The context a status is derived in. `now` is read immediately before the
/// decision, after any lock wait or blocking I/O.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Decision {
    pub now: DateTime<Utc>,
    /// The record is in the saved scope.
    pub in_scope: bool,
    pub fresh: Freshness,
}

/// One axis as shown on a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AxisState {
    /// The observed state, within the freshness window.
    Observed(ObsState),
    /// Older than the display freshness window.
    Stale,
    /// Finished more than five minutes after the decision time.
    ClockSuspect,
    /// No published observation (never checked, or not since the probe
    /// changed).
    NotChecked,
    /// The versions could not be compared.
    NotComparable,
    /// The record has no probe on this axis.
    NoChecker,
}

impl AxisState {
    pub fn describe(&self) -> String {
        match self {
            AxisState::Observed(s) => match s {
                ObsState::Verified => "Installed version verified",
                ObsState::MetadataOnly => "Version read from package metadata only",
                ObsState::AccessDenied => "Access denied",
                ObsState::Offline => "Host offline or unreachable",
                ObsState::Unknown => "Version could not be determined",
                ObsState::SourceCheckout => "Installed from a source checkout",
                ObsState::Fetched => "Upstream releases fetched",
                ObsState::FetchFailed => "Upstream fetch failed",
                ObsState::RateLimited => "Upstream source rate-limited the request",
                ObsState::NoSource => "No upstream source",
                ObsState::NotApplicable => "Not applicable",
            }
            .to_owned(),
            AxisState::Stale => "Evidence is older than the freshness window".into(),
            AxisState::ClockSuspect => "Clock suspect: evidence time is in the future".into(),
            AxisState::NotChecked => "Not checked".into(),
            AxisState::NotComparable => "Versions cannot be compared".into(),
            AxisState::NoChecker => "No checker".into(),
        }
    }

    /// Usable evidence: observed, fresh and in a good state.
    fn usable(&self) -> bool {
        matches!(
            self,
            AxisState::Observed(ObsState::Verified | ObsState::MetadataOnly | ObsState::Fetched)
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AxisView {
    pub state: AxisState,
    /// The stored state, even when `state` is stale or clock-suspect.
    pub observed: Option<ObsState>,
    pub version: Option<String>,
    pub finished_at: Option<DateTime<Utc>>,
    pub age: Option<Duration>,
    /// The value is shown for reference but is not current evidence.
    pub historical: bool,
    pub detail: Option<String>,
}

impl AxisView {
    fn none(state: AxisState) -> Self {
        AxisView {
            state,
            observed: None,
            version: None,
            finished_at: None,
            age: None,
            historical: false,
            detail: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CantVerify {
    pub axis: Axis,
    pub state: AxisState,
    pub detail: Option<String>,
}

/// Display status, by priority (DESIGN 3.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisplayStatus {
    Excluded,
    SelfManaged,
    /// The record is not in the saved scope.
    NotMonitored,
    CantVerify(CantVerify),
    NoChecker,
    MajorReview {
        to: String,
    },
    UpdateAvailable {
        to: String,
    },
    /// An `os_packages` row's found updates (DESIGN 3.7.3), shown whatever
    /// the freshness of the lists; `refreshed` is the last recorded list
    /// refresh, when one is current.
    PackageUpdates {
        count: u64,
        held: u64,
        refreshed: Option<DateTime<Utc>>,
    },
    NoNewerInChannel,
}

impl DisplayStatus {
    pub fn label(&self) -> &'static str {
        match self {
            DisplayStatus::Excluded => "Excluded",
            DisplayStatus::SelfManaged => "Self-managed",
            DisplayStatus::NotMonitored => "Not monitored",
            DisplayStatus::CantVerify(_) => "Can't verify",
            DisplayStatus::NoChecker => "No checker yet",
            DisplayStatus::MajorReview { .. } => "Major — review",
            DisplayStatus::UpdateAvailable { .. } => "Update available",
            DisplayStatus::PackageUpdates { .. } => "Package updates",
            DisplayStatus::NoNewerInChannel => "No newer in channel",
        }
    }

    pub fn describe(&self) -> String {
        match self {
            DisplayStatus::CantVerify(c) => {
                let mut s = format!("Can't verify — {}: {}", c.axis, c.state.describe());
                if let Some(d) = &c.detail {
                    s.push_str(&format!(" ({})", crate::templates::detail_text(d)));
                }
                s
            }
            DisplayStatus::MajorReview { to } => format!("Major — review: {to}"),
            DisplayStatus::UpdateAvailable { to } => format!("Update available: {to}"),
            DisplayStatus::PackageUpdates {
                count,
                held,
                refreshed,
            } => {
                let mut s = package_updates(*count);
                if *held > 0 {
                    s.push_str(&format!(" ({held} held back)"));
                }
                match refreshed {
                    Some(t) => s.push_str(&format!(
                        "; lists refreshed {}",
                        t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
                    )),
                    None => s.push_str("; list refresh not recorded"),
                }
                s
            }
            other => other.label().to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowStatus {
    pub record_id: String,
    pub display: DisplayStatus,
    pub installed: AxisView,
    pub upstream: AxisView,
    pub latest_upstream: Option<String>,
    pub latest_eligible: Option<String>,
    /// The latest eligible version when it differs from (for ordered
    /// schemes: is newer than) the installed one. Approval needs it.
    pub eligible_update: Option<String>,
    pub outside_pin: bool,
    /// The windows the row was derived with; approval uses `approval`.
    pub fresh: Freshness,
}

fn view(o: Option<&Observation>, has_checker: bool, ctx: &Decision) -> AxisView {
    if !has_checker {
        return AxisView::none(AxisState::NoChecker);
    }
    let Some(o) = o else {
        return AxisView::none(AxisState::NotChecked);
    };
    let finished = o.obs.finished_at;
    let age = ctx.now - finished;
    let state = if finished > ctx.now + Duration::minutes(CLOCK_TOLERANCE_MINUTES) {
        AxisState::ClockSuspect
    } else if age > ctx.fresh.display {
        AxisState::Stale
    } else {
        AxisState::Observed(o.obs.state)
    };
    AxisView {
        historical: matches!(state, AxisState::Stale | AxisState::ClockSuspect),
        state,
        observed: Some(o.obs.state),
        version: o.obs.parsed_version.clone(),
        finished_at: Some(finished),
        age: Some(age),
        detail: o.obs.error_class.clone(),
    }
}

fn cant(axis: Axis, v: &AxisView) -> DisplayStatus {
    DisplayStatus::CantVerify(CantVerify {
        axis,
        state: v.state,
        detail: v.detail.clone(),
    })
}

fn not_comparable(axis: Axis, detail: &str) -> DisplayStatus {
    DisplayStatus::CantVerify(CantVerify {
        axis,
        state: AxisState::NotComparable,
        detail: Some(detail.to_owned()),
    })
}

pub fn derive(
    record: &Record,
    installed: Option<&Observation>,
    upstream: Option<&Observation>,
    ctx: &Decision,
) -> RowStatus {
    let inst = view(installed, record.installed.is_some(), ctx);
    let up = view(upstream, record.upstream.is_some(), ctx);
    let mut row = RowStatus {
        record_id: record.id.clone(),
        display: DisplayStatus::NoChecker,
        installed: inst,
        upstream: up,
        latest_upstream: None,
        latest_eligible: None,
        eligible_update: None,
        outside_pin: false,
        fresh: ctx.fresh,
    };
    row.display = match record.kind {
        Kind::ExcludedEntry => DisplayStatus::Excluded,
        Kind::SelfManaged => DisplayStatus::SelfManaged,
        _ if !ctx.in_scope => DisplayStatus::NotMonitored,
        Kind::OsPackages if installed.is_some_and(|o| o.obs.os.is_some()) => {
            os_display(installed.and_then(|o| o.obs.os.as_ref()), &row)
        }
        _ => compare_axes(record, upstream, &mut row),
    };
    row
}

/// "1 package update", "3 package updates".
pub fn package_updates(count: u64) -> String {
    if count == 1 {
        "1 package update".into()
    } else {
        format!("{count} package updates")
    }
}

/// An OS row from its claim (DESIGN 3.7.3). It has no upstream: found
/// updates or *No newer* come from the host's own lists, and a stale or
/// unusable observation is *Can't verify* as on any row.
fn os_display(claim: Option<&crate::evidence::OsClaim>, row: &RowStatus) -> DisplayStatus {
    use crate::evidence::OsClaim;
    // Stale or clock-suspect evidence is shown as such; within the
    // window, the claim says what it found, or why it found nothing.
    if !matches!(row.installed.state, AxisState::Observed(_)) {
        return cant(Axis::Installed, &row.installed);
    }
    match claim {
        Some(OsClaim::Updates {
            count,
            held,
            refreshed,
        }) => DisplayStatus::PackageUpdates {
            count: *count,
            held: *held,
            refreshed: *refreshed,
        },
        Some(OsClaim::NoNewer { .. }) => DisplayStatus::NoNewerInChannel,
        Some(OsClaim::CantVerify { reason } | OsClaim::Unknown { reason }) => {
            not_comparable(Axis::Installed, reason)
        }
        None => cant(Axis::Installed, &row.installed),
    }
}

fn compare_axes(
    record: &Record,
    upstream: Option<&Observation>,
    row: &mut RowStatus,
) -> DisplayStatus {
    for (axis, v) in [
        (Axis::Installed, &row.installed),
        (Axis::Upstream, &row.upstream),
    ] {
        if v.state != AxisState::NoChecker && !v.state.usable() {
            return cant(axis, v);
        }
    }
    let (Some(spec), Some(up)) = (record.upstream.as_ref(), upstream) else {
        return DisplayStatus::NoChecker;
    };
    if record.installed.is_none() {
        return DisplayStatus::NoChecker;
    }
    let Some(mut installed) = row.installed.version.clone() else {
        return not_comparable(Axis::Installed, "no version in the observation");
    };
    // DESIGN 3.7.5: a mapped reader is compared by the mapped part only.
    if let Some(part) = spec.installed_part {
        let Some(p) = part.apply(&installed) else {
            return not_comparable(Axis::Installed, "installed version has no upstream part");
        };
        installed = p;
    }
    if version::validate(spec.scheme, &installed).is_err() {
        return not_comparable(Axis::Installed, "installed version does not parse");
    }
    let e = version::eligible(
        spec.scheme,
        &spec.channel,
        spec.constraint.as_ref(),
        &up.obs.releases,
    );
    row.latest_upstream = e.latest_upstream.clone();
    row.latest_eligible = e.latest_eligible.clone();
    row.outside_pin = e.outside_pin;

    let verified = row.installed.state == AxisState::Observed(ObsState::Verified);
    let no_newer = || {
        if verified {
            DisplayStatus::NoNewerInChannel
        } else {
            // DESIGN 3.3: "No newer in channel" needs verified installed
            // evidence; metadata alone cannot support it.
            DisplayStatus::CantVerify(CantVerify {
                axis: Axis::Installed,
                state: row.installed.state,
                detail: Some(
                    "no newer release found; confirming needs a probe that runs the program".into(),
                ),
            })
        }
    };

    if spec.scheme == Scheme::DockerDigest {
        // Equality only: the channel's single digest matches or the tag moved.
        let Some(upstream_digest) = e.latest_upstream.clone() else {
            return not_comparable(Axis::Upstream, "expected exactly one digest in the channel");
        };
        row.eligible_update = e.latest_eligible.clone().filter(|d| *d != installed);
        if let Some(to) = &row.eligible_update {
            return DisplayStatus::UpdateAvailable { to: to.clone() };
        }
        if e.outside_pin && upstream_digest != installed {
            return DisplayStatus::MajorReview {
                to: upstream_digest,
            };
        }
        return no_newer();
    }
    if !spec.scheme.is_ordered() {
        return not_comparable(Axis::Upstream, "this version scheme has no ordering");
    }
    let newer = |candidate: &Option<String>| -> Option<String> {
        candidate.clone().filter(|c| {
            version::compare(spec.scheme, c, &installed).is_ok_and(|o| o == Ordering::Greater)
        })
    };
    if e.latest_upstream.is_none() {
        return not_comparable(Axis::Upstream, "no releases in the channel");
    }
    row.eligible_update = newer(&e.latest_eligible);
    if e.outside_pin
        && let Some(to) = newer(&e.latest_upstream)
    {
        return DisplayStatus::MajorReview { to };
    }
    if let Some(to) = row.eligible_update.clone() {
        return DisplayStatus::UpdateAvailable { to };
    }
    no_newer()
}

/// Why a row cannot be selected for approval: the first unmet condition.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NotReady {
    #[error("Not selectable: {0}")]
    Status(&'static str),
    #[error("Not selectable: no checker on the {axis} axis")]
    NoChecker { axis: Axis },
    #[error("Not selectable: installed version is not verified")]
    InstalledNotVerified,
    #[error("Not selectable: {axis} evidence is missing")]
    NotChecked { axis: Axis },
    #[error("Not selectable: {axis} evidence has a suspect clock")]
    ClockSuspect { axis: Axis },
    #[error(
        "Not selectable: {axis} evidence is older than the approval window — re-check this item"
    )]
    EvidenceTooOld { axis: Axis },
    #[error("Not selectable: upstream releases were not fetched")]
    UpstreamNotFetched,
    #[error("Not selectable: no newer version in the channel")]
    NothingToUpdate,
    #[error("Not selectable: the only newer version is outside the pin — accept a new pin first")]
    OutsidePinOnly,
    #[error("Not selectable: no update template")]
    NoUpdateTemplate,
    #[error("Not selectable: artifact can't be frozen with this method")]
    ArtifactNotFrozen,
    #[error("Not selectable: package bytes can change after approval with this method")]
    PackageBytesCanChange,
    #[error("Not selectable: remote artifact staging not available yet")]
    RemoteStagingUnavailable,
    #[error(
        "Not selectable: a custom update step installs whatever is current at run time; supervised approval of unpinned steps is not available yet"
    )]
    Unpinned,
}

/// Approval readiness, separate from display status. `guarantee` is the
/// record's update template guarantee; `deliverable` is whether that
/// template can deliver its artifact to the row's transport.
pub fn approval_ready(
    row: &RowStatus,
    guarantee: Option<Guarantee>,
    deliverable: bool,
) -> Result<(), NotReady> {
    match &row.display {
        DisplayStatus::Excluded => return Err(NotReady::Status("excluded")),
        DisplayStatus::SelfManaged => return Err(NotReady::Status("self-managed")),
        DisplayStatus::NotMonitored => return Err(NotReady::Status("not monitored")),
        _ => {}
    }
    for (axis, v) in [
        (Axis::Installed, &row.installed),
        (Axis::Upstream, &row.upstream),
    ] {
        if v.state == AxisState::NoChecker {
            return Err(NotReady::NoChecker { axis });
        }
    }
    match row.installed.observed {
        None => {
            return Err(NotReady::NotChecked {
                axis: Axis::Installed,
            });
        }
        Some(ObsState::Verified) => {}
        Some(_) => return Err(NotReady::InstalledNotVerified),
    }
    if row
        .upstream
        .observed
        .is_some_and(|s| s != ObsState::Fetched)
    {
        return Err(NotReady::UpstreamNotFetched);
    }
    for (axis, v) in [
        (Axis::Installed, &row.installed),
        (Axis::Upstream, &row.upstream),
    ] {
        match (v.state, v.age) {
            (AxisState::ClockSuspect, _) => return Err(NotReady::ClockSuspect { axis }),
            (_, None) => return Err(NotReady::NotChecked { axis }),
            (_, Some(age)) if age > row.fresh.approval => {
                return Err(NotReady::EvidenceTooOld { axis });
            }
            _ => {}
        }
    }
    match &row.display {
        DisplayStatus::UpdateAvailable { .. } | DisplayStatus::MajorReview { .. }
            if row.eligible_update.is_some() => {}
        DisplayStatus::MajorReview { .. } => return Err(NotReady::OutsidePinOnly),
        DisplayStatus::UpdateAvailable { .. } | DisplayStatus::NoNewerInChannel => {
            return Err(NotReady::NothingToUpdate);
        }
        DisplayStatus::CantVerify(_) => return Err(NotReady::Status("can't verify")),
        DisplayStatus::NoChecker => return Err(NotReady::Status("no checker yet")),
        _ => unreachable!("handled above"),
    }
    match guarantee {
        None => return Err(NotReady::NoUpdateTemplate),
        Some(Guarantee::VersionOnly) => return Err(NotReady::ArtifactNotFrozen),
        Some(Guarantee::IndexChecked) => return Err(NotReady::PackageBytesCanChange),
        Some(Guarantee::Unpinned) => return Err(NotReady::Unpinned),
        Some(Guarantee::Enforced | Guarantee::EnforcedTopLevel) => {}
    }
    if !deliverable {
        return Err(NotReady::RemoteStagingUnavailable);
    }
    Ok(())
}
