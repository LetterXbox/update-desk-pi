//! OS package rows: pending-update evidence (DESIGN 3.7.3, PLAN Task 21c).
//!
//! The evidence comes from the host's own list refresh, its APT settings
//! and a simulated upgrade. The product never runs `apt update`. Files
//! are read under the read contract (DESIGN 3.7.0); the two commands are
//! the registry's `[os.*]` entries.

/// The settings `apt-config dump` reports (DESIGN 3.7.3).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Settings {
    /// `APT::Periodic::Update-Package-Lists`, matched exactly.
    pub periodic: Option<String>,
    /// `APT::Update::Error-Mode`, matched exactly.
    pub error_mode: Option<String>,
    /// A per-program `Binary::…::APT::Update::Error-Mode` exists.
    pub override_error_mode: bool,
}

/// The value of a `Key "value";` line, for exactly `key`.
fn value_of<'l>(line: &'l str, key: &str) -> Option<&'l str> {
    line.strip_prefix(key)?
        .strip_prefix(" \"")?
        .strip_suffix("\";")
}

/// Parses `apt-config dump` output. Global keys are matched exactly and
/// case-sensitively, so a key in unusual case reads as missing.
pub fn parse_settings(out: &str) -> Settings {
    let mut s = Settings::default();
    for line in out.lines() {
        if let Some(v) = value_of(line, "APT::Periodic::Update-Package-Lists") {
            s.periodic = Some(v.to_owned());
        } else if let Some(v) = value_of(line, "APT::Update::Error-Mode") {
            s.error_mode = Some(v.to_owned());
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("binary::") && lower.contains("::apt::update::error-mode") {
            s.override_error_mode = true;
        }
    }
    s
}

/// The simulation's lists are kept up to these lengths; every line is
/// counted all the same.
pub const INST_KEPT: usize = 500;
pub const OTHER_KEPT: usize = 200;
/// The simulation's output is capped at this size.
pub const SIMULATION_OUTPUT: usize = 4 * 1024 * 1024;

/// One `Inst` line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    pub name: String,
    /// Absent for a new package.
    pub from: Option<String>,
    pub to: String,
    pub origin: String,
}

/// A simulated upgrade (DESIGN 3.7.3).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Simulation {
    /// Kept up to [`INST_KEPT`].
    pub installs: Vec<Install>,
    pub install_lines: usize,
    /// Kept up to [`OTHER_KEPT`].
    pub removals: Vec<String>,
    pub removal_lines: usize,
    /// Kept back or deferred by phasing; kept up to [`OTHER_KEPT`].
    pub held: Vec<String>,
    pub held_count: usize,
    /// The summary's four counts: upgraded, newly installed, to remove,
    /// not upgraded.
    pub summary: Option<[usize; 4]>,
    /// Why the counts cannot be used; `None` when they can.
    pub unusable: Option<String>,
}

impl Simulation {
    /// Updates found: direct ones plus held ones.
    pub fn updates(&self) -> Option<(usize, usize)> {
        if self.unusable.is_some() {
            return None;
        }
        Some((self.install_lines + self.held_count, self.held_count))
    }
}

/// `^(\d+) upgraded, (\d+) newly installed, (\d+) to remove and (\d+) not
/// upgraded\.$`
fn summary(line: &str) -> Option<[usize; 4]> {
    let mut out = [0usize; 4];
    let mut rest = line;
    for (i, sep) in [
        " upgraded, ",
        " newly installed, ",
        " to remove and ",
        " not upgraded.",
    ]
    .iter()
    .enumerate()
    {
        let (n, r) = rest.split_once(sep)?;
        if n.is_empty() || n.len() > 9 || !n.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        out[i] = n.parse().ok()?;
        rest = r;
    }
    rest.is_empty().then_some(out)
}

/// `Inst name [from] (to origin [arch])`, the `[from]` absent for a new
/// package.
fn install(line: &str) -> Option<Install> {
    let rest = line.strip_prefix("Inst ")?;
    let (name, rest) = rest.split_once(' ')?;
    let (from, rest) = match rest.strip_prefix('[') {
        Some(r) => {
            let (f, r) = r.split_once("] ")?;
            (Some(f.to_owned()), r)
        }
        None => (None, rest),
    };
    let inner = rest.strip_prefix('(')?;
    let inner = inner.split_once(')')?.0;
    let (to, origin) = inner.split_once(' ').unwrap_or((inner, ""));
    let origin = origin.split(" [").next().unwrap_or("").to_owned();
    (!name.is_empty() && !to.is_empty()).then(|| Install {
        name: name.to_owned(),
        from,
        to: to.to_owned(),
        origin,
    })
}

/// Parses `apt-get -s upgrade` output (DESIGN 3.7.3). The counts are
/// usable only if the command exited 0, its output was whole, the summary
/// appears exactly once, and the summary agrees with the `Inst`, `Remv`
/// and held lines.
pub fn parse_simulation(out: &str, code: Option<i32>, cut: bool) -> Simulation {
    let mut s = Simulation::default();
    let mut summaries = 0;
    let mut held_list = false;
    for line in out.lines() {
        if held_list {
            if let Some(names) = line.strip_prefix("  ") {
                for n in names.split_whitespace() {
                    s.held_count += 1;
                    if s.held.len() < OTHER_KEPT {
                        s.held.push(n.to_owned());
                    }
                }
                continue;
            }
            held_list = false;
        }
        if line == "The following packages have been kept back:"
            || line == "The following upgrades have been deferred due to phasing:"
        {
            held_list = true;
        } else if line.starts_with("Inst ") {
            s.install_lines += 1;
            match install(line) {
                Some(i) if s.installs.len() < INST_KEPT => s.installs.push(i),
                Some(_) => {}
                None => s.unusable = Some("an Inst line did not parse".into()),
            }
        } else if let Some(r) = line.strip_prefix("Remv ") {
            s.removal_lines += 1;
            if s.removals.len() < OTHER_KEPT {
                s.removals.push(r.split(' ').next().unwrap_or(r).to_owned());
            }
        } else if let Some(c) = summary(line) {
            summaries += 1;
            s.summary = Some(c);
        }
    }
    let why = if code != Some(0) {
        Some(match code {
            Some(c) => format!("the simulation exited {c}"),
            None => "the simulation was killed".into(),
        })
    } else if cut {
        Some("the simulation's output was cut short".into())
    } else if summaries != 1 {
        Some(format!("the summary appeared {summaries} times"))
    } else {
        let [up, new, remove, not_up] = s.summary.unwrap_or_default();
        if up + new != s.install_lines {
            Some("upgraded and newly installed differ from the Inst lines".into())
        } else if remove != s.removal_lines {
            Some("to remove differs from the Remv lines".into())
        } else if not_up != s.held_count {
            Some("not upgraded differs from the held packages".into())
        } else {
            None
        }
    };
    if s.unusable.is_none() {
        s.unusable = why;
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_matches_exactly() {
        assert_eq!(
            summary("3 upgraded, 1 newly installed, 0 to remove and 2 not upgraded."),
            Some([3, 1, 0, 2])
        );
        for bad in [
            "3 upgraded, 1 newly installed, 0 to remove and 2 not upgraded",
            " 3 upgraded, 1 newly installed, 0 to remove and 2 not upgraded.",
            "3 upgraded, 1 newly installed, 0 to remove and 2 not upgraded. ",
            "x upgraded, 1 newly installed, 0 to remove and 2 not upgraded.",
        ] {
            assert_eq!(summary(bad), None, "{bad}");
        }
    }

    #[test]
    fn install_lines_parse() {
        assert_eq!(
            install("Inst libexample1 [2.0-1] (2.0-2 Example:12/stable [amd64])"),
            Some(Install {
                name: "libexample1".into(),
                from: Some("2.0-1".into()),
                to: "2.0-2".into(),
                origin: "Example:12/stable".into(),
            })
        );
        assert_eq!(
            install("Inst newexample (1.0-1 Example:12/stable [all])").map(|i| i.from),
            Some(None)
        );
        assert_eq!(install("Inst broken"), None);
    }
}

// --- Reads and the claim -------------------------------------------------------

/// One scan of a host's APT state, taken before and again after the
/// simulation (DESIGN 3.7.3).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AptReads {
    /// The newest present supported stamp. A stamp set by hand
    /// (modification time later than change time) counts as missing.
    pub stamp: Option<ud_read::Entry>,
    /// A supported stamp exists but is not a regular file.
    pub stamp_unreadable: bool,
    /// The newest modification or change time under `/etc/apt`, link
    /// targets permitted as keyrings included.
    pub settings_time: Option<ud_read::Time>,
    /// The lists root and `partial/` themselves.
    pub lists_root: Option<ud_read::Entry>,
    pub partial: Option<ud_read::Entry>,
    /// Every entry of the lists root and of `partial/`, paths relative to
    /// the lists root.
    pub lists: Vec<ud_read::Entry>,
    /// SHA-256 of the sorted lines describing the lists root, `partial/`
    /// and every entry of both.
    pub lists_identity: String,
    /// Some regular file under `/etc/apt` contains `#include`.
    pub include: bool,
    /// `partial/` was listed with the owner's sudo rule and is not empty.
    pub partial_nonempty: bool,
    /// Why the scan is incomplete; empty only when complete.
    pub problems: Vec<String>,
}

/// The trees an OS row reads, each opened as its own root (DESIGN
/// 3.7.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AptRoots {
    pub etc_apt: String,
    pub lists: String,
    pub periodic: String,
    /// Roots keyring links in `/etc/apt` may point beneath.
    pub link_roots: Vec<String>,
}

/// `/etc/apt` may hold this many entries in all, and its regular files
/// this many bytes in all; each file is searched up to [`FILE_CAP`].
pub const ETC_ENTRIES: u32 = 4096;
pub const ETC_BYTES: u64 = 32 * 1024 * 1024;
pub const FILE_CAP: u64 = 1024 * 1024;
/// Entries the lists root and `partial/` may hold, in all.
pub const LISTS_ENTRIES: u32 = 100_000;
/// How many levels of names are read beneath each root: `/etc/apt` to
/// nine, the lists to two (an entry, and an entry of `partial/`). A
/// directory at that last level is not entered, so the scan is
/// incomplete (review P102-C3).
pub const ETC_DEPTH: u32 = 9;
pub const LISTS_DEPTH: u32 = 2;

/// A directory at the last level read: what it holds was not read.
fn at_boundary(e: &ud_read::Entry, depth: u32) -> bool {
    e.kind == ud_read::Kind::Dir && e.path.split('/').count() >= depth as usize
}

/// The output the sudo listing of `partial/` may have: only whether it
/// printed anything is used.
const PARTIAL_OUTPUT: usize = 64 * 1024;

/// The lists directory where apt's `mirror+file` method links the mirror
/// lists it read (VM stage A).
pub const AUXFILES: &str = "auxfiles";
const AUXFILES_PREFIX: &str = "auxfiles/";

/// The directories whose entries may be keyring links.
const KEYRING_DIRS: [&str; 2] = ["trusted.gpg.d", "keyrings"];

fn newer(a: Option<ud_read::Time>, b: ud_read::Time) -> Option<ud_read::Time> {
    Some(a.map_or(b, |a| a.max(b)))
}

/// The time an entry was last written or changed.
fn touched(e: &ud_read::Entry) -> ud_read::Time {
    e.mtime.max(e.ctime)
}

fn line(e: &ud_read::Entry, name: &str) -> String {
    format!(
        "{:?} {} {}.{:09} {}.{:09} {} {} {name}",
        e.kind, e.size, e.mtime.sec, e.mtime.nsec, e.ctime.sec, e.ctime.nsec, e.ino, e.dev
    )
}

fn stat(path: &str) -> ud_read::Op {
    ud_read::Op::Stat { path: path.into() }
}

fn whole(path: &str, depth: u32, cap: u32) -> ud_read::Op {
    ud_read::Op::Enumerate {
        path: path.into(),
        depth,
        per_dir_cap: cap,
        total_cap: cap,
    }
}

/// One scan of the APT trees (DESIGN 3.7.3), through the read contract.
/// Only a helper failure is an error; anything the scan could not read
/// makes it incomplete.
pub async fn scan(
    r: &crate::readers::Reader<'_>,
    roots: &AptRoots,
    stamps: &[String],
    partial_cmd: Option<&[String]>,
) -> Result<AptReads, crate::readers::ReadError> {
    use crate::readers::ReadError;
    use ud_read::{Failure, Kind, Op, OpResult, Outcome};
    let mut out = AptReads::default();
    // Asks; a root that did not open makes the scan incomplete.
    macro_rules! ask {
        ($root:expr, $ops:expr) => {
            match r.ask($root, $ops).await {
                Ok(res) => Some(res),
                Err(ReadError::Root(root, f)) => {
                    out.problems.push(format!("{root}: {f}"));
                    None
                }
                Err(e) => return Err(e),
            }
        };
    }
    // The stamp.
    if let Some(res) = ask!(&roots.periodic, stamps.iter().map(|s| stat(s)).collect()) {
        for (name, res) in stamps.iter().zip(&res) {
            match res {
                OpResult::Ok(Outcome::Entry(e)) if e.kind == Kind::File => {
                    // Set by hand: counts as missing.
                    if e.mtime > e.ctime {
                        continue;
                    }
                    if out.stamp.as_ref().is_none_or(|s| e.ctime > s.ctime) {
                        let mut e = e.clone();
                        e.path = name.clone();
                        out.stamp = Some(e);
                    }
                }
                OpResult::Err(Failure::NotFound) => {}
                _ => out.stamp_unreadable = true,
            }
        }
    }
    // The lists.
    let mut aux_links: Vec<String> = Vec::new();
    let mut partial_private = false;
    if let Some(res) = ask!(
        &roots.lists,
        vec![stat(""), whole("", LISTS_DEPTH - 1, LISTS_ENTRIES)]
    ) {
        match (&res[0], &res[1]) {
            (OpResult::Ok(Outcome::Entry(root)), OpResult::Ok(Outcome::Listing(l))) => {
                for p in &l.partial {
                    // apt keeps `partial/` its own (`_apt`, `0700`): the
                    // owner's sudo rule lists it instead (owner decision
                    // 2026-10-29).
                    if p.path == "partial"
                        && p.problem == ud_read::Problem::Unreadable
                        && partial_cmd.is_some()
                    {
                        partial_private = true;
                        continue;
                    }
                    out.problems
                        .push(format!("{}/{}: {:?}", roots.lists, p.path, p.problem));
                }
                if l.capped {
                    out.problems
                        .push(format!("{}: too many entries", roots.lists));
                }
                // Only regular files and directories: a linked index can
                // change behind an unchanged link (review P102-C2). A
                // directory not entered is not covered (review P102-C3).
                // The one exception is `auxfiles/`, which holds only
                // links, checked below (VM stage A).
                for e in &l.entries {
                    // `auxfiles` itself must be a real directory (review
                    // P105-C1).
                    if e.path == AUXFILES && e.kind != Kind::Dir {
                        out.problems
                            .push(format!("{}/{AUXFILES} is not a directory", roots.lists));
                        continue;
                    }
                    if let Some(name) = e.path.strip_prefix(AUXFILES_PREFIX) {
                        if e.kind == Kind::Symlink && !name.contains('/') {
                            aux_links.push(e.path.clone());
                        } else {
                            out.problems.push(format!(
                                "{}/{} is not a link to an APT setting",
                                roots.lists, e.path
                            ));
                        }
                        continue;
                    }
                    match e.kind {
                        Kind::File => {}
                        Kind::Dir if !at_boundary(e, LISTS_DEPTH) => {}
                        Kind::Dir => out.problems.push(format!(
                            "{}/{} is a directory too deep to read",
                            roots.lists, e.path
                        )),
                        _ => out.problems.push(format!(
                            "{}/{} is not a regular file or a directory",
                            roots.lists, e.path
                        )),
                    }
                }
                let mut lines = vec![line(root, ".")];
                lines.extend(l.entries.iter().map(|e| line(e, &e.path)));
                lines.sort();
                out.lists_identity = crate::helper::sha256_hex(lines.join("\n").as_bytes());
                out.lists_root = Some(root.clone());
                out.partial = l
                    .entries
                    .iter()
                    .find(|e| e.path == "partial" && e.kind == Kind::Dir)
                    .cloned();
                if out.partial.is_none() {
                    out.problems.push(format!(
                        "{}/partial is missing or not a directory",
                        roots.lists
                    ));
                }
                out.lists = l.entries.clone();
            }
            _ => out
                .problems
                .push(format!("{} could not be read", roots.lists)),
        }
    }
    if let (true, Some(cmd)) = (partial_private, partial_cmd) {
        match r
            .transport
            .run(r.host, cmd, r.env, PARTIAL_OUTPUT, r.timeout)
            .await
        {
            Ok(o) if o.code == Some(0) => out.partial_nonempty = !o.stdout.is_empty(),
            Ok(_) | Err(_) => out.problems.push(format!(
                "{}/partial cannot be read by this account; allow `{}` for it with a sudo \
                 rule (README, OS package evidence)",
                roots.lists,
                cmd.join(" ")
            )),
        }
    }
    // The settings.
    let Some(res) = ask!(
        &roots.etc_apt,
        vec![stat(""), whole("", ETC_DEPTH - 1, ETC_ENTRIES)]
    ) else {
        return Ok(out);
    };
    let (OpResult::Ok(Outcome::Entry(root)), OpResult::Ok(Outcome::Listing(l))) =
        (&res[0], &res[1])
    else {
        out.problems
            .push(format!("{} could not be read", roots.etc_apt));
        return Ok(out);
    };
    for p in &l.partial {
        out.problems
            .push(format!("{}/{}: {:?}", roots.etc_apt, p.path, p.problem));
    }
    if l.capped {
        out.problems
            .push(format!("{}: too many entries", roots.etc_apt));
    }
    out.settings_time = newer(None, touched(root));
    let mut links = Vec::new();
    let mut files = Vec::new();
    let mut bytes = 0u64;
    for e in &l.entries {
        out.settings_time = newer(out.settings_time, touched(e));
        match e.kind {
            Kind::Dir if at_boundary(e, ETC_DEPTH) => out.problems.push(format!(
                "{}/{} is a directory too deep to read",
                roots.etc_apt, e.path
            )),
            Kind::Dir => {}
            Kind::File if e.size > FILE_CAP => {
                out.problems
                    .push(format!("{}/{} is over 1 MiB", roots.etc_apt, e.path));
            }
            Kind::File => {
                bytes += e.size;
                files.push(e.path.clone());
            }
            Kind::Symlink
                if e.path
                    .split_once('/')
                    .is_some_and(|(d, n)| KEYRING_DIRS.contains(&d) && !n.contains('/')) =>
            {
                links.push(e.path.clone());
            }
            Kind::Symlink => out.problems.push(format!(
                "{}/{} is a link, and only keyring links are followed",
                roots.etc_apt, e.path
            )),
            Kind::Other => out.problems.push(format!(
                "{}/{} is not a regular file",
                roots.etc_apt, e.path
            )),
        }
    }
    // `auxfiles/` links (VM stage A): apt's `mirror+file` method links each
    // mirror list it read from beneath `/etc/apt`, and recreates the links
    // on every run. Each must name, absolutely and exactly, a regular file
    // the settings scan read, so the file's times and text are covered
    // there. Anything else makes the scan incomplete.
    if !aux_links.is_empty() {
        let settings_files: std::collections::BTreeSet<&str> = l
            .entries
            .iter()
            .filter(|e| e.kind == Kind::File)
            .map(|e| e.path.as_str())
            .collect();
        let ops = aux_links
            .iter()
            .map(|p| Op::Readlink { path: p.clone() })
            .collect();
        if let Some(res) = ask!(&roots.lists, ops) {
            for (p, res) in aux_links.iter().zip(&res) {
                let covered = match res {
                    OpResult::Ok(Outcome::Link { target }) => target
                        .strip_prefix(roots.etc_apt.as_str())
                        .and_then(|r| r.strip_prefix('/'))
                        .is_some_and(|r| {
                            ud_core::templates::read_rel_ok(r) && settings_files.contains(r)
                        }),
                    _ => false,
                };
                if !covered {
                    out.problems.push(format!(
                        "{}/{p} does not link to an APT setting the scan read",
                        roots.lists
                    ));
                }
            }
        }
    }
    if bytes > ETC_BYTES {
        out.problems
            .push(format!("{}: more than 32 MiB of files", roots.etc_apt));
        files.clear();
    }
    let mut ops: Vec<Op> = links
        .iter()
        .map(|p| Op::Readlink { path: p.clone() })
        .collect();
    ops.extend(files.iter().map(|p| Op::Contains {
        path: p.clone(),
        cap: FILE_CAP,
        needle: "#include".into(),
    }));
    let Some(res) = ask!(&roots.etc_apt, ops) else {
        return Ok(out);
    };
    let (link_res, file_res) = res.split_at(links.len());
    for (p, res) in files.iter().zip(file_res) {
        match res {
            OpResult::Ok(Outcome::Contains { found }) => out.include |= found,
            OpResult::Err(f) => out.problems.push(format!("{}/{p}: {f}", roots.etc_apt)),
            OpResult::Ok(_) => out
                .problems
                .push(format!("{}/{p}: unexpected answer", roots.etc_apt)),
        }
    }
    // Keyring links: the text names a target beneath one link root,
    // opened through that root without following anything.
    let mut targets: Vec<(&str, String, String)> = Vec::new();
    for (p, res) in links.iter().zip(link_res) {
        let target = match res {
            OpResult::Ok(Outcome::Link { target }) => target,
            _ => {
                out.problems
                    .push(format!("{}/{p}: the link did not read", roots.etc_apt));
                continue;
            }
        };
        let beneath = roots.link_roots.iter().find_map(|lr| {
            let rest = target.strip_prefix(lr.as_str())?.strip_prefix('/')?;
            ud_core::templates::read_rel_ok(rest).then(|| (lr.as_str(), rest.to_owned()))
        });
        match beneath {
            Some((lr, rest)) => targets.push((lr, rest, p.clone())),
            None => out.problems.push(format!(
                "{}/{p} links outside the keyring roots",
                roots.etc_apt
            )),
        }
    }
    for lr in &roots.link_roots {
        let mine: Vec<&(&str, String, String)> = targets
            .iter()
            .filter(|(r, _, _)| *r == lr.as_str())
            .collect();
        if mine.is_empty() {
            continue;
        }
        let Some(res) = ask!(lr, mine.iter().map(|(_, rest, _)| stat(rest)).collect()) else {
            continue;
        };
        for ((_, _, link), res) in mine.iter().zip(&res) {
            match res {
                OpResult::Ok(Outcome::Entry(e)) if e.kind == Kind::File => {
                    out.settings_time = newer(out.settings_time, touched(e));
                }
                _ => out.problems.push(format!(
                    "{}/{link}: the target is missing or not a regular file",
                    roots.etc_apt
                )),
            }
        }
    }
    Ok(out)
}

// --- The claim ---------------------------------------------------------------

/// Why a zero-update row is *Can't verify* (DESIGN 3.7.3).
pub mod reasons {
    pub const CHANGED: &str = "APT's stamp, settings or lists changed during the check";
    pub const STAMP_UNREADABLE: &str = "the list refresh stamp is not a regular file";
    pub const NO_DAILY: &str = "no daily APT list refresh on host";
    pub const NOT_RECORDED: &str = "list refresh not recorded";
    pub const STALE: &str = "the last recorded list refresh is more than 36 h old";
    pub const FUTURE: &str = "the last recorded list refresh is in the future";
    pub const ERROR_MODE: &str = "APT::Update::Error-Mode is not \"any\"";
    pub const OVERRIDE: &str = "a per-program APT::Update::Error-Mode overrides it";
    pub const SETTINGS: &str =
        "APT settings changed less than 2 h before the last recorded refresh";
    pub const INCLUDE: &str = "#include is used in APT settings";
    pub const DEVICES: &str = "APT lists and stamp on different filesystems";
    pub const LISTS: &str = "lists changed after the last recorded refresh";
}

/// The longest a recorded refresh counts as current.
pub const REFRESH_WINDOW: chrono::TimeDelta = chrono::TimeDelta::hours(36);
/// How much newer than the settings the stamp must be.
pub const SETTINGS_GAP: chrono::TimeDelta = chrono::TimeDelta::hours(2);

fn at(t: ud_read::Time) -> Option<chrono::DateTime<chrono::Utc>> {
    chrono::DateTime::from_timestamp(t.sec, u32::try_from(t.nsec).ok()?)
}

/// The recorded refresh, if it is between 0 and 36 hours old by the
/// desk's clock; otherwise why not.
fn recorded(
    reads: &AptReads,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<chrono::DateTime<chrono::Utc>, &'static str> {
    let s = reads.stamp.as_ref().ok_or(reasons::NOT_RECORDED)?;
    let t = at(s.ctime).ok_or(reasons::NOT_RECORDED)?;
    if t > now {
        Err(reasons::FUTURE)
    } else if now - t > REFRESH_WINDOW {
        Err(reasons::STALE)
    } else {
        Ok(t)
    }
}

/// The two scans describe the same stamp, settings and lists.
fn stable(a: &AptReads, b: &AptReads) -> bool {
    let stamp = |r: &AptReads| r.stamp.as_ref().map(|s| (s.dev, s.ino, s.ctime));
    stamp(a) == stamp(b)
        && a.stamp_unreadable == b.stamp_unreadable
        && a.partial_nonempty == b.partial_nonempty
        && a.settings_time == b.settings_time
        && a.lists_identity == b.lists_identity
}

/// What the row claims (DESIGN 3.7.3), from the scans before and after
/// the simulation, the settings, the simulation and the desk's clock.
/// Found updates are claimed whatever else holds; *No newer* only when
/// every condition does.
pub fn judge(
    before: &AptReads,
    after: &AptReads,
    settings: &Settings,
    sim: &Simulation,
    now: chrono::DateTime<chrono::Utc>,
) -> ud_core::evidence::OsClaim {
    use ud_core::evidence::OsClaim;
    let cant = |reason: &str| OsClaim::CantVerify {
        reason: reason.to_owned(),
    };
    let Some((count, held)) = sim.updates() else {
        return OsClaim::Unknown {
            reason: sim.unusable.clone().unwrap_or_default(),
        };
    };
    if count > 0 {
        return OsClaim::Updates {
            count: count as u64,
            held: held as u64,
            refreshed: recorded(after, now).ok(),
        };
    }
    if let Some(p) = before.problems.first().or(after.problems.first()) {
        return cant(&format!("the APT scan was incomplete: {p}"));
    }
    if !stable(before, after) {
        return cant(reasons::CHANGED);
    }
    if after.stamp_unreadable {
        return cant(reasons::STAMP_UNREADABLE);
    }
    let refreshed = match recorded(after, now) {
        Ok(t) => t,
        Err(_)
            if after.stamp.is_none() && settings.periodic.as_deref().is_none_or(|p| p == "0") =>
        {
            return cant(reasons::NO_DAILY);
        }
        Err(why) => return cant(why),
    };
    if settings.error_mode.as_deref() != Some("any") {
        return cant(reasons::ERROR_MODE);
    }
    if settings.override_error_mode {
        return cant(reasons::OVERRIDE);
    }
    let stamp = after.stamp.as_ref().expect("recorded above");
    let settings_ok = after
        .settings_time
        .and_then(at)
        .is_some_and(|s| refreshed - s >= SETTINGS_GAP);
    if !settings_ok {
        return cant(reasons::SETTINGS);
    }
    if after.include {
        return cant(reasons::INCLUDE);
    }
    let (Some(root), Some(partial)) = (&after.lists_root, &after.partial) else {
        return cant("the APT scan was incomplete: the lists were not read");
    };
    // One filesystem: one clock, one resolution (review P91-C3).
    let compared = [root, partial].into_iter().chain(after.lists.iter());
    if compared.clone().any(|e| e.dev != stamp.dev) {
        return cant(reasons::DEVICES);
    }
    // The stamp covers the lists generation: every change strictly
    // earlier, `partial/` empty, `lock` a regular file (reviews P89-C3,
    // P90-C3). `auxfiles/` and its links are exempt: apt recreates them on
    // every run, after the stamp too; they hold no index, and the scan
    // checked that each names a setting it read, whose own times the
    // settings check covers (VM stage A).
    let generation_ok = compared.into_iter().all(|e| {
        if (e.path == AUXFILES && e.kind == ud_read::Kind::Dir)
            || e.path.starts_with(AUXFILES_PREFIX)
        {
            true
        } else if e.path == "lock" {
            e.kind == ud_read::Kind::File
        } else {
            e.ctime < stamp.ctime && !e.path.starts_with("partial/")
        }
    });
    if !generation_ok || after.partial_nonempty {
        return cant(reasons::LISTS);
    }
    OsClaim::NoNewer { refreshed }
}

/// The output `apt-config dump` may have.
const SETTINGS_OUTPUT: usize = 256 * 1024;

/// One pass of OS package evidence (DESIGN 3.7.3): a scan, the settings,
/// the simulation, a second scan, and the claim. The two commands are the
/// registry's; nothing else runs but the read helper where it is used.
pub async fn evidence(
    r: &crate::readers::Reader<'_>,
    roots: &AptRoots,
    reg: &ud_core::templates::ProbeRegistry,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<ud_core::evidence::OsClaim, crate::readers::ReadError> {
    use crate::helper::HelperError;
    use crate::readers::ReadError;
    use crate::transport::TransportError;
    let argv = |purpose: &str| {
        reg.os_argv(purpose).ok_or_else(|| {
            ReadError::Helper(HelperError::Protocol(format!(
                "the registry has no os.{purpose}"
            )))
        })
    };
    let (config, simulate) = (argv("apt-config")?, argv("apt-simulate")?);
    let partial = argv("apt-partial")?;
    let before = scan(r, roots, reg.apt_stamps(), Some(&partial)).await?;
    // Settings that did not print read as missing, which fails closed.
    let settings = match r
        .transport
        .run(r.host, &config, r.env, SETTINGS_OUTPUT, r.timeout)
        .await
    {
        Ok(o) if o.code == Some(0) => parse_settings(&o.stdout),
        Ok(_) | Err(TransportError::OutputTooLarge) => Settings::default(),
        Err(e) => return Err(ReadError::Helper(HelperError::Transport(e))),
    };
    let sim = match r
        .transport
        .run(r.host, &simulate, r.env, SIMULATION_OUTPUT, r.timeout)
        .await
    {
        Ok(o) => parse_simulation(&o.stdout, o.code, false),
        Err(TransportError::OutputTooLarge) => parse_simulation("", Some(0), true),
        Err(e) => return Err(ReadError::Helper(HelperError::Transport(e))),
    };
    let after = scan(r, roots, reg.apt_stamps(), Some(&partial)).await?;
    Ok(judge(&before, &after, &settings, &sim, now))
}

/// Runs `apt_updates` on `host` as the OS row's installed probe, over
/// APT's own trees (review P102-C1).
pub async fn probe(
    host: &ud_core::hosts::HostSpec,
    template: &ud_core::templates::Template,
    staged: Option<crate::helper::StagedHelper>,
    transport: &dyn crate::transport::Transport,
    env: &crate::transport::FixedEnv,
    timeout: std::time::Duration,
    now: chrono::DateTime<chrono::Utc>,
) -> crate::probes::ProbeOutcome {
    use ud_core::evidence::ObsState;
    use ud_core::templates::{APT_ROOTS, Template};
    let Template::AptUpdates { link_roots } = template else {
        return crate::probes::ProbeOutcome::failed(
            ObsState::Unknown,
            "not_renderable",
            template.name().into(),
        );
    };
    let [etc_apt, lists, periodic] = APT_ROOTS.map(str::to_owned);
    let roots = AptRoots {
        etc_apt,
        lists,
        periodic,
        link_roots: link_roots.clone(),
    };
    probe_at(host, &roots, staged, transport, env, timeout, now).await
}

/// The probe over `roots`: APT's own in production, synthetic trees in
/// tests. The claim travels with the observation, `metadata_only` when it
/// is found updates or *No newer*, otherwise `unknown` with its reason.
pub async fn probe_at(
    host: &ud_core::hosts::HostSpec,
    roots: &AptRoots,
    staged: Option<crate::helper::StagedHelper>,
    transport: &dyn crate::transport::Transport,
    env: &crate::transport::FixedEnv,
    timeout: std::time::Duration,
    now: chrono::DateTime<chrono::Utc>,
) -> crate::probes::ProbeOutcome {
    use crate::helper::HelperError;
    use crate::probes::{ProbeOutcome, transport_failure};
    use crate::readers::ReadError;
    use ud_core::evidence::{ObsState, OsClaim};
    let target = format!("{} apt_updates", host.id);
    let r = crate::readers::Reader {
        transport,
        host,
        staged,
        env,
        timeout,
        deny: None,
    };
    let reg = ud_core::templates::ProbeRegistry::builtin();
    let mut o = ProbeOutcome::new(ObsState::Unknown, target.clone());
    match evidence(&r, roots, &reg, now).await {
        Ok(claim) => {
            o.raw = serde_json::to_vec(&claim).unwrap_or_default();
            match &claim {
                OsClaim::Updates { .. } | OsClaim::NoNewer { .. } => {
                    o.state = ObsState::MetadataOnly;
                }
                OsClaim::CantVerify { .. } => o.error_class = Some("apt_cant_verify".into()),
                OsClaim::Unknown { .. } => o.error_class = Some("apt_unknown".into()),
            }
            o.os = Some(claim);
        }
        Err(ReadError::Helper(HelperError::Transport(e))) => return transport_failure(&e, target),
        Err(ReadError::Helper(HelperError::Unstaged)) => {
            o.error_class = Some("reader_unavailable".into());
        }
        Err(e) => {
            o.error_class = Some(crate::readers::failure_class(&e).into());
            o.raw = e.to_string().into_bytes();
        }
    }
    o
}
