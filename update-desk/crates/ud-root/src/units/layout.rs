//! The layout the unit check requires of the search path (review P151,
//! **designer's call**), checked before anything else: the check follows
//! no link but the standard ones, so a unit file, drop-in or directory can
//! only be what its own path says it is.
//!
//! - **Search directories.** Each is walked from `/` down over every part
//!   that exists, whether or not the directory itself does (review
//!   P152-C1): every part is a real directory, but for merged `/usr`'s own
//!   root-owned top-level link (`/lib -> usr/lib`, to a real `/usr/lib`),
//!   followed once, and a directory reached through it is itself a search
//!   directory. Any other link on the way, a dangling one included, or a
//!   file in the way, refuses. The canonical directories, deduplicated, are
//!   the ones read, and every path a package or dpkg names is normalised
//!   against them, so `/lib/systemd/system/x` and
//!   `/usr/lib/systemd/system/x` are one path ([`Layout::canon`]).
//! - **Entries.** Every first-level entry of a search directory, and every
//!   entry of its `*.d`, `*.wants`, `*.requires` and `*.upholds`
//!   directories, is a regular file, a real directory, or a link of one of
//!   two forms:
//!   - a **mask**: a link reading exactly `/dev/null`;
//!   - an **alias or enablement link**, named as a unit, at the first level
//!     or in a dependency directory, reading `<search directory>/<unit
//!     name>` (absolute; the directory a search directory, normalised as
//!     above), or, as systemd's packages and generators write them, the
//!     same place relative: `<unit name>` at the first level, `../<unit
//!     name>` in a dependency directory. One hop: the place it reads is a
//!     regular file or nothing, on disk and in every state the transaction
//!     can leave it in (review P152-C2, [`super::check`]); a dangling
//!     target is fine (a removed unit leaves these).
//!
//!   Anything else, a drop-in that is a link included, is
//!   `unit_link_unsupported`, naming the path. **Honest limit:** a host
//!   where an administrator linked an override in from elsewhere is
//!   refused, by that path.
//! - **Packages** are held to the same forms: a link a downloaded version
//!   or an installed one puts on the search path. At a search directory or
//!   one of its ancestors a package may put only a directory, or merged
//!   `/usr`'s own link: any other link, or a file in a directory's place,
//!   refuses.

use std::os::unix::fs::MetadataExt;

use ud_root_proto::Refusal;

use super::check::{Disk, Ent, list_dir};
use super::names::Name;
use super::{DEP_SUFFIXES, DROPIN_SUFFIX, SEARCH_PATH, Source, UnitRefusal, owner_of_dir};

/// The top-level links merged `/usr` makes (`/lib -> usr/lib`).
const MERGED: [&str; 4] = ["/lib", "/lib64", "/bin", "/sbin"];

/// Where a link sits on the search path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Position {
    /// `<dir>/<name>`.
    Top,
    /// `<dir>/<owner>.d/<name>`.
    DropIn,
    /// `<dir>/<owner>.wants/<name>` (or `.requires`, `.upholds`).
    Deps,
    /// Anywhere else below a search directory.
    Other,
}

/// The canonical search directories.
#[derive(Debug, Clone)]
pub(crate) struct Layout {
    /// Those that exist, in [`SEARCH_PATH`] order, each once: the ones read.
    pub dirs: Vec<&'static str>,
    /// Every canonical search directory, existing or not: where a path or
    /// link target is on the search path.
    known: Vec<&'static str>,
    /// A written search directory and the canonical one it is.
    map: Vec<(&'static str, &'static str)>,
}

fn unsupported(path: &str, source: &Source) -> UnitRefusal {
    UnitRefusal::new(
        Refusal::UnitLinkUnsupported,
        Some(path.to_owned()),
        source.clone(),
    )
}

/// Whether `/X` is merged `/usr`'s own link: one of [`MERGED`], a link
/// owned by root reading `usr/X` or `/usr/X`, to a real directory.
pub(crate) fn merged_link(x: &str) -> bool {
    let Ok(m) = std::fs::symlink_metadata(x) else {
        return false;
    };
    let target = std::fs::read_link(x).ok();
    let reads = target.as_ref().and_then(|t| t.to_str());
    let real_dir = |p: &str| std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_dir());
    MERGED.contains(&x)
        && m.file_type().is_symlink()
        && m.uid() == 0
        && (reads == Some(&format!("usr{x}")[..]) || reads == Some(&format!("/usr{x}")[..]))
        && real_dir("/usr")
        && real_dir(&format!("/usr{x}"))
}

/// Walks search directory `d` from `/` down over every part that exists
/// (review P152-C1): each must be a real directory, but for merged
/// `/usr`'s own top-level link, followed once. The rest of the path may be
/// absent. Returns the path as reached (with no link in it) and whether it
/// exists; a link anywhere else, or a file in the way, refuses.
fn walk(d: &str) -> Result<(String, bool), UnitRefusal> {
    let parts: Vec<&str> = d.split('/').filter(|c| !c.is_empty()).collect();
    let mut at = String::new();
    for (i, c) in parts.iter().enumerate() {
        let next = format!("{at}/{c}");
        match std::fs::symlink_metadata(&next) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok((format!("{at}/{}", parts[i..].join("/")), false));
            }
            Err(_) => return Err(unsupported(d, &Source::Disk)),
            Ok(m) if m.file_type().is_symlink() => {
                if i == 0 && merged_link(&next) {
                    at = format!("/usr{next}");
                } else {
                    return Err(unsupported(d, &Source::Disk));
                }
            }
            Ok(m) if m.file_type().is_dir() => at = next,
            Ok(_) => return Err(unsupported(d, &Source::Disk)),
        }
    }
    Ok((at, true))
}

/// Whether `p` is a search directory as written, or an ancestor of one.
pub(crate) fn at_or_above(p: &str) -> bool {
    SEARCH_PATH
        .iter()
        .any(|s| *s == p || s.strip_prefix(p).is_some_and(|r| r.starts_with('/')))
}

/// Whether a link a package puts at `p` is merged `/usr`'s own.
fn merged_form(p: &str, target: &str) -> bool {
    MERGED.contains(&p) && (target == format!("usr{p}") || target == format!("/usr{p}"))
}

impl Layout {
    pub(crate) fn load() -> Result<Layout, UnitRefusal> {
        let mut dirs: Vec<&'static str> = Vec::new();
        let mut map = Vec::new();
        for &d in &SEARCH_PATH {
            let (reached, exists) = walk(d)?;
            let canonical = if reached == d {
                d
            } else {
                // Through merged `/usr`'s link: to another search directory
                // only, existing or not.
                match SEARCH_PATH.iter().find(|s| **s == reached) {
                    Some(&e) => {
                        map.push((d, e));
                        e
                    }
                    None => return Err(unsupported(d, &Source::Disk)),
                }
            };
            if exists && !dirs.contains(&canonical) {
                dirs.push(canonical);
            }
        }
        let known = SEARCH_PATH
            .iter()
            .copied()
            .filter(|s| !map.iter().any(|(w, _)| w == s))
            .collect();
        Ok(Layout { dirs, known, map })
    }

    /// `p` with a written search directory replaced by the canonical one.
    pub(crate) fn canon(&self, p: &str) -> String {
        for (w, c) in &self.map {
            if p == *w {
                return (*c).to_owned();
            }
            if let Some(rest) = p.strip_prefix(w).filter(|r| r.starts_with('/')) {
                return format!("{c}{rest}");
            }
        }
        p.to_owned()
    }

    /// The canonical search directory `p` (canonical) lies in, and where.
    pub(crate) fn position(&self, p: &str) -> Option<(&'static str, Position, String)> {
        for &d in &self.known {
            let Some(rest) = p.strip_prefix(d).and_then(|r| r.strip_prefix('/')) else {
                continue;
            };
            let parts: Vec<&str> = rest.split('/').collect();
            let pos = match parts[..] {
                [_] => Position::Top,
                [c, _] if owner_of_dir(c).is_some() => {
                    if c.ends_with(DROPIN_SUFFIX) {
                        Position::DropIn
                    } else {
                        Position::Deps
                    }
                }
                _ => Position::Other,
            };
            return Some((d, pos, parts.last().copied().unwrap_or_default().to_owned()));
        }
        None
    }

    /// Where a link named `name` at `pos` in search directory `dir`,
    /// reading `target`, leads, if it is an alias or enablement link of a
    /// standard form; `Some(None)` for a mask; `None` for anything else.
    pub(crate) fn link_target(
        &self,
        dir: &str,
        pos: Position,
        name: &str,
        target: &str,
    ) -> Option<Option<String>> {
        if target == "/dev/null" {
            return Some(None);
        }
        if !matches!(pos, Position::Top | Position::Deps) || Name::parse(name).is_none() {
            return None;
        }
        let unit = |s: &str| !s.contains('/') && Name::parse(s).is_some();
        let at = if target.starts_with('/') {
            let (d, base) = target.rsplit_once('/')?;
            let d = self.canon(d);
            if !self.known.contains(&d.as_str()) || !unit(base) {
                return None;
            }
            format!("{d}/{base}")
        } else {
            let base = match pos {
                Position::Top => target,
                _ => target.strip_prefix("../")?,
            };
            if !unit(base) {
                return None;
            }
            format!("{dir}/{base}")
        };
        Some(Some(at))
    }

    /// Decision 44's vendor enablement fragment belongs to its parent
    /// target, not to the service named by the link. Deliberately narrow:
    /// only these three targets, wants/requires, and the standard same-name
    /// relative link to another special unit in the same vendor directory.
    pub(crate) fn special_boot_dependency(
        &self,
        path: &str,
        link: &str,
    ) -> Option<(String, String)> {
        let path = self.canon(path);
        let (dir, Position::Deps, name) = self.position(&path)? else {
            return None;
        };
        if !matches!(dir, "/usr/lib/systemd/system" | "/lib/systemd/system")
            || !ud_root_proto::SYSTEMD_SPECIAL_UNITS.contains(&name.as_str())
            || link != format!("../{name}")
        {
            return None;
        }
        let parent = path
            .strip_prefix(dir)?
            .strip_prefix('/')?
            .split_once('/')?
            .0;
        let owner = parent
            .strip_suffix(".wants")
            .or_else(|| parent.strip_suffix(".requires"))?;
        if !matches!(
            owner,
            "system-update.target" | "storage-target-mode.target" | "initrd.target"
        ) {
            return None;
        }
        Some((format!("{dir}/{owner}"), format!("{dir}/{name}")))
    }

    /// The precondition over the search path on disk: every entry a regular
    /// file, a real directory, a mask or a one-hop alias or enablement link.
    /// Returns every alias or enablement link with the place it reads, for
    /// the one-hop check across the whole transaction
    /// ([`super::check`], review P152-C2).
    pub(crate) fn precondition(&self, disk: &Disk) -> Result<Vec<(String, String)>, UnitRefusal> {
        let mut links = Vec::new();
        for l in &disk.dirs {
            for (name, ent) in &l.entries {
                let path = format!("{}/{name}", l.dir);
                if let Some(at) = self.entry_ok(l.dir, Position::Top, name, ent, &path)? {
                    links.push((path.clone(), at));
                }
                if *ent == Ent::Dir && owner_of_dir(name).is_some() {
                    let pos = if name.ends_with(DROPIN_SUFFIX) {
                        Position::DropIn
                    } else if DEP_SUFFIXES.iter().any(|s| name.ends_with(s)) {
                        Position::Deps
                    } else {
                        continue;
                    };
                    for (sub, e) in list_dir(&path)?.unwrap_or_default() {
                        let entry = format!("{path}/{sub}");
                        if let Some(at) = self.entry_ok(l.dir, pos, &sub, &e, &entry)? {
                            links.push((entry, at));
                        }
                    }
                }
            }
        }
        Ok(links)
    }

    /// An entry's form; for an alias or enablement link, the place it reads.
    fn entry_ok(
        &self,
        dir: &str,
        pos: Position,
        name: &str,
        ent: &Ent,
        path: &str,
    ) -> Result<Option<String>, UnitRefusal> {
        match ent {
            Ent::File | Ent::Dir => Ok(None),
            Ent::Other => Err(unsupported(path, &Source::Disk)),
            Ent::Link(t) => self
                .link_target(dir, pos, name, t)
                .ok_or_else(|| unsupported(path, &Source::Disk)),
        }
    }

    /// A link a package puts at `p` (canonical) reading `target`, owned by
    /// root as the archive (or the disk) records it if `root_owned`:
    /// `Ok(None)` for a mask, merged `/usr`'s own link or a link off the
    /// search path; `Ok(Some(at))` for an alias or enablement link reading
    /// `at`; `Err` for any other form. At a search directory or one of its
    /// ancestors only merged `/usr`'s link passes, and only when it changes
    /// nothing (review P153): the same spelling, owned by root, no dpkg
    /// statoverride naming it, and the disk already merged by that same
    /// verified link. A download that would merge `/usr` itself, where the
    /// disk's `/X` is absent or a real directory, is refused rather than
    /// modelled.
    pub(crate) fn package_link(
        &self,
        p: &str,
        target: &str,
        root_owned: bool,
        overrides: &Overrides,
    ) -> Result<Option<String>, ()> {
        if at_or_above(p) {
            let already = self
                .map
                .iter()
                .any(|(w, _)| w.strip_prefix(p).is_some_and(|r| r.starts_with('/')));
            let overridden = overrides.names(p);
            return if merged_form(p, target) && already && root_owned && !overridden {
                Ok(None)
            } else {
                Err(())
            };
        }
        let Some((dir, pos, name)) = self.position(p) else {
            return Ok(None);
        };
        self.link_target(dir, pos, &name, target).ok_or(())
    }
}

/// The key dpkg files a statoverride record's path under (review
/// P251-C1): `fsys_hash_find_node` skips every leading `/` and `./` (its
/// `path_skip_slash_dotslash`) and puts one `/` in front; nothing else is
/// normalised, so `/./opt//x` is `/opt//x`, which no archive path equals.
/// Recalled from dpkg's `lib/dpkg/fsys-hash.c` and `path.c`, and in line
/// with the reviewer's reading of dpkg 1.22.22.
pub(crate) fn statoverride_key(p: &str) -> String {
    let mut rest = p;
    loop {
        if let Some(r) = rest.strip_prefix('/') {
            rest = r;
        } else if let Some(r) = rest.strip_prefix("./") {
            rest = r;
        } else {
            break;
        }
    }
    format!("/{rest}")
}

/// dpkg's statoverride database.
const STATOVERRIDE: &str = "/var/lib/dpkg/statoverride";

/// dpkg's statoverride database, as raw bytes (review P155). The check
/// does not judge whether it is well formed: dpkg refuses a malformed
/// database itself ("statoverride file is missing final newline", "syntax
/// error in statoverride file", "multiple statoverrides present for file",
/// and so on) and stops reading it. It only finds every record dpkg could
/// read as naming a merged-`/usr` link, over-approximating
/// ([`Overrides::names`]). No file, no overrides; a database that is not a
/// regular file, cannot be opened or read, or exceeds 16 MiB refuses.
/// Bytes, not text: content that is not UTF-8 is matched like any other.
pub(crate) struct Overrides {
    db: Vec<u8>,
}

pub(crate) fn statoverrides() -> Result<Overrides, UnitRefusal> {
    let bad = || unsupported(STATOVERRIDE, &Source::Disk);
    let f = match crate::checks::open_regular(STATOVERRIDE) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Overrides { db: Vec::new() });
        }
        Err(_) => return Err(bad()),
    };
    let db = crate::checks::read_capped(f, 16 << 20)
        .map_err(|_| bad())?
        .ok_or_else(bad)?;
    Ok(Overrides { db })
}

/// What the normalised path from some position to the end of a line holds:
/// whether a `..` component occurs anywhere, and its first real components
/// (at most three: more than two can match nothing). `Copy`, no allocation.
#[derive(Clone, Copy, Default)]
struct Rest<'a> {
    dotdot: bool,
    comps: [&'a [u8]; 3],
    n: usize,
}

impl<'a> Rest<'a> {
    /// `c` (one component, `/`-free) in front of `self`.
    fn after(self, c: &'a [u8]) -> Rest<'a> {
        let mut r = Rest {
            dotdot: self.dotdot || c == b"..",
            ..Rest::default()
        };
        if !c.is_empty() && c != b"." && c != b".." {
            r.comps[0] = c;
            r.n = 1;
        }
        for &k in &self.comps[..self.n] {
            if r.n == 3 {
                break;
            }
            r.comps[r.n] = k;
            r.n += 1;
        }
        r
    }

    /// Names `/X`: `X` or `usr/X`, or any `..`.
    fn names(self, x: &[u8]) -> bool {
        self.dotdot
            || (self.n == 1 && self.comps[0] == x)
            || (self.n == 2 && self.comps[0] == b"usr" && self.comps[1] == x)
    }
}

impl Overrides {
    /// Review P249-C1, P251-C1: the trust dpkg's statoverride database
    /// gives the directory it installs at `path` (an archive path, as
    /// normalised: absolute, no `.`, `..` or repeated slash). The lookup
    /// mirrors dpkg's key ([`statoverride_key`]): exactly that path, with
    /// no `/lib` and `/usr/lib` aliasing. `Some(true)` if exactly one
    /// record matches and gives it to `root` (or `#0`) with a mode no group
    /// or other can write; `Some(false)` if it does not, its mode does not
    /// parse, or more than one record matches (dpkg refuses such a
    /// database, and which it would take cannot be told); `None` if none
    /// does. A line that is not four fields is skipped: dpkg refuses such
    /// a database and applies none of it.
    pub(crate) fn dir_override(&self, path: &str) -> Option<bool> {
        let text = String::from_utf8_lossy(&self.db);
        let mut matched: Vec<bool> = Vec::new();
        for line in text.split(['\n', '\0']) {
            let mut f = line.splitn(4, ' ');
            let (Some(owner), Some(_), Some(mode), Some(p)) =
                (f.next(), f.next(), f.next(), f.next())
            else {
                continue;
            };
            if statoverride_key(p) != path {
                continue;
            }
            matched.push(
                matches!(owner, "root" | "#0")
                    && u32::from_str_radix(mode, 8).is_ok_and(|m| m & 0o022 == 0),
            );
        }
        match matched[..] {
            [] => None,
            [one] => Some(one),
            _ => Some(false),
        }
    }

    /// Full paths for decision 44's proof, unlike `names`' top-level links.
    /// The relevant paths contain no spaces: only the suffix after the last
    /// field separator can match. Normalise slashes/dots, conservatively
    /// reject any `..`, and treat /lib and /usr/lib spellings alike. The scan
    /// is linear in database size, including malformed and non-UTF-8 records.
    pub(crate) fn names_path(&self, path: &str) -> bool {
        let expected: Vec<_> = path
            .as_bytes()
            .split(|&b| b == b'/')
            .filter(|c| !c.is_empty())
            .collect();
        let unmerged = expected
            .strip_prefix(&[b"usr".as_slice()])
            .unwrap_or(&expected);
        self.db.split(|&b| b == b'\n' || b == 0).any(|line| {
            let Some(at) = line.iter().rposition(|&b| b == b' ') else {
                return false;
            };
            let mut parts = Vec::new();
            let mut overflow = false;
            for c in line[at + 1..].split(|&b| b == b'/') {
                if c == b".." {
                    return true;
                }
                if !c.is_empty() && c != b"." {
                    // Retain only enough components to rule out a match;
                    // still scan the tail for conservative `..` refusal.
                    if parts.len() <= expected.len() {
                        parts.push(c);
                    } else {
                        overflow = true;
                    }
                }
            }
            !overflow && parts.strip_prefix(&[b"usr".as_slice()]).unwrap_or(&parts) == unmerged
        })
    }

    /// Whether some record could name the merged link `/X` (as `X` or
    /// `usr/X`, review P155): the database is cut into lines at every
    /// newline and every NUL (dpkg looks a path up as a C string, so a NUL
    /// ends it, review P156; the part after one is read as a line too), an
    /// unterminated last line included, and from just after each space the
    /// rest of the line is a candidate path, normalised as dpkg would strip
    /// it and more: leading `/` and `./` runs stripped, `//` collapsed, `.`
    /// components and a trailing `/` dropped. A `..` component anywhere
    /// matches. Matching more than dpkg only refuses more. One right-to-left
    /// scan a line: linear time, constant memory (review P156).
    pub(crate) fn names(&self, link: &str) -> bool {
        let x = link.trim_start_matches('/').as_bytes();
        self.db
            .split(|&b| b == b'\n' || b == 0)
            .any(|line| line_names(line, x))
    }
}

fn line_names(line: &[u8], x: &[u8]) -> bool {
    // `rest` sums up the components after `slash`, the nearest `/` to the
    // right of the position reached.
    let mut rest = Rest::default();
    let mut slash = line.len();
    for i in (0..line.len()).rev() {
        match line[i] {
            b'/' => {
                rest = rest.after(&line[i + 1..slash]);
                slash = i;
            }
            b' ' if rest.after(&line[i + 1..slash]).names(x) => return true,
            _ => {}
        }
    }
    false
}

/// A link's target is the end of the chain: a regular file, or nothing.
pub(crate) fn one_hop(at: &str) -> bool {
    match std::fs::symlink_metadata(at) {
        Ok(m) => m.file_type().is_file(),
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> Layout {
        Layout {
            dirs: vec!["/etc/systemd/system"],
            known: vec!["/etc/systemd/system", "/usr/lib/systemd/system"],
            map: vec![("/lib/systemd/system", "/usr/lib/systemd/system")],
        }
    }

    /// Review P251-C1: dpkg's key, and the trust a record gives.
    #[test]
    fn statoverride_directory_records() {
        assert_eq!(statoverride_key("/opt/app"), "/opt/app");
        assert_eq!(statoverride_key("/./opt/app"), "/opt/app");
        assert_eq!(statoverride_key("//.//./opt/app"), "/opt/app");
        assert_eq!(statoverride_key("./opt/app"), "/opt/app");
        assert_eq!(statoverride_key("/opt/./app"), "/opt/./app");
        assert_eq!(statoverride_key("/opt//app"), "/opt//app");
        let db = |text: &str| Overrides {
            db: text.as_bytes().to_vec(),
        };
        let path = "/opt/app/staging";
        assert_eq!(db("").dir_override(path), None);
        assert_eq!(
            db("root root 0755 /opt/app/staging\n").dir_override(path),
            Some(true)
        );
        assert_eq!(
            db("#0 #0 750 /./opt/app/staging\n").dir_override(path),
            Some(true)
        );
        assert_eq!(
            db("#1000 #0 755 /./opt/app/staging\n").dir_override(path),
            Some(false)
        );
        assert_eq!(
            db("root root 0775 /opt/app/staging\n").dir_override(path),
            Some(false)
        );
        assert_eq!(
            db("root root 07x5 /opt/app/staging\n").dir_override(path),
            Some(false)
        );
        // Two records for one key: refused, whatever each says.
        assert_eq!(
            db("root root 0755 /opt/app/staging\nroot root 0755 //opt/app/staging\n")
                .dir_override(path),
            Some(false)
        );
        // No aliasing: a record for the other spelling is no record.
        let lib = "/usr/lib/demo/staging";
        assert_eq!(
            db("root root 0755 /lib/demo/staging\n").dir_override(lib),
            None
        );
        // Not dpkg's key either.
        assert_eq!(
            db("root root 0755 /opt/./app/staging\n").dir_override(path),
            None
        );
    }

    #[test]
    fn full_statoverride_paths_and_merged_spellings() {
        let path = "/usr/lib/systemd/system/initrd.target.wants/systemd-battery-check.service";
        for p in [
            path.to_owned(),
            path.replacen("/usr/lib", "/lib", 1),
            path.replace('/', "//"),
            format!(".{path}/."),
            format!("{path}\0ignored"),
            format!("{path}/../elsewhere"),
        ] {
            let o = Overrides {
                db: format!("demo root 755 {p}\n").into_bytes(),
            };
            assert!(o.names_path(path), "{p:?}");
            assert!(o.names_path(&path.replacen("/usr/lib", "/lib", 1)), "{p:?}");
        }
        for p in [
            format!("{path}.other"),
            format!("{path}/other"),
            "/opt/demo".to_owned(),
        ] {
            let o = Overrides {
                db: format!("demo root 755 {p}\n").into_bytes(),
            };
            assert!(!o.names_path(path), "{p:?}");
        }
    }

    #[test]
    fn standard_link_forms() {
        let l = layout();
        let d = "/etc/systemd/system";
        let ok = |pos, name, t| l.link_target(d, pos, name, t);
        assert_eq!(ok(Position::Top, "a.service", "/dev/null"), Some(None));
        assert_eq!(ok(Position::DropIn, "x.conf", "/dev/null"), Some(None));
        assert_eq!(
            ok(
                Position::Top,
                "alias.service",
                "/usr/lib/systemd/system/demo.service"
            ),
            Some(Some("/usr/lib/systemd/system/demo.service".into()))
        );
        // Merged `/usr`'s written form is the same place.
        assert_eq!(
            ok(
                Position::Deps,
                "demo.service",
                "/lib/systemd/system/demo.service"
            ),
            Some(Some("/usr/lib/systemd/system/demo.service".into()))
        );
        assert_eq!(
            ok(Position::Top, "ctrl-alt-del.target", "reboot.target"),
            Some(Some("/etc/systemd/system/reboot.target".into()))
        );
        assert_eq!(
            ok(Position::Deps, "demo.service", "../demo.service"),
            Some(Some("/etc/systemd/system/demo.service".into()))
        );
        for (pos, name, t) in [
            (
                Position::DropIn,
                "x.conf",
                "/usr/lib/systemd/system/shared.conf",
            ),
            (
                Position::DropIn,
                "x.conf",
                "/usr/lib/systemd/system/demo.service",
            ),
            (Position::Top, "demo.service.d", "/opt/d"),
            (
                Position::Top,
                "demo.service.d",
                "/usr/lib/systemd/system/demo.service",
            ),
            (Position::Top, "demo.service", "/opt/demo/demo.service"),
            (Position::Top, "demo.service", "../system/demo.service"),
            (Position::Top, "demo.service", "./demo.service"),
            (
                Position::Top,
                "demo.service",
                "/usr/lib/systemd/system/../x/demo.service",
            ),
            (
                Position::Top,
                "demo.service",
                "/usr/lib/systemd/system//demo.service",
            ),
            (
                Position::Top,
                "demo.service",
                "/usr/lib/systemd/system/shared.conf",
            ),
            (
                Position::Top,
                "demo.service",
                "/usr/lib/systemd/user/demo.service",
            ),
            (Position::Deps, "demo.service", "demo.service"),
            (Position::Deps, "demo.service", "../../demo.service"),
            (
                Position::Other,
                "demo.service",
                "/usr/lib/systemd/system/demo.service",
            ),
            (
                Position::Top,
                "README",
                "/usr/lib/systemd/system/demo.service",
            ),
        ] {
            assert_eq!(l.link_target(d, pos, name, t), None, "{pos:?} {name} {t}");
        }
    }

    fn db(text: &[u8]) -> Overrides {
        Overrides { db: text.to_vec() }
    }

    #[test]
    fn statoverride_records_naming_the_link() {
        for path in [
            "/lib",
            "/./lib",
            "//lib",
            "/lib/",
            "/./usr/./lib",
            "/usr//lib",
            "/../lib",
            "lib",
            "./usr/lib",
            "/usr/lib",
            "/srv/../x",
            "/a/b/c/../lib",
            "/lib\0ignored",
            "/./lib\0ignored",
            "/usr/lib\0ignored",
        ] {
            for line in [
                format!("root root 0755 {path}\n"),
                format!("root  root   0755   {path}\n"),
                format!("demo$ root 750 {path}"),
            ] {
                assert!(db(line.as_bytes()).names("/lib"), "{line:?}");
            }
        }
        for path in [
            "/usr/lib/foo",
            "/library",
            "/srv/lib",
            "/usr/lib64",
            "/lib/x",
            "/bin",
            // After a NUL, `lib` stands alone with no space before it: no
            // record dpkg reads names it (review P156).
            "/srv/x\0lib",
            "/",
            "",
        ] {
            let line = format!("root root 0755 {path}\n");
            assert!(!db(line.as_bytes()).names("/lib"), "{line:?}");
        }
        // Several lines, an unterminated last one, bytes that are not UTF-8,
        // and an empty database.
        let many = b"root root 0755 /usr/bin/demo\n\xff\xfe /x\nroot root 0755 /./lib";
        assert!(db(many).names("/lib"));
        assert!(!db(&many[..many.len() - 6]).names("/lib"));
        assert!(!db(b"").names("/lib"));
        // An empty line, spaces alone, a lone `/`, and a path at a line's
        // start (no record has its path first).
        for text in [
            &b"\n\n"[..],
            b"     \n",
            b"/\n",
            b" / \n",
            b"/lib\n",
            b"lib",
        ] {
            assert!(
                !db(text).names("/lib"),
                "{:?}",
                String::from_utf8_lossy(text)
            );
        }
        // A NUL ends a line: what follows is read as one too.
        assert!(db(b"root root 0755 /srv\0x root root 0755 /lib\n").names("/lib"));
        // The link in question decides: `/bin`'s records name `/bin`.
        assert!(db(b"root root 0755 /usr/bin\n").names("/bin"));
        assert!(!db(b"root root 0755 /usr/bin\n").names("/lib"));
    }

    #[test]
    fn paths_normalised_and_placed() {
        let l = layout();
        assert_eq!(
            l.canon("/lib/systemd/system/demo.service"),
            "/usr/lib/systemd/system/demo.service"
        );
        assert_eq!(l.canon("/lib/systemd/system"), "/usr/lib/systemd/system");
        assert_eq!(l.canon("/lib/systemd/systemx/a"), "/lib/systemd/systemx/a");
        assert_eq!(l.canon("/opt/a"), "/opt/a");
        let pos = |p| l.position(p).map(|x| x.1);
        assert_eq!(pos("/etc/systemd/system/a.service"), Some(Position::Top));
        assert_eq!(
            pos("/etc/systemd/system/a.service.d/x.conf"),
            Some(Position::DropIn)
        );
        assert_eq!(
            pos("/etc/systemd/system/a.target.wants/b.service"),
            Some(Position::Deps)
        );
        assert_eq!(
            pos("/etc/systemd/system/other/b.service"),
            Some(Position::Other)
        );
        assert_eq!(
            pos("/etc/systemd/system/a.service.d/x/y.conf"),
            Some(Position::Other)
        );
        assert_eq!(pos("/opt/a.service"), None);
    }
}
