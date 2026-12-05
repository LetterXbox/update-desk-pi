//! Where a package's path lands (audit W-M3, **designer's call: refuse**).
//!
//! dpkg writes a package's path through the host's directory links: on
//! Debian `/var/run` links to `/run`, so `./var/run/systemd/system/x.service`
//! lands in `/run/systemd/system`. The unit check selects files by the path
//! a package names, so such a file would escape it. Every path a package of
//! the set names (each entry of a downloaded version, a hard link's target,
//! each path an installed version lists) is therefore resolved here, as
//! root sees the file system now, and refused (`unit_link_unsupported`,
//! naming the package's path) when it lands on, below or above the unit or
//! generator directories through any link but merged `/usr`'s own.
//!
//! **Why refuse, not canonicalise.** The layout ([`super::layout`]) follows
//! no link but merged `/usr`'s, so a unit file can only be what its own
//! path says; that stays true, and nothing in the check (its exemptions by
//! canonical path, its one-hop rule, its hard-link rule) has to learn a
//! second name for a file. Debian policy, as we recall it (not checked
//! here), has packages ship nothing in `/var/run` or `/run`; a read-only
//! scan of a Debian 13 host's 110 785 installed paths found none landing
//! near the unit directories through a link, and no link on any path that
//! is not root's.
//!
//! **The walk.** From `/`, one component at a time, each opened from its
//! directory's descriptor without following it (`O_PATH | O_NOFOLLOW`),
//! and its type and owner read from that descriptor (`statx`,
//! `AT_EMPTY_PATH`); a directory's descriptor serves the next component. A
//! link is followed only if root owns it, at most [`MAX_HOPS`] times, its
//! target read from the same descriptor (`readlinkat(fd, "")`), so nothing
//! can be swapped between the owner's check and the read; merged `/usr`'s
//! own top-level link
//! ([`super::layout::merged_link`]) is the layout's canonical form, and
//! every other link followed marks the landing [`Landing::Linked`]. A link
//! that is not root's cannot be judged without following it, so its path
//! is [`Landing::Unknown`] and refused, wherever it might lead. Below a
//! component that does not exist, the rest is taken as written (dpkg will
//! make real directories there), `..` included.
//!
//! **Links the transaction ships.** A link a downloaded version puts
//! outside the unit directories, whose target lands on, below or above
//! them, is refused unless the same root-owned link, with the same target,
//! is on disk already (base-files' own `/var/run -> /run`, and `systemd`'s
//! `systemd-sysroot-fstab-check`, the two such links that scan found):
//! another package's file could otherwise land through it before the disk
//! shows it. **Honest limit:** a package whose first install brings such a
//! link is refused, naming it.
//!
//! **Paths dpkg writes** (review P247) are walked strictly
//! ([`Lander::strict`]): every directory on the way must not let an
//! account other than root replace or create the entry the path takes in
//! it ([`replaceable`]), so no such account can swap in a link between the
//! check and the unpack; an existing directory's default ACL granting
//! write counts too, and the directories those paths go through are
//! recorded ([`Traversed`]) so that a directory the transaction ships there
//! is judged by its header (review P249-C1). Conffiles are walked with their last link
//! followed, as dpkg writes through it; a diversion's destination is
//! walked as the path written.
//!
//! **Honest limit.** The walk reads the file system before the
//! installation: a link root's own processes make afterwards is outside
//! it, as for the rest of the check.

use std::collections::{BTreeMap, VecDeque};
use std::os::fd::{AsFd, OwnedFd};

use rustix::fs::{self as rfs, AtFlags, FileType, Mode, OFlags, StatxFlags};
use rustix::io::Errno;

use super::layout::{at_or_above, merged_link};
use super::{GENERATOR_PATH, SEARCH_PATH};

/// Links followed for one path at most, as the kernel's `MAXSYMLINKS`.
pub(crate) const MAX_HOPS: usize = 40;

/// Where a path lands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Landing {
    /// Through no link but merged `/usr`'s own: the path as reached.
    Plain(String),
    /// Through another root-owned link: where it lands.
    Linked(String),
    /// A link not root's, too many links, or a file system error: cannot
    /// be judged.
    Unknown,
}

impl Landing {
    pub(crate) fn path(&self) -> Option<&str> {
        match self {
            Landing::Plain(p) | Landing::Linked(p) => Some(p),
            Landing::Unknown => None,
        }
    }

    fn join(&self, name: &str) -> Landing {
        let at = |p: &str| {
            if p == "/" {
                format!("/{name}")
            } else {
                format!("{p}/{name}")
            }
        };
        match self {
            Landing::Plain(p) => Landing::Plain(at(p)),
            Landing::Linked(p) => Landing::Linked(at(p)),
            Landing::Unknown => Landing::Unknown,
        }
    }
}

/// Whether `p` is on or below a unit or generator directory, or at or
/// above a unit directory, `/` included (review P247-C1): where the check
/// must see a file by its own name.
pub(crate) fn near_units(p: &str) -> bool {
    p == "/"
        || at_or_above(p)
        || SEARCH_PATH
            .iter()
            .chain(GENERATOR_PATH.iter())
            .any(|d| p == *d || p.strip_prefix(d).is_some_and(|r| r.starts_with('/')))
}

fn open_dir(at: rustix::fd::BorrowedFd<'_>, name: &str) -> Result<OwnedFd, Errno> {
    rfs::openat(
        at,
        name,
        OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
}

/// `name` in `at` itself, whatever it is, a link not followed (`O_PATH |
/// O_NOFOLLOW`): a directory's descriptor serves the next component, a
/// link's is read with `readlinkat(fd, "")`.
fn open_entry(at: rustix::fd::BorrowedFd<'_>, name: &str) -> Result<OwnedFd, Errno> {
    rfs::openat(
        at,
        name,
        OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
}

/// What decides whether an account other than root can replace or create
/// a directory's entries (review P247-C3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Trust {
    pub uid: u32,
    /// The permission bits, the sticky bit among them.
    pub mode: u32,
    /// An access ACL grants write to someone but the owner root.
    pub acl_write: bool,
    /// A default ACL grants it: directories created inside inherit it
    /// (review P249-C1).
    pub default_write: bool,
}

/// The POSIX access ACL's tags (`acl_ea.h`).
const ACL_USER: u16 = 0x02;
const ACL_GROUP_OBJ: u16 = 0x04;
const ACL_GROUP: u16 = 0x08;
const ACL_OTHER: u16 = 0x20;
const ACL_WRITE: u16 = 0x02;

/// Whether the `system.posix_acl_access` value `v` grants write to a named
/// user other than root, to the owning or a named group, or to others
/// (the mask ignored, so stricter than the kernel). Malformed counts as
/// granting it.
pub(crate) fn acl_grants_write(v: &[u8]) -> bool {
    if v.len() < 4 || !(v.len() - 4).is_multiple_of(8) || v[..4] != 2u32.to_le_bytes() {
        return true;
    }
    v[4..].as_chunks::<8>().0.iter().any(|e| {
        let tag = u16::from_le_bytes([e[0], e[1]]);
        let perm = u16::from_le_bytes([e[2], e[3]]);
        let id = u32::from_le_bytes([e[4], e[5], e[6], e[7]]);
        perm & ACL_WRITE != 0
            && (matches!(tag, ACL_GROUP_OBJ | ACL_GROUP | ACL_OTHER)
                || (tag == ACL_USER && id != 0))
    })
}

/// The directory `fd`'s [`Trust`], read through it.
fn trust_of(fd: &OwnedFd) -> Option<Trust> {
    let st = rfs::statx(
        fd,
        "",
        AtFlags::EMPTY_PATH,
        StatxFlags::TYPE | StatxFlags::MODE | StatxFlags::UID,
    )
    .ok()?;
    // `O_PATH` serves no extended attribute: the same directory, opened.
    let d = rfs::openat(
        fd,
        ".",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .ok()?;
    let grants = |name: &str| -> Option<bool> {
        let mut buf = vec![0u8; 4096];
        match rfs::fgetxattr(&d, name, &mut buf[..]) {
            Ok(n) => Some(acl_grants_write(&buf[..n])),
            Err(Errno::NODATA | Errno::NOTSUP) => Some(false),
            Err(_) => None,
        }
    };
    Some(Trust {
        uid: st.stx_uid,
        mode: u32::from(st.stx_mode) & 0o7777,
        acl_write: grants("system.posix_acl_access")?,
        default_write: grants("system.posix_acl_default")?,
    })
}

/// Whether an account other than root can replace, or create, the entry
/// of directory `d` that the path goes through, whose owner is `child`
/// (`None`: absent): `d` is not root's, an access ACL grants write, or
/// group or others can write it, unless it is sticky and the entry exists
/// and is root's (review P247-C3); or a default ACL grants write, which a
/// directory created inside inherits (review P249-C1).
pub(crate) fn replaceable(d: &Trust, child: Option<u32>) -> bool {
    d.uid != 0
        || d.acl_write
        || d.default_write
        || (d.mode & 0o022 != 0 && !(d.mode & 0o1000 != 0 && child == Some(0)))
}

/// Whether a directory a package's archive puts at a path dpkg writes
/// through leaves its entries to root alone (review P249-C1): owned by
/// root in the archive, and not writable by group or others, sticky or
/// not (the entry below it is not there yet to be root's).
pub(crate) fn archive_dir_trusted(root_owned: bool, mode: u32) -> bool {
    root_owned && mode & 0o022 == 0
}

/// A walk's result: where it lands, and the [`Trust`] of the last
/// directory reached, if it exists.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Walked {
    landing: Landing,
    last: Option<Trust>,
}

/// Resolves the absolute `path` (`..` taken as the kernel takes it,
/// against the resolved prefix), following its last component too if
/// `follow_last`. With `strict`, every existing directory the walk goes
/// through must not let an account other than root replace or create the
/// entry the path takes in it ([`replaceable`]), the last component's
/// included; otherwise [`Landing::Unknown`]. With `trace`, every entry the
/// walk uses is recorded as it is reached, by the path it is reached at:
/// each component, the ones a later `..` removes and those of a link's
/// target among them (review P251-C4).
fn walk(path: &str, follow_last: bool, strict: bool, trace: Option<&Traversed>) -> Walked {
    let unknown = Walked {
        landing: Landing::Unknown,
        last: None,
    };
    let Ok(root) = open_dir(rfs::CWD, "/") else {
        return unknown;
    };
    let root_trust = if strict {
        match trust_of(&root) {
            Some(t) => Some(t),
            None => return unknown,
        }
    } else {
        None
    };
    let mut queue: VecDeque<String> = path.split('/').map(str::to_owned).collect();
    // The resolved prefix: each name with its directory (and, with
    // `strict`, its trust), until a missing component, after which names
    // are taken as written.
    type Dir = (OwnedFd, Option<Trust>);
    let mut stack: Vec<(String, Option<Dir>)> = Vec::new();
    let mut linked = false;
    let mut hops = 0;
    let note = |stack: &[(String, Option<Dir>)]| {
        if let Some(t) = trace
            && let Ok(mut t) = t.lock()
        {
            let names: Vec<&str> = stack.iter().map(|(n, _)| n.as_str()).collect();
            t.insert(format!("/{}", names.join("/")));
        }
    };
    while let Some(c) = queue.pop_front() {
        if c.is_empty() || c == "." {
            continue;
        }
        // `..` against the resolved prefix, as the kernel takes it; below a
        // missing component nothing is a link, so popping it is exact.
        if c == ".." {
            stack.pop();
            continue;
        }
        let missing = stack.last().is_some_and(|(_, d)| d.is_none());
        if missing {
            stack.push((c, None));
            note(&stack);
            continue;
        }
        let last = queue.iter().all(|q| q.is_empty() || q == ".");
        let (dir, trust) = match stack.last().and_then(|(_, d)| d.as_ref()) {
            Some((fd, t)) => (fd.as_fd(), *t),
            None => (root.as_fd(), root_trust),
        };
        // The component itself, not followed: its type, owner and target
        // are all read through this one descriptor.
        let fd = match open_entry(dir, &c) {
            Ok(fd) => Some(fd),
            Err(Errno::NOENT) => None,
            Err(_) => return unknown,
        };
        let st = match &fd {
            Some(fd) => match rfs::statx(
                fd,
                "",
                AtFlags::EMPTY_PATH,
                StatxFlags::TYPE | StatxFlags::UID,
            ) {
                Ok(st) => Some(st),
                Err(_) => return unknown,
            },
            None => None,
        };
        if let Some(t) = trust
            && replaceable(&t, st.as_ref().map(|s| s.stx_uid))
        {
            return unknown;
        }
        let (Some(fd), Some(st)) = (fd, st) else {
            stack.push((c, None));
            note(&stack);
            continue;
        };
        match FileType::from_raw_mode(u32::from(st.stx_mode)) {
            FileType::Symlink if last && !follow_last => {
                stack.push((c, None));
                note(&stack);
            }
            FileType::Symlink => {
                hops += 1;
                if st.stx_uid != 0 || hops > MAX_HOPS {
                    return unknown;
                }
                let Ok(target) = rfs::readlinkat(&fd, "", Vec::new()) else {
                    return unknown;
                };
                let Ok(target) = target.into_string() else {
                    return unknown;
                };
                if !(stack.is_empty() && merged_link(&format!("/{c}"))) {
                    linked = true;
                }
                // Review P253-C1: the link's own entry is used too, and a
                // directory the transaction ships there (replacing a link
                // that dangles, or kept by dpkg) is judged by its header.
                stack.push((c, None));
                note(&stack);
                stack.pop();
                if target.starts_with('/') {
                    stack.clear();
                }
                for part in target.split('/').rev() {
                    queue.push_front(part.to_owned());
                }
            }
            FileType::Directory => {
                let t = if strict {
                    match trust_of(&fd) {
                        Some(t) => Some(t),
                        None => return unknown,
                    }
                } else {
                    None
                };
                stack.push((c, Some((fd, t))));
                note(&stack);
            }
            // Nothing can be made below a file: taken as written, as dpkg
            // would fail there.
            _ => {
                stack.push((c, None));
                note(&stack);
            }
        }
    }
    let last = match stack.last() {
        None => root_trust,
        Some((_, Some((_, t)))) => *t,
        Some((_, None)) => None,
    };
    let names: Vec<&str> = stack.iter().map(|(n, _)| n.as_str()).collect();
    let p = format!("/{}", names.join("/"));
    Walked {
        landing: if linked {
            Landing::Linked(p)
        } else {
            Landing::Plain(p)
        },
        last,
    }
}

/// Resolves the absolute `path`, every component followed, without the
/// trust rule (the tests' view of [`walk`]).
#[cfg(test)]
fn resolve(path: &str) -> Landing {
    walk(path, true, false, None).landing
}

/// Resolves package paths, each directory once. A strict lander
/// ([`Lander::strict`]) also applies the trust rule ([`walk`]): for the
/// paths dpkg will write.
#[derive(Default)]
pub(crate) struct Lander {
    strict: bool,
    dirs: BTreeMap<String, Walked>,
    /// Strict only: every directory, as resolved, that a path judged here
    /// goes through, existing or not (review P249-C1).
    traversed: Option<Traversed>,
}

/// The directories strict landers saw paths go through, shared by them.
pub(crate) type Traversed = std::sync::Arc<std::sync::Mutex<std::collections::BTreeSet<String>>>;

/// Records `dir` (an absolute resolved directory) and its ancestors.
fn record(traversed: &Option<Traversed>, dir: &str) {
    let Some(t) = traversed else {
        return;
    };
    let Ok(mut t) = t.lock() else {
        return;
    };
    let mut d = dir;
    loop {
        t.insert(d.to_owned());
        match d.rsplit_once('/') {
            Some(("", _)) if d != "/" => d = "/",
            Some((p, _)) if !p.is_empty() => d = p,
            _ => break,
        }
    }
}

/// What a package's path means for the check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// Lands where it says (or through merged `/usr`'s link only), or
    /// elsewhere but away from the unit directories.
    Fine,
    /// Lands on, below or above the unit directories through another
    /// link, or says it does and lands elsewhere; or cannot be judged.
    Refused,
}

impl Lander {
    /// For the paths dpkg will write: the trust rule too, recording into
    /// `traversed` each directory the paths go through.
    pub(crate) fn strict(traversed: &Traversed) -> Lander {
        Lander {
            strict: true,
            dirs: BTreeMap::new(),
            traversed: Some(traversed.clone()),
        }
    }

    fn dir(&mut self, dir: &str) -> Walked {
        if let Some(w) = self.dirs.get(dir) {
            return w.clone();
        }
        let w = walk(dir, true, self.strict, self.traversed.as_ref());
        if let Some(p) = w.landing.path() {
            record(&self.traversed, p);
        }
        self.dirs.insert(dir.to_owned(), w.clone());
        w
    }

    /// Where the absolute `path` itself lands: its directory resolved, its
    /// last component as written (dpkg replaces a link there, and judges
    /// what lies below it by the paths below it). Strict: the directory
    /// must not let another account replace or create that last entry
    /// either (it is looked at, never followed, by its resolved path, all
    /// of whose directories only root can change).
    pub(crate) fn landing(&mut self, path: &str) -> Landing {
        let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
        let dir = if dir.is_empty() { "/" } else { dir };
        let w = self.dir(dir);
        let landed = w.landing.join(name);
        if let (true, Some(t), Some(at)) = (self.strict, w.last, landed.path()) {
            let child = match rfs::statx(rfs::CWD, at, AtFlags::SYMLINK_NOFOLLOW, StatxFlags::UID) {
                Ok(st) => Some(st.stx_uid),
                Err(Errno::NOENT) => None,
                Err(_) => return Landing::Unknown,
            };
            if replaceable(&t, child) {
                return Landing::Unknown;
            }
        }
        landed
    }

    /// [`Verdict`] for a package's absolute `path`.
    pub(crate) fn judge(&mut self, path: &str) -> Verdict {
        verdict(self.landing(path), path)
    }

    /// [`Verdict`] for a conffile's absolute `path` (review P247-C2):
    /// dpkg writes a conffile through a link at its own path, so the last
    /// component is followed too (root's links only).
    pub(crate) fn judge_conffile(&mut self, path: &str) -> Verdict {
        if self.judge(path) == Verdict::Refused {
            return Verdict::Refused;
        }
        let landing = walk(path, true, self.strict, self.traversed.as_ref()).landing;
        // Where dpkg will write it: that directory is gone through too.
        if let Some((dir, _)) = landing.path().and_then(|p| p.rsplit_once('/')) {
            record(&self.traversed, if dir.is_empty() { "/" } else { dir });
        }
        verdict(landing, path)
    }

    /// Review P251-C3: where dpkg's pending new version of the conffile at
    /// `path` (its `<path>.dpkg-new`, as resolved; root's, a regular file)
    /// would be installed: the conffile's own destination, its last link
    /// followed. `None` if there is no pending file there; `Some(None)` if
    /// one is there but where it goes cannot be judged.
    pub(crate) fn pending_conffile(&mut self, path: &str) -> Option<Option<String>> {
        let staged = self.landing(&format!("{path}.dpkg-new"));
        let Some(at) = staged.path().map(str::to_owned) else {
            return Some(None);
        };
        match rfs::statx(
            rfs::CWD,
            at.as_str(),
            AtFlags::SYMLINK_NOFOLLOW,
            StatxFlags::TYPE,
        ) {
            Err(Errno::NOENT) => return None,
            Err(_) => return Some(None),
            Ok(_) => {}
        }
        let to = walk(path, true, self.strict, self.traversed.as_ref()).landing;
        Some(to.path().map(str::to_owned))
    }

    /// [`Verdict`] for a link a downloaded version puts at `path` (not on
    /// or above the unit directories, whose links the layout judges),
    /// reading `target`: refused if the target lands on, below or above
    /// them, `/` included, unless the same root-owned link is on disk
    /// already.
    /// Strict: a new link leading to a directory another account can
    /// change entries of is refused too (review P255-C1).
    pub(crate) fn judge_link(&mut self, path: &str, target: &str) -> Verdict {
        let at = self.landing(path);
        let Some(at_path) = at.path() else {
            return Verdict::Refused;
        };
        let full = if target.starts_with('/') {
            target.to_owned()
        } else {
            let dir = at_path.rsplit_once('/').map_or("", |(d, _)| d);
            format!("{dir}/{target}")
        };
        let to = walk(&full, true, self.strict, self.traversed.as_ref());
        let Some(to_path) = to.landing.path() else {
            return Verdict::Refused;
        };
        let already = on_disk(at_path, target);
        // Review P255-C1: what the transaction later writes beneath a new
        // link lands in the directory it leads to, which the walk before
        // the installation never goes through; so that directory must
        // leave its entries to root, as every directory a written path
        // goes through must (its entries unknown yet: a sticky one does
        // not pass). A link already on disk as shipped is gone through by
        // the strict walk of each path beneath it, so it needs no more. A
        // link to a file needs nothing more: nothing is written beneath a
        // file, and the walk has judged the directory holding it.
        if self.strict && !already && to.last.is_some_and(|t| replaceable(&t, None)) {
            return Verdict::Refused;
        }
        if !near_units(to_path) || already {
            Verdict::Fine
        } else {
            Verdict::Refused
        }
    }

    /// [`Verdict`] for the place a dpkg diversion sends a package's file
    /// to (review P247-C4): refused if it is, or lands, on, below or above
    /// the unit directories, or cannot be judged.
    pub(crate) fn judge_diverted(&mut self, to: &str) -> Verdict {
        match self.landing(to) {
            Landing::Unknown => Verdict::Refused,
            Landing::Plain(l) | Landing::Linked(l) if near_units(&l) || near_units(to) => {
                Verdict::Refused
            }
            _ => Verdict::Fine,
        }
    }
}

fn verdict(landing: Landing, path: &str) -> Verdict {
    match landing {
        Landing::Plain(_) => Verdict::Fine,
        Landing::Linked(l) if near_units(&l) || near_units(path) => Verdict::Refused,
        Landing::Linked(_) => Verdict::Fine,
        Landing::Unknown => Verdict::Refused,
    }
}

/// Whether `path` (resolved) is on disk a root-owned link reading exactly
/// `target`.
fn on_disk(path: &str, target: &str) -> bool {
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
    let dir = if dir.is_empty() { "/" } else { dir };
    let Ok(d) = open_dir(rfs::CWD, dir) else {
        return false;
    };
    let Ok(fd) = open_entry(d.as_fd(), name) else {
        return false;
    };
    rfs::statx(
        &fd,
        "",
        AtFlags::EMPTY_PATH,
        StatxFlags::TYPE | StatxFlags::UID,
    )
    .is_ok_and(|st| {
        st.stx_uid == 0 && FileType::from_raw_mode(u32::from(st.stx_mode)) == FileType::Symlink
    }) && rfs::readlinkat(&fd, "", Vec::new()).is_ok_and(|t| t.as_bytes() == target.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tree of the test's own (so its links are not root's, unless the
    /// tests run as root).
    fn tree() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("real/sub")).unwrap();
        std::os::unix::fs::symlink(d.path().join("real"), d.path().join("link")).unwrap();
        d
    }

    fn s(p: &std::path::Path) -> String {
        p.to_str().unwrap().to_owned()
    }

    #[test]
    fn real_directories_and_missing_parts_are_plain() {
        let d = tree();
        let real = std::fs::canonicalize(d.path()).unwrap();
        let base = s(&real);
        assert_eq!(
            resolve(&format!("{base}/real/sub")),
            Landing::Plain(format!("{base}/real/sub"))
        );
        // Missing parts are taken as written.
        assert_eq!(
            resolve(&format!("{base}/real/none/x")),
            Landing::Plain(format!("{base}/real/none/x"))
        );
        // `..` against the resolved prefix, a missing part's included.
        assert_eq!(
            resolve(&format!("{base}/real/sub/../sub")),
            Landing::Plain(format!("{base}/real/sub"))
        );
        assert_eq!(
            resolve(&format!("{base}/real/none/../sub")),
            Landing::Plain(format!("{base}/real/sub"))
        );
        assert_eq!(resolve("/"), Landing::Plain("/".into()));
        // The last component is as written.
        let mut l = Lander::default();
        assert_eq!(
            l.landing(&format!("{base}/real/sub/x.service")),
            Landing::Plain(format!("{base}/real/sub/x.service"))
        );
    }

    #[test]
    fn a_link_not_roots_is_never_followed() {
        use std::os::unix::fs::MetadataExt;
        let d = tree();
        let base = s(&std::fs::canonicalize(d.path()).unwrap());
        let mut l = Lander::default();
        // Run as root, the test's link is root's: followed, and marked.
        if std::fs::symlink_metadata(d.path().join("link"))
            .unwrap()
            .uid()
            == 0
        {
            assert_eq!(
                resolve(&format!("{base}/link/sub")),
                Landing::Linked(format!("{base}/real/sub"))
            );
            return;
        }
        assert_eq!(resolve(&format!("{base}/link/sub")), Landing::Unknown);
        assert_eq!(l.judge(&format!("{base}/link/sub/x")), Verdict::Refused);
        // A path beside it is not affected.
        assert_eq!(l.judge(&format!("{base}/real/sub/x")), Verdict::Fine);
    }

    /// Review P247-C3: who can replace a directory's entry.
    #[test]
    fn replaceable_entries() {
        let t = |uid, mode, acl_write| Trust {
            uid,
            mode,
            acl_write,
            default_write: false,
        };
        // Root's 0755: nobody else, the entry there or not.
        assert!(!replaceable(&t(0, 0o755, false), None));
        assert!(!replaceable(&t(0, 0o755, false), Some(1000)));
        // Not root's, or an ACL granting write.
        assert!(replaceable(&t(1000, 0o755, false), Some(0)));
        assert!(replaceable(&t(0, 0o755, true), Some(0)));
        // Group or other write: replaceable, unless sticky with root's
        // entry there.
        assert!(replaceable(&t(0, 0o775, false), Some(0)));
        assert!(replaceable(&t(0, 0o2775, false), Some(0)));
        assert!(replaceable(&t(0, 0o777, false), Some(0)));
        assert!(!replaceable(&t(0, 0o1777, false), Some(0)));
        assert!(replaceable(&t(0, 0o1777, false), Some(1000)));
        assert!(replaceable(&t(0, 0o1777, false), None));
        // Review P249-C1: a default ACL granting write, whatever the mode.
        let inherits = Trust {
            default_write: true,
            ..t(0, 0o755, false)
        };
        assert!(replaceable(&inherits, Some(0)));
        assert!(replaceable(&inherits, None));
    }

    /// Review P249-C1: a directory the transaction makes, from its archive
    /// header.
    #[test]
    fn archive_directories() {
        assert!(archive_dir_trusted(true, 0o755));
        assert!(archive_dir_trusted(true, 0o700));
        assert!(archive_dir_trusted(true, 0o2755));
        for mode in [0o775, 0o757, 0o777, 0o1777, 0o1775, 0o2775] {
            assert!(!archive_dir_trusted(true, mode), "{mode:o}");
        }
        assert!(!archive_dir_trusted(false, 0o755));
    }

    /// Review P249-C1: each directory a strict lander's paths go through,
    /// and its ancestors, are recorded; a plain lander records nothing.
    #[test]
    fn strict_landers_record_what_they_go_through() {
        let shared = Traversed::default();
        let mut l = Lander::strict(&shared);
        let _ = l.landing("/demo-none/a/b/f");
        let got: Vec<String> = shared.lock().unwrap().iter().cloned().collect();
        assert_eq!(got, ["/", "/demo-none", "/demo-none/a", "/demo-none/a/b"]);
        let mut plain = Lander::default();
        let _ = plain.landing("/demo-none/c/f");
        assert!(!shared.lock().unwrap().contains("/demo-none/c"));
        // Review P251-C4: a component `..` removes is recorded too.
        let _ = l.landing("/demo-none/d/e/../../f/g");
        let got = shared.lock().unwrap();
        for p in ["/demo-none/d", "/demo-none/d/e", "/demo-none/f"] {
            assert!(got.contains(p), "{p}");
        }
    }

    /// The access ACL's entries, as the kernel stores them.
    #[test]
    fn acl_write_grants() {
        let acl = |entries: &[(u16, u16, u32)]| {
            let mut v = 2u32.to_le_bytes().to_vec();
            for (tag, perm, id) in entries {
                v.extend(tag.to_le_bytes());
                v.extend(perm.to_le_bytes());
                v.extend(id.to_le_bytes());
            }
            v
        };
        let base = [
            (0x01, 7, u32::MAX),
            (ACL_GROUP_OBJ, 5, u32::MAX),
            (0x10, 7, u32::MAX),
            (ACL_OTHER, 5, u32::MAX),
        ];
        assert!(!acl_grants_write(&acl(&base)));
        // A named user other than root, or a named group, with write.
        let mut user = base.to_vec();
        user.push((ACL_USER, 6, 1000));
        assert!(acl_grants_write(&acl(&user)));
        let mut root_user = base.to_vec();
        root_user.push((ACL_USER, 7, 0));
        assert!(!acl_grants_write(&acl(&root_user)));
        let mut group = base.to_vec();
        group.push((ACL_GROUP, 2, 50));
        assert!(acl_grants_write(&acl(&group)));
        // The owning group or others with write; malformed values.
        assert!(acl_grants_write(&acl(&[(ACL_GROUP_OBJ, 7, u32::MAX)])));
        assert!(acl_grants_write(&acl(&[(ACL_OTHER, 2, u32::MAX)])));
        assert!(acl_grants_write(&[2, 0, 0]));
        assert!(acl_grants_write(&[1, 0, 0, 0]));
        assert!(acl_grants_write(&acl(&base)[..9]));
    }

    #[test]
    fn places_near_the_units() {
        for p in [
            "/",
            "/run/systemd/system/x.service",
            "/run/systemd/system",
            "/run/systemd",
            "/run",
            "/etc/systemd/system/x.service.d/y.conf",
            "/usr/lib/systemd/system-generators/g",
        ] {
            assert!(near_units(p), "{p}");
        }
        for p in [
            "/run/lock/x",
            "/run/systemd/resolve/stub-resolv.conf",
            "/usr/lib/systemd/systemd",
            "/usr/lib/systemd/system-shutdown/x",
            "/var/run",
        ] {
            assert!(!near_units(p), "{p}");
        }
    }
}
