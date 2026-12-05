//! `apt-verify <id>`: binding the checked archives to the transaction apt
//! is about to hand dpkg (review P158-C1/C2; DESIGN 14.4 *As built (Part
//! C2a)*).
//!
//! `apt-upgrade`'s package step appends this wrapper's fixed `apt-verify
//! <id>` to `DPkg::Pre-Install-Pkgs`. apt runs it with its lock held, after
//! resolving and before running dpkg, and aborts if it exits non-zero
//! (apt.conf(5)). With protocol version 3 it reads, on standard input:
//!
//! ```text
//! VERSION 3
//! <key>=<value>            the configuration, %-encoded, to a blank line
//!
//! <pkg> <oldver> <oldarch> <oldma> <dir> <newver> <newarch> <newma> <action>
//! ```
//!
//! one action line per package step, `<action>` a `.deb` path (unpack),
//! `**CONFIGURE**` or `**REMOVE**`. It accepts only the checked
//! transaction ([`judge`]; for the restore, the kept files by their paths
//! in the run's backup, the downgrades and exactly the removals of the
//! packages the run newly installed), and only if dpkg still has no unfinished work
//! of its own ([`crate::apt::pending_work`], read under apt's lock, review
//! P159) and every package with an await trigger interest on disk is one
//! the step judged ([`crate::interest::all_judged`] against the checked
//! set's `awaiting`, review P163-C1), and only if unpacking the checked
//! files would make no installed package outside the set disappear, be
//! deconfigured or be removed ([`crate::unpack::check`], review P164-C1,
//! read again under apt's lock), and writes its verdict to
//! `<id>.verify`, and on a refusal also the outcome, so `status` shows it
//! at once.
//!
//! **The gate**, like `record-result` and `apt-step`: the sudo rule cannot
//! reach it; it runs only inside the request's own unit, and only while
//! that request is an `apt-upgrade`, `apt-install`, `apt-repair` or the
//! apt `restore` (PLAN Task 27 Part D1) in its installing stage (the step
//! claimed, the provisional *changed* outcome and the checked set written,
//! no cancel requested). Refused there, it writes nothing, and apt aborts.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io::{Read, Write};

use serde::{Deserialize, Serialize};
use ud_root_proto::grammar::{deb_package_ok, deb_version_ok, detail_path_ok, request_id_ok};
use ud_root_proto::{Effect, Outcome, PackageVersion, REQUESTS_DIR, Refusal, Refused};

use crate::Fail;
use crate::apt::{ARCHIVES, arch_ok};
use crate::checks::{self, Want};
use crate::state::{self, Lock, Phase, Stored};

/// The verb's argument: `ud-root apt-verify <id>`.
pub(crate) const VERIFY_ARG: &str = "apt-verify";

/// The most hook input read (**designer's call**): apt's whole
/// configuration and one line per package step.
const MAX_INPUT: u64 = 16 << 20;

/// One checked download: what the unit check passed, and the SHA-256 of
/// its bytes, the same before and after the check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CheckedFile {
    pub package: String,
    pub version: String,
    pub path: String,
    pub sha256: String,
}

/// `<id>.checked`: the checked transaction, written before the package
/// step starts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CheckedSet {
    pub effects: Vec<Effect>,
    pub files: Vec<CheckedFile>,
    /// Every package with an await trigger interest on disk when the step
    /// wrote this, at its version, each judged by the unit check (review
    /// P163-C1); the hook accepts no other.
    #[serde(default)]
    pub awaiting: Vec<PackageVersion>,
    /// The apt `restore` (PLAN Task 27 Part D1): the files are the run's
    /// kept `.deb` files, the effects may remove (exactly the packages the
    /// run newly installed), and [`judge`] takes a downgrade.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub restore: bool,
    /// Review P328 (DESIGN 15.2.8): the request's comparison vector, every
    /// package of it, read again by the hook under apt's lock before dpkg
    /// runs, each settled at its state ([`StatePhase::Settled`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vector: Vec<ud_root_proto::message::Expected>,
}

/// Review P328 (DESIGN 15.2.8 *Phase-specific state predicates*): what a
/// vector package may read as. The signed inputs give the versions,
/// absences and transitions; what is read only validates them.
pub(crate) enum StatePhase<'a> {
    /// Before a mutation that starts from a settled host (the package
    /// step's hook, a unit step, a path restore) and the post-check after
    /// one: each package settled ([`ud_root_proto::message::settled_status`])
    /// at its version, and of its architecture where the vector has one, or
    /// not on disk for none.
    Settled,
    /// Right after apt's package step, before the wrapper's configure and
    /// trigger stage: an effect package at its candidate, installed or
    /// unpacked awaiting that configure (`i`, `U`), a removal not on disk;
    /// any other vector package at its version, installed or with deferred
    /// triggers that the trigger stage then checks (`i`, `t`, `W`), or not
    /// on disk. Never because a version matches: half-installed or
    /// half-configured, an error flag.
    AfterPackageStep(&'a [Effect]),
}

/// Review P328, P329-9: whether `all` (dpkg's database) holds `vector` in
/// `phase`. One classification with the desk's
/// ([`ud_root_proto::message::settled_with`]), the trigger lists checked
/// against the status. The first package that does not hold, named, as
/// `host_changed`.
pub(crate) fn vector_holds(
    vector: &[ud_root_proto::message::Expected],
    all: &[crate::apt::PackageStatus],
    phase: &StatePhase<'_>,
) -> Result<(), (Fail, Option<String>)> {
    use ud_root_proto::message::{settled_with, triggers_consistent};
    let changed = |p: &str| (Fail::new(Refusal::HostChanged), Some(p.to_owned()));
    let of_architecture = |e: &ud_root_proto::message::Expected, s: &crate::apt::PackageStatus| {
        e.architecture.as_ref().is_none_or(|a| *a == s.architecture)
    };
    for e in vector {
        let entries: Vec<&crate::apt::PackageStatus> =
            all.iter().filter(|s| s.package == e.package).collect();
        if entries
            .iter()
            .any(|s| s.abbrev[2] != b' ' || !triggers_consistent(&s.abbrev, &s.pending, &s.awaited))
        {
            return Err(changed(&e.package));
        }
        let effect = match phase {
            StatePhase::AfterPackageStep(effects) => {
                effects.iter().find(|x| x.package == e.package)
            }
            StatePhase::Settled => None,
        };
        let holds = match (phase, effect) {
            // Settled: one classification; installed at the version, or
            // not on disk for none.
            (StatePhase::Settled, _) => {
                let settled: Vec<(Option<bool>, &crate::apt::PackageStatus)> = entries
                    .iter()
                    .map(|s| (settled_with(&s.abbrev, &s.pending, &s.awaited), *s))
                    .collect();
                if settled.iter().any(|(c, _)| c.is_none()) {
                    false
                } else {
                    let on: Vec<&crate::apt::PackageStatus> = settled
                        .iter()
                        .filter(|(c, _)| *c == Some(true))
                        .map(|(_, s)| *s)
                        .collect();
                    match (&e.version, &on[..]) {
                        (None, []) => true,
                        (Some(v), [now]) => now.version == *v && of_architecture(e, now),
                        _ => false,
                    }
                }
            }
            // After the package step: an effect package at its candidate,
            // installed, unpacked awaiting the wrapper's configure, or with
            // deferred triggers (checkpoint-bound, the trigger stage then
            // checks and runs them; review P329-9); a removal not on disk.
            // Any other vector package at its version, installed or with
            // deferred triggers, or not on disk.
            (StatePhase::AfterPackageStep(_), x) => {
                let (want, statuses): (&Option<String>, &[u8]) = match x {
                    Some(x) => (&x.candidate, b"iUtW"),
                    None => (&e.version, b"itW"),
                };
                let on: Vec<&&crate::apt::PackageStatus> = entries
                    .iter()
                    .filter(|s| !b"nc".contains(&s.abbrev[1]))
                    .collect();
                match (want, &on[..]) {
                    (None, []) => true,
                    (Some(v), [s]) => {
                        s.version == *v
                            && statuses.contains(&s.abbrev[1])
                            && (x.is_some() || of_architecture(e, s))
                    }
                    _ => false,
                }
            }
        };
        if !holds {
            return Err(changed(&e.package));
        }
    }
    Ok(())
}

/// [`vector_holds`] on dpkg's database read now.
pub(crate) fn vector_holds_now(
    vector: &[ud_root_proto::message::Expected],
    phase: &StatePhase<'_>,
) -> Result<(), (Fail, Option<String>)> {
    if vector.is_empty() {
        return Ok(());
    }
    vector_holds(vector, &crate::apt::statuses()?, phase)
}

impl CheckedSet {
    /// As the step writes it: a non-empty effect set; for every verb but
    /// the restore, installable (no removal), with exactly one file per
    /// package at its candidate, in the archive cache; for the restore,
    /// exactly one file per package with a candidate, a kept file of a
    /// run's backup named by its own SHA-256 (removals have none). Each
    /// file has a SHA-256.
    pub(crate) fn valid(&self) -> bool {
        let shaped = !self.effects.is_empty() && ud_root_proto::effect_set_ok(&self.effects);
        let installing: Vec<&Effect> = self
            .effects
            .iter()
            .filter(|e| e.candidate.is_some())
            .collect();
        let removals_ok = self.restore || installing.len() == self.effects.len();
        let files_ok = self.files.len() == installing.len()
            && installing.iter().zip(&self.files).all(|(e, f)| {
                let place = if self.restore {
                    crate::backup::kept_path_ok(&f.path, &f.sha256)
                } else {
                    in_archives(&f.path)
                };
                f.package == e.package
                    && Some(&f.version) == e.candidate.as_ref()
                    && place
                    && ud_root_proto::grammar::sha256_ok(&f.sha256)
            });
        shaped && removals_ok && files_ok && ud_root_proto::package_versions_ok(&self.awaiting)
    }

    /// The packages the restore removes (none for any other verb).
    pub(crate) fn removing(&self) -> std::collections::BTreeSet<String> {
        self.effects
            .iter()
            .filter(|e| self.restore && e.candidate.is_none())
            .map(|e| e.package.clone())
            .collect()
    }
}

/// `<id>.verify`: the hook's last verdict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Verdict {
    pub accepted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<Refused>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
}

impl Verdict {
    pub(crate) fn valid(&self) -> bool {
        self.accepted == self.refused.is_none()
            && self.package.as_deref().is_none_or(deb_package_ok)
            && (self.package.is_none() || !self.accepted)
            && self
                .refused
                .as_ref()
                .and_then(|r| r.detail.as_deref())
                .is_none_or(detail_path_ok)
    }
}

/// A plain file directly in the archive cache.
fn in_archives(path: &str) -> bool {
    path.strip_prefix(ARCHIVES)
        .and_then(|r| r.strip_prefix('/'))
        .is_some_and(|n| !n.is_empty() && !n.contains('/') && n != "." && n != "..")
}

/// The SHA-256 of the root-owned regular file at `path`, which no group or
/// other can write, under root-owned directories; read without following
/// a link. `None` for anything else.
pub(crate) fn sha256_file(path: &str) -> Option<String> {
    use sha2::{Digest, Sha256};
    checks::trusted(path, Want::PackageFile, Refusal::InsecurePath).ok()?;
    let mut f = checks::open_regular(path).ok()?;
    #[cfg(feature = "test-hooks")]
    if std::fs::read_to_string("/hook/fail-sha256-read")
        .ok()
        .as_deref()
        == Some(path)
    {
        return None;
    }
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Some(ud_root_proto::message::hex_encode(&h.finalize()))
}

// --- the hook's input ---

/// What a package step does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Op {
    Unpack(String),
    Configure,
    Remove,
    /// apt's `**ERROR**`: a file it could not name.
    Error,
}

/// One action line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Action {
    pub package: String,
    /// Version and architecture; `None` for `- -`.
    pub old: Option<(String, String)>,
    pub dir: char,
    pub new: Option<(String, String)>,
    pub op: Op,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HookInput {
    /// The configuration, decoded: read to be sure of the framing, and,
    /// for the restore, for its purge setting ([`purge_off`]).
    pub config: Vec<(Vec<u8>, Vec<u8>)>,
    pub actions: Vec<Action>,
}

/// `%XX` decoded, exactly two hex digits after every `%`.
fn decode(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    Some(out)
}

/// A version and architecture field pair: both `-`, or a Debian version
/// and an architecture.
fn version_arch(v: &str, a: &str) -> Option<Option<(String, String)>> {
    match (v, a) {
        ("-", "-") => Some(None),
        _ if deb_version_ok(v) && arch_ok(a) => Some(Some((v.to_owned(), a.to_owned()))),
        _ => None,
    }
}

fn multi_arch_ok(s: &str) -> bool {
    // apt writes "none" for "no" and asks readers to take both.
    matches!(s, "none" | "no" | "same" | "foreign" | "allowed")
}

fn action(line: &str) -> Option<Action> {
    let f: Vec<&str> = line.split(' ').collect();
    let [package, ov, oa, om, dir, nv, na, nm, op] = f[..] else {
        return None;
    };
    let dir = match dir {
        "<" => '<',
        ">" => '>',
        "=" => '=',
        _ => return None,
    };
    let op = match op {
        "**CONFIGURE**" => Op::Configure,
        "**REMOVE**" => Op::Remove,
        "**ERROR**" => Op::Error,
        p if p.starts_with('/') && !p.chars().any(char::is_control) => Op::Unpack(p.to_owned()),
        _ => return None,
    };
    if !deb_package_ok(package) || !multi_arch_ok(om) || !multi_arch_ok(nm) {
        return None;
    }
    Some(Action {
        package: package.to_owned(),
        old: version_arch(ov, oa)?,
        dir,
        new: version_arch(nv, na)?,
        op,
    })
}

/// The hook's standard input under protocol version 3 (**designer's
/// call**): `VERSION 3` exactly; configuration lines `key=value` with
/// valid `%XX` escapes and a non-empty key, to a blank line; then action
/// lines of exactly nine single-space-separated fields, as apt's
/// `SendPkgsInfo` writes them; every line ended by a newline; UTF-8. A
/// lower version (or protocol 1's bare file names), or anything else,
/// refuses.
pub(crate) fn parse_hook(input: &[u8]) -> Result<HookInput, ()> {
    let text = std::str::from_utf8(input).map_err(|_| ())?;
    let body = text.strip_suffix('\n').ok_or(())?;
    let mut lines = body.split('\n');
    if lines.next() != Some("VERSION 3") {
        return Err(());
    }
    let mut config = Vec::new();
    let mut ended = false;
    for l in lines.by_ref() {
        if l.is_empty() {
            ended = true;
            break;
        }
        let (k, v) = l.split_once('=').ok_or(())?;
        let (k, v) = (decode(k).ok_or(())?, decode(v).ok_or(())?);
        if k.is_empty() {
            return Err(());
        }
        config.push((k, v));
    }
    if !ended {
        return Err(());
    }
    let actions = lines.map(action).collect::<Option<Vec<_>>>().ok_or(())?;
    Ok(HookInput { config, actions })
}

/// Whether apt's configuration as the hook was given it leaves a removal a
/// removal (review P168-C1, **designer's call**): every entry for
/// `APT::Get::Purge` (the key compared without case, as apt compares its
/// own) reads false as apt reads a boolean (`false`, `no`, `off`, `0`), or
/// there is none. apt's `**REMOVE**` line does not tell a purge from a
/// removal; this setting decides which dpkg is asked for.
pub(crate) fn purge_off(config: &[(Vec<u8>, Vec<u8>)]) -> bool {
    config
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case(b"APT::Get::Purge"))
        .all(|(_, v)| {
            let v = v.to_ascii_lowercase();
            [&b"false"[..], b"no", b"off", b"0"].contains(&v.as_slice())
        })
}

fn mismatch(detail: Option<&str>, package: Option<&str>) -> (Fail, Option<String>) {
    let fail = match detail {
        Some(d) => Fail::at(Refusal::AptTransactionMismatch, d),
        None => Fail::new(Refusal::AptTransactionMismatch),
    };
    (fail, package.map(str::to_owned))
}

/// Whether `input` is exactly the checked transaction (**designer's
/// call**, review P158-C1/C2):
/// - every unpack is an effect-set package, from its installed version
///   (or none) up (`<`) to its candidate, from the very file the unit
///   check passed, whose SHA-256 still matches;
/// - every effect-set package is unpacked exactly once;
/// - `**CONFIGURE**` only for effect-set packages, at their candidate;
/// - no `**REMOVE**` (and no `**ERROR**`) at all.
///
/// For the apt `restore` (PLAN Task 27 Part D1, **designer's call**), the
/// same, but: an unpack of a package installed now is a downgrade (`>`),
/// from its installed version to the version before the run, from the
/// kept file at its path, whose SHA-256 still matches; a package not on
/// disk is unpacked as new (`- -`, `<`); and `**REMOVE**` is accepted
/// exactly for an effect without a candidate (a package the run newly
/// installed), from its installed version, to nothing (`>`, `- -`), once.
/// A removal of any other package, an upgrade or a reinstall (`<` or `=`
/// from an installed version) refuse: a restore only returns a package to
/// its version before the run, and the run's verbs only ever upgrade or
/// newly install. And first, for the restore, apt's configuration must not
/// make its removals purges ([`purge_off`]; else `apt_purge`, review
/// P168-C1).
pub(crate) fn judge(input: &HookInput, checked: &CheckedSet) -> Result<(), (Fail, Option<String>)> {
    if checked.restore && !purge_off(&input.config) {
        return Err((Fail::new(Refusal::AptPurge), None));
    }
    let effects: BTreeMap<&str, &Effect> = checked
        .effects
        .iter()
        .map(|e| (e.package.as_str(), e))
        .collect();
    let files: BTreeMap<&str, &CheckedFile> = checked
        .files
        .iter()
        .map(|f| (f.package.as_str(), f))
        .collect();
    let mut acted: BTreeMap<&str, usize> = BTreeMap::new();
    for a in &input.actions {
        let p = Some(a.package.as_str());
        let e = effects
            .get(a.package.as_str())
            .ok_or_else(|| mismatch(None, p))?;
        let old = a.old.as_ref().map(|o| &o.0);
        let to_candidate =
            e.candidate.is_some() && a.new.as_ref().map(|n| &n.0) == e.candidate.as_ref();
        match &a.op {
            Op::Error => return Err(mismatch(None, p)),
            Op::Remove => {
                let named = checked.restore
                    && e.candidate.is_none()
                    && e.installed.is_some()
                    && old == e.installed.as_ref()
                    && a.new.is_none()
                    && a.dir == '>';
                if !named {
                    return Err(mismatch(None, p));
                }
                *acted.entry(&e.package).or_default() += 1;
            }
            Op::Configure if to_candidate => {}
            Op::Configure => return Err(mismatch(None, p)),
            Op::Unpack(path) => {
                let from_installed = old == e.installed.as_ref();
                let dir = match (checked.restore, &e.installed) {
                    (true, Some(_)) => '>',
                    _ => '<',
                };
                let f = files
                    .get(a.package.as_str())
                    .ok_or_else(|| mismatch(None, p))?;
                // PLAN Task 33 Batch 1 (found on the test VM): a restore
                // names its kept file, but apt hands dpkg the archive
                // cache's copy when the cache holds that version; that copy
                // is taken only if it is root's, in the cache, and byte for
                // byte the kept file (its SHA-256, checked just below).
                let cached_copy = checked.restore
                    && path
                        .strip_prefix(crate::apt::ARCHIVES)
                        .is_some_and(|rest| rest.starts_with('/') && !rest[1..].contains('/'));
                if !to_candidate
                    || !from_installed
                    || a.dir != dir
                    || (*path != f.path && !cached_copy)
                {
                    return Err(mismatch(
                        Some(path.as_str()).filter(|d| detail_path_ok(d)),
                        p,
                    ));
                }
                if sha256_file(path).as_deref() != Some(f.sha256.as_str()) {
                    return Err(mismatch(
                        Some(path.as_str()).filter(|d| detail_path_ok(d)),
                        p,
                    ));
                }
                *acted.entry(&e.package).or_default() += 1;
            }
        }
    }
    for e in &checked.effects {
        if acted.get(e.package.as_str()) != Some(&1) {
            return Err(mismatch(None, Some(&e.package)));
        }
    }
    Ok(())
}

/// Whether the await-interest `package`, on disk at `version`, is one the
/// step judged: recorded in `awaiting`, or an effect-set package at its
/// installed version (the plan judged those files).
pub(crate) fn awaiting_judged(checked: &CheckedSet, package: &str, version: &str) -> bool {
    checked
        .awaiting
        .iter()
        .any(|a| a.package == package && a.version == version)
        || checked
            .effects
            .iter()
            .any(|e| e.package == package && e.installed.as_deref() == Some(version))
}

fn note(line: &str) {
    let _ = writeln!(std::io::stdout(), "ud-root: apt-verify: {line}");
}

/// `apt-verify <id>`: 0 accepts the transaction, 1 refuses it (apt then
/// aborts before dpkg); a gate failure exits with
/// [`crate::silent_status`] and writes nothing.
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
    let (provisional, checked) = {
        let lock = Lock::take(&claim)?;
        let Stored::Record(r) = state::read(&lock, id)? else {
            return Err(Fail::new(Refusal::BadState));
        };
        let installing = |v: &str| ud_root_proto::INSTALLING_VERBS.contains(&v);
        if !matches!(r.phase, Phase::Launching | Phase::Started)
            || r.cancel_requested
            || !r.verb.as_deref().is_some_and(installing)
            || r.verb.as_deref() != Some(state::read_act(&lock, id)?.verb.as_str())
            || !state::step_claimed(id)
        {
            return Err(Fail::new(Refusal::BadState));
        }
        // Installing: the provisional outcome, or the one an earlier run
        // of this hook wrote when it refused (so that refusal stands).
        let refused_before = state::read_verdict(id).is_some_and(|v| !v.accepted);
        let provisional = state::read_outcome(id)
            .ok()
            .flatten()
            .filter(|o| o.changed && (!o.complete || refused_before))
            .ok_or(Refusal::BadState)?;
        let checked = state::read_checked(id).ok_or(Refusal::BadState)?;
        (provisional, checked)
    };
    let mut input = Vec::new();
    let read = std::io::stdin()
        .lock()
        .take(MAX_INPUT + 1)
        .read_to_end(&mut input);
    let earlier = state::read_verdict(id).filter(|v| !v.accepted);
    let verdict = match earlier {
        // A refusal stands, should apt run the hook again.
        Some(v) => Err((
            v.refused
                .map(|r| match r.detail {
                    Some(d) => Fail::at(r.code, &d),
                    None => Fail::new(r.code),
                })
                .unwrap_or_else(|| Fail::new(Refusal::AptTransactionMismatch)),
            v.package,
        )),
        None if read.is_err() || input.len() as u64 > MAX_INPUT => Err(mismatch(None, None)),
        // The transaction, then dpkg's own state once more (review
        // P159-C1): apt holds its locks now and has run no dpkg for this
        // transaction, so the state read is the one dpkg will start from,
        // and no other transaction can add work before it does.
        // Then the trigger interests (review P163-C1): every package dpkg
        // could run a trigger of ahead of time was judged. Then what
        // unpacking the files does to packages outside the set (review
        // P164-C1), against the database as dpkg will start from it.
        // Review P329-4: first, that the frontend lock is the request's own
        // apt's; review P329-5: then the request's whole comparison vector,
        // read now that apt holds its lock and before dpkg runs, before the
        // transaction is judged, so an outside change is the refusal, never
        // masked by the different transaction it causes.
        None => crate::frontend::held_by_request(id)
            .and_then(|()| vector_holds_now(&checked.vector, &StatePhase::Settled))
            .and_then(|()| parse_hook(&input).map_err(|()| mismatch(None, None)))
            .and_then(|h| judge(&h, &checked))
            .and_then(|()| crate::apt::pending_work())
            .and_then(|()| crate::interest::all_judged(|p, v| awaiting_judged(&checked, p, v)))
            .and_then(|()| {
                let debs: Vec<(&str, &str)> = checked
                    .files
                    .iter()
                    .map(|f| (f.package.as_str(), f.path.as_str()))
                    .collect();
                crate::unpack::check(&checked.effects, &debs, &checked.removing())
            }),
    };
    match verdict {
        Ok(()) => {
            state::mark_accepted(id)?;
            state::write_verdict(
                id,
                &Verdict {
                    accepted: true,
                    refused: None,
                    package: None,
                },
            )?;
            note("the transaction is the checked one");
            Ok(0)
        }
        Err((fail, package)) => {
            let refused = Refused {
                code: fail.code,
                detail: fail.detail.clone().filter(|d| detail_path_ok(d)),
            };
            state::write_verdict(
                id,
                &Verdict {
                    accepted: false,
                    refused: Some(refused.clone()),
                    package: package.clone(),
                },
            )?;
            // So `status` shows it at once; the step's final outcome
            // replaces it.
            state::write_outcome(
                id,
                &Outcome {
                    complete: true,
                    refused: Some(refused),
                    package: package.clone(),
                    ..provisional
                },
            )?;
            note(&format!(
                "refused: {} {} {}",
                fail.code.as_str(),
                package.as_deref().unwrap_or("-"),
                fail.detail.as_deref().unwrap_or("-")
            ));
            Ok(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apt::PackageStatus;

    const SVC: &str = "/var/cache/apt/archives/demo-svc_1%3a1.1-1_amd64.deb";
    const LIB: &str = "/var/cache/apt/archives/libdemo1_2.0-1_all.deb";

    fn input(actions: &str) -> String {
        format!(
            "VERSION 3\nAPT::Architecture=amd64\nDPkg::Pre-Install-Pkgs::=/usr/sbin/dpkg-preconfigure --apt || true\nAcquire::http::User-Agent=demo%25agent%0aline\nweird%3dkey=x\n\n{actions}"
        )
    }

    const GOOD: &str = "demo-svc 1.0-1 amd64 none < 1:1.1-1 amd64 none /var/cache/apt/archives/demo-svc_1%3a1.1-1_amd64.deb\n\
        libdemo1 - - none < 2.0-1 all foreign /var/cache/apt/archives/libdemo1_2.0-1_all.deb\n\
        libdemo1 - - none < 2.0-1 all foreign **CONFIGURE**\n\
        demo-svc 1.0-1 amd64 none < 1:1.1-1 amd64 none **CONFIGURE**\n";

    #[test]
    fn a_vector_package_is_of_its_architecture_in_each_phase() {
        let st = |p: &str, v: &str, abbrev: &[u8; 3], arch: &str| crate::apt::PackageStatus {
            package: p.into(),
            version: v.into(),
            abbrev: *abbrev,
            pending: Vec::new(),
            awaited: Vec::new(),
            provides: Vec::new(),
            binary: p.into(),
            architecture: arch.into(),
        };
        let expected = |p: &str, arch: Option<&str>| ud_root_proto::message::Expected {
            package: p.into(),
            version: Some("1.0".into()),
            architecture: arch.map(Into::into),
        };
        let effects = [Effect {
            package: "demo-a".into(),
            installed: Some("1.0".into()),
            candidate: Some("1.1".into()),
        }];
        let after = StatePhase::AfterPackageStep(&effects);
        let vector = [
            expected("demo-a", Some("amd64")),
            expected("demo-b", Some("amd64")),
        ];
        let db = |a: PackageStatus, b: &str| [a, st("demo-b", "1.0", b"ii ", b)];
        let upgraded = || st("demo-a", "1.1", b"iU ", "all");
        assert!(vector_holds(&vector, &db(upgraded(), "amd64"), &after).is_ok());
        let code = |db: &[PackageStatus], phase: &StatePhase<'_>| {
            vector_holds(&vector, db, phase).unwrap_err().1
        };
        assert_eq!(
            code(&db(upgraded(), "i386"), &after).as_deref(),
            Some("demo-b")
        );
        for (a, b, who) in [("amd64", "i386", "demo-b"), ("all", "amd64", "demo-a")] {
            let db = db(st("demo-a", "1.0", b"ii ", a), b);
            assert_eq!(code(&db, &StatePhase::Settled).as_deref(), Some(who));
        }
        let residual = [
            st("demo-a", "1.0", b"ii ", "amd64"),
            st("demo-b", "1.0", b"rc ", "i386"),
            st("demo-b", "1.0", b"ii ", "amd64"),
        ];
        assert!(vector_holds(&vector, &residual, &StatePhase::Settled).is_ok());
        let any = [expected("demo-b", None)];
        assert!(vector_holds(&any, &db(upgraded(), "i386"), &StatePhase::Settled).is_ok());
    }

    #[test]
    fn hook_input_as_apt_writes_it() {
        let h = parse_hook(input(GOOD).as_bytes()).unwrap();
        assert_eq!(h.config.len(), 4);
        // %-encoded configuration: a `%` and a newline in a value, an `=`
        // in a key.
        assert_eq!(
            h.config[2],
            (
                b"Acquire::http::User-Agent".to_vec(),
                b"demo%agent\nline".to_vec()
            )
        );
        assert_eq!(h.config[3].0, b"weird=key".to_vec());
        assert_eq!(
            h.actions[0],
            Action {
                package: "demo-svc".into(),
                old: Some(("1.0-1".into(), "amd64".into())),
                dir: '<',
                new: Some(("1:1.1-1".into(), "amd64".into())),
                op: Op::Unpack(SVC.into()),
            }
        );
        assert_eq!(h.actions[1].old, None);
        assert_eq!(h.actions[1].op, Op::Unpack(LIB.into()));
        assert_eq!(h.actions[2].op, Op::Configure);
        let removal =
            parse_hook(input("demo-old 0.5 amd64 none > - - none **REMOVE**\n").as_bytes())
                .unwrap();
        assert_eq!(removal.actions[0].op, Op::Remove);
        assert_eq!(removal.actions[0].new, None);
        // No actions at all.
        assert_eq!(parse_hook(input("").as_bytes()).unwrap().actions, vec![]);
    }

    #[test]
    fn hook_input_outside_protocol_3_refused() {
        for bad in [
            // Lower protocols: version 2's five fields, version 1's names.
            "VERSION 2\nA=b\n\ndemo-svc 1.0-1 < 1:1.1-1 /var/cache/apt/archives/x.deb\n".to_owned(),
            format!("{SVC}\n"),
            "VERSION 4\n\n".to_owned(),
            input(GOOD).replacen("VERSION 3", "VERSION  3", 1),
            // No blank line after the configuration; no final newline.
            "VERSION 3\nA=b\n".to_owned(),
            input(GOOD).trim_end().to_owned(),
            // Bad escapes, a line without `=`, an empty key.
            input(GOOD).replacen("demo%25agent", "demo%2", 1),
            input(GOOD).replacen("demo%25agent", "demo%zzagent", 1),
            input(GOOD).replacen("APT::Architecture=amd64", "APT::Architecture", 1),
            input(GOOD).replacen("APT::Architecture=amd64", "=amd64", 1),
            // Action lines: fields, versions, architectures, directions.
            input("demo-svc 1.0-1 amd64 none < 1:1.1-1 amd64 none\n"),
            input("demo-svc 1.0-1 amd64 none < 1:1.1-1 amd64 none /x.deb extra\n"),
            input("demo-svc 1.0-1 amd64 none  < 1:1.1-1 amd64 none /x.deb\n"),
            input("demo-svc 1.0-1 - none < 1:1.1-1 amd64 none /x.deb\n"),
            input("demo-svc - amd64 none < 1:1.1-1 amd64 none /x.deb\n"),
            input("demo-svc 1.0-1 amd64 none << 1:1.1-1 amd64 none /x.deb\n"),
            input("demo-svc 1.0-1 amd64 multi < 1:1.1-1 amd64 none /x.deb\n"),
            input("demo-svc:i386 1.0-1 i386 same < 1.1 i386 same /x.deb\n"),
            input("demo-svc 1.0-1 amd64 none < 1:1.1-1 amd64 none relative.deb\n"),
            input("demo-svc 1.0-1 amd64 none < 1:1.1-1 amd64 none **INSTALL**\n"),
            input("\n"),
        ] {
            assert_eq!(parse_hook(bad.as_bytes()), Err(()), "{bad:?}");
        }
        assert_eq!(parse_hook(b"VERSION 3\n\n\xff\n"), Err(()));
    }

    #[test]
    fn decoding() {
        assert_eq!(decode("a%3db%25%0A"), Some(b"a=b%\n".to_vec()));
        for bad in ["%", "%4", "%g0", "a%%"] {
            assert_eq!(decode(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn checked_sets_and_verdicts_as_written() {
        let set = CheckedSet {
            effects: vec![Effect {
                package: "demo-tool".into(),
                installed: Some("1.0".into()),
                candidate: Some("1.1".into()),
            }],
            files: vec![CheckedFile {
                package: "demo-tool".into(),
                version: "1.1".into(),
                path: "/var/cache/apt/archives/demo-tool_1.1_all.deb".into(),
                sha256: "ab".repeat(32),
            }],
            awaiting: Vec::new(),
            restore: false,
            vector: Vec::new(),
        };
        assert!(set.valid());
        let pv = |p: &str, v: &str| PackageVersion {
            package: p.into(),
            version: v.into(),
        };
        let mut other = set.clone();
        other.awaiting = vec![pv("demo-b", "1"), pv("demo-a", "1")];
        assert!(!other.valid(), "unsorted");
        other.awaiting.reverse();
        assert!(other.valid());
        assert!(awaiting_judged(&other, "demo-a", "1"));
        assert!(awaiting_judged(&other, "demo-tool", "1.0"));
        assert!(!awaiting_judged(&other, "demo-tool", "1.1"));
        assert!(!awaiting_judged(&other, "demo-a", "2"));
        let mut other = set.clone();
        other.files[0].path = "/tmp/demo-tool_1.1_all.deb".into();
        assert!(!other.valid());
        let mut other = set.clone();
        other.files[0].version = "1.2".into();
        assert!(!other.valid());
        let mut other = set.clone();
        other.effects[0].candidate = None;
        assert!(!other.valid());
        let mut other = set;
        other.files[0].sha256 = "AB".repeat(32);
        assert!(!other.valid());
        assert!(
            Verdict {
                accepted: true,
                refused: None,
                package: None
            }
            .valid()
        );
        assert!(
            !Verdict {
                accepted: true,
                refused: None,
                package: Some("demo-tool".into())
            }
            .valid()
        );
        assert!(
            !Verdict {
                accepted: false,
                refused: None,
                package: None
            }
            .valid()
        );
    }

    /// PLAN Task 27 Part D1: the restore's checked set and what the hook
    /// takes from apt for it. (The unpack's hash is read from disk, so the
    /// root-ns tests cover an accepted unpack; here every refusal comes
    /// before that read.)
    #[test]
    fn restore_sets_and_their_hook_lines() {
        let sha = "e".repeat(64);
        let kept = format!(
            "{}/{}/run-1/{sha}.deb",
            crate::backup::BACKUP_DIR,
            "0c".repeat(32)
        );
        let eff = |p: &str, i: Option<&str>, c: Option<&str>| Effect {
            package: p.into(),
            installed: i.map(Into::into),
            candidate: c.map(Into::into),
        };
        let set = CheckedSet {
            effects: vec![
                eff("demo-new", Some("1.0"), None),
                eff("demo-svc", Some("1:1.1-1"), Some("1.0-1")),
            ],
            files: vec![CheckedFile {
                package: "demo-svc".into(),
                version: "1.0-1".into(),
                path: kept.clone(),
                sha256: sha.clone(),
            }],
            awaiting: Vec::new(),
            restore: true,
            vector: Vec::new(),
        };
        assert!(set.valid());
        assert_eq!(set.removing().into_iter().collect::<Vec<_>>(), ["demo-new"]);
        // Not a restore: a removal, or a kept file, is no checked set.
        let mut plain = set.clone();
        plain.restore = false;
        assert!(!plain.valid());
        assert!(plain.removing().is_empty());
        // A kept file not named by its hash, or in the archive cache.
        let mut other = set.clone();
        other.files[0].sha256 = "f".repeat(64);
        assert!(!other.valid());
        let mut other = set.clone();
        other.files[0].path = format!("/var/cache/apt/archives/{sha}.deb");
        assert!(!other.valid());
        // A file for the removal.
        let mut other = set.clone();
        other.files.insert(
            0,
            CheckedFile {
                package: "demo-new".into(),
                version: "1.0".into(),
                path: kept.clone(),
                sha256: sha.clone(),
            },
        );
        assert!(!other.valid());
        let judged = |actions: &str| {
            judge(&parse_hook(input(actions).as_bytes()).unwrap(), &set).map_err(|(f, p)| {
                assert_eq!(f.code, Refusal::AptTransactionMismatch);
                p
            })
        };
        let unpack = format!("demo-svc 1:1.1-1 amd64 none > 1.0-1 amd64 none {kept}\n");
        let remove = "demo-new 1.0 amd64 none > - - none **REMOVE**\n";
        // Each refusal names the package.
        for (actions, who) in [
            // The downgrade missing (the removal missing is a root-ns
            // case: the unpack's hash is read first).
            (remove.to_owned(), "demo-svc"),
            // A removal of a package the run did not newly install.
            (
                format!("{remove}demo-other 2.0 amd64 none > - - none **REMOVE**\n"),
                "demo-other",
            ),
            // The downgraded package removed instead.
            (
                "demo-svc 1:1.1-1 amd64 none > - - none **REMOVE**\n".to_owned(),
                "demo-svc",
            ),
            // The removal twice; from another version; another direction.
            (format!("{remove}{remove}"), "demo-new"),
            (
                "demo-new 0.9 amd64 none > - - none **REMOVE**\n".to_owned(),
                "demo-new",
            ),
            (
                "demo-new 1.0 amd64 none < - - none **REMOVE**\n".to_owned(),
                "demo-new",
            ),
            // The removed package configured, or unpacked.
            (
                format!("{remove}demo-new 1.0 amd64 none > - - none **CONFIGURE**\n"),
                "demo-new",
            ),
            (
                format!("{remove}demo-new 1.0 amd64 none < 2.0 amd64 none {kept}\n"),
                "demo-new",
            ),
            // The downgrade as an upgrade, from another version, to another
            // version, or from another file.
            (
                format!("{remove}{}", unpack.replace(" > ", " < ")),
                "demo-svc",
            ),
            (
                format!("{remove}{}", unpack.replace("1:1.1-1", "1:1.2-1")),
                "demo-svc",
            ),
            (
                format!("{remove}{}", unpack.replace(" 1.0-1 ", " 1.0-2 ")),
                "demo-svc",
            ),
            (
                format!(
                    "{remove}{}",
                    unpack.replace(&kept, "/var/cache/apt/archives/demo-svc_1.0-1_amd64.deb")
                ),
                "demo-svc",
            ),
        ] {
            assert_eq!(judged(&actions), Err(Some(who.to_owned())), "{actions}");
        }
        // Outside a restore, every removal still refuses.
        let up = CheckedSet {
            effects: vec![eff("demo-svc", Some("1.0-1"), Some("1.1-1"))],
            files: vec![CheckedFile {
                package: "demo-svc".into(),
                version: "1.1-1".into(),
                path: "/var/cache/apt/archives/demo-svc_1.1-1_all.deb".into(),
                sha256: sha.clone(),
            }],
            awaiting: Vec::new(),
            restore: false,
            vector: Vec::new(),
        };
        assert!(up.valid());
        let h = parse_hook(input("demo-svc 1.0-1 amd64 none > - - none **REMOVE**\n").as_bytes())
            .unwrap();
        assert_eq!(judge(&h, &up).unwrap_err().1.as_deref(), Some("demo-svc"));
    }

    /// Review P168-C1: the restore's hook reads apt's purge setting.
    #[test]
    fn restore_refuses_a_purging_configuration() {
        let cfg = |pairs: &[(&str, &str)]| -> Vec<(Vec<u8>, Vec<u8>)> {
            pairs
                .iter()
                .map(|(k, v)| (k.as_bytes().to_vec(), v.as_bytes().to_vec()))
                .collect()
        };
        assert!(purge_off(&cfg(&[])));
        assert!(purge_off(&cfg(&[("APT::Architecture", "amd64")])));
        for v in ["false", "False", "no", "off", "0"] {
            assert!(purge_off(&cfg(&[("APT::Get::Purge", v)])), "{v}");
        }
        for c in [
            cfg(&[("APT::Get::Purge", "true")]),
            cfg(&[("apt::get::purge", "1")]),
            cfg(&[("APT::Get::Purge", "false"), ("APT::Get::Purge", "yes")]),
            cfg(&[("APT::Get::Purge", "")]),
        ] {
            assert!(!purge_off(&c), "{c:?}");
        }
        // As apt sends it; judged for a restore only (a removal alone here).
        let set = CheckedSet {
            effects: vec![Effect {
                package: "demo-new".into(),
                installed: Some("1.0".into()),
                candidate: None,
            }],
            files: Vec::new(),
            awaiting: Vec::new(),
            restore: true,
            vector: Vec::new(),
        };
        assert!(set.valid());
        let line = "demo-new 1.0 amd64 none > - - none **REMOVE**\n";
        let purging = format!("VERSION 3\nAPT::Get::Purge=true\n\n{line}");
        let h = parse_hook(purging.as_bytes()).unwrap();
        assert_eq!(judge(&h, &set).unwrap_err().0.code, Refusal::AptPurge);
        let off = format!("VERSION 3\nAPT::Get::Purge=false\n\n{line}");
        assert_eq!(judge(&parse_hook(off.as_bytes()).unwrap(), &set), Ok(()));
    }
}
