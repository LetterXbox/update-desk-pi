//! The system packages row: one row per Debian host, *System packages: N
//! pending*, whose target is a package vector. Everything here is pure:
//! the vector as the daily check read it, the click's two frozen sets, and
//! the rules a plan's effect set and the post-checks must meet.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use ud_root_proto::Effect;
use ud_root_proto::grammar::{deb_package_ok, deb_version_ok};
use ud_root_proto::origin::AptOrigin;

/// The record id a system packages row's click item, and its host's own
/// check, names. A card may have the same id: the item's kind, not its
/// record id, says which it is.
pub const SYSTEM_RECORD: &str = "system-packages";

/// `/etc/os-release` says the host is Debian: its `ID` is `debian`.
pub fn says_debian(os_release: &str) -> bool {
    os_release.lines().any(|l| {
        l.trim()
            .strip_prefix("ID=")
            .is_some_and(|v| v.trim_matches(|c| c == '"' || c == '\'') == "debian")
    })
}

/// The packages of a whole installed set (dpkg's record of every package,
/// as `deb-installed` with no package reads it) whose files are on disk:
/// any state but not installed and configuration files only.
pub fn on_disk(set: &[ud_root_proto::InstalledDeb]) -> BTreeSet<String> {
    set.iter()
        .filter(|d| d.status.as_deref().is_some_and(status_on_disk))
        .map(|d| d.package.clone())
        .collect()
}

/// Whether dpkg's status `status` (its three-letter abbreviation, as
/// `deb-installed` reads it) has the package's files on disk: any state
/// but not installed and configuration files only, as [`on_disk`] reads
/// it.
pub fn status_on_disk(status: &str) -> bool {
    status.as_bytes().get(1).is_some_and(|b| !b"nc".contains(b))
}

/// The post-check *nothing was removed*: each package on disk `before` the
/// upgrade ([`on_disk`]) that is not on disk in the whole set read `after`
/// it, sorted. A package new in `after` is no removal.
pub fn removed(before: &BTreeSet<String>, after: &[ud_root_proto::InstalledDeb]) -> Vec<String> {
    let now = on_disk(after);
    before.difference(&now).cloned().collect()
}

/// The item key of host `host_id`'s system packages row, in the wrapper's
/// grammar.
pub fn item_key(host_id: &str) -> String {
    use sha2::{Digest, Sha256};
    let d = Sha256::digest(format!("system-packages\0{host_id}").as_bytes());
    let hex: String = d.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}{hex}", ud_root_proto::grammar::ITEM_KEY_PREFIX)
}

/// The most packages one vector holds; a host with more pending has no
/// vector.
pub const MAX_VECTOR: usize = ud_root_proto::verb::MAX_LIST;

/// One pending package: installed, its candidate, and the candidate's
/// origin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pending {
    pub package: String,
    pub installed: String,
    pub candidate: String,
    pub origin: AptOrigin,
}

/// A host's package vector: every pending package, sorted by name, each
/// once.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Vector {
    pub pending: Vec<Pending>,
}

impl Vector {
    /// Sorted, each package once, within the grammar and the bound, each
    /// origin for its own package and candidate.
    pub fn valid(&self) -> bool {
        self.pending.len() <= MAX_VECTOR
            && self.pending.windows(2).all(|w| w[0].package < w[1].package)
            && self.pending.iter().all(|p| {
                deb_package_ok(&p.package)
                    && deb_version_ok(&p.installed)
                    && deb_version_ok(&p.candidate)
                    && p.installed != p.candidate
                    && p.origin.package == p.package
                    && p.origin.version == p.candidate
            })
    }

    /// The vector's package, if pending.
    pub fn get(&self, package: &str) -> Option<&Pending> {
        self.pending.iter().find(|p| p.package == package)
    }
}

/// What a click freezes of the vector: the selected set S, each package at
/// its frozen candidate, and the excluded set X, each at its installed
/// version. Together they are the whole vector; on the full row X is
/// empty.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    /// The vector's observation this selection was made from.
    pub vector: i64,
    /// `(package, frozen candidate)`, sorted.
    pub selected: Vec<(String, String)>,
    /// `(package, frozen installed version)`, sorted.
    pub excluded: Vec<(String, String)>,
}

/// Why a selection cannot be made.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct SelectionError(pub String);

impl Selection {
    /// The selection of `vector` (observation `seq`) that excludes
    /// `excluded`: each named package must be pending, and at least one
    /// package must stay selected.
    pub fn of(seq: i64, vector: &Vector, excluded: &[String]) -> Result<Selection, SelectionError> {
        let excluded: BTreeSet<&str> = excluded.iter().map(String::as_str).collect();
        if let Some(x) = excluded.iter().find(|x| vector.get(x).is_none()) {
            return Err(SelectionError(format!("{x} is not pending on the host")));
        }
        let (mut selected, mut kept) = (Vec::new(), Vec::new());
        for p in &vector.pending {
            if excluded.contains(p.package.as_str()) {
                kept.push((p.package.clone(), p.installed.clone()));
            } else {
                selected.push((p.package.clone(), p.candidate.clone()));
            }
        }
        if selected.is_empty() {
            return Err(SelectionError("no package is selected".into()));
        }
        Ok(Selection {
            vector: seq,
            selected,
            excluded: kept,
        })
    }

    /// The selected packages' names.
    pub fn selected_names(&self) -> Vec<String> {
        self.selected.iter().map(|(p, _)| p.clone()).collect()
    }

    /// Two sets that are the vector's whole, each sorted and apart.
    pub fn valid(&self, vector: &Vector) -> bool {
        let sorted = |v: &[(String, String)]| v.windows(2).all(|w| w[0].0 < w[1].0);
        let mut names: Vec<&str> = self
            .selected
            .iter()
            .chain(&self.excluded)
            .map(|(p, _)| p.as_str())
            .collect();
        names.sort_unstable();
        let whole: Vec<&str> = vector.pending.iter().map(|p| p.package.as_str()).collect();
        sorted(&self.selected)
            && sorted(&self.excluded)
            && !self.selected.is_empty()
            && names == whole
            && self
                .selected
                .iter()
                .all(|(p, c)| vector.get(p).is_some_and(|v| v.candidate == *c))
            && self
                .excluded
                .iter()
                .all(|(p, i)| vector.get(p).is_some_and(|v| v.installed == *i))
    }
}

/// When apt cannot plan the selection without removing a package, what it
/// would remove and what it holds back.
pub use ud_root_proto::Blocked;

/// What the plan's effect set means for the click.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanVerdict {
    /// It meets every rule: the signed effect set.
    Ok,
    /// *Changed since the click*: a package of S at another candidate, or
    /// one outside S and X changed (it became pending after the click).
    ChangedSinceClick(String),
    /// *Excluded package needed*: the plan changes a package of X.
    ExcludedNeeded { excluded: String },
    /// Removal or holdback: *needs decision*, before any change, listing
    /// them.
    NeedsDecision(Blocked),
}

/// The plan's effect set judged against the click's selection, before
/// anything changes. `installed`: dpkg's installed packages now,
/// by name. `blocked`: the wrapper could not plan S without a removal.
pub fn judge_plan(
    sel: &Selection,
    installed: &BTreeMap<String, String>,
    effects: &[Effect],
    blocked: Option<&Blocked>,
) -> PlanVerdict {
    if let Some(b) = blocked {
        return PlanVerdict::NeedsDecision(b.clone());
    }
    let removed: Vec<String> = effects
        .iter()
        .filter(|e| e.candidate.is_none())
        .map(|e| e.package.clone())
        .collect();
    if !removed.is_empty() {
        return PlanVerdict::NeedsDecision(Blocked {
            remove: removed,
            held_back: Vec::new(),
        });
    }
    let excluded: BTreeMap<&str, &str> = sel
        .excluded
        .iter()
        .map(|(p, v)| (p.as_str(), v.as_str()))
        .collect();
    if let Some(e) = effects
        .iter()
        .find(|e| excluded.contains_key(e.package.as_str()))
    {
        return PlanVerdict::ExcludedNeeded {
            excluded: e.package.clone(),
        };
    }
    let selected: BTreeMap<&str, &str> = sel
        .selected
        .iter()
        .map(|(p, v)| (p.as_str(), v.as_str()))
        .collect();
    for e in effects {
        match selected.get(e.package.as_str()) {
            Some(frozen) if e.candidate.as_deref() != Some(*frozen) => {
                return PlanVerdict::ChangedSinceClick(format!(
                    "{} would go to {}, not its frozen candidate {frozen}",
                    e.package,
                    e.candidate.as_deref().unwrap_or("nothing")
                ));
            }
            Some(_) => {}
            None if e.installed.is_none() && !installed.contains_key(&e.package) => {}
            None => {
                return PlanVerdict::ChangedSinceClick(format!(
                    "{} would change too: it became pending after the click",
                    e.package
                ));
            }
        }
    }
    let mut held_back = Vec::new();
    for (p, frozen) in &sel.selected {
        let planned = effects.iter().any(|e| e.package == *p);
        if !planned && installed.get(p).map(String::as_str) != Some(frozen) {
            held_back.push(p.clone());
        }
    }
    if !held_back.is_empty() {
        return PlanVerdict::NeedsDecision(Blocked {
            remove: Vec::new(),
            held_back,
        });
    }
    PlanVerdict::Ok
}

/// dpkg's record of one package after the upgrade.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct After {
    pub version: Option<String>,
    /// dpkg's status, `install ok installed` when healthy.
    pub status: Option<String>,
}

/// The per-package post-checks: each effect at its version and `install ok
/// installed`; every selected package at its frozen candidate; `dpkg
/// --audit` names none of them; nothing removed; every package of X at its
/// frozen version. The failures, each named; empty, they passed.
pub fn post_checks(
    sel: &Selection,
    effects: &[Effect],
    after: &BTreeMap<String, After>,
    audit: &str,
) -> Vec<String> {
    let mut failures = Vec::new();
    let healthy = |p: &str, v: &str| {
        after.get(p).is_some_and(|a| {
            a.version.as_deref() == Some(v) && a.status.as_deref() == Some("install ok installed")
        })
    };
    for e in effects {
        match &e.candidate {
            Some(c) if !healthy(&e.package, c) => failures.push(format!(
                "dpkg does not record {} at {c}, install ok installed",
                e.package
            )),
            Some(_) => {}
            None => failures.push(format!("{} was removed", e.package)),
        }
    }
    for (p, c) in &sel.selected {
        if !effects.iter().any(|e| e.package == *p) && !healthy(p, c) {
            failures.push(format!(
                "the selected {p} is not at its frozen candidate {c}, install ok installed"
            ));
        }
    }
    let kept = |p: &str, v: &str| {
        after.get(p).is_some_and(|a| {
            a.version.as_deref() == Some(v)
                && matches!(
                    a.status.as_deref(),
                    Some("install ok installed" | "hold ok installed")
                )
        })
    };
    for (p, v) in &sel.excluded {
        if !kept(p, v) {
            failures.push(format!("the excluded {p} is not at its frozen version {v}"));
        }
    }
    let named: Vec<&str> = audit
        .split(|c: char| c.is_whitespace() || c == ':' || c == ',')
        .collect();
    for e in effects {
        if named.contains(&e.package.as_str()) {
            failures.push(format!("dpkg --audit names {}", e.package));
        }
    }
    failures
}

/// One tracked item of a host as a system click freezes it: an apt card's
/// packages (none for another update method) and the typed health checks
/// the run reads: the service unit of a system item only, as the wrapper
/// never addresses a user manager.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tracked {
    pub record_id: String,
    pub packages: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http: Option<TrackedHttp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compose: Option<TrackedCompose>,
    /// A user-level item's account, whose user manager holds `unit`
    /// (PLAN Task 33 Batch 5): read through that account's own login.
    /// `None`: a system item, its unit the system manager's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
}

/// How the checker classed a tracked item's card (PLAN Task 33 Batch 5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrackedClass {
    /// A system item: its unit is the system manager's.
    System,
    /// A user-level item of this account.
    User(String),
    /// Not classed by the accepted check: a card with an install root
    /// tracks no unit.
    Unknown,
}

/// A tracked container item's compose check as a system click freezes it:
/// its compose file and services.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrackedCompose {
    pub file: String,
    pub services: Vec<String>,
}

/// A tracked item's `http` check as a system click freezes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrackedHttp {
    pub port: u16,
    pub path: String,
    pub statuses: Vec<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_contains: Option<String>,
}

impl TrackedHttp {
    pub fn expect(&self) -> crate::machine::HttpExpect {
        crate::machine::HttpExpect {
            statuses: self.statuses.clone(),
            body_contains: self.body_contains.clone(),
        }
    }
}

/// The host's tracked items as a system click freezes them: each record
/// of `cat` on `host` that `eligible` admits (in the saved scope and
/// accepted by the checker), sorted by record id.
pub fn tracked(
    cat: &crate::catalog::Catalog,
    host: &str,
    eligible: impl Fn(&crate::catalog::Record) -> Option<TrackedClass>,
) -> Vec<Tracked> {
    let mut tracked: Vec<Tracked> = cat
        .records()
        .iter()
        .filter(|r| r.host == host)
        .filter_map(|r| {
            let class = eligible(r)?;
            let m = r.machine.as_ref()?;
            let packages = match &m.update {
                crate::machine::Update::Apt { packages } => packages.clone(),
                _ => Vec::new(),
            };
            let compose = match &m.update {
                crate::machine::Update::Container {
                    compose_file,
                    services,
                } => Some(TrackedCompose {
                    file: compose_file.clone(),
                    services: services.clone(),
                }),
                _ => None,
            };
            let (has_unit, account) = match class {
                TrackedClass::System => (true, None),
                TrackedClass::User(a) => (true, Some(a)),
                TrackedClass::Unknown => (crate::checker::install_root(m).is_none(), None),
            };
            let t = Tracked {
                record_id: r.id.clone(),
                packages,
                unit: m.health.unit.clone().filter(|_| has_unit),
                account: account.filter(|_| m.health.unit.is_some()),
                process: crate::checker::process_path(m),
                http: m.health.http.as_ref().map(|h| TrackedHttp {
                    port: h.port,
                    path: h.path.clone(),
                    statuses: h.expect.statuses.clone(),
                    body_contains: h.expect.body_contains.clone(),
                }),
                compose,
            };
            let checked =
                t.unit.is_some() || t.process.is_some() || t.http.is_some() || t.compose.is_some();
            (checked || !t.packages.is_empty()).then_some(t)
        })
        .collect();
    tracked.sort_by(|a, b| a.record_id.cmp(&b.record_id));
    tracked
}

/// The digest of the tracked items a page showed, which its click must
/// find unchanged.
pub fn tracked_sha256(tracked: &[Tracked]) -> String {
    use sha2::{Digest, Sha256};
    let bytes = serde_json::to_vec(tracked).unwrap_or_default();
    Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The health units a system click may restart: every tracked item's
/// health unit whose item's packages the frozen selection changes, each
/// unit once, sorted.
pub fn restartable_of(sel: &Selection, tracked: &[Tracked]) -> Vec<String> {
    let selected: BTreeSet<&str> = sel.selected.iter().map(|(p, _)| p.as_str()).collect();
    let mut units: Vec<String> = tracked
        .iter()
        .filter(|t| t.packages.iter().any(|p| selected.contains(p.as_str())))
        .filter_map(|t| t.unit.clone())
        .collect();
    units.sort();
    units.dedup();
    units
}

/// Every package of every tracked item whose health unit is in `restart`:
/// the packages a guarded unit action of the run must find as expected.
pub fn guarded_packages(tracked: &[Tracked], restart: &[String]) -> BTreeSet<String> {
    tracked
        .iter()
        .filter(|t| t.unit.as_ref().is_some_and(|u| restart.contains(u)))
        .flat_map(|t| t.packages.iter().cloned())
        .collect()
}

/// The machine sections a system row's run works with, synthetic as no
/// card stands behind the row: the selected packages as an apt update,
/// read by `dpkg_version` of the first, no health check and no backup
/// paths of their own.
pub fn sections(
    sel: &Selection,
) -> Result<crate::machine::MachineSections, crate::card::CardError> {
    let first = sel
        .selected
        .first()
        .map(|(p, _)| p.clone())
        .unwrap_or_default();
    let table = |v: serde_json::Value| -> Option<toml::Table> { toml::Table::try_from(v).ok() };
    let packages: Vec<String> = sel.selected_names();
    crate::machine::MachineSections::from_tables(
        crate::machine::SectionTables {
            installed: table(serde_json::json!({ "template": "dpkg_version", "package": first })),
            upstream: table(serde_json::json!({
                "adapter": "apt_candidate", "package": first, "scheme": "debian", "channel": "stable",
            })),
            update: table(serde_json::json!({ "kind": "apt", "packages": packages })),
            health: Some(toml::Table::new()),
            backup: Some(toml::Table::new()),
        },
        &crate::templates::ProbeRegistry::builtin(),
    )
}
