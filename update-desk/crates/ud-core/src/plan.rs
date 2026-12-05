//! Rendered plans (DESIGN 4.1): everything a later approval snapshot
//! freezes, produced when the owner opens Review. Plans hold rendered
//! argv, parsers and environments, never references back into the
//! catalog, so a catalog edit after rendering cannot change what a plan
//! says it will do.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::templates::{Guarantee, Parser, Stream};

/// The application build that rendered a plan.
pub const APP_BUILD: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenderedPlan {
    /// Random; a newer render of the same basket gets a new one and the
    /// old one is superseded.
    pub plan_id: String,
    pub catalog_rev: i64,
    /// The saved scope revision the rows were derived under.
    pub scope_rev: i64,
    pub rendered_at: DateTime<Utc>,
    pub app_build: String,
    pub items: Vec<PlanItem>,
}

impl RenderedPlan {
    /// Whether every item can be approved.
    pub fn all_ready(&self) -> bool {
        self.items.iter().all(|i| i.not_ready.is_none())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanItem {
    pub record_id: String,
    pub name: String,
    /// `None` when the row is ready to approve; otherwise why not.
    pub not_ready: Option<String>,
    pub destination: Destination,
    pub installed_version: Option<String>,
    /// The published installed and upstream observations the row was
    /// derived from.
    pub installed_obs: Option<ObsRef>,
    pub upstream_obs: Option<ObsRef>,
    /// The version the update installs (the latest eligible version).
    pub target_version: Option<String>,
    /// The record's version scheme and channel.
    pub scheme: Option<String>,
    pub channel: Option<String>,
    pub guarantee: Option<GuaranteeName>,
    pub steps: Vec<PlanStep>,
    pub artifact: Option<Artifact>,
    pub restart: Vec<String>,
    pub coordination_group: Option<String>,
    /// The other records of the coordination group (DESIGN 4.3 gate 2).
    pub coordination_members: Vec<String>,
    pub parent: Option<String>,
    pub probes: ProbeSpecs,
    /// `probe_rev` of the installed probe the target was derived from.
    pub probe_rev: Option<i64>,
    /// For an unpinned step (DESIGN 4.2): the safeguards approval freezes.
    /// Such an item is approvable only with the owner's acknowledgement.
    pub unpinned: Option<UnpinnedPlan>,
    /// The target's Node engine requirement and the Node its npm runs on
    /// (owner decision 16). Omitted when the target declares none, so
    /// plans and snapshots without it keep their encoding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<EngineCheck>,
    /// The record's open remedy obligations when rendered (DESIGN 5.3
    /// point 9): resources the item holds besides its own. Omitted when
    /// there are none, so plans and snapshots without them keep their
    /// encoding.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inherited: Vec<Obligation>,
}

/// An open remedy obligation: a resource a later item for the record
/// inherits from the item a remedy was proposed for (DESIGN 5.3 point 9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Obligation {
    pub id: i64,
    pub resource: String,
}

/// A Node engine requirement checked at render time and re-checked before
/// dispatch (DESIGN 4.2; owner decision 16).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EngineCheck {
    /// The target version's `engines.node`, verbatim.
    pub requirement: String,
    /// The Node npm runs on: found from npm's `#!` line, then the fixed
    /// `PATH`.
    pub node_path: String,
    /// Its version when rendered; it satisfied `requirement`.
    pub node_version: String,
    /// `<node_path> --version`, re-run before dispatch.
    pub probe: ProbeSpec,
}

/// The safeguards of an unpinned step, rendered (DESIGN 4.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnpinnedPlan {
    pub kind: UnpinnedKindName,
    pub candidate: Candidate,
    pub revalidation: Revalidation,
    pub collateral: CollateralSpec,
    /// Every record the step can change, with the evidence its frozen
    /// target will be taken from. Includes the step's own record.
    pub effect_members: Vec<EffectMember>,
    /// Resource keys the step holds.
    pub resources: Vec<String>,
    pub source: Option<crate::pair::StepSource>,
    /// Custom pairs: the owner's attestation digest.
    pub pair_attestation: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnpinnedKindName {
    CustomPair,
}

/// What the step would install now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Candidate {
    /// The argv names the exact version.
    ByConstruction { version: String },
    /// A read-only query whose parsed output is the version.
    Probe { probe: ProbeSpec },
}

/// The upstream query re-run just before dispatch (DESIGN 4.2 safeguard 4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Revalidation {
    /// The adapter and its parameters (no descriptive fields).
    pub adapter: std::collections::BTreeMap<String, String>,
    pub scheme: String,
    pub channel: String,
    pub constraint: Option<String>,
    /// `probe_rev` of the upstream axis.
    pub upstream_probe_rev: Option<i64>,
}

/// A complete listing of the manager scope the step can change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CollateralSpec {
    pub template: String,
    pub argv: Vec<String>,
    pub env: StepEnv,
    pub parser: CollateralParser,
    pub scope: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CollateralParser {
    /// One entry per line: named groups `name` and `version`; with an end
    /// marker, the listing is complete only if the marker is present.
    Listing {
        line_regex: String,
        end_marker: Option<String>,
    },
    /// The Python metadata reader's `list` envelope; complete only when
    /// `truncated`, `unreadable` and `uncertain` are all clear.
    PipListEnvelope,
}

/// A record the step can change, with its published installed evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EffectMember {
    pub record_id: String,
    pub installed_version: Option<String>,
    pub installed_obs: Option<ObsRef>,
    /// Canonical identity in the collateral listing.
    pub listing_name: Option<String>,
}

/// A published observation a plan relied on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObsRef {
    pub seq: i64,
    pub observed_at: DateTime<Utc>,
    pub observed_path: Option<String>,
}

/// Serializable form of [`Guarantee`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuaranteeName {
    Enforced,
    EnforcedTopLevel,
    IndexChecked,
    VersionOnly,
    Unpinned,
}

impl From<Guarantee> for GuaranteeName {
    fn from(g: Guarantee) -> Self {
        match g {
            Guarantee::Enforced => GuaranteeName::Enforced,
            Guarantee::EnforcedTopLevel => GuaranteeName::EnforcedTopLevel,
            Guarantee::IndexChecked => GuaranteeName::IndexChecked,
            Guarantee::VersionOnly => GuaranteeName::VersionOnly,
            Guarantee::Unpinned => GuaranteeName::Unpinned,
        }
    }
}

/// Where the plan runs, as resolved at render time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Destination {
    pub host_id: String,
    /// `local` or `ssh`.
    pub transport: String,
    /// SSH only: canonical `user@host:port`, for display.
    pub ssh_destination: Option<String>,
    /// SSH only: the parts the executor connects with, so it never reads
    /// the host table after approval (DESIGN 4.4). Omitted when absent, so
    /// snapshots approved before these fields existed keep their canonical
    /// encoding and hash (review P17-C8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_port: Option<u16>,
    /// SSH only: the enrolled host-key fingerprint.
    pub host_key_fingerprint: Option<String>,
    /// SSH only: the identity file and its public key's fingerprint.
    pub identity_path: Option<String>,
    pub identity_fingerprint: Option<String>,
    /// The effective user and UID last observed on the host.
    pub effective_user: Option<String>,
    pub effective_uid: Option<i64>,
}

/// One step: absolute `argv[0]` and the exact environment it runs with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanStep {
    pub template: String,
    /// The executor resource the step holds, such as `demo-local/npm_global`.
    pub resource: Option<String>,
    pub argv: Vec<String>,
    pub env: StepEnv,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepEnv {
    #[serde(rename = "PATH")]
    pub path: String,
    #[serde(rename = "LANG")]
    pub lang: String,
    #[serde(rename = "HOME")]
    pub home: Option<String>,
}

/// A downloaded, hash-checked artifact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    /// Lower-case hex SHA-512 of the bytes; also the file name.
    pub sha512: String,
    pub path: String,
    pub size: u64,
    /// The metadata document the tarball was resolved from.
    pub metadata_url: String,
    pub tarball_url: String,
    /// The registry's `dist.integrity`, as served.
    pub integrity: String,
}

/// The full probe specs, not references to the catalog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProbeSpecs {
    pub installed: Option<ProbeSpec>,
    /// The independent probe verification runs after the update. In v1 it
    /// is the installed probe, run again.
    pub verify: Option<ProbeSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProbeSpec {
    Argv {
        template: String,
        argv: Vec<String>,
        parser: Parser,
        stream: Stream,
        env: StepEnv,
    },
    HttpGet {
        template: String,
        url: String,
        pointer: String,
    },
}
