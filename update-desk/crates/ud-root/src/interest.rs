//! dpkg's trigger interest database (review P163-C1; DESIGN 14.4 *As built
//! (Part C2a)*, *Deferred, checked trigger processing*).
//!
//! **Why it bounds execution.** `--no-triggers` defers trigger
//! processing, but dpkg still processes triggers ahead of time to make a
//! triggers-awaited (`W`) package usable for a package that depends or
//! pre-depends on it (`/usr/share/doc/dpkg/spec/triggers.txt`, *Details -
//! Overview table*: `W` does not satisfy Depends, `t` does; deb-triggers(5):
//! the `-noawait` variants "avoid an early trigger processing run"). It
//! processes the triggers that package awaits, so the consumers it can run
//! are the packages a `W` package awaits; and an activation makes its
//! package await a consumer only if the consumer's interest is of the
//! await kind: `interest-noawait` sets every activation "into noawait
//! mode, regardless of the awaiting mode requested" (deb-triggers(5)). So
//! the installed packages whose **trigger** scripts dpkg can run outside
//! the named rounds are those holding an **await interest**, which this
//! module reads. That is one way among several dpkg can run a script of a
//! package outside the set; DESIGN 14.4 (*What dpkg can run, and how each
//! is bounded*, review P164) lists them all, and [`crate::unpack`] bounds
//! the unpack-time ones.
//!
//! **The database** (triggers.txt, *INTERNALS*): `/var/lib/dpkg/triggers/`
//! holds `File`, lines `<path> <package>[/noawait]`, the file trigger
//! interests; one file per explicit trigger name, lines
//! `<package>[/noawait]`; `Lock`, the trigger lock (not read); and
//! `Unincorp`, activations `dpkg-trigger` recorded that dpkg has not yet
//! incorporated into its status database. `<package>` may carry
//! `:<arch>`, and dpkg's reader also takes `/await` for the await kind.

use std::collections::BTreeSet;
use std::os::unix::fs::MetadataExt;

use ud_root_proto::Refusal;

use crate::Fail;
use crate::apt::{PackageStatus, package_of, trigger_name_ok};
use crate::checks::{self, Want};

/// dpkg's trigger interest database.
pub(crate) const TRIGGERS_DIR: &str = "/var/lib/dpkg/triggers";

/// Bounds (**designer's calls**): entries in the directory, one file's
/// size, and all files' together.
const MAX_ENTRIES: usize = 4096;
const MAX_FILE: u64 = 1 << 20;
const MAX_TOTAL: u64 = 16 << 20;

fn unreadable(path: &str) -> Fail {
    Fail::at(Refusal::TriggerInterestsUnreadable, path)
}

/// One interest line's package part: `<pkg>[:<arch>][/noawait|/await]`;
/// the package and whether the interest is of the await kind.
fn interested(s: &str) -> Option<(&str, bool)> {
    let (p, awaits) = match s.split_once('/') {
        Some((p, "noawait")) => (p, false),
        Some((p, "await")) => (p, true),
        Some(_) => return None,
        None => (s, true),
    };
    Some((package_of(p)?, awaits))
}

/// The lines of one interest file, each ended by a newline, none empty.
fn lines(body: &[u8]) -> Option<Vec<&str>> {
    let text = std::str::from_utf8(body).ok()?;
    if text.is_empty() {
        return Some(Vec::new());
    }
    let lines: Vec<&str> = text.strip_suffix('\n')?.split('\n').collect();
    lines.iter().all(|l| !l.is_empty()).then_some(lines)
}

/// The packages `body` names with an await interest: `File`'s lines are
/// `<path> <interest>`, a trigger file's `<interest>`.
pub(crate) fn parse_interests(body: &[u8], file_triggers: bool) -> Option<BTreeSet<String>> {
    let mut set = BTreeSet::new();
    for l in lines(body)? {
        let who = if file_triggers {
            let (path, who) = l.split_once(' ')?;
            if !path.starts_with('/') || !trigger_name_ok(path) {
                return None;
            }
            who
        } else {
            l
        };
        let (p, awaits) = interested(who)?;
        if awaits {
            set.insert(p.to_owned());
        }
    }
    Some(set)
}

/// Every package with an await interest in some trigger (**designer's
/// call**: strictly read, fail-closed). The directory must be root's and
/// writable by no one else, under root-owned directories; every entry a
/// root-owned regular file no group or other can write, not a link;
/// `Unincorp` present and empty; `File` and every other file (a trigger's
/// name, as dpkg allows one, not starting with `.`) within the grammar;
/// at most 4096 entries, 1 MiB a file and 16 MiB in all. Anything else is
/// `trigger_interests_unreadable`, naming the file.
pub(crate) fn await_interests() -> Result<BTreeSet<String>, Fail> {
    checks::trusted(
        TRIGGERS_DIR,
        Want::RootDir,
        Refusal::TriggerInterestsUnreadable,
    )?;
    let rd = std::fs::read_dir(TRIGGERS_DIR).map_err(|_| unreadable(TRIGGERS_DIR))?;
    let mut set = BTreeSet::new();
    let mut total: u64 = 0;
    let mut unincorp = false;
    for (n, e) in rd.enumerate() {
        if n >= MAX_ENTRIES {
            return Err(unreadable(TRIGGERS_DIR));
        }
        let e = e.map_err(|_| unreadable(TRIGGERS_DIR))?;
        let name = e
            .file_name()
            .into_string()
            .map_err(|_| unreadable(TRIGGERS_DIR))?;
        let path = format!("{TRIGGERS_DIR}/{name}");
        let m = std::fs::symlink_metadata(&path).map_err(|_| unreadable(&path))?;
        if !m.file_type().is_file() || m.uid() != 0 || m.mode() & 0o022 != 0 {
            return Err(unreadable(&path));
        }
        match name.as_str() {
            "Lock" => continue,
            "Unincorp" => {
                if m.len() != 0 {
                    return Err(unreadable(&path));
                }
                unincorp = true;
                continue;
            }
            "File" => {}
            n if trigger_name_ok(n) && !n.contains('/') && !n.starts_with('.') => {}
            _ => return Err(unreadable(&path)),
        }
        total = total.saturating_add(m.len());
        if m.len() > MAX_FILE || total > MAX_TOTAL {
            return Err(unreadable(&path));
        }
        let body = checks::open_regular(&path)
            .and_then(|f| checks::read_capped(f, MAX_FILE))
            .ok()
            .flatten()
            .ok_or_else(|| unreadable(&path))?;
        let found = parse_interests(&body, name == "File").ok_or_else(|| unreadable(&path))?;
        set.extend(found);
    }
    // Without `Unincorp`, dpkg would take itself to be running with
    // triggers for the first time and make every interest pending
    // (triggers.txt, *Processing - Transitional*).
    if !unincorp {
        return Err(unreadable(&format!("{TRIGGERS_DIR}/Unincorp")));
    }
    Ok(set)
}

/// `package`'s version if dpkg has its files on disk (any state but
/// configuration files only or not installed): dpkg activates triggers
/// only for those. One package at two versions refuses as
/// `dpkg_pending_work`, naming it.
pub(crate) fn on_disk(
    all: &[PackageStatus],
    package: &str,
) -> Result<Option<String>, (Fail, Option<String>)> {
    let mut found: Option<&str> = None;
    for s in all
        .iter()
        .filter(|s| s.package == package && !b"cn".contains(&s.abbrev[1]))
    {
        if s.version.is_empty() || found.is_some_and(|v| v != s.version) {
            return Err((
                Fail::new(Refusal::DpkgPendingWork),
                Some(package.to_owned()),
            ));
        }
        found = Some(&s.version);
    }
    Ok(found.map(str::to_owned))
}

/// Every await-interest package on disk, at its version, judged by
/// `judged`; the first that is not is `apt_transaction_mismatch`, naming
/// it (review P163-C1: the interest database read again under apt's lock,
/// right before `dpkg --configure -a` and after every dpkg run of ours).
pub(crate) fn all_judged(
    judged: impl Fn(&str, &str) -> bool,
) -> Result<(), (Fail, Option<String>)> {
    let all = crate::apt::statuses()?;
    judged_awaiting(&all, judged).map(|_| ())
}

/// The interest database read again, against dpkg's database `all`:
/// every await-interest package on disk in `all`, which must be judged
/// at the version it is at there (`judged`; the first that is not is
/// `apt_transaction_mismatch`, naming it). Returns them (review P165-C3:
/// the packages an outside package's awaited list may grow by, a consumer
/// the transaction installed or upgraded with a new interest included).
pub(crate) fn judged_awaiting(
    all: &[PackageStatus],
    judged: impl Fn(&str, &str) -> bool,
) -> Result<BTreeSet<String>, (Fail, Option<String>)> {
    let names = await_interests().map_err(|f| (f, None))?;
    current(&names, all, judged)
}

/// [`judged_awaiting`] for interest names already read.
pub(crate) fn current(
    names: &BTreeSet<String>,
    all: &[PackageStatus],
    judged: impl Fn(&str, &str) -> bool,
) -> Result<BTreeSet<String>, (Fail, Option<String>)> {
    let mut out = BTreeSet::new();
    for p in names {
        if let Some(v) = on_disk(all, p)? {
            if !judged(p, &v) {
                return Err((Fail::new(Refusal::AptTransactionMismatch), Some(p.clone())));
            }
            out.insert(p.clone());
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(v: &[&str]) -> Option<BTreeSet<String>> {
        Some(v.iter().map(|s| (*s).to_owned()).collect())
    }

    #[test]
    fn interest_lines() {
        // A trigger's file: bare and `/await` are the await kind.
        assert_eq!(
            parse_interests(
                b"demo-a\ndemo-b/noawait\ndemo-c:amd64\ndemo-d/await\n",
                false
            ),
            set(&["demo-a", "demo-c", "demo-d"])
        );
        assert_eq!(parse_interests(b"", false), set(&[]));
        // `File`: a path, one space, the interest.
        assert_eq!(
            parse_interests(
                b"/usr/lib/demo demo-a/noawait\n/usr/share/demo demo-b\n",
                true
            ),
            set(&["demo-b"])
        );
        let bad: [(&[u8], bool); 11] = [
            (b"demo-a", false),
            (b"demo-a\n\n", false),
            (b"demo-a/later\n", false),
            (b"Demo\n", false),
            (b"demo-a \n", false),
            (b"demo-a:\n", false),
            (b"usr/lib/demo demo-a\n", true),
            (b"/usr/lib/demo\n", true),
            (b"/usr/lib/demo  demo-a\n", true),
            (b"/usr/lib/demo demo-a extra\n", true),
            (b"\xff\n", false),
        ];
        for (b, file) in bad {
            assert_eq!(parse_interests(b, file), None, "{b:?}");
        }
    }

    #[test]
    fn versions_on_disk() {
        let st = |p: &str, v: &str, a: &str| PackageStatus {
            package: p.into(),
            version: v.into(),
            abbrev: a.as_bytes().try_into().unwrap(),
            pending: Vec::new(),
            awaited: Vec::new(),
            provides: Vec::new(),
            binary: p.into(),
            architecture: "amd64".into(),
        };
        let all = [
            st("demo-a", "1.0", "ii "),
            st("demo-b", "0.9", "rc "),
            st("demo-c", "2", "iW "),
            st("demo-c", "2", "iW "),
            st("demo-d", "1", "ii "),
            st("demo-d", "2", "ii "),
        ];
        assert_eq!(on_disk(&all, "demo-a").ok(), Some(Some("1.0".into())));
        assert_eq!(on_disk(&all, "demo-b").ok(), Some(None));
        assert_eq!(on_disk(&all, "demo-x").ok(), Some(None));
        assert_eq!(on_disk(&all, "demo-c").ok(), Some(Some("2".into())));
        assert!(on_disk(&all, "demo-d").is_err());
    }

    /// Review P165-C3: the await-interest packages as they are now, each
    /// at a judged version: a consumer the transaction installed (judged
    /// at its candidate) counts; one at a version nobody judged refuses,
    /// naming it; one not on disk does not count.
    #[test]
    fn current_await_interest_packages() {
        let st = |p: &str, v: &str| PackageStatus {
            package: p.into(),
            version: v.into(),
            abbrev: *b"ii ",
            pending: Vec::new(),
            awaited: Vec::new(),
            provides: Vec::new(),
            binary: p.into(),
            architecture: "amd64".into(),
        };
        let all = [
            st("demo-new", "1.0"),
            st("demo-up", "2.0"),
            st("demo-x", "1.0"),
        ];
        let judged = |p: &str, v: &str| matches!((p, v), ("demo-new", "1.0") | ("demo-up", "2.0"));
        let names = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<BTreeSet<_>>();
        assert_eq!(
            current(&names(&["demo-new", "demo-up", "demo-gone"]), &all, judged).ok(),
            Some(names(&["demo-new", "demo-up"]))
        );
        let Err((f, p)) = current(&names(&["demo-new", "demo-x"]), &all, judged) else {
            panic!("demo-x is not judged");
        };
        assert_eq!(f.code, Refusal::AptTransactionMismatch);
        assert_eq!(p.as_deref(), Some("demo-x"));
    }
}
