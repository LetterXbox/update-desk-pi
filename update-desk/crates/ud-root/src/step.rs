//! The apt verbs' step inside the request's unit (PLAN Task 27 Part C2a;
//! DESIGN 14.4 *As built (Part C2a)*).
//!
//! `act` launches the apt verbs (all but Part D's restore) as Part B
//! launches every action, a transient unit, whose command is this
//! wrapper's fixed `apt-step <id>`: Part B's "the wrapper re-executing
//! itself inside the unit", gated like `record-result`. The sudo rule
//! cannot reach it (it allows no arguments), and it runs only inside the
//! request's own unit (its control group). It performs exactly the `act`
//! that `act` verified and stored (`<id>.act`), at most once (`<id>.step`),
//! and writes what it concluded to `<id>.outcome`, which `status` returns.
//! Its own progress lines, and apt's output, go to the unit's output file.
//!
//! **Order** (DESIGN 14.4's table; review P158):
//! - `apt-refresh`: `apt-get update`.
//! - `apt-plan`: dpkg has no unfinished work; simulate the request; download
//!   the set, every package pinned at its simulated version; find the
//!   downloads in the archive cache; run the unit check on them, and the
//!   unpack-time bound ([`unpack::check`], review P164-C1).
//! - `apt-upgrade`: no unfinished work; simulate the request and refuse a
//!   removal or a set other than the signed one; simulate again with the
//!   signed set pinned (the final simulation), which must give it again;
//!   download it pinned; find, hash, unit check, unpack-time bound, hash
//!   again; no unfinished work again; the await-interest check
//!   ([`check_awaiting`]); write the checked transaction (with the judged
//!   await-interest set) and the provisional *changed* outcome; the
//!   package step, pinned, with the `apt-verify` hook binding what apt
//!   hands dpkg to the checked files, the interests to the judged set and
//!   the unpack-time bound to the database under apt's lock, and triggers
//!   deferred ([`apt::NO_TRIGGERS`]); the database and the interests
//!   checked after it ([`after_dpkg`]); the trigger stage, under our
//!   frontend lock; then the live check on the units the unit check
//!   judged, the await-interest packages' and the trigger recipients'
//!   included.
//!
//! - `apt-plan-install` and `apt-install` (PLAN Task 27 Part C2b): as
//!   `apt-plan` and `apt-upgrade`, resolving `install --no-remove`, so new
//!   packages may come in.
//! - `apt-plan-repair`: dpkg's pending set (`apt::pending_set`), the
//!   simulation of `-f install --no-remove`, sharing no package with it,
//!   the download pinned, and the unit check on both, the pending packages
//!   as dpkg's versions on disk.
//! - `apt-repair`: that plan against the signed pending set and effect
//!   set; dpkg's frontend lock taken ([`Frontend`], review P164-C2); under
//!   it, the pending set again, the await-interest check, the checked
//!   transaction (when `-f install` installs anything) and the provisional
//!   outcome, the interests read again, then `dpkg --no-triggers
//!   --configure -a` (told `DPKG_FRONTEND_LOCKED`), then the database and
//!   the interests checked ([`after_dpkg`]), and the trigger stage; the
//!   lock released; then, if the set is not empty, `-f install` simulated
//!   again, no unfinished work, the await-interest check again (the
//!   checked transaction rewritten with its set), the package step pinned
//!   with the hook and checked, and the trigger stage again, under the lock
//!   again; then, once, the live check.
//! - `apt-keep`: [`crate::store`].
//! - `backup` (the apt kind, PLAN Task 27 Part D1): [`crate::backup`];
//!   the path kind (Part D2a) likewise, its paths read by
//!   [`crate::paths`].
//! - `restore path` and `discard-replaced` (Part D2a): [`crate::paths`].
//! - `restore` (the apt kind): the run's own backup read and verified; no
//!   unfinished work; the set the manifest determines (downgrades from the
//!   kept files, removals of the packages the run newly installed); one
//!   simulation of exactly that request, which must give that set; the
//!   kept files unit checked as candidates and the unpack-time bound with
//!   the named removals allowed; then `apt-install`'s path from the
//!   pending-work check on, the hook taking the kept files by path, the
//!   downgrades and exactly the named removals; then the check of what was
//!   restored ([`restore`]).
//!
//! **What bounds execution** is not one claim but a list (review P164;
//! DESIGN 14.4, *What dpkg can run, and how each is bounded*), each way
//! dpkg can run a script of an installed package outside the set with its
//! bound: a trigger run ahead of time only for an await-interest consumer
//! ([`crate::interest`], review P163-C1), so every await-interest package
//! on disk is judged before each dpkg run of ours and none may be
//! unjudged after it; a trigger run otherwise only in a named round, the
//! recipient judged first; disappearance, deconfiguration for `Breaks`
//! and removal for `Conflicts` refused before the package step
//! ([`unpack::check`]); a configure only of the set (the hook) or of the
//! signed pending set, read under our frontend lock, which no other
//! frontend can change before dpkg runs ([`frontend`]). The residuals are
//! DESIGN's: notably, between apt releasing its lock after the package
//! step and the trigger stage taking ours, a reinstall of a judged
//! package at the same version is invisible.
//!
//! **The trigger stage** ([`triggers`], review P162-C1, P163-C2,
//! P164-C2), after each dpkg run of ours that succeeded, under our
//! frontend lock from its first read to its last: the database must be as
//! that run left it, and the interests judged; then at most
//! [`TRIGGER_ROUNDS`] rounds, each unit checking every package with
//! pending triggers (`t`, or `W` with pending triggers) the unit check has
//! not judged, at its installed version, *before* any of its scripts
//! runs, then `dpkg --no-triggers --triggers-only <those packages>` and
//! the checks after it; then no unfinished work.
//!
//! **A stale view** (`unit_view_stale`): one `systemctl daemon-reload` and
//! one plan again, never a loop; the live check likewise gets one reload,
//! and so does each recipient's check.

use std::ffi::OsStr;
use std::io::Write;

use std::collections::{BTreeMap, BTreeSet};
use ud_root_proto::grammar::{detail_path_ok, request_id_ok};

use ud_root_proto::{
    Act, Effect, Outcome, PackageVersion, REQUESTS_DIR, Refusal, Refused, Verb, same_effect_set,
};

use crate::apt::{self, Mode, Out, PackageStatus, RunFail, package_of};
use crate::backup::{self, Restorable, on_disk};
use crate::checks::{self, Want};
use crate::frontend::{self, Frontend};
use crate::state::{self, Lock, Phase, Stored};
use crate::units::{Checked, Downloaded, unit_check};
use crate::verify::{CheckedFile, CheckedSet, sha256_file};
use crate::{Fail, interest, systemd, units, unpack, verbs};

/// The step's argument: `ud-root apt-step <id>`.
pub(crate) const STEP_ARG: &str = "apt-step";

/// A progress line for the log (the unit's output file).
fn note(line: &str) {
    let _ = writeln!(std::io::stdout(), "ud-root: {line}");
}

/// A refusal as an outcome holds it: the detail only if it is a plain path
/// (**designer's call**: a download's `%3a` is not, so it is dropped there;
/// the log line names it).
fn refused(f: &Fail) -> Refused {
    Refused {
        code: f.code,
        detail: f.detail.clone().filter(|d| detail_path_ok(d)),
    }
}

/// Why the step stopped, with the package concerned and the effect set
/// simulated so far.
struct Stopped {
    fail: Fail,
    package: Option<String>,
    effects: Option<Vec<Effect>>,
}

impl From<Fail> for Stopped {
    fn from(fail: Fail) -> Stopped {
        Stopped {
            fail,
            package: None,
            effects: None,
        }
    }
}

impl From<(Fail, Option<String>)> for Stopped {
    fn from((fail, package): (Fail, Option<String>)) -> Stopped {
        Stopped {
            fail,
            package,
            effects: None,
        }
    }
}

impl Stopped {
    fn with(mut self, effects: &[Effect]) -> Stopped {
        self.effects = Some(effects.to_vec());
        self
    }

    /// Logs it and records it in `o`.
    fn into_outcome(self, o: &mut Outcome) {
        let d = self.fail.detail.as_deref().unwrap_or("-");
        let p = self.package.as_deref().unwrap_or("-");
        note(&format!("refused: {} {d} {p}", self.fail.code.as_str()));
        o.refused = Some(refused(&self.fail));
        o.package = self.package;
        if self.effects.is_some() {
            o.effect_set = self.effects;
        }
    }
}

fn apt_fail(e: RunFail) -> Fail {
    Fail::new(match e {
        RunFail::TooLarge => Refusal::AptOutputUnparsed,
        RunFail::Start | RunFail::Timeout => Refusal::AptFailed,
    })
}

fn simulate(mode: Mode, packages: &[String]) -> Result<Vec<Effect>, Fail> {
    simulate_with_purges(mode, packages).map(|(effects, _)| effects)
}

/// The simulation's effect set, and the packages of its `Purg` lines,
/// which the effect set does not tell from removals (review P168-C1).
fn simulate_with_purges(
    mode: Mode,
    packages: &[String],
) -> Result<(Vec<Effect>, Vec<String>), Fail> {
    note("simulating");
    let ran = apt::run(
        &apt::simulate_args(mode, packages),
        Out::Capture(apt::SIMULATE_CAP),
        Some(apt::SIMULATE_TIME),
    )
    .map_err(apt_fail)?;
    if !ran.status.success() {
        return Err(ran.failure());
    }
    let effects = apt::parse_simulation(&ran.stdout).map_err(Fail::new)?;
    Ok((effects, apt::purges(&ran.stdout)))
}

fn download(mode: Mode, pins: &[String]) -> Result<(), Fail> {
    note("downloading");
    let ran = apt::run(
        &apt::download_args(mode, pins),
        Out::Inherit,
        Some(apt::DOWNLOAD_TIME),
    )
    .map_err(apt_fail)?;
    if ran.status.success() {
        Ok(())
    } else {
        Err(ran.failure())
    }
}

fn pending() -> Result<(), Stopped> {
    note("checking that dpkg has no unfinished work");
    apt::pending_work().map_err(Stopped::from)
}

/// The downloads' SHA-256, in order.
fn hashes(debs: &[Downloaded]) -> Result<Vec<String>, Fail> {
    debs.iter()
        .map(|d| sha256_file(&d.path).ok_or_else(|| Fail::at(Refusal::InsecurePath, &d.path)))
        .collect()
}

/// A plan that passed: its effect set, what the unit check judged, and
/// the checked transaction (and, for a repair, the pending set).
struct Planned {
    effects: Vec<Effect>,
    pending: Vec<PackageVersion>,
    checked: Checked,
    set: CheckedSet,
}

/// The downloads of `effects` located, then [`check_files`].
fn check_downloads(
    effects: &[Effect],
    check: &[Effect],
) -> Result<(Checked, CheckedSet), (Fail, Option<String>)> {
    let debs = apt::locate(effects).map_err(|f| (f, None))?;
    check_files(effects, check, debs, &BTreeSet::new())
}

/// The candidates' files `debs` (downloads, or the restore's kept files)
/// hashed, unit checked with `check` (the effect set, and for a repair its
/// pending packages too), checked for what unpacking them does to
/// installed packages outside `effects` ([`unpack::check`], review
/// P164-C1, naming the package; `removing`, the restore's named removals,
/// Part D1), and hashed again.
fn check_files(
    effects: &[Effect],
    check: &[Effect],
    debs: Vec<Downloaded>,
    removing: &BTreeSet<String>,
) -> Result<(Checked, CheckedSet), (Fail, Option<String>)> {
    let before = hashes(&debs).map_err(|f| (f, None))?;
    note("checking units");
    let checked = unit_check(check, &debs).map_err(|u| (Fail::from(u), None))?;
    note("checking what unpacking does to other installed packages");
    let pairs: Vec<(&str, &str)> = debs
        .iter()
        .map(|d| (d.package.as_str(), d.path.as_str()))
        .collect();
    unpack::check(effects, &pairs, removing)?;
    // The bytes the checks read are the bytes recorded.
    for (d, h) in debs.iter().zip(&before) {
        if sha256_file(&d.path).as_ref() != Some(h) {
            return Err((Fail::at(Refusal::AptTransactionMismatch, &d.path), None));
        }
    }
    let files = debs
        .into_iter()
        .zip(before)
        .map(|(d, sha256)| CheckedFile {
            package: d.package,
            version: d.version,
            path: d.path,
            sha256,
        })
        .collect();
    Ok((
        checked,
        CheckedSet {
            effects: effects.to_vec(),
            files,
            awaiting: Vec::new(),
            restore: false,
            vector: Vec::new(),
        },
    ))
}

/// The signed set, if any, against the simulation of the request: no
/// removal, the same set, and the final simulation of the signed set
/// pinned giving it again.
fn against_signed(mode: Mode, effects: &[Effect], signed: Option<&[Effect]>) -> Result<(), Fail> {
    let Some(signed) = signed else {
        return Ok(());
    };
    if effects.iter().any(|e| e.candidate.is_none()) {
        return Err(Fail::new(Refusal::AptRemoval));
    }
    if !same_effect_set(signed, effects) {
        return Err(Fail::new(Refusal::EffectSetChanged));
    }
    if !signed.is_empty() && !same_effect_set(signed, &simulate(mode, &apt::pins(signed))?) {
        return Err(Fail::new(Refusal::EffectSetChanged));
    }
    Ok(())
}

/// `apt-plan`, `apt-plan-install` (`signed` none), `apt-upgrade` and
/// `apt-install`: no unfinished work; the simulation of the request;
/// against the signed set; the download, pinned; the files checked.
fn plan_once(
    mode: Mode,
    packages: &[String],
    signed: Option<&[Effect]>,
) -> Result<Planned, Stopped> {
    pending()?;
    // Review P331 (the sweep, finding 2's class): the signed set is compared
    // with the simulation here, before the unit check that can reload
    // systemd (`check_downloads`); the comparison vector was compared
    // before planning, and is again under apt's lock in the hook.
    let effects = simulate(mode, packages)?;
    let stop = |f: Fail| Stopped::from(f).with(&effects);
    against_signed(mode, &effects, signed).map_err(stop)?;
    let pins = apt::pins(&effects);
    if !pins.is_empty() {
        download(mode, &pins).map_err(stop)?;
    }
    let (checked, set) = check_downloads(&effects, &effects)
        .map_err(|(f, package)| Stopped { package, ..stop(f) })?;
    Ok(Planned {
        effects,
        pending: Vec::new(),
        checked,
        set,
    })
}

/// The pending set dpkg has now (`apt::pending_set`), with the full read
/// it came from.
fn read_pending() -> Result<(Vec<PackageStatus>, Vec<PackageVersion>), Stopped> {
    let all = apt::statuses()?;
    let pending = apt::pending_set(&all)?;
    Ok((all, pending))
}

/// `apt-plan-repair` (`signed` none) and `apt-repair` (PLAN Task 27 Part
/// C2b): dpkg's pending set (the signed one, for `apt-repair`); the
/// simulation of `-f install`, sharing no package with the pending set;
/// against the signed set; the download, pinned; the files checked, with
/// the pending packages judged as dpkg's versions on disk.
fn plan_repair_once(signed: Option<(&[PackageVersion], &[Effect])>) -> Result<Planned, Stopped> {
    note("reading dpkg's pending packages");
    let (_, pending) = read_pending()?;
    if signed.is_some_and(|(p, _)| p != pending.as_slice()) {
        return Err(Fail::new(Refusal::PendingSetChanged).into());
    }
    let effects = simulate(Mode::Repair, &[])?;
    let stop = |f: Fail| Stopped::from(f).with(&effects);
    if let Some(e) = effects
        .iter()
        .find(|e| pending.iter().any(|p| p.package == e.package))
    {
        return Err(Stopped {
            package: Some(e.package.clone()),
            ..stop(Fail::new(Refusal::RepairUnsupported))
        });
    }
    against_signed(Mode::Repair, &effects, signed.map(|(_, e)| e)).map_err(stop)?;
    let pins = apt::pins(&effects);
    if !pins.is_empty() {
        download(Mode::Repair, &pins).map_err(stop)?;
    }
    // The pending packages' files are on disk at dpkg's recorded version:
    // judged as installed, with nothing downloaded.
    let mut check: Vec<Effect> = effects.clone();
    check.extend(pending.iter().map(|p| Effect {
        package: p.package.clone(),
        installed: Some(p.version.clone()),
        candidate: None,
    }));
    check.sort_by(|a, b| a.package.cmp(&b.package));
    let (checked, set) =
        check_downloads(&effects, &check).map_err(|(f, package)| Stopped { package, ..stop(f) })?;
    Ok(Planned {
        effects,
        pending,
        checked,
        set,
    })
}

fn reload() -> Result<(), Fail> {
    note("systemd's view is stale: one daemon-reload");
    if systemd::daemon_reload() {
        Ok(())
    } else {
        Err(Fail::at(Refusal::UnitQueryFailed, systemd::SYSTEMCTL))
    }
}

/// `plan`, and once more after one `daemon-reload` if the unit check found
/// the view stale.
/// Review P333-2: [`with_reload`] for a guarded request (`vector`, its
/// comparison vector, not empty): its one planning `daemon-reload` runs
/// only under dpkg's frontend lock, right after the whole vector is found
/// to hold again under it, and the lock is kept through the reload. A
/// package another manager moved since the request's earlier comparison is
/// `host_changed`, with the manager never reloaded. The plan after the
/// reload compares the signed set again before its own unit check.
fn with_locked_reload(
    vector: &[ud_root_proto::message::Expected],
    plan: impl Fn() -> Result<Planned, Stopped>,
) -> Result<Planned, Stopped> {
    if vector.is_empty() {
        return with_reload(plan);
    }
    match plan() {
        Err(s) if s.fail.code == Refusal::UnitViewStale => {
            let held = match Frontend::take() {
                Ok(h) => h,
                Err(fail) => return Err(Stopped { fail, ..s }),
            };
            if let Err(x) =
                crate::verify::vector_holds_now(vector, &crate::verify::StatePhase::Settled)
            {
                note("the host is not in the state the desk expects: no reload, nothing installed");
                return Err(Stopped::from(x));
            }
            if let Err(fail) = reload() {
                return Err(Stopped { fail, ..s });
            }
            drop(held);
            plan()
        }
        other => other,
    }
}

fn with_reload(plan: impl Fn() -> Result<Planned, Stopped>) -> Result<Planned, Stopped> {
    match plan() {
        Err(s) if s.fail.code == Refusal::UnitViewStale => {
            if let Err(fail) = reload() {
                return Err(Stopped { fail, ..s });
            }
            plan()
        }
        other => other,
    }
}

/// Review P335 (P333-2, path 1): for a guarded request (`vector` not
/// empty), dpkg's frontend lock taken and the whole comparison vector found
/// settled under it, so a reload made while the lock is held loads nothing
/// another package manager left. A covered package moved is `host_changed`,
/// naming it, with nothing reloaded.
fn compared_lock(vector: &[ud_root_proto::message::Expected]) -> Result<Frontend, Stopped> {
    let held = Frontend::take()?;
    if let Err(x) = crate::verify::vector_holds_now(vector, &crate::verify::StatePhase::Settled) {
        note("the host is not in the state the desk expects: no reload, nothing changed");
        return Err(Stopped::from(x));
    }
    Ok(held)
}

/// The live check, with one `daemon-reload` if it finds the view stale.
fn live(units: &[String]) -> Result<(), Fail> {
    note("live check");
    match units::live_check(units) {
        Ok(_) => Ok(()),
        Err(r) if r.code == Refusal::UnitViewStale => {
            reload()?;
            units::live_check(units).map(|_| ()).map_err(Fail::from)
        }
        Err(r) => Err(r.into()),
    }
}

pub(crate) fn outcome(verb: &str) -> Outcome {
    Outcome {
        verb: verb.to_owned(),
        effect_set: None,
        changed: false,
        complete: true,
        refused: None,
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
    }
}

fn refresh() -> Outcome {
    note("refreshing the package lists");
    let mut o = outcome("apt-refresh");
    let r = apt::run(&apt::update_args(), Out::Inherit, Some(apt::UPDATE_TIME)).map_err(apt_fail);
    let failed = match r {
        Ok(ran) if ran.status.success() => None,
        Ok(ran) => Some(ran.failure()),
        Err(f) => Some(f),
    };
    if let Some(f) = failed {
        Stopped::from(f).into_outcome(&mut o);
    }
    o
}

fn plan_verb(id: &str, verb: &str, mode: Mode, packages: &[String]) -> Outcome {
    let mut o = outcome(verb);
    match with_reload(|| plan_once(mode, packages, None)) {
        Ok(p) => {
            // PLAN Task 33 Batch 1 (DESIGN 15.2.2): `apt-plan` reports the
            // origin of each requested package's candidate.
            if mode == Mode::Upgrade {
                note("resolving the candidates' origins");
                o.origins = Some(crate::origin::resolve(
                    &crate::origin::RealHost { id },
                    &candidates(packages, &p.effects),
                ));
            }
            o.effect_set = Some(p.effects);
        }
        Err(s) => s.into_outcome(&mut o),
    }
    o
}

/// Read from `apt-cache policy`, not a simulated upgrade: apt's simulation
/// leaves out held packages and those it cannot upgrade.
fn vector_verb(id: &str) -> Outcome {
    let mut o = outcome("apt-plan-system");
    let read = (|| -> Result<Vec<Effect>, Stopped> {
        let all = apt::statuses()?;
        let native = apt::native_architecture()?;
        if all
            .iter()
            .any(|s| s.abbrev[1] == b'i' && apt::foreign_instance(&s.binary, &native))
        {
            return Err(Fail::new(Refusal::SystemVectorMultiarch).into());
        }
        let mut installed: BTreeMap<String, String> = BTreeMap::new();
        for s in all.iter().filter(|s| s.abbrev[1] == b'i') {
            installed
                .entry(s.package.clone())
                .or_insert(s.version.clone());
        }
        let names: Vec<String> = installed.keys().cloned().collect();
        note("reading the candidates of the installed packages");
        let policy = apt::policy(&names)?;
        let mut effects = Vec::new();
        for (package, version) in &installed {
            let Some((_, candidate)) = policy.get(package) else {
                continue;
            };
            if candidate == "(none)" || candidate == version || !apt::newer(candidate, version)? {
                continue;
            }
            effects.push(Effect {
                package: package.clone(),
                installed: Some(version.clone()),
                candidate: Some(candidate.clone()),
            });
        }
        if effects.len() > ud_root_proto::verb::MAX_LIST {
            return Err(Fail::new(Refusal::SystemVectorTooLarge).into());
        }
        Ok(effects)
    })();
    match read {
        Ok(effects) => {
            note("resolving the candidates' origins");
            let pairs: Vec<(String, String)> = effects
                .iter()
                .filter_map(|e| Some((e.package.clone(), e.candidate.clone()?)))
                .collect();
            o.origins = Some(crate::origin::resolve(
                &crate::origin::RealHost { id },
                &pairs,
            ));
            o.effect_set = Some(effects);
        }
        Err(s) => s.into_outcome(&mut o),
    }
    o
}

fn solver_simulation(mode: Mode, packages: &[String]) -> Result<Vec<Effect>, Option<apt::Solver>> {
    let ran = apt::run(
        &apt::simulate_args(mode, packages),
        Out::Capture(apt::SIMULATE_CAP),
        Some(apt::SIMULATE_TIME),
    )
    .map_err(|_| None)?;
    if !ran.status.success() {
        return Err(ran.solver);
    }
    apt::parse_simulation(&ran.stdout).map_err(|_| None)
}

fn removals(effects: &[Effect]) -> impl Iterator<Item = String> + '_ {
    effects
        .iter()
        .filter(|x| x.candidate.is_none())
        .map(|x| x.package.clone())
}

fn plan_system_verb(id: &str, packages: &[String]) -> Outcome {
    let o = plan_verb(id, "apt-plan-system", Mode::Upgrade, packages);
    if o.refused
        .as_ref()
        .is_none_or(|r| r.code != Refusal::AptFailed)
    {
        return o;
    }
    if solver_simulation(Mode::Upgrade, packages)
        .err()
        .flatten()
        .is_none()
    {
        return o;
    }
    note("diagnosing what the plan would remove or hold back");
    let mut remove: BTreeSet<String> = BTreeSet::new();
    match solver_simulation(Mode::UpgradeRemoving, packages) {
        Ok(e) => remove.extend(removals(&e)),
        Err(Some(_)) => {}
        Err(None) => return o,
    }
    let mut held_back: BTreeSet<String> = BTreeSet::new();
    for p in packages {
        let one = std::slice::from_ref(p);
        match solver_simulation(Mode::Upgrade, one) {
            Ok(_) => continue,
            Err(Some(_)) => {}
            Err(None) => return o,
        }
        match solver_simulation(Mode::UpgradeRemoving, one) {
            Ok(e) => remove.extend(removals(&e)),
            Err(Some(apt::Solver::Unsatisfiable)) => {
                held_back.insert(p.clone());
            }
            Err(_) => return o,
        }
    }
    let blocked = ud_root_proto::Blocked {
        remove: remove.into_iter().collect(),
        held_back: held_back.into_iter().collect(),
    };
    if !blocked.valid() {
        return o;
    }
    let mut o = outcome("apt-plan-system");
    o.refused = Some(ud_root_proto::Refused {
        code: Refusal::SystemNeedsDecision,
        detail: None,
    });
    o.blocked = Some(blocked);
    o
}

/// Unix seconds now.
fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// The requested packages the effect set gives a candidate: `(package,
/// candidate version)`.
fn candidates(packages: &[String], effects: &[Effect]) -> Vec<(String, String)> {
    effects
        .iter()
        .filter(|e| packages.contains(&e.package))
        .filter_map(|e| Some((e.package.clone(), e.candidate.clone()?)))
        .collect()
}

/// PLAN Task 33 Batch 1 (DESIGN 15.2.2; rulings P314 and P315): the origins
/// the click froze, resolved again inside this call, each equivalent, and
/// the checked file of each frozen package the frozen stanza's package
/// file. The origins as resolved now, or why not and the package.
fn frozen_origins_hold(
    id: &str,
    frozen: &[crate::origin::AptOrigin],
    packages: &[String],
    p: &Planned,
) -> Result<Vec<crate::origin::AptOrigin>, (String, String)> {
    // Review P317-C1: every requested package the effect set installs has
    // a frozen origin, checked here, inside the signed call.
    let installing = candidates(packages, &p.effects);
    let names: Vec<String> = installing.iter().map(|(n, _)| n.clone()).collect();
    ud_root_proto::origin::covered(frozen, &names).map_err(|pkg| {
        (
            pkg,
            "no frozen origin: it became upgradable after the click".to_owned(),
        )
    })?;
    let now = crate::origin::resolve(&crate::origin::RealHost { id }, &installing);
    crate::origin::compare(frozen, &now)?;
    for f in frozen {
        let file = p.set.files.iter().find(|c| c.package == f.package);
        if file.map(|c| &c.sha256) != f.stanza_sha256.as_ref() {
            return Err((
                f.package.clone(),
                "the downloaded package file is not the frozen stanza's".into(),
            ));
        }
    }
    Ok(now)
}

fn plan_repair_verb() -> Outcome {
    let mut o = outcome("apt-plan-repair");
    match with_reload(|| plan_repair_once(None)) {
        Ok(p) => {
            o.effect_set = Some(p.effects);
            o.pending = Some(p.pending);
        }
        Err(s) => s.into_outcome(&mut o),
    }
    o
}

/// The hook's verdict on the package step: its refusal, or none if it
/// accepted; `Err(None)` if it never ran.
fn verdict(id: &str) -> Result<(), Option<Stopped>> {
    match state::read_verdict(id) {
        Some(v) if v.accepted => Ok(()),
        Some(v) => {
            let r = v.refused.unwrap_or(Refused {
                code: Refusal::AptTransactionMismatch,
                detail: None,
            });
            let fail = match r.detail {
                Some(d) => Fail::at(r.code, &d),
                None => Fail::new(r.code),
            };
            Err(Some((fail, v.package).into()))
        }
        None => Err(None),
    }
}

/// The checked transaction for the hook (when it installs anything), then
/// the provisional outcome, both durable before the package step, so a
/// step killed during it reads as changed.
fn before_the_package_step(id: &str, o: &mut Outcome, set: &CheckedSet) -> Result<(), Fail> {
    if !set.effects.is_empty() {
        state::write_checked(id, set)?;
    }
    let provisional = Outcome {
        changed: true,
        complete: false,
        ..o.clone()
    };
    state::write_outcome(id, &provisional)?;
    o.changed = true;
    Ok(())
}

/// apt's package step on `request` (the pins, or the restore's files and
/// removals), bound by the `apt-verify` hook. What went wrong, most
/// serious first: the hook's refusal (then dpkg never ran), apt's failure,
/// or a package step the hook never saw.
fn package_step(id: &str, mode: Mode, request: &[String]) -> Result<(), Stopped> {
    if mode == Mode::UpgradeRemoving {
        return Err(Fail::new(Refusal::BadState).into());
    }
    note("installing");
    let ran = apt::run_install(id, &apt::install_args(id, mode, request));
    let installed = match ran {
        Ok(ran) if ran.status.success() => Ok(()),
        Ok(ran) => Err(ran.failure()),
        Err(e) => Err(apt_fail(e)),
    };
    match (verdict(id), installed) {
        (Err(Some(s)), _) => Err(s),
        (_, Err(f)) => Err(f.into()),
        (Err(None), Ok(())) => {
            note("apt-verify never ran during the package step");
            Err(Fail::new(Refusal::AptTransactionMismatch).into())
        }
        (Ok(()), Ok(())) => Ok(()),
    }
}

/// After every package step that started, whatever it returned (its units
/// may be live): the live check, a refusal there being a parser mismatch.
///
/// Review P329-5: after a guard refusal (`host_changed`, `lock_not_held`)
/// only that refusal is reported: no live check runs, since it may reload
/// systemd. When the hook never accepted, dpkg never ran: the outcome is
/// not *changed* (unless something before the package step changed the
/// host: `changed_before`, the repair's configure), and no live check runs
/// either.
///
/// Review P335 (new finding 1, and P333-2's sweep): a step that succeeded
/// hands over the frontend lock its configure and trigger stage and
/// post-check ran under, still held, and the live check, which may reload
/// systemd, runs under that same lock: no other package manager can change
/// anything between the post-check and the live check, and no lock is
/// taken again (so none can be refused).
///
/// Review P335 (P333-2, path 2): after a guarded request's step that failed
/// once the hook accepted (`guarded`: its comparison vector not empty), the
/// host's state after the failure is not established, so the live check is
/// only read, never followed by a reload: a stale view is noted, and the
/// step's own refusal reported.
fn finish(
    id: &str,
    o: &mut Outcome,
    units: &[String],
    step: Result<Option<Frontend>, Stopped>,
    changed_before: bool,
    guarded: bool,
) {
    // Review P330-5: only a confirmed absence means dpkg never ran; an
    // unreadable marker keeps the step's change evidence.
    let absent = state::acceptance(id) == state::Acceptance::Absent;
    let step = match step {
        Err(s)
            if absent
                || matches!(
                    s.fail.code,
                    Refusal::HostChanged | Refusal::LockNotHeld | Refusal::AcceptanceUnknown
                ) =>
        {
            s.into_outcome(o);
            if absent && !changed_before {
                o.changed = false;
            }
            return;
        }
        other => other,
    };
    let step = match step {
        Err(s) if guarded => {
            failed_live_read(o, units, s);
            return;
        }
        other => other,
    };
    // A step that succeeded: its lock, if any, held through the live check.
    let (_held, step) = match step {
        Ok(h) => (h, Ok(())),
        Err(s) => (None, Err(s)),
    };
    match (live(units), step) {
        (Err(f), _) => {
            note("the live check disagrees with the unit check: a parser mismatch");
            o.parser_mismatch = true;
            Stopped::from(f).into_outcome(o);
        }
        (Ok(()), Err(s)) => s.into_outcome(o),
        (Ok(()), Ok(())) => note("installed; the live check passed"),
    }
}

/// Review P335 (P333-2, path 2): a guarded request's step that failed after
/// the hook accepted: the live check read, with no reload, and the step's
/// own refusal reported (a disagreement other than a stale view is a parser
/// mismatch, as after any step).
fn failed_live_read(o: &mut Outcome, units: &[String], s: Stopped) {
    note("live check, read only after a failed step");
    match units::live_check(units) {
        Ok(_) => {}
        Err(r) if r.code == Refusal::UnitViewStale => note(
            "systemd's view is stale after a failed step: no reload, as the host's state \
             after the failure is not established",
        ),
        Err(r) => {
            note("the live check disagrees with the unit check: a parser mismatch");
            o.parser_mismatch = true;
            Stopped::from(Fail::from(r)).into_outcome(o);
            return;
        }
    }
    s.into_outcome(o);
}

/// `apt-upgrade` and `apt-install`; `frozen`, the origins an
/// `apt-upgrade` carries (PLAN Task 33 Batch 1).
fn install_verb(
    id: &str,
    verb: &str,
    mode: Mode,
    packages: &[String],
    signed: &[Effect],
    frozen: Option<&[crate::origin::AptOrigin]>,
    vector: &[ud_root_proto::message::Expected],
) -> Outcome {
    let mut o = outcome(verb);
    // Review P328: the comparison vector holds before anything is planned
    // (the hook reads it again under apt's lock).
    if let Err(x) = crate::verify::vector_holds_now(vector, &crate::verify::StatePhase::Settled) {
        note("the host is not in the state the desk expects: nothing is installed");
        Stopped::from(x).into_outcome(&mut o);
        return o;
    }
    let p = match with_locked_reload(vector, || plan_once(mode, packages, Some(signed))) {
        Ok(p) => p,
        Err(s) => {
            s.into_outcome(&mut o);
            return o;
        }
    };
    o.effect_set = Some(p.effects.clone());
    if let Some(frozen) = frozen {
        note("resolving the candidates' origins again");
        match frozen_origins_hold(id, frozen, packages, &p) {
            Ok(now) => o.origins = Some(now),
            Err((package, why)) => {
                note(&format!("origin changed: {package}: {why}"));
                Stopped {
                    fail: Fail::new(Refusal::OriginChanged),
                    package: Some(package),
                    effects: None,
                }
                .into_outcome(&mut o);
                return o;
            }
        }
    }
    // Right before the package step, dpkg must still have nothing of its
    // own to finish (review P158-C2), and every package whose trigger dpkg
    // could run ahead of time is judged (review P163-C1), before anything
    // changes.
    let mut judged = Judged::new(&p);
    if let Err(s) = pending().and_then(|()| check_awaiting(&mut judged, vector)) {
        s.into_outcome(&mut o);
        return o;
    }
    // Review P317-C3: the accepted origins' Release files are still valid,
    // on the clock read immediately before the package-changing stage.
    if let Some(package) = o
        .origins
        .as_deref()
        .and_then(|v| ud_root_proto::origin::expired_at(v, unix_now()))
    {
        note(&format!(
            "origin changed: {package}: its Release file has expired"
        ));
        Stopped {
            fail: Fail::new(Refusal::OriginChanged),
            package: Some(package.to_owned()),
            effects: None,
        }
        .into_outcome(&mut o);
        return o;
    }
    let mut set = judged.checked(&p.set);
    set.vector = vector.to_vec();
    if let Err(f) = before_the_package_step(id, &mut o, &set) {
        Stopped::from(f).into_outcome(&mut o);
        return o;
    }
    let step = package_step_checked(
        id,
        mode,
        &p.effects,
        &apt::pins(&p.effects),
        &judged,
        vector,
    )
    .and_then(|(after, held)| {
        locked_configure_and_triggers(&held, &mut judged, &after, &p.effects)?;
        // Review P328: the post-check, still under the lock: every vector
        // package settled, an effect at its candidate, any other unchanged.
        post_check(vector, &p.effects)?;
        // Review P335: the lock kept through the live check.
        Ok(Some(held))
    });
    finish(id, &mut o, &judged.units, step, false, !vector.is_empty());
    o
}

/// One package's entries in dpkg's database, sorted (two for two
/// architectures).
fn by_package(all: &[PackageStatus]) -> BTreeMap<&str, Vec<&PackageStatus>> {
    let mut m: BTreeMap<&str, Vec<&PackageStatus>> = BTreeMap::new();
    for s in all {
        m.entry(s.package.as_str()).or_default().push(s);
    }
    for v in m.values_mut() {
        v.sort();
    }
    m
}

/// One package's instances paired by their architecture, which dpkg keeps
/// once each; `None` where one is not in both.
fn by_instance<'a>(
    a: &[&'a PackageStatus],
    b: &[&'a PackageStatus],
) -> Option<Vec<(&'a PackageStatus, &'a PackageStatus)>> {
    let keyed = |all: &[&'a PackageStatus]| {
        let m: BTreeMap<&'a str, &'a PackageStatus> =
            all.iter().map(|s| (s.architecture.as_str(), *s)).collect();
        (m.len() == all.len()).then_some(m)
    };
    let (x, y) = (keyed(a)?, keyed(b)?);
    (x.keys().eq(y.keys())).then(|| x.into_values().zip(y.into_values()).collect())
}

/// The first package, by name, whose entries differ between `a` and `b`.
fn first_difference(a: &[PackageStatus], b: &[PackageStatus]) -> Option<String> {
    let (x, y) = (by_package(a), by_package(b));
    x.keys()
        .chain(y.keys())
        .find(|k| x.get(*k) != y.get(*k))
        .map(|k| (*k).to_owned())
}

/// What one dpkg run of ours may change in dpkg's database (review
/// P162-C1, P163-C2, P164-C3).
struct Allowed<'a> {
    /// The packages the run installs: not compared (the hook binds them).
    skip: &'a BTreeSet<String>,
    /// The packages the run acted on (the pending set of `--configure -a`,
    /// a round's named recipients) and the judged await-interest packages,
    /// whose triggers dpkg may process ahead of time: any change at their
    /// versions.
    own: &'a BTreeSet<String>,
    /// The packages whose trigger processing may have run (the judged ones
    /// and `own`): an awaited entry naming one may go.
    cleared: &'a BTreeSet<String>,
    /// The await-interest packages after the run, each at a version the
    /// unit check judged (review P164-C3, P165-C3): an awaited entry naming
    /// one may arrive in any package.
    awaiting: &'a BTreeSet<String>,
}

/// Whether one entry of a package outside the run, neither acted on nor a
/// judged await-interest package, may go from `a` to `b` (**designer's
/// call**, review P164-C3), at the same version (compared before): its
/// desired state and error flag unchanged; its pending triggers only
/// growing (an activation recorded); its awaited ones growing only by
/// packages of `awaiting`, those with an await interest in the interest
/// database read after the run and installed at a judged version (an
/// activation attributed to it, as `dpkg-trigger --by-package=<it>
/// --await` does, which runs none of its scripts; review P165-C3: the
/// consumer may be one the transaction installed or upgraded) and
/// otherwise free to shrink; and its status what the lists make it:
/// installed (`i`) with both empty, triggers-pending (`t`) with pending
/// ones only, triggers-awaited (`W`) with awaited ones. A package in any
/// other state (configuration files only, not installed) must not change
/// at all.
fn outside_ok(a: &PackageStatus, b: &PackageStatus, awaiting: &BTreeSet<String>) -> bool {
    if !b"itW".contains(&a.abbrev[1]) {
        return a.abbrev == b.abbrev && a.pending == b.pending && a.awaited == b.awaited;
    }
    let status = match (b.pending.is_empty(), b.awaited.is_empty()) {
        (true, true) => b'i',
        (false, true) => b't',
        (_, false) => b'W',
    };
    a.abbrev[0] == b.abbrev[0]
        && a.abbrev[2] == b.abbrev[2]
        && b.abbrev[1] == status
        && a.pending.iter().all(|t| b.pending.contains(t))
        && b.awaited
            .iter()
            .filter(|w| !a.awaited.contains(w))
            .all(|w| package_of(w).is_some_and(|p| awaiting.contains(p)))
}

/// What one dpkg run of ours changed that it may not (**designer's call**,
/// review P162-C1, P163-C2, P164-C3), the first such package by name.
/// Outside `skip`: every package keeps its entries, their versions and
/// architectures (none appears or disappears); an awaited entry may go only if it names
/// a package of `cleared`; a package of `own` may otherwise change status,
/// flags and trigger lists; every other entry only as [`outside_ok`]
/// allows. This is a consistency check after the fact, not a proof that
/// no script ran: what bounds execution is listed in DESIGN 14.4 (*What
/// dpkg can run, and how each is bounded*). dpkg's own exit status is
/// judged after this.
fn db_change(before: &[PackageStatus], after: &[PackageStatus], ok: &Allowed) -> Option<String> {
    let (a, b) = (by_package(before), by_package(after));
    let cleared = |x: &PackageStatus, y: &PackageStatus| {
        x.awaited
            .iter()
            .filter(|w| !y.awaited.contains(w))
            .all(|w| package_of(w).is_some_and(|p| ok.cleared.contains(p)))
    };
    let changed = |k: &str| {
        if ok.skip.contains(k) {
            return false;
        }
        let (Some(x), Some(y)) = (a.get(k), b.get(k)) else {
            return true;
        };
        let Some(pairs) = by_instance(x, y) else {
            return true;
        };
        if !pairs
            .iter()
            .all(|(p, q)| p.version == q.version && cleared(p, q))
        {
            return true;
        }
        if ok.own.contains(k) {
            return false;
        }
        !pairs.iter().all(|(p, q)| outside_ok(p, q, ok.awaiting))
    };
    a.keys()
        .chain(b.keys())
        .find(|k| changed(k))
        .map(|k| (*k).to_owned())
}

/// `dpkg <args>`, with no bound of its own, like the package step, under
/// our frontend lock (`_held`, review P164-C2): dpkg is told so by
/// `DPKG_FRONTEND_LOCKED` and takes only the database lock itself.
fn run_dpkg(_held: &Frontend, args: &[String]) -> Result<(), Fail> {
    let ran = apt::run_program(
        apt::DPKG,
        args,
        Out::Inherit,
        None,
        None,
        &[frontend::LOCKED_ENV],
    );
    match ran {
        Ok(ran) if ran.status.success() => Ok(()),
        Ok(ran) => Err(ran.failure()),
        Err(e) => Err(apt_fail(e)),
    }
}

/// After every dpkg run of ours (review P163-C1): dpkg's database read
/// again, then the trigger interest database: an await-interest package
/// on disk at a version the unit check has not judged is
/// `apt_transaction_mismatch`, naming it, after the fact; those that are
/// judged are the packages an awaited list may grow by (review P165-C3).
/// Then the database compared with `before` ([`db_change`]; `skip` the
/// packages the run installed, `own` those it acted on and the judged
/// await-interest packages of the check before it). The database as read,
/// for the next step to start from.
fn after_dpkg(
    before: &[PackageStatus],
    skip: &BTreeSet<String>,
    own: &BTreeSet<String>,
    judged: &Judged,
) -> Result<Vec<PackageStatus>, Stopped> {
    after_dpkg_from(before, apt::statuses()?, skip, own, judged)
}

/// [`after_dpkg`] on dpkg's database `after`, already read (review P328:
/// under the wrapper's lock, and equal to apt's checkpoint).
fn after_dpkg_from(
    before: &[PackageStatus],
    after: Vec<PackageStatus>,
    skip: &BTreeSet<String>,
    own: &BTreeSet<String>,
    judged: &Judged,
) -> Result<Vec<PackageStatus>, Stopped> {
    let awaiting =
        interest::judged_awaiting(&after, |p, v| judged.has(p, v)).map_err(|(f, p)| {
            note("a package with an await trigger interest was not judged");
            Stopped::from((f, p))
        })?;
    let own: BTreeSet<String> = own
        .iter()
        .chain(&judged.awaiting_names())
        .cloned()
        .collect();
    let cleared: BTreeSet<String> = own
        .iter()
        .chain(&judged.names())
        .chain(skip)
        .cloned()
        .collect();
    let ok = Allowed {
        skip,
        own: &own,
        cleared: &cleared,
        awaiting: &awaiting,
    };
    if let Some(p) = db_change(before, &after, &ok) {
        note("dpkg changed a package it was not allowed to");
        return Err((Fail::new(Refusal::AptTransactionMismatch), Some(p)).into());
    }
    Ok(after)
}

/// The package step on `request`, its database compared after it
/// whenever the hook accepted (so dpkg may have run): a mismatch comes
/// before apt's own failure; the hook's refusal, before both. The effect
/// set's packages are not compared (the hook binds them; for the restore,
/// the removals too).
///
/// Review P328 (DESIGN 15.2.8): once apt has exited, the wrapper takes
/// dpkg's frontend lock back at once and holds it for the caller's
/// configure and trigger stage and its post-check. Under it, dpkg's
/// database and the trigger interests must be exactly what apt's
/// checkpoint recorded under apt's lock after its last dpkg call
/// ([`crate::snapshot`]); then the comparison vector must hold the
/// post-package-step predicate ([`crate::verify::StatePhase::AfterPackageStep`]).
/// A difference, a lock another package manager took first, or no
/// checkpoint is `host_changed`, and nothing more runs. The database after
/// it, and the lock.
fn package_step_checked(
    id: &str,
    mode: Mode,
    effects: &[Effect],
    request: &[String],
    judged: &Judged,
    vector: &[ud_root_proto::message::Expected],
) -> Result<(Vec<PackageStatus>, Frontend), Stopped> {
    let before = apt::statuses()?;
    state::clear_snapshot(id)?;
    let ran = package_step(id, mode, request);
    // Review P329-5: dpkg never ran only if the hook never accepted this
    // request's transaction (a later refusal, apt running it again, leaves
    // the acceptance on record).
    match state::acceptance(id) {
        state::Acceptance::Accepted => {}
        state::Acceptance::Absent => {
            // `ran` holds the hook's refusal, or says the hook never saw
            // the step.
            return Err(ran
                .err()
                .unwrap_or_else(|| Fail::new(Refusal::AptTransactionMismatch).into()));
        }
        // Review P330-5: whether dpkg ran is not established: terminal,
        // the change evidence kept, nothing further run.
        state::Acceptance::Unavailable => {
            note("whether apt's hook accepted the transaction cannot be read: nothing more is run");
            if let Err(s) = &ran {
                note(&format!(
                    "apt's own result, kept as secondary evidence: {}",
                    s.fail.code.as_str()
                ));
            }
            return Err(Fail::new(Refusal::AcceptanceUnknown).into());
        }
    }
    // Review P329-3: from here, the lock taken back, the state read under
    // it and apt's checkpoint are the guard. Any of them missing,
    // unreadable or different is `host_changed`, terminal, whatever apt's
    // exit status; apt's own error is kept as the secondary evidence in the
    // log.
    let guard = |why: &str, p: Option<String>| -> Stopped {
        note(why);
        if let Err(s) = &ran {
            note(&format!(
                "apt's own result, kept as secondary evidence: {}",
                s.fail.code.as_str()
            ));
        }
        (Fail::new(Refusal::HostChanged), p).into()
    };
    note("taking dpkg's frontend lock back after apt");
    let held = Frontend::take().map_err(|f| {
        if f.code == Refusal::AptLocked {
            guard(
                "another package manager took dpkg's lock after apt's exit",
                None,
            )
        } else {
            guard(
                "dpkg's frontend lock could not be taken back after apt",
                None,
            )
        }
    })?;
    let unread = |why: &str, path: String| {
        let mut s = guard(why, None);
        s.fail.detail = Some(path);
        s
    };
    let now = crate::snapshot::Snapshot::read().map_err(|(f, _)| {
        unread(
            "dpkg's database could not be read again under the wrapper's lock",
            f.detail.unwrap_or_else(|| frontend::ADMINDIR.to_owned()),
        )
    })?;
    match state::read_snapshot(id) {
        None => {
            return Err(unread(
                "apt left no readable checkpoint of dpkg's database under its lock",
                state::snapshot_path(id),
            ));
        }
        Some(s) if s != now => {
            let p = first_difference(&s.statuses, &now.statuses);
            return Err(guard(
                "dpkg's database changed between apt's checkpoint and the wrapper's lock",
                p,
            ));
        }
        Some(_) => {}
    }
    let skip: BTreeSet<String> = effects.iter().map(|e| e.package.clone()).collect();
    let after = after_dpkg_from(&before, now.statuses, &skip, &BTreeSet::new(), judged)?;
    ran?;
    // The P326 follow-up: the effect set's packages are as the transaction
    // left them (each at its candidate, a removal not on disk) before the
    // configure and trigger stage runs anything. A restore says so as its
    // end check does (`restore_unverified`). The repair's `-f install` is
    // left to its own checks (**designer's call**: not changed here).
    let code = match mode {
        Mode::Repair => None,
        Mode::Restore => Some(Refusal::RestoreUnverified),
        Mode::Upgrade | Mode::Install | Mode::UpgradeRemoving => {
            Some(Refusal::AptTransactionMismatch)
        }
    };
    if let Some(code) = code
        && let Some(p) = effects_not_as_installed(effects, &after)
    {
        note("an effect set package is not as the package step left it");
        return Err((Fail::new(code), Some(p)).into());
    }
    crate::verify::vector_holds(
        vector,
        &after,
        &crate::verify::StatePhase::AfterPackageStep(effects),
    )
    .map_err(|x| {
        note("a package of the comparison vector is not as the package step may leave it");
        Stopped::from(x)
    })?;
    Ok((after, held))
}

/// Review P328: after an installing package step and its configure and
/// trigger stage, under the wrapper's lock: the comparison vector as the
/// transaction leaves it, settled (an effect package at its candidate, a
/// removal absent, any other package at its expected state).
fn post_check(
    vector: &[ud_root_proto::message::Expected],
    effects: &[Effect],
) -> Result<(), Stopped> {
    let after: Vec<ud_root_proto::message::Expected> = vector
        .iter()
        .map(|e| match effects.iter().find(|x| x.package == e.package) {
            Some(x) => ud_root_proto::message::Expected {
                package: e.package.clone(),
                version: x.candidate.clone(),
                architecture: None,
            },
            None => e.clone(),
        })
        .collect();
    crate::verify::vector_holds_now(&after, &crate::verify::StatePhase::Settled).map_err(|x| {
        note("a package of the comparison vector is not as the transaction leaves it");
        Stopped::from(x)
    })
}

/// The first effect, by package, whose package's entries in `all` are not
/// what the transaction made them: one on disk, at another version than
/// its candidate, or none on disk; a removal, still on disk.
fn effects_not_as_installed(effects: &[Effect], all: &[PackageStatus]) -> Option<String> {
    effects
        .iter()
        .find(|e| {
            let disk = on_disk(all, &e.package);
            match &e.candidate {
                Some(v) => disk.is_empty() || disk.iter().any(|s| s.version != *v),
                None => !disk.is_empty(),
            }
        })
        .map(|e| e.package.clone())
}

/// `dpkg --no-triggers --configure -a` (PLAN Task 27 Part C2b; review
/// P162-C1), with the conffile handling of the package step, under our
/// frontend lock (`held`, review P164-C2), which `before` was read under:
/// the trigger interests are read again right before it (review P163-C1),
/// and everything after it ([`after_dpkg`], the pending set as the
/// packages it acted on). The triggers it leaves pending are the trigger
/// stage's. The database after it.
fn configure_pending(
    held: &Frontend,
    before: &[PackageStatus],
    pending: &[PackageVersion],
    judged: &Judged,
) -> Result<Vec<PackageStatus>, Stopped> {
    interest::all_judged(|p, v| judged.has(p, v))?;
    note("configuring dpkg's pending packages, triggers deferred");
    let args = [
        "--force-confdef",
        "--force-confold",
        "--no-triggers",
        "--configure",
        "-a",
    ]
    .map(str::to_owned);
    let configured = run_dpkg(held, &args);
    let own: BTreeSet<String> = pending.iter().map(|p| p.package.clone()).collect();
    let after = after_dpkg(before, &BTreeSet::new(), &own, judged)?;
    configured.map_err(Stopped::from)?;
    Ok(after)
}

/// The most trigger rounds after one dpkg run of ours (**designer's
/// call**): a cascade deeper than this, or a cycle, refuses as
/// `dpkg_pending_work`.
const TRIGGER_ROUNDS: usize = 8;

/// What the unit check judged in one request: the units for the live
/// check; every package at the version whose files it read, so a package
/// already judged is not judged again; and the await-interest packages
/// (review P163-C1), for the checked transaction.
struct Judged {
    units: Vec<String>,
    seen: BTreeSet<(String, String)>,
    awaiting: BTreeSet<(String, String)>,
}

impl Judged {
    /// The plan's: each effect at its installed version and its candidate
    /// (the plan read both) and each pending package at dpkg's version.
    fn new(p: &Planned) -> Judged {
        let mut seen = BTreeSet::new();
        for e in &p.effects {
            for v in [&e.installed, &e.candidate].into_iter().flatten() {
                seen.insert((e.package.clone(), v.clone()));
            }
        }
        for q in &p.pending {
            seen.insert((q.package.clone(), q.version.clone()));
        }
        Judged {
            units: p.checked.units.clone(),
            seen,
            awaiting: BTreeSet::new(),
        }
    }

    fn has(&self, package: &str, version: &str) -> bool {
        self.seen
            .contains(&(package.to_owned(), version.to_owned()))
    }

    fn add(&mut self, package: &str, version: &str, checked: Checked) {
        self.seen.insert((package.to_owned(), version.to_owned()));
        for u in checked.units {
            if !self.units.contains(&u) {
                self.units.push(u);
            }
        }
    }

    fn names(&self) -> BTreeSet<String> {
        self.seen.iter().map(|(p, _)| p.clone()).collect()
    }

    fn awaiting_names(&self) -> BTreeSet<String> {
        self.awaiting.iter().map(|(p, _)| p.clone()).collect()
    }

    /// `set` with the judged await-interest packages, for the hook.
    fn checked(&self, set: &CheckedSet) -> CheckedSet {
        CheckedSet {
            awaiting: self
                .awaiting
                .iter()
                .map(|(package, version)| PackageVersion {
                    package: package.clone(),
                    version: version.clone(),
                })
                .collect(),
            ..set.clone()
        }
    }
}

/// The await-interest check (review P163-C1), before every dpkg run of
/// ours that can process triggers ahead of time: every package with an
/// await trigger interest ([`interest::await_interests`]) whose files are
/// on disk is judged at dpkg's version, nothing downloaded, unless the
/// unit check already judged it; a refusal names it. Each joins
/// `awaiting`, and its units the live check's, whether or not its
/// triggers then run.
///
/// Review P335 (P333-2, path 1): `vector`, a guarded request's comparison
/// vector (empty for any other caller, or one already holding the lock):
/// a recipient's reload runs only as [`check_recipient`] says.
fn check_awaiting(
    judged: &mut Judged,
    vector: &[ud_root_proto::message::Expected],
) -> Result<(), Stopped> {
    note("reading dpkg's trigger interests");
    let names = interest::await_interests().map_err(Stopped::from)?;
    let all = apt::statuses()?;
    for p in names {
        let Some(v) = interest::on_disk(&all, &p)? else {
            continue;
        };
        if !judged.has(&p, &v) {
            note(&format!("checking units of await-interest package {p} {v}"));
            let r = PackageVersion {
                package: p.clone(),
                version: v.clone(),
            };
            let checked = check_recipient(&r, vector)?;
            judged.add(&p, &v, checked);
        }
        judged.awaiting.insert((p, v));
    }
    Ok(())
}

/// The trigger recipients in `all` (review P163-C2): every package with
/// pending triggers, whether triggers-pending (`t`) or triggers-awaited
/// (`W`: it may both await and have pending triggers, triggers.txt), each
/// at its one version. One with pending triggers in another state, at two
/// versions, without one, or with an error flag refuses as
/// `dpkg_pending_work` (fail-closed).
fn recipients(all: &[PackageStatus]) -> Result<Vec<PackageVersion>, Stopped> {
    let mut m: BTreeMap<&str, &str> = BTreeMap::new();
    for s in all.iter().filter(|s| !s.pending.is_empty()) {
        if !b"tW".contains(&s.abbrev[1])
            || s.abbrev[2] != b' '
            || s.version.is_empty()
            || m.get(s.package.as_str()).is_some_and(|v| *v != s.version)
        {
            return Err((Fail::new(Refusal::DpkgPendingWork), Some(s.package.clone())).into());
        }
        m.insert(&s.package, &s.version);
    }
    Ok(m.into_iter()
        .map(|(p, v)| PackageVersion {
            package: p.to_owned(),
            version: v.to_owned(),
        })
        .collect())
}

/// One package's installed files judged, as the repair plan judges a
/// pending package: installed at dpkg's version, nothing downloaded; one
/// `daemon-reload` if the view is stale. A refusal names the package.
///
/// Review P335 (P333-2, path 1): for a guarded request (`vector` not
/// empty), that reload runs only under dpkg's frontend lock, right after
/// the whole vector holds under it ([`compared_lock`]), and the lock is
/// kept through the check after it. An empty `vector`: the plain reload
/// (a caller without a vector, or one already holding the lock).
fn check_recipient(
    r: &PackageVersion,
    vector: &[ud_root_proto::message::Expected],
) -> Result<Checked, Stopped> {
    let named = |f: Fail| Stopped::from((f, Some(r.package.clone())));
    let e = [Effect {
        package: r.package.clone(),
        installed: Some(r.version.clone()),
        candidate: None,
    }];
    match unit_check(&e, &[]) {
        Err(u) if u.code == Refusal::UnitViewStale => {
            let _held = if vector.is_empty() {
                None
            } else {
                Some(compared_lock(vector)?)
            };
            reload().map_err(named)?;
            unit_check(&e, &[]).map_err(|u| named(Fail::from(u)))
        }
        other => other.map_err(|u| named(Fail::from(u))),
    }
}

/// After an installing package step (`apt-upgrade`, `apt-install`, the apt
/// `restore`), under the trigger stage's frontend lock: the effect set's
/// packages the package step left unpacked are configured, exactly those
/// and with triggers deferred, then the trigger stage runs (PLAN Task 33
/// Batch 1, found on the test VM: apt 3.0 with `DPkg::NoTriggers` and
/// `DPkg::ConfigurePending=false` unpacks and leaves configuration to the
/// `--configure --pending` it was told not to run). Under the lock the
/// database must still be `last`; the configure is `dpkg --no-triggers
/// --configure <pkg>…`, with the package step's conffile handling, its
/// effects checked as [`configure_pending`]'s are, the set as the packages
/// it acted on.
fn locked_configure_and_triggers(
    held: &Frontend,
    judged: &mut Judged,
    last: &[PackageStatus],
    effects: &[Effect],
) -> Result<(), Stopped> {
    note("the configure and trigger stage, under dpkg's frontend lock");
    let before = apt::statuses()?;
    if let Some(p) = first_difference(last, &before) {
        note("dpkg's database changed before the configure stage");
        return Err((Fail::new(Refusal::AptTransactionMismatch), Some(p)).into());
    }
    let set: BTreeSet<String> = effects
        .iter()
        .filter(|e| e.candidate.is_some())
        .map(|e| e.package.clone())
        .collect();
    let unpacked: Vec<String> = before
        .iter()
        .filter(|s| set.contains(&s.package) && matches!(s.abbrev[1], b'U' | b'F'))
        .map(|s| s.package.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if unpacked.is_empty() {
        return triggers(held, judged, &before);
    }
    interest::all_judged(|p, v| judged.has(p, v))?;
    note("configuring the effect set's unpacked packages, triggers deferred");
    let mut args: Vec<String> = [
        "--force-confdef",
        "--force-confold",
        "--no-triggers",
        "--configure",
    ]
    .map(str::to_owned)
    .to_vec();
    args.extend(unpacked.iter().cloned());
    let configured = run_dpkg(held, &args);
    let own: BTreeSet<String> = unpacked.into_iter().collect();
    let after = after_dpkg(&before, &BTreeSet::new(), &own, judged)?;
    configured.map_err(Stopped::from)?;
    triggers(held, judged, &after)
}

/// The trigger stage (review P162-C1, P163-C2; DESIGN 14.4 *As built
/// (Part C2a)*, *Deferred, checked trigger processing*), after a dpkg run
/// of ours that succeeded, under our frontend lock (`held`, review
/// P164-C2) from its first read to its last, so no other frontend can
/// change dpkg's database between a read, a recipient's check and its
/// trigger run. First, under the lock, the database must still be `last`,
/// as the dpkg run before left it (anything else changed it in between:
/// `apt_transaction_mismatch`, naming the package), and every
/// await-interest package must be judged. Each round then reads dpkg's
/// database; the recipients are the packages with pending triggers
/// ([`recipients`]); each the unit check has not judged is judged at its
/// installed version before any of its scripts runs (a refusal stops the
/// stage, naming it), and its units join the live check's. Then `dpkg
/// --no-triggers --triggers-only <recipients>`: only the named packages'
/// triggers run, and what their scripts activate is only recorded, for the
/// next round. triggers.txt warns package managers off naming packages
/// this way, as it "might defeat dpkg's trigger cycle detection"; the
/// rounds replace it with their bound, the checks after each
/// ([`after_dpkg`]), and a cycle ending as `dpkg_pending_work`. Recipients
/// left after [`TRIGGER_ROUNDS`] rounds refuse as `dpkg_pending_work`,
/// naming one; so does any work still unfinished at the end.
fn triggers(held: &Frontend, judged: &mut Judged, last: &[PackageStatus]) -> Result<(), Stopped> {
    let mut before = apt::statuses()?;
    if let Some(p) = first_difference(last, &before) {
        note("dpkg's database changed before the trigger stage");
        return Err((Fail::new(Refusal::AptTransactionMismatch), Some(p)).into());
    }
    interest::all_judged(|p, v| judged.has(p, v))?;
    for round in 1..=TRIGGER_ROUNDS {
        let due = recipients(&before)?;
        if due.is_empty() {
            return pending();
        }
        for r in &due {
            if judged.has(&r.package, &r.version) {
                continue;
            }
            note(&format!(
                "checking units of trigger recipient {} {}",
                r.package, r.version
            ));
            let checked = check_recipient(r, &[])?;
            judged.add(&r.package, &r.version, checked);
        }
        let names: BTreeSet<String> = due.into_iter().map(|r| r.package).collect();
        note(&format!(
            "processing triggers, round {round}: {}",
            names.iter().cloned().collect::<Vec<_>>().join(" ")
        ));
        let mut args = vec!["--no-triggers".to_owned(), "--triggers-only".to_owned()];
        args.extend(names.iter().cloned());
        let ran = run_dpkg(held, &args);
        let after = after_dpkg(&before, &BTreeSet::new(), &names, judged)?;
        ran.map_err(Stopped::from)?;
        before = after;
    }
    if let Some(s) = before.iter().find(|s| !s.pending.is_empty()) {
        note("triggers still pending after the last round");
        return Err((Fail::new(Refusal::DpkgPendingWork), Some(s.package.clone())).into());
    }
    pending()
}

/// `apt-repair`'s `-f install` (PLAN Task 27 Part C2b), from a database
/// with nothing pending, after our frontend lock was released (apt takes
/// its own): simulated again, which must be the signed set; no unfinished
/// work; the await-interest check again, its set recorded for the hook;
/// the package step pinned with the hook and checked; the trigger stage,
/// under the lock again.
fn repair_install(id: &str, p: &Planned, judged: &mut Judged) -> Result<(), Stopped> {
    let now = simulate(Mode::Repair, &[])?;
    if !same_effect_set(&p.effects, &now) {
        return Err(Fail::new(Refusal::EffectSetChanged).into());
    }
    pending()?;
    check_awaiting(judged, &[])?;
    state::write_checked(id, &judged.checked(&p.set))?;
    let (after, held) = package_step_checked(
        id,
        Mode::Repair,
        &p.effects,
        &apt::pins(&p.effects),
        judged,
        &[],
    )?;
    locked_configure_and_triggers(&held, judged, &after, &p.effects)
}

/// The configure and its trigger stage, under `held`: the pending set read
/// last, which must be the signed one; the await-interest check; the
/// checked transaction and the provisional outcome; the configure; the
/// trigger stage. `Err` before the outcome is changed leaves it unchanged.
fn repair_configure(
    id: &str,
    o: &mut Outcome,
    held: &Frontend,
    p: &Planned,
    judged: &mut Judged,
) -> Result<(), Stopped> {
    let (before, now) = read_pending()?;
    if now != p.pending {
        return Err(Fail::new(Refusal::PendingSetChanged).into());
    }
    // Before anything changes (review P163-C1).
    check_awaiting(judged, &[])?;
    before_the_package_step(id, o, &judged.checked(&p.set))?;
    if p.pending.is_empty() {
        return Ok(());
    }
    let after = configure_pending(held, &before, &p.pending, judged)?;
    triggers(held, judged, &after)
}

/// `apt-repair` (PLAN Task 27 Part C2b; DESIGN 14.4 *As built (Part
/// C2b)*). From the last read of the pending set to the end of the
/// configure's trigger stage, our frontend lock is held (review P164-C2),
/// so no other frontend can leave a package pending, or replace a judged
/// one, before dpkg runs; it is released before the `-f install`, whose
/// `apt-get` takes apt's locks.
fn repair(id: &str, signed_pending: &[PackageVersion], signed: &[Effect]) -> Outcome {
    let mut o = outcome("apt-repair");
    let p = match with_reload(|| plan_repair_once(Some((signed_pending, signed)))) {
        Ok(p) => p,
        Err(s) => {
            s.into_outcome(&mut o);
            return o;
        }
    };
    o.effect_set = Some(p.effects.clone());
    o.pending = Some(p.pending.clone());
    note("taking dpkg's frontend lock");
    let held = match Frontend::take() {
        Ok(h) => h,
        Err(f) => {
            Stopped::from(f).into_outcome(&mut o);
            return o;
        }
    };
    let mut judged = Judged::new(&p);
    let mut step = repair_configure(id, &mut o, &held, &p, &mut judged);
    drop(held);
    if !o.changed {
        // Refused before anything changed.
        if let Err(s) = step {
            s.into_outcome(&mut o);
        }
        return o;
    }
    if step.is_ok() && !p.effects.is_empty() {
        step = repair_install(id, &p, &mut judged);
    }
    // Once, after the configure and any `-f install`.
    finish(id, &mut o, &judged.units, step.map(|()| None), true, false);
    o
}

/// Review P331-2: each signed effect's starting state is the one on disk:
/// installed (`ii`) at its `installed` version, or not on disk for none.
/// Anything else is `host_changed`, naming the package.
fn signed_start_holds(expected: &[Effect]) -> Result<(), Stopped> {
    let all = apt::statuses()?;
    for e in expected {
        let now = match on_disk(&all, &e.package)[..] {
            [] => None,
            [s] if &s.abbrev == b"ii " && s.pending.is_empty() && s.awaited.is_empty() => {
                Some(s.version.clone())
            }
            _ => Some(String::new()),
        };
        if now != e.installed {
            return Err(Stopped::from((
                Fail::new(Refusal::HostChanged),
                Some(e.package.clone()),
            )));
        }
    }
    Ok(())
}

/// What the restore must do (PLAN Task 27 Part D1; DESIGN 14.5's `apt`
/// row), from the run's manifest and dpkg's database now, which has no
/// unfinished work: each manifest package not at its version before the
/// run goes back to it from its kept file (a downgrade, or an install if
/// it is not on disk), and each package the run newly installed (*absent*
/// in the manifest) that is on disk is removed. The effect set, sorted,
/// and the kept files of the effects that install. A package on disk for
/// two architectures, which one kept file cannot restore, refuses as
/// `no_restore_material`; one at its version before the run but of another
/// architecture, which no restore here puts back, as `restore_unverified`.
fn restore_effects(
    r: &Restorable,
    all: &[PackageStatus],
) -> Result<(Vec<Effect>, Vec<Downloaded>), Stopped> {
    let two = |p: &str| Stopped::from((Fail::new(Refusal::NoRestoreMaterial), Some(p.to_owned())));
    let mut effects = Vec::new();
    let mut files = Vec::new();
    for k in &r.manifest.debs {
        let installed = match on_disk(all, &k.package)[..] {
            [] => None,
            [s] if s.version == k.version && Some(&s.architecture) == k.architecture.as_ref() => {
                continue;
            }
            [s] if s.version == k.version => {
                note(&format!(
                    "{} {} is of another architecture than before the run: nothing is restored",
                    k.package, k.version
                ));
                return Err(Stopped::from((
                    Fail::new(Refusal::RestoreUnverified),
                    Some(k.package.clone()),
                )));
            }
            [s] => Some(s.version.clone()),
            _ => return Err(two(&k.package)),
        };
        effects.push(Effect {
            package: k.package.clone(),
            installed,
            candidate: Some(k.version.clone()),
        });
        files.push(Downloaded {
            package: k.package.clone(),
            version: k.version.clone(),
            path: r.path(k),
        });
    }
    for p in &r.manifest.absent {
        match on_disk(all, p)[..] {
            [] => {}
            [s] => effects.push(Effect {
                package: p.clone(),
                installed: Some(s.version.clone()),
                candidate: None,
            }),
            _ => return Err(two(p)),
        }
    }
    effects.sort_by(|a, b| a.package.cmp(&b.package));
    Ok((effects, files))
}

/// The restore's request to apt: the kept files of `effects` that install,
/// then its removals.
fn restore_request(effects: &[Effect], files: &[CheckedFile]) -> Vec<String> {
    let removals: Vec<String> = effects
        .iter()
        .filter(|e| e.candidate.is_none())
        .map(|e| e.package.clone())
        .collect();
    let paths: Vec<String> = files.iter().map(|f| f.path.clone()).collect();
    apt::restore_request(&paths, &removals)
}

/// The restore's plan (PLAN Task 27 Part D1, **designer's calls**): no
/// unfinished dpkg work; the expected set ([`restore_effects`]); then one
/// simulation of exactly the request the package step will run, which is
/// already pinned (every install is a kept file by its path, every removal
/// named), so there is no separate final simulation. The simulated set must
/// be the expected one: a removal of any package but the named ones is
/// `apt_removal`, naming it; any other difference (another package,
/// version or direction) is `effect_set_changed`, naming the first. Then
/// the kept files as candidates through [`check_files`]: hashed (each must
/// still be the bytes the manifest names, else `backup_unusable`), unit
/// checked with the installed versions judged as installed, the
/// unpack-time bound with the named removals allowed, hashed again.
///
/// The simulation cannot show where apt would take a version from (a
/// repository may offer the same version): that nothing is downloaded is
/// held at the package step, by `--no-download` and by the hook, which
/// accepts an unpack only from a kept file's path with its hash.
fn plan_restore(r: &Restorable) -> Result<Planned, Stopped> {
    pending()?;
    let all = apt::statuses()?;
    let (effects, files) = restore_effects(r, &all)?;
    if effects.is_empty() {
        return Ok(Planned {
            effects,
            pending: Vec::new(),
            checked: Checked {
                units: Vec::new(),
                files: 0,
                shown: 0,
            },
            set: CheckedSet {
                effects: Vec::new(),
                files: Vec::new(),
                awaiting: Vec::new(),
                restore: true,
                vector: Vec::new(),
            },
        });
    }
    let removing: BTreeSet<String> = effects
        .iter()
        .filter(|e| e.candidate.is_none())
        .map(|e| e.package.clone())
        .collect();
    let paths: Vec<String> = files.iter().map(|f| f.path.clone()).collect();
    let removals: Vec<String> = removing.iter().cloned().collect();
    let (simulated, purged) =
        simulate_with_purges(Mode::Restore, &apt::restore_request(&paths, &removals))?;
    let stop = |f: Fail, p: &str| Stopped {
        package: Some(p.to_owned()),
        ..Stopped::from(f).with(&simulated)
    };
    // A removal only, never a purge (review P168-C1): apt is told so, and a
    // `Purg` line all the same refuses.
    if let Some(p) = purged.first() {
        note("the simulation purges a package");
        return Err(stop(Fail::new(Refusal::AptPurge), p));
    }
    if let Some(x) = simulated
        .iter()
        .find(|s| s.candidate.is_none() && !removing.contains(&s.package))
    {
        note("the simulation removes a package the run did not newly install");
        return Err(stop(Fail::new(Refusal::AptRemoval), &x.package));
    }
    if !same_effect_set(&effects, &simulated) {
        let differs = effects
            .iter()
            .map(|e| &e.package)
            .chain(simulated.iter().map(|e| &e.package))
            .find(|p| {
                effects.iter().find(|e| e.package == **p)
                    != simulated.iter().find(|e| e.package == **p)
            })
            .cloned()
            .unwrap_or_default();
        note("the simulation is not the manifest's restore");
        return Err(stop(Fail::new(Refusal::EffectSetChanged), &differs));
    }
    let with = |(fail, package): (Fail, Option<String>)| Stopped {
        package,
        ..Stopped::from(fail).with(&effects)
    };
    let (checked, mut set) = check_files(&effects, &effects, files, &removing).map_err(with)?;
    for f in &set.files {
        let named = r
            .manifest
            .debs
            .iter()
            .any(|k| k.package == f.package && k.sha256 == f.sha256);
        if !named {
            return Err(with((
                Fail::at(Refusal::BackupUnusable, &f.path),
                Some(f.package.clone()),
            )));
        }
    }
    set.restore = true;
    Ok(Planned {
        effects,
        pending: Vec::new(),
        checked,
        set,
    })
}

/// The check after the restore (DESIGN 14.5's `apt` row): every manifest
/// package reads its version and architecture before the run, `install ok
/// installed`, with no trigger work, once on disk; every package the run newly
/// installed is not on disk, and one that had its configuration files
/// only before the run has them again (review P168-C1: removed, not
/// purged); and `dpkg --audit` reports nothing (stricter than "none of
/// them": the trigger stage already required it). Else
/// `restore_unverified`, naming the package (or `/usr/bin/dpkg`).
fn verify_restored(m: &backup::Manifest) -> Result<(), Stopped> {
    note("checking the restored versions");
    let all = apt::statuses()?;
    let unverified = |p: &str| {
        note(&format!("{p} is not as it was before the run"));
        Stopped::from((Fail::new(Refusal::RestoreUnverified), Some(p.to_owned())))
    };
    for k in &m.debs {
        let ok = matches!(on_disk(&all, &k.package)[..], [s] if s.version == k.version
            && Some(&s.architecture) == k.architecture.as_ref()
            && &s.abbrev == b"ii "
            && s.pending.is_empty()
            && s.awaited.is_empty());
        if !ok {
            return Err(unverified(&k.package));
        }
    }
    if let Some(p) = m.absent.iter().find(|p| !on_disk(&all, p).is_empty()) {
        return Err(unverified(p));
    }
    let config_files = |p: &str| all.iter().any(|s| s.package == p && s.abbrev[1] == b'c');
    if let Some(p) = m.config_files.iter().find(|p| !config_files(p)) {
        return Err(unverified(p));
    }
    apt::audit().map_err(|_| Stopped::from(Fail::at(Refusal::RestoreUnverified, apt::DPKG)))
}

/// The apt `restore` (PLAN Task 27 Part D1; DESIGN 14.5's `apt` row, 14.4
/// *As built (Part D1)*): the run's own backup, checked
/// ([`backup::open_for_restore`]); the plan ([`plan_restore`], once more
/// after one `daemon-reload` if the view is stale); then exactly
/// `apt-install`'s path: no unfinished dpkg work again, the await-interest
/// check, the checked transaction (with the restore's shape) and the
/// provisional *changed* outcome, the package step with the hook and
/// triggers deferred, the checks after it, the trigger stage under our
/// frontend lock, the live check; and then the check of what was restored
/// ([`verify_restored`]). A restore with nothing to do only checks.
fn restore(
    id: &str,
    run_id: &str,
    item_id: &str,
    key: &str,
    digest: &str,
    expected: Option<&[Effect]>,
    vector: &[ud_root_proto::message::Expected],
) -> Outcome {
    let mut o = outcome("restore");
    note("reading the run's backup");
    let kept = match backup::open_for_restore(run_id, item_id, key, digest, backup::Blobs::Debs) {
        Ok(k) => k,
        Err(f) => {
            Stopped::from(f).into_outcome(&mut o);
            return o;
        }
    };
    // Review P330-4: a restore the desk signed with an empty set (nothing
    // left to restore, P329-8) plans nothing, so nothing can reload
    // systemd: it branches here, on the signed set, before any planning,
    // to the locked read-only check alone: under dpkg's frontend lock, the
    // whole comparison vector settled, no unfinished dpkg work, and every
    // manifest package as backed up, with the trigger lists and `dpkg
    // --audit` read.
    if expected.is_some_and(<[Effect]>::is_empty) {
        note("nothing to restore: checking the backed-up state under dpkg's frontend lock");
        o.effect_set = Some(Vec::new());
        let checked = Frontend::take().map_err(Stopped::from).and_then(|_held| {
            crate::verify::vector_holds_now(vector, &crate::verify::StatePhase::Settled)
                .map_err(Stopped::from)?;
            pending()?;
            verify_restored(&kept.manifest)
        });
        if let Err(s) = checked {
            s.into_outcome(&mut o);
        }
        return o;
    }
    // Review P331-2: from the comparison through the planning, and any
    // reload it needs, dpkg's frontend lock is held, so no other package
    // manager can move a package between them. Under it, the comparison
    // vector holds (P326-C3, P328), and the installed state each signed
    // effect starts from is the one on disk: a covered package another
    // updater moved is `host_changed`, terminal, before anything that can
    // reload systemd. Only then is the restore planned. The lock is
    // released before the package step, whose hook reads the vector again
    // under apt's own lock.
    let held = match Frontend::take() {
        Ok(h) => h,
        Err(f) => {
            Stopped::from(f).into_outcome(&mut o);
            return o;
        }
    };
    if let Err(f) = crate::verify::vector_holds_now(vector, &crate::verify::StatePhase::Settled) {
        note("the host is not in the state the desk expects: nothing is restored");
        Stopped::from(f).into_outcome(&mut o);
        return o;
    }
    if let Some(expected) = expected
        && let Err(s) = signed_start_holds(expected)
    {
        note("a package is not at the state the signed restore starts from: nothing is restored");
        s.into_outcome(&mut o);
        return o;
    }
    let mut p = match with_reload(|| plan_restore(&kept)) {
        Ok(p) => p,
        Err(s) => {
            s.into_outcome(&mut o);
            return o;
        }
    };
    p.set.vector = vector.to_vec();
    o.effect_set = Some(p.effects.clone());
    // Review P325-C1 and C2: a restore the desk signed with the transaction
    // it expects (from the host's state after the run's update to the
    // backup) runs only if the plan is exactly that one, checked here,
    // before anything changes; the hook then holds the package step to the
    // same set, each package's installed version included, under apt's
    // lock, through to dpkg. (A solver difference with every installed
    // state as signed is not a change of the host: `effect_set_changed`.)
    if let Some(expected) = expected
        && !ud_root_proto::message::same_effect_set(expected, &p.effects)
    {
        note("the restore apt would make now is not the signed one: nothing is restored");
        Stopped::from(Fail::new(Refusal::EffectSetChanged)).into_outcome(&mut o);
        return o;
    }
    drop(held);
    if p.effects.is_empty() {
        // Review P329-8: nothing to restore is still a locked, read-only
        // check of the whole backed-up state before a recovery confirms:
        // under dpkg's frontend lock, the comparison vector settled, no
        // unfinished dpkg work, and every manifest package as backed up.
        // (A restore without a signed set; a signed empty one branched
        // above, before planning.)
        note("nothing to restore: checking the backed-up state under dpkg's frontend lock");
        let checked = Frontend::take().map_err(Stopped::from).and_then(|_held| {
            crate::verify::vector_holds_now(vector, &crate::verify::StatePhase::Settled)
                .map_err(Stopped::from)?;
            pending()?;
            verify_restored(&kept.manifest)
        });
        if let Err(s) = checked {
            s.into_outcome(&mut o);
        }
        return o;
    }
    let mut judged = Judged::new(&p);
    if let Err(s) = pending().and_then(|()| check_awaiting(&mut judged, vector)) {
        s.into_outcome(&mut o);
        return o;
    }
    if let Err(f) = before_the_package_step(id, &mut o, &judged.checked(&p.set)) {
        Stopped::from(f).into_outcome(&mut o);
        return o;
    }
    if let Err(f) = stage_in_cache(&p.set.files) {
        Stopped::from(f).into_outcome(&mut o);
        return o;
    }
    let request = restore_request(&p.effects, &p.set.files);
    let step = package_step_checked(id, Mode::Restore, &p.effects, &request, &judged, vector)
        .and_then(|(after, held)| {
            locked_configure_and_triggers(&held, &mut judged, &after, &p.effects)?;
            // Review P328: the check of what was restored, still under the
            // lock, and the vector as the restore leaves it.
            verify_restored(&kept.manifest)?;
            post_check(vector, &p.effects)?;
            // Review P335: the lock kept through the live check.
            Ok(Some(held))
        });
    finish(id, &mut o, &judged.units, step, false, !vector.is_empty());
    o
}

/// PLAN Task 33 Batch 3 (found on the test VM): a kept version that a
/// configured repository still offers, with the same bytes, is one version
/// to apt, which then takes it from that repository; under the package
/// step's `--no-download` it must already be in the archive cache, or apt
/// fails (*Unable to fetch some archives*) before dpkg runs. So each kept
/// file is first copied into the cache under apt's own name for it,
/// `<pkg>_<version, : as %3a>_<arch>.deb`, unless an entry of that name is
/// there already. Whichever file apt then hands dpkg, the hook takes it only
/// if it is the kept file or the cache's root-owned copy with the kept
/// file's SHA-256 ([`crate::verify`]).
fn stage_in_cache(files: &[CheckedFile]) -> Result<(), Fail> {
    use std::os::unix::fs::OpenOptionsExt;
    for f in files {
        // A file whose architecture cannot be read is not staged: apt then
        // takes the kept file by its path, as before, or fails before dpkg.
        let Ok(arch) = units::dpkg::deb_architecture(&f.path, &f.package) else {
            continue;
        };
        let name = format!("{}_{}_{arch}.deb", f.package, apt::quoted(&f.version));
        let dest = format!("{}/{name}", apt::ARCHIVES);
        if std::fs::symlink_metadata(&dest).is_ok() {
            continue;
        }
        note(&format!(
            "placing the kept {} {} in apt's archive cache",
            f.package, f.version
        ));
        let tmp = format!("{}/.ud-restore-{name}.tmp", apt::ARCHIVES);
        let copied = (|| {
            let mut from = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW)
                .open(&f.path)?;
            let mut to = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o644)
                .custom_flags(libc::O_NOFOLLOW)
                .open(&tmp)?;
            std::io::copy(&mut from, &mut to)?;
            to.sync_all()?;
            drop(to);
            std::fs::rename(&tmp, &dest)
        })();
        if copied.is_err() {
            let _ = std::fs::remove_file(&tmp);
            return Err(Fail::at(Refusal::Io, apt::ARCHIVES));
        }
        if sha256_file(&dest).as_deref() != Some(f.sha256.as_str()) {
            let _ = std::fs::remove_file(&dest);
            return Err(Fail::at(Refusal::BackupUnusable, &f.path));
        }
    }
    Ok(())
}

/// Review P328 (DESIGN 15.2.8 *Where each comparison happens*): a path
/// restore with a comparison vector (a unit's action compares its own,
/// `crate::service::perform`):
/// dpkg's frontend lock taken, the vector compared settled, and `act` run
/// while the lock is still held, released after. The lock held by another
/// process is `apt_locked`, the vector not holding `host_changed`, both
/// with nothing done. Without a vector (not an apt workflow), `act` alone.
fn guarded(
    verb: &str,
    vector: &[ud_root_proto::message::Expected],
    act: impl FnOnce() -> Outcome,
) -> Outcome {
    if vector.is_empty() {
        return act();
    }
    note("taking dpkg's frontend lock to compare the host with the desk's expectation");
    let held = match Frontend::take() {
        Ok(h) => h,
        Err(f) => {
            let mut o = outcome(verb);
            Stopped::from(f).into_outcome(&mut o);
            return o;
        }
    };
    if let Err(x) = crate::verify::vector_holds_now(vector, &crate::verify::StatePhase::Settled) {
        note("the host is not in the state the desk expects: nothing is done");
        let mut o = outcome(verb);
        Stopped::from(x).into_outcome(&mut o);
        return o;
    }
    let o = act();
    drop(held);
    o
}

/// Exit statuses: 0 finished, 1 stopped with a refusal in the outcome,
/// else [`crate::silent_status`] for a step that never ran.
fn performed(o: &Outcome) -> i32 {
    i32::from(o.refused.is_some())
}

/// `apt-step <id>`, the apt verbs' command inside their unit.
pub(crate) fn run(arg: &OsStr) -> Result<i32, Fail> {
    let id = arg
        .to_str()
        .filter(|s| request_id_ok(s))
        .ok_or(Refusal::BadRequestId)?;
    if !crate::in_unit(&ud_root_proto::unit_name(id)) {
        return Err(Fail::new(Refusal::NotInUnit));
    }
    checks::trusted(REQUESTS_DIR, Want::PrivateDir, Refusal::InsecurePath)?;
    let claim = state::open(id)?.ok_or(Refusal::NoSuchRequest)?;
    // The lock only to read: `cancel` and `record-result` need it while
    // apt runs.
    let (act, run_id, item_id): (Act, String, String) = {
        let lock = Lock::take(&claim)?;
        let Stored::Record(r) = state::read(&lock, id)? else {
            return Err(Fail::new(Refusal::BadState));
        };
        if !matches!(r.phase, Phase::Launching | Phase::Started) || r.cancel_requested {
            return Err(Fail::new(Refusal::BadState));
        }
        let act = state::read_act(&lock, id)?;
        if r.verb.as_deref() != Some(act.verb.as_str()) {
            return Err(Fail::new(Refusal::BadState));
        }
        if !state::claim_step(id)? {
            return Err(Fail::new(Refusal::Reused));
        }
        (act, r.run_id, r.item_id)
    };
    // One pattern without the test hooks, two with them.
    #[allow(clippy::infallible_destructuring_match)]
    let verb = match verbs::parse(&act)? {
        verbs::Parsed::Proto(v) => v,
        #[cfg(feature = "test-hooks")]
        verbs::Parsed::TestEcho(_) => return Err(Fail::new(Refusal::BadState)),
    };
    let signed = act.effect_set.as_deref().unwrap_or_default();
    // Review P328: the comparison vector, each package once.
    let vector: Vec<ud_root_proto::message::Expected> =
        act.vector.as_ref().map(|v| v.all()).unwrap_or_default();
    let ready = verbs::executables(&verb)
        .iter()
        .try_for_each(|(p, want)| checks::trusted(p, *want, Refusal::InsecurePath))
        .and_then(|()| {
            verbs::compose_file(&verb).map_or(Ok(()), |f| {
                checks::trusted(f, Want::PackageFile, Refusal::InsecurePath)
            })
        });
    let o = match (ready, &verb) {
        (Err(f), _) => {
            let mut o = outcome(&act.verb);
            Stopped::from(f).into_outcome(&mut o);
            o
        }
        (Ok(()), Verb::AptRefresh) => refresh(),
        (Ok(()), Verb::AptPlan(p)) => plan_verb(id, "apt-plan", Mode::Upgrade, p),
        (Ok(()), Verb::AptPlanInstall(p)) => plan_verb(id, "apt-plan-install", Mode::Install, p),
        (Ok(()), Verb::AptPlanRepair) => plan_repair_verb(),
        (Ok(()), Verb::AptUpgrade(p)) => install_verb(
            id,
            "apt-upgrade",
            Mode::Upgrade,
            p,
            signed,
            act.origins.as_deref(),
            &vector,
        ),
        (Ok(()), Verb::AptInstall(p)) => {
            install_verb(id, "apt-install", Mode::Install, p, signed, None, &vector)
        }
        (Ok(()), Verb::AptPlanSystem(p)) if p.is_empty() => vector_verb(id),
        (Ok(()), Verb::AptPlanSystem(p)) => plan_system_verb(id, p),
        (Ok(()), Verb::AptUpgradeSystem(p)) => install_verb(
            id,
            "apt-upgrade-system",
            Mode::Upgrade,
            p,
            signed,
            act.origins.as_deref(),
            &vector,
        ),
        (Ok(()), Verb::AptRepair(pairs)) => {
            let pending: Vec<PackageVersion> = pairs
                .iter()
                .map(|(package, version)| PackageVersion {
                    package: package.clone(),
                    version: version.clone(),
                })
                .collect();
            repair(id, &pending, signed)
        }
        (Ok(()), Verb::AptKeep(pairs)) => crate::store::keep(id, pairs),
        (Ok(()), Verb::DebInventory(packages)) => crate::store::report(packages),
        (Ok(()), Verb::DebInstalled(packages)) => crate::store::installed(packages),
        // PLAN Task 28 Part B2d: a user-level item's paths, read as root.
        (Ok(()), Verb::PathRead(paths)) => crate::rootread::read(paths),
        // PLAN Task 28 Part B2d, second slice: a user-level item's version
        // file, read as root.
        (Ok(()), Verb::FileRead(f)) => crate::rootread::file_read(f),
        // Review P328: the service verb compares its vector itself, once
        // its unit walk has passed (`crate::service::perform`).
        (Ok(()), Verb::Service { action, unit }) => {
            crate::service::perform(id, *action, unit, &vector)
        }
        // PLAN Task 33 Batch 1: the journal for the incident record.
        (Ok(()), Verb::JournalRead { unit, since }) => crate::journal::read(unit, *since),
        // PLAN Task 33 Batch 2: the host's facts for the incident record.
        (Ok(()), Verb::HostFacts) => crate::hostfacts::read(),
        // PLAN Task 33 Batch 3: the `process` check, and the kept backup.
        (Ok(()), Verb::ProcRead(path)) => crate::proc::read(path),
        (Ok(()), Verb::BackupKeep { key, run }) => backup::keep(run, key),
        (
            Ok(()),
            Verb::BackupApt {
                key,
                prev,
                packages,
            },
        ) => backup::backup(id, &run_id, &item_id, key, prev.as_deref(), packages),
        (Ok(()), Verb::RestoreApt { key, manifest }) => restore(
            id,
            &run_id,
            &item_id,
            key,
            manifest,
            act.effect_set.as_deref(),
            &vector,
        ),
        // PLAN Task 27 Part D2a: the path kind, and `discard-replaced`.
        (Ok(()), Verb::BackupPath { key, prev, paths }) => {
            backup::backup_paths(id, &run_id, &item_id, key, prev.as_deref(), paths)
        }
        (Ok(()), Verb::RestorePath { key, manifest }) => guarded(&act.verb, &vector, || {
            crate::paths::restore(id, &run_id, &item_id, key, manifest)
        }),
        // Review P329 (the sweep): what a path restore set aside is removed
        // under the same guard as the path restore.
        (Ok(()), Verb::DiscardReplaced { key, manifest }) => guarded(&act.verb, &vector, || {
            crate::paths::discard(id, &run_id, &item_id, key, manifest)
        }),
        // PLAN Task 27 Part D2b.
        (Ok(()), Verb::NpmGlobal { package, version }) => crate::npm::install(id, package, version),
        (Ok(()), Verb::ComposeStatus { file, services }) => crate::docker::status(file, services),
        (
            Ok(()),
            Verb::ComposePull {
                file,
                config_sha256,
                services,
            },
        ) => crate::docker::change(id, "compose-pull", file, config_sha256, services),
        (
            Ok(()),
            Verb::ComposeUp {
                file,
                config_sha256,
                services,
            },
        ) => crate::docker::change(id, "compose-up", file, config_sha256, services),
        (
            Ok(()),
            Verb::BackupCompose {
                key,
                prev,
                file,
                services,
            },
        ) => backup::backup_compose(id, &run_id, &item_id, key, prev.as_deref(), file, services),
        (Ok(()), Verb::RestoreCompose { key, manifest }) => {
            crate::docker::restore(id, &run_id, &item_id, key, manifest)
        }
    };
    state::write_outcome(id, &o)?;
    Ok(performed(&o))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_removing_simulation_never_reaches_a_package_step() {
        let r = package_step(
            "0123456789abcdef0123456789abcdef",
            Mode::UpgradeRemoving,
            &[],
        );
        assert_eq!(r.err().map(|s| s.fail.code), Some(Refusal::BadState));
    }

    /// `<pkg> <ver> <abbrev> [<pending>|<awaited>]`.
    fn st(p: &str, v: &str, a: &str) -> PackageStatus {
        let (abbrev, lists) = a.split_at(3);
        let (pend, awaited) = lists.split_once('|').unwrap_or((lists, ""));
        let words = |w: &str| w.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
        PackageStatus {
            package: p.into(),
            version: v.into(),
            abbrev: abbrev.as_bytes().try_into().unwrap(),
            pending: words(pend),
            awaited: words(awaited),
            provides: Vec::new(),
            binary: p.into(),
            architecture: "amd64".into(),
        }
    }

    fn set(v: &[&str]) -> BTreeSet<String> {
        v.iter().map(|s| (*s).to_owned()).collect()
    }

    /// `db_change` with nothing skipped, `own` acted on, and `cleared`
    /// (with `own`) whose processing may have run; no judged
    /// await-interest package.
    fn change(
        before: &[PackageStatus],
        after: &[PackageStatus],
        own: &[&str],
        cleared: &[&str],
    ) -> Option<String> {
        change_awaiting(before, after, own, cleared, &[])
    }

    /// [`change`] with `awaiting` the judged await-interest packages (in
    /// `own` and `cleared` too, as `after_dpkg` has them).
    fn change_awaiting(
        before: &[PackageStatus],
        after: &[PackageStatus],
        own: &[&str],
        cleared: &[&str],
        awaiting: &[&str],
    ) -> Option<String> {
        let awaiting = set(awaiting);
        let own: BTreeSet<String> = set(own).into_iter().chain(awaiting.clone()).collect();
        let cleared: BTreeSet<String> = own.iter().cloned().chain(set(cleared)).collect();
        db_change(
            before,
            after,
            &Allowed {
                skip: &BTreeSet::new(),
                own: &own,
                cleared: &cleared,
                awaiting: &awaiting,
            },
        )
    }

    #[test]
    fn co_installed_instances_are_compared_each_with_itself() {
        let of = |arch: &str, a: &str| PackageStatus {
            binary: format!("demo-same:{arch}"),
            architecture: arch.into(),
            ..st("demo-same", "1.0", a)
        };
        let first = |v: &str| PackageStatus {
            version: v.into(),
            ..of("amd64", "ii ")
        };
        let settled = [of("amd64", "ii "), of("i386", "ii ")];
        for after in [
            [of("amd64", "ii "), of("i386", "iW |demo-it")],
            [of("amd64", "iW |demo-it"), of("i386", "ii ")],
            [of("i386", "iW |demo-it"), of("amd64", "ii ")],
            [of("amd64", "it x"), of("i386", "iW |demo-it")],
            [of("i386", "ii "), of("amd64", "ii ")],
        ] {
            assert_eq!(
                change_awaiting(&settled, &after, &[], &[], &["demo-it"]),
                None,
                "{after:?}"
            );
        }
        let waiting = [of("amd64", "ii "), of("i386", "iW |demo-it")];
        let twice = [of("amd64", "ii "), of("amd64", "ii ")];
        assert_eq!(change(&waiting, &settled, &[], &["demo-it"]), None);
        for (before, after) in [
            (
                &waiting,
                vec![of("amd64", "iW |demo-it"), of("i386", "ii ")],
            ),
            (&settled, vec![of("amd64", "ii "), of("i386", "iU ")]),
            (&settled, vec![first("1.1"), of("i386", "ii ")]),
            (&settled, vec![of("amd64", "ii "), of("arm64", "ii ")]),
            (&settled, vec![of("amd64", "ii ")]),
            (&settled, vec![of("amd64", "ii "), of("amd64", "ii ")]),
            (&twice, vec![of("amd64", "iU "), of("amd64", "ii ")]),
        ] {
            assert_eq!(
                change(before, &after, &[], &[]).as_deref(),
                Some("demo-same"),
                "{after:?}"
            );
        }
        let swapped = [
            PackageStatus {
                version: "1.1".into(),
                ..of("amd64", "ii ")
            },
            of("i386", "ii "),
        ];
        let back = [
            first("1.0"),
            PackageStatus {
                version: "1.1".into(),
                ..of("i386", "ii ")
            },
        ];
        assert_eq!(
            change(&swapped, &back, &["demo-same"], &[]).as_deref(),
            Some("demo-same")
        );
    }

    /// Review P162-C1, P163-C2: what a dpkg run of ours may change,
    /// package by package, on the record with its trigger lists.
    #[test]
    fn database_comparison() {
        let base = [
            st("demo-consumer", "2.0-1", "ii "),
            st("demo-prod", "1.0-1", "iW |demo-other"),
            st("demo-tool", "1.0-1", "ii "),
            st("libold1", "0.9", "rc "),
        ];
        for (i, own) in [(0, &["demo-consumer"][..]), (2, &[]), (3, &[])] {
            let mut other = base.clone();
            other[i].architecture = "i386".into();
            assert_eq!(
                change(&base, &other, own, &[]).as_deref(),
                Some(base[i].package.as_str())
            );
        }
        let with = |who: &str, s: PackageStatus| {
            let mut v: Vec<PackageStatus> =
                base.iter().filter(|b| b.package != who).cloned().collect();
            v.push(s);
            v
        };
        assert_eq!(change(&base, &base, &[], &[]), None);
        // An activation recorded: installed to triggers-pending, the
        // pending list growing.
        let a = with(
            "demo-consumer",
            st("demo-consumer", "2.0-1", "it demo-trig"),
        );
        assert_eq!(change(&base, &a, &[], &[]), None);
        // An await cleared: allowed only if the awaited package's
        // processing may have run.
        let a = with("demo-prod", st("demo-prod", "1.0-1", "ii "));
        assert_eq!(change(&base, &a, &[], &[]), Some("demo-prod".to_owned()));
        assert_eq!(change(&base, &a, &[], &["demo-other"]), None);
        // Each of these names its package.
        for (after, who) in [
            // A version changed.
            (st("demo-tool", "1.1-1", "ii "), "demo-tool"),
            // Another status, an error flag, the desired state.
            (st("demo-tool", "1.0-1", "iF "), "demo-tool"),
            (st("demo-tool", "1.0-1", "iiR"), "demo-tool"),
            (st("demo-tool", "1.0-1", "hi "), "demo-tool"),
            // Installed to awaiting a package that is not a judged
            // await-interest one (an activation attributed to it with
            // `--by-package` names only those; review P164-C3).
            (st("demo-tool", "1.0-1", "iW |demo-x"), "demo-tool"),
            // An awaited entry added, likewise.
            (
                st("demo-prod", "1.0-1", "iW |demo-other demo-x"),
                "demo-prod",
            ),
            // A status the lists do not give.
            (st("demo-tool", "1.0-1", "it "), "demo-tool"),
            (st("demo-tool", "1.0-1", "ii demo-trig"), "demo-tool"),
            (st("demo-tool", "1.0-1", "it |demo-x"), "demo-tool"),
            // Configuration files only, to anything.
            (st("libold1", "0.9", "ii "), "libold1"),
            (st("libold1", "0.9", "rc demo-trig"), "libold1"),
        ] {
            let a = with(who, after);
            assert_eq!(change(&base, &a, &[], &[]), Some(who.to_owned()), "{who}");
        }
        // Version changes refuse even for the run's own packages.
        let a = with("demo-tool", st("demo-tool", "1.1-1", "ii "));
        assert_eq!(
            change(&base, &a, &["demo-tool"], &[]),
            Some("demo-tool".to_owned())
        );
        // A package appearing or disappearing.
        let mut more = base.to_vec();
        more.push(st("demo-new", "1", "ii "));
        assert_eq!(change(&base, &more, &[], &[]), Some("demo-new".to_owned()));
        assert_eq!(
            change(&base, &base[1..], &[], &[]),
            Some("demo-consumer".to_owned())
        );
        // Pending triggers processed: only a package the run acted on, or a
        // judged await-interest one (both `own`); likewise any state at its
        // version.
        let pend = [st("demo-consumer", "2.0-1", "it demo-trig")];
        for to in ["ii ", "iW |demo-x", "iF ", "iFR", "it "] {
            let after = [st("demo-consumer", "2.0-1", to)];
            assert_eq!(
                change(&pend, &after, &[], &[]),
                Some("demo-consumer".to_owned()),
                "{to}"
            );
            assert_eq!(change(&pend, &after, &["demo-consumer"], &[]), None);
        }
        // A triggers-awaited package whose own pending triggers are
        // processed while it still awaits: the status alone does not show
        // it; the pending list does.
        let w = [st("demo-w", "1", "iW demo-trig|demo-x")];
        let after = [st("demo-w", "1", "iW |demo-x")];
        assert_eq!(
            change(&w, &after, &[], &["demo-x"]),
            Some("demo-w".to_owned())
        );
        assert_eq!(change(&w, &after, &["demo-w"], &[]), None);
        // Awaited triggers processed, its own still pending: to `t`.
        let after = [st("demo-w", "1", "it demo-trig")];
        assert_eq!(change(&w, &after, &[], &["demo-x"]), None);
        assert_eq!(change(&w, &after, &[], &[]), Some("demo-w".to_owned()));
        // An own package's awaited entry may go only for a package
        // processed or judged.
        let after = [st("demo-w", "1", "ii ")];
        assert_eq!(
            change(&w, &after, &["demo-w"], &[]),
            Some("demo-w".to_owned())
        );
        assert_eq!(change(&w, &after, &["demo-w"], &["demo-x"]), None);
        // An awaited entry going and another arriving at once, the one
        // arriving a judged await-interest package.
        let after = [st("demo-w", "1", "iW demo-trig|demo-c")];
        assert_eq!(
            change_awaiting(&w, &after, &[], &["demo-x"], &["demo-c"]),
            None
        );
        // `demo-x:amd64` names `demo-x`.
        let wa = [st("demo-w", "1", "iW |demo-x:amd64")];
        assert_eq!(
            change(&wa, &[st("demo-w", "1", "ii ")], &[], &["demo-x"]),
            None
        );
        let foreign = || PackageStatus {
            architecture: "i386".into(),
            ..st("libdemo1", "2.0-1", "ii ")
        };
        let two = [st("libdemo1", "2.0-1", "ii "), foreign()];
        let one_t = [st("libdemo1", "2.0-1", "it demo-trig"), foreign()];
        assert_eq!(change(&two, &one_t, &[], &[]), None);
        assert_eq!(change(&one_t, &two, &[], &[]), Some("libdemo1".to_owned()));
        assert_eq!(
            change(&two, &two[..1], &["libdemo1"], &[]),
            Some("libdemo1".to_owned())
        );
        // The packages the run installs are not compared.
        let gone = db_change(
            &base,
            &with("demo-tool", st("demo-tool", "2", "iU ")),
            &Allowed {
                skip: &set(&["demo-tool"]),
                own: &BTreeSet::new(),
                cleared: &BTreeSet::new(),
                awaiting: &BTreeSet::new(),
            },
        );
        assert_eq!(gone, None);
    }

    /// Review P164-C3: a checked producer's script runs `dpkg-trigger
    /// --by-package=demo-tool --await demo-trigger`, attributing the
    /// activation to the installed `demo-tool`, outside the run: it goes
    /// from installed to triggers-awaited, awaiting the judged consumer,
    /// and runs none of its scripts. Accepted; and back to installed once
    /// the consumer was processed.
    #[test]
    fn attributed_activation_of_an_outside_package() {
        let before = [
            st("demo-consumer", "2.0-1", "ii "),
            st("demo-tool", "1.0-1", "ii "),
        ];
        let after = [
            st("demo-consumer", "2.0-1", "it demo-trigger"),
            st("demo-tool", "1.0-1", "iW |demo-consumer"),
        ];
        assert_eq!(
            change_awaiting(&before, &after, &[], &[], &["demo-consumer"]),
            None
        );
        // `demo-consumer:amd64` names it too.
        let arch = [
            st("demo-consumer", "2.0-1", "it demo-trigger"),
            st("demo-tool", "1.0-1", "iW |demo-consumer:amd64"),
        ];
        assert_eq!(
            change_awaiting(&before, &arch, &[], &[], &["demo-consumer"]),
            None
        );
        // With pending triggers of its own as well: still `W`.
        let both = [
            st("demo-consumer", "2.0-1", "it demo-trigger"),
            st("demo-tool", "1.0-1", "iW demo-trig2|demo-consumer"),
        ];
        assert_eq!(
            change_awaiting(&before, &both, &[], &[], &["demo-consumer"]),
            None
        );
        // Not a judged await-interest package: refused.
        assert_eq!(
            change_awaiting(&before, &after, &[], &[], &[]),
            Some("demo-tool".to_owned())
        );
        // Awaiting it but left at `i`, or at `t`: incoherent, refused.
        for wrong in ["ii |demo-consumer", "it |demo-consumer"] {
            let bad = [
                st("demo-consumer", "2.0-1", "it demo-trigger"),
                st("demo-tool", "1.0-1", wrong),
            ];
            assert_eq!(
                change_awaiting(&before, &bad, &[], &[], &["demo-consumer"]),
                Some("demo-tool".to_owned()),
                "{wrong}"
            );
        }
        // The named round processes the consumer: the await cleared.
        let done = [
            st("demo-consumer", "2.0-1", "ii "),
            st("demo-tool", "1.0-1", "ii "),
        ];
        assert_eq!(
            change_awaiting(&after, &done, &["demo-consumer"], &[], &["demo-consumer"]),
            None
        );
    }

    /// Review P165-C3: the consumer an outside package comes to await may
    /// be one the run installed, or upgraded, with an await interest its
    /// candidate brought (in `awaiting`, as `after_dpkg` reads it after the
    /// run); a package not in `awaiting` may not be awaited.
    #[test]
    fn awaits_by_consumers_the_run_installed_or_upgraded() {
        let check = |before: &[PackageStatus], after: &[PackageStatus], c: &str, aw: &[&str]| {
            db_change(
                before,
                after,
                &Allowed {
                    skip: &set(&[c]),
                    own: &BTreeSet::new(),
                    cleared: &set(&[c]),
                    awaiting: &set(aw),
                },
            )
        };
        // Installed by the run.
        let before = [st("demo-tool", "1.0-1", "ii ")];
        let after = [
            st("demo-new", "1.0", "it demo-trigger"),
            st("demo-tool", "1.0-1", "iW |demo-new"),
        ];
        assert_eq!(check(&before, &after, "demo-new", &["demo-new"]), None);
        assert_eq!(
            check(&before, &after, "demo-new", &[]),
            Some("demo-tool".to_owned())
        );
        // Upgraded by the run, the interest arriving with its candidate.
        let before = [st("demo-tool", "1.0-1", "ii "), st("demo-up", "1.0", "ii ")];
        let after = [
            st("demo-tool", "1.0-1", "iW |demo-up"),
            st("demo-up", "2.0", "it demo-trigger"),
        ];
        assert_eq!(check(&before, &after, "demo-up", &["demo-up"]), None);
        // Awaiting a package that is not among them.
        let after = [
            st("demo-tool", "1.0-1", "iW |demo-x"),
            st("demo-up", "2.0", "it demo-trigger"),
        ];
        assert_eq!(
            check(&before, &after, "demo-up", &["demo-up"]),
            Some("demo-tool".to_owned())
        );
    }

    #[test]
    fn first_difference_names_a_package() {
        let a = [st("demo-a", "1", "ii "), st("demo-b", "1", "ii ")];
        assert_eq!(first_difference(&a, &a), None);
        let b = [st("demo-a", "1", "ii "), st("demo-b", "1", "it x")];
        assert_eq!(first_difference(&a, &b), Some("demo-b".to_owned()));
        assert_eq!(first_difference(&a, &a[..1]), Some("demo-b".to_owned()));
        let c = [st("demo-a", "2", "ii "), st("demo-b", "1", "ii ")];
        assert_eq!(first_difference(&a, &c), Some("demo-a".to_owned()));
    }

    /// The step's case (review P163-C1): a judged await-interest package
    /// (in `own`) losing a pending trigger is accepted; an unjudged one is
    /// refused.
    #[test]
    fn forced_processing_only_of_judged_packages() {
        let before = [st("demo-consumer", "2.0-1", "it demo-trig")];
        let after = [st("demo-consumer", "2.0-1", "ii ")];
        assert_eq!(change(&before, &after, &["demo-consumer"], &[]), None);
        assert_eq!(
            change(&before, &after, &[], &["demo-consumer"]),
            Some("demo-consumer".to_owned())
        );
    }

    #[test]
    fn trigger_recipients() {
        let Ok(got) = recipients(&[
            st("demo-b", "1", "it demo-trig"),
            st("demo-a", "2:1.0", "it demo-trig"),
            // Awaiting, and pending triggers of its own: a recipient.
            st("demo-w", "1", "iW demo-trig2|demo-a"),
            // Awaiting only: not one.
            st("demo-v", "1", "iW |demo-a"),
            st("demo-tool", "1", "ii "),
            // Two architectures at one version: once.
            st("demo-b", "1", "it demo-trig"),
        ]) else {
            panic!("refused");
        };
        assert_eq!(
            got.iter()
                .map(|r| (r.package.as_str(), r.version.as_str()))
                .collect::<Vec<_>>(),
            [("demo-a", "2:1.0"), ("demo-b", "1"), ("demo-w", "1")]
        );
        for bad in [
            vec![st("demo-b", "1", "it x"), st("demo-b", "2", "it x")],
            vec![st("demo-b", "1", "itRx")],
            vec![st("demo-b", "", "it x")],
            // Pending triggers in a state that has none.
            vec![st("demo-b", "1", "iF x")],
        ] {
            let Err(s) = recipients(&bad) else {
                panic!("{bad:?}");
            };
            assert_eq!(s.fail.code, Refusal::DpkgPendingWork);
            assert_eq!(s.package.as_deref(), Some("demo-b"));
        }
    }

    fn run_changed(
        before: &[PackageStatus],
        after: &[PackageStatus],
        skip: &[&str],
        own: &[&str],
        judged: &[&str],
        awaiting: &[&str],
    ) -> Option<String> {
        let awaiting = set(awaiting);
        let own: BTreeSet<String> = set(own).into_iter().chain(awaiting.clone()).collect();
        let skip = set(skip);
        let cleared = own
            .iter()
            .cloned()
            .chain(set(judged))
            .chain(skip.clone())
            .collect();
        db_change(
            before,
            after,
            &Allowed {
                skip: &skip,
                own: &own,
                cleared: &cleared,
                awaiting: &awaiting,
            },
        )
    }

    const TRIGGERED: &str =
        "#!/bin/sh\nset -e\n[ \"$1\" != triggered ] || dpkg-trigger demo-cascade\n";

    fn consumers_and_producers() -> crate::real_dpkg::Tree {
        use crate::real_dpkg::{Deb, Tree};
        let t = Tree::new();
        let native = t.dpkg(&["--print-architecture"]).trim().to_owned();
        let deb = |name, version, arch, control, triggers, files: &[&str], postinst| {
            t.deb(&Deb {
                name,
                version,
                arch,
                control,
                triggers,
                files,
                postinst,
                ..Deb::default()
            })
        };
        let first = [
            deb(
                "demo-man",
                "1.0",
                "all",
                "",
                "interest-noawait /usr/share/man\n",
                &["/usr/bin/demo-man"],
                TRIGGERED,
            ),
            deb(
                "demo-ld",
                "1.0",
                &native,
                "Multi-Arch: same\n",
                "interest demo-ldconfig\ninterest demo-explicit\n",
                &["/usr/bin/demo-ld"],
                "#!/bin/sh\nexit 0\n",
            ),
            deb(
                "demo-second",
                "1.0",
                "all",
                "",
                "interest-noawait demo-cascade\n",
                &["/usr/bin/demo-second"],
                "#!/bin/sh\nexit 0\n",
            ),
            deb("demo-out", "1.0", "all", "", "", &["/usr/bin/demo-out"], ""),
            deb("demo-a", "1.0", "all", "", "", &["/usr/bin/demo-a"], ""),
            deb("demo-b", "1.0", "all", "", "", &["/usr/bin/demo-b"], ""),
        ];
        let mut args = vec!["-i"];
        args.extend(first.iter().map(String::as_str));
        t.dpkg(&args);
        t
    }

    fn producers(t: &crate::real_dpkg::Tree) -> [String; 2] {
        use crate::real_dpkg::Deb;
        [
            t.deb(&Deb {
                name: "demo-a",
                version: "1.1",
                arch: "all",
                triggers: "activate demo-ldconfig\n",
                files: &["/usr/bin/demo-a", "/usr/share/man/man1/demo-a.1"],
                ..Deb::default()
            }),
            t.deb(&Deb {
                name: "demo-b",
                version: "1.1",
                arch: "all",
                triggers: "activate demo-explicit\nactivate demo-ldconfig\n",
                files: &["/usr/bin/demo-b", "/usr/share/man/man1/demo-b.1"],
                postinst: "#!/bin/sh\nset -e\ndpkg-trigger --by-package=demo-out --await demo-explicit\n",
                ..Deb::default()
            }),
        ]
    }

    fn entry<'a>(all: &'a [PackageStatus], p: &str) -> &'a PackageStatus {
        all.iter().find(|s| s.package == p).unwrap()
    }

    #[test]
    fn dpkg_1_22_leaves_deferred_triggers_the_stage_accepts_and_settles() {
        use crate::real_dpkg as real;
        use crate::verify::{StatePhase, vector_holds};
        if !real::have(&real::DPKG_FAMILY) {
            return;
        }
        let t = consumers_and_producers();
        let judged = ["demo-a", "demo-b", "demo-ld"];
        assert_eq!(t.await_interests(), set(&["demo-ld"]));
        let before = t.statuses();
        assert!(before.iter().all(|s| &s.abbrev == b"ii "), "{before:?}");
        let vector: Vec<ud_root_proto::message::Expected> = before
            .iter()
            .map(|s| ud_root_proto::message::Expected {
                package: s.package.clone(),
                version: Some(s.version.clone()),
                architecture: Some(s.architecture.clone()),
            })
            .collect();
        let effects: Vec<Effect> = ["demo-a", "demo-b"]
            .map(|p| Effect {
                package: p.into(),
                installed: Some("1.0".into()),
                candidate: Some("1.1".into()),
            })
            .to_vec();

        let debs = producers(&t);
        t.dpkg(&[
            "--no-triggers",
            "--auto-deconfigure",
            "--unpack",
            &debs[0],
            &debs[1],
        ]);
        assert_eq!(t.await_interests(), set(&["demo-ld"]));
        let unpacked = t.statuses();
        assert_eq!(&entry(&unpacked, "demo-a").abbrev, b"iU ");
        assert!(!entry(&unpacked, "demo-a").awaited.is_empty());
        assert_eq!(&entry(&unpacked, "demo-man").abbrev, b"it ");
        assert_eq!(entry(&unpacked, "demo-man").pending, ["/usr/share/man"]);
        assert_eq!(
            run_changed(
                &before,
                &unpacked,
                &["demo-a", "demo-b"],
                &[],
                &judged,
                &["demo-ld"]
            ),
            None
        );
        assert!(vector_holds(&vector, &unpacked, &StatePhase::AfterPackageStep(&effects)).is_ok());
        assert!(vector_holds(&vector, &unpacked, &StatePhase::Settled).is_err());
        assert_eq!(effects_not_as_installed(&effects, &unpacked), None);

        t.dpkg(&["--no-triggers", "--configure", "demo-a", "demo-b"]);
        assert_eq!(t.await_interests(), set(&["demo-ld"]));
        let configured = t.statuses();
        for p in ["demo-a", "demo-b", "demo-out"] {
            let s = entry(&configured, p);
            assert_eq!(&s.abbrev, b"iW ", "{s:?}");
            assert_eq!(
                s.awaited.iter().map(|w| package_of(w)).collect::<Vec<_>>(),
                [Some("demo-ld")]
            );
        }
        assert_eq!(entry(&configured, "demo-ld").pending.len(), 2);
        assert_eq!(
            run_changed(
                &unpacked,
                &configured,
                &[],
                &["demo-a", "demo-b"],
                &judged,
                &["demo-ld"]
            ),
            None
        );
        assert_eq!(
            run_changed(
                &unpacked,
                &configured,
                &[],
                &["demo-a", "demo-b"],
                &judged,
                &[]
            ),
            Some("demo-out".into()),
        );
        let due = |all: &[PackageStatus]| -> Vec<String> {
            recipients(all)
                .unwrap_or_else(|s| panic!("{:?}", s.fail))
                .into_iter()
                .map(|r| r.package)
                .collect()
        };
        assert_eq!(due(&configured), ["demo-ld", "demo-man"]);

        t.dpkg(&["--no-triggers", "--triggers-only", "demo-ld", "demo-man"]);
        let first = t.statuses();
        assert_eq!(entry(&first, "demo-second").pending, ["demo-cascade"]);
        assert_eq!(
            run_changed(
                &configured,
                &first,
                &[],
                &["demo-ld", "demo-man"],
                &judged,
                &["demo-ld"]
            ),
            None
        );
        assert_eq!(due(&first), ["demo-second"]);
        t.dpkg(&["--no-triggers", "--triggers-only", "demo-second"]);
        let done = t.statuses();
        assert_eq!(
            run_changed(&first, &done, &[], &["demo-second"], &judged, &["demo-ld"]),
            None
        );
        assert!(due(&done).is_empty());
        assert!(done.iter().all(|s| &s.abbrev == b"ii "), "{done:?}");
        assert_eq!(apt::pending_set(&done).map(|p| p.len()).ok(), Some(0));
        let after: Vec<ud_root_proto::message::Expected> = done
            .iter()
            .map(|s| ud_root_proto::message::Expected {
                package: s.package.clone(),
                version: Some(s.version.clone()),
                architecture: Some(s.architecture.clone()),
            })
            .collect();
        assert!(vector_holds(&after, &done, &StatePhase::Settled).is_ok());
    }

    #[test]
    fn dpkg_1_22_rewrites_a_trigger_list_in_another_order_and_the_stage_accepts_it() {
        use crate::real_dpkg as real;
        if !real::have(&real::DPKG_FAMILY) {
            return;
        }
        let t = consumers_and_producers();
        let debs = producers(&t);
        t.dpkg(&["--no-triggers", "-i", &debs[0], &debs[1]]);
        let before = t.statuses();
        let other = t.deb(&real::Deb {
            name: "demo-other",
            version: "1.0",
            arch: "all",
            files: &["/usr/bin/demo-other"],
            ..real::Deb::default()
        });
        t.dpkg(&["--no-triggers", "-i", &other]);
        let after = t.statuses();
        let (a, b) = (entry(&before, "demo-ld"), entry(&after, "demo-ld"));
        assert_eq!(
            a.pending.iter().rev().collect::<Vec<_>>(),
            b.pending.iter().collect::<Vec<_>>()
        );
        assert_eq!(a.pending.len(), 2);
        assert_eq!(
            run_changed(&before, &after, &["demo-other"], &[], &[], &[]),
            None
        );
    }

    #[test]
    fn dpkg_1_22_database_changes_outside_the_run_are_refused() {
        use crate::real_dpkg as real;
        if !real::have(&real::DPKG_FAMILY) {
            return;
        }
        let t = consumers_and_producers();
        let debs = producers(&t);
        let before = t.statuses();
        t.dpkg(&["--no-triggers", "--unpack", &debs[0], &debs[1]]);
        let after = t.statuses();
        assert_eq!(
            run_changed(&before, &after, &["demo-a"], &[], &[], &["demo-ld"]),
            Some("demo-b".into())
        );
        t.dpkg(&["--no-triggers", "--triggers-only", "demo-man"]);
        let ran = t.statuses();
        assert_eq!(
            run_changed(&after, &ran, &[], &[], &[], &["demo-ld"]),
            Some("demo-man".into())
        );
        t.dpkg(&["--no-triggers", "--configure", "demo-a", "demo-b"]);
        let waiting = t.statuses();
        t.dpkg(&["--no-triggers", "--triggers-only", "demo-ld"]);
        let cleared = t.statuses();
        assert_eq!(
            run_changed(&waiting, &cleared, &[], &[], &[], &[]),
            Some("demo-a".into())
        );
        t.dpkg(&["-r", "demo-out"]);
        assert_eq!(
            run_changed(&cleared, &t.statuses(), &[], &[], &[], &["demo-ld"]),
            Some("demo-out".into())
        );
    }
}
