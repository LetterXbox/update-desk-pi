//! What `systemctl show` says of units: for the dependencies outside the
//! affected set before installation ([`safe_outside`]), and for the live
//! check after the package step ([`live_check`]).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Duration;

use ud_root_proto::grammar::{detail_path_ok, show_list, show_path_ok};
use ud_root_proto::{REBOOT_TARGETS, Refusal, SYSTEMD_SPECIAL_UNITS};

use super::check::{self, Disk, DiskFile, Exempt, Found};
use super::layout::Layout;
use super::names::{self, Name, Scope};
use super::{
    DEP_SUFFIXES, GENERATED_PATH, Source, UnitRefusal, dpkg, owner_of_dir, parse, run, trusted_exec,
};
use crate::systemd::SYSTEMCTL;

/// The properties read (**designer's call**): step 7's four actions and
/// five dependencies, and also `Upholds` and `Triggers`, which start units
/// too; `Names` for aliases; `LoadState` and `NeedDaemonReload` to know the
/// view is what systemd would load; `FragmentPath` and `DropInPaths` for
/// the passive exemption.
pub(crate) const PROPERTIES: &str = "Id,Names,LoadState,NeedDaemonReload,FragmentPath,DropInPaths,SuccessAction,FailureAction,StartLimitAction,JobTimeoutAction,Requires,Wants,BindsTo,OnFailure,OnSuccess,Upholds,Triggers";

// Service's directed effect graph uses the installed systemd D-Bus Unit
// interface, plus applicable type-specific unit references. Apt is unchanged.
// The seven DEPENDENCIES below are also required; service selects effect directions.
pub(crate) const SERVICE_RELATIONS: &[&str] = &[
    "Following",
    "Requisite",
    "PartOf",
    "RequiredBy",
    "RequisiteOf",
    "WantedBy",
    "BoundBy",
    "UpheldBy",
    "ConsistsOf",
    "Conflicts",
    "ConflictedBy",
    "Before",
    "After",
    "OnSuccessOf",
    "OnFailureOf",
    "TriggeredBy",
    "PropagatesReloadTo",
    "ReloadPropagatedFrom",
    "PropagatesStopTo",
    "StopPropagatedFrom",
    "JoinsNamespaceOf",
    "SliceOf",
];
const SERVICE_CONTROLS: &[&str] = &[
    "OnSuccessJobMode",
    "OnFailureJobMode",
    "StopWhenUnneeded",
    "RefuseManualStart",
    "RefuseManualStop",
    "CollectMode",
    "ActiveState",
    "Job",
];
fn service_type_properties(name: &str) -> &'static [&'static str] {
    match name.rsplit_once('.').map(|(_, ty)| ty) {
        Some("socket") => &["Slice", "Accept"],
        Some("service" | "mount" | "swap" | "slice" | "scope") => &["Slice"],
        Some("path" | "timer") => &["Unit"],
        _ => &[],
    }
}

const DEPENDENCIES: [&str; 7] = [
    "Requires",
    "Wants",
    "BindsTo",
    "OnFailure",
    "OnSuccess",
    "Upholds",
    "Triggers",
];

/// Bounds (**designer's calls**): units per call, units in all, output per
/// call, time per call.
const BATCH: usize = 64;
const MAX_SHOWN: usize = 4096;
const SHOW_CAP: usize = 8 << 20;
const SHOW_TIME: Duration = Duration::from_secs(30);

fn failed() -> UnitRefusal {
    UnitRefusal::new(Refusal::UnitQueryFailed, None, Source::System)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unshown {
    Unanswered,
    Unreadable,
}

impl From<Unshown> for UnitRefusal {
    fn from(_: Unshown) -> UnitRefusal {
        failed()
    }
}

impl From<Unshown> for crate::Fail {
    fn from(u: Unshown) -> crate::Fail {
        UnitRefusal::from(u).into()
    }
}

/// One unit as `systemctl show` reports it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Shown {
    pub id: String,
    pub names: Vec<String>,
    pub load: String,
    pub need_reload: bool,
    pub fragment: String,
    pub dropins: Vec<String>,
    pub actions: Vec<String>,
    pub job_timeout_action: Option<String>,
    pub deps: Vec<String>,
    pub service_complete: bool,
    pub active: String,
    pub job: String,
    pub accept: bool,
    pub stop_when_unneeded: bool,
    pub relations: BTreeMap<String, Vec<String>>,
    pub hook_modes: BTreeMap<String, String>,
}

/// The elements of a list property (`Names`, dependencies, relations),
/// decoded exactly by [`show_list`] (systemd 257 quotes a name with an
/// escape, `"a\\x2db.service"`), each then a valid unit name, or the
/// whole block refuses. The apt check and the service verb's queries
/// share it (regression fix, PLAN Task 27): names are stored in their
/// canonical, unquoted form, so a quoted and a bare spelling of one name
/// compare equal wherever names are compared.
fn unit_list(v: &str) -> Result<Vec<String>, ()> {
    show_list(v)
        .filter(|names| names.iter().all(|n| Name::parse(n).is_some()))
        .ok_or(())
}

/// Parses the blocks of `systemctl show -p … -- a b …`: one per unit asked,
/// in order, separated by blank lines, each naming the unit it answers.
pub(crate) fn parse_show(asked: &[String], out: &str) -> Result<Vec<Shown>, ()> {
    let mut blocks: Vec<Vec<&str>> = vec![Vec::new()];
    for l in out.lines() {
        if l.is_empty() {
            if blocks.last().is_some_and(|b| !b.is_empty()) {
                blocks.push(Vec::new());
            }
        } else if let Some(b) = blocks.last_mut() {
            b.push(l);
        }
    }
    if blocks.last().is_some_and(Vec::is_empty) {
        blocks.pop();
    }
    if blocks.len() != asked.len() {
        return Err(());
    }
    let mut v = Vec::new();
    for (name, block) in asked.iter().zip(blocks) {
        let mut s = Shown::default();
        let mut have = BTreeSet::new();
        let mut actions = BTreeMap::new();
        for l in block {
            let (k, val) = l.split_once('=').ok_or(())?;
            if !have.insert(k) {
                return Err(());
            }
            match k {
                "Id" => s.id = val.to_owned(),
                "Names" => s.names = unit_list(val)?,
                "LoadState" => s.load = val.to_owned(),
                "ActiveState" => {
                    if !matches!(
                        val,
                        "active"
                            | "reloading"
                            | "inactive"
                            | "failed"
                            | "activating"
                            | "deactivating"
                            | "maintenance"
                            | "refreshing"
                    ) {
                        return Err(());
                    }
                    s.active = val.to_owned();
                }
                "Job" => s.job = val.to_owned(),
                "NeedDaemonReload" => {
                    s.need_reload = match val {
                        "yes" => true,
                        "no" => false,
                        _ => return Err(()),
                    }
                }
                "FragmentPath" => s.fragment = val.to_owned(),
                "DropInPaths" => {
                    // A list too, decoded exactly: a drop-in under an
                    // escaped unit name, or one whose file name holds a
                    // space, `$` or a quote, is quoted (review P188). Only
                    // the passive exemption opens these paths, as files
                    // (`check::read_disk_file`); a control character
                    // refuses ([`show_path_ok`], **designer's call**).
                    s.dropins = show_list(val)
                        .filter(|paths| paths.iter().all(|p| show_path_ok(p)))
                        .ok_or(())?;
                }
                k if parse::ACTION_KEYS.contains(&k) => {
                    if k == "JobTimeoutAction" {
                        s.job_timeout_action = Some(val.to_owned());
                    }
                    actions.insert(k, val.to_owned());
                }
                k if DEPENDENCIES.contains(&k) => {
                    let names = unit_list(val)?;
                    s.deps.extend(names.clone());
                    s.relations.insert(k.into(), names);
                }
                "Following" | "Slice" | "Unit" => {
                    let names = unit_list(val)?;
                    if names.len() > 1 {
                        return Err(());
                    }
                    s.relations.insert(k.into(), names);
                }
                k if SERVICE_RELATIONS.contains(&k) => {
                    s.relations.insert(k.into(), unit_list(val)?);
                }
                "OnSuccessJobMode" | "OnFailureJobMode" => {
                    s.hook_modes.insert(k.into(), val.into());
                }
                "Accept" | "StopWhenUnneeded" => {
                    let yes = match val {
                        "yes" => true,
                        "no" => false,
                        _ => return Err(()),
                    };
                    if k == "Accept" {
                        s.accept = yes;
                    } else {
                        s.stop_when_unneeded = yes;
                    }
                }
                "RefuseManualStart" | "RefuseManualStop" if !matches!(val, "yes" | "no") => {
                    return Err(());
                }
                "CollectMode" if !matches!(val, "inactive" | "inactive-or-failed") => {
                    return Err(());
                }
                _ => {}
            }
        }
        for k in ["Id", "Names", "LoadState", "NeedDaemonReload"] {
            if !have.contains(k) {
                return Err(());
            }
        }
        if s.id != *name && !s.names.contains(name) {
            return Err(());
        }
        s.service_complete = parse::ACTION_KEYS
            .iter()
            .chain(DEPENDENCIES.iter())
            .chain(SERVICE_RELATIONS.iter())
            .chain(SERVICE_CONTROLS.iter())
            .chain(service_type_properties(&s.id).iter())
            .all(|k| have.contains(k))
            && Name::parse(&s.id).is_some()
            && !s.names.is_empty();
        s.actions = actions.into_values().collect();
        v.push(s);
    }
    Ok(v)
}

/// `systemctl show` for `names`, in batches.
pub(crate) fn show(names: &[String]) -> Result<Vec<Shown>, UnitRefusal> {
    Ok(show_properties(names, PROPERTIES)?)
}

pub(crate) fn show_service(name: &str) -> Result<Shown, Unshown> {
    let properties = format!(
        "{PROPERTIES},{},{}{}",
        SERVICE_RELATIONS.join(","),
        SERVICE_CONTROLS.join(","),
        service_type_properties(name)
            .iter()
            .map(|p| format!(",{p}"))
            .collect::<String>()
    );
    show_properties(&[name.to_owned()], &properties)?
        .pop()
        .ok_or(Unshown::Unreadable)
}

pub(crate) fn check_job_timeout(name: &str) -> Result<(), UnitRefusal> {
    let u = show_properties(
        &[name.to_owned()],
        "Id,Names,LoadState,NeedDaemonReload,JobTimeoutAction",
    )?
    .pop()
    .ok_or_else(failed)?;
    if u.need_reload {
        return Err(UnitRefusal::new(
            Refusal::UnitViewStale,
            None,
            Source::System,
        ));
    }
    if u.load != "loaded"
        || Name::parse(&u.id).is_none()
        || u.names.is_empty()
        || u.job_timeout_action.is_none()
    {
        return Err(failed());
    }
    if u.job_timeout_action.as_deref() != Some("none") {
        return Err(UnitRefusal::new(
            Refusal::UnitQueuedJobUnsafe,
            None,
            Source::System,
        ));
    }
    Ok(())
}

fn show_properties(names: &[String], properties: &str) -> Result<Vec<Shown>, Unshown> {
    let mut out = Vec::new();
    for chunk in names.chunks(BATCH) {
        let mut args = vec![
            "show".to_owned(),
            format!("--property={properties}"),
            "--".to_owned(),
        ];
        args.extend(chunk.iter().cloned());
        let (st, bytes) =
            run::capture(SYSTEMCTL, &args, SHOW_CAP, SHOW_TIME).map_err(|_| Unshown::Unanswered)?;
        if !st.success() {
            return Err(Unshown::Unanswered);
        }
        let text = String::from_utf8(bytes).map_err(|_| Unshown::Unreadable)?;
        out.extend(parse_show(chunk, &text).map_err(|()| Unshown::Unreadable)?);
    }
    Ok(out)
}

fn all_names(u: &Shown) -> impl Iterator<Item = &String> {
    std::iter::once(&u.id).chain(u.names.iter())
}

fn special(u: &Shown) -> bool {
    all_names(u).any(|n| SYSTEMD_SPECIAL_UNITS.contains(&n.as_str()))
}

fn path_of(p: &str) -> Option<String> {
    detail_path_ok(p).then(|| p.to_owned())
}

/// A unit's own state, apart from what it pulls in: refused when the view
/// is stale (in any state) or the unit failed to load; `Ok(false)` when it
/// loads nothing (not found, masked), so nothing is followed.
fn loads(u: &Shown, path: Option<&String>) -> Result<bool, UnitRefusal> {
    let at = |code| UnitRefusal::new(code, path.cloned(), Source::System);
    // A stale view first, whatever the state: a unit masked or not found
    // as loaded may be neither once systemd reloads (review P150-C4).
    if u.need_reload {
        return Err(at(Refusal::UnitViewStale));
    }
    match u.load.as_str() {
        "not-found" | "masked" => Ok(false),
        "loaded" | "merged" | "stub" => Ok(true),
        _ => Err(at(Refusal::UnitLoadError)),
    }
}

/// Before installation: each dependency of the affected set that lies
/// outside it must be safe as `systemctl show` reads it now, following
/// what it pulls in: no action other than `none`, no name (or alias) that
/// is a reboot target or a shutdown or special-boot unit, loaded or not
/// found, and a view that is current. Units the set covers are judged by
/// their files instead. The refusal names the file whose dependency led
/// there. Returns how many units were read.
pub(crate) fn safe_outside(
    roots: &[(String, Option<String>)],
    covered: &dyn Fn(&str) -> bool,
    forbidden: &BTreeSet<String>,
) -> Result<usize, UnitRefusal> {
    if roots.is_empty() {
        return Ok(0);
    }
    trusted_exec(SYSTEMCTL)?;
    let mut seen: BTreeSet<String> = BTreeSet::new();
    // Review P286-C1: no unit's depth changes its refusal, so the queue
    // keeps none.
    let mut queue: VecDeque<(String, Option<String>)> = VecDeque::new();
    for (n, p) in roots {
        if seen.insert(n.clone()) {
            queue.push_back((n.clone(), p.clone()));
        }
    }
    let mut shown = 0;
    while !queue.is_empty() {
        let batch: Vec<(String, Option<String>)> =
            (0..BATCH).filter_map(|_| queue.pop_front()).collect();
        shown += batch.len();
        if shown > MAX_SHOWN {
            return Err(UnitRefusal::new(
                Refusal::UnitCheckLimit,
                None,
                Source::System,
            ));
        }
        let names: Vec<String> = batch.iter().map(|b| b.0.clone()).collect();
        for (u, (_, path)) in show(&names)?.iter().zip(&batch) {
            let at = |code| UnitRefusal::new(code, path.clone(), Source::System);
            // Review P286-C1: whatever the depth, a reboot target or
            // shutdown unit reached is the reboot dependency's refusal, and
            // an action other than `none` the reboot action's, so the desk
            // stops for the owner's approval on either.
            if all_names(u).any(|n| forbidden.contains(n)) {
                return Err(at(Refusal::UnitRebootDependency));
            }
            if !loads(u, path.as_ref())? {
                continue;
            }
            if !u.actions.iter().all(|a| parse::action_safe(a)) {
                return Err(at(Refusal::UnitRebootAction));
            }
            for d in &u.deps {
                if forbidden.contains(d) {
                    return Err(at(Refusal::UnitRebootDependency));
                }
                if !covered(d) && seen.insert(d.clone()) {
                    queue.push_back((d.clone(), path.clone()));
                }
            }
        }
    }
    Ok(shown)
}

/// A passed live check: how many units `systemctl show` read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveChecked {
    pub shown: usize,
}

/// systemd's `list-units` matches a unit's own name, never an alias.
fn affected(owners: &BTreeSet<String>) -> Result<Vec<String>, UnitRefusal> {
    let mut by_type: BTreeMap<String, BTreeSet<&String>> = BTreeMap::new();
    for o in owners {
        let ty = Name::parse(o).map_or_else(|| o.clone(), |n| n.ty);
        by_type.entry(ty).or_default().insert(o);
    }
    let mut v = Vec::new();
    for (ty, owners) in by_type {
        let names = loaded(&ty)?;
        if names.len() > MAX_SHOWN {
            return Err(UnitRefusal::new(
                Refusal::UnitCheckLimit,
                None,
                Source::System,
            ));
        }
        for (name, u) in names.iter().zip(show(&names)?) {
            let applies = std::iter::once(name)
                .chain(all_names(&u))
                .filter_map(|n| Name::parse(n))
                .flat_map(|n| names::dropin_names(&n))
                .any(|d| owners.contains(&d));
            if applies {
                v.push(name.clone());
            }
        }
    }
    Ok(v)
}

fn loaded(ty: &str) -> Result<Vec<String>, UnitRefusal> {
    let args = vec![
        "list-units".to_owned(),
        "--all".to_owned(),
        "--plain".to_owned(),
        "--no-legend".to_owned(),
        "--full".to_owned(),
        "--".to_owned(),
        format!("*.{ty}"),
    ];
    let (st, out) = run::capture(SYSTEMCTL, &args, SHOW_CAP, SHOW_TIME).map_err(|_| failed())?;
    if !st.success() {
        return Err(failed());
    }
    let text = String::from_utf8(out).map_err(|_| failed())?;
    let mut v = Vec::new();
    for l in text.lines().filter(|l| !l.trim().is_empty()) {
        let first = l.split_whitespace().next().ok_or_else(failed)?;
        let n = Name::parse(first).ok_or_else(failed)?;
        if n.ty != ty {
            return Err(failed());
        }
        v.push(first.to_owned());
    }
    Ok(v)
}

/// The live check after a package step (DESIGN 14.4, 14.13): `units` (the
/// plan's [`super::Checked::units`]) and every unit generators wrote
/// (`/run/systemd/generator`, `generator.early`, `generator.late`), read
/// through `systemctl show` and followed through what they pull in, as
/// step 7 reads them: no action other than `none`, no reboot target or
/// shutdown or special-boot unit among what they pull in, a current view.
/// A template, a dash-prefix name (`foo-.service`) and a whole type
/// (`service`, of a generated `service.d/`) stand for the loaded units
/// their drop-ins apply to, by any of those units' names; a dash-prefix
/// name that can be a unit is judged itself too (a slice's cannot: systemd
/// loads it only as an error). **Passive exemption:** a
/// shutdown or special-boot unit among these, whose unit file is the
/// installed `systemd` package's unmodified, is not judged by its merged
/// properties; its drop-ins are read file by file instead (no action, and
/// no dependency at all), and the entries of its `.wants/`, `.requires/`
/// and `.upholds/` directories are followed like any dependency. As a
/// dependency it is never exempt. A failure here is a parser mismatch for
/// Part C2 to report, and the item goes to restore.
pub fn live_check(units: &[String]) -> Result<LiveChecked, UnitRefusal> {
    trusted_exec(SYSTEMCTL)?;
    trusted_exec(dpkg::DPKG_QUERY)?;
    let mut roots: BTreeSet<String> = BTreeSet::new();
    let mut owners: BTreeSet<String> = BTreeSet::new();
    let mut take = |s: &str| match Name::parse(s) {
        Some(n) => {
            if n.names_many() {
                owners.insert(s.to_owned());
            }
            if !n.is_template() && !n.is_slice_prefix() {
                roots.insert(s.to_owned());
            }
        }
        None if names::is_type_name(s) => {
            owners.insert(s.to_owned());
        }
        None => {}
    };
    for u in units {
        take(u);
    }
    let generated = Disk::load(&GENERATED_PATH)?;
    for l in &generated.dirs {
        for name in l.entries.keys() {
            if Name::parse(name).is_some() {
                take(name);
            } else if let Some(o) = owner_of_dir(name) {
                take(&o);
            }
        }
    }
    roots.extend(affected(&owners)?);
    let layout = Layout::load()?;
    let mut disk = Disk::load(&layout.dirs)?;
    let mut exempt = Exempt::new(layout);
    let forbidden: BTreeSet<String> = REBOOT_TARGETS
        .iter()
        .chain(SYSTEMD_SPECIAL_UNITS.iter())
        .map(|s| (*s).to_owned())
        .collect();
    let mut seen: BTreeSet<String> = roots.clone();
    let mut queue: VecDeque<(String, Option<String>, bool)> =
        roots.iter().map(|r| (r.clone(), None, true)).collect();
    let mut shown = 0;
    while !queue.is_empty() {
        let batch: Vec<(String, Option<String>, bool)> =
            (0..BATCH).filter_map(|_| queue.pop_front()).collect();
        shown += batch.len();
        if shown > MAX_SHOWN {
            return Err(UnitRefusal::new(
                Refusal::UnitCheckLimit,
                None,
                Source::System,
            ));
        }
        let names: Vec<String> = batch.iter().map(|b| b.0.clone()).collect();
        for (u, (_, from, root)) in show(&names)?.iter().zip(&batch) {
            let own = path_of(&u.fragment);
            // Refusals name the root's unit file when following a
            // dependency, the unit's own otherwise.
            let path = if *root { own.clone() } else { from.clone() };
            let at = |code| UnitRefusal::new(code, path.clone(), Source::System);
            if !*root && all_names(u).any(|n| forbidden.contains(n)) {
                return Err(at(Refusal::UnitRebootDependency));
            }
            if !loads(u, path.as_ref())? {
                continue;
            }
            let passive =
                *root && special(u) && !u.fragment.is_empty() && exempt.disk(&u.fragment)?;
            let mut deps: Vec<String> = Vec::new();
            if passive {
                for p in &u.dropins {
                    if let DiskFile::Bytes(b) = check::read_disk_file(p)? {
                        let parsed = parse::parse(&b).map_err(|_| {
                            UnitRefusal::new(Refusal::UnitUnreadable, path_of(p), Source::Disk)
                        })?;
                        let mut found = Found::default();
                        let scope = Scope::Unit(Name::parse(&u.id).ok_or_else(failed)?);
                        check::assess(&parsed, p, &Source::Disk, &scope, &u.id, true, &mut found)
                            .map_err(|r| UnitRefusal {
                            path: path_of(p),
                            ..r
                        })?;
                    }
                }
                for n in all_names(u) {
                    let Some(nn) = Name::parse(n) else { continue };
                    for d in names::dropin_names(&nn) {
                        for l in 0..disk.dirs.len() {
                            let dir = disk.dirs[l].dir;
                            for suffix in DEP_SUFFIXES {
                                let sub = format!("{d}{suffix}");
                                for e in disk.sub(dir, &sub)? {
                                    if Name::parse(&e).is_some_and(|t| !t.is_template())
                                        && !exempt.dep_entry(&format!("{dir}/{sub}/{e}"))?
                                    {
                                        deps.push(e);
                                    }
                                }
                            }
                        }
                    }
                }
            } else {
                // Review P286-C1: a dependency's action as the root's.
                if !u.actions.iter().all(|a| parse::action_safe(a)) {
                    return Err(at(Refusal::UnitRebootAction));
                }
                deps.clone_from(&u.deps);
            }
            for d in deps {
                if forbidden.contains(&d) {
                    return Err(at(Refusal::UnitRebootDependency));
                }
                if seen.insert(d.clone()) {
                    queue.push_back((d, path.clone(), false));
                }
            }
        }
    }
    Ok(LiveChecked { shown })
}

/// The relations held as one unit name, compared exactly; every other
/// relation is a multi-valued dependency, inverse-dependency or ordering
/// property, compared as a set (review P330's ruling on (c)).
const SCALAR_RELATIONS: [&str; 3] = ["Following", "Slice", "Unit"];

/// Review P330's ruling on (c): whether a re-read view is the judged one.
/// `Names`, the derived dependencies and each multi-valued relation
/// (dependencies, their inverses and the orderings: `RequiredBy`, `Before`,
/// `After` and the rest) compare as sets, per property, so a reorder by
/// systemd's hash order passes, while a member added or removed, or moved
/// from one property to another (`Before` to `After`), does not. Everything
/// else compares exactly: the scalar relations ([`SCALAR_RELATIONS`]), the
/// action values, the job modes, the states, the job, and ordered lists
/// such as `DropInPaths`. No unit is named as an exception.
pub(crate) fn same_view(a: &Shown, b: &Shown) -> bool {
    fn set(v: &[String]) -> BTreeSet<&String> {
        v.iter().collect()
    }
    let relations = a.relations.len() == b.relations.len()
        && a.relations.iter().all(|(k, va)| {
            b.relations.get(k).is_some_and(|vb| {
                if SCALAR_RELATIONS.contains(&k.as_str()) {
                    va == vb
                } else {
                    set(va) == set(vb)
                }
            })
        });
    relations
        && a.id == b.id
        && set(&a.names) == set(&b.names)
        && a.load == b.load
        && a.need_reload == b.need_reload
        && a.fragment == b.fragment
        && a.dropins == b.dropins
        && a.actions == b.actions
        && a.job_timeout_action == b.job_timeout_action
        && set(&a.deps) == set(&b.deps)
        && a.service_complete == b.service_complete
        && a.active == b.active
        && a.job == b.job
        && a.accept == b.accept
        && a.stop_when_unneeded == b.stop_when_unneeded
        && a.hook_modes == b.hook_modes
}

/// Review P329 (the coordinator's fact 1): the properties in which `now`
/// differs from `before`, for the wrapper's log when a judged unit's view
/// moved. A list property names the elements added (`+`) and removed (`-`);
/// any other property its old and new value. Each value is scrubbed to
/// printable ASCII and cut at [`DIFF_VALUE`] bytes; at most [`DIFF_ITEMS`]
/// entries are returned, the last one counting the rest.
pub(crate) fn differences(before: &Shown, now: &Shown) -> Vec<String> {
    fn scrub(v: &str) -> String {
        let mut out: String = v
            .chars()
            .map(|c| {
                if c.is_ascii_graphic() || c == ' ' {
                    c
                } else {
                    '?'
                }
            })
            .take(DIFF_VALUE)
            .collect();
        if v.chars().count() > DIFF_VALUE {
            out.push_str("...");
        }
        out
    }
    // A set property (review P330's ruling on (c)): the members added and
    // removed; the same members in another order are no difference.
    fn list(out: &mut Vec<String>, name: &str, a: &[String], b: &[String]) {
        let old: BTreeSet<&String> = a.iter().collect();
        let new: BTreeSet<&String> = b.iter().collect();
        let mut parts: Vec<String> = new
            .difference(&old)
            .map(|e| format!("+{}", scrub(e)))
            .collect();
        parts.extend(old.difference(&new).map(|e| format!("-{}", scrub(e))));
        if !parts.is_empty() {
            out.push(format!("{name}: {}", parts.join(" ")));
        }
    }
    // An ordered property: the whole old and new lists.
    fn ordered(out: &mut Vec<String>, name: &str, a: &[String], b: &[String]) {
        if a != b {
            let show = |v: &[String]| v.iter().map(|e| scrub(e)).collect::<Vec<_>>().join(" ");
            out.push(format!("{name}: [{}] -> [{}]", show(a), show(b)));
        }
    }
    fn value(out: &mut Vec<String>, name: &str, a: &str, b: &str) {
        if a != b {
            out.push(format!("{name}: {:?} -> {:?}", scrub(a), scrub(b)));
        }
    }
    let yn = |b: bool| if b { "yes" } else { "no" };
    let mut out = Vec::new();
    value(&mut out, "Id", &before.id, &now.id);
    list(&mut out, "Names", &before.names, &now.names);
    value(&mut out, "LoadState", &before.load, &now.load);
    value(
        &mut out,
        "NeedDaemonReload",
        yn(before.need_reload),
        yn(now.need_reload),
    );
    value(&mut out, "FragmentPath", &before.fragment, &now.fragment);
    ordered(&mut out, "DropInPaths", &before.dropins, &now.dropins);
    // `actions` holds the action properties' values in their names' order.
    let mut keys = parse::ACTION_KEYS;
    keys.sort_unstable();
    if before.actions.len() == keys.len() && now.actions.len() == keys.len() {
        for (k, (a, b)) in keys.iter().zip(before.actions.iter().zip(&now.actions)) {
            value(&mut out, k, a, b);
        }
    } else {
        ordered(&mut out, "actions", &before.actions, &now.actions);
    }
    value(
        &mut out,
        "JobTimeoutAction",
        before.job_timeout_action.as_deref().unwrap_or(""),
        now.job_timeout_action.as_deref().unwrap_or(""),
    );
    value(
        &mut out,
        "complete",
        yn(before.service_complete),
        yn(now.service_complete),
    );
    value(&mut out, "ActiveState", &before.active, &now.active);
    value(&mut out, "Job", &before.job, &now.job);
    value(&mut out, "Accept", yn(before.accept), yn(now.accept));
    value(
        &mut out,
        "StopWhenUnneeded",
        yn(before.stop_when_unneeded),
        yn(now.stop_when_unneeded),
    );
    let keys: BTreeSet<&String> = before
        .relations
        .keys()
        .chain(now.relations.keys())
        .collect();
    for k in keys {
        let empty = Vec::new();
        let (a, b) = (
            before.relations.get(k).unwrap_or(&empty),
            now.relations.get(k).unwrap_or(&empty),
        );
        if before.relations.contains_key(k) != now.relations.contains_key(k) {
            out.push(format!("{k}: present -> {}", now.relations.contains_key(k)));
        } else if SCALAR_RELATIONS.contains(&k.as_str()) {
            ordered(&mut out, k, a, b);
        } else {
            list(&mut out, k, a, b);
        }
    }
    // `deps` is derived from the relations; listed when it moved as a set.
    list(&mut out, "dependencies", &before.deps, &now.deps);
    let keys: BTreeSet<&String> = before
        .hook_modes
        .keys()
        .chain(now.hook_modes.keys())
        .collect();
    for k in keys {
        value(
            &mut out,
            k,
            before.hook_modes.get(k).map_or("", String::as_str),
            now.hook_modes.get(k).map_or("", String::as_str),
        );
    }
    if out.len() > DIFF_ITEMS {
        let rest = out.len() - (DIFF_ITEMS - 1);
        out.truncate(DIFF_ITEMS - 1);
        out.push(format!("and {rest} more"));
    }
    out
}
/// The bounds of [`differences`] (**designer's call**).
const DIFF_VALUE: usize = 160;
const DIFF_ITEMS: usize = 24;

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| (*x).to_owned()).collect()
    }

    const BLOCK: &str = "Id=demo.service\nNames=demo.service alias.service\nLoadState=loaded\nNeedDaemonReload=no\nFragmentPath=/usr/lib/systemd/system/demo.service\nDropInPaths=\nSuccessAction=none\nFailureAction=none\nStartLimitAction=none\nJobTimeoutAction=none\nRequires=sysinit.target\nWants=\nBindsTo=\nOnFailure=\nOnSuccess=\nUpholds=\nTriggers=\n";

    /// Review P329 (fact 1): a moved view names each property that
    /// differs, lists by element and values old to new, scrubbed and
    /// bounded; equal views name none.
    #[test]
    fn differences_name_each_moved_property() {
        let mut a = Shown {
            id: "demo.service".into(),
            active: "active".into(),
            ..Shown::default()
        };
        a.relations
            .insert("After".into(), s(&["session-1.scope", "basic.target"]));
        assert!(differences(&a, &a.clone()).is_empty());
        let mut b = a.clone();
        b.relations
            .insert("After".into(), s(&["basic.target", "session-2.scope"]));
        b.active = "deactivating".into();
        b.job = "7\u{1b}x".into();
        assert_eq!(
            differences(&a, &b),
            [
                "ActiveState: \"active\" -> \"deactivating\"",
                "Job: \"\" -> \"7?x\"",
                "After: +session-2.scope -session-1.scope",
            ]
        );
        // Review P330's ruling on (c): the same members in another order
        // are no difference; an ordered list's reorder is, old and new.
        let mut c = a.clone();
        c.relations
            .insert("After".into(), s(&["basic.target", "session-1.scope"]));
        assert!(differences(&a, &c).is_empty());
        c.dropins = s(&["/b.conf", "/a.conf"]);
        let mut c2 = c.clone();
        c2.dropins = s(&["/a.conf", "/b.conf"]);
        assert_eq!(
            differences(&c, &c2),
            ["DropInPaths: [/b.conf /a.conf] -> [/a.conf /b.conf]"]
        );
        let mut d = a.clone();
        d.fragment = "x".repeat(400);
        let long = differences(&a, &d);
        assert!(long[0].len() < 220 && long[0].contains("..."), "{long:?}");
        let mut e = a.clone();
        for k in 0..40 {
            e.hook_modes.insert(format!("K{k:02}"), "fail".into());
        }
        let many = differences(&a, &e);
        assert_eq!(many.len(), DIFF_ITEMS);
        assert_eq!(many[DIFF_ITEMS - 1], "and 17 more");
    }

    /// Review P330's ruling on (c): set membership per property for the
    /// names, the derived dependencies and the multi-valued relations;
    /// exact for scalar relations, ordered lists, actions, job modes and
    /// state.
    #[test]
    fn same_view_compares_relations_as_sets_per_property() {
        let mut a = Shown {
            id: "z-late.service".into(),
            names: s(&["z-late.service", "alias.service"]),
            deps: s(&["a.target", "b.target"]),
            dropins: s(&["/etc/x.d/a.conf", "/etc/x.d/b.conf"]),
            actions: s(&["none", "none", "none", "none"]),
            active: "active".into(),
            ..Shown::default()
        };
        for (k, v) in [
            ("Before", &["shutdown.target", "session-1.scope"][..]),
            ("After", &["basic.target", "session-2.scope"][..]),
            ("RequiredBy", &["x.service", "y.service"][..]),
            ("Slice", &["system.slice"][..]),
        ] {
            a.relations.insert(k.into(), s(v));
        }
        assert!(same_view(&a, &a.clone()));
        // Reorders pass.
        let mut r = a.clone();
        r.names.reverse();
        r.deps.reverse();
        for k in ["Before", "After", "RequiredBy"] {
            r.relations.get_mut(k).unwrap().reverse();
        }
        assert!(same_view(&a, &r));
        // A member added, removed, or moved from Before to After refuses.
        let changed = |f: &dyn Fn(&mut Shown)| {
            let mut b = a.clone();
            f(&mut b);
            same_view(&a, &b)
        };
        assert!(!changed(&|b| b
            .relations
            .get_mut("After")
            .unwrap()
            .push("session-3.scope".into())));
        assert!(!changed(&|b| {
            b.relations.get_mut("RequiredBy").unwrap().pop();
        }));
        assert!(!changed(&|b| {
            let x = b.relations.get_mut("Before").unwrap().pop().unwrap();
            b.relations.get_mut("After").unwrap().push(x);
        }));
        assert!(!changed(&|b| {
            b.relations.remove("RequiredBy");
        }));
        assert!(!changed(&|b| b.names.push("other.service".into())));
        assert!(!changed(&|b| b.deps.push("c.target".into())));
        // Exact: a scalar relation, an ordered list, actions, state, job.
        assert!(!changed(
            &|b| *b.relations.get_mut("Slice").unwrap() = s(&["user.slice"])
        ));
        assert!(!changed(&|b| b.dropins.reverse()));
        assert!(!changed(&|b| b.actions[1] = "reboot".into()));
        assert!(!changed(&|b| b.active = "deactivating".into()));
        assert!(!changed(&|b| b.job = "7".into()));
        assert!(!changed(&|b| {
            b.hook_modes
                .insert("OnFailureJobMode".into(), "replace".into());
        }));
    }

    #[test]
    fn blocks_in_order_each_naming_its_unit() {
        let out = format!(
            "{BLOCK}\n{}",
            BLOCK.replace(
                "Id=demo.service\nNames=demo.service alias.service",
                "Id=b.service\nNames=b.service"
            )
        );
        let v = parse_show(&s(&["alias.service", "b.service"]), &out).unwrap();
        assert_eq!(v[0].id, "demo.service");
        assert_eq!(v[0].deps, ["sysinit.target"]);
        assert_eq!(v[1].id, "b.service");
        // Too few or too many blocks, a block for another unit, a missing
        // or repeated property, a bad name: refused.
        assert!(parse_show(&s(&["demo.service"]), &out).is_err());
        assert!(parse_show(&s(&["other.service", "b.service"]), &out).is_err());
        assert!(
            parse_show(
                &s(&["demo.service"]),
                &BLOCK.replace("NeedDaemonReload=no\n", "")
            )
            .is_err()
        );
        assert!(parse_show(&s(&["demo.service"]), &format!("{BLOCK}Id=x.service\n")).is_err());
        assert!(parse_show(&s(&["demo.service"]), &BLOCK.replace("Wants=", "Wants=a b")).is_err());
        assert!(
            parse_show(
                &s(&["demo.service"]),
                &BLOCK.replace("DropInPaths=", "DropInPaths=x.conf")
            )
            .is_err()
        );
    }

    #[test]
    fn show_lists_unquote_escaped_names_strictly() {
        // systemctl prints: Wants="a@b\\x2dc.service" d.service
        let quoted = BLOCK.replace("Wants=\n", "Wants=\"a@b\\\\x2dc.service\" d.service\n");
        // One parser for the apt check and the service verb (regression
        // fix): the quoted name is a dependency like the bare one.
        let v = parse_show(&s(&["demo.service"]), &quoted).unwrap();
        assert_eq!(v[0].relations["Wants"], ["a@b\\x2dc.service", "d.service"]);
        assert_eq!(
            v[0].deps,
            ["sysinit.target", "a@b\\x2dc.service", "d.service"]
        );
        // The bare spelling (older systemd) parses to the same names.
        let bare = BLOCK.replace("Wants=\n", "Wants=a@b\\x2dc.service d.service\n");
        assert_eq!(parse_show(&s(&["demo.service"]), &bare).unwrap(), v);
        // Names="x\\x2dy.service" reboot.target: the asked name and an
        // alias, compared in canonical form.
        let names = BLOCK.replace(
            "Names=demo.service alias.service",
            "Names=\"x\\\\x2dy.service\" reboot.target",
        );
        let v = parse_show(&s(&["x\\x2dy.service"]), &names).unwrap();
        assert_eq!(v[0].names, ["x\\x2dy.service", "reboot.target"]);
        // Every dependency list, for the apt check's properties.
        for k in DEPENDENCIES {
            let block = BLOCK.replace(&format!("\n{k}="), &format!("\n{k}=\"a\\\\x2db.service\" "));
            let v = parse_show(&s(&["demo.service"]), &block).unwrap();
            assert!(v[0].deps.contains(&"a\\x2db.service".to_owned()), "{k}");
        }
        // DropInPaths="/run/systemd/generator/a\\x2db.device.d/50-x.conf"
        let dropin = BLOCK.replace(
            "DropInPaths=\n",
            "DropInPaths=\"/run/systemd/generator/a\\\\x2db.device.d/50-x.conf\" /etc/x.conf\n",
        );
        let v = parse_show(&s(&["demo.service"]), &dropin).unwrap();
        assert_eq!(
            v[0].dropins,
            [
                "/run/systemd/generator/a\\x2db.device.d/50-x.conf",
                "/etc/x.conf"
            ]
        );
        // Review P188: a file name with a space, `$`, `` ` `` or a quote is
        // a valid drop-in, printed quoted with `\$`, `` \` `` and `\"`:
        // DropInPaths="/etc/systemd/system/demo.service.d/50-\$local x.conf" "/run/a\`b\".conf"
        let dropin = BLOCK.replace(
            "DropInPaths=\n",
            "DropInPaths=\"/etc/systemd/system/demo.service.d/50-\\$local x.conf\" \"/run/a\\`b\\\".conf\"\n",
        );
        let v = parse_show(&s(&["demo.service"]), &dropin).unwrap();
        assert_eq!(
            v[0].dropins,
            [
                "/etc/systemd/system/demo.service.d/50-$local x.conf",
                "/run/a`b\".conf"
            ]
        );
        // Not absolute, a lone backslash, an unescaped `$` inside quotes, a
        // stray quote, a control character (**designer's call**) or a
        // quoted space split across words: refused.
        for bad in [
            "\"x.conf\"",
            "\"/a\\x2db.conf\"",
            "\"/a$b.conf\"",
            "/a\"b.conf",
            "\"/a\\nb.conf\"",
            "\"/a\\033b.conf\"",
            "\"/a b.conf",
            "/a b.conf\"",
        ] {
            let block = BLOCK.replace("DropInPaths=\n", &format!("DropInPaths={bad}\n"));
            assert!(parse_show(&s(&["demo.service"]), &block).is_err(), "{bad}");
        }
        // Only whole-word quotes with systemd's escapes; any other escape,
        // a stray quote or an invalid name refuses, in a dependency list
        // and in Names.
        for bad in [
            "\"a\\x2db.service\"",
            "\"a\\\\\\x2db.service\"",
            "\"a\\\"b.service\"",
            "\"a$b.service\"",
            "\"a`b.service\"",
            "\"a.service",
            "a.service\"",
            "\"\"",
            "\"a b.service\"",
            "a\"b.service",
            "\"a\\\\x2db\"",
        ] {
            let block = BLOCK.replace("Wants=\n", &format!("Wants={bad}\n"));
            assert!(parse_show(&s(&["demo.service"]), &block).is_err(), "{bad}");
            let block = BLOCK.replace(
                "Names=demo.service alias.service",
                &format!("Names=demo.service {bad}"),
            );
            assert!(parse_show(&s(&["demo.service"]), &block).is_err(), "{bad}");
        }
    }

    #[test]
    fn systemctl_257_show_of_debian_13_units() {
        let out = "Id=ssh.service\nNames=ssh.service sshd.service\nRequires=sysinit.target -.mount system.slice\nWants=sshd-keygen.service\nBindsTo=\nUpholds=\nOnSuccess=\nOnFailure=\nTriggers=\nLoadState=loaded\nFragmentPath=/usr/lib/systemd/system/ssh.service\nDropInPaths=\nNeedDaemonReload=no\n\nId=dbus.socket\nNames=dbus.socket\nRequires=system.slice sysinit.target -.mount\nWants=\nBindsTo=\nUpholds=\nOnSuccess=\nOnFailure=\nTriggers=dbus.service\nLoadState=loaded\nFragmentPath=/usr/lib/systemd/system/dbus.socket\nDropInPaths=\nNeedDaemonReload=no\n\nId=docker.service\nNames=docker.service\nRequires=system.slice sysinit.target docker.socket\nWants=containerd.service network-online.target\nBindsTo=\nUpholds=\nOnSuccess=\nOnFailure=\nTriggers=\nLoadState=loaded\nFragmentPath=/usr/lib/systemd/system/docker.service\nDropInPaths=\nNeedDaemonReload=no\n\nId=system-getty.slice\nNames=system-getty.slice\nRequires=system.slice\nWants=\nBindsTo=\nUpholds=\nOnSuccess=\nOnFailure=\nTriggers=\nLoadState=loaded\nFragmentPath=\nDropInPaths=\nNeedDaemonReload=no\n";
        let asked = [
            "sshd.service",
            "dbus.socket",
            "docker.service",
            "system-getty.slice",
        ]
        .map(str::to_owned);
        let v = parse_show(&asked, out).unwrap();
        assert_eq!(v[0].names, ["ssh.service", "sshd.service"]);
        assert_eq!(v[1].relations["Triggers"], ["dbus.service"]);
        assert_eq!(
            v[2].relations["Wants"],
            ["containerd.service", "network-online.target"]
        );
        assert_eq!(v[3].fragment, "");
    }
}
