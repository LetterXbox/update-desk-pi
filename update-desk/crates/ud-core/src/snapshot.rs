//! Approval snapshots (DESIGN 4.3, 4.4): the immutable record of exactly
//! what the owner approved. Built from a rendered plan by applying the
//! gates at the decision time; nothing here reads the catalog, the host
//! table or the network. The executor later uses only the snapshot and
//! refuses if its canonical hash no longer matches.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use crate::canonical::{CanonicalError, canonical_sha256};
use crate::evidence::Axis;
use crate::pair::StepSource;
use crate::plan::{
    Candidate, CollateralSpec, Destination, GuaranteeName, ObsRef, PlanItem, ProbeSpec,
    RenderedPlan, Revalidation, StepEnv, UnpinnedKindName,
};
use crate::status::Freshness;
use crate::templates::probe_registry_rev;
use crate::version::{Scheme, is_major_bump};

/// Conditions that stop an item before or between steps (DESIGN 4.4).
pub const STOP_CONDITIONS: [&str; 6] = [
    "destination, host key or effective user differs",
    "installed version or executable path differs from snapshot before a step",
    "artifact bytes differ from snapshot",
    "a required backup step fails",
    "approval expired, stopped or revoked before the step starts",
    "clock moved backwards",
];

pub const AUTHORIZATION: &str =
    "Exactly these items, destinations, steps and artifacts. Anything else needs a new approval.";

pub const MIN_EXPIRY_HOURS: i64 = 1;
pub const MAX_EXPIRY_HOURS: i64 = 72;
pub const DEFAULT_EXPIRY_HOURS: i64 = 24;

/// Who runs the batch (DESIGN 4.3 gate 7, 5.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Executor {
    Desk,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub batch_id: String,
    pub plan_id: String,
    pub approved_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub approved_by: String,
    pub executor: Executor,
    pub app_build: String,
    pub catalog_rev: i64,
    pub scope_rev: i64,
    pub items: Vec<SnapshotItem>,
    pub stop_conditions: Vec<String>,
    pub authorization: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotItem {
    pub item_id: String,
    pub record_id: String,
    pub probe_rev: Option<i64>,
    pub templates: Templates,
    pub destination: Destination,
    pub installed: InstalledRef,
    pub upstream: UpstreamRef,
    pub target: Target,
    pub steps: Vec<SnapshotStep>,
    pub backups: Vec<String>,
    pub restarts: Vec<String>,
    pub preflight_probe: ProbeSpec,
    pub verify: Verify,
    /// Gate 2: the decision for each other member of the coordination group.
    pub coordination: BTreeMap<String, CoordinationChoice>,
    /// Gate 3: the target is a major-version change the owner accepted.
    pub major_accepted: bool,
    /// For an unpinned step: the acknowledged safeguards (DESIGN 4.2).
    pub unpinned: Option<SnapshotUnpinned>,
    /// The Node engine check re-run before dispatch (owner decision 16);
    /// omitted when there is none, so older snapshots keep their hash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<crate::plan::EngineCheck>,
    /// The record's open remedy obligations, with their ids: resources
    /// both executors acquire with the item's own, and the obligations its
    /// `verified_installed` clears (DESIGN 5.3 point 9). Omitted when
    /// there are none, so older snapshots keep their hash.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inherited_resources: Vec<crate::plan::Obligation>,
}

impl SnapshotItem {
    /// Every resource the item holds: its steps' and an unpinned step's
    /// own, and the remedy obligations it inherited (DESIGN 5.3 point 9),
    /// so a quarantine on any of them blocks its claim.
    pub fn resources(&self) -> Vec<String> {
        let mut r: Vec<String> = self
            .steps
            .iter()
            .filter_map(|s| s.resource.clone())
            .collect();
        if let Some(u) = &self.unpinned {
            r.extend(u.resources.iter().cloned());
        }
        r.extend(self.inherited_resources.iter().map(|o| o.resource.clone()));
        r.sort();
        r.dedup();
        r
    }
}

/// The frozen safeguards of an unpinned step (DESIGN 4.2, items 1-6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotUnpinned {
    /// Safeguard 1: the owner acknowledged *installs whatever is current
    /// at run time*.
    pub acknowledged: bool,
    pub kind: UnpinnedKindName,
    /// Safeguard 3: what the step would install, checked before dispatch.
    pub candidate: Candidate,
    /// Safeguard 4: the upstream query re-run before dispatch.
    pub revalidation: Revalidation,
    /// Safeguard 5: the complete listing compared before and after.
    pub collateral: CollateralSpec,
    /// Safeguard 5: every member's frozen target; a member not updated in
    /// this batch is frozen *unchanged* at its current version.
    pub effect_members: Vec<FrozenMember>,
    pub resources: Vec<String>,
    pub source: Option<StepSource>,
    pub pair_attestation: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrozenMember {
    pub record_id: String,
    pub target: String,
    pub unchanged: bool,
    pub listing_name: Option<String>,
    pub installed_observation_seq: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Templates {
    pub installed: String,
    pub update: Vec<String>,
    pub probe_registry_rev: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstalledRef {
    pub version: String,
    pub observation_seq: i64,
    pub observed_at: DateTime<Utc>,
    pub observed_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpstreamRef {
    pub observation_seq: i64,
    pub observed_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub version: String,
    pub channel: String,
    pub guarantee: GuaranteeName,
    pub artifact: Option<SnapshotArtifact>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotArtifact {
    pub sha512: String,
    pub size: u64,
    pub registry_integrity: String,
    pub local_path: String,
    pub metadata_url: String,
    pub tarball_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotStep {
    pub step_id: String,
    pub template: String,
    pub argv: Vec<String>,
    pub env: StepEnv,
    pub resource: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Verify {
    pub probe: ProbeSpec,
    pub expect: String,
    /// What verification establishes: the version and executable path,
    /// never the software's health.
    pub observes: Vec<String>,
}

/// Gate 2: what happens to a coordination-group member not in the batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoordinationChoice {
    /// The member is updated in this batch.
    Add,
    /// The owner accepts leaving it at its current version.
    Keep,
}

/// The owner's decisions the gates need, assembled by the caller from the
/// approval request and the store.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Gates {
    /// Gate 3: recorded *Accept major target* decisions, `(record, version)`.
    pub major_accepted: BTreeSet<(String, String)>,
    /// Gate 2: a decision per coordination-group member outside the batch.
    pub coordination: BTreeMap<String, CoordinationChoice>,
    /// Safeguard 1: records whose unpinned step the owner acknowledged.
    pub unpinned_acknowledged: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GateError {
    #[error("nothing selected")]
    NoItems,
    #[error("{0:?} is not in the plan")]
    NotInPlan(String),
    #[error("{0:?} is selected twice")]
    Duplicate(String),
    #[error("{record}: {reason}")]
    NotReady { record: String, reason: String },
    #[error("{record}: the {axis} evidence is outside the approval window; re-check this item")]
    Stale { record: String, axis: Axis },
    #[error("{record}: the coordinated member {member:?} needs a decision: add it or keep it")]
    CoordinationUndecided { record: String, member: String },
    #[error("{record}: {member:?} was chosen to be added but is not selected")]
    CoordinationAddNotSelected { record: String, member: String },
    #[error("{record}: the major target {target} needs a recorded Accept major target decision")]
    MajorNotAccepted { record: String, target: String },
    #[error(
        "{record}: an unpinned step installs whatever is current at run time; acknowledge it to approve"
    )]
    UnpinnedNotAcknowledged { record: String },
    #[error("{record}: an effect set must be the record alone, named in the collateral listing")]
    EffectBeyondRecord { record: String },
    #[error("{record}: the effect set member {member:?} has no current installed evidence")]
    EffectMemberStale { record: String, member: String },
    #[error("{record}: the candidate {candidate} is not the target {target}")]
    CandidateNotTarget {
        record: String,
        candidate: String,
        target: String,
    },
    #[error("expiry must be {MIN_EXPIRY_HOURS} to {MAX_EXPIRY_HOURS} hours")]
    ExpiryOutOfRange,
    #[error(transparent)]
    Canonical(#[from] CanonicalError),
}

fn fresh(o: &Option<ObsRef>, at: DateTime<Utc>, window: Duration) -> Option<&ObsRef> {
    o.as_ref()
        .filter(|o| o.observed_at <= at && at - o.observed_at <= window)
}

/// Safeguards 1, 3 and 5 for an unpinned item.
fn unpinned(
    p: &PlanItem,
    all: &[PlanItem],
    selected: &BTreeSet<&str>,
    gates: &Gates,
    decision_time: DateTime<Utc>,
    target: &str,
) -> Result<Option<SnapshotUnpinned>, GateError> {
    let Some(u) = &p.unpinned else {
        return Ok(None);
    };
    let record = || p.record_id.clone();
    if !gates.unpinned_acknowledged.contains(&p.record_id) {
        return Err(GateError::UnpinnedNotAcknowledged { record: record() });
    }
    if let Candidate::ByConstruction { version } = &u.candidate
        && version != target
    {
        return Err(GateError::CandidateNotTarget {
            record: record(),
            candidate: version.clone(),
            target: target.to_owned(),
        });
    }
    let window = Freshness::product_default().approval;
    // Only the step's own record for now: a member on another record would
    // need its own frozen destination, candidate and revalidation
    // (review P16-C2, C4).
    if u.effect_members.len() != 1 || u.effect_members[0].record_id != p.record_id {
        return Err(GateError::EffectBeyondRecord { record: record() });
    }
    if u.effect_members[0].listing_name.is_none() {
        return Err(GateError::EffectBeyondRecord { record: record() });
    }
    let mut members = Vec::new();
    for m in &u.effect_members {
        let stale = || GateError::EffectMemberStale {
            record: record(),
            member: m.record_id.clone(),
        };
        let obs = fresh(&m.installed_obs, decision_time, window).ok_or_else(stale)?;
        let installed = m.installed_version.clone().ok_or_else(stale)?;
        // The step's own record moves to the target; another member moves
        // to its own target only if it is updated in this batch, and is
        // otherwise frozen unchanged.
        let (target, unchanged) = if m.record_id == p.record_id {
            (target.to_owned(), false)
        } else if selected.contains(m.record_id.as_str()) {
            let t = all
                .iter()
                .find(|i| i.record_id == m.record_id)
                .and_then(|i| i.target_version.clone())
                .ok_or_else(stale)?;
            (t, false)
        } else {
            (installed, true)
        };
        members.push(FrozenMember {
            record_id: m.record_id.clone(),
            target,
            unchanged,
            listing_name: m.listing_name.clone(),
            installed_observation_seq: obs.seq,
        });
    }
    Ok(Some(SnapshotUnpinned {
        acknowledged: true,
        kind: u.kind,
        candidate: u.candidate.clone(),
        revalidation: u.revalidation.clone(),
        collateral: u.collateral.clone(),
        effect_members: members,
        resources: u.resources.clone(),
        source: u.source.clone(),
        pair_attestation: u.pair_attestation.clone(),
    }))
}

fn item(
    p: &PlanItem,
    all: &[PlanItem],
    n: usize,
    selected: &BTreeSet<&str>,
    gates: &Gates,
    decision_time: DateTime<Utc>,
) -> Result<SnapshotItem, GateError> {
    let record = || p.record_id.clone();
    if let Some(reason) = &p.not_ready {
        return Err(GateError::NotReady {
            record: record(),
            reason: reason.clone(),
        });
    }
    let not_ready = |what: &str| GateError::NotReady {
        record: record(),
        reason: format!("the plan has no {what}"),
    };
    // Gate 1, at the decision time rather than the render time.
    let window = Freshness::product_default().approval;
    let inst = fresh(&p.installed_obs, decision_time, window).ok_or(GateError::Stale {
        record: record(),
        axis: Axis::Installed,
    })?;
    let up = fresh(&p.upstream_obs, decision_time, window).ok_or(GateError::Stale {
        record: record(),
        axis: Axis::Upstream,
    })?;
    // Gate 2.
    let mut coordination = BTreeMap::new();
    for m in &p.coordination_members {
        if selected.contains(m.as_str()) {
            coordination.insert(m.clone(), CoordinationChoice::Add);
            continue;
        }
        match gates.coordination.get(m) {
            Some(CoordinationChoice::Keep) => {
                coordination.insert(m.clone(), CoordinationChoice::Keep);
            }
            Some(CoordinationChoice::Add) => {
                return Err(GateError::CoordinationAddNotSelected {
                    record: record(),
                    member: m.clone(),
                });
            }
            None => {
                return Err(GateError::CoordinationUndecided {
                    record: record(),
                    member: m.clone(),
                });
            }
        }
    }
    let installed_version = p
        .installed_version
        .clone()
        .ok_or_else(|| not_ready("installed version"))?;
    let target_version = p
        .target_version
        .clone()
        .ok_or_else(|| not_ready("target version"))?;
    // Gate 3.
    let scheme: Option<Scheme> = p
        .scheme
        .as_deref()
        .and_then(|s| serde_json::from_value(serde_json::Value::String(s.to_owned())).ok());
    let major = scheme.is_some_and(|s| is_major_bump(s, &installed_version, &target_version));
    if major
        && !gates
            .major_accepted
            .contains(&(p.record_id.clone(), target_version.clone()))
    {
        return Err(GateError::MajorNotAccepted {
            record: record(),
            target: target_version,
        });
    }
    let unpinned = unpinned(p, all, selected, gates, decision_time, &target_version)?;
    let probe = p
        .probes
        .installed
        .clone()
        .ok_or_else(|| not_ready("installed probe"))?;
    let verify = p
        .probes
        .verify
        .clone()
        .ok_or_else(|| not_ready("verify probe"))?;
    if p.steps.is_empty() {
        return Err(not_ready("update step"));
    }
    let item_id = format!("i{n}");
    let probe_template = match &probe {
        ProbeSpec::Argv { template, .. } | ProbeSpec::HttpGet { template, .. } => template.clone(),
    };
    Ok(SnapshotItem {
        record_id: record(),
        probe_rev: p.probe_rev,
        templates: Templates {
            installed: probe_template,
            update: p.steps.iter().map(|s| s.template.clone()).collect(),
            probe_registry_rev: probe_registry_rev(),
        },
        destination: p.destination.clone(),
        installed: InstalledRef {
            version: installed_version,
            observation_seq: inst.seq,
            observed_at: inst.observed_at,
            observed_path: inst.observed_path.clone(),
        },
        upstream: UpstreamRef {
            observation_seq: up.seq,
            observed_at: up.observed_at,
        },
        target: Target {
            version: target_version.clone(),
            channel: p.channel.clone().ok_or_else(|| not_ready("channel"))?,
            guarantee: p.guarantee.ok_or_else(|| not_ready("artifact guarantee"))?,
            artifact: p.artifact.as_ref().map(|a| SnapshotArtifact {
                sha512: a.sha512.clone(),
                size: a.size,
                registry_integrity: a.integrity.clone(),
                local_path: a.path.clone(),
                metadata_url: a.metadata_url.clone(),
                tarball_url: a.tarball_url.clone(),
            }),
        },
        steps: p
            .steps
            .iter()
            .enumerate()
            .map(|(i, s)| SnapshotStep {
                step_id: format!("{item_id}.s{}", i + 1),
                template: s.template.clone(),
                argv: s.argv.clone(),
                env: s.env.clone(),
                resource: s.resource.clone(),
            })
            .collect(),
        backups: Vec::new(),
        restarts: p.restart.clone(),
        preflight_probe: probe,
        verify: Verify {
            probe: verify,
            expect: target_version,
            observes: vec!["version".into(), "path".into()],
        },
        coordination,
        major_accepted: major,
        unpinned,
        engine: p.engine.clone(),
        inherited_resources: p.inherited.clone(),
        item_id,
    })
}

/// Applies the gates (DESIGN 4.3) to the selected rows of `plan` at
/// `decision_time` and builds the snapshot. Pure: no I/O.
#[allow(clippy::too_many_arguments)]
pub fn build_snapshot(
    plan: &RenderedPlan,
    selected: &[String],
    gates: &Gates,
    batch_id: &str,
    decision_time: DateTime<Utc>,
    expiry: Duration,
    executor: Executor,
) -> Result<Snapshot, GateError> {
    if selected.is_empty() {
        return Err(GateError::NoItems);
    }
    if expiry < Duration::hours(MIN_EXPIRY_HOURS) || expiry > Duration::hours(MAX_EXPIRY_HOURS) {
        return Err(GateError::ExpiryOutOfRange);
    }
    let mut set = BTreeSet::new();
    for s in selected {
        if !set.insert(s.as_str()) {
            return Err(GateError::Duplicate(s.clone()));
        }
        if !plan.items.iter().any(|i| &i.record_id == s) {
            return Err(GateError::NotInPlan(s.clone()));
        }
    }
    let items = plan
        .items
        .iter()
        .filter(|i| set.contains(i.record_id.as_str()))
        .enumerate()
        .map(|(n, p)| item(p, &plan.items, n + 1, &set, gates, decision_time))
        .collect::<Result<Vec<_>, _>>()?;
    let snap = Snapshot {
        batch_id: batch_id.to_owned(),
        plan_id: plan.plan_id.clone(),
        approved_at: decision_time,
        expires_at: decision_time + expiry,
        approved_by: "owner".into(),
        executor,
        app_build: plan.app_build.clone(),
        catalog_rev: plan.catalog_rev,
        scope_rev: plan.scope_rev,
        items,
        stop_conditions: STOP_CONDITIONS.iter().map(|s| (*s).to_owned()).collect(),
        authorization: AUTHORIZATION.into(),
    };
    // Refuse anything that cannot be hashed canonically (non-NFC strings).
    snapshot_sha256(&snap)?;
    Ok(snap)
}

/// The snapshot hash: SHA-256 of its canonical JSON.
pub fn snapshot_sha256(s: &Snapshot) -> Result<[u8; 32], CanonicalError> {
    canonical_sha256(s)
}
