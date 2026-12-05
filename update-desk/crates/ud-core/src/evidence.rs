//! Evidence types (DESIGN 3.2, 3.5). Pure data: `ud-store` persists them
//! append-only and `status` derives rows from them.

use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::version::Release;

/// What an observation is evidence of. A post-update verification is an
/// `Installed` observation whose check has origin `Verification`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    Installed,
    Upstream,
    Notes,
}

/// States a probe can observe. `stale` and `clock_suspect` are derived at
/// decision time by `status`, never stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObsState {
    // Installed axis.
    Verified,
    MetadataOnly,
    AccessDenied,
    Offline,
    Unknown,
    SourceCheckout,
    // Upstream and notes axes.
    Fetched,
    FetchFailed,
    RateLimited,
    NoSource,
    // Either.
    NotApplicable,
}

impl ObsState {
    pub fn valid_for(self, axis: Axis) -> bool {
        use ObsState::*;
        match axis {
            Axis::Installed => matches!(
                self,
                Verified
                    | MetadataOnly
                    | AccessDenied
                    | Offline
                    | Unknown
                    | SourceCheckout
                    | NotApplicable
            ),
            Axis::Upstream | Axis::Notes => {
                matches!(
                    self,
                    Fetched | FetchFailed | RateLimited | NoSource | NotApplicable
                )
            }
        }
    }
}

macro_rules! text_enum {
    ($t:ty { $($v:ident => $s:literal),* $(,)? }) => {
        impl $t {
            pub fn as_str(self) -> &'static str {
                match self { $(Self::$v => $s),* }
            }
        }
        impl FromStr for $t {
            type Err = String;
            fn from_str(s: &str) -> Result<Self, String> {
                match s { $($s => Ok(Self::$v),)* _ => Err(format!("unknown value {s:?}")) }
            }
        }
        impl fmt::Display for $t {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

text_enum!(Axis {
    Installed => "installed",
    Upstream => "upstream",
    Notes => "notes",
});

text_enum!(ObsState {
    Verified => "verified",
    MetadataOnly => "metadata_only",
    AccessDenied => "access_denied",
    Offline => "offline",
    Unknown => "unknown",
    SourceCheckout => "source_checkout",
    Fetched => "fetched",
    FetchFailed => "fetch_failed",
    RateLimited => "rate_limited",
    NoSource => "no_source",
    NotApplicable => "not_applicable",
});

/// Why a check was started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckOrigin {
    /// Owner pressed **Run check now** or re-checked a row.
    Owner,
    Scheduled,
    /// The scheduler's single catch-up run after a missed due instant.
    CatchUp,
    /// An assistant re-check request (built-in templates only).
    Assistant,
    /// Post-update verification.
    Verification,
    /// A checker run's installed and upstream reads (DESIGN 14.1 item 2;
    /// PLAN Task 27b): one per run that records observations, never shown
    /// as the last check.
    CardCheck,
}

text_enum!(CheckOrigin {
    Owner => "owner",
    Scheduled => "scheduled",
    CatchUp => "catch_up",
    Assistant => "assistant",
    Verification => "verification",
    CardCheck => "card_check",
});

/// What a probe found, as the check runner reports it.
/// What an `os_packages` row claims (DESIGN 3.7.3): found updates and a
/// confirmed *No newer* are separate claims. Kept with the installed
/// observation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "claim", rename_all = "snake_case", deny_unknown_fields)]
pub enum OsClaim {
    /// The simulation could not be used: the update count is unknown.
    Unknown { reason: String },
    /// Updates found, direct plus held, whatever the freshness;
    /// `refreshed` is the last recorded list refresh, when one between 0
    /// and 36 hours old exists.
    Updates {
        count: u64,
        held: u64,
        refreshed: Option<DateTime<Utc>>,
    },
    /// No update, with every condition for *No newer* met.
    NoNewer { refreshed: DateTime<Utc> },
    /// No update found, but *No newer* cannot be claimed.
    CantVerify { reason: String },
}

/// Where a reading was acquired (reviews P302 §3 and P304-C3, C5): its
/// actual source, fixed when the acquisition starts, never looked up again
/// after it. Every store path that writes an observation requires one
/// (`ud_store::Store::append_observation` and its siblings take it as an
/// argument), and classification follows it in the observation's own
/// transaction; there is no other source of a class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "via", rename_all = "snake_case", deny_unknown_fields)]
pub enum ReadingSource {
    /// Through the host's SSH transport login (or a per-user login on it).
    /// `wrapperless_policy_rev` is the admission policy revision in force
    /// when the acquisition started, when the host was then declared to
    /// run without a root wrapper: such a reading is account evidence Pi
    /// may influence.
    Transport {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wrapperless_policy_rev: Option<i64>,
    },
    /// On the desk's side: an HTTP fetch, the desk's own process, or no
    /// reading at all (a refusal).
    Desk,
}

impl ReadingSource {
    /// The policy revision a reading through a declared wrapperless host's
    /// transport login was acquired under.
    pub fn wrapperless_rev(self) -> Option<i64> {
        match self {
            ReadingSource::Transport {
                wrapperless_policy_rev,
            } => wrapperless_policy_rev,
            ReadingSource::Desk => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewObservation {
    pub record_id: String,
    pub axis: Axis,
    pub adapter: String,
    /// What was probed, for display (host and template, or URL).
    pub target: String,
    pub state: ObsState,
    pub parsed_version: Option<String>,
    pub observed_path: Option<String>,
    /// Upstream releases (upstream axis only).
    pub releases: Vec<Release>,
    pub error_class: Option<String>,
    /// SHA-256 of the redacted raw output kept under `evidence/`.
    pub raw_sha256: Option<String>,
    pub finished_at: DateTime<Utc>,
    /// An `os_packages` row's claim (installed axis only).
    pub os: Option<OsClaim>,
}

impl NewObservation {
    pub fn new(record_id: &str, axis: Axis, state: ObsState, finished_at: DateTime<Utc>) -> Self {
        NewObservation {
            record_id: record_id.to_owned(),
            axis,
            adapter: String::new(),
            target: String::new(),
            state,
            parsed_version: None,
            observed_path: None,
            releases: Vec::new(),
            error_class: None,
            raw_sha256: None,
            finished_at,
            os: None,
        }
    }
}

/// A stored observation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observation {
    pub seq: i64,
    pub check_id: i64,
    pub origin: CheckOrigin,
    pub catalog_rev: i64,
    pub probe_rev: i64,
    pub scope_rev: i64,
    pub started_seq: i64,
    pub started_at: DateTime<Utc>,
    pub obs: NewObservation,
}
