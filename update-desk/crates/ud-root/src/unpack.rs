//! What unpacking the set can do to installed packages outside it (review
//! P164-C1; DESIGN 14.4 *As built (Part C2a)*, *What dpkg can run, and
//! how each is bounded*).
//!
//! While dpkg unpacks a package of the effect set, it can run maintainer
//! scripts of an installed package outside the set, or remove one, without
//! apt naming that package in what it hands the `apt-verify` hook (no
//! `**REMOVE**`, no `**CONFIGURE**` line):
//! - **disappearance** (Debian Policy §6.6, after the new files are in
//!   place; dpkg(1)): another installed package whose every listed path
//!   the package being unpacked now owns is removed from dpkg's database
//!   and its `postrm disappear` runs. dpkg's scan does not ask for
//!   `Replaces`, which decides only whether a file may be overwritten
//!   (`--force-overwrite` decides it too), and a package of directories
//!   alone needs neither (review P165-C1); and the package may be one of
//!   the set, upgraded in the same transaction (review P165-C2);
//! - **deconfiguration** (Policy §6.6 step 2; `--auto-deconfigure`, which
//!   apt passes): a package the new one `Breaks` gets `prerm deconfigure`,
//!   is left unconfigured, and is configured again later;
//! - **implicit removal** (Policy §6.6 step 2 and §7.6.2): a package the
//!   new one `Conflicts` with (and `Replaces`) gets `prerm remove` and
//!   `postrm remove`.
//!
//! So [`check`] refuses, before anything changes (in every plan, the
//! step's final plan, and the hook under apt's lock), a set whose
//! candidates could do any of these (**designer's calls**, each erring
//! towards refusing):
//! - a candidate's `Conflicts` naming an installed package outside the set
//!   (any state but configuration files only or not installed) at a version
//!   the relation matches, or naming anything such a package provides:
//!   `apt_removal`, naming it;
//! - its `Breaks`, likewise: `apt_deconfigure`, naming it;
//! - any package, of the set or not, that a candidate would make disappear
//!   by the scan [`disappearing`] describes, over every file list it could
//!   have when that candidate is unpacked: `apt_removal`, naming it.
//!
//! The relation fields come from `dpkg-deb --show`, which parses the
//! control file and writes each field in dpkg's canonical form; that form
//! is the grammar here ([`parse_relations`]), and anything else refuses.
//! Versions are compared by `dpkg --compare-versions` (**designer's
//! call**: dpkg's own comparison, not a second implementation of Debian's
//! version ordering). An architecture qualifier (`:any`, `:native`,
//! `:<arch>`) is ignored: the relation is taken to match every
//! architecture. A provided name matches whatever its version.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use ud_root_proto::grammar::{deb_package_ok, deb_version_ok};
use ud_root_proto::{Effect, Refusal};

use crate::Fail;
use crate::apt::{self, PackageStatus, arch_ok, package_of};
use crate::checks::{self, Want};
use crate::units::dpkg::{self as udpkg, DPKG_DEB};
use crate::units::run::capture;

/// Bounds (**designer's calls**): one candidate's relation fields, 1 MiB
/// within 60 s; one version comparison, 60 s; every candidate's paths
/// together, 64 MiB of names; every installed package's file list, in one
/// `dpkg-query -L`, 128 MiB within 120 s.
const FIELDS_CAP: usize = 1 << 20;
const QUERY_TIME: Duration = Duration::from_secs(60);
const PATHS_CAP: usize = 64 << 20;
const LISTS_CAP: u64 = 128 << 20;
const LISTS_TIME: Duration = Duration::from_secs(120);

/// The version relations dpkg writes.
const OPS: [&str; 5] = ["<<", "<=", "=", ">=", ">>"];

/// One relation of a `Replaces`, `Breaks`, `Conflicts` or `Provides`
/// field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Relation {
    pub name: String,
    /// The architecture qualifier as written; not used to narrow a match.
    pub arch: Option<String>,
    /// The relation and version, if versioned.
    pub version: Option<(String, String)>,
}

/// One relation as dpkg writes it: `<name>[:<arch>][ (<op> <version>)]`.
fn relation(s: &str) -> Option<Relation> {
    let (head, version) = match s.split_once(" (") {
        Some((h, rest)) => {
            let (op, v) = rest.strip_suffix(')')?.split_once(' ')?;
            if !OPS.contains(&op) || !deb_version_ok(v) {
                return None;
            }
            (h, Some((op.to_owned(), v.to_owned())))
        }
        None => (s, None),
    };
    let (name, arch) = match head.split_once(':') {
        Some((n, a)) if arch_ok(a) => (n, Some(a.to_owned())),
        Some(_) => return None,
        None => (head, None),
    };
    deb_package_ok(name).then(|| Relation {
        name: name.to_owned(),
        arch,
        version,
    })
}

/// A relation field as dpkg writes it, strictly read (**designer's call**):
/// empty, or relations separated by `, `. Alternatives (`|`), which dpkg
/// does not allow in these fields, and anything else outside the grammar
/// refuse.
pub(crate) fn parse_relations(s: &str) -> Option<Vec<Relation>> {
    if s.is_empty() {
        return Some(Vec::new());
    }
    s.split(", ").map(relation).collect()
}

/// A candidate's `Breaks` and `Conflicts`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Fields {
    pub breaks: Vec<Relation>,
    pub conflicts: Vec<Relation>,
}

/// The two fields of `dpkg-deb --show` output: one line, two
/// tab-separated relation fields.
pub(crate) fn parse_fields(out: &[u8]) -> Option<Fields> {
    let text = std::str::from_utf8(out).ok()?.strip_suffix('\n')?;
    let [b, c] = text.split('\t').collect::<Vec<_>>()[..] else {
        return None;
    };
    Some(Fields {
        breaks: parse_relations(b)?,
        conflicts: parse_relations(c)?,
    })
}

/// The format of the fields' query.
pub(crate) const FIELDS_FORMAT: &str = "--showformat=${Breaks}\\t${Conflicts}\\n";

fn fields(path: &str) -> Result<Fields, Fail> {
    let bad = || Fail::at(Refusal::DebUnreadable, path);
    let args = vec![
        "--show".to_owned(),
        FIELDS_FORMAT.to_owned(),
        path.to_owned(),
    ];
    let (st, out) = capture(DPKG_DEB, &args, FIELDS_CAP, QUERY_TIME).map_err(|_| bad())?;
    if !st.success() {
        return Err(bad());
    }
    parse_fields(&out).ok_or_else(bad)
}

/// `dpkg --compare-versions <installed> <op> <version>`: exit 0 holds, 1
/// does not, anything else refuses.
fn holds(installed: &str, op: &str, version: &str) -> Result<bool, Fail> {
    let failed = || Fail::at(Refusal::PackageQueryFailed, apt::DPKG);
    let args = ["--compare-versions", installed, op, version].map(str::to_owned);
    let (st, _) = capture(apt::DPKG, &args, 4096, QUERY_TIME).map_err(|_| failed())?;
    match st.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(failed()),
    }
}

/// Whether `r` names `s`: by name at a version the relation matches
/// (`compare` says whether it does), or, whatever the version, through
/// something it provides.
fn names(
    r: &Relation,
    s: &PackageStatus,
    compare: &mut impl FnMut(&str, &str, &str) -> Result<bool, Fail>,
) -> Result<bool, Fail> {
    if s.provides.contains(&r.name) {
        return Ok(true);
    }
    if s.package != r.name {
        return Ok(false);
    }
    match &r.version {
        None => Ok(true),
        // No recorded version: taken to match.
        Some(_) if s.version.is_empty() => Ok(true),
        Some((op, v)) => compare(&s.version, op, v),
    }
}

/// The first package of `outside` that `r` names ([`names`]).
pub(crate) fn named(
    r: &Relation,
    outside: &[&PackageStatus],
    mut compare: impl FnMut(&str, &str, &str) -> Result<bool, Fail>,
) -> Result<Option<String>, Fail> {
    for s in outside {
        if names(r, s, &mut compare)? {
            return Ok(Some(s.package.clone()));
        }
    }
    Ok(None)
}

/// The top-level directories merged `/usr` makes links (**designer's
/// call**: read as their `/usr` counterparts on every host, merged or not,
/// which can only make more paths count as taken over).
const MERGED: [&str; 7] = [
    "/bin", "/sbin", "/lib", "/lib32", "/lib64", "/libx32", "/libo32",
];

/// `p` with a merged-`/usr` top-level directory read as its `/usr` one.
pub(crate) fn usr(p: &str) -> String {
    for top in MERGED {
        if p == top || p.strip_prefix(top).is_some_and(|r| r.starts_with('/')) {
            return format!("/usr{p}");
        }
    }
    p.to_owned()
}

/// One file list a package could have when a candidate is unpacked: an
/// installed instance's (dpkg's database), or a candidate's (its archive;
/// the set's unpack order is not fixed), each path read through [`usr`],
/// `/.` dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Listed {
    pub package: String,
    pub paths: Vec<String>,
}

impl Listed {
    pub(crate) fn new(package: &str, paths: impl IntoIterator<Item = String>) -> Listed {
        let mut paths: Vec<String> = paths
            .into_iter()
            .filter(|p| p != "/.")
            .map(|p| usr(&p))
            .collect();
        paths.sort();
        paths.dedup();
        Listed {
            package: package.to_owned(),
            paths,
        }
    }
}

/// The disappearance scan (review P165-C1, C2; **designer's calls**),
/// over `candidates`, each candidate's archive, `installed`, the list of
/// each instance whose files are on disk, and `kept`, the list of each
/// with configuration files only: the first package one of whose
/// possible lists a candidate `A` would make disappear. The **targets**
/// are the lists of `candidates` and `installed`: for each candidate `A`
/// and each such list of a package `B` named otherwise than `A`, not
/// empty, `B` disappears if every path of the list is taken from it, that
/// is, `A` ships it, or a package named neither `A` nor `B` lists it too.
/// The **evidence** of that third package is every list: `kept` too
/// (review P166-C1: dpkg loads a configuration-files package's list, and
/// counts it as a third package), though such a package never
/// disappears itself.
///
/// That is dpkg's scan as we read it (`pkg_disappear_others` and
/// `filesavespackage`): a path the new archive holds does not save its
/// package, nor does one a third package also lists (dpkg's comment: "in
/// case it's a directory which is shared by many packages"). The second
/// clause makes this a superset of "every path is in the new archive":
/// it can only refuse more. Left out, each also refusing more: dpkg
/// keeps a package that another still depends on, and one whose path is
/// diverted by either; and a Multi-Arch: same sibling is not a third
/// package here only because it shares the name.
pub(crate) fn disappearing(
    candidates: &[Listed],
    installed: &[Listed],
    kept: &[Listed],
) -> Option<String> {
    let mut owners: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for l in candidates.iter().chain(installed).chain(kept) {
        for p in &l.paths {
            owners.entry(p).or_default().insert(&l.package);
        }
    }
    for a in candidates {
        let shipped: BTreeSet<&str> = a.paths.iter().map(String::as_str).collect();
        for b in candidates.iter().chain(installed) {
            if b.package == a.package || b.paths.is_empty() {
                continue;
            }
            let taken = |p: &String| {
                shipped.contains(p.as_str())
                    || owners
                        .get(p.as_str())
                        .is_some_and(|o| o.iter().any(|n| *n != a.package && *n != b.package))
            };
            if b.paths.iter().all(taken) {
                return Some(b.package.clone());
            }
        }
    }
    None
}

/// The installed lists `listed` (packages whose files are on disk) and
/// `kept` (configuration files only) split into disappearance targets and
/// evidence only: `removing`, the restore's named removals (PLAN Task 27
/// Part D1), move from the targets to the evidence.
pub(crate) fn targets_and_evidence(
    listed: Vec<Listed>,
    mut kept: Vec<Listed>,
    removing: &BTreeSet<String>,
) -> (Vec<Listed>, Vec<Listed>) {
    let (removed, targets): (Vec<Listed>, Vec<Listed>) = listed
        .into_iter()
        .partition(|l| removing.contains(&l.package));
    kept.extend(removed);
    (targets, kept)
}

/// The unpack-time check (see the module). `effects` is the set; `debs`
/// each candidate's package and downloaded (or, for the apt `restore`,
/// kept) file, which the unit check has already found trusted, or the hook
/// has hashed.
///
/// `removing` (PLAN Task 27 Part D1) is the apt `restore`'s named removals,
/// the packages the run newly installed, which are effects without a
/// candidate (empty for every other verb, which refuses a removal before
/// this check). Being of the set, they are not outside it, so a
/// candidate's `Conflicts` or `Breaks` naming one is not refused; and they
/// are not disappearance targets, since they go in the same transaction,
/// but their lists stay evidence that a path is shared, as a package with
/// configuration files only does. A `Conflicts`, `Breaks` or
/// disappearance hit on any other package still refuses.
pub(crate) fn check(
    effects: &[Effect],
    debs: &[(&str, &str)],
    removing: &BTreeSet<String>,
) -> Result<(), (Fail, Option<String>)> {
    if debs.is_empty() {
        return Ok(());
    }
    checks::trusted(DPKG_DEB, Want::Executable, Refusal::InsecurePath).map_err(|f| (f, None))?;
    apt::trusted_dpkg()?;
    let set: BTreeSet<&str> = effects.iter().map(|e| e.package.as_str()).collect();
    let all = apt::statuses()?;
    let on_disk: Vec<&PackageStatus> = all
        .iter()
        .filter(|s| !b"cn".contains(&s.abbrev[1]))
        .collect();
    let outside: Vec<&PackageStatus> = on_disk
        .iter()
        .copied()
        .filter(|s| !set.contains(s.package.as_str()))
        .collect();
    for (_, path) in debs {
        let f = fields(path).map_err(|f| (f, None))?;
        for (rels, code) in [
            (&f.conflicts, Refusal::AptRemoval),
            (&f.breaks, Refusal::AptDeconfigure),
        ] {
            for r in rels {
                if let Some(b) = named(r, &outside, holds).map_err(|f| (f, None))? {
                    return Err((Fail::new(code), Some(b)));
                }
            }
        }
    }
    // Disappearance: every candidate's paths, every installed list.
    let mut candidates = Vec::new();
    let mut left = PATHS_CAP;
    for (package, path) in debs {
        let paths = udpkg::archive_paths(path, package, left).map_err(|u| (Fail::from(u), None))?;
        left = left.saturating_sub(paths.iter().map(String::len).sum());
        candidates.push(Listed::new(package, paths));
    }
    // Every instance dpkg holds a list for: on disk (the targets), then
    // with configuration files only (evidence only, review P166-C1).
    let instances = |kept: bool| {
        let mut v: Vec<String> = all
            .iter()
            .filter(|s| s.abbrev[1] != b'n' && (s.abbrev[1] == b'c') == kept)
            .map(|s| s.binary.clone())
            .collect();
        v.sort();
        v.dedup();
        v
    };
    let targets = instances(false);
    let binaries: Vec<String> = targets.iter().cloned().chain(instances(true)).collect();
    let lists = udpkg::all_own_files(&binaries, LISTS_CAP, LISTS_TIME).map_err(|e| {
        let code = match e {
            udpkg::ListsError::TooLarge => Refusal::UnitCheckLimit,
            udpkg::ListsError::Failed => Refusal::PackageQueryFailed,
        };
        (Fail::at(code, udpkg::DPKG_QUERY), None)
    })?;
    let mut listed: Vec<Listed> = binaries
        .iter()
        .zip(lists)
        .map(|(b, l)| Listed::new(package_of(b).unwrap_or(b), l))
        .collect();
    let kept = listed.split_off(targets.len());
    let (listed, kept) = targets_and_evidence(listed, kept, removing);
    match disappearing(&candidates, &listed, &kept) {
        Some(b) => Err((Fail::new(Refusal::AptRemoval), Some(b))),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel(name: &str, arch: Option<&str>, v: Option<(&str, &str)>) -> Relation {
        Relation {
            name: name.into(),
            arch: arch.map(Into::into),
            version: v.map(|(o, v)| (o.into(), v.into())),
        }
    }

    #[test]
    fn relation_fields_as_dpkg_writes_them() {
        assert_eq!(parse_relations(""), Some(vec![]));
        assert_eq!(
            parse_relations(
                "demo-old (<< 2.0-1), demo-tool:any, libdemo1:amd64 (>= 1:1.0), demo-x"
            ),
            Some(vec![
                rel("demo-old", None, Some(("<<", "2.0-1"))),
                rel("demo-tool", Some("any"), None),
                rel("libdemo1", Some("amd64"), Some((">=", "1:1.0"))),
                rel("demo-x", None, None),
            ])
        );
        for bad in [
            "demo-a | demo-b",
            "demo-a,demo-b",
            "demo-a,  demo-b",
            "demo-a (< 1.0)",
            "demo-a (<<1.0)",
            "demo-a (<< 1.0",
            "demo-a ()",
            "demo-a:",
            "demo-a:ANY",
            "Demo-a",
            "demo-a ",
            ", demo-a",
        ] {
            assert_eq!(parse_relations(bad), None, "{bad:?}");
        }
        let f = parse_fields(b"demo-tool (<< 2.0)\tdemo-mail\n").unwrap();
        assert_eq!(f.breaks, [rel("demo-tool", None, Some(("<<", "2.0")))]);
        assert_eq!(f.conflicts, [rel("demo-mail", None, None)]);
        assert_eq!(parse_fields(b"\t\n"), Some(Fields::default()));
        for bad in [&b"\t"[..], b"\n", b"\t\t\n", b"\xff\t\n"] {
            assert_eq!(parse_fields(bad), None, "{bad:?}");
        }
    }

    fn st(p: &str, v: &str, provides: &[&str]) -> PackageStatus {
        PackageStatus {
            package: p.into(),
            version: v.into(),
            abbrev: *b"ii ",
            pending: Vec::new(),
            awaited: Vec::new(),
            provides: provides.iter().map(|s| (*s).to_owned()).collect(),
            binary: p.into(),
            architecture: "amd64".into(),
        }
    }

    #[test]
    fn relations_name_outside_packages() {
        let tool = st("demo-tool", "1.0-1", &[]);
        let mta = st("demo-mta", "3", &["mail-demo"]);
        let outside = [&tool, &mta];
        let mut asked = Vec::new();
        let mut cmp = |a: &str, op: &str, b: &str| {
            asked.push(format!("{a} {op} {b}"));
            Ok(op == "<<")
        };
        // Unversioned: always.
        let r = rel("demo-tool", None, None);
        assert_eq!(named(&r, &outside, &mut cmp), Ok(Some("demo-tool".into())));
        // Versioned: as dpkg compares; an architecture qualifier ignored.
        let r = rel("demo-tool", Some("any"), Some(("<<", "2.0")));
        assert_eq!(named(&r, &outside, &mut cmp), Ok(Some("demo-tool".into())));
        let r = rel("demo-tool", None, Some((">=", "2.0")));
        assert_eq!(named(&r, &outside, &mut cmp), Ok(None));
        // A provided name, whatever the version asked for.
        let r = rel("mail-demo", None, Some((">=", "9")));
        assert_eq!(named(&r, &outside, &mut cmp), Ok(Some("demo-mta".into())));
        // Nothing installed by that name.
        assert_eq!(
            named(&rel("demo-none", None, None), &outside, &mut cmp),
            Ok(None)
        );
        assert_eq!(asked, ["1.0-1 << 2.0", "1.0-1 >= 2.0"]);
        // A failed comparison refuses.
        let r = rel("demo-tool", None, Some(("=", "1.0-1")));
        let failed = named(&r, &outside, |_, _, _| {
            Err(Fail::new(Refusal::PackageQueryFailed))
        });
        assert!(failed.is_err());
    }

    #[test]
    fn merged_usr_paths() {
        assert_eq!(usr("/bin/demo"), "/usr/bin/demo");
        assert_eq!(usr("/lib/systemd/system/x"), "/usr/lib/systemd/system/x");
        assert_eq!(usr("/lib64"), "/usr/lib64");
        assert_eq!(usr("/library/x"), "/library/x");
        assert_eq!(usr("/usr/bin/demo"), "/usr/bin/demo");
        assert_eq!(usr("/etc/demo"), "/etc/demo");
    }

    fn l(package: &str, paths: &[&str]) -> Listed {
        Listed::new(package, paths.iter().map(|p| (*p).to_owned()))
    }

    /// What every host has: the shared directories, owned elsewhere.
    fn base() -> Listed {
        l(
            "demo-base",
            &[
                "/.",
                "/usr",
                "/usr/bin",
                "/usr/lib",
                "/usr/share",
                "/usr/share/doc",
            ],
        )
    }

    /// Review P165: ordinary transactions do not trip the scan.
    #[test]
    fn ordinary_upgrades_make_nothing_disappear() {
        // A package upgraded alone: its own installed list, wholly covered,
        // is the same name.
        let svc = [
            "/.",
            "/usr",
            "/usr/bin",
            "/usr/bin/demo",
            "/usr/share/doc/demo-svc",
            "/usr/share/doc/demo-svc/copyright",
        ];
        assert_eq!(
            disappearing(&[l("demo-svc", &svc)], &[base(), l("demo-svc", &svc)], &[]),
            None
        );
        // A transitional package: its candidate ships only
        // `/usr/share/doc/demo-old` beside the real package, which takes
        // over its program.
        let old_installed = l(
            "demo-old",
            &[
                "/.",
                "/usr/bin/demo-old",
                "/usr/share/doc/demo-old",
                "/usr/share/doc/demo-old/copyright",
            ],
        );
        let old_candidate = l(
            "demo-old",
            &[
                "/.",
                "/usr",
                "/usr/share",
                "/usr/share/doc",
                "/usr/share/doc/demo-old",
            ],
        );
        let new_candidate = l(
            "demo-new",
            &[
                "/.",
                "/usr",
                "/usr/bin",
                "/usr/bin/demo-old",
                "/usr/share/doc/demo-new",
                "/usr/share/doc/demo-new/copyright",
            ],
        );
        assert_eq!(
            disappearing(
                &[new_candidate, old_candidate],
                &[base(), old_installed],
                &[]
            ),
            None
        );
        // Two library versions sharing only directories.
        let lib1 = l(
            "libdemo1",
            &[
                "/.",
                "/usr",
                "/usr/lib",
                "/usr/lib/libdemo.so.1",
                "/usr/share/doc/libdemo1",
            ],
        );
        let lib2 = l(
            "libdemo2",
            &[
                "/.",
                "/usr",
                "/usr/lib",
                "/usr/lib/libdemo.so.2",
                "/usr/share/doc/libdemo2",
            ],
        );
        assert_eq!(disappearing(&[lib2], &[base(), lib1], &[]), None);
    }

    /// Review P165-C1, C2: what does disappear.
    #[test]
    fn covered_lists_disappear() {
        let a = l(
            "demo-a",
            &[
                "/.",
                "/usr",
                "/usr/share",
                "/usr/share/demo-dirs",
                "/usr/bin/demo",
            ],
        );
        // Directories only, no `Replaces` asked for.
        let dirs = l("demo-dirs", &["/.", "/usr/share/demo-dirs"]);
        assert_eq!(
            disappearing(std::slice::from_ref(&a), &[base(), dirs], &[]),
            Some("demo-dirs".into())
        );
        // Directories another package also lists: taken from it too.
        let shared = l("demo-shared", &["/.", "/usr/share", "/usr/lib"]);
        assert_eq!(
            disappearing(std::slice::from_ref(&a), &[base(), shared], &[]),
            Some("demo-shared".into())
        );
        // A file overwritten, whatever allowed it; through merged `/usr`.
        let old = l("demo-old", &["/.", "/bin/demo"]);
        assert_eq!(
            disappearing(std::slice::from_ref(&a), &[base(), old], &[]),
            Some("demo-old".into())
        );
        // One of the set: its installed list, or its candidate's, covered
        // by another candidate.
        let b_installed = l("demo-b", &["/.", "/usr/bin/demo"]);
        let b_candidate = l("demo-b", &["/.", "/usr/share/demo-b/data"]);
        assert_eq!(
            disappearing(
                &[a.clone(), b_candidate.clone()],
                &[base(), b_installed.clone()],
                &[]
            ),
            Some("demo-b".into())
        );
        let a2 = l("demo-a", &["/.", "/usr/share/demo-b/data"]);
        let b_kept = l("demo-b", &["/.", "/usr/bin/demo-b"]);
        assert_eq!(
            disappearing(&[a2, b_candidate], &[base(), b_kept], &[]),
            Some("demo-b".into())
        );
        // A partial overlap, an empty or `/.`-only list, and the same name
        // do not.
        let partial = l("demo-old", &["/.", "/usr/bin/demo", "/usr/bin/demo-notes"]);
        let empty = l("demo-empty", &["/."]);
        let same = l("demo-a", &["/.", "/usr/bin/demo"]);
        assert_eq!(
            disappearing(&[a], &[base(), partial, empty, same], &[]),
            None
        );
    }

    /// Review P166-C1: a package with configuration files only is
    /// evidence that a path is shared, though it never disappears itself.
    /// Its `/etc/demo` takes the last path from the directories-only
    /// `demo-b`; without it, `/etc/demo` saves `demo-b`.
    #[test]
    fn configuration_files_packages_are_evidence_not_targets() {
        let a = l("demo-a", &["/.", "/usr", "/usr/bin", "/usr/bin/demo-a"]);
        let b = l("demo-b", &["/.", "/usr", "/usr/share", "/etc/demo"]);
        let c = l("demo-c", &["/.", "/etc/demo", "/etc/demo/settings.conf"]);
        assert_eq!(
            disappearing(
                std::slice::from_ref(&a),
                &[base(), b.clone()],
                std::slice::from_ref(&c)
            ),
            Some("demo-b".into())
        );
        assert_eq!(
            disappearing(std::slice::from_ref(&a), &[base(), b], &[]),
            None
        );
        // Wholly covered itself, it is still no target.
        let shipped = l("demo-a", &["/.", "/etc/demo", "/etc/demo/settings.conf"]);
        assert_eq!(disappearing(&[shipped], &[base()], &[c]), None);
    }

    #[test]
    fn listed_paths_are_normalised() {
        let x = l("demo-x", &["/.", "/lib/demo", "/usr/lib/demo", "/etc/demo"]);
        assert_eq!(x.paths, ["/etc/demo", "/usr/lib/demo"]);
    }

    /// PLAN Task 27 Part D1: a package the restore removes is no target,
    /// but its list is still evidence; every other package is still a
    /// target.
    #[test]
    fn named_removals_are_evidence_not_targets() {
        let l = |p: &str, paths: &[&str]| Listed::new(p, paths.iter().map(|x| (*x).to_owned()));
        // The kept 1.0 of `demo-a` takes back every path `demo-a-data`
        // (new in the run) holds.
        let cand = [l("demo-a", &["/usr", "/usr/share/demo-a/data"])];
        let installed = vec![
            l("demo-a-data", &["/usr", "/usr/share/demo-a/data"]),
            l("demo-b", &["/usr", "/usr/share/demo-b"]),
        ];
        let removing: BTreeSet<String> = ["demo-a-data".to_owned()].into();
        assert_eq!(
            disappearing(&cand, &installed, &[]),
            Some("demo-a-data".into())
        );
        let (targets, evidence) = targets_and_evidence(installed.clone(), Vec::new(), &removing);
        assert_eq!(disappearing(&cand, &targets, &evidence), None);
        assert_eq!(evidence[0].package, "demo-a-data");
        // Another package wholly covered still refuses, the removed one's
        // list counting as a third package's.
        let installed = vec![
            l("demo-a-data", &["/usr", "/usr/share/demo-b"]),
            l("demo-b", &["/usr", "/usr/share/demo-b"]),
        ];
        let (targets, evidence) = targets_and_evidence(installed, Vec::new(), &removing);
        assert_eq!(
            disappearing(&[l("demo-a", &["/usr"])], &targets, &evidence),
            Some("demo-b".into())
        );
    }

    #[test]
    fn dpkg_deb_1_22_relation_fields() {
        use crate::real_dpkg as real;
        if !real::have(&real::DPKG_FAMILY) {
            return;
        }
        let t = real::Tree::new();
        let show = |control: &str| {
            let deb = t.deb(&real::Deb {
                name: "demo-r",
                version: "1:1.0~rc1-1",
                arch: "all",
                control,
                ..real::Deb::default()
            });
            std::process::Command::new(DPKG_DEB)
                .args(["--show", FIELDS_FORMAT, &deb])
                .output()
                .unwrap()
                .stdout
        };
        let out = show(
            "Breaks: demo-a (<< 0.5), demo-b:any (<=1), demo-c\nConflicts: demo-d (= 1:2-3),demo-e:i386\n",
        );
        let f = parse_fields(&out).unwrap_or_else(|| panic!("{out:?}"));
        let rel = |n: &str, a: Option<&str>, v: Option<(&str, &str)>| Relation {
            name: n.to_owned(),
            arch: a.map(str::to_owned),
            version: v.map(|(o, v)| (o.to_owned(), v.to_owned())),
        };
        assert_eq!(
            f.breaks,
            [
                rel("demo-a", None, Some(("<<", "0.5"))),
                rel("demo-b", Some("any"), Some(("<=", "1"))),
                rel("demo-c", None, None),
            ]
        );
        assert_eq!(
            f.conflicts,
            [
                rel("demo-d", None, Some(("=", "1:2-3"))),
                rel("demo-e", Some("i386"), None),
            ]
        );
        assert_eq!(parse_fields(&show("")), Some(Fields::default()));
    }
}
