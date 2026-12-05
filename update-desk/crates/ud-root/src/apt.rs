//! What the apt verbs run and read (PLAN Task 27 Part C2a; DESIGN 14.4
//! *As built (Part C2a)*): `apt-get` at its fixed path with fixed options
//! and a fixed environment, the effect-set grammar of `apt-get -s`, and
//! the downloads `--download-only` leaves in apt's archive cache.
//!
//! **The effect set** is read from the simulation's `Inst`, `Remv` and
//! `Purg` lines, exactly as apt's `pkgSimulate` writes them, or refused;
//! `Conf` lines and prose are skipped, and apt's markers of a state broken
//! between two of its steps are read and discarded. See
//! [`parse_simulation`].
//!
//! **Downloads** are found by listing the archive cache, never by
//! predicting a path: [`locate`] picks, for each candidate, the one entry
//! whose name apt's archive naming gives it, whatever its architecture.
//! The unit check then confirms each (root-owned and writable by no one
//! else, with every directory above it; `dpkg-deb --show` naming the
//! effect set's package and version).

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::process::{ExitStatus, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use ud_root_proto::grammar::{deb_package_ok, deb_version_ok};
use ud_root_proto::{Effect, Refusal};

use crate::Fail;
use crate::units::Downloaded;

/// The fixed executable (**designer's call**; one path in the release
/// build, which Part E's install page lists).
pub(crate) const APT_GET: &str = "/usr/bin/apt-get";

/// apt's archive cache, pinned on every call ([`common_args`]) so a host's
/// `apt.conf` cannot move it.
pub(crate) const ARCHIVES: &str = "/var/cache/apt/archives";

/// The variables every `apt-get` gets beside the fixed `PATH` and
/// `LC_ALL` (**designer's call**): no debconf question, no
/// `apt-listchanges` pager.
pub(crate) const APT_ENV: [(&str, &str); 2] = [
    ("DEBIAN_FRONTEND", "noninteractive"),
    ("APT_LISTCHANGES_FRONTEND", "none"),
];

/// Time bounds (**designer's calls**). The package step has none of its
/// own: the unit's deadline (`RuntimeMaxSec=900`) ends it with the whole
/// control group, so dpkg is never left running behind a killed
/// `apt-get` while the step goes on.
pub(crate) const SIMULATE_TIME: Duration = Duration::from_secs(120);
pub(crate) const DOWNLOAD_TIME: Duration = Duration::from_secs(600);
pub(crate) const UPDATE_TIME: Duration = Duration::from_secs(600);

/// The most simulation output read (**designer's call**).
pub(crate) const SIMULATE_CAP: usize = 8 << 20;

/// The most entries of the archive cache listed (**designer's call**).
const MAX_ARCHIVE_ENTRIES: usize = 1 << 18;

/// apt's and dpkg's lock files, named in an `apt_locked` refusal.
pub(crate) const LOCKS: [&str; 4] = [
    "/var/lib/dpkg/lock-frontend",
    "/var/lib/dpkg/lock",
    "/var/cache/apt/archives/lock",
    "/var/lib/apt/lists/lock",
];

/// Options on every call (**designer's calls**): quiet output for a log;
/// the archive cache pinned; a held dpkg lock failing at once rather than
/// waiting (apt's archive and list locks never wait).
pub(crate) fn common_args() -> Vec<String> {
    [
        // DESIGN 15.2.2 (PLAN Task 33 Batch 1): `-q=2` on every call.
        "-q=2",
        "-o",
        "Dir::Cache::Archives=/var/cache/apt/archives/",
        "-o",
        "DPkg::Lock::Timeout=0",
    ]
    .map(str::to_owned)
    .to_vec()
}

fn with(mut a: Vec<String>, rest: &[&str], packages: &[String]) -> Vec<String> {
    a.extend(rest.iter().map(|s| (*s).to_owned()));
    a.extend(packages.iter().cloned());
    a
}

/// `apt-get update`, with every failed source an error (DESIGN 15.2.2,
/// PLAN Task 33 Batch 1: without it apt 3.0 exits 0 on a failed
/// verification and keeps the stale lists).
pub(crate) fn update_args() -> Vec<String> {
    with(
        common_args(),
        &["-o", "APT::Update::Error-Mode=any", "update"],
        &[],
    )
}

/// The resolutions (DESIGN 14.4's table; PLAN Task 27 Part C2b,
/// **designer's call**): `apt-plan` and `apt-upgrade` upgrade only
/// installed packages; `apt-plan-install` and `apt-install` may install
/// new ones; `apt-plan-repair` and `apt-repair` let apt fix broken
/// dependencies (`-f`). Each refuses a removal (`--no-remove`).
///
/// The apt `restore` (PLAN Task 27 Part D1; DESIGN 14.5's `apt` row):
/// `install --allow-downgrades --no-install-recommends` with the kept
/// `.deb` files by path and each package the run newly installed suffixed
/// `-`, one transaction, so apt orders `Breaks` and `Conflicts` itself.
/// It cannot take `--no-remove`, which refuses the removals it names; what
/// it may remove is bounded instead by the simulation, the unpack-time
/// bound and the hook (`crate::step`). It sets [`RESTORE_REMOVE_ONLY`] on
/// its simulation and its package step (review P168-C1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Upgrade,
    Install,
    Repair,
    Restore,
    /// Without `--no-remove`, apt's simulation lists what it would remove.
    UpgradeRemoving,
}

/// What the restore sets so a removal stays a removal (review P168-C1,
/// **designer's call**): apt-get(8) names one setting that turns a removal
/// into a purge, `APT::Get::Purge` (`--purge`; the `purge` and `autopurge`
/// commands are never run), which a host's `apt.conf` may set; the restore
/// sets it false on the command line, which apt reads after its
/// configuration files. `APT::Get::AutomaticRemove` (`--auto-remove`)
/// would add removals of unused dependencies, which the simulation would
/// refuse anyway; it is set false so the transaction is the named one.
pub(crate) const RESTORE_REMOVE_ONLY: [&str; 2] =
    ["APT::Get::Purge=false", "APT::Get::AutomaticRemove=false"];

impl Mode {
    fn request(self) -> &'static [&'static str] {
        match self {
            Mode::Upgrade => &["install", "--only-upgrade", "--no-remove"],
            Mode::UpgradeRemoving => &["install", "--only-upgrade"],
            Mode::Install => &["install", "--no-remove"],
            Mode::Repair => &["-f", "install", "--no-remove"],
            Mode::Restore => &[
                "-o",
                RESTORE_REMOVE_ONLY[0],
                "-o",
                RESTORE_REMOVE_ONLY[1],
                "install",
                "--allow-downgrades",
                "--no-install-recommends",
            ],
        }
    }
}

/// The restore's request (PLAN Task 27 Part D1): each kept `.deb` by its
/// absolute path, then each package to remove suffixed `-`. Every path is
/// `/var/lib/update-desk/backup/…/<sha256>.deb`, and every name within the
/// package grammar, so none starts with `-`. apt takes an argument holding
/// a `/` and ending in `.deb` as a package file (apt-get(8)).
pub(crate) fn restore_request(files: &[String], removals: &[String]) -> Vec<String> {
    files
        .iter()
        .cloned()
        .chain(removals.iter().map(|p| format!("{p}-")))
        .collect()
}

fn joined(head: &[&'static str], mode: Mode) -> Vec<&'static str> {
    let mut v = head.to_vec();
    v.extend(mode.request());
    v
}

/// The simulation (DESIGN 14.4's `apt-plan` row) in `mode`.
pub(crate) fn simulate_args(mode: Mode, packages: &[String]) -> Vec<String> {
    with(common_args(), &joined(&["-s"], mode), packages)
}

/// Every effect that installs, pinned as `<pkg>=<candidate>` (review
/// P158-C1, **designer's call**): the final simulation, the download and
/// the package step name the whole set at its exact versions, so apt
/// cannot resolve another version or another package in between. A
/// removal is never named (`--no-remove` stops it). The names and versions
/// are within their grammars, so none starts with `-`.
pub(crate) fn pins(effects: &[Effect]) -> Vec<String> {
    effects
        .iter()
        .filter_map(|e| Some(format!("{}={}", e.package, e.candidate.as_ref()?)))
        .collect()
}

/// The hook apt runs, with its lock held, just before it hands dpkg
/// anything (`DPkg::Pre-Install-Pkgs`, review P158-C1): the wrapper's own
/// fixed `apt-verify <id>`, run by apt through `/bin/sh` (the id is 32 hex
/// digits, so nothing in it is special to the shell).
pub(crate) fn hook_command(id: &str) -> String {
    format!(
        "{} {} {id}",
        ud_root_proto::WRAPPER_PATH,
        crate::verify::VERIFY_ARG
    )
}

/// Review P328 (DESIGN 15.2.8): the checkpoint apt runs after its last
/// dpkg call, while it still holds dpkg's frontend lock
/// (`DPkg::Post-Invoke`): the wrapper's own fixed `apt-snapshot <id>`,
/// which records dpkg's database and the trigger interests for the step to
/// compare once it holds the lock itself.
pub(crate) fn snapshot_command(id: &str) -> String {
    format!(
        "{} {} {id}",
        ud_root_proto::WRAPPER_PATH,
        crate::snapshot::SNAPSHOT_ARG
    )
}

/// The download of the simulated set into the archive cache (`packages`
/// are [`pins`]).
pub(crate) fn download_args(mode: Mode, packages: &[String]) -> Vec<String> {
    with(
        common_args(),
        &joined(&["-y", "--download-only"], mode),
        packages,
    )
}

/// `apt-keep`'s download of one installed version into the current
/// directory (PLAN Task 27 Part C2b): `apt-get download <pkg>=<ver>`.
pub(crate) fn fetch_args(pin: &str) -> Vec<String> {
    with(common_args(), &["download"], &[pin.to_owned()])
}

/// apt's options for the package step that defer trigger processing
/// (review P162-C1), all three set explicitly: `DPkg::NoTriggers` passes
/// `--no-triggers` to every dpkg run of the transaction; apt.conf(5) gives
/// `DPkg::ConfigurePending` the value of `NoTriggers` by default, which
/// would end the step with `dpkg --configure --pending` and run every
/// pending trigger, so it is turned off; `DPkg::TriggersPending` likewise.
pub(crate) const NO_TRIGGERS: [&str; 3] = [
    "DPkg::NoTriggers=true",
    "DPkg::ConfigurePending=false",
    "DPkg::TriggersPending=false",
];

/// The package step (**designer's calls**): `--no-download`, so apt
/// installs only what is in the archive cache, which the unit check
/// judged, and fails rather than fetching anything else; a changed
/// configuration file keeps the local version where one was modified and
/// takes the default otherwise (`--force-confdef --force-confold`, as
/// unattended upgrades do), so dpkg never asks.
///
/// `packages` are [`pins`]. The hook ([`hook_command`]) is appended to
/// `DPkg::Pre-Install-Pkgs`, with protocol version 3 requested under both
/// spellings of its options key: apt's manual names it
/// `DPkg::Tools::options::<cmd>`, and by our reading of apt's source
/// `<cmd>` is the command up to its first space. Either way the hook
/// refuses anything below version 3.
///
/// **Triggers deferred** (review P162-C1): [`NO_TRIGGERS`], so dpkg only
/// records the triggers the transaction activates and apt runs no `dpkg
/// --configure --pending` of its own at the end; the step then unit checks
/// each recipient before its triggers run (`crate::step`).
pub(crate) fn install_args(id: &str, mode: Mode, packages: &[String]) -> Vec<String> {
    let hook = hook_command(id);
    let mut a = common_args();
    a.extend([
        "-o".to_owned(),
        format!("DPkg::Pre-Install-Pkgs::={hook}"),
        "-o".to_owned(),
        format!(
            "DPkg::Tools::options::{}::Version=3",
            ud_root_proto::WRAPPER_PATH
        ),
        "-o".to_owned(),
        format!("DPkg::Tools::options::{hook}::Version=3"),
        "-o".to_owned(),
        format!("DPkg::Post-Invoke::={}", snapshot_command(id)),
        // Review P329-4: apt's own locking, whatever a host setting says;
        // its hooks then check that it holds the frontend lock.
        "-o".to_owned(),
        "Debug::NoLocking=false".to_owned(),
    ]);
    for o in NO_TRIGGERS {
        a.extend(["-o".to_owned(), o.to_owned()]);
    }
    with(
        a,
        &joined(
            &[
                "-o",
                "Dpkg::Options::=--force-confdef",
                "-o",
                "Dpkg::Options::=--force-confold",
                "-y",
                "--no-download",
            ],
            mode,
        ),
        packages,
    )
}

// --- dpkg's unfinished work (review P158-C2) ---

/// `dpkg`: `--audit` (**designer's call**: it reads the database and runs
/// no package code), and `apt-repair`'s `--configure -a` and the trigger
/// rounds' `--triggers-only` (`crate::step`), both with `--no-triggers`.
pub(crate) const DPKG: &str = "/usr/bin/dpkg";

/// Bounds of the precondition (**designer's calls**): every package's
/// status line, at most 64 MiB, within 60 s; `dpkg --audit`, 1 MiB, 60 s.
const STATUS_CAP: usize = 64 << 20;
const AUDIT_CAP: usize = 1 << 20;
const PENDING_TIME: Duration = Duration::from_secs(60);

/// The precondition against pending work (review P158-C2, **designer's
/// call**): every package dpkg knows must be installed (`i`), have only
/// its configuration files (`c`) or not be installed (`n`), with no error
/// flag (`R`, reinstallation required); and `dpkg --audit` must report
/// nothing. A package half-installed, unpacked, half-configured, awaiting
/// or pending triggers refuses as `dpkg_pending_work`, naming it: dpkg
/// would finish its work during the upgrade, and its maintainer script
/// could start a unit nothing checked. This fails closed until Part C2b's
/// `apt-repair`.
///
/// It runs three times in `apt-upgrade`: before the first simulation,
/// right before the package step, and in the `apt-verify` hook while apt
/// holds its locks (review P159-C1). Both programs only read dpkg's
/// database, so they take none of its locks; each is ownership-checked
/// here, since the hook calls this outside the step.
pub(crate) fn pending_work() -> Result<(), (Fail, Option<String>)> {
    for st in statuses()? {
        let unfinished = !b"icn".contains(&st.abbrev[1])
            || st.abbrev[2] != b' '
            || !st.pending.is_empty()
            || !st.awaited.is_empty();
        if unfinished {
            return Err((Fail::new(Refusal::DpkgPendingWork), Some(st.package)));
        }
    }
    audit()
}

/// One line of dpkg's database.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PackageStatus {
    pub package: String,
    pub version: String,
    /// `db:Status-Abbrev`: desired, status and error flags.
    pub abbrev: [u8; 3],
    /// `Triggers-Pending`: the names of its pending triggers (review
    /// P163-C2), as dpkg wrote them.
    pub pending: Vec<String>,
    /// `Triggers-Awaited`: the packages whose trigger processing it awaits,
    /// each `<pkg>` or `<pkg>:<arch>`.
    pub awaited: Vec<String>,
    /// `Provides`: the names it provides (review P164-C1), versions and
    /// architecture qualifiers dropped (a provided name is matched whatever
    /// its version).
    pub provides: Vec<String>,
    /// `binary:Package`: the name with an architecture qualifier where
    /// dpkg needs one to tell instances apart (review P165-C1: what
    /// `dpkg-query -L` is given).
    pub binary: String,
    /// `Architecture`, read with the status; empty where dpkg records none.
    pub architecture: String,
}

/// A trigger name as dpkg allows one (**designer's call**, after dpkg's
/// own rule): 1 to 4096 bytes of printable ASCII, no space.
pub(crate) fn trigger_name_ok(s: &str) -> bool {
    (1..=4096).contains(&s.len()) && s.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

/// `<pkg>` or `<pkg>:<arch>`, as dpkg names a package in its trigger
/// fields and files; the package name.
pub(crate) fn package_of(s: &str) -> Option<&str> {
    match s.split_once(':') {
        Some((p, a)) if deb_package_ok(p) && arch_ok(a) => Some(p),
        None if deb_package_ok(s) => Some(s),
        _ => None,
    }
}

/// dpkg-query's `${Triggers-Pending}` and `${Triggers-Awaited}`: empty, or
/// each item, the first included, after one space, and each `ok`.
fn trigger_items(s: &str, ok: impl Fn(&str) -> bool) -> Option<Vec<String>> {
    if s.is_empty() {
        return Some(Vec::new());
    }
    s.strip_prefix(' ')?
        .split(' ')
        .map(|w| ok(w).then(|| w.to_owned()))
        .collect()
}

/// The lines of [`statuses`]'s query, strictly read: eight tab-separated
/// fields, a package name, a version (empty for a package dpkg knows only
/// by name), three status bytes, the two trigger lists, `Provides` as
/// dpkg writes a relation field ([`crate::unpack::parse_relations`]),
/// `binary:Package`, the name or `<name>:<arch>`, and `Architecture`.
pub(crate) fn parse_statuses(text: &str) -> Option<Vec<PackageStatus>> {
    let mut v = Vec::new();
    for line in text.lines() {
        let [p, ver, a, pend, awaited, provides, binary, arch] =
            line.split('\t').collect::<Vec<_>>()[..]
        else {
            return None;
        };
        let ab = a.as_bytes();
        if !deb_package_ok(p)
            || !(ver.is_empty() || deb_version_ok(ver))
            || ab.len() != 3
            || package_of(binary) != Some(p)
            || !(arch.is_empty() || arch_ok(arch))
        {
            return None;
        }
        v.push(PackageStatus {
            package: p.to_owned(),
            version: ver.to_owned(),
            abbrev: [ab[0], ab[1], ab[2]],
            pending: trigger_items(pend, trigger_name_ok)?,
            awaited: trigger_items(awaited, |w| package_of(w).is_some())?,
            provides: crate::unpack::parse_relations(provides)?
                .into_iter()
                .map(|r| r.name)
                .collect(),
            binary: binary.to_owned(),
            architecture: arch.to_owned(),
        });
    }
    Some(v)
}

fn query_failed() -> (Fail, Option<String>) {
    (
        Fail::at(Refusal::PackageQueryFailed, crate::units::dpkg::DPKG_QUERY),
        None,
    )
}

pub(crate) fn trusted_dpkg() -> Result<(), (Fail, Option<String>)> {
    for exe in [crate::units::dpkg::DPKG_QUERY, DPKG] {
        crate::checks::trusted(exe, crate::checks::Want::Executable, Refusal::InsecurePath)
            .map_err(|f| (f, None))?;
    }
    Ok(())
}

pub(crate) const STATUSES_QUERY: [&str; 2] = [
    "--show",
    "--showformat=${Package}\\t${Version}\\t${db:Status-Abbrev}\\t${Triggers-Pending}\\t${Triggers-Awaited}\\t${Provides}\\t${binary:Package}\\t${Architecture}\\n",
];

/// Every package dpkg knows, as `dpkg-query --show` reads it with no
/// package named, each line strictly read ([`parse_statuses`]; at most 64
/// MiB, 60 s), with its pending and awaited triggers (review P163-C2),
/// what it provides (review P164-C1) and its unambiguous name (review
/// P165-C1).
pub(crate) fn statuses() -> Result<Vec<PackageStatus>, (Fail, Option<String>)> {
    use crate::units::run::capture;
    trusted_dpkg()?;
    let args = STATUSES_QUERY.map(str::to_owned);
    let (st, out) = capture(
        crate::units::dpkg::DPKG_QUERY,
        &args,
        STATUS_CAP,
        PENDING_TIME,
    )
    .map_err(|_| query_failed())?;
    if !st.success() {
        return Err(query_failed());
    }
    let text = std::str::from_utf8(&out).map_err(|_| query_failed())?;
    parse_statuses(text).ok_or_else(query_failed)
}

/// `dpkg --audit` reports nothing.
pub(crate) fn audit() -> Result<(), (Fail, Option<String>)> {
    use crate::units::run::capture;
    trusted_dpkg()?;
    let (st, out) = capture(DPKG, &["--audit".to_owned()], AUDIT_CAP, PENDING_TIME)
        .map_err(|_| (Fail::at(Refusal::DpkgPendingWork, DPKG), None))?;
    if !st.success() || !out.is_empty() {
        return Err((Fail::at(Refusal::DpkgPendingWork, DPKG), None));
    }
    Ok(())
}

/// `apt-repair`'s pending set (PLAN Task 27 Part C2b, **designer's
/// call**): every package dpkg has unpacked (`U`), half-configured (`F`),
/// awaiting (`W`) or with pending triggers (`t`), at the version dpkg
/// recorded, which is what is on disk; sorted, each once. These are the
/// only states `dpkg --configure -a` acts on. A half-installed package
/// (`H`) or one needing reinstallation (error flag `R`) refuses as
/// `repair_unsupported`, naming it: its files may be partial, and the
/// unit check cannot judge them (fail-closed). Installed (`i`),
/// configuration files only (`c`) and not installed (`n`) are not pending.
pub(crate) fn pending_set(
    all: &[PackageStatus],
) -> Result<Vec<ud_root_proto::PackageVersion>, (Fail, Option<String>)> {
    let mut set: BTreeMap<String, String> = BTreeMap::new();
    for s in all {
        let unsupported = || {
            (
                Fail::new(Refusal::RepairUnsupported),
                Some(s.package.clone()),
            )
        };
        if s.abbrev[2] != b' ' || s.abbrev[1] == b'H' {
            return Err(unsupported());
        }
        if !b"UFWt".contains(&s.abbrev[1]) {
            continue;
        }
        // Two architectures at different versions, or no version.
        if s.version.is_empty() || set.get(&s.package).is_some_and(|v| *v != s.version) {
            return Err(unsupported());
        }
        set.insert(s.package.clone(), s.version.clone());
    }
    if set.len() > ud_root_proto::verb::MAX_LIST {
        return Err((Fail::new(Refusal::RepairUnsupported), None));
    }
    Ok(set
        .into_iter()
        .map(|(package, version)| ud_root_proto::PackageVersion { package, version })
        .collect())
}

// --- the effect-set grammar ---

pub(crate) use ud_root_proto::grammar::deb_arch_ok as arch_ok;

/// A release string as apt's `VerIterator::RelStr` writes it before the
/// architecture: free text (an origin may hold spaces, commas or a `.`),
/// but no control character and none of `()[]`, which would make the line
/// ambiguous (**designer's call**). Empty when the version has no source.
fn release_ok(s: &str) -> bool {
    !s.chars().any(|c| c.is_control() || "()[]".contains(c))
}

/// `[<version>]`, the installed version.
fn bracketed(s: &str) -> Option<String> {
    let v = s.strip_prefix('[')?.strip_suffix(']')?;
    deb_version_ok(v).then(|| v.to_owned())
}

/// `(<candidate> <release> [<arch>])`: the candidate version.
fn candidate(s: &str) -> Option<String> {
    let body = s.strip_prefix('(')?.strip_suffix("])")?;
    let (version, rel) = body.split_once(' ')?;
    let (release, arch) = rel.rsplit_once(" [")?;
    (deb_version_ok(version) && release_ok(release) && arch_ok(arch)).then(|| version.to_owned())
}

/// A package as apt's `FullName(false)` writes it in a marker:
/// `<pkg>:<arch>`, the architecture always named.
fn full_name_ok(s: &str) -> bool {
    s.split_once(':')
        .is_some_and(|(p, a)| deb_package_ok(p) && arch_ok(a))
}

/// What apt's `pkgSimulate` may write after a line's last group (audit
/// W-M2, **designer's call**; DESIGN 14.4 *As built (audit W-M2)*), as
/// its `RealInstall`, `RealRemove` and `ShortBreaks` write it: on an
/// `Inst` line (`conflicts`), zero or more ` [<a> on <b>]`, a conflict or
/// pre-dependency of `<a>` on `<b>` not yet satisfied; then, on any line,
/// at most one ` [` with each package left broken followed by one space,
/// then `]` (` []` when every broken one is already handled). Nothing
/// else; nothing after. Both mark apt's state between two steps of its
/// own order, not the end: the plan's final state is the one apt's
/// resolver accepted, or apt exits non-zero, which refuses. The marker is
/// read and discarded; the raw line stays in the request's output.
fn markers_ok(suffix: &str, conflicts: bool) -> bool {
    let mut rest = suffix;
    while !rest.is_empty() {
        let Some(r) = rest.strip_prefix(" [") else {
            return false;
        };
        let Some((body, after)) = r.split_once(']') else {
            return false;
        };
        match body.split_once(" on ") {
            Some((a, b)) if conflicts => {
                if !(full_name_ok(a) && full_name_ok(b)) {
                    return false;
                }
                rest = after;
            }
            // The broken list: the last group.
            _ => {
                return after.is_empty()
                    && (body.is_empty()
                        || body
                            .strip_suffix(' ')
                            .is_some_and(|b| b.split(' ').all(full_name_ok)));
            }
        }
    }
    true
}

/// `s` split after its first `close`: a group ends at its first closing
/// mark, as no version, release or architecture holds one. What follows
/// is [`markers_ok`]'s.
fn group(s: &str, close: char) -> Option<(&str, &str)> {
    s.find(close).map(|i| s.split_at(i + 1))
}

/// One action line, after its keyword: the effect, or `None` if it breaks
/// the grammar.
fn action(keyword: &str, rest: &str) -> Option<Effect> {
    let (package, rest) = rest.split_once(' ')?;
    if !deb_package_ok(package) {
        return None;
    }
    let (installed, candidate) = match keyword {
        // `Inst <pkg> [<installed>] (<candidate> <release> [<arch>])`, the
        // installed part absent for a new package.
        "Inst" => {
            let (inst, rest) = if rest.starts_with('[') {
                let (inst, cand) = rest.split_once(' ')?;
                (Some(bracketed(inst)?), cand)
            } else {
                (None, rest)
            };
            let (cand, suffix) = group(rest, ')')?;
            if !markers_ok(suffix, true) {
                return None;
            }
            (inst, Some(candidate(cand)?))
        }
        // `Remv <pkg> [<installed>]`, `Purg` alike.
        _ => {
            let (inst, suffix) = group(rest, ']')?;
            if !markers_ok(suffix, false) {
                return None;
            }
            (Some(bracketed(inst)?), None)
        }
    };
    Some(Effect {
        package: package.to_owned(),
        installed,
        candidate,
    })
}

/// The effect set of `apt-get -s` output (**designer's call**, DESIGN 14.4
/// *As built (Part C2a)*). Lines are split at newlines; a line whose first
/// space-separated word is `Inst`, `Remv` or `Purg` must be exactly
///
/// ```text
/// Inst <pkg> [<installed>] (<candidate> <release> [<arch>])
/// Inst <pkg> (<candidate> <release> [<arch>])
/// Remv <pkg> [<installed>]
/// Purg <pkg> [<installed>]
/// ```
///
/// with single spaces, `<pkg>` a Debian package name (so a foreign
/// architecture's `<pkg>:<arch>` is refused), each version a Debian
/// version, `<release>` as [`release_ok`] (possibly empty, as apt writes a
/// version with no source), `<arch>` a plain architecture, and nothing
/// after it but apt's own markers of a state broken between two of its
/// steps, which [`markers_ok`] reads and discards (audit W-M2); any other
/// suffix refuses with the line. A `Conf` line is skipped, as is every
/// other line (prose, indented package lists, notes). Any line that is a
/// bare keyword, a package named twice, or output that is not UTF-8
/// refuses the whole.
/// The result is sorted by package: the canonical shape.
pub(crate) fn parse_simulation(out: &[u8]) -> Result<Vec<Effect>, Refusal> {
    let bad = Refusal::AptOutputUnparsed;
    let text = std::str::from_utf8(out).map_err(|_| bad)?;
    let mut effects: BTreeMap<String, Effect> = BTreeMap::new();
    for line in text.split('\n') {
        let (keyword, rest) = line.split_once(' ').unwrap_or((line, ""));
        match keyword {
            "Inst" | "Remv" | "Purg" => {
                let e = action(keyword, rest).ok_or(bad)?;
                if effects.insert(e.package.clone(), e).is_some() {
                    return Err(bad);
                }
            }
            "Conf" if !rest.is_empty() => {}
            "Conf" => return Err(bad),
            _ => {}
        }
    }
    if effects.len() > ud_root_proto::message::MAX_EFFECTS {
        return Err(bad);
    }
    Ok(effects.into_values().collect())
}

/// The packages of the `Purg` lines of `apt-get -s` output that
/// [`parse_simulation`] accepted (review P168-C1): its effect set does not
/// tell a purge from a removal, the restore must.
pub(crate) fn purges(out: &[u8]) -> Vec<String> {
    std::str::from_utf8(out)
        .unwrap_or_default()
        .split('\n')
        .filter_map(|l| l.strip_prefix("Purg "))
        .filter_map(|r| r.split(' ').next())
        .map(str::to_owned)
        .collect()
}

// --- downloads ---

/// A version as apt's archive naming writes it (`QuoteString(…, "_:")`):
/// `:` as `%3a`; nothing else a Debian version may hold is escaped.
pub(crate) fn quoted(version: &str) -> String {
    version.replace(':', "%3a")
}

/// The archive cache's entries, by name, not followed.
fn archive_entries() -> Result<Vec<String>, Fail> {
    let rd = match std::fs::read_dir(ARCHIVES) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(Fail::at(Refusal::Io, ARCHIVES)),
    };
    let mut names = Vec::new();
    for e in rd {
        let e = e.map_err(|_| Fail::at(Refusal::Io, ARCHIVES))?;
        if names.len() >= MAX_ARCHIVE_ENTRIES {
            return Err(Fail::at(Refusal::UnitCheckLimit, ARCHIVES));
        }
        // A name that is not UTF-8 is no package's archive.
        if let Ok(n) = e.file_name().into_string() {
            names.push(n);
        }
    }
    Ok(names)
}

/// The downloaded candidate of every effect that has one (**designer's
/// call**): the one entry of the archive cache named
/// `<pkg>_<candidate, : as %3a>_<arch>.deb` for any plain architecture
/// (`all` included). None is `download_missing`; more than one is
/// `download_ambiguous`. The entry is passed whatever it is: the unit
/// check refuses anything but a root-owned regular file that no group or
/// other can write, under root-owned directories (a link out of the cache
/// included), and a file whose `dpkg-deb --show` is not the effect's
/// package and candidate.
pub(crate) fn locate(effects: &[Effect]) -> Result<Vec<Downloaded>, Fail> {
    if effects.iter().all(|e| e.candidate.is_none()) {
        return Ok(Vec::new());
    }
    let names = archive_entries()?;
    let mut out = Vec::new();
    for e in effects {
        let Some(version) = &e.candidate else {
            continue;
        };
        let prefix = format!("{}_{}_", e.package, quoted(version));
        let found: Vec<&String> = names
            .iter()
            .filter(|n| {
                n.strip_prefix(&prefix)
                    .and_then(|r| r.strip_suffix(".deb"))
                    .is_some_and(arch_ok)
            })
            .collect();
        match found[..] {
            [name] => out.push(Downloaded {
                package: e.package.clone(),
                version: version.clone(),
                path: format!("{ARCHIVES}/{name}"),
            }),
            [] => return Err(Fail::at(Refusal::DownloadMissing, ARCHIVES)),
            _ => return Err(Fail::at(Refusal::DownloadAmbiguous, ARCHIVES)),
        }
    }
    Ok(out)
}

// --- running apt-get ---

/// Where `apt-get`'s standard output goes.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Out {
    /// Kept, at most this many bytes, then written to the step's own
    /// output (the unit's output file) for the log.
    Capture(usize),
    /// The step's own output, the unit's output file.
    Inherit,
    /// Kept, at most this many bytes, and not written to the log (PLAN Task
    /// 33 Batch 1: the origin check's reads of apt's indexes and settings).
    Quiet(usize),
}

/// A finished `apt-get`.
pub(crate) struct Ran {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub solver: Option<Solver>,
    /// apt reported a held lock: the lock file when it is one of
    /// [`LOCKS`].
    pub locked: Option<Option<String>>,
}

impl Ran {
    /// The refusal for a failed run: `apt_locked` if apt said a lock was
    /// held, else `apt_failed`.
    pub(crate) fn failure(&self) -> Fail {
        match &self.locked {
            Some(Some(path)) => Fail::at(Refusal::AptLocked, path),
            Some(None) => Fail::new(Refusal::AptLocked),
            None => Fail::new(Refusal::AptFailed),
        }
    }
}

/// The lock file of an apt error line, if it says a lock is held (**designer's
/// call**: apt has written `E: Could not get lock <path>` followed by `.`
/// or ` - ` since 1.x, in the C locale this wrapper sets). `Some(None)`
/// for a lock file other than apt's own.
///
/// dpkg run directly (`apt-repair`'s `dpkg --configure -a`) says it
/// differently (**designer's call**, checked against dpkg 1.22's own
/// format, `%s was locked by %s process with pid %d`): `dpkg: error: dpkg
/// frontend lock was locked by …` or `dpkg: error: dpkg database lock was
/// locked by …`.
pub(crate) fn lock_of(line: &str) -> Option<Option<String>> {
    if let Some(rest) = line.strip_prefix("dpkg: error: ") {
        if rest.starts_with("dpkg frontend lock was locked by ") {
            return Some(Some("/var/lib/dpkg/lock-frontend".to_owned()));
        }
        if rest.starts_with("dpkg database lock was locked by ") {
            return Some(Some("/var/lib/dpkg/lock".to_owned()));
        }
        return None;
    }
    let rest = line.strip_prefix("E: Could not get lock ")?;
    let end = [". ", " - "]
        .iter()
        .filter_map(|s| rest.find(s))
        .min()
        .unwrap_or(rest.len());
    let path = rest[..end].trim_end_matches('.');
    Some(LOCKS.contains(&path).then(|| path.to_owned()))
}

/// Copies `apt-get`'s standard error to the step's own (the unit's output
/// file) as it arrives, and watches its lines for a held lock.
/// What apt's solver reported, in the C locale this wrapper sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Solver {
    Unsatisfiable,
    RemovalNeeded,
}

pub(crate) fn solver_of(line: &str) -> Option<Solver> {
    if line.starts_with("E: Unable to correct problems, you have held broken packages") {
        Some(Solver::Unsatisfiable)
    } else if line.starts_with("E: Packages need to be removed but remove is disabled") {
        Some(Solver::RemovalNeeded)
    } else {
        None
    }
}

type Errors = (Option<Option<String>>, Option<Solver>);

fn forward_errors(mut err: impl Read) -> Errors {
    let mut found = None;
    let mut solver = None;
    let mut line: Vec<u8> = Vec::new();
    let mut buf = [0u8; 8192];
    let mut stderr = std::io::stderr();
    loop {
        let n = match err.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        let _ = stderr.write_all(&buf[..n]);
        for &b in &buf[..n] {
            if b == b'\n' {
                let text = String::from_utf8_lossy(&line);
                if found.is_none() {
                    found = lock_of(&text);
                }
                if solver.is_none() {
                    solver = solver_of(&text);
                }
                line.clear();
            } else if line.len() < 4096 {
                line.push(b);
            }
        }
    }
    if !line.is_empty() {
        let text = String::from_utf8_lossy(&line);
        if found.is_none() {
            found = lock_of(&text);
        }
        if solver.is_none() {
            solver = solver_of(&text);
        }
    }
    (found, solver)
}

/// Why `apt-get` gave no result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunFail {
    Start,
    Timeout,
    TooLarge,
}

/// How long the step waits, once `apt-get` has exited, for its pipes to
/// close: a process it left behind may hold them (**designer's call**).
const PIPE_GRACE: Duration = Duration::from_secs(5);

/// Runs `apt-get args…` with the fixed environment ([`crate::systemd::command`]
/// and [`APT_ENV`]), standard input from `/dev/null`, standard error
/// forwarded and watched for a held lock, and killed at `limit` if it has
/// one.
pub(crate) fn run(args: &[String], out: Out, limit: Option<Duration>) -> Result<Ran, RunFail> {
    run_program(APT_GET, args, out, limit, None, &[])
}

/// [`run`] for `program` (`apt-get` or `dpkg`), in `cwd` if given (else
/// `/`), with `env` beside [`APT_ENV`] (dpkg's `DPKG_FRONTEND_LOCKED`,
/// review P164-C2).
pub(crate) fn run_program(
    program: &str,
    args: &[String],
    out: Out,
    limit: Option<Duration>,
    cwd: Option<&str>,
    env: &[(&str, &str)],
) -> Result<Ran, RunFail> {
    run_program_with(program, args, out, limit, cwd, env, &|_| Ok(()))
}

/// Review P329-4: the package step's `apt-get`, its pid recorded for
/// request `id` as soon as it starts, before it can run a hook (which
/// checks the frontend lock's holder against it). A pid that cannot be
/// recorded stops apt at once.
pub(crate) fn run_install(id: &str, args: &[String]) -> Result<Ran, RunFail> {
    run_program_with(APT_GET, args, Out::Inherit, None, None, &[], &|pid| {
        crate::state::write_apt_pid(id, pid).map_err(|_| ())
    })
}

fn run_program_with(
    program: &str,
    args: &[String],
    out: Out,
    limit: Option<Duration>,
    cwd: Option<&str>,
    env: &[(&str, &str)],
    started: &dyn Fn(u32) -> Result<(), ()>,
) -> Result<Ran, RunFail> {
    let mut c = crate::systemd::command(program);
    c.args(args)
        .envs(APT_ENV)
        .envs(env.iter().copied())
        .stderr(Stdio::piped());
    if let Some(d) = cwd {
        c.current_dir(d);
    }
    c.stdout(match out {
        Out::Capture(_) | Out::Quiet(_) => Stdio::piped(),
        Out::Inherit => Stdio::inherit(),
    });
    let mut child = c.spawn().map_err(|_| RunFail::Start)?;
    if started(child.id()).is_err() {
        let _ = child.kill();
        let _ = child.wait();
        return Err(RunFail::Start);
    }
    let (etx, erx) = mpsc::channel();
    if let Some(err) = child.stderr.take() {
        std::thread::spawn(move || {
            let _ = etx.send(forward_errors(err));
        });
    }
    let (otx, orx) = mpsc::channel();
    if let (Out::Capture(cap) | Out::Quiet(cap), Some(o)) = (out, child.stdout.take()) {
        std::thread::spawn(move || {
            let mut v = Vec::new();
            let r = o.take(cap as u64 + 1).read_to_end(&mut v).map(|_| v);
            let _ = otx.send(r);
        });
    }
    let deadline = limit.map(|l| Instant::now() + l);
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if deadline.is_none_or(|d| Instant::now() < d) => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(RunFail::Timeout);
            }
        }
    };
    let (locked, solver) = erx.recv_timeout(PIPE_GRACE).unwrap_or((None, None));
    let stdout = match out {
        Out::Capture(cap) | Out::Quiet(cap) => {
            let v = orx
                .recv_timeout(PIPE_GRACE)
                .map_err(|_| RunFail::Start)?
                .map_err(|_| RunFail::Start)?;
            if v.len() > cap {
                return Err(RunFail::TooLarge);
            }
            if matches!(out, Out::Capture(_)) {
                let _ = std::io::stdout().write_all(&v);
            }
            v
        }
        Out::Inherit => Vec::new(),
    };
    Ok(Ran {
        status,
        stdout,
        solver,
        locked,
    })
}

const POLICY_BATCH: usize = 256;
const POLICY_CAP: usize = 16 << 20;
const POLICY_TIME: Duration = Duration::from_secs(120);

/// `apt-cache policy` prints each package as a `<pkg>:` header line (an
/// architecture qualifier after the name) followed by indented
/// `Installed:` and `Candidate:` fields.
pub(crate) fn parse_policy(text: &str) -> BTreeMap<String, (String, String)> {
    let mut out = BTreeMap::new();
    let mut current: Option<(String, Option<String>, Option<String>)> = None;
    let mut flush = |c: &mut Option<(String, Option<String>, Option<String>)>| {
        if let Some((name, Some(i), Some(cand))) = c.take() {
            out.insert(name, (i, cand));
        }
    };
    for line in text.lines() {
        if !line.starts_with(' ') && line.ends_with(':') {
            flush(&mut current);
            let name = line.trim_end_matches(':');
            let name = name.split(':').next().unwrap_or(name);
            current = Some((name.to_owned(), None, None));
        } else if let Some((_, i, c)) = current.as_mut() {
            let t = line.trim();
            if let Some(v) = t.strip_prefix("Installed: ") {
                *i = Some(v.to_owned());
            } else if let Some(v) = t.strip_prefix("Candidate: ") {
                *c = Some(v.to_owned());
            }
        }
    }
    flush(&mut current);
    out
}

pub(crate) fn policy(names: &[String]) -> Result<BTreeMap<String, (String, String)>, Fail> {
    use crate::units::run::capture;
    let mut out = BTreeMap::new();
    for chunk in names.chunks(POLICY_BATCH) {
        let mut args = vec!["policy".to_owned(), "--".to_owned()];
        args.extend(chunk.iter().cloned());
        let (st, text) = capture(crate::origin::APT_CACHE, &args, POLICY_CAP, POLICY_TIME)
            .map_err(|_| Fail::at(Refusal::AptFailed, crate::origin::APT_CACHE))?;
        if !st.success() {
            return Err(Fail::at(Refusal::AptFailed, crate::origin::APT_CACHE));
        }
        out.extend(parse_policy(&String::from_utf8_lossy(&text)));
    }
    Ok(out)
}

pub(crate) fn native_architecture() -> Result<String, Fail> {
    use crate::units::run::capture;
    let (st, out) = capture(
        DPKG,
        &["--print-architecture".to_owned()],
        4096,
        PENDING_TIME,
    )
    .map_err(|_| Fail::at(Refusal::AptFailed, DPKG))?;
    let arch = String::from_utf8_lossy(&out).trim().to_owned();
    if !st.success()
        || arch.is_empty()
        || !arch.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err(Fail::at(Refusal::AptFailed, DPKG));
    }
    Ok(arch)
}

/// `binary:Package` names an instance of another architecture than
/// `native` (dpkg qualifies every `Multi-Arch: same` instance, the native
/// one too).
pub(crate) fn foreign_instance(binary: &str, native: &str) -> bool {
    binary
        .split_once(':')
        .is_some_and(|(_, arch)| arch != native && arch != "all")
}

pub(crate) fn newer(a: &str, b: &str) -> Result<bool, Fail> {
    use crate::units::run::capture;
    let args = [a, "gt", b].map(str::to_owned);
    let args = [vec!["--compare-versions".to_owned()], args.to_vec()].concat();
    let (st, _) =
        capture(DPKG, &args, 4096, PENDING_TIME).map_err(|_| Fail::at(Refusal::AptFailed, DPKG))?;
    match st.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(Fail::at(Refusal::AptFailed, DPKG)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eff(p: &str, i: Option<&str>, c: Option<&str>) -> Effect {
        Effect {
            package: p.into(),
            installed: i.map(Into::into),
            candidate: c.map(Into::into),
        }
    }

    /// Lines as apt 3.0 writes them, prose and `Conf` lines included; the
    /// set comes back sorted.
    #[test]
    fn simulation_lines_as_apt_writes_them() {
        let out = "Reading package lists...\n\
            Building dependency tree...\n\
            Reading state information...\n\
            Calculating upgrade...\n\
            The following NEW packages will be installed:\n  libdemo1\n\
            The following packages will be upgraded:\n  demo-tool tzdata zz-demo\n\
            3 upgraded, 1 newly installed, 0 to remove and 2 not upgraded.\n\
            Inst tzdata [2026c-0+deb13u1] (2026f-0+deb13u1 Debian:13-updates/stable-updates [all])\n\
            Inst zz-demo [24.21.0-1demo1] (24.22.2-1demo1 . demo:demo [amd64])\n\
            Inst libdemo1 (2.0-1 Debian:13.7/stable, Debian-Security:13/stable-security [amd64])\n\
            Inst demo-tool [1:1.0-1] (1:1.1-1  [amd64])\n\
            Conf tzdata (2026f-0+deb13u1 Debian:13-updates/stable-updates [all])\n\
            Conf libdemo1 (2.0-1 Debian:13.7/stable [amd64])\n\
            Conf demo-tool (1:1.1-1  [amd64])\n";
        assert_eq!(
            parse_simulation(out.as_bytes()),
            Ok(vec![
                eff("demo-tool", Some("1:1.0-1"), Some("1:1.1-1")),
                eff("libdemo1", None, Some("2.0-1")),
                eff("tzdata", Some("2026c-0+deb13u1"), Some("2026f-0+deb13u1")),
                eff("zz-demo", Some("24.21.0-1demo1"), Some("24.22.2-1demo1")),
            ])
        );
        let removal = "Remv demo-old [0.9-1]\nPurg demo-gone [1:2.0]\n";
        assert_eq!(
            parse_simulation(removal.as_bytes()),
            Ok(vec![
                eff("demo-gone", Some("1:2.0"), None),
                eff("demo-old", Some("0.9-1"), None),
            ])
        );
        // Nothing to do: prose only.
        let none = "demo-tool is already the newest version (1.1-1).\n\
            0 upgraded, 0 newly installed, 0 to remove and 2 not upgraded.\n";
        assert_eq!(parse_simulation(none.as_bytes()), Ok(vec![]));
        assert_eq!(parse_simulation(b""), Ok(vec![]));
    }

    #[test]
    fn lines_outside_the_grammar_refuse_the_whole() {
        for bad in [
            "Inst demo-tool [1.0-1] 1.1-1",
            "Inst demo-tool [1.0-1] (1.1-1 Debian:13/stable)",
            "Inst demo-tool [1.0-1]  (1.1-1 Debian:13/stable [amd64])",
            "Inst demo-tool [1.0-1] (1.1-1 Debian:13/stable [AMD64])",
            "Inst demo-tool [1.0-1] (1.1-1 Debian:13/(stable) [amd64])",
            "Inst demo-tool [] (1.1-1 Debian:13/stable [amd64])",
            "Inst demo-tool [1.0-1 (1.1-1 Debian:13/stable [amd64])",
            "Inst demo-tool [-1.0] (1.1-1 Debian:13/stable [amd64])",
            "Inst libdemo1:i386 (2.0-1 Debian:13/stable [i386])",
            "Inst Demo-Tool (2.0-1 Debian:13/stable [amd64])",
            "Inst demo-tool",
            "Inst",
            "Inst  demo-tool (1.1-1 Debian:13/stable [amd64])",
            "Inst demo-tool (1.1-1\tDebian:13/stable [amd64])",
            "Remv demo-tool",
            "Remv demo-tool [1.0-1] extra",
            "Purg demo-tool 1.0-1",
            "Conf",
        ] {
            assert_eq!(
                parse_simulation(bad.as_bytes()),
                Err(Refusal::AptOutputUnparsed),
                "{bad:?}"
            );
        }
        // A package twice, even as two different actions.
        let twice =
            "Inst demo-tool [1.0-1] (1.1-1 Debian:13/stable [amd64])\nRemv demo-tool [1.0-1]\n";
        assert_eq!(
            parse_simulation(twice.as_bytes()),
            Err(Refusal::AptOutputUnparsed)
        );
        assert_eq!(
            parse_simulation(b"Inst demo-tool (1.1-1 \xff [amd64])"),
            Err(Refusal::AptOutputUnparsed)
        );
        // Words that only start like a keyword, and indented lines, are
        // prose.
        let prose = "Installing: demo\nInstall demo\n  Inst demo-tool\nConfiguring\n";
        assert_eq!(parse_simulation(prose.as_bytes()), Ok(vec![]));
    }

    /// apt's markers of a state broken between two of its steps (audit
    /// W-M2), as `pkgSimulate` writes them: read and discarded, the
    /// effects exactly those of the lines without them.
    #[test]
    fn markers_after_a_line_are_read_and_discarded() {
        // Debian 13, observed on the test VM (2026-11-11).
        let real = "Inst openssh-sftp-server [1:10.0p1-7+deb13u4] (1:10.3p1-1~bpo13+1 Debian Backports:stable-backports [amd64]) []\n\
            Inst openssh-server [1:10.0p1-7+deb13u4] (1:10.3p1-1~bpo13+1 Debian Backports:stable-backports [amd64]) []\n\
            Inst openssh-client [1:10.0p1-7+deb13u4] (1:10.3p1-1~bpo13+1 Debian Backports:stable-backports [amd64])\n\
            Conf openssh-client (1:10.3p1-1~bpo13+1 Debian Backports:stable-backports [amd64])\n";
        let ssh = |p: &str| eff(p, Some("1:10.0p1-7+deb13u4"), Some("1:10.3p1-1~bpo13+1"));
        let want = vec![
            ssh("openssh-client"),
            ssh("openssh-server"),
            ssh("openssh-sftp-server"),
        ];
        assert_eq!(parse_simulation(real.as_bytes()), Ok(want.clone()));
        assert_eq!(
            parse_simulation(real.replace(" []", "").as_bytes()),
            Ok(want)
        );
        // Each shape `RealInstall`, `RealRemove` and `ShortBreaks` write.
        let inst = "Inst demo-tool [1.0-1] (1.1-1 Debian:13/stable [amd64])";
        let new = "Inst libdemo1 (2.0-1 Debian:13/stable [all])";
        let remv = "Remv demo-old [0.9-1]";
        for (line, suffix) in [
            (inst, " []"),
            (inst, " [libsystemd0:amd64 ]"),
            (
                inst,
                " [libsystemd0:amd64 libudev1:i386 systemd-sysv:amd64 ]",
            ),
            (inst, " [demo-tool:amd64 on libdemo1:amd64]"),
            (
                inst,
                " [demo-tool:amd64 on libdemo1:any] [demo-x:amd64 on demo-y:amd64]",
            ),
            (inst, " [demo-tool:amd64 on libdemo1:amd64] []"),
            (inst, " [demo-tool:amd64 on libdemo1:amd64] [libdemo1:all ]"),
            (new, " []"),
            (new, " [demo-tool:amd64 ]"),
            (remv, " []"),
            (remv, " [demo-tool:amd64 ]"),
            ("Purg demo-old [0.9-1]", " [demo-tool:amd64 demo-x:arm64 ]"),
        ] {
            assert_eq!(
                parse_simulation(format!("{line}{suffix}").as_bytes()),
                parse_simulation(line.as_bytes()),
                "{suffix:?}"
            );
            assert!(parse_simulation(line.as_bytes()).is_ok_and(|e| e.len() == 1));
        }
        assert_eq!(
            purges(b"Purg demo-old [0.9-1] [demo-tool:amd64 ]\n"),
            ["demo-old"]
        );
    }

    /// Anything but apt's exact markers still refuses the whole.
    #[test]
    fn other_suffixes_refuse_the_whole() {
        let inst = "Inst demo-tool [1.0-1] (1.1-1 Debian:13/stable [amd64])";
        let remv = "Remv demo-old [0.9-1]";
        for (line, suffix) in [
            // Spacing.
            (inst, "[]"),
            (inst, "  []"),
            (inst, " [] "),
            (inst, " [ ]"),
            (inst, " [libx:amd64]"),
            (inst, " [libx:amd64  ]"),
            (inst, " [ libx:amd64 ]"),
            (inst, " [libx:amd64 on  liby:amd64]"),
            // Names: the architecture always written, and valid.
            (inst, " [libx ]"),
            (inst, " [libx on liby]"),
            (inst, " [libx:amd64 on liby]"),
            (inst, " [LibX:amd64 ]"),
            (inst, " [libx:AMD64 ]"),
            (inst, " [libx:amd64:i386 ]"),
            (inst, " [libx: ]"),
            // Order and count: the broken list once, last.
            (inst, " [] []"),
            (inst, " [libx:amd64 ] [liby:amd64 ]"),
            (inst, " [] [libx:amd64 on liby:amd64]"),
            // Unclosed, nested, or anything else.
            (inst, " ["),
            (inst, " [libx:amd64 "),
            (inst, " [[libx:amd64 ]]"),
            (inst, " extra"),
            (inst, " (1.2-1 Debian:13/stable [amd64])"),
            (inst, "\t[]"),
            // `on` entries are an install's only.
            (remv, " [libx:amd64 on liby:amd64]"),
            (remv, " [libx:amd64]"),
            (remv, " extra []"),
        ] {
            assert_eq!(
                parse_simulation(format!("{line}{suffix}").as_bytes()),
                Err(Refusal::AptOutputUnparsed),
                "{line:?}{suffix:?}"
            );
        }
        // A marker never stands in for, or mends, the line's own groups.
        for bad in [
            "Inst demo-tool [1.0-1] (1.1-1 Debian:13/stable []) []",
            "Inst demo-tool [1.0-1] (1.1-1 Debian:13/stable) []",
            "Inst demo-tool [1.0-1] (1.1-1 Debian:13/stable [AMD64]) []",
            "Inst demo-tool [1.0-1] (1.1-1 Debian:13/(stable) [amd64]) []",
            "Inst demo-tool [] (1.1-1 Debian:13/stable [amd64]) []",
            "Inst libdemo1:i386 (2.0-1 Debian:13/stable [i386]) []",
            "Inst demo-tool [1.0-1] [] (1.1-1 Debian:13/stable [amd64])",
            "Inst demo-tool [1.0-1] []",
            "Remv demo-old [] []",
            "Remv demo-old []",
        ] {
            assert_eq!(
                parse_simulation(bad.as_bytes()),
                Err(Refusal::AptOutputUnparsed),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn lock_lines() {
        assert_eq!(
            lock_of(
                "E: Could not get lock /var/lib/dpkg/lock-frontend. It is held by process 4242 (unattended-upgr)"
            ),
            Some(Some("/var/lib/dpkg/lock-frontend".into()))
        );
        assert_eq!(
            lock_of(
                "E: Could not get lock /var/cache/apt/archives/lock - open (11: Resource temporarily unavailable)"
            ),
            Some(Some("/var/cache/apt/archives/lock".into()))
        );
        assert_eq!(
            lock_of("E: Could not get lock /var/lib/apt/lists/lock."),
            Some(Some("/var/lib/apt/lists/lock".into()))
        );
        assert_eq!(lock_of("E: Could not get lock /srv/other"), Some(None));
        for not in [
            "W: Could not get lock /var/lib/dpkg/lock",
            "E: Unable to locate package demo",
            " E: Could not get lock /var/lib/dpkg/lock",
        ] {
            assert_eq!(lock_of(not), None, "{not:?}");
        }
    }

    #[test]
    fn archive_names_and_architectures() {
        assert_eq!(quoted("1:2.0-1"), "1%3a2.0-1");
        assert_eq!(quoted("2.0~rc1+dfsg-1"), "2.0~rc1+dfsg-1");
        for ok in ["amd64", "all", "arm64", "x32", "kfreebsd-amd64"] {
            assert!(arch_ok(ok), "{ok}");
        }
        for bad in ["", "AMD64", "-x", "a_b", "a.b", "a/b"] {
            assert!(!arch_ok(bad), "{bad:?}");
        }
    }

    #[test]
    fn pins_name_every_installing_effect_at_its_version() {
        assert_eq!(
            pins(&[
                eff("demo-old", Some("0.5"), None),
                eff("demo-tool", Some("1:1.0-1"), Some("1:1.1-1")),
                eff("libdemo1", None, Some("2.0-1")),
            ]),
            ["demo-tool=1:1.1-1", "libdemo1=2.0-1"]
        );
    }

    #[test]
    fn modes_name_their_resolution() {
        let p = vec!["demo-new".to_owned()];
        assert_eq!(
            simulate_args(Mode::Install, &p)[5..],
            ["-s", "install", "--no-remove", "demo-new"]
        );
        assert_eq!(
            download_args(Mode::Repair, &p)[5..],
            [
                "-y",
                "--download-only",
                "-f",
                "install",
                "--no-remove",
                "demo-new"
            ]
        );
        let i = install_args("0123456789abcdef0123456789abcdef", Mode::Repair, &[]);
        assert_eq!(
            i[i.len() - 5..],
            ["-y", "--no-download", "-f", "install", "--no-remove"]
        );
        assert_eq!(
            fetch_args("demo-tool=1:1.0-1")[5..],
            ["download", "demo-tool=1:1.0-1"]
        );
        // PLAN Task 27 Part D1: the restore names files and removals, with
        // no `--no-remove`.
        let kept = "/var/lib/update-desk/backup/k/run-1/a.deb".to_owned();
        let r = restore_request(std::slice::from_ref(&kept), &["demo-new".to_owned()]);
        assert_eq!(r, [kept.as_str(), "demo-new-"]);
        assert_eq!(
            simulate_args(Mode::Restore, &r)[5..],
            [
                "-s",
                "-o",
                "APT::Get::Purge=false",
                "-o",
                "APT::Get::AutomaticRemove=false",
                "install",
                "--allow-downgrades",
                "--no-install-recommends",
                kept.as_str(),
                "demo-new-"
            ]
        );
        let i = install_args("0123456789abcdef0123456789abcdef", Mode::Restore, &r);
        assert_eq!(
            i[i.len() - 11..],
            [
                "-y",
                "--no-download",
                "-o",
                "APT::Get::Purge=false",
                "-o",
                "APT::Get::AutomaticRemove=false",
                "install",
                "--allow-downgrades",
                "--no-install-recommends",
                kept.as_str(),
                "demo-new-"
            ]
        );
        assert!(!i.iter().any(|a| a == "--no-remove"));
        // Review P168-C1: a purge is told apart from a removal.
        let sim = b"Remv demo-new [1.0]\nPurg demo-gone [2.0]\nInst demo-svc [1.1] (1.0 x [all])\n";
        assert!(parse_simulation(sim).is_ok());
        assert_eq!(purges(sim), ["demo-gone"]);
        assert!(purges(b"Remv demo-new [1.0]\n").is_empty());
    }

    fn st(p: &str, v: &str, a: &str) -> PackageStatus {
        let b = a.as_bytes();
        PackageStatus {
            package: p.into(),
            version: v.into(),
            abbrev: [b[0], b[1], b[2]],
            pending: Vec::new(),
            awaited: Vec::new(),
            provides: Vec::new(),
            binary: p.into(),
            architecture: "all".into(),
        }
    }

    /// Review P163-C2: the status record with its trigger fields; review
    /// P164-C1: and `Provides`.
    #[test]
    fn trigger_lists_hold_a_space_before_every_item() {
        let got = parse_statuses(
            "demo-a\t1.0\tii \t\t\t\tdemo-a\tall\n\
             demo-b\t2:1.0\tiW \t demo-trigger /usr/lib/demo\t demo-c demo-d:amd64\tdemo-mail, demo-x (= 1.0)\tdemo-b:amd64\tamd64\n\
             libgone1\t\tun \t\t\t\tlibgone1\t\n",
        )
        .unwrap();
        assert_eq!(got[1].architecture, "amd64");
        assert_eq!(got[2].architecture, "");
        assert_eq!(got[1].binary, "demo-b:amd64");
        assert_eq!(got[0], st("demo-a", "1.0", "ii "));
        assert_eq!(got[1].pending, ["demo-trigger", "/usr/lib/demo"]);
        assert_eq!(got[1].awaited, ["demo-c", "demo-d:amd64"]);
        assert_eq!(got[1].provides, ["demo-mail", "demo-x"]);
        assert_eq!(got[2].version, "");
        for bad in [
            "demo-a\t1.0\tii \n",
            "demo-a\t1.0\tii \t\t\n",
            "demo-a\t1.0\tii \t\t\t\n",
            "demo-a\t1.0\tii \t\t\t\tdemo-a\tall\t\n",
            "demo-a\t1.0\tit \tx\t\t\tdemo-a\tall\n",
            "demo-a\t1.0\tit \tx y\t\t\tdemo-a\tall\n",
            "demo-a\t1.0\tit \t  x\t\t\tdemo-a\tall\n",
            "demo-a\t1.0\tit \t x  y\t\t\tdemo-a\tall\n",
            "demo-a\t1.0\tit \t \t\t\tdemo-a\tall\n",
            "demo-a\t1.0\tit \t x \t\t\tdemo-a\tall\n",
            "demo-a\t1.0\tit \t x\u{7f}\t\t\tdemo-a\tall\n",
            "demo-a\t1.0\tiW \t\tdemo-c\t\tdemo-a\tall\n",
            "demo-a\t1.0\tiW \t\t Demo\t\tdemo-a\tall\n",
            "demo-a\t1.0\tiW \t\t demo-c:\t\tdemo-a\tall\n",
            "demo-a\t1.0\tii \t\t\t\tdemo-a\n",
            "demo-a\t1.0\tii \t\t\t\tdemo-a\tAMD64\n",
            "demo-a\t1.0\tii \t\t\t\tdemo-a\tall amd64\n",
            // `Provides` outside dpkg's grammar.
            "demo-a\t1.0\tii \t\t\tdemo-x | demo-y\tdemo-a\tall\n",
            "demo-a\t1.0\tii \t\t\tdemo-x,demo-y\tdemo-a\tall\n",
            // `binary:Package` of another package, or malformed.
            "demo-a\t1.0\tii \t\t\t\tdemo-b\tall\n",
            "demo-a\t1.0\tii \t\t\t\tdemo-a:\tall\n",
            "demo-a\t1.0\tii \t\t\t\t\tall\n",
        ] {
            assert_eq!(parse_statuses(bad), None, "{bad:?}");
        }
        assert_eq!(package_of("demo-c:arm64"), Some("demo-c"));
        assert_eq!(package_of("demo-c:"), None);
    }

    #[test]
    fn dpkg_query_1_22_statuses_trigger_lists_and_provides() {
        use crate::real_dpkg as real;
        if !real::have(&real::DPKG_FAMILY) {
            return;
        }
        let t = real::Tree::new();
        let native = t.dpkg(&["--print-architecture"]).trim().to_owned();
        let foreign = if native == "i386" { "amd64" } else { "i386" };
        std::fs::write(t.admin().join("arch"), format!("{native}\n{foreign}\n")).unwrap();
        let pkg = |name: &str, status: &str, arch: &str, more: &str| {
            format!(
                "Package: {name}\nStatus: {status}\nMaintainer: Demo <demo@example.invalid>\nArchitecture: {arch}\n{more}Description: demo\n\n"
            )
        };
        let v = "Version: 1.0\n";
        let db = [
            pkg(
                "demo-ii",
                "install ok installed",
                "all",
                "Version: 2:1.0~rc1-1\nProvides: demo-mail, demo-x (= 1.0), demo-y\nReplaces: demo-un\n",
            ),
            pkg("demo-hi", "hold ok installed", "all", v),
            pkg("demo-iu", "install ok unpacked", "all", v),
            pkg(
                "demo-iuw",
                "install ok unpacked",
                "all",
                &format!("{v}Triggers-Awaited: demo-it1\n"),
            ),
            pkg(
                "demo-if",
                "install ok half-configured",
                "all",
                &format!("{v}Config-Version: 1.0\n"),
            ),
            pkg("demo-ih", "install ok half-installed", "all", v),
            pkg("demo-iir", "install reinstreq installed", "all", v),
            pkg(
                "demo-it1",
                "install ok triggers-pending",
                "all",
                &format!("{v}Triggers-Pending: /usr/share/man\n"),
            ),
            pkg(
                "demo-it2",
                "install ok triggers-pending",
                "all",
                &format!("{v}Triggers-Pending: /usr/share/man ldconfig\n"),
            ),
            pkg(
                "demo-iw1",
                "install ok triggers-awaited",
                "all",
                &format!("{v}Triggers-Awaited: demo-it1\n"),
            ),
            pkg(
                "demo-iw2",
                "install ok triggers-awaited",
                "all",
                &format!("{v}Triggers-Awaited: demo-it1 demo-it2\n"),
            ),
            pkg(
                "demo-iwt",
                "install ok triggers-awaited",
                "all",
                &format!(
                    "{v}Triggers-Pending: demo-trigger /usr/lib/demo\nTriggers-Awaited: demo-it1 demo-same:{native}\n"
                ),
            ),
            pkg("demo-rc", "deinstall ok config-files", "all", v),
            pkg(
                "demo-same",
                "install ok installed",
                &native,
                &format!("Multi-Arch: same\n{v}"),
            ),
            pkg(
                "demo-same",
                "install ok triggers-awaited",
                foreign,
                &format!("Multi-Arch: same\n{v}Triggers-Awaited: demo-it2\n"),
            ),
        ];
        std::fs::write(t.admin().join("status"), db.concat()).unwrap();
        let got = t.statuses();
        let row = |p: &str, a: &str, pending: &[&str], awaited: &[&str]| {
            let sorted = |v: &[&str]| {
                let mut v: Vec<String> = v.iter().map(|s| (*s).to_owned()).collect();
                v.sort();
                v
            };
            PackageStatus {
                pending: sorted(pending),
                awaited: sorted(awaited),
                ..st(p, "1.0", a)
            }
        };
        let same = format!("demo-same:{native}");
        let mut want = vec![
            PackageStatus {
                provides: vec!["demo-mail".into(), "demo-x".into(), "demo-y".into()],
                ..st("demo-ii", "2:1.0~rc1-1", "ii ")
            },
            row("demo-hi", "hi ", &[], &[]),
            row("demo-iu", "iU ", &[], &[]),
            row("demo-iuw", "iU ", &[], &["demo-it1"]),
            row("demo-if", "iF ", &[], &[]),
            row("demo-ih", "iH ", &[], &[]),
            row("demo-iir", "iiR", &[], &[]),
            row("demo-it1", "it ", &["/usr/share/man"], &[]),
            row("demo-it2", "it ", &["/usr/share/man", "ldconfig"], &[]),
            row("demo-iw1", "iW ", &[], &["demo-it1"]),
            row("demo-iw2", "iW ", &[], &["demo-it1", "demo-it2"]),
            row(
                "demo-iwt",
                "iW ",
                &["demo-trigger", "/usr/lib/demo"],
                &["demo-it1", &same],
            ),
            row("demo-rc", "rc ", &[], &[]),
            PackageStatus {
                binary: same.clone(),
                architecture: native.clone(),
                ..row("demo-same", "ii ", &[], &[])
            },
            PackageStatus {
                binary: format!("demo-same:{foreign}"),
                architecture: foreign.to_owned(),
                ..row("demo-same", "iW ", &[], &["demo-it2"])
            },
        ];
        let mut sorted = got.clone();
        for s in &mut sorted {
            s.pending.sort();
            s.awaited.sort();
        }
        sorted.sort();
        want.sort();
        assert_eq!(sorted, want);

        let (code, named) = t.query(&["--show", crate::units::dpkg::STATUS_FORMAT, "demo-un"]);
        assert_eq!((code, named.as_str()), (Some(0), "demo-un\t\tun \t\n"));
        let (code, unnamed) = t.query(&STATUSES_QUERY);
        assert_eq!(code, Some(0));
        assert!(!unnamed.contains("demo-un"), "{unnamed}");

        let settled: Vec<PackageStatus> = got
            .iter()
            .filter(|s| !matches!(&s.package[..], "demo-ih" | "demo-iir"))
            .cloned()
            .collect();
        let pending: Vec<String> = pending_set(&settled)
            .unwrap()
            .into_iter()
            .map(|p| p.package)
            .collect();
        assert_eq!(
            pending,
            [
                "demo-if",
                "demo-it1",
                "demo-it2",
                "demo-iu",
                "demo-iuw",
                "demo-iw1",
                "demo-iw2",
                "demo-iwt",
                "demo-same"
            ]
        );
        for s in &got {
            assert!(
                ud_root_proto::message::triggers_consistent(&s.abbrev, &s.pending, &s.awaited),
                "{s:?}"
            );
        }
    }

    #[test]
    fn pending_sets() {
        let pv = |p: &str, v: &str| ud_root_proto::PackageVersion {
            package: p.into(),
            version: v.into(),
        };
        assert_eq!(
            pending_set(&[
                st("zz-trig", "3", "it "),
                st("demo-tool", "1.0-1", "ii "),
                st("libold1", "0.9", "rc "),
                st("libgone1", "", "un "),
                st("libpend1", "1:2.0", "iU "),
                st("libhalf2", "2.0", "iF "),
                st("libwait1", "1", "iW "),
                // The same package and version for two architectures.
                st("libpend1", "1:2.0", "iU "),
            ]),
            Ok(vec![
                pv("libhalf2", "2.0"),
                pv("libpend1", "1:2.0"),
                pv("libwait1", "1"),
                pv("zz-trig", "3"),
            ])
        );
        for bad in [
            st("libhalf1", "1.0", "iH "),
            st("libbad1", "1.0", "iiR"),
            st("libbad1", "1.0", "iUR"),
            st("libnov1", "", "iU "),
        ] {
            let p = bad.package.clone();
            let got = pending_set(&[st("demo-tool", "1", "ii "), bad]);
            assert_eq!(
                got.map_err(|(f, p)| (f.code, p)),
                Err((Refusal::RepairUnsupported, Some(p)))
            );
        }
        // Two architectures at different versions.
        assert!(pending_set(&[st("libpend1", "1", "iU "), st("libpend1", "2", "iU ")]).is_err());
    }

    #[test]
    fn dpkg_lock_lines() {
        for (line, path) in [
            (
                "dpkg: error: dpkg frontend lock was locked by another process with pid 4242",
                "/var/lib/dpkg/lock-frontend",
            ),
            (
                "dpkg: error: dpkg frontend lock was locked by another process",
                "/var/lib/dpkg/lock-frontend",
            ),
            (
                "dpkg: error: dpkg database lock was locked by another process with pid 7",
                "/var/lib/dpkg/lock",
            ),
        ] {
            assert_eq!(lock_of(line), Some(Some(path.to_owned())), "{line}");
        }
        for not in [
            "dpkg: error: parsing file '/var/lib/dpkg/status'",
            "dpkg: error: unable to lock dpkg frontend lock",
            "dpkg: warning: dpkg frontend lock was locked by another process",
        ] {
            assert_eq!(lock_of(not), None, "{not}");
        }
    }

    #[test]
    fn fixed_argv() {
        let p = vec!["demo-tool".to_owned()];
        let id = "0123456789abcdef0123456789abcdef";
        assert_eq!(
            install_args(id, Mode::Upgrade, &p),
            [
                "-q=2",
                "-o",
                "Dir::Cache::Archives=/var/cache/apt/archives/",
                "-o",
                "DPkg::Lock::Timeout=0",
                "-o",
                "DPkg::Pre-Install-Pkgs::=/usr/local/libexec/update-desk/ud-root apt-verify 0123456789abcdef0123456789abcdef",
                "-o",
                "DPkg::Tools::options::/usr/local/libexec/update-desk/ud-root::Version=3",
                "-o",
                "DPkg::Tools::options::/usr/local/libexec/update-desk/ud-root apt-verify 0123456789abcdef0123456789abcdef::Version=3",
                "-o",
                "DPkg::Post-Invoke::=/usr/local/libexec/update-desk/ud-root apt-snapshot 0123456789abcdef0123456789abcdef",
                "-o",
                "Debug::NoLocking=false",
                "-o",
                "DPkg::NoTriggers=true",
                "-o",
                "DPkg::ConfigurePending=false",
                "-o",
                "DPkg::TriggersPending=false",
                "-o",
                "Dpkg::Options::=--force-confdef",
                "-o",
                "Dpkg::Options::=--force-confold",
                "-y",
                "--no-download",
                "install",
                "--only-upgrade",
                "--no-remove",
                "demo-tool"
            ]
        );
        assert_eq!(
            simulate_args(Mode::Upgrade, &p)[5..],
            [
                "-s",
                "install",
                "--only-upgrade",
                "--no-remove",
                "demo-tool"
            ]
        );
        assert_eq!(
            update_args()[5..],
            ["-o", "APT::Update::Error-Mode=any", "update"]
        );
    }

    #[test]
    fn only_the_solvers_own_lines_are_solver_results() {
        assert_eq!(
            solver_of("E: Unable to correct problems, you have held broken packages."),
            Some(Solver::Unsatisfiable)
        );
        assert_eq!(
            solver_of("E: Packages need to be removed but remove is disabled."),
            Some(Solver::RemovalNeeded)
        );
        assert_eq!(
            solver_of("E: The package lists or status file could not be parsed or opened."),
            None
        );
        assert_eq!(
            solver_of("E: Could not get lock /var/lib/dpkg/lock-frontend."),
            None
        );
    }

    #[test]
    fn only_another_architectures_instance_is_foreign() {
        assert!(!foreign_instance("libc6:amd64", "amd64"));
        assert!(!foreign_instance("base-files", "amd64"));
        assert!(!foreign_instance("tzdata:all", "amd64"));
        assert!(foreign_instance("libc6:i386", "amd64"));
    }

    #[test]
    fn policy_reads_installed_and_candidate() {
        let text = "udpi-sys-base:\n  Installed: 1.0\n  Candidate: 1.1\n  Version table:\n     1.1 500\n        500 file:/srv/repo s6/main amd64 Packages\n *** 1.0 100\n        100 /var/lib/dpkg/status\nlibdemo1:amd64:\n  Installed: 2.0-1\n  Candidate: 2.0-1\nudpi-gone:\n  Installed: (none)\n";
        let p = parse_policy(text);
        assert_eq!(
            p.get("udpi-sys-base"),
            Some(&("1.0".to_owned(), "1.1".to_owned()))
        );
        assert_eq!(
            p.get("libdemo1"),
            Some(&("2.0-1".to_owned(), "2.0-1".to_owned()))
        );
        assert!(!p.contains_key("udpi-gone"));
        assert_eq!(p.len(), 2);
    }
}
