//! `path-read` (PLAN Task 28 Part B2d, owner decisions 49 and 50; DESIGN
//! 14.4's row of the verb): a user-level item's paths, read as root, so
//! that the desk confirms the account helper's backup and restore on
//! evidence the account cannot rewrite. It only reads; it runs nothing,
//! least of all a program the account owns. (`path-mounts`, the first
//! slice's classification read, is gone with owner decision 50, review
//! P234: which paths rest on the account's evidence is the owner's host
//! setting, not a guess from the host's mounts.)
//!
//! **The walk** (DESIGN 3.7.0's read contract; the wrapper's `paths` walk
//! with the account helper's mount-id check, review P219-C9, mirrored here
//! so that `backup path`'s reviewed code is unchanged, **designer's
//! call**): every component from `/` down, `/` included (review P234's
//! note), is first looked at with `statx(AT_SYMLINK_NOFOLLOW |
//! AT_NO_AUTOMOUNT | AT_STATX_DONT_SYNC)`, which asks no file system for
//! fresh attributes and does not trigger an automount, and its mount
//! (`STATX_MNT_ID`) is found in root's own mount table
//! (`/proc/self/mountinfo` of the wrapper's unit) before it is opened. A
//! directory on the way that is not a real directory (a link included) is
//! `path_parent_unusable`; one on a mount the table does not list, or on a
//! FUSE or network file system ([`ud_root_proto::rootread::unread_fs`]),
//! is `file_system_unsupported`, and nothing beneath it is opened, so a
//! FUSE daemon is never asked.
//!
//! **Automounts** (review P233-C2). `AT_NO_AUTOMOUNT` keeps the look from
//! triggering one, and the look reports an unresolved automount point
//! (`STATX_ATTR_AUTOMOUNT`, which `statx` sets for any such dentry): one is
//! refused before it is opened (`file_system_unsupported` on the way,
//! `entry_unsupported` in the tree), so it fails closed and is never
//! mounted. Every directory, `/` included, is then opened as a path only
//! (`O_PATH | O_NOFOLLOW`, no `O_DIRECTORY`):
//! Linux gives such an open no lookup intent (`build_open_flags`), and
//! `follow_automount` mounts a last component only for a lookup with
//! `LOOKUP_PARENT`, `LOOKUP_DIRECTORY`, `LOOKUP_OPEN`, `LOOKUP_CREATE` or
//! `LOOKUP_AUTOMOUNT`, so this open cannot trigger one even if the point
//! became unresolved since the look; it crosses a mount already there and
//! pins it (an open path keeps the mount busy, so it cannot expire under
//! the walk). The descriptor is checked again (the same entry, a
//! directory, not an automount point) and, where the directory's names
//! are to be read, reopened as `.` from itself (`O_RDONLY |
//! O_DIRECTORY`), a lookup of `.` that crosses and mounts nothing.
//! Beneath the parent, every entry must be on the parent's mount (a mount
//! point inside the tree, a bind mount of the same device included, is
//! `entry_unsupported`); anything but a regular file, a directory or a
//! symbolic link (a FIFO, socket or device) is `entry_unsupported`; a
//! regular file with more than one link likewise, as both existing walks
//! refuse it; a link is recorded with its target and never followed. Each
//! entry is opened from its directory's descriptor with `O_NOFOLLOW` (and
//! `O_NONBLOCK`), its metadata through that descriptor exactly the first
//! look's, and again after it is read; a file is read no further than its
//! size plus one byte. The shared refused paths are checked on each named
//! path and on every entry found (`path_refused`).
//!
//! **Bounds** ([`ud_root_proto::rootread`]): entries, bytes, one file's
//! bytes and time, each checked as the walk goes; breaking any refuses the
//! whole read (`read_limit`), and nothing of it is returned. The step runs
//! in the request's unit, under its `RuntimeMaxSec` and `SIGKILL`: a read
//! that blocks in the kernel (a mount that appears between a look and an
//! open) is ended there, never the wrapper that answered `go`.
//!
//! **Test hooks** (`test-hooks` builds only): `/hook/read-limits` lowers
//! the bounds; `/hook/mountinfo` names the mount table to read in place of
//! `/proc/self/mountinfo` (the root-ns tests keep a synthetic `/proc`, and
//! bind the kernel's elsewhere); `/hook/fs-as` reports a path's mount as
//! another type, a stand-in for a FUSE or network mount the namespace
//! cannot make; `/hook/automount` makes the look report a path
//! as an unresolved automount point, a stand-in for an `autofs` trigger
//! (review P233-C2).

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::time::Instant;

use rustix::fs::{self as rfs, AtFlags, Mode, OFlags, StatxFlags};
use rustix::io::Errno;
use sha2::{Digest, Sha256};
use ud_root_proto::paths::path_refusal;
use ud_root_proto::rootread::{
    AclEntry, FileContent, FileRead, Identity, MAX_FILE_READ_BYTES, MAX_READ_BYTES,
    MAX_READ_ENTRIES, MAX_READ_FILE_BYTES, MAX_READ_SECS, MAX_VENV_NAMES, MAY_EXEC, MAY_READ,
    PathDigest, TreeEntry, dist_info_matches, identity, may, metadata_header, parse_acl, unread_fs,
};
use ud_root_proto::{Outcome, PathKind, Refusal, Refused};

use crate::Fail;

const MOUNTINFO: &str = "/proc/self/mountinfo";
/// `statx`'s `STATX_ATTR_AUTOMOUNT`: the dentry is an automount point
/// (`include/uapi/linux/stat.h`).
const STATX_ATTR_AUTOMOUNT: u64 = 0x1000;
/// The most bytes of the mount table read.
const MAX_MOUNTINFO: u64 = 16 << 20;
const MAX_DEPTH: usize = 128;
const MAX_NAME_BYTES: usize = 255;
const MAX_REL_BYTES: usize = 4096;
const MAX_TARGET_BYTES: usize = 4095;

const S_IFMT: u32 = 0o170_000;
const S_IFREG: u32 = 0o100_000;
const S_IFDIR: u32 = 0o040_000;
const S_IFLNK: u32 = 0o120_000;

fn at(code: Refusal, path: &str) -> Fail {
    Fail::at(code, path)
}

fn io(path: &str) -> Fail {
    at(Refusal::Io, path)
}

// --- the mount table ---

/// One mount of root's mount table: its type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Mount {
    pub fs_type: String,
}

/// A mount table's file system type the wrapper takes: 1 to 64 of
/// `[A-Za-z0-9._+-]`.
fn fs_type_ok(t: &str) -> bool {
    !t.is_empty()
        && t.len() <= 64
        && t.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_+".contains(&b))
}

/// `/proc/self/mountinfo`'s lines by mount id: the first field, and after
/// the optional fields' `-` separator the type. `None` for a table that
/// does not parse.
pub(crate) fn parse_mountinfo(raw: &[u8]) -> Option<BTreeMap<u64, Mount>> {
    let text = std::str::from_utf8(raw).ok()?;
    let mut out = BTreeMap::new();
    for line in text.lines().filter(|l| !l.is_empty()) {
        let fields: Vec<&str> = line.split(' ').collect();
        let id: u64 = fields.first()?.parse().ok()?;
        let sep = fields.iter().skip(6).position(|f| *f == "-")? + 6;
        let fs_type = (*fields.get(sep + 1)?).to_owned();
        out.insert(id, Mount { fs_type });
    }
    Some(out)
}

/// Root's mount table, read again once when a mount it does not list is
/// looked up (one made since it was read).
pub(crate) struct Table {
    mounts: BTreeMap<u64, Mount>,
    fresh: bool,
}

fn mountinfo_path() -> String {
    #[cfg(feature = "test-hooks")]
    if let Some(p) = crate::hooks::mountinfo_path() {
        return p;
    }
    MOUNTINFO.to_owned()
}

impl Table {
    pub(crate) fn read() -> Result<Table, Fail> {
        let path = mountinfo_path();
        let mut raw = Vec::new();
        File::open(&path)
            .and_then(|f| f.take(MAX_MOUNTINFO + 1).read_to_end(&mut raw))
            .map_err(|_| io(MOUNTINFO))?;
        if raw.len() as u64 > MAX_MOUNTINFO {
            return Err(io(MOUNTINFO));
        }
        let mounts = parse_mountinfo(&raw).ok_or_else(|| io(MOUNTINFO))?;
        Ok(Table {
            mounts,
            fresh: true,
        })
    }

    /// The mount `id`, the component `path` is on; one the table does not
    /// list, or of a type outside the grammar, is `file_system_unsupported`.
    pub(crate) fn mount(&mut self, id: u64, path: &str) -> Result<Mount, Fail> {
        if !self.mounts.contains_key(&id) && !self.fresh {
            *self = Table::read()?;
        }
        self.fresh = false;
        let m = self
            .mounts
            .get(&id)
            .cloned()
            .ok_or_else(|| at(Refusal::FileSystemUnsupported, path))?;
        #[cfg(feature = "test-hooks")]
        if let Some(fs_type) = crate::hooks::fs_as(path) {
            return Ok(Mount { fs_type });
        }
        if !fs_type_ok(&m.fs_type) {
            return Err(at(Refusal::FileSystemUnsupported, path));
        }
        Ok(m)
    }
}

// --- metadata, through descriptors ---

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Meta {
    /// `None`: a FIFO, socket or device.
    pub(crate) kind: Option<PathKind>,
    pub(crate) mode: u32,
    uid: u32,
    gid: u32,
    pub(crate) nlink: u32,
    pub(crate) size: u64,
    mtime: (i64, u32),
    ctime: (i64, u32),
    dev: (u32, u32),
    ino: u64,
    pub(crate) mnt: u64,
    /// An unresolved automount point (`STATX_ATTR_AUTOMOUNT`).
    pub(crate) automount: bool,
}

const WANT: StatxFlags = StatxFlags::BASIC_STATS.union(StatxFlags::MNT_ID);

impl Meta {
    /// `EOPNOTSUPP` when the kernel did not report the mount id: a
    /// boundary that cannot be checked is not crossed.
    fn of(s: &rfs::Statx) -> Result<Meta, Errno> {
        if s.stx_mask & StatxFlags::MNT_ID.bits() == 0 {
            return Err(Errno::OPNOTSUPP);
        }
        let mode = u32::from(s.stx_mode);
        Ok(Meta {
            kind: match mode & S_IFMT {
                S_IFREG => Some(PathKind::File),
                S_IFDIR => Some(PathKind::Directory),
                S_IFLNK => Some(PathKind::Symlink),
                _ => None,
            },
            mode: mode & 0o7777,
            uid: s.stx_uid,
            gid: s.stx_gid,
            nlink: s.stx_nlink,
            size: s.stx_size,
            mtime: (s.stx_mtime.tv_sec, s.stx_mtime.tv_nsec),
            ctime: (s.stx_ctime.tv_sec, s.stx_ctime.tv_nsec),
            dev: (s.stx_dev_major, s.stx_dev_minor),
            ino: s.stx_ino,
            mnt: s.stx_mnt_id,
            automount: s.stx_attributes.bits() & STATX_ATTR_AUTOMOUNT != 0,
        })
    }

    fn same_mount(&self, other: &Meta) -> bool {
        self.dev == other.dev && self.mnt == other.mnt
    }

    pub(crate) fn same_entry(&self, other: &Meta) -> bool {
        self.dev == other.dev && self.ino == other.ino && self.mnt == other.mnt
    }
}

/// The first look at `name` in `dir`: not followed, no automount, and no
/// file system asked to refresh what it holds (`AT_STATX_DONT_SYNC`);
/// `None` if there is none.
pub(crate) fn look(dir: BorrowedFd<'_>, name: &str, shown: &str) -> Result<Option<Meta>, Errno> {
    let flags = AtFlags::SYMLINK_NOFOLLOW | AtFlags::NO_AUTOMOUNT | AtFlags::STATX_DONT_SYNC;
    match rfs::statx(dir, name, flags, WANT) {
        Ok(s) => {
            #[cfg_attr(not(feature = "test-hooks"), allow(unused_mut))]
            let mut m = Meta::of(&s)?;
            #[cfg(feature = "test-hooks")]
            if crate::hooks::automount_at(shown) {
                m.automount = true;
            }
            let _ = shown;
            Ok(Some(m))
        }
        Err(Errno::NOENT) => Ok(None),
        Err(e) => Err(e),
    }
}

pub(crate) fn meta_of(fd: BorrowedFd<'_>) -> Result<Meta, Errno> {
    rfs::statx(fd, "", AtFlags::EMPTY_PATH, WANT).and_then(|s| Meta::of(&s))
}

/// Why a directory could not be opened ([`open_path_dir`]).
pub(crate) enum Opened {
    Gone,
    NotADirectory,
    Changed,
    Automount,
    Err,
}

/// `name` in `dir`, a directory `seen` looked at, opened as a path only
/// (`O_PATH | O_NOFOLLOW`, no `O_DIRECTORY`: no lookup intent, so no
/// automount fires; see the module), then checked through the descriptor:
/// the same entry, a directory, not an automount point.
fn open_path_dir(dir: BorrowedFd<'_>, name: &str, seen: &Meta) -> Result<OwnedFd, Opened> {
    let fd = match rfs::openat(
        dir,
        name,
        OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => fd,
        Err(Errno::NOENT) => return Err(Opened::Gone),
        Err(_) => return Err(Opened::Err),
    };
    let m = meta_of(fd.as_fd()).map_err(|_| Opened::Err)?;
    if m.automount {
        return Err(Opened::Automount);
    }
    if m.kind != Some(PathKind::Directory) {
        return Err(Opened::NotADirectory);
    }
    if !m.same_entry(seen) {
        return Err(Opened::Changed);
    }
    Ok(fd)
}

/// A directory opened as [`open_path_dir`] does, then reopened as `.`
/// from that descriptor for reading its names: a lookup of `.` crosses
/// and mounts nothing.
pub(crate) fn open_dir_at(dir: BorrowedFd<'_>, name: &str, seen: &Meta) -> Result<OwnedFd, Opened> {
    let p = open_path_dir(dir, name, seen)?;
    let fd = rfs::openat(
        &p,
        ".",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|_| Opened::Err)?;
    let m = meta_of(fd.as_fd()).map_err(|_| Opened::Err)?;
    if !m.same_entry(seen) {
        return Err(Opened::Changed);
    }
    Ok(fd)
}

pub(crate) fn open_file_at(dir: BorrowedFd<'_>, name: &str) -> Result<OwnedFd, Errno> {
    rfs::openat(
        dir,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC,
        Mode::empty(),
    )
}

/// `/`, as every other component (review P234's note): looked at first
/// without triggering an automount, refused when it is an unresolved
/// automount point or not a directory, then opened as a path only and
/// checked through the descriptor.
pub(crate) fn open_root() -> Result<(OwnedFd, Meta), Fail> {
    let seen = look(rfs::CWD, "/", "/")
        .map_err(|_| io("/"))?
        .ok_or_else(|| io("/"))?;
    if seen.automount {
        return Err(at(Refusal::FileSystemUnsupported, "/"));
    }
    let fd = open_path_dir(rfs::CWD, "/", &seen).map_err(|e| match e {
        Opened::Automount => at(Refusal::FileSystemUnsupported, "/"),
        Opened::NotADirectory => at(Refusal::PathParentUnusable, "/"),
        _ => io("/"),
    })?;
    let m = meta_of(fd.as_fd()).map_err(|_| io("/"))?;
    Ok((fd, m))
}

fn name_ok(n: &str) -> bool {
    !n.is_empty() && n.len() <= MAX_NAME_BYTES && n != "." && n != ".." && !n.contains(['/', '\0'])
}

/// `path`'s parent directory and its last component.
fn split(path: &str) -> (&str, &str) {
    match path.rsplit_once('/') {
        Some(("", n)) => ("/", n),
        Some((p, n)) => (p, n),
        None => ("/", path),
    }
}

fn full(path: &str, rel: &str) -> String {
    if rel.is_empty() {
        path.to_owned()
    } else {
        format!("{path}/{rel}")
    }
}

/// A test build may lower a bound, never raise it (`/hook/read-limits`).
fn limit(name: &str, default: u64) -> u64 {
    #[cfg(feature = "test-hooks")]
    if let Some(v) = crate::hooks::read_limit(name) {
        return v.min(default);
    }
    let _ = name;
    default
}

fn refuse(o: &mut Outcome, f: &Fail) {
    o.refused = Some(Refused {
        code: f.code,
        detail: f
            .detail
            .clone()
            .filter(|d| ud_root_proto::grammar::detail_path_ok(d)),
    });
}

// --- `path-read` ---

/// One recorded entry, owned.
struct Rec {
    rel: String,
    kind: PathKind,
    mode: u32,
    uid: u32,
    gid: u32,
    size: Option<u64>,
    sha256: Option<String>,
    target: Option<String>,
}

/// What the whole read may still take.
struct Budget {
    entries: u64,
    bytes: u64,
    file: u64,
    started: Instant,
    secs: u64,
}

impl Budget {
    fn new() -> Budget {
        Budget {
            entries: limit("entries", MAX_READ_ENTRIES),
            bytes: limit("bytes", MAX_READ_BYTES),
            file: limit("file", MAX_READ_FILE_BYTES),
            started: Instant::now(),
            secs: limit("secs", MAX_READ_SECS),
        }
    }

    fn in_time(&self, path: &str) -> Result<(), Fail> {
        if self.started.elapsed().as_secs() >= self.secs {
            return Err(at(Refusal::ReadLimit, path));
        }
        Ok(())
    }

    fn entry(&mut self, path: &str) -> Result<(), Fail> {
        self.in_time(path)?;
        if self.entries == 0 {
            return Err(at(Refusal::ReadLimit, path));
        }
        self.entries -= 1;
        Ok(())
    }

    /// A file of `size` bytes, before it is read.
    fn file(&mut self, size: u64, path: &str) -> Result<(), Fail> {
        if size > self.file || size > self.bytes {
            return Err(at(Refusal::ReadLimit, path));
        }
        self.bytes -= size;
        Ok(())
    }
}

/// The SHA-256 of `f`'s bytes, of which there must be exactly `size`: one
/// more is `io` (it grew while read), read no further; fewer, too.
fn hash(f: &mut File, size: u64, path: &str, b: &Budget) -> Result<String, Fail> {
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut n = 0u64;
    let mut f = f.take(size.saturating_add(1));
    loop {
        b.in_time(path)?;
        let k = f.read(&mut buf).map_err(|_| io(path))?;
        if k == 0 {
            break;
        }
        n += k as u64;
        if n > size {
            return Err(io(path));
        }
        h.update(&buf[..k]);
    }
    if n != size {
        return Err(io(path));
    }
    Ok(ud_root_proto::message::hex_encode(&h.finalize()))
}

/// The names in the directory `fd`, sorted; more than `max` is
/// `read_limit`, found before more are read; a name that is not UTF-8 or
/// beyond its bound is `entry_unsupported`.
pub(crate) fn list_dir(fd: BorrowedFd<'_>, path: &str, max: u64) -> Result<Vec<String>, Fail> {
    let mut names = Vec::new();
    for e in rfs::Dir::read_from(fd).map_err(|_| io(path))? {
        let e = e.map_err(|_| io(path))?;
        let raw = e.file_name().to_bytes();
        if raw == b"." || raw == b".." {
            continue;
        }
        if names.len() as u64 >= max {
            return Err(at(Refusal::ReadLimit, path));
        }
        match std::str::from_utf8(raw) {
            Ok(n) if name_ok(n) => names.push(n.to_owned()),
            _ => return Err(at(Refusal::EntryUnsupported, path)),
        }
    }
    names.sort();
    Ok(names)
}

struct Walk<'a> {
    path: &'a str,
    /// The parent's mount: every entry must be on it.
    mount: Meta,
    recs: Vec<Rec>,
    budget: &'a mut Budget,
}

impl Walk<'_> {
    fn entry(
        &mut self,
        dir: BorrowedFd<'_>,
        name: &str,
        rel: &str,
        depth: usize,
    ) -> Result<(), Fail> {
        let path = full(self.path, rel);
        if path_refusal(&path).is_some() {
            return Err(at(Refusal::PathRefused, &path));
        }
        if depth > MAX_DEPTH || rel.len() > MAX_REL_BYTES {
            return Err(at(Refusal::ReadLimit, &path));
        }
        self.budget.entry(&path)?;
        let unsupported = || at(Refusal::EntryUnsupported, &path);
        let m = look(dir, name, &path)
            .map_err(|_| io(&path))?
            .ok_or_else(|| io(&path))?;
        // A FIFO, socket or device; then a mount point inside the tree,
        // whatever is mounted there: never opened.
        let Some(kind) = m.kind else {
            return Err(unsupported());
        };
        // An automount point inside the tree (review P233-C2) is a mount
        // point there: refused, never opened.
        if m.automount || !m.same_mount(&self.mount) {
            return Err(unsupported());
        }
        let opened_as = |fd: BorrowedFd<'_>, before: &Meta| -> Result<Meta, Fail> {
            let now = meta_of(fd).map_err(|_| io(&path))?;
            if now != *before {
                return Err(io(&path));
            }
            Ok(now)
        };
        let mut rec = Rec {
            rel: rel.to_owned(),
            kind,
            mode: m.mode,
            uid: m.uid,
            gid: m.gid,
            size: None,
            sha256: None,
            target: None,
        };
        match kind {
            PathKind::Directory => {
                let fd = match open_dir_at(dir, name, &m) {
                    Ok(fd) => fd,
                    Err(Opened::Automount) => return Err(unsupported()),
                    Err(_) => return Err(io(&path)),
                };
                let opened = opened_as(fd.as_fd(), &m)?;
                let names = list_dir(fd.as_fd(), &path, self.budget.entries)?;
                opened_as(fd.as_fd(), &opened)?;
                self.recs.push(rec);
                for n in names {
                    let child = if rel.is_empty() {
                        n.clone()
                    } else {
                        format!("{rel}/{n}")
                    };
                    self.entry(fd.as_fd(), &n, &child, depth + 1)?;
                }
                // The directory once more: an entry made or removed while
                // it was walked.
                opened_as(fd.as_fd(), &opened)?;
            }
            PathKind::File => {
                if m.nlink != 1 {
                    return Err(unsupported());
                }
                self.budget.file(m.size, &path)?;
                let fd = open_file_at(dir, name).map_err(|_| io(&path))?;
                let opened = opened_as(fd.as_fd(), &m)?;
                let mut f = File::from(fd);
                let sha = hash(&mut f, opened.size, &path, self.budget)?;
                opened_as(f.as_fd(), &opened)?;
                rec.size = Some(opened.size);
                rec.sha256 = Some(sha);
                self.recs.push(rec);
            }
            PathKind::Symlink => {
                let target = rfs::readlinkat(dir, name, Vec::new()).map_err(|_| io(&path))?;
                if look(dir, name, &path).ok().flatten() != Some(m) {
                    return Err(io(&path));
                }
                let t = target.into_string().map_err(|_| unsupported())?;
                if t.is_empty() || t.len() > MAX_TARGET_BYTES {
                    return Err(unsupported());
                }
                rec.target = Some(t);
                self.recs.push(rec);
            }
        }
        Ok(())
    }
}

/// The directory `c` in `fd`, shown as `here`, one component on the way
/// as the module says: looked at, refused as an unresolved automount point
/// (never opened, so never mounted: review P233-C2), as anything but a
/// real directory, or on a mount root's table does not list or a FUSE or
/// network one; then opened as a path only and checked. `None` when it
/// does not exist. (PLAN Task 28 Part B2d, second slice: the one step of
/// [`open_parent`], shared by `file-read`'s walk inside a venv.) With
/// `who` (`file-read`, review P238-C2), the directory `fd` must first be
/// searchable by that account ([`dir_access`]), before anything in it is
/// looked at.
fn step_dir(
    fd: BorrowedFd<'_>,
    c: &str,
    here: &str,
    table: &mut Table,
    who: Option<&Identity>,
) -> Result<Option<(OwnedFd, Meta)>, Fail> {
    if let Some(w) = who {
        dir_access(w, fd, split(here).0, MAY_EXEC)?;
    }
    let Some(seen) = look(fd, c, here).map_err(|_| io(here))? else {
        return Ok(None);
    };
    if seen.automount {
        return Err(at(Refusal::FileSystemUnsupported, here));
    }
    if seen.kind != Some(PathKind::Directory) {
        return Err(at(Refusal::PathParentUnusable, here));
    }
    if unread_fs(&table.mount(seen.mnt, here)?.fs_type) {
        return Err(at(Refusal::FileSystemUnsupported, here));
    }
    let next = match open_path_dir(fd, c, &seen) {
        Ok(n) => n,
        Err(Opened::Gone) => return Ok(None),
        Err(Opened::NotADirectory) => {
            return Err(at(Refusal::PathParentUnusable, here));
        }
        Err(Opened::Automount) => return Err(at(Refusal::FileSystemUnsupported, here)),
        Err(Opened::Changed | Opened::Err) => return Err(io(here)),
    };
    let m = meta_of(next.as_fd()).map_err(|_| io(here))?;
    Ok(Some((next, m)))
}

/// The directory `dir`'s descriptor and metadata, opened from `/` as the
/// module says; `None` when a component does not exist. With `who`, every
/// directory from `/` to the last one's parent searchable by that account
/// ([`step_dir`]).
fn open_parent(
    dir: &str,
    table: &mut Table,
    who: Option<&Identity>,
) -> Result<Option<(OwnedFd, Meta)>, Fail> {
    let (mut fd, mut m) = open_root()?;
    if unread_fs(&table.mount(m.mnt, "/")?.fs_type) {
        return Err(at(Refusal::FileSystemUnsupported, "/"));
    }
    let mut here = String::new();
    for c in dir.split('/').filter(|c| !c.is_empty()) {
        here.push('/');
        here.push_str(c);
        let Some((next, nm)) = step_dir(fd.as_fd(), c, &here, table, who)? else {
            return Ok(None);
        };
        fd = next;
        m = nm;
    }
    Ok(Some((fd, m)))
}

/// One named path's record ([`PathDigest`]).
fn read_path(path: &str, table: &mut Table, budget: &mut Budget) -> Result<PathDigest, Fail> {
    if path_refusal(path).is_some() {
        return Err(at(Refusal::PathRefused, path));
    }
    let (dir, name) = split(path);
    let Some((fd, pm)) = open_parent(dir, table, None)? else {
        return Ok(PathDigest::of(path, &[]));
    };
    if look(fd.as_fd(), name, path)
        .map_err(|_| io(path))?
        .is_none()
    {
        return Ok(PathDigest::of(path, &[]));
    }
    let mut w = Walk {
        path,
        mount: pm,
        recs: Vec::new(),
        budget,
    };
    w.entry(fd.as_fd(), name, "", 0)?;
    let entries: Vec<TreeEntry<'_>> = w
        .recs
        .iter()
        .map(|r| TreeEntry {
            rel: &r.rel,
            kind: r.kind,
            mode: r.mode,
            uid: r.uid,
            gid: r.gid,
            size: r.size,
            sha256: r.sha256.as_deref(),
            target: r.target.as_deref(),
        })
        .collect();
    Ok(PathDigest::of(path, &entries))
}

/// `path-read <path>…`: each path's record, sorted; any refusal, bound
/// included, refuses the whole read and returns nothing of it.
pub(crate) fn read(paths: &[String]) -> Outcome {
    let mut o = crate::step::outcome("path-read");
    let mut budget = Budget::new();
    let r = Table::read().and_then(|mut t| {
        paths
            .iter()
            .map(|p| read_path(p, &mut t, &mut budget))
            .collect::<Result<Vec<_>, _>>()
    });
    match r {
        Ok(mut v) => {
            v.sort_by(|a, b| a.path.cmp(&b.path));
            o.reads = Some(v);
        }
        Err(f) => refuse(&mut o, &f),
    }
    o
}

// --- `file-read` (PLAN Task 28 Part B2d, second slice; review P238) ---

/// Root's own account database, read whole (it is root's, which no account
/// can write), at most this much.
const PASSWD: &str = "/etc/passwd";
const MAX_ACCOUNT_DB: u64 = 8 << 20;
/// The POSIX access ACL's attribute, and the most bytes of it read.
const ACL_XATTR: &str = "system.posix_acl_access";
const MAX_ACL_BYTES: usize = 4 + 8 * ud_root_proto::rootread::MAX_ACL_ENTRIES;

fn denied(path: &str) -> Fail {
    at(Refusal::AccountAccessDenied, path)
}

/// The account's identity, from root's `/etc/passwd` (review P238-C1; no
/// `/etc/group` since review P241-C1): `account_access_denied` (naming
/// `/etc/passwd`) when it does not name the account exactly once with a
/// uid other than 0.
fn identity_of(account: &str) -> Result<Identity, Fail> {
    let read = |p: &str| -> Result<String, Fail> {
        let mut raw = Vec::new();
        File::open(p)
            .and_then(|f| f.take(MAX_ACCOUNT_DB + 1).read_to_end(&mut raw))
            .map_err(|_| io(p))?;
        if raw.len() as u64 > MAX_ACCOUNT_DB {
            return Err(io(p));
        }
        String::from_utf8(raw).map_err(|_| io(p))
    };
    identity(&read(PASSWD)?, account).ok_or_else(|| denied(PASSWD))
}

/// The owner `file-read` compares with: an entry's uid, or under a
/// `test-hooks` build the one `/hook/uid-as` gives its path or the
/// nearest path above it (the namespace maps one uid only). The metadata
/// checks between a look and an open never see the hook.
pub(crate) fn owner(m: &Meta, path: &str) -> u32 {
    #[cfg(feature = "test-hooks")]
    if let Some(uid) = crate::hooks::uid_as(path) {
        return uid;
    }
    let _ = path;
    m.uid
}

/// Whether an entry of owner `uid` is the account's own: the one owner
/// `file-read` accepts for the install root and the file (review P238-C1:
/// the account's identity, never the owner of whatever the install root's
/// name holds at the read).
pub(crate) fn owned_as(uid: u32, who: &Identity) -> bool {
    uid == who.uid
}

/// The access ACL of the entry open (readable) at `fd`, in the kernel's
/// stored form; `None` when it has none (`ENODATA`) or its file system
/// keeps none (`EOPNOTSUPP`). An ACL too large, malformed, or that cannot
/// be read refuses (`account_access_denied`): access the wrapper cannot
/// judge is never assumed.
pub(crate) fn acl_of(fd: BorrowedFd<'_>, path: &str) -> Result<Option<Vec<AclEntry>>, Fail> {
    let mut buf = vec![0u8; MAX_ACL_BYTES];
    match rfs::fgetxattr(fd, ACL_XATTR, &mut *buf) {
        Ok(n) => parse_acl(&buf[..n]).map(Some).ok_or_else(|| denied(path)),
        Err(Errno::NODATA | Errno::NOTSUP) => Ok(None),
        Err(_) => Err(denied(path)),
    }
}

/// Whether the account may `want` the entry of metadata `m` whose ACL is
/// `acl` ([`may`], the kernel's decision); `account_access_denied` at
/// `path` if not.
fn grant(
    who: &Identity,
    m: &Meta,
    path: &str,
    acl: Option<&[AclEntry]>,
    want: u32,
) -> Result<(), Fail> {
    if may(who, owner(m, path), m.gid, m.mode, acl, want) {
        Ok(())
    } else {
        Err(denied(path))
    }
}

/// The directory at the path-only descriptor `fd`, shown as `path`,
/// reopened as `.` (a lookup that crosses and mounts nothing, as root, to
/// read its ACL: `fgetxattr` takes no path-only descriptor), checked to be
/// the same entry, and judged for `want` ([`grant`]).
fn dir_access(who: &Identity, fd: BorrowedFd<'_>, path: &str, want: u32) -> Result<(), Fail> {
    let m = meta_of(fd).map_err(|_| io(path))?;
    let d = rfs::openat(
        fd,
        ".",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|_| io(path))?;
    if !meta_of(d.as_fd()).map_err(|_| io(path))?.same_entry(&m) {
        return Err(io(path));
    }
    let acl = acl_of(d.as_fd(), path)?;
    grant(who, &m, path, acl.as_deref(), want)
}

/// The item's install root `path`, a directory, as root sees it at the
/// read: reached as the account could reach it (every directory on the
/// way searchable by it), and the account's own ([`owned_as`]), else
/// `account_access_denied`; `false` when there is none. Review P238-C1:
/// whatever the directory at that name is now, a directory of another
/// owner put there (renaming the install root aside needs only write
/// access to its parent) is refused, never taken as the owner to compare
/// with.
fn install_root_ok(path: &str, table: &mut Table, who: &Identity) -> Result<bool, Fail> {
    let (dir, name) = split(path);
    let Some((fd, _)) = open_parent(dir, table, Some(who))? else {
        return Ok(false);
    };
    let Some((_, m)) = step_dir(fd.as_fd(), name, path, table, Some(who))? else {
        return Ok(false);
    };
    if !owned_as(owner(&m, path), who) {
        return Err(denied(path));
    }
    Ok(true)
}

/// `name` in the directory `dir` (whose metadata is `dm`, shown as
/// `dir_path`), shown as `path`. The directory searchable by the account
/// first; then the file: a regular file of one link, on its directory's
/// mount (so not a mount point), else `entry_unsupported` (a link, a
/// directory, a FIFO, socket or device, never opened); the account's own
/// ([`owned_as`]) and readable by it, its owner (the owner bits, as the
/// kernel judges an owner), else `account_access_denied`, before it is
/// opened; opened `O_NOFOLLOW | O_NONBLOCK` from `dir`'s
/// descriptor and checked to be the entry first looked at, before and
/// after it is read. `None` when there is none. Its first `max` bytes, and
/// whether they are all of it; with `whole`, a file of more than `max`
/// bytes is `read_limit`.
#[allow(clippy::too_many_arguments)]
fn read_file(
    dir: BorrowedFd<'_>,
    dm: &Meta,
    dir_path: &str,
    name: &str,
    path: &str,
    who: &Identity,
    max: u64,
    whole: bool,
) -> Result<Option<(Vec<u8>, bool)>, Fail> {
    dir_access(who, dir, dir_path, MAY_EXEC)?;
    let unsupported = || at(Refusal::EntryUnsupported, path);
    let Some(m) = look(dir, name, path).map_err(|_| io(path))? else {
        return Ok(None);
    };
    if m.kind != Some(PathKind::File) || m.automount || !m.same_mount(dm) || m.nlink != 1 {
        return Err(unsupported());
    }
    if !owned_as(owner(&m, path), who) {
        return Err(denied(path));
    }
    // The account owns it (just checked), and the kernel decides an
    // owner's access by the owner bits alone, whatever an ACL says
    // (`acl_permission_check`), so no ACL is read: the file must be
    // readable by its owner, judged before it is opened.
    grant(who, &m, path, None, MAY_READ)?;
    if whole && m.size > max {
        return Err(at(Refusal::ReadLimit, path));
    }
    let fd = match open_file_at(dir, name) {
        Ok(fd) => fd,
        Err(Errno::NOENT) => return Ok(None),
        Err(_) => return Err(io(path)),
    };
    if meta_of(fd.as_fd()).map_err(|_| io(path))? != m {
        return Err(io(path));
    }
    // At most `max` bytes and one more: exactly the size when it is all
    // read, one past `max` when it is not; anything else, the file grew or
    // shrank while read.
    let want = m.size.min(max);
    let all = want == m.size;
    let mut f = File::from(fd);
    let mut bytes = Vec::new();
    (&mut f)
        .take(want.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| io(path))?;
    let expect = if all { want } else { want.saturating_add(1) };
    if bytes.len() as u64 != expect || meta_of(f.as_fd()).map_err(|_| io(path))? != m {
        return Err(io(path));
    }
    bytes.truncate(want as usize);
    Ok(Some((bytes, all)))
}

/// The names in the directory `fd` (a path-only descriptor of the entry
/// `seen`), shown as `here`, sorted: reopened as `.` for reading, checked
/// to be that entry before and after, and readable and searchable by the
/// account (its names are listed, and its entries looked at), else
/// `account_access_denied`; more than `max` is `read_limit`.
fn names_in(
    fd: BorrowedFd<'_>,
    seen: &Meta,
    here: &str,
    max: u64,
    who: &Identity,
) -> Result<Vec<String>, Fail> {
    let d = rfs::openat(
        fd,
        ".",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|_| io(here))?;
    let opened = meta_of(d.as_fd()).map_err(|_| io(here))?;
    if !opened.same_entry(seen) {
        return Err(io(here));
    }
    let acl = acl_of(d.as_fd(), here)?;
    grant(who, &opened, here, acl.as_deref(), MAY_READ | MAY_EXEC)?;
    let names = list_dir(d.as_fd(), here, max)?;
    if meta_of(d.as_fd()).map_err(|_| io(here))? != opened {
        return Err(io(here));
    }
    Ok(names)
}

/// `file-read file <account> <install-root> <path>`: the whole file, at
/// most [`MAX_FILE_READ_BYTES`].
fn read_named(
    owner: &str,
    path: &str,
    table: &mut Table,
    who: &Identity,
) -> Result<FileContent, Fail> {
    let absent = FileContent {
        path: path.to_owned(),
        hex: None,
    };
    if !install_root_ok(owner, table, who)? {
        return Ok(absent);
    }
    let (dir, name) = split(path);
    let Some((fd, dm)) = open_parent(dir, table, Some(who))? else {
        return Ok(absent);
    };
    let max = limit("version", MAX_FILE_READ_BYTES);
    Ok(
        match read_file(fd.as_fd(), &dm, dir, name, path, who, max, true)? {
            Some((bytes, _)) => FileContent {
                path: path.to_owned(),
                hex: Some(ud_root_proto::message::hex_encode(&bytes)),
            },
            None => absent,
        },
    )
}

/// `file-read dist-info <account> <install-root> <venv> <package>`: as the
/// account's `pip_metadata` reader finds it
/// (`ud_adapters::checker::pip_metadata`), beneath the venv: `lib`'s names
/// starting `python3`, each a real directory; in each one's
/// `site-packages`, the names that are the package's `.dist-info`
/// ([`dist_info_matches`]), each a real directory; exactly one in all,
/// whose `METADATA`'s header block ([`metadata_header`]) is returned, at
/// most [`MAX_FILE_READ_BYTES`]. Every step as the account could take it
/// (review P238-C2): each directory searchable, each one listed readable,
/// the `METADATA` its own and readable. A missing `lib`, no `python3*`
/// directory, a missing `site-packages`, no match or no `METADATA` is
/// absent (the desk fails the sample: the account's read never says *not
/// installed* here); more than one match is `entry_unsupported`, as the
/// account's read is *ambiguous*.
///
/// `held` (review P246-C4): the owner's patterns of a held read. Every path
/// the derivation lists, looks at or opens is then checked first against
/// them and the built-in ones, the package's `dist-info` component against
/// the owner's only, as the account's read was held: the install root and
/// `<venv>/lib` before anything is opened, each `lib/python3*/site-packages` before any is
/// entered, each matching `dist-info` before it is looked at, and its
/// `METADATA` before it is read. A denied one is `read_path_denied`, naming
/// the venv.
fn read_dist_info(
    owner: &str,
    venv: &str,
    package: &str,
    held: Option<&[String]>,
    table: &mut Table,
    who: &Identity,
) -> Result<FileContent, Fail> {
    let absent = Ok(FileContent {
        path: venv.to_owned(),
        hex: None,
    });
    // The patterns were checked by the grammar; should they not parse, the
    // built-in ones alone, never none.
    let deny = held.map(|p| {
        ud_root_proto::denylist::Denylist::new(p)
            .unwrap_or_else(|_| ud_root_proto::denylist::Denylist::builtin())
    });
    let check = |path: &str| match &deny {
        Some(d) if d.denies_for_dist_info(path, package) => Err(at(Refusal::ReadPathDenied, venv)),
        _ => Ok(()),
    };
    check(owner)?;
    check(&format!("{venv}/lib"))?;
    if !install_root_ok(owner, table, who)? {
        return absent;
    }
    let max_names = limit("names", MAX_VENV_NAMES);
    let (dir, name) = split(venv);
    let Some((pfd, _)) = open_parent(dir, table, Some(who))? else {
        return absent;
    };
    let Some((vfd, _)) = step_dir(pfd.as_fd(), name, venv, table, Some(who))? else {
        return absent;
    };
    let lib = format!("{venv}/lib");
    let Some((lfd, lm)) = step_dir(vfd.as_fd(), "lib", &lib, table, Some(who))? else {
        return absent;
    };
    let pythons: Vec<String> = names_in(lfd.as_fd(), &lm, &lib, max_names, who)?
        .into_iter()
        .filter(|n| n.starts_with("python3"))
        .collect();
    // Every `site-packages` the account's read lists, before any is
    // looked at or entered.
    for n in &pythons {
        check(&format!("{lib}/{n}/site-packages"))?;
    }
    // Each a real directory before any is entered, as the account's read
    // checks them by name first (review P134-C5).
    for n in &pythons {
        let here = format!("{lib}/{n}");
        let m = look(lfd.as_fd(), n, &here).map_err(|_| io(&here))?;
        if m.is_some_and(|m| m.kind != Some(PathKind::Directory) || m.automount) {
            return Err(at(Refusal::EntryUnsupported, &here));
        }
    }
    if pythons.is_empty() {
        return absent;
    }
    let mut found: Vec<(OwnedFd, String, String)> = Vec::new();
    for n in &pythons {
        let py = format!("{lib}/{n}");
        let Some((pyfd, _)) = step_dir(lfd.as_fd(), n, &py, table, Some(who))? else {
            return absent;
        };
        let site = format!("{py}/site-packages");
        let Some((sfd, sm)) = step_dir(pyfd.as_fd(), "site-packages", &site, table, Some(who))?
        else {
            return absent;
        };
        for d in names_in(sfd.as_fd(), &sm, &site, max_names, who)? {
            if !dist_info_matches(&d, package) {
                continue;
            }
            let here = format!("{site}/{d}");
            check(&here)?;
            let m = look(sfd.as_fd(), &d, &here)
                .map_err(|_| io(&here))?
                .ok_or_else(|| io(&here))?;
            if m.kind != Some(PathKind::Directory) || m.automount {
                return Err(at(Refusal::EntryUnsupported, &here));
            }
            let Ok(dup) = sfd.try_clone() else {
                return Err(io(&site));
            };
            found.push((dup, d, here));
        }
    }
    let (sfd, d, here) = match found.len() {
        0 => return absent,
        1 => found.remove(0),
        _ => return Err(at(Refusal::EntryUnsupported, venv)),
    };
    let Some((dfd, dm)) = step_dir(sfd.as_fd(), &d, &here, table, Some(who))? else {
        return absent;
    };
    let meta = format!("{here}/METADATA");
    check(&meta)?;
    let max = limit("version", MAX_FILE_READ_BYTES);
    let Some((bytes, whole)) =
        read_file(dfd.as_fd(), &dm, &here, "METADATA", &meta, who, max, false)?
    else {
        return absent;
    };
    let header = metadata_header(&bytes, whole).ok_or_else(|| at(Refusal::ReadLimit, venv))?;
    Ok(FileContent {
        path: venv.to_owned(),
        hex: Some(ud_root_proto::message::hex_encode(header)),
    })
}

/// `file-read`: the file a user-level item's version reader reads, as
/// root reads it ([`read_named`], [`read_dist_info`]) for the named
/// account and only as far as it could read it itself (review P238); any
/// refusal returns nothing of it.
pub(crate) fn file_read(f: &FileRead) -> Outcome {
    let mut o = crate::step::outcome("file-read");
    let r = identity_of(f.account()).and_then(|who| {
        let mut t = Table::read()?;
        match f {
            FileRead::File { owner, path, .. } => read_named(owner, path, &mut t, &who),
            FileRead::DistInfo {
                owner,
                venv,
                package,
                held,
                ..
            } => read_dist_info(owner, venv, package, held.as_deref(), &mut t, &who),
        }
    });
    match r {
        Ok(c) => o.file = Some(c),
        Err(f) => refuse(&mut o, &f),
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review P238-C1: an install root or a file is accepted only as the
    /// account's own, by its identity, never by another owner.
    #[test]
    fn an_entry_is_accepted_only_as_the_accounts_own() {
        let who = Identity { uid: 1000 };
        assert!(owned_as(1000, &who));
        assert!(!owned_as(0, &who));
        assert!(!owned_as(1001, &who));
    }

    /// The mount table's fields as the kernel writes them: optional fields
    /// of any number before the `-`, then the type.
    #[test]
    fn mountinfo_lines_give_each_mounts_type() {
        let raw = b"22 1 8:1 / / rw,relatime shared:1 - ext4 /dev/sda1 rw,errors=remount-ro\n\
            40 22 0:35 / /home/demo/net rw,relatime shared:5 master:2 - nfs4 srv:/x rw,vers=4.2\n\
            41 22 0:36 / /home/demo/f rw,nosuid,nodev - fuseblk.ntfs /dev/sdb1 rw,user_id=0\n";
        let t = parse_mountinfo(raw).unwrap();
        let m = |fs: &str| Mount { fs_type: fs.into() };
        assert_eq!(t[&22], m("ext4"));
        assert_eq!(t[&40], m("nfs4"));
        assert_eq!(t[&41], m("fuseblk.ntfs"));
        assert!(parse_mountinfo(b"x 1 8:1 / / rw - ext4 a b\n").is_none());
        assert!(parse_mountinfo(b"22 1 8:1 / / rw shared:1 ext4\n").is_none());
        assert!(fs_type_ok("fuse.sshfs") && !fs_type_ok("ext 4") && !fs_type_ok(""));
    }
}
