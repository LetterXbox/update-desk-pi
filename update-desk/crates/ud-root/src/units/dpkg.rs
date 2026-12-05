//! What the unit check reads from dpkg, through its two fixed programs,
//! neither of which runs package code: `dpkg-query` for the installed
//! versions (status, file list, `md5sums`) and `dpkg-deb` for the
//! downloaded ones (identity, and the file system archive streamed into
//! [`super::tar`]).

use std::io::{BufRead, BufReader, Read};
use std::time::Duration;

use ud_root_proto::Refusal;
use ud_root_proto::grammar::{deb_package_ok, deb_version_ok};

use super::run::{self, RunError};
use super::tar::{self, Entry, Keep, Kind, Limits};
use super::{Source, UnitRefusal};

/// Fixed executables (**designer's call**; one path each in the release
/// build, which Part E's install page lists).
pub(crate) const DPKG_QUERY: &str = "/usr/bin/dpkg-query";
pub(crate) const DPKG_DEB: &str = "/usr/bin/dpkg-deb";

/// Bounds (**designer's calls**): a file list or `md5sums` of at most
/// 64 MiB within 60 s; a package archive as [`Limits::DEB`] within 300 s.
const LIST_CAP: u64 = 64 << 20;
const QUERY_TIME: Duration = Duration::from_secs(60);
const DEB_TIME: Duration = Duration::from_secs(300);

fn query_failed(package: &str) -> UnitRefusal {
    UnitRefusal::new(
        Refusal::PackageQueryFailed,
        None,
        Source::Package(package.to_owned()),
    )
}

/// A package as dpkg knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Status {
    pub version: String,
    /// `db:Status-Abbrev`: desired, status and error flags.
    pub abbrev: [u8; 3],
    /// Empty where dpkg records none.
    pub architecture: String,
}

impl Status {
    /// Its files are unpacked (installed, unpacked, half-configured,
    /// half-installed, or awaiting or pending triggers): its version is
    /// the installed one.
    pub fn installed(&self) -> bool {
        b"iUFHWt".contains(&self.abbrev[1])
    }

    /// dpkg may list files for it (anything but *not installed*; a package
    /// removed with its configuration files kept still has those).
    pub fn has_files(&self) -> bool {
        self.abbrev[1] != b'n'
    }
}

pub(crate) const STATUS_FORMAT: &str =
    "--showformat=${Package}\\t${Version}\\t${db:Status-Abbrev}\\t${Architecture}\\n";

/// `dpkg-query --show` for `package`: `None` if dpkg does not know it.
pub(crate) fn status(package: &str) -> Result<Option<Status>, UnitRefusal> {
    let args = vec![
        "--show".to_owned(),
        STATUS_FORMAT.to_owned(),
        package.to_owned(),
    ];
    let (st, out) =
        run::capture(DPKG_QUERY, &args, 4096, QUERY_TIME).map_err(|_| query_failed(package))?;
    // An unknown package: exit 1 and nothing on standard output.
    if st.code() == Some(1) && out.is_empty() {
        return Ok(None);
    }
    if !st.success() {
        return Err(query_failed(package));
    }
    let text = std::str::from_utf8(&out).map_err(|_| query_failed(package))?;
    let line = text.strip_suffix('\n').unwrap_or(text);
    let parts: Vec<&str> = line.split('\t').collect();
    let [p, v, a, arch] = parts[..] else {
        return Err(query_failed(package));
    };
    let ab = a.as_bytes();
    let ok = p == package
        && (v.is_empty() || deb_version_ok(v))
        && ab.len() == 3
        && b"uihrp".contains(&ab[0])
        && b"ncHUFWti".contains(&ab[1])
        && b" R".contains(&ab[2])
        && (arch.is_empty() || crate::apt::arch_ok(arch));
    if !ok {
        return Err(query_failed(package));
    }
    Ok(Some(Status {
        version: v.to_owned(),
        abbrev: [ab[0], ab[1], ab[2]],
        architecture: arch.to_owned(),
    }))
}

/// `dpkg-query --listfiles`: the package's paths for which `keep` holds,
/// diversion targets included. Lines are read as dpkg writes them; any
/// other refuses.
pub(crate) fn list_files(
    package: &str,
    keep: impl Fn(&str) -> bool + Send + 'static,
) -> Result<Vec<String>, UnitRefusal> {
    listed(package, true, keep)
}

/// Ownership evidence for the narrow vendor-link exemption. Both ends of
/// a diversion are excluded, even if the original path is listed normally.
#[derive(Default)]
pub(crate) struct OwnFiles {
    pub paths: Vec<String>,
    pub diverted: Vec<String>,
}

pub(crate) fn own_files(package: &str) -> Result<OwnFiles, UnitRefusal> {
    let args = vec!["--listfiles".to_owned(), package.to_owned()];
    let (st, out) = run::capture(DPKG_QUERY, &args, LIST_CAP as usize, QUERY_TIME)
        .map_err(|_| query_failed(package))?;
    if !st.success() {
        return Err(query_failed(package));
    }
    let text = std::str::from_utf8(&out).map_err(|_| query_failed(package))?;
    parse_own_files(text, package).map_err(|()| query_failed(package))
}

fn parse_own_files(text: &str, package: &str) -> Result<OwnFiles, ()> {
    let mut out = OwnFiles::default();
    let mut original = None;
    if !text.is_empty() && !text.ends_with('\n') {
        return Err(());
    }
    for line in text.split_terminator('\n') {
        let path = list_line(line, package, true)?;
        if line.starts_with('/') {
            let path = path.ok_or(())?;
            out.paths.push(path.to_owned());
            original = Some(path);
        } else if let Some(destination) = path {
            // dpkg writes an annotation immediately after the original path.
            // Do not turn either the original or destination into ownership.
            out.diverted.push(original.take().ok_or(())?.to_owned());
            out.diverted.push(destination.to_owned());
        } else {
            original = None;
        }
    }
    Ok(out)
}

/// One record of dpkg's diversion database: `from` is installed at `to`,
/// for every package but `package` (`None`: a local diversion, for every
/// package). Paths with repeated slashes collapsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Diversion {
    pub from: String,
    pub to: String,
    pub package: Option<String>,
}

impl Diversion {
    /// Whether it moves `package`'s file at `path` (dpkg compares the
    /// paths as written; merged `/usr`'s spellings count as one, which is
    /// only stricter).
    pub(crate) fn moves(&self, package: &str, path: &str) -> bool {
        self.package.as_deref() != Some(package) && same_path(&self.from, path)
    }
}

/// `a` and `b` are one path, as written or through merged `/usr`'s
/// spellings.
pub(crate) fn same_path(a: &str, b: &str) -> bool {
    a == b || crate::unpack::usr(a) == crate::unpack::usr(b)
}

/// `p` with repeated slashes collapsed.
fn collapse(p: &str) -> String {
    format!(
        "/{}",
        p.split('/')
            .filter(|c| !c.is_empty())
            .collect::<Vec<_>>()
            .join("/")
    )
}

/// dpkg's diversion database, read as root (a regular file, not followed,
/// at most [`LIST_CAP`] bytes), refusing malformed or unreadable evidence.
/// No database, no diversions.
pub(crate) fn diversions() -> Result<Vec<Diversion>, UnitRefusal> {
    let bad = || query_failed(super::SYSTEMD_PACKAGE);
    let file = match crate::checks::open_regular("/var/lib/dpkg/diversions") {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(bad()),
    };
    let bytes = crate::checks::read_capped(file, LIST_CAP)
        .map_err(|_| bad())?
        .ok_or_else(bad)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| bad())?;
    if !text.is_empty() && !text.ends_with('\n') {
        return Err(bad());
    }
    let lines: Vec<_> = text.split_terminator('\n').collect();
    let (records, remainder) = lines.as_chunks::<3>();
    if !remainder.is_empty() {
        return Err(bad());
    }
    let mut out = Vec::new();
    for record in records {
        if record[2] != ":" && !deb_package_ok(record[2]) {
            return Err(bad());
        }
        for p in &record[..2] {
            if !p.starts_with('/')
                || p.chars().any(char::is_control)
                || p.split('/').any(|c| c == "." || c == "..")
            {
                return Err(bad());
            }
        }
        out.push(Diversion {
            // dpkg's path may use repeated slashes: compare full paths.
            from: collapse(record[0]),
            to: collapse(record[1]),
            package: (record[2] != ":").then(|| record[2].to_owned()),
        });
    }
    Ok(out)
}

/// Candidate paths need not occur in the installed file list. Consult
/// dpkg's diversion database too, refusing malformed or unreadable evidence.
pub(crate) fn diverted_paths() -> Result<Vec<String>, UnitRefusal> {
    Ok(diversions()?
        .into_iter()
        .flat_map(|d| [d.from, d.to])
        .collect())
}

/// A conffile path as a list names it: absolute, no control character, no
/// `.` or `..`; repeated slashes collapsed.
fn conffile_path(p: &str) -> Option<String> {
    (p.starts_with('/')
        && !p.chars().any(char::is_control)
        && !p.split('/').any(|c| c == "." || c == ".."))
    .then(|| collapse(p))
}

/// The `conffiles` control file's paths: one per line, optionally after a
/// flag (`remove-on-upgrade /etc/x`). `None` if malformed.
pub(crate) fn parse_conffiles(text: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            continue;
        }
        let path = if line.starts_with('/') {
            line
        } else {
            let (flag, path) = line.split_once(' ')?;
            if flag.is_empty() || !flag.bytes().all(|b| b.is_ascii_lowercase() || b == b'-') {
                return None;
            }
            path
        };
        out.push(conffile_path(path)?);
    }
    Some(out)
}

/// The installed instance's conffiles, as dpkg knows them
/// (`${Conffiles}`: each line a path, its hash and any flags).
pub(crate) fn installed_conffiles(package: &str) -> Result<Vec<String>, UnitRefusal> {
    let args = vec![
        "--show".to_owned(),
        "--showformat=${Conffiles}\\n".to_owned(),
        package.to_owned(),
    ];
    let (st, out) = run::capture(DPKG_QUERY, &args, LIST_CAP as usize, QUERY_TIME)
        .map_err(|_| query_failed(package))?;
    if !st.success() {
        return Err(query_failed(package));
    }
    let text = std::str::from_utf8(&out).map_err(|_| query_failed(package))?;
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| conffile_record(l).ok_or_else(|| query_failed(package)))
        .collect()
}

/// The flags dpkg writes after a conffile record's hash.
const CONFFILE_FLAGS: [&str; 2] = ["obsolete", "remove-on-upgrade"];

/// The path of one `${Conffiles}` record, ` <path> <hash>[ <flag>]…`,
/// read from the right (review P249's note): the flags, then the hash (32
/// hex digits, or `newconffile`) come off, and the path, which may hold
/// spaces, is the rest. `None` if malformed.
pub(crate) fn conffile_record(line: &str) -> Option<String> {
    let mut rest = line.strip_prefix(' ').unwrap_or(line);
    while let Some((head, flag)) = rest.rsplit_once(' ')
        && CONFFILE_FLAGS.contains(&flag)
    {
        rest = head;
    }
    let (path, hash) = rest.rsplit_once(' ')?;
    let hash_ok =
        hash == "newconffile" || (hash.len() == 32 && hash.bytes().all(|b| b.is_ascii_hexdigit()));
    if !hash_ok {
        return None;
    }
    conffile_path(path)
}

/// A downloaded package's conffiles, from its control archive
/// (`dpkg-deb --ctrl-tarfile`); none if it has no `conffiles`.
pub(crate) fn deb_conffiles(path: &str, package: &str) -> Result<Vec<String>, UnitRefusal> {
    const CAP: usize = 1 << 20;
    let args = vec!["--ctrl-tarfile".to_owned(), path.to_owned()];
    let (st, got) = run::stream(DPKG_DEB, &args, DEB_TIME, move |o| {
        tar::read(o, &Limits::DEB, |p, k| {
            if p == "/conffiles" && k == Kind::File {
                Keep::Content(CAP)
            } else {
                Keep::Skip
            }
        })
    })
    .map_err(|_: RunError| deb_failed(path, package))?;
    if !st.success() {
        return Err(deb_failed(path, package));
    }
    let entries = got.map_err(|_| deb_failed(path, package))?;
    let mut out = Vec::new();
    for e in entries.iter().filter(|e| e.path == "/conffiles") {
        let tar::Data::Bytes(b) = &e.data else {
            return Err(deb_failed(path, package));
        };
        let text = std::str::from_utf8(b).map_err(|_| deb_failed(path, package))?;
        out.extend(parse_conffiles(text).ok_or_else(|| deb_failed(path, package))?);
    }
    Ok(out)
}

/// One line of `dpkg-query --listfiles` output for `pkg`, as dpkg writes
/// it: a path, a diversion line (its target, if `targets`), or the line
/// for a package without files; anything else is an error.
fn list_line<'a>(l: &'a str, pkg: &str, targets: bool) -> Result<Option<&'a str>, ()> {
    let path = if l.starts_with('/') {
        Some(l)
    } else if let Some(to) = l
        .strip_prefix("package diverts others to: ")
        .or_else(|| l.strip_prefix("locally diverted to: "))
    {
        targets.then_some(to)
    } else if let Some(rest) = l.strip_prefix("diverted by ") {
        targets.then_some(rest.split_once(" to: ").ok_or(())?.1)
    } else if l == format!("Package '{pkg}' does not contain any files (!)") {
        None
    } else {
        return Err(());
    };
    match path {
        Some(p) if !p.starts_with('/') || p.chars().any(char::is_control) => Err(()),
        other => Ok(other),
    }
}

fn listed(
    package: &str,
    targets: bool,
    keep: impl Fn(&str) -> bool + Send + 'static,
) -> Result<Vec<String>, UnitRefusal> {
    let args = vec!["--listfiles".to_owned(), package.to_owned()];
    let pkg = package.to_owned();
    let (st, out) = run::stream(DPKG_QUERY, &args, QUERY_TIME, move |o| {
        let mut r = BufReader::new(o.take(LIST_CAP + 1));
        let mut kept = Vec::new();
        let mut total: u64 = 0;
        let mut line = Vec::new();
        loop {
            line.clear();
            let n = r.read_until(b'\n', &mut line).map_err(|_| ())?;
            if n == 0 {
                break;
            }
            total += n as u64;
            if total > LIST_CAP {
                return Err(());
            }
            let l = std::str::from_utf8(&line).map_err(|_| ())?;
            let l = l.strip_suffix('\n').ok_or(())?;
            if let Some(p) = list_line(l, &pkg, targets)?
                && keep(p)
            {
                kept.push(p.to_owned());
            }
        }
        Ok(kept)
    })
    .map_err(|_| query_failed(package))?;
    if !st.success() {
        return Err(query_failed(package));
    }
    out.map_err(|_| query_failed(package))
}

/// Why [`all_own_files`] gave no lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ListsError {
    /// More than its bound.
    TooLarge,
    /// `dpkg-query` failed, or wrote something outside the format.
    Failed,
}

/// Every named package's own file list in one `dpkg-query -L <name>…`
/// (review P165-C1), `names` as `binary:Package` gives them so none is
/// ambiguous, read by [`parse_lists`]; the diversion lines are dropped
/// (what dpkg's database says each package owns). At most `cap` bytes
/// within `limit`. A reader that stopped at `cap` is `TooLarge` whatever
/// dpkg-query's exit status (review P166: it may die of the closed pipe);
/// otherwise a failed exit is `Failed`.
pub(crate) fn all_own_files(
    names: &[String],
    cap: u64,
    limit: Duration,
) -> Result<Vec<Vec<String>>, ListsError> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let mut args = vec!["-L".to_owned()];
    args.extend(names.iter().cloned());
    let owned: Vec<String> = names.to_vec();
    let (st, out) = run::stream(DPKG_QUERY, &args, limit, move |o| {
        parse_lists(&mut BufReader::new(o.take(cap + 1)), &owned, cap)
    })
    .map_err(|e| match e {
        RunError::TooLarge => ListsError::TooLarge,
        _ => ListsError::Failed,
    })?;
    settle(st.success(), out)
}

/// The order of [`all_own_files`]'s verdicts: the reader's `TooLarge`
/// first, then a failed exit, then the reader's own result.
fn settle(
    success: bool,
    read: Result<Vec<Vec<String>>, ListsError>,
) -> Result<Vec<Vec<String>>, ListsError> {
    match read {
        Err(ListsError::TooLarge) => Err(ListsError::TooLarge),
        _ if !success => Err(ListsError::Failed),
        other => other,
    }
}

/// `dpkg-query -L <name>…` output, strictly read (**designer's call**):
/// one list per name, in order, each at least one line (dpkg writes a line
/// for a package without files), two lists separated by exactly one blank
/// line, none at the start or the end; each line as [`list_files`] reads
/// it, for that list's name. At most `cap` bytes.
pub(crate) fn parse_lists(
    r: &mut impl BufRead,
    names: &[String],
    cap: u64,
) -> Result<Vec<Vec<String>>, ListsError> {
    let mut lists: Vec<Vec<String>> = Vec::new();
    // Whether the current list has a line yet.
    let mut open = false;
    let mut total: u64 = 0;
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = r
            .read_until(b'\n', &mut line)
            .map_err(|_| ListsError::Failed)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > cap {
            return Err(ListsError::TooLarge);
        }
        let l = std::str::from_utf8(&line).map_err(|_| ListsError::Failed)?;
        let l = l.strip_suffix('\n').ok_or(ListsError::Failed)?;
        if l.is_empty() {
            // Ends a list that has a line; anything else is malformed.
            if !open {
                return Err(ListsError::Failed);
            }
            open = false;
            continue;
        }
        if !open {
            lists.push(Vec::new());
            open = true;
        }
        let at = lists.len() - 1;
        let pkg = names.get(at).ok_or(ListsError::Failed)?;
        if let Some(p) = list_line(l, pkg, false).map_err(|()| ListsError::Failed)? {
            lists[at].push(p.to_owned());
        }
    }
    // A blank line last, or a list missing.
    if (!open && !lists.is_empty()) || lists.len() != names.len() {
        return Err(ListsError::Failed);
    }
    Ok(lists)
}

/// `dpkg-query --control-show <package> md5sums`: `(md5, path)` for the
/// lines whose path `keep` accepts, the path made absolute.
pub(crate) fn md5sums(
    package: &str,
    keep: fn(&str) -> bool,
) -> Result<Vec<(String, String)>, UnitRefusal> {
    let args = vec![
        "--control-show".to_owned(),
        package.to_owned(),
        "md5sums".to_owned(),
    ];
    let (st, out) = run::capture(DPKG_QUERY, &args, LIST_CAP as usize, QUERY_TIME)
        .map_err(|_| query_failed(package))?;
    if !st.success() {
        return Err(query_failed(package));
    }
    let text = std::str::from_utf8(&out).map_err(|_| query_failed(package))?;
    let all = parse_md5sums(text).ok_or_else(|| query_failed(package))?;
    Ok(all.into_iter().filter(|(_, path)| keep(path)).collect())
}

fn parse_md5sums(text: &str) -> Option<Vec<(String, String)>> {
    let mut v = Vec::new();
    for l in text.lines() {
        let (sum, rel) = l.split_once("  ")?;
        let ok = sum.len() == 32
            && sum
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
            && !rel.is_empty()
            && !rel.starts_with('/')
            && !rel.chars().any(char::is_control);
        if !ok {
            return None;
        }
        v.push((sum.to_owned(), format!("/{rel}")));
    }
    Some(v)
}

fn deb_failed(path: &str, package: &str) -> UnitRefusal {
    UnitRefusal::new(
        Refusal::DebUnreadable,
        Some(path.to_owned()),
        Source::Candidate(package.to_owned()),
    )
}

/// `dpkg-deb --show`: the package's architecture (PLAN Task 33 Batch 3:
/// the name of its copy in apt's archive cache).
pub(crate) fn deb_architecture(path: &str, package: &str) -> Result<String, UnitRefusal> {
    let args = vec![
        "--show".to_owned(),
        "--showformat=${Architecture}\\n".to_owned(),
        path.to_owned(),
    ];
    let (st, out) =
        run::capture(DPKG_DEB, &args, 4096, QUERY_TIME).map_err(|_| deb_failed(path, package))?;
    if !st.success() {
        return Err(deb_failed(path, package));
    }
    let text = std::str::from_utf8(&out).map_err(|_| deb_failed(path, package))?;
    let arch = text.strip_suffix('\n').unwrap_or(text);
    if !crate::apt::arch_ok(arch) {
        return Err(deb_failed(path, package));
    }
    Ok(arch.to_owned())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Identity {
    pub package: String,
    pub version: String,
    pub architecture: String,
}

pub(crate) fn identity(path: &str, package: &str) -> Result<Identity, UnitRefusal> {
    let args = vec![
        "--show".to_owned(),
        "--showformat=${Package}\\t${Version}\\t${Architecture}\\n".to_owned(),
        path.to_owned(),
    ];
    let (st, out) =
        run::capture(DPKG_DEB, &args, 4096, QUERY_TIME).map_err(|_| deb_failed(path, package))?;
    if !st.success() {
        return Err(deb_failed(path, package));
    }
    let text = std::str::from_utf8(&out).map_err(|_| deb_failed(path, package))?;
    let line = text.strip_suffix('\n').unwrap_or(text);
    let [p, v, a] = line.split('\t').collect::<Vec<_>>()[..] else {
        return Err(deb_failed(path, package));
    };
    if !deb_package_ok(p) || !deb_version_ok(v) || !crate::apt::arch_ok(a) {
        return Err(deb_failed(path, package));
    }
    Ok(Identity {
        package: p.to_owned(),
        version: v.to_owned(),
        architecture: a.to_owned(),
    })
}

/// `dpkg-deb --show`: the package's name and version, which must be
/// `package` and `version`.
pub(crate) fn check_identity(path: &str, package: &str, version: &str) -> Result<(), UnitRefusal> {
    let args = vec![
        "--show".to_owned(),
        "--showformat=${Package}\\t${Version}\\n".to_owned(),
        path.to_owned(),
    ];
    let (st, out) =
        run::capture(DPKG_DEB, &args, 4096, QUERY_TIME).map_err(|_| deb_failed(path, package))?;
    if !st.success() {
        return Err(deb_failed(path, package));
    }
    let text = std::str::from_utf8(&out).map_err(|_| deb_failed(path, package))?;
    let line = text.strip_suffix('\n').unwrap_or(text);
    let (p, v) = line
        .split_once('\t')
        .ok_or_else(|| deb_failed(path, package))?;
    if !deb_package_ok(p) || !deb_version_ok(v) {
        return Err(deb_failed(path, package));
    }
    if p != package || v != version {
        return Err(UnitRefusal::new(
            Refusal::DebMismatch,
            Some(path.to_owned()),
            Source::Candidate(package.to_owned()),
        ));
    }
    Ok(())
}

/// Every path of a downloaded package's file system archive, of every kind
/// (directories included), read as [`archive`] reads it and kept by name
/// only, at most `cap` bytes of names in all (review P164-C1: what the
/// package's file list will hold). More is `unit_check_limit`.
pub(crate) fn archive_paths(
    path: &str,
    package: &str,
    cap: usize,
) -> Result<Vec<String>, UnitRefusal> {
    let args = vec!["--fsys-tarfile".to_owned(), path.to_owned()];
    let (st, got) = run::stream(DPKG_DEB, &args, DEB_TIME, move |o| {
        let mut paths: Vec<String> = Vec::new();
        let mut bytes: usize = 0;
        let links = tar::read(o, &Limits::DEB, |p, _| {
            bytes = bytes.saturating_add(p.len());
            if bytes <= cap {
                paths.push(p.to_owned());
            }
            Keep::Skip
        })?;
        // Hard links are kept whatever `want` says, and not offered to it.
        for e in links {
            bytes = bytes.saturating_add(e.path.len());
            paths.push(e.path);
        }
        Ok::<_, tar::TarError>((paths, bytes > cap))
    })
    .map_err(|_: RunError| deb_failed(path, package))?;
    if !st.success() {
        return Err(deb_failed(path, package));
    }
    match got {
        Ok((_, true)) => Err(UnitRefusal::new(
            Refusal::UnitCheckLimit,
            Some(path.to_owned()),
            Source::Candidate(package.to_owned()),
        )),
        Ok((paths, false)) => Ok(paths),
        Err(_) => Err(deb_failed(path, package)),
    }
}

/// `dpkg-deb --fsys-tarfile`, read as it streams: the entries `want` keeps
/// (hard links always).
pub(crate) fn archive(
    path: &str,
    package: &str,
    want: impl FnMut(&str, Kind) -> Keep + Send + 'static,
) -> Result<Vec<Entry>, UnitRefusal> {
    let args = vec!["--fsys-tarfile".to_owned(), path.to_owned()];
    let (st, got) = run::stream(DPKG_DEB, &args, DEB_TIME, move |o| {
        tar::read(o, &Limits::DEB, want)
    })
    .map_err(|_: RunError| deb_failed(path, package))?;
    if !st.success() {
        return Err(deb_failed(path, package));
    }
    got.map_err(|_| deb_failed(path, package))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lists(text: &str, names: &[&str], cap: u64) -> Result<Vec<Vec<String>>, ListsError> {
        let names: Vec<String> = names.iter().map(|n| (*n).to_owned()).collect();
        parse_lists(&mut text.as_bytes(), &names, cap)
    }

    /// Review P247-C2: the `conffiles` control file, flags included.
    #[test]
    fn conffiles_lines() {
        assert_eq!(
            parse_conffiles("/etc/demo.conf\nremove-on-upgrade /etc/old.conf\n\n//etc//x\n"),
            Some(vec![
                "/etc/demo.conf".to_owned(),
                "/etc/old.conf".to_owned(),
                "/etc/x".to_owned()
            ])
        );
        for bad in [
            "etc/demo.conf",
            "/etc/../x",
            "Flag /etc/x",
            "/etc/\u{1}x",
            "remove-on-upgrade",
        ] {
            assert_eq!(parse_conffiles(bad), None, "{bad:?}");
        }
    }

    /// Review P249's note: a `${Conffiles}` record read from the right, a
    /// path with spaces kept whole.
    #[test]
    fn conffile_records() {
        let h = "0123456789abcdef0123456789abcdef";
        for (line, path) in [
            (format!(" /etc/demo.conf {h}"), "/etc/demo.conf"),
            (
                format!(" /etc/demo dir/a b.conf {h}"),
                "/etc/demo dir/a b.conf",
            ),
            (format!(" /etc/old.conf {h} obsolete"), "/etc/old.conf"),
            (
                format!(" /etc/gone x.conf {h} obsolete remove-on-upgrade"),
                "/etc/gone x.conf",
            ),
            (" /etc/new.conf newconffile".to_owned(), "/etc/new.conf"),
            (format!(" //etc//demo.conf {h}"), "/etc/demo.conf"),
        ] {
            assert_eq!(conffile_record(&line).as_deref(), Some(path), "{line:?}");
        }
        for bad in [
            format!(" etc/demo.conf {h}"),
            " /etc/demo.conf".to_owned(),
            " /etc/demo.conf nothex".to_owned(),
            format!(" /etc/../demo.conf {h}"),
            format!(" /etc/demo.conf {h} unknown-flag"),
        ] {
            assert_eq!(conffile_record(&bad), None, "{bad:?}");
        }
    }

    /// Review P247-C4: who a diversion moves a file for.
    #[test]
    fn diversion_moves_others_files() {
        let d = |package: Option<&str>| Diversion {
            from: "/usr/share/demo/template".into(),
            to: "/etc/systemd/system/demo.service".into(),
            package: package.map(str::to_owned),
        };
        assert!(d(None).moves("demo-svc", "/usr/share/demo/template"));
        assert!(d(Some("demo-other")).moves("demo-svc", "/usr/share/demo/template"));
        assert!(!d(Some("demo-svc")).moves("demo-svc", "/usr/share/demo/template"));
        assert!(!d(None).moves("demo-svc", "/usr/share/demo/other"));
        let lib = Diversion {
            from: "/usr/lib/demo".into(),
            ..d(None)
        };
        assert!(lib.moves("demo-svc", "/lib/demo"));
    }

    #[test]
    fn ownership_proof_keeps_both_diversion_ends() {
        for annotation in [
            "locally diverted to:",
            "diverted by demo-other to:",
            "package diverts others to:",
        ] {
            let text =
                format!("/vendor/original\n{annotation} /vendor/destination\n/vendor/safe\n");
            let f = parse_own_files(&text, "systemd").unwrap();
            assert_eq!(f.paths, ["/vendor/original", "/vendor/safe"]);
            assert_eq!(f.diverted, ["/vendor/original", "/vendor/destination"]);
        }
        assert!(parse_own_files("locally diverted to: /vendor/destination\n", "systemd").is_err());
        assert!(
            parse_own_files(
                "/vendor/original\nlocally diverted to: relative\n",
                "systemd"
            )
            .is_err()
        );
    }

    /// Review P165-C1, P166: `dpkg-query -L` output, as dpkg writes it and
    /// not.
    #[test]
    fn list_output() {
        let good = "/.\n/usr/bin/demo\npackage diverts others to: /usr/bin/demo.real\n\n\
            Package 'demo-c:amd64' does not contain any files (!)\n\n\
            /.\n/etc/demo\n";
        assert_eq!(
            lists(good, &["demo-a", "demo-c:amd64", "demo-d"], 1 << 20),
            Ok(vec![
                vec!["/.".to_owned(), "/usr/bin/demo".to_owned()],
                vec![],
                vec!["/.".to_owned(), "/etc/demo".to_owned()],
            ])
        );
        let failed = Err(ListsError::Failed);
        for (bad, names) in [
            // A blank line first, last, or two in a row.
            ("\n/.\n\n/.\n", &["demo-a", "demo-b"][..]),
            ("/.\n\n/.\n\n", &["demo-a", "demo-b"]),
            ("/.\n\n\n/.\n", &["demo-a", "demo-b"]),
            // A list missing, or one more than asked for.
            ("/.\n", &["demo-a", "demo-b"]),
            ("/.\n\n/.\n", &["demo-a"]),
            // A path that is not absolute, a line of another format.
            ("/.\nusr/bin/demo\n", &["demo-a"]),
            ("/.\ndemo-a: /usr/bin/demo\n", &["demo-a"]),
            // The no-files line naming another package.
            (
                "Package 'demo-b' does not contain any files (!)\n",
                &["demo-a"],
            ),
            // No final newline; a control character.
            ("/.\n/usr/bin/demo", &["demo-a"]),
            ("/.\n/usr/bin/\u{7f}demo\n", &["demo-a"]),
        ] {
            assert_eq!(lists(bad, names, 1 << 20), failed, "{bad:?}");
        }
        assert_eq!(
            parse_lists(&mut &b"/.\n/\xff\n"[..], &["demo-a".to_owned()], 1 << 20),
            failed
        );
        assert_eq!(
            lists("/.\n/usr/bin/demo\n", &["demo-a"], 8),
            Err(ListsError::TooLarge)
        );
        assert_eq!(lists("", &[], 8), Ok(vec![]));
    }

    /// Review P166: an oversized output is `TooLarge` though dpkg-query,
    /// its pipe closed, then fails; a failed exit otherwise is `Failed`.
    #[test]
    fn oversize_reported_before_the_exit_status() {
        assert_eq!(
            settle(false, Err(ListsError::TooLarge)),
            Err(ListsError::TooLarge)
        );
        assert_eq!(
            settle(true, Err(ListsError::TooLarge)),
            Err(ListsError::TooLarge)
        );
        assert_eq!(settle(false, Ok(vec![])), Err(ListsError::Failed));
        assert_eq!(
            settle(false, Err(ListsError::Failed)),
            Err(ListsError::Failed)
        );
        assert_eq!(settle(true, Ok(vec![vec![]])), Ok(vec![vec![]]));
    }

    #[test]
    fn dpkg_1_22_lists_diversions_conffiles_and_sums() {
        use crate::real_dpkg as real;
        if !real::have(&[&real::DPKG_FAMILY[..], &["/usr/bin/dpkg-divert"]].concat()) {
            return;
        }
        let t = real::Tree::new();
        let native = t.dpkg(&["--print-architecture"]).trim().to_owned();
        let deb = |name, version, files: &[&str], conffiles| {
            t.deb(&real::Deb {
                name,
                version,
                arch: "all",
                files,
                conffiles,
                ..real::Deb::default()
            })
        };
        let first = [
            deb(
                "demo-a",
                "1.0",
                &[
                    "/etc/demo.conf",
                    "/etc/old.conf",
                    "/usr/bin/demo",
                    "/usr/share/demo dir/a file",
                ],
                "/etc/demo.conf\n/etc/old.conf\n",
            ),
            deb("demo-b", "1.0", &["/usr/share/demo-b/x"], ""),
            deb("demo-empty", "1.0", &[], ""),
        ];
        let mut args = vec!["-i"];
        args.extend(first.iter().map(String::as_str));
        t.dpkg(&args);
        let same = t.deb(&real::Deb {
            name: "demo-same",
            version: "1.0",
            arch: &native,
            control: "Multi-Arch: same\n",
            files: &["/usr/lib/demo-same.so"],
            ..real::Deb::default()
        });
        t.dpkg(&["-i", &same]);
        for args in [
            &[
                "--local",
                "--divert",
                "/usr/bin/demo.local",
                "--add",
                "/usr/bin/demo",
            ][..],
            &[
                "--package",
                "demo-b",
                "--divert",
                "/etc/old.conf.x",
                "--add",
                "/etc/old.conf",
            ],
            &[
                "--package",
                "demo-a",
                "--divert",
                "/usr/share/demo-b/x.d",
                "--add",
                "/usr/share/demo-b/x",
            ],
        ] {
            let o = std::process::Command::new("/usr/bin/dpkg-divert")
                .arg(format!("--admindir={}", t.admin().display()))
                .arg(format!("--instdir={}", t.root().display()))
                .arg("--no-rename")
                .args(args)
                .output()
                .unwrap();
            assert!(o.status.success(), "{o:?}");
        }
        std::fs::write(t.admin().join("info/demo-empty.list"), "").unwrap();

        let (_, text) = t.query(&["--listfiles", "demo-a"]);
        let own = parse_own_files(&text, "demo-a").unwrap_or_else(|()| panic!("{text}"));
        assert!(own.paths.contains(&"/usr/share/demo dir/a file".to_owned()));
        assert_eq!(
            own.diverted,
            [
                "/etc/old.conf",
                "/etc/old.conf.x",
                "/usr/bin/demo",
                "/usr/bin/demo.local"
            ]
        );
        let (_, text) = t.query(&["--listfiles", "demo-b"]);
        assert_eq!(
            parse_own_files(&text, "demo-b")
                .unwrap_or_else(|()| panic!("{text}"))
                .diverted,
            ["/usr/share/demo-b/x", "/usr/share/demo-b/x.d"]
        );
        let names: Vec<String> = ["demo-a", "demo-empty", &format!("demo-same:{native}")]
            .map(str::to_owned)
            .to_vec();
        let mut args = vec!["-L"];
        args.extend(names.iter().map(String::as_str));
        let (code, text) = t.query(&args);
        assert_eq!(code, Some(0));
        let lists = parse_lists(&mut text.as_bytes(), &names, 1 << 20)
            .unwrap_or_else(|e| panic!("{e:?}: {text}"));
        assert_eq!(lists[1], Vec::<String>::new());
        assert!(lists[2].contains(&"/usr/lib/demo-same.so".to_owned()));

        let conffiles = |p: &str| -> Vec<String> {
            let (_, text) = t.query(&["--show", "--showformat=${Conffiles}\\n", p]);
            text.lines()
                .filter(|l| !l.trim().is_empty())
                .map(|l| conffile_record(l).unwrap_or_else(|| panic!("{text}")))
                .collect()
        };
        assert_eq!(conffiles("demo-a"), ["/etc/demo.conf", "/etc/old.conf"]);
        assert!(conffiles("demo-b").is_empty());
        let (_, text) = t.query(&["--control-show", "demo-a", "md5sums"]);
        let sums = parse_md5sums(&text).unwrap_or_else(|| panic!("{text}"));
        assert!(
            sums.iter().any(|(_, p)| p == "/usr/share/demo dir/a file"),
            "{text}"
        );

        let next = deb(
            "demo-a",
            "1.1",
            &["/usr/bin/demo", "/etc/demo.conf", "/etc/new.conf"],
            "/etc/demo.conf\n/etc/new.conf\nremove-on-upgrade /etc/old.conf\n",
        );
        t.dpkg(&["--force-confdef", "--force-confold", "-i", &next]);
        let mut got = conffiles("demo-a");
        got.sort();
        assert_eq!(got, ["/etc/demo.conf", "/etc/new.conf", "/etc/old.conf"]);
        let last = deb(
            "demo-a",
            "1.2",
            &["/usr/bin/demo", "/etc/demo.conf"],
            "/etc/demo.conf\n",
        );
        t.dpkg(&["--force-confdef", "--force-confold", "-i", &last]);
        let (_, text) = t.query(&["--show", "--showformat=${Conffiles}\\n", "demo-a"]);
        assert!(text.contains(" obsolete\n"), "{text}");
        assert!(conffiles("demo-a").contains(&"/etc/new.conf".to_owned()));
    }
}
