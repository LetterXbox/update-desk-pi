//! `backup path`, `restore path` and `discard-replaced` (PLAN Task 27 Part
//! D2a; DESIGN 14.5 *Backups*, the path rows of *Restore material, by
//! kind*, *Replacing a path*; DESIGN 14.4 *As built (Part D2a)*).
//!
//! **What is kept.** A backed-up path is kept whole in the run's backup
//! (Part D1's directory, lock, manifest, commit point, intent record and
//! `status` reconciliation, all [`crate::backup`]'s): the manifest records
//! every entry, the path itself first (`rel` empty), each with its type
//! (regular file, directory or symbolic link), mode (`0o7777`), owner,
//! group, modification time, extended attributes (POSIX ACLs are the
//! `system.posix_acl_*` ones), and, for a file, its size and SHA-256, for
//! a link its target text (never followed). A file's bytes are stored once
//! per content as `<sha256>.file` beside the manifest. A path that does not
//! exist is recorded as *absent* (no entry): its restore removes whatever
//! is there.
//!
//! **Reading** (DESIGN 3.7.0's read contract): every directory from `/` to
//! the path's parent is opened from the one before with `O_NOFOLLOW |
//! O_DIRECTORY`, and must be a real directory, root's and writable by no
//! group or other ([`open_parent`]; `path_parent_unusable` otherwise), so
//! only root can rename what lies in it. Below the parent, every entry is
//! looked at without following it (`statx` with `AT_SYMLINK_NOFOLLOW`),
//! then opened from its directory's descriptor with `O_NOFOLLOW` (and
//! `O_NONBLOCK`, so a FIFO swapped in cannot block) and checked again
//! through that descriptor: the entry is recorded from the descriptor,
//! whose metadata must be exactly the first look's and again the same after
//! the read (review P172-C8). Anything but a regular file, a directory or
//! a link, a regular file with more than one link, an entry on another file
//! system than the path's parent, or a name, link target or extended
//! attribute that is not UTF-8 or beyond its bound, is `entry_unsupported`;
//! the refused paths ([`path_refusal`], shared with the desk) are checked
//! on the named path and again on every entry found, which also finds a
//! `.ssh` directory beneath it (`path_refused`). Bounds hold as the walk
//! goes (review P172-C5): a file is read no further than its size plus one
//! byte, a directory listed no further than the entries left, and each
//! entry's metadata charged as it is recorded. A file or directory that
//! changes while it is read is `io`. Nothing is kept from a refused request.
//!
//! **Restoring** (*Replacing a path*), holding the backup lock throughout,
//! with **one rename per path** (review P173, **designer's call**): the
//! manifest's paths must not collide (review P172-C1); a step a stopped
//! restore journalled is reconciled with the namespace, by inode, without
//! renaming anything ([`reconcile`], its path named in a provisional
//! outcome before, review P172-C4); every path's parent is opened as above
//! and its sibling, `<name>.ud-restore-<run>`, surveyed against the record
//! ([`survey`]: an occupant the record does not account for is
//! `staging_entry`, and a recorded leftover copy is removed by the retiring
//! protocol, [`retire`]); each parent's file system is probed for the two
//! renames ([`probe`]: `restore_unsupported` without them); every stored
//! file is checked against the manifest (size and SHA-256,
//! [`crate::backup::open_for_restore`]); then, before anything is replaced,
//! each copy is recorded, made at the sibling's name, its top root's and
//! closed while it is built, every file hashed again as it is written.
//! Then, path by path: the copy checked whole and its top given its
//! recorded attributes; the rename journalled (synced); the destination and
//! the sibling checked immediately before it, and again after it (review
//! P173-C3: anything else is the uncertain state); the parent synced; the
//! record updated. The one rename: `renameat2(RENAME_EXCHANGE)` swaps the
//! copy in, leaving the displaced entry at the sibling's name, kept there
//! until the item ends; an entry absent now has the copy renamed in, and a
//! path absent before the run is renamed to the sibling's name, both with
//! `RENAME_NOREPLACE`. Last, every path is read again and compared with the
//! manifest (`restore_unverified`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};

use rustix::fs::{self as rfs, AtFlags, Mode, OFlags, RenameFlags, StatxFlags, XattrFlags};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use ud_root_proto::grammar::{backup_path_ok, sha256_ok};
use ud_root_proto::paths::{path_refusal, within};
use ud_root_proto::{CoveredPath, MAX_RUN_PATHS, Outcome, PathKind, Refusal, Refused};

use crate::Fail;
use crate::backup::{self, Blobs, Manifest, Restorable, Stop};
use crate::checks;

/// Bounds (**designer's calls**, PLAN Task 27 Part D2a): the entries of
/// one run's path backup (all its paths), a tree's depth, and one entry's
/// extended attributes (their number, and their names and values in all:
/// Linux's own limit for one value).
pub(crate) const MAX_PATH_ENTRIES: usize = 100_000;
/// The manifest bytes one run's path entries may take, at most (review
/// P172-C5; [`meta_cost`]), enforced during the walk: within the
/// manifest's 48 MiB, with room for its packages.
const MAX_META_BYTES: usize = 40 << 20;
const MAX_DEPTH: usize = 128;
const MAX_XATTRS: usize = 64;
const MAX_XATTR_BYTES: usize = 64 * 1024;
/// A name, a relative path and a link's target, as Linux bounds them.
const MAX_NAME_BYTES: usize = 255;
const MAX_REL_BYTES: usize = 4096;
const MAX_TARGET_BYTES: usize = 4095;
/// The run's restore record, beside the manifest.
pub(crate) const RECORD: &str = "restore.json";

const S_IFMT: u32 = 0o170_000;
const S_IFREG: u32 = 0o100_000;
const S_IFDIR: u32 = 0o040_000;
const S_IFLNK: u32 = 0o120_000;

fn note(line: &str) {
    let _ = writeln!(std::io::stdout(), "ud-root: path: {line}");
}

fn io(path: &str) -> Fail {
    Fail::at(Refusal::Io, path)
}

fn at(code: Refusal, path: &str) -> Fail {
    Fail::at(code, path)
}

/// One extended attribute: its name, and its value as lower-case hex.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Xattr {
    pub name: String,
    pub value: String,
}

/// One entry of a backed-up path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Entry {
    /// Relative to the backed-up path: empty for the path itself, else
    /// `a/b`.
    pub rel: String,
    pub kind: PathKind,
    /// The permission bits with setuid, setgid and sticky (`0o7777`).
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub mtime: i64,
    pub mtime_nsec: u32,
    /// A file's size and the SHA-256 of its bytes, kept as `<sha256>.file`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// A link's target text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// Sorted by name, each once. Never on a link (an honest limit: only
    /// `security.*` and `trusted.*` can be set on one, and reading them
    /// needs a path, not a descriptor).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub xattrs: Vec<Xattr>,
}

fn hex_ok(s: &str) -> bool {
    s.len().is_multiple_of(2)
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !hex_ok(s) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

/// A name of a directory entry: one component, at most 255 bytes.
fn name_ok(n: &str) -> bool {
    !n.is_empty() && n.len() <= MAX_NAME_BYTES && n != "." && n != ".." && !n.contains(['/', '\0'])
}

fn rel_ok(r: &str) -> bool {
    r.len() <= MAX_REL_BYTES && r.split('/').all(name_ok)
}

/// The full path of `rel` beneath `path`.
fn full(path: &str, rel: &str) -> String {
    if rel.is_empty() {
        path.to_owned()
    } else {
        format!("{path}/{rel}")
    }
}

fn parent_rel(rel: &str) -> &str {
    rel.rsplit_once('/').map_or("", |(p, _)| p)
}

fn last_name(rel: &str) -> &str {
    rel.rsplit_once('/').map_or(rel, |(_, n)| n)
}

impl Entry {
    fn valid(&self) -> bool {
        let xattrs_ok = self.xattrs.len() <= MAX_XATTRS
            && self.xattrs.windows(2).all(|w| w[0].name < w[1].name)
            && self
                .xattrs
                .iter()
                .all(|x| name_ok(&x.name) && hex_ok(&x.value))
            && self
                .xattrs
                .iter()
                .map(|x| x.name.len() + x.value.len() / 2)
                .sum::<usize>()
                <= MAX_XATTR_BYTES;
        let shape = match self.kind {
            PathKind::File => {
                self.size.is_some()
                    && self.sha256.as_deref().is_some_and(sha256_ok)
                    && self.target.is_none()
            }
            PathKind::Directory => {
                self.size.is_none() && self.sha256.is_none() && self.target.is_none()
            }
            PathKind::Symlink => {
                self.size.is_none()
                    && self.sha256.is_none()
                    && self.xattrs.is_empty()
                    && self.target.as_deref().is_some_and(|t| {
                        !t.is_empty() && t.len() <= MAX_TARGET_BYTES && !t.contains('\0')
                    })
            }
        };
        (self.rel.is_empty() || rel_ok(&self.rel))
            && self.mode <= 0o7777
            && self.mtime_nsec < 1_000_000_000
            && xattrs_ok
            && shape
    }
}

/// One backed-up path: its entries, the path itself first; none if it
/// was absent before the run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct KeptPath {
    pub path: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entries: Vec<Entry>,
}

impl KeptPath {
    /// As [`walk`] records it: the path in its grammar and not refused;
    /// the path itself first, then the entries beneath it sorted by their
    /// relative path, each once, each under a directory recorded before
    /// it, none refused (no `.ssh`), each valid.
    pub(crate) fn valid(&self) -> bool {
        let Some((root, rest)) = self.entries.split_first() else {
            return backup_path_ok(&self.path) && path_refusal(&self.path).is_none();
        };
        let mut dirs = BTreeSet::new();
        if root.kind == PathKind::Directory {
            dirs.insert("");
        }
        let mut prev = "";
        for e in rest {
            if e.rel.is_empty()
                || e.rel.as_str() <= prev
                || !dirs.contains(parent_rel(&e.rel))
                || path_refusal(&full(&self.path, &e.rel)).is_some()
            {
                return false;
            }
            if e.kind == PathKind::Directory {
                dirs.insert(e.rel.as_str());
            }
            prev = e.rel.as_str();
        }
        backup_path_ok(&self.path)
            && path_refusal(&self.path).is_none()
            && root.rel.is_empty()
            && self.entries.iter().all(Entry::valid)
    }

    /// The bytes of its files.
    fn size(&self) -> u64 {
        self.entries.iter().filter_map(|e| e.size).sum()
    }

    /// What the desk is told.
    pub(crate) fn covered(&self) -> CoveredPath {
        CoveredPath {
            path: self.path.clone(),
            kind: self.entries.first().map(|e| e.kind),
            entries: self.entries.len() as u64,
            size: self.size(),
        }
    }

    /// Its files' contents, by SHA-256, with their sizes.
    pub(crate) fn blobs(&self) -> impl Iterator<Item = (&str, u64)> {
        self.entries
            .iter()
            .filter_map(|e| Some((e.sha256.as_deref()?, e.size?)))
    }
}

/// The paths of a manifest as [`Manifest::valid`] wants them: sorted, each
/// once, none within another, at most [`MAX_RUN_PATHS`] and
/// [`MAX_PATH_ENTRIES`] entries in all, each valid, one size per stored
/// content.
pub(crate) fn paths_valid(paths: &[KeptPath]) -> bool {
    let names: Vec<&str> = paths.iter().map(|k| k.path.as_str()).collect();
    let mut sizes: BTreeMap<&str, u64> = BTreeMap::new();
    let one_size = paths
        .iter()
        .flat_map(KeptPath::blobs)
        .all(|(sha, size)| *sizes.entry(sha).or_insert(size) == size);
    names.len() <= MAX_RUN_PATHS
        && ud_root_proto::path_list_ok(&names)
        && paths.iter().map(|k| k.entries.len()).sum::<usize>() <= MAX_PATH_ENTRIES
        && paths.iter().all(KeptPath::valid)
        && one_size
}

/// The bytes the paths' stored files take, each content once.
pub(crate) fn stored_bytes(paths: &[KeptPath]) -> Option<u64> {
    let sizes: BTreeMap<&str, u64> = paths.iter().flat_map(KeptPath::blobs).collect();
    sizes.values().try_fold(0u64, |t, s| t.checked_add(*s))
}

/// The stored file of the content `sha256` in the run directory `dir`.
pub(crate) fn blob_path(dir: &str, sha256: &str) -> String {
    format!("{dir}/{sha256}.file")
}

// --- metadata, through descriptors ---

/// Where an entry lives: its device and inode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Ident {
    pub dev_major: u32,
    pub dev_minor: u32,
    pub ino: u64,
}

/// What `statx` says of an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Meta {
    /// `None`: a FIFO, socket or device.
    kind: Option<PathKind>,
    mode: u32,
    uid: u32,
    gid: u32,
    nlink: u32,
    size: u64,
    mtime: (i64, u32),
    ctime: (i64, u32),
    id: Ident,
}

impl Meta {
    fn of(s: &rfs::Statx) -> Meta {
        let mode = u32::from(s.stx_mode);
        Meta {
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
            id: Ident {
                dev_major: s.stx_dev_major,
                dev_minor: s.stx_dev_minor,
                ino: s.stx_ino,
            },
        }
    }

    fn dev(&self) -> (u32, u32) {
        (self.id.dev_major, self.id.dev_minor)
    }
}

/// `name` in `dir`, not followed; `None` if there is none.
fn meta_at(dir: BorrowedFd<'_>, name: &str) -> Result<Option<Meta>, Errno> {
    match rfs::statx(
        dir,
        name,
        AtFlags::SYMLINK_NOFOLLOW,
        StatxFlags::BASIC_STATS,
    ) {
        Ok(s) => Ok(Some(Meta::of(&s))),
        Err(Errno::NOENT) => Ok(None),
        Err(e) => Err(e),
    }
}

fn meta_of(fd: BorrowedFd<'_>) -> Result<Meta, Errno> {
    rfs::statx(fd, "", AtFlags::EMPTY_PATH, StatxFlags::BASIC_STATS).map(|s| Meta::of(&s))
}

fn open_dir_at(dir: BorrowedFd<'_>, name: &str) -> Result<OwnedFd, Errno> {
    rfs::openat(
        dir,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
}

fn open_file_at(dir: BorrowedFd<'_>, name: &str) -> Result<OwnedFd, Errno> {
    rfs::openat(
        dir,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC,
        Mode::empty(),
    )
}

/// The names in the directory `fd`, sorted (`.` and `..` left out); more
/// than `max` of them is `backup_limit`, naming the directory, found before
/// more are read (review P172-C5).
fn list_dir(fd: BorrowedFd<'_>, path: &str, max: usize) -> Result<Vec<String>, Fail> {
    let mut names = Vec::new();
    for e in rfs::Dir::read_from(fd).map_err(|_| io(path))? {
        let e = e.map_err(|_| io(path))?;
        let raw = e.file_name().to_bytes();
        if raw == b"." || raw == b".." {
            continue;
        }
        if names.len() >= max {
            return Err(at(Refusal::BackupLimit, path));
        }
        match std::str::from_utf8(raw) {
            Ok(n) if name_ok(n) => names.push(n.to_owned()),
            _ => return Err(at(Refusal::EntryUnsupported, path)),
        }
    }
    names.sort();
    Ok(names)
}

/// The parent of a backed-up path, opened.
enum Parent {
    Open(OwnedFd, Meta),
    /// A directory on the way does not exist.
    Missing,
}

/// The directory `dir` (absolute, normalised), opened from `/` one
/// component at a time with `O_NOFOLLOW | O_DIRECTORY`, each a real
/// directory root's alone (owned by root, writable by no group or other):
/// a link on the way, or anything else, is `path_parent_unusable`, naming
/// the directory; a component that does not exist is [`Parent::Missing`].
fn open_parent(dir: &str) -> Result<Parent, Fail> {
    let trusted = |fd: &OwnedFd, at_: &str| -> Result<Meta, Fail> {
        let m = meta_of(fd.as_fd()).map_err(|_| io(at_))?;
        if m.kind != Some(PathKind::Directory) || m.uid != 0 || m.mode & 0o022 != 0 {
            return Err(at(Refusal::PathParentUnusable, at_));
        }
        Ok(m)
    };
    let mut fd = rfs::openat(
        rfs::CWD,
        "/",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|_| io("/"))?;
    let mut m = trusted(&fd, "/")?;
    let mut here = String::new();
    for c in dir.split('/').filter(|c| !c.is_empty()) {
        here.push('/');
        here.push_str(c);
        match open_dir_at(fd.as_fd(), c) {
            Ok(next) => {
                m = trusted(&next, &here)?;
                fd = next;
            }
            Err(Errno::NOENT) => return Ok(Parent::Missing),
            Err(Errno::LOOP | Errno::NOTDIR) => {
                return Err(at(Refusal::PathParentUnusable, &here));
            }
            Err(_) => return Err(io(&here)),
        }
    }
    Ok(Parent::Open(fd, m))
}

/// `path`'s parent directory and its last component.
fn split(path: &str) -> (&str, &str) {
    match path.rsplit_once('/') {
        Some(("", n)) => ("/", n),
        Some((p, n)) => (p, n),
        None => ("/", path),
    }
}

/// The extended attributes of `fd`, sorted, within their bounds
/// (`entry_unsupported` beyond them, or for a name that is not UTF-8).
fn read_xattrs(fd: BorrowedFd<'_>, path: &str, buf: &mut [u8]) -> Result<Vec<Xattr>, Fail> {
    let unsupported = || at(Refusal::EntryUnsupported, path);
    let n = match rfs::flistxattr(fd, &mut *buf) {
        Ok(n) => n,
        Err(Errno::NOTSUP) => 0,
        Err(Errno::RANGE) => return Err(unsupported()),
        Err(_) => return Err(io(path)),
    };
    let names: Vec<String> = buf[..n]
        .split(|b| *b == 0)
        .filter(|n| !n.is_empty())
        .map(|n| std::str::from_utf8(n).map(str::to_owned))
        .collect::<Result<_, _>>()
        .map_err(|_| unsupported())?;
    if names.len() > MAX_XATTRS {
        return Err(unsupported());
    }
    let mut out = Vec::new();
    let mut total = 0usize;
    for name in names {
        if !name_ok(&name) {
            return Err(unsupported());
        }
        let k = match rfs::fgetxattr(fd, name.as_str(), &mut *buf) {
            Ok(k) => k,
            Err(Errno::RANGE) => return Err(unsupported()),
            Err(_) => return Err(io(path)),
        };
        total += name.len() + k;
        if total > MAX_XATTR_BYTES {
            return Err(unsupported());
        }
        out.push(Xattr {
            value: ud_root_proto::message::hex_encode(&buf[..k]),
            name,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// Reads `f` to its end, writing its bytes to `to` (if any): their
/// SHA-256 and number. At most `limit` bytes plus one are read (review
/// P172-C5): one more than `limit` is `io`, refused before that chunk is
/// written, so a file that grows while it is read can never fill the disk.
fn hash_copy(
    f: &mut impl Read,
    mut to: Option<&mut dyn Write>,
    path: &str,
    limit: u64,
) -> Result<(String, u64), Fail> {
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut n = 0u64;
    let mut f = f.take(limit.saturating_add(1));
    loop {
        let k = f.read(&mut buf).map_err(|_| io(path))?;
        if k == 0 {
            break;
        }
        if n + k as u64 > limit {
            note(&format!("{path} grew while it was read"));
            return Err(io(path));
        }
        h.update(&buf[..k]);
        if let Some(t) = to.as_deref_mut() {
            t.write_all(&buf[..k]).map_err(|_| io(path))?;
        }
        n += k as u64;
    }
    Ok((ud_root_proto::message::hex_encode(&h.finalize()), n))
}

// --- the walk ---

/// What a walk does with each regular file it reads: keeps it (a backup)
/// or only hashes it (the checks after a restore); the SHA-256 of its
/// bytes. It reads at most the size the opened descriptor gave, plus one
/// byte ([`hash_copy`]).
type Sink<'a> = dyn FnMut(&mut File, &Meta, &str) -> Result<String, Fail> + 'a;

/// What one recorded entry costs the manifest (review P173-C5): the length
/// of its own serialized form, escapes included, and a fixed allowance for
/// the separators around it.
fn meta_cost(e: &Entry) -> usize {
    serde_json::to_vec(e).map_or(usize::MAX / 2, |v| v.len()) + 16
}

/// What a name queued for the walk costs, from the moment it is queued
/// (review P173-C4): its relative path and a fixed allowance.
fn queued_cost(rel_len: usize) -> usize {
    rel_len + 32
}

struct Walk<'p, 's> {
    /// The backed-up path.
    path: &'p str,
    /// Its parent's file system: every entry must be on it.
    dev: (u32, u32),
    entries: Vec<Entry>,
    /// How many more entries may be queued, and how many more bytes of
    /// manifest the walk may take (reviews P172-C5, P173-C4, C5): a name
    /// takes its entry, and its bytes, as soon as it is queued, so the
    /// names held for later descent never exceed them; a recorded entry
    /// takes its serialized size.
    room: usize,
    meta_room: usize,
    buf: Vec<u8>,
    sink: &'s mut Sink<'s>,
}

impl Walk<'_, '_> {
    fn charge(&mut self, cost: usize, path: &str) -> Result<(), Fail> {
        if cost > self.meta_room {
            return Err(at(Refusal::BackupLimit, path));
        }
        self.meta_room -= cost;
        Ok(())
    }

    /// Takes `e` into the walk, its serialized size charged.
    fn take(&mut self, e: Entry, path: &str) -> Result<(), Fail> {
        self.charge(meta_cost(&e), path)?;
        self.entries.push(e);
        Ok(())
    }

    /// One entry, whose place in the allowance its caller has already
    /// taken.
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
        if depth > MAX_DEPTH {
            return Err(at(Refusal::BackupLimit, &path));
        }
        let unsupported = || at(Refusal::EntryUnsupported, &path);
        let m = meta_at(dir, name)
            .map_err(|_| io(&path))?
            .ok_or_else(|| io(&path))?;
        if m.dev() != self.dev {
            return Err(unsupported());
        }
        // Review P172-C8: the entry is recorded from its opened descriptor,
        // which must say exactly what the first look said (inode, type,
        // mode, owner, links, size, times), and again after it is read.
        let opened_as = |fd: BorrowedFd<'_>, before: &Meta| -> Result<Meta, Fail> {
            let now = meta_of(fd).map_err(|_| io(&path))?;
            if now != *before {
                note(&format!("{path} changed while it was read"));
                return Err(io(&path));
            }
            Ok(now)
        };
        let entry = |m: &Meta, kind: PathKind| Entry {
            rel: rel.to_owned(),
            kind,
            mode: m.mode,
            uid: m.uid,
            gid: m.gid,
            mtime: m.mtime.0,
            mtime_nsec: m.mtime.1,
            size: None,
            sha256: None,
            target: None,
            xattrs: Vec::new(),
        };
        match m.kind {
            Some(PathKind::Directory) => {
                #[cfg(feature = "test-hooks")]
                crate::hooks::path_event("chmod-before-open", &path);
                let fd = open_dir_at(dir, name).map_err(|_| io(&path))?;
                let opened = opened_as(fd.as_fd(), &m)?;
                let mut e = entry(&opened, PathKind::Directory);
                e.xattrs = read_xattrs(fd.as_fd(), &path, &mut self.buf)?;
                // At most as many names as entries may still be queued;
                // each takes its entry and its bytes now (review P173-C4).
                let names = list_dir(fd.as_fd(), &path, self.room)?;
                opened_as(fd.as_fd(), &opened)?;
                self.room -= names.len();
                let queued: usize = names
                    .iter()
                    .map(|n| queued_cost(rel.len() + 1 + n.len()))
                    .sum();
                self.charge(queued, &path)?;
                self.take(e, &path)?;
                for n in names {
                    let child = if rel.is_empty() {
                        n.clone()
                    } else {
                        format!("{rel}/{n}")
                    };
                    if child.len() > MAX_REL_BYTES {
                        return Err(unsupported());
                    }
                    self.entry(fd.as_fd(), &n, &child, depth + 1)?;
                }
            }
            Some(PathKind::File) => {
                if m.nlink != 1 {
                    return Err(unsupported());
                }
                #[cfg(feature = "test-hooks")]
                crate::hooks::path_event("chmod-before-open", &path);
                let fd = open_file_at(dir, name).map_err(|_| io(&path))?;
                let opened = opened_as(fd.as_fd(), &m)?;
                let mut e = entry(&opened, PathKind::File);
                e.xattrs = read_xattrs(fd.as_fd(), &path, &mut self.buf)?;
                let mut f = File::from(fd);
                #[cfg(feature = "test-hooks")]
                crate::hooks::path_event("grow-on-read", &path);
                let sha = (self.sink)(&mut f, &opened, &path)?;
                opened_as(f.as_fd(), &opened)?;
                if read_xattrs(f.as_fd(), &path, &mut self.buf)? != e.xattrs {
                    note(&format!("{path} changed while it was read"));
                    return Err(io(&path));
                }
                e.size = Some(opened.size);
                e.sha256 = Some(sha);
                self.take(e, &path)?;
            }
            Some(PathKind::Symlink) => {
                let target = rfs::readlinkat(dir, name, Vec::new()).map_err(|_| io(&path))?;
                if meta_at(dir, name).ok().flatten() != Some(m) {
                    note(&format!("{path} changed while it was read"));
                    return Err(io(&path));
                }
                let t = target.into_string().map_err(|_| unsupported())?;
                if t.is_empty() || t.len() > MAX_TARGET_BYTES {
                    return Err(unsupported());
                }
                let mut e = entry(&m, PathKind::Symlink);
                e.target = Some(t);
                self.take(e, &path)?;
            }
            None => return Err(unsupported()),
        }
        Ok(())
    }
}

/// What a path is now: its entries, the path itself first (none: absent),
/// read as the module says, each file given to `sink`; at most `room`
/// entries and `meta_room` bytes of manifest. Its parent must be opened as
/// [`open_parent`] does; a parent that does not exist means the path is
/// absent.
fn walk(
    path: &str,
    room: usize,
    meta_room: usize,
    sink: &mut Sink<'_>,
) -> Result<Vec<Entry>, Fail> {
    let (dir, name) = split(path);
    let (fd, pm) = match open_parent(dir)? {
        Parent::Open(fd, m) => (fd, m),
        Parent::Missing => return Ok(Vec::new()),
    };
    if meta_at(fd.as_fd(), name).map_err(|_| io(path))?.is_none() {
        return Ok(Vec::new());
    }
    if room == 0 {
        return Err(at(Refusal::BackupLimit, path));
    }
    let mut w = Walk {
        path,
        dev: pm.dev(),
        entries: Vec::new(),
        room: room - 1,
        meta_room,
        buf: vec![0u8; MAX_XATTR_BYTES],
        sink,
    };
    w.entry(fd.as_fd(), name, "", 0)?;
    let mut entries = w.entries;
    entries.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok(entries)
}

/// The one sibling a path's restore uses (**designer's call**, review
/// P173: one rename per path): its copy is built under this name, and the
/// entry its rename displaces is kept under it.
fn sibling_name(name: &str, run: &str) -> String {
    format!("{name}.ud-restore-{run}")
}

/// The prefix of the probe's names (review P173), outside the siblings'
/// pattern; no component of a backed-up path may start with it (the
/// shared rule, [`ud_root_proto::paths::PROBE_PREFIX`], review P174-C4).
const PROBE_PREFIX: &str = ud_root_proto::paths::PROBE_PREFIX;

/// A path's two names: itself, and its sibling's.
fn names_of(path: &str, run: &str) -> [String; 2] {
    let (dir, name) = split(path);
    [
        path.to_owned(),
        full(dir, &sibling_name(name, run)).replacen("//", "/", 1),
    ]
}

/// The first of `paths` (in their order) whose names (itself, its
/// sibling's) are, lie within or hold a name of an earlier one (review
/// P172-C1): restoring one would then build over, displace or remove the
/// other.
fn collision<'a>(paths: &[&'a str], run: &str) -> Option<&'a str> {
    let names: Vec<[String; 2]> = paths.iter().map(|p| names_of(p, run)).collect();
    (1..paths.len()).find_map(|j| {
        let hit = (0..j).any(|i| {
            names[i]
                .iter()
                .any(|a| names[j].iter().any(|b| within(a, b) || within(b, a)))
        });
        hit.then_some(paths[j])
    })
}

/// The manifest's paths free of such collisions (`path_refused`, naming
/// the path), checked by every `restore path` and `discard-replaced`.
fn no_collision(m: &Manifest) -> Result<(), Fail> {
    let paths: Vec<&str> = m.paths.iter().map(|k| k.path.as_str()).collect();
    match collision(&paths, &m.run_id) {
        Some(p) => Err(at(Refusal::PathRefused, p)),
        None => Ok(()),
    }
}

/// Whether the file system of the directory `fd` (`dir`) has the two
/// renames a restore uses (**designer's call**, review P173): two root-only
/// files, `.ud-probe-<run>-a` and `-b`, are made in it, exchanged with
/// `RENAME_EXCHANGE`, the first renamed to `-c` with `RENAME_NOREPLACE`,
/// all removed and the directory synced. `EINVAL` from either rename
/// (renameat2(2): a flag the file system does not support) is
/// `restore_unsupported`, naming the directory; any other failure `io`.
///
/// **Only its own entries are touched** (reviews P174-C3, P175-C1): it
/// keeps the two files it made open (so their inodes cannot be freed and
/// reused) and checks by inode before and after each rename: before the
/// exchange, `-a` and `-b` must hold its files A and B; after it, each
/// other's, `-a` holding B checked last, just before the rename to `-c`;
/// after that, `-c` must hold B. An entry at a probe name that is not one
/// of its two files (there before, put there meanwhile, an `EEXIST` when
/// it makes a file or on `-c`) is never moved or removed: `staging_entry`,
/// naming it, until the owner removes it. Cleanup removes a name only when
/// it still holds one of its two files, compared just before the unlink;
/// an absent name is nothing to do, and any other occupant is kept and
/// reported (review P175-C2).
///
/// **Precedence** (**designer's call**, review P175-C2): a foreign
/// occupant, the first seen (a step's before cleanup's), outranks
/// everything, `restore_unsupported` included: it is something in the
/// owner's directory the probe could not account for, and the next probe
/// of the run refuses it anyway, while the file system's lack is found
/// again once it is gone (and is noted in the log meanwhile). Then
/// `restore_unsupported`, then `io` (a failed step, unlink, look or sync),
/// and only then success.
fn probe(fd: BorrowedFd<'_>, dir: &str, run: &str) -> Result<(), Fail> {
    let names: Vec<String> = ["a", "b", "c"]
        .iter()
        .map(|s| format!("{PROBE_PREFIX}{run}-{s}"))
        .collect();
    let named = |n: &str| full(dir, n).replacen("//", "/", 1);
    let foreign = |n: &str| at(Refusal::StagingEntry, &named(n));
    for n in &names {
        if ident_at(fd, n, dir)?.is_some() {
            return Err(foreign(n));
        }
    }
    /// Why the probe stopped.
    enum Stop {
        Unsupported,
        /// The name (0: `-a`, 1: `-b`, 2: `-c`) holds something not the
        /// probe's.
        Foreign(usize),
        Io,
    }
    #[cfg(feature = "test-hooks")]
    for n in &names {
        crate::hooks::path_event("occupy-probe-create", &named(n));
    }
    // The two files, held open until the probe ends.
    let mut held: Vec<(OwnedFd, Ident)> = Vec::new();
    let mut made = || -> Result<(), Stop> {
        for (i, n) in names[..2].iter().enumerate() {
            let f = match rfs::openat(
                fd,
                n.as_str(),
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::from_bits_truncate(0o600),
            ) {
                Ok(f) => f,
                // Review P175-C2: something made there since the scan.
                Err(Errno::EXIST) => return Err(Stop::Foreign(i)),
                Err(_) => return Err(Stop::Io),
            };
            let id = meta_of(f.as_fd()).map_err(|_| Stop::Io)?.id;
            held.push((f, id));
        }
        Ok(())
    };
    let created = made();
    let ours: Vec<Ident> = held.iter().map(|h| h.1).collect();
    let at_is = |i: usize, want: Ident| -> Result<(), Stop> {
        match ident_at(fd, &names[i], dir) {
            Ok(Some(x)) if x == want => Ok(()),
            Ok(_) => Err(Stop::Foreign(i)),
            Err(_) => Err(Stop::Io),
        }
    };
    let result = created.and_then(|()| {
        #[cfg(feature = "test-hooks")]
        for n in &names {
            crate::hooks::path_event("swap-probe", &named(n));
            crate::hooks::path_event("occupy-probe", &named(n));
        }
        let (ia, ib) = (ours[0], ours[1]);
        // Review P175-C1: both sources the probe's, just before the
        // exchange, so it never moves an entry it does not own.
        at_is(0, ia)?;
        at_is(1, ib)?;
        let exchanged = if fault("probe-unsupported").is_err() {
            Err(Errno::INVAL)
        } else {
            rfs::renameat_with(fd, &names[0], fd, &names[1], RenameFlags::EXCHANGE)
        };
        match exchanged {
            Ok(()) => {}
            Err(Errno::INVAL) => return Err(Stop::Unsupported),
            Err(_) => return Err(Stop::Io),
        }
        at_is(1, ia)?;
        // `-a` holds B, checked just before it is renamed.
        at_is(0, ib)?;
        match rfs::renameat_with(fd, &names[0], fd, &names[2], RenameFlags::NOREPLACE) {
            Ok(()) => {}
            Err(Errno::INVAL) => return Err(Stop::Unsupported),
            Err(Errno::EXIST) => return Err(Stop::Foreign(2)),
            Err(_) => return Err(Stop::Io),
        }
        at_is(2, ib)
    });
    #[cfg(feature = "test-hooks")]
    for n in &names {
        crate::hooks::path_event("swap-probe-cleanup", &named(n));
    }
    // Each name removed only while it holds one of the probe's files; an
    // absent name is nothing to do; anything else is kept and reported
    // (review P175-C2).
    let mut cleaned = true;
    let mut stranger: Option<usize> = None;
    for (i, n) in names.iter().enumerate() {
        match ident_at(fd, n, dir) {
            Ok(Some(x)) if ours.contains(&x) => {
                cleaned &= rfs::unlinkat(fd, n.as_str(), AtFlags::empty()).is_ok();
            }
            Ok(Some(_)) => {
                stranger.get_or_insert(i);
            }
            Ok(None) => {}
            Err(_) => cleaned = false,
        }
    }
    drop(held);
    // A test build may fail this sync (`/hook/fail-backup` `probe-sync`,
    // PLAN Task 27 Part D2b's first change: a cleanup I/O failure).
    let synced = fault("probe-sync").is_ok() && rfs::fsync(fd).is_ok();
    if matches!(result, Err(Stop::Unsupported)) {
        note(&format!(
            "{dir}: renameat2 lacks RENAME_EXCHANGE or RENAME_NOREPLACE"
        ));
    }
    match (result, stranger) {
        (Err(Stop::Foreign(i)), _) | (_, Some(i)) => Err(foreign(&names[i])),
        (Err(Stop::Unsupported), None) => Err(at(Refusal::RestoreUnsupported, dir)),
        // Created, checked, exchanged and moved; all removed and synced.
        (Ok(()), None) if cleaned && synced => Ok(()),
        (Ok(()) | Err(Stop::Io), None) => Err(io(dir)),
    }
}

// --- backup path ---

/// What one run's backup of the item may still take.
struct Budget {
    /// Bytes stored: the kept `.deb` files and each path content once.
    bytes: u64,
    /// The limit on `bytes`: 2 GiB.
    limit: u64,
    /// The contents already stored.
    blobs: BTreeSet<String>,
    entries: usize,
    /// The manifest bytes the paths' entries take.
    meta: usize,
}

/// A test build's injected failure (`/hook/fail-backup`); nothing in a
/// release build.
fn fault(stage: &str) -> Result<(), ()> {
    #[cfg(feature = "test-hooks")]
    if crate::hooks::fail_backup(stage) {
        return Err(());
    }
    let _ = stage;
    Ok(())
}

/// [`fault`] for `stage` alone or for `stage` at the step `what`.
fn fault_at(stage: &str, what: &str) -> Result<(), ()> {
    #[cfg(feature = "test-hooks")]
    if crate::hooks::fail_backup(stage) || crate::hooks::fail_backup(&format!("{stage} {what}")) {
        return Err(());
    }
    let _ = (stage, what);
    Ok(())
}

/// A test build may end the process here (`/hook/fail-backup`).
fn crash(stage: &str) {
    #[cfg(feature = "test-hooks")]
    if crate::hooks::fail_backup(stage) {
        std::process::abort();
    }
    let _ = stage;
}

/// A bound, which a test build may lower, never raise
/// (`/hook/path-limits`).
fn limit(name: &str, default: u64) -> u64 {
    #[cfg(feature = "test-hooks")]
    if let Some(v) = crate::hooks::path_limit(name) {
        return v.min(default);
    }
    let _ = name;
    default
}

fn limit_usize(name: &str, default: usize) -> usize {
    usize::try_from(limit(name, default as u64)).unwrap_or(default)
}

/// Keeps one file read by the walk: copied into `staging` while hashed,
/// at most its size plus one byte (review P172-C5; one file staged at a
/// time, at most the 2 GiB limit: the staging allowance), then, unless
/// that content is stored already, charged to the limit (review P172-C6:
/// a duplicate costs nothing), synced, and renamed to `<sha256>.file` in
/// `dir`; `added` gathers the files placed, for undoing a failure.
fn keep_file(
    f: &mut File,
    m: &Meta,
    path: &str,
    dir: &str,
    staging: &str,
    budget: &mut Budget,
    added: &mut Vec<String>,
) -> Result<String, Fail> {
    if m.size > budget.limit {
        return Err(at(Refusal::BackupLimit, path));
    }
    let tmp = format!("{staging}/file");
    let mut to = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags_nofollow()
        .open(&tmp)
        .map_err(|_| io(&tmp))?;
    let copied = hash_copy(f, Some(&mut to as &mut dyn Write), path, m.size);
    let (sha, n) = match copied {
        Ok(x) => x,
        Err(e) => {
            backup::remove(&tmp);
            return Err(e);
        }
    };
    if n != m.size {
        backup::remove(&tmp);
        return Err(io(path));
    }
    if budget.blobs.contains(&sha) {
        backup::remove(&tmp);
        return Ok(sha);
    }
    if budget.bytes.saturating_add(n) > budget.limit {
        backup::remove(&tmp);
        return Err(at(Refusal::BackupLimit, path));
    }
    // Durable before it is published (as a kept `.deb`, review P168-C2).
    if fault("path-file-sync").is_err() || to.sync_all().is_err() {
        backup::remove(&tmp);
        return Err(io(&tmp));
    }
    drop(to);
    let blob = blob_path(dir, &sha);
    if std::fs::rename(&tmp, &blob).is_err() {
        backup::remove(&tmp);
        return Err(io(&blob));
    }
    added.push(blob);
    budget.bytes = budget.bytes.saturating_add(n);
    budget.blobs.insert(sha.clone());
    Ok(sha)
}

/// `OpenOptions` for the wrapper's own new files: mode 0600, no link
/// followed.
trait NoFollow {
    fn custom_flags_nofollow(&mut self) -> &mut Self;
}

impl NoFollow for std::fs::OpenOptions {
    fn custom_flags_nofollow(&mut self) -> &mut Self {
        use std::os::unix::fs::OpenOptionsExt;
        self.mode(0o600).custom_flags(libc::O_NOFOLLOW)
    }
}

/// Adds each path of `paths` the manifest does not cover yet (`backup
/// path`, called by [`crate::backup`] under the backup lock, its run
/// directory `dir` made): a path the shared refusal rule refuses
/// ([`path_refusal`]; a component starting with the probe's prefix
/// included, review P174-C4) is `path_refused` first, covered or not, as
/// the desk's signer refuses it (review P175 note); a path already
/// covered, or within one, is left as it is, so the record stays the state
/// before the run; one that holds a covered path, or whose names (itself,
/// its sibling's) collide with another path's (review P172-C1), is
/// `path_refused`. Each existing parent is probed for the renames a
/// restore needs (review P173: `restore_unsupported` without
/// them). `added` gathers the files placed. The run directory is synced
/// once the files are placed, before the manifest is written.
pub(crate) fn add(
    m: &mut Manifest,
    dir: &str,
    staging: &str,
    paths: &[String],
    added: &mut Vec<String>,
) -> Result<(), Stop> {
    let stop = |f: Fail| -> Stop { (f, None) };
    let mut budget = Budget {
        bytes: m.stored_bytes(),
        limit: limit("bytes", backup::ITEM_LIMIT),
        blobs: m
            .paths
            .iter()
            .flat_map(KeptPath::blobs)
            .map(|(s, _)| s.to_owned())
            .collect(),
        entries: m.paths.iter().map(|k| k.entries.len()).sum(),
        meta: m.paths.iter().flat_map(|k| &k.entries).map(meta_cost).sum(),
    };
    let max_entries = limit_usize("entries", MAX_PATH_ENTRIES);
    let max_meta = limit_usize("meta", MAX_META_BYTES);
    let mut probed = BTreeSet::new();
    let mut placed_any = false;
    for p in paths {
        if !backup_path_ok(p) {
            return Err(stop(Fail::new(Refusal::BadArgument)));
        }
        // Review P175 note: the refusal rule first, as the desk's signer
        // applies it, so a refused path is refused even when covered.
        if path_refusal(p).is_some() {
            return Err(stop(at(Refusal::PathRefused, p)));
        }
        if m.paths.iter().any(|k| within(p, &k.path)) {
            note(&format!("{p} is covered already"));
            continue;
        }
        let (parent, name) = split(p);
        let mut all: Vec<&str> = m.paths.iter().map(|k| k.path.as_str()).collect();
        all.push(p);
        if m.paths.iter().any(|k| within(&k.path, p)) || collision(&all, &m.run_id).is_some() {
            return Err(stop(at(Refusal::PathRefused, p)));
        }
        if m.paths.len() >= MAX_RUN_PATHS {
            return Err(stop(at(Refusal::BackupLimit, p)));
        }
        // Its sibling is named beside it.
        if sibling_name(name, &m.run_id).len() > MAX_NAME_BYTES {
            return Err(stop(at(Refusal::EntryUnsupported, p)));
        }
        if probed.insert(parent.to_owned())
            && let Parent::Open(fd, _) = open_parent(parent).map_err(stop)?
        {
            probe(fd.as_fd(), parent, &m.run_id).map_err(stop)?;
        }
        let before = added.len();
        let room = max_entries.saturating_sub(budget.entries);
        let meta_room = max_meta.saturating_sub(budget.meta);
        let mut sink = |f: &mut File, meta: &Meta, path: &str| {
            keep_file(f, meta, path, dir, staging, &mut budget, added)
        };
        let entries = walk(p, room, meta_room, &mut sink).map_err(stop)?;
        placed_any |= added.len() > before;
        budget.entries += entries.len();
        budget.meta += entries.iter().map(meta_cost).sum::<usize>();
        note(&match entries.first() {
            None => format!("{p} is absent"),
            Some(_) => format!("kept {p} ({} entries)", entries.len()),
        });
        m.paths.push(KeptPath {
            path: p.clone(),
            entries,
        });
    }
    m.paths.sort_by(|a, b| a.path.cmp(&b.path));
    if placed_any && (fault("path-dir-sync").is_err() || checks::sync_dir(dir).is_err()) {
        return Err(stop(io(dir)));
    }
    Ok(())
}

// --- the restore record ---

/// How one path is changed: one rename (**designer's call**, review P173),
/// journalled before it is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum How {
    /// The copy and the destination swapped with `RENAME_EXCHANGE`: the
    /// displaced entry is then at the sibling's name.
    Exchange,
    /// The destination absent now: the copy renamed in, `RENAME_NOREPLACE`.
    Put,
    /// The path absent before the run: the entry renamed to the sibling's
    /// name, `RENAME_NOREPLACE`.
    Remove,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pending {
    path: String,
    how: How,
    /// The built copy, and the entry planned to be displaced, by inode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    copy: Option<Ident>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    old: Option<Ident>,
    /// Review P172-C7: a rename displaced another entry than the one
    /// planned, or what is where cannot be stated: every later restore and
    /// discard of the run refuses (`destination_changed`) until the owner
    /// has dealt with it (DESIGN's owner recovery).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    uncertain: bool,
}

/// What a path's sibling holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Role {
    /// A copy being built, or left by a restore that stopped.
    Copy,
    /// The entry the path's rename displaced, kept until the item ends.
    Aside,
}

/// A path's sibling, as the record knows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Sibling {
    path: String,
    role: Role,
    /// Its inode; none for a copy recorded before its name is made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<Ident>,
    /// Review P173-C2: being removed. Marked durably before the removal
    /// begins and dropped only after it and its parent's sync: a retiring
    /// entry whose name is absent is synced and dropped; one whose name is
    /// present is ambiguous and never removed (`staging_entry`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    retiring: bool,
}

/// `restore.json` in the run directory (**designer's call**: the desk's
/// run record is Task 28's, and only the wrapper can write here): each
/// path's sibling (its copy or the entry set aside), and the step in
/// flight, if any.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    siblings: Vec<Sibling>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending: Option<Pending>,
}

impl Record {
    fn sibling(&self, path: &str) -> Option<&Sibling> {
        self.siblings.iter().find(|s| s.path == path)
    }

    fn set(&mut self, path: &str, role: Role, id: Option<Ident>) {
        self.drop_sibling(path);
        self.siblings.push(Sibling {
            path: path.to_owned(),
            role,
            id,
            retiring: false,
        });
        self.siblings.sort_by(|a, b| a.path.cmp(&b.path));
    }

    fn drop_sibling(&mut self, path: &str) {
        self.siblings.retain(|s| s.path != path);
    }

    fn retire(&mut self, path: &str) {
        if let Some(s) = self.siblings.iter_mut().find(|s| s.path == path) {
            s.retiring = true;
        }
    }
}

fn record_path(dir: &str) -> String {
    format!("{dir}/{RECORD}")
}

/// The run's restore record; empty if it has none. One that does not
/// parse, or names a path the manifest does not, or a path twice, is
/// `backup_unusable`.
fn read_record(r: &Restorable) -> Result<Record, Fail> {
    let path = record_path(&r.dir);
    let f = match checks::open_regular(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Record::default()),
        Err(_) => return Err(at(Refusal::BackupUnusable, &path)),
    };
    let raw = checks::read_capped(f, 4 << 20)
        .map_err(|_| io(&path))?
        .ok_or_else(|| at(Refusal::BackupUnusable, &path))?;
    let rec: Record =
        serde_json::from_slice(&raw).map_err(|_| at(Refusal::BackupUnusable, &path))?;
    let named = |p: &str| r.manifest.paths.iter().any(|k| k.path == p);
    let once: BTreeSet<&str> = rec.siblings.iter().map(|s| s.path.as_str()).collect();
    if !rec.siblings.iter().all(|s| named(&s.path))
        || once.len() != rec.siblings.len()
        || !rec.pending.as_ref().is_none_or(|p| named(&p.path))
    {
        return Err(at(Refusal::BackupUnusable, &path));
    }
    Ok(rec)
}

/// Replaces the run's restore record whole, durably (a temporary file,
/// synced, renamed, the directory synced); `what` names the write for the
/// test hooks (`staged`, `journal`, `clear`, `retire`).
fn write_record(r: &Restorable, rec: &Record, what: &str) -> Result<(), Fail> {
    let path = record_path(&r.dir);
    let tmp = format!("{path}.tmp");
    let body = serde_json::to_vec(rec).map_err(|_| io(&path))?;
    let written = (|| -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .custom_flags_nofollow()
            .open(&tmp)?;
        f.write_all(&body)?;
        if fault_at("restore-record", what).is_err() {
            return Err(std::io::Error::other("injected"));
        }
        f.sync_all()?;
        std::fs::rename(&tmp, &path)?;
        if fault_at("restore-record-sync", what).is_err() {
            return Err(std::io::Error::other("injected"));
        }
        checks::sync_dir(&r.dir)
    })();
    written.map_err(|_| {
        backup::remove(&tmp);
        io(&path)
    })
}

/// Syncs the directory `fd` (a path's parent after a change in it); `what`
/// names the step for the test hooks (`staged`, `rename`, `reconcile`,
/// `retire`).
fn sync_parent(fd: BorrowedFd<'_>, dir: &str, what: &str) -> Result<(), Fail> {
    if fault_at("restore-parent-sync", what).is_err() {
        return Err(io(dir));
    }
    rfs::fsync(fd).map_err(|_| io(dir))
}

fn ident_at(fd: BorrowedFd<'_>, name: &str, dir: &str) -> Result<Option<Ident>, Fail> {
    meta_at(fd, name)
        .map(|m| m.map(|m| m.id))
        .map_err(|_| io(dir))
}

/// Review P172-C7, P173-C3: what is where is not what the journalled step
/// planned: the journal keeps it, marked uncertain, and the request says
/// so (`destination_changed`).
fn uncertain(r: &Restorable, rec: &mut Record, path: &str) -> Fail {
    note(&format!(
        "{path}: not the entries planned; the step is uncertain"
    ));
    if let Some(p) = rec.pending.as_mut() {
        p.uncertain = true;
    }
    let _ = write_record(r, rec, "journal");
    at(Refusal::DestinationChanged, path)
}

/// The journalled step reconciled with what is there (review P173: no
/// rename; the record only follows the namespace). Its one rename either
/// happened (the destination and the sibling hold what it leaves) or did
/// not (the destination still the planned entry, or absent for a put);
/// anything else is uncertain (`destination_changed`). The parent is synced
/// before the journal entry is cleared, durably (review P172-C2): a failed
/// sync keeps it. The path joins `changed` if its rename had happened.
fn reconcile(r: &Restorable, rec: &mut Record, changed: &mut BTreeSet<String>) -> Result<(), Fail> {
    let Some(p) = rec.pending.clone() else {
        return Ok(());
    };
    if p.uncertain {
        return Err(at(Refusal::DestinationChanged, &p.path));
    }
    let (dir, name) = split(&p.path);
    let fd = match open_parent(dir)? {
        Parent::Open(fd, _) => fd,
        Parent::Missing => return Err(uncertain(r, rec, &p.path)),
    };
    let sib = sibling_name(name, &r.manifest.run_id);
    let n = ident_at(fd.as_fd(), name, dir)?;
    let s = ident_at(fd.as_fd(), &sib, dir)?;
    let is = |x: Option<Ident>, y: Option<Ident>| x.is_some() && x == y;
    note(&format!(
        "reconciling the journalled {:?} of {}",
        p.how, p.path
    ));
    let done = match p.how {
        How::Exchange if is(n, p.old) => false,
        How::Exchange if is(n, p.copy) && is(s, p.old) => true,
        How::Put if n.is_none() => false,
        How::Put if is(n, p.copy) && s.is_none() => true,
        How::Remove if is(n, p.old) && s.is_none() => false,
        How::Remove if n.is_none() && is(s, p.old) => true,
        _ => return Err(uncertain(r, rec, &p.path)),
    };
    // A rename found done is this run's change, reported from here on,
    // even if what follows fails (review P173-C6).
    if done {
        changed.insert(p.path.clone());
    }
    sync_parent(fd.as_fd(), dir, "reconcile")?;
    if done {
        settled(rec, &p);
    }
    rec.pending = None;
    write_record(r, rec, "clear")
}

/// The record after a path's rename: its sibling now the displaced entry,
/// or (a put) gone.
fn settled(rec: &mut Record, p: &Pending) {
    match (p.how, p.old) {
        (How::Exchange | How::Remove, Some(old)) => rec.set(&p.path, Role::Aside, Some(old)),
        _ => rec.drop_sibling(&p.path),
    }
}

/// Removes a recorded sibling, crash-safe (review P173-C2): its record
/// entry marked retiring, durably; the entry removed (only if it is still
/// the recorded inode); the parent synced; the record entry dropped,
/// durably. A stop anywhere leaves either the entry and a retiring record
/// (ambiguous: refused, never removed) or no entry and a retiring record
/// (synced and dropped by [`survey`]).
fn retire(
    r: &Restorable,
    rec: &mut Record,
    fd: BorrowedFd<'_>,
    dir: &str,
    path: &str,
    id: Ident,
) -> Result<(), Fail> {
    let (_, name) = split(path);
    let sib = sibling_name(name, &r.manifest.run_id);
    let sib_path = full(dir, &sib).replacen("//", "/", 1);
    rec.retire(path);
    write_record(r, rec, "retire")?;
    remove_tree(fd, &sib, &sib_path, 0, Some(id), &mut Removal::new())?;
    crash("retire-crash");
    sync_parent(fd, dir, "retire")?;
    rec.drop_sibling(path);
    write_record(r, rec, "clear")
}

/// What a path's sibling holds now, once the record agrees with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Now {
    Nothing,
    /// A copy a stopped restore left, the record naming it by inode.
    Copy(Ident),
    /// The entry the path's rename displaced, the record naming it.
    Aside(Ident),
}

/// Each path's sibling, the record made to agree with the namespace
/// without removing anything (review P173-C2): a retiring record whose
/// name is absent is synced and dropped; a record whose name is absent
/// (a copy never made, an entry the owner removed) is dropped. Something at
/// the sibling's name the record does not account for, or a retiring
/// record whose name is present (ambiguous), is `staging_entry`, naming it;
/// another entry where the record's aside was is `replaced_entry`. Nothing
/// is removed here. Only a root process can make an entry in a parent
/// root's alone, so an inode reused there is a correctness concern, not an
/// attack: the retiring protocol keeps a record from outliving its inode.
fn survey(
    r: &Restorable,
    rec: &mut Record,
    k: &KeptPath,
    fd: BorrowedFd<'_>,
    dir: &str,
) -> Result<Now, Fail> {
    let (_, name) = split(&k.path);
    let sib = sibling_name(name, &r.manifest.run_id);
    let sib_path = full(dir, &sib).replacen("//", "/", 1);
    let s = ident_at(fd, &sib, dir)?;
    let entry = rec.sibling(&k.path).cloned();
    let now = match (entry, s) {
        (None, None) => Now::Nothing,
        (None, Some(_)) => return Err(at(Refusal::StagingEntry, &sib_path)),
        (Some(e), None) => {
            if e.retiring {
                sync_parent(fd, dir, "retire")?;
            }
            rec.drop_sibling(&k.path);
            write_record(r, rec, "clear")?;
            Now::Nothing
        }
        (Some(e), Some(_)) if e.retiring => return Err(at(Refusal::StagingEntry, &sib_path)),
        (Some(e), Some(x)) if e.id == Some(x) => match e.role {
            Role::Copy => Now::Copy(x),
            Role::Aside => Now::Aside(x),
        },
        (Some(e), Some(_)) if e.role == Role::Aside => {
            return Err(at(Refusal::ReplacedEntry, &sib_path));
        }
        (Some(_), Some(_)) => return Err(at(Refusal::StagingEntry, &sib_path)),
    };
    Ok(now)
}

// --- building a copy ---

/// Builds entry `i` of `k` beneath a copy being built (and, for a
/// directory, everything beneath it) as `name` in the directory `dir`,
/// each file from its stored content, hashed again as it is written, each
/// entry's attributes set and the entry synced.
fn build(
    r: &Restorable,
    k: &KeptPath,
    children: &BTreeMap<&str, Vec<usize>>,
    dir: BorrowedFd<'_>,
    name: &str,
    i: usize,
    depth: usize,
) -> Result<(), Fail> {
    let e = &k.entries[i];
    let path = full(&k.path, &e.rel);
    if depth > MAX_DEPTH {
        return Err(at(Refusal::BackupLimit, &path));
    }
    let failed = |_| io(&path);
    match e.kind {
        PathKind::File => {
            let fd = rfs::openat(
                dir,
                name,
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::from_bits_truncate(0o600),
            )
            .map_err(failed)?;
            let to = File::from(fd);
            fill_file(r, e, &to, &path)?;
            attributes(to.as_fd(), e, &path)?;
            if fault("restore-file-sync").is_err() {
                return Err(io(&path));
            }
            to.sync_all().map_err(|_| io(&path))
        }
        PathKind::Directory => {
            rfs::mkdirat(dir, name, Mode::from_bits_truncate(0o700)).map_err(failed)?;
            let fd = open_dir_at(dir, name).map_err(failed)?;
            fill_dir(r, k, children, fd.as_fd(), e, depth)?;
            attributes(fd.as_fd(), e, &path)?;
            if fault("restore-file-sync").is_err() {
                return Err(io(&path));
            }
            rfs::fsync(&fd).map_err(failed)
        }
        PathKind::Symlink => {
            let target = e.target.as_deref().unwrap_or_default();
            rfs::symlinkat(target, dir, name).map_err(failed)?;
            link_attributes(dir, name, e, &path)
        }
    }
}

/// A file's content from its stored copy, at most its recorded size plus
/// one byte read (review P172-C5), checked against the manifest.
fn fill_file(r: &Restorable, e: &Entry, mut to: &File, path: &str) -> Result<(), Fail> {
    let sha = e.sha256.as_deref().unwrap_or_default();
    let blob = blob_path(&r.dir, sha);
    let size = e.size.unwrap_or_default();
    let mut from = checks::open_regular(&blob).map_err(|_| at(Refusal::BackupUnusable, &blob))?;
    let (got, n) = hash_copy(&mut from, Some(&mut to as &mut dyn Write), path, size)
        .map_err(|_| at(Refusal::BackupUnusable, &blob))?;
    if got != sha || n != size {
        return Err(at(Refusal::BackupUnusable, &blob));
    }
    Ok(())
}

/// A directory's entries, each built whole.
fn fill_dir(
    r: &Restorable,
    k: &KeptPath,
    children: &BTreeMap<&str, Vec<usize>>,
    fd: BorrowedFd<'_>,
    e: &Entry,
    depth: usize,
) -> Result<(), Fail> {
    for &c in children
        .get(e.rel.as_str())
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        let child = last_name(&k.entries[c].rel);
        build(r, k, children, fd, child, c, depth + 1)?;
    }
    Ok(())
}

fn link_attributes(dir: BorrowedFd<'_>, name: &str, e: &Entry, path: &str) -> Result<(), Fail> {
    let failed = |_| io(path);
    rfs::chownat(
        dir,
        name,
        Some(rfs::Uid::from_raw(e.uid)),
        Some(rfs::Gid::from_raw(e.gid)),
        AtFlags::SYMLINK_NOFOLLOW,
    )
    .map_err(failed)?;
    rfs::utimensat(dir, name, &times(e), AtFlags::SYMLINK_NOFOLLOW).map_err(failed)
}

/// The top of a path's copy, made as `name` in `dir` (review P172-C3):
/// a directory or file root's, mode 0700 or 0600, so nothing beneath it can
/// be reached or changed by anyone else while it is built and until it is
/// checked; a link as it is. Its descriptor (none for a link) and inode.
fn make_top(
    dir: BorrowedFd<'_>,
    name: &str,
    e: &Entry,
    path: &str,
) -> Result<(Option<OwnedFd>, Ident), Fail> {
    let failed = |_| io(path);
    let fd = match e.kind {
        PathKind::File => Some(
            rfs::openat(
                dir,
                name,
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::from_bits_truncate(0o600),
            )
            .map_err(failed)?,
        ),
        PathKind::Directory => {
            rfs::mkdirat(dir, name, Mode::from_bits_truncate(0o700)).map_err(failed)?;
            Some(open_dir_at(dir, name).map_err(failed)?)
        }
        PathKind::Symlink => {
            rfs::symlinkat(e.target.as_deref().unwrap_or_default(), dir, name).map_err(failed)?;
            None
        }
    };
    let id = match &fd {
        Some(fd) => meta_of(fd.as_fd()).map_err(failed)?.id,
        None => ident_at(dir, name, path)?.ok_or_else(|| io(path))?,
    };
    Ok((fd, id))
}

/// Fills a copy whose top [`make_top`] made: a file's content, or a
/// directory's entries; then syncs the top.
fn fill_top(r: &Restorable, k: &KeptPath, top: OwnedFd, path: &str) -> Result<(), Fail> {
    let e = &k.entries[0];
    match e.kind {
        PathKind::File => {
            let to = File::from(top);
            fill_file(r, e, &to, path)?;
            if fault("restore-file-sync").is_err() {
                return Err(io(path));
            }
            to.sync_all().map_err(|_| io(path))
        }
        _ => {
            fill_dir(r, k, &children(k), top.as_fd(), e, 0)?;
            if fault("restore-file-sync").is_err() {
                return Err(io(path));
            }
            rfs::fsync(&top).map_err(|_| io(path))
        }
    }
}

/// The last step before a copy replaces anything (review P172-C3): the
/// copy, still closed to everyone, checked whole against the manifest
/// (`restore_unverified`, naming it); then its top entry's owner,
/// extended attributes, mode and time set, and synced.
fn finish_copy(
    dir: BorrowedFd<'_>,
    name: &str,
    k: &KeptPath,
    copy_path: &str,
    id: Option<Ident>,
) -> Result<(), Fail> {
    if !copy_matches(k, copy_path) {
        return Err(at(Refusal::RestoreUnverified, copy_path));
    }
    let e = &k.entries[0];
    let failed = |_| io(copy_path);
    let fd = match e.kind {
        PathKind::Symlink => {
            if ident_at(dir, name, copy_path)? != id {
                return Err(at(Refusal::RestoreUnverified, copy_path));
            }
            return link_attributes(dir, name, e, copy_path);
        }
        PathKind::Directory => open_dir_at(dir, name).map_err(failed)?,
        PathKind::File => open_file_at(dir, name).map_err(failed)?,
    };
    if Some(meta_of(fd.as_fd()).map_err(failed)?.id) != id {
        return Err(at(Refusal::RestoreUnverified, copy_path));
    }
    attributes(fd.as_fd(), e, copy_path)?;
    if fault("restore-file-sync").is_err() {
        return Err(io(copy_path));
    }
    rfs::fsync(&fd).map_err(failed)
}

fn times(e: &Entry) -> rfs::Timestamps {
    rfs::Timestamps {
        last_access: rfs::Timespec {
            tv_sec: 0,
            tv_nsec: rfs::UTIME_OMIT,
        },
        last_modification: rfs::Timespec {
            tv_sec: e.mtime,
            tv_nsec: i64::from(e.mtime_nsec),
        },
    }
}

/// An entry's owner first (it clears setuid, setgid and
/// `security.capability`), then exactly its extended attributes (one
/// inherited from a default ACL above it removed), its mode (which, set
/// after an ACL, leaves its mask as recorded) and its time.
fn attributes(fd: BorrowedFd<'_>, e: &Entry, path: &str) -> Result<(), Fail> {
    let failed = |_| io(path);
    rfs::fchown(
        fd,
        Some(rfs::Uid::from_raw(e.uid)),
        Some(rfs::Gid::from_raw(e.gid)),
    )
    .map_err(failed)?;
    let mut buf = vec![0u8; MAX_XATTR_BYTES];
    let n = match rfs::flistxattr(fd, &mut buf[..]) {
        Ok(n) => n,
        Err(Errno::NOTSUP) => 0,
        Err(_) => return Err(io(path)),
    };
    for name in buf[..n].split(|b| *b == 0).filter(|n| !n.is_empty()) {
        let name = std::str::from_utf8(name).map_err(|_| io(path))?;
        if !e.xattrs.iter().any(|x| x.name == name) {
            rfs::fremovexattr(fd, name).map_err(failed)?;
        }
    }
    for x in &e.xattrs {
        let value = unhex(&x.value).ok_or_else(|| io(path))?;
        rfs::fsetxattr(fd, x.name.as_str(), &value, XattrFlags::empty()).map_err(failed)?;
    }
    rfs::fchmod(fd, Mode::from_bits_truncate(e.mode)).map_err(failed)?;
    rfs::futimens(fd, &times(e)).map_err(failed)
}

/// What one removal may still take (review P174-C2): entries and bytes of
/// names, shared by the whole removal and charged when a name is queued,
/// as the walk's are.
struct Removal {
    room: usize,
    meta_room: usize,
}

impl Removal {
    fn new() -> Removal {
        Removal {
            room: limit_usize("entries", MAX_PATH_ENTRIES),
            meta_room: limit_usize("meta", MAX_META_BYTES),
        }
    }
}

/// Removes `name` in `dir` and everything beneath it, through descriptors,
/// following no link and staying on `dir`'s file system; with `expect`,
/// only if `name` is still that inode (review P172-C7: `replaced_entry`
/// otherwise, nothing removed). One bound for the whole removal (review
/// P174-C2): more entries, bytes of names or depth than it allows stops it
/// (`removal_limit`, naming the directory), partly done; another file
/// system beneath, or anything that cannot be read, stops it too (`io`).
fn remove_tree(
    dir: BorrowedFd<'_>,
    name: &str,
    path: &str,
    depth: usize,
    expect: Option<Ident>,
    bound: &mut Removal,
) -> Result<(), Fail> {
    let failed = |_| io(path);
    let Some(m) = meta_at(dir, name).map_err(failed)? else {
        return Ok(());
    };
    if expect.is_some_and(|id| id != m.id) {
        return Err(at(Refusal::ReplacedEntry, path));
    }
    if m.kind == Some(PathKind::Directory) {
        let limited = || at(Refusal::RemovalLimit, path);
        if depth > MAX_DEPTH {
            return Err(limited());
        }
        let fd = open_dir_at(dir, name).map_err(failed)?;
        let opened = meta_of(fd.as_fd()).map_err(failed)?;
        let parent = meta_of(dir).map_err(failed)?;
        if opened.id != m.id || opened.dev() != parent.dev() {
            return Err(io(path));
        }
        let names = match list_dir(fd.as_fd(), path, bound.room) {
            Ok(n) => n,
            Err(f) if f.code == Refusal::BackupLimit => return Err(limited()),
            Err(_) => return Err(io(path)),
        };
        let bytes: usize = names
            .iter()
            .map(|n| queued_cost(path.len() + n.len()))
            .sum();
        if bytes > bound.meta_room {
            return Err(limited());
        }
        bound.room -= names.len();
        bound.meta_room -= bytes;
        for n in names {
            remove_tree(
                fd.as_fd(),
                &n,
                &format!("{path}/{n}"),
                depth + 1,
                None,
                bound,
            )?;
        }
        rfs::unlinkat(dir, name, AtFlags::REMOVEDIR).map_err(failed)
    } else {
        rfs::unlinkat(dir, name, AtFlags::empty()).map_err(failed)
    }
}

/// The entries of `k` grouped by their directory: for each directory's
/// relative path, its children's indices.
fn children(k: &KeptPath) -> BTreeMap<&str, Vec<usize>> {
    let mut m: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (i, e) in k.entries.iter().enumerate().skip(1) {
        m.entry(parent_rel(&e.rel)).or_default().push(i);
    }
    m
}

/// What `path` holds now, each file hashed (at most its size plus one
/// byte).
fn read_now(path: &str) -> Result<Vec<Entry>, Fail> {
    let mut sink =
        |f: &mut File, m: &Meta, path: &str| hash_copy(f, None, path, m.size).map(|(s, _)| s);
    walk(path, MAX_PATH_ENTRIES, MAX_META_BYTES, &mut sink)
}

/// Whether `k` reads now as the manifest records it (the check after a
/// restore, and before skipping a path an earlier restore of the run put
/// back).
pub(crate) fn matches(k: &KeptPath) -> bool {
    read_now(&k.path).is_ok_and(|e| e == k.entries)
}

/// Whether the copy of `k` at `copy_path`, still root's and closed,
/// reads as `k` records it, its top entry's owner, mode, time and
/// attributes aside (they are set only after this check).
fn copy_matches(k: &KeptPath, copy_path: &str) -> bool {
    let Ok(got) = read_now(copy_path) else {
        return false;
    };
    let (Some((top, rest)), Some((want, want_rest))) = (got.split_first(), k.entries.split_first())
    else {
        return false;
    };
    (top.kind, &top.size, &top.sha256, &top.target)
        == (want.kind, &want.size, &want.sha256, &want.target)
        && rest == want_rest
}

// --- restore path ---

/// What to do with one path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Plan {
    /// Nothing: absent before and now, or reading as recorded already.
    Skip,
    Exchange,
    Put,
    Remove,
}

struct Target<'a> {
    k: &'a KeptPath,
    dir: &'a str,
    name: &'a str,
    fd: Option<OwnedFd>,
    plan: Plan,
    /// The entry there when planned.
    now: Option<Ident>,
    /// The copy, once its top is made.
    copy: Option<Ident>,
}

impl Target<'_> {
    fn needs_copy(&self) -> bool {
        matches!(self.plan, Plan::Exchange | Plan::Put)
    }
}

/// The outcome of a path verb.
fn outcome(verb: &str) -> Outcome {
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
        paths: Some(Vec::new()),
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

/// The request's outcome: every path it changed, or found its stopped step
/// had changed (review P172-C4; P173-C6: a path once in `changed` is never
/// taken out of it), and its refusal, if any.
fn ended(mut o: Outcome, changed: &BTreeSet<String>, fail: Option<&Fail>) -> Outcome {
    o.paths = Some(changed.iter().cloned().collect());
    o.changed = !changed.is_empty();
    if let Some(f) = fail {
        note(&format!(
            "refused: {} {}",
            f.code.as_str(),
            f.detail.as_deref().unwrap_or("-")
        ));
        o.refused = Some(Refused {
            code: f.code,
            detail: f
                .detail
                .clone()
                .filter(|d| ud_root_proto::grammar::detail_path_ok(d)),
        });
    }
    o
}

/// The record, durable before the request changes anything more (review
/// P172-C4): changed, incomplete, the paths it has changed and is about to
/// change.
fn provisional(id: &str, o: &Outcome, paths: &BTreeSet<String>) -> Result<(), Fail> {
    if paths.is_empty() {
        return Ok(());
    }
    crate::state::write_outcome(
        id,
        &Outcome {
            changed: true,
            complete: false,
            paths: Some(paths.iter().cloned().collect()),
            ..o.clone()
        },
    )
}

/// Each path's parent opened, its sibling surveyed (a copy a stopped
/// restore left, recorded by inode, removed by the retiring protocol), and
/// what to do with it.
fn plan<'a>(r: &'a Restorable, rec: &mut Record) -> Result<Vec<Target<'a>>, Fail> {
    let mut out = Vec::new();
    for k in &r.manifest.paths {
        let (dir, name) = split(&k.path);
        let fd = match open_parent(dir)? {
            Parent::Open(fd, _) => fd,
            Parent::Missing if k.entries.is_empty() => {
                out.push(Target {
                    k,
                    dir,
                    name,
                    fd: None,
                    plan: Plan::Skip,
                    now: None,
                    copy: None,
                });
                continue;
            }
            Parent::Missing => return Err(at(Refusal::PathParentUnusable, dir)),
        };
        let mut sib = survey(r, rec, k, fd.as_fd(), dir)?;
        if let Now::Copy(id) = sib {
            note(&format!(
                "{}: removing the copy a stopped restore left",
                k.path
            ));
            retire(r, rec, fd.as_fd(), dir, &k.path, id)?;
            sib = Now::Nothing;
        }
        let now = ident_at(fd.as_fd(), name, dir)?;
        let plan = if matches(k) {
            // Reads as recorded already (untouched by the run, or put back
            // by an earlier restore of it): nothing to do.
            Plan::Skip
        } else if sib != Now::Nothing {
            // Put back by an earlier restore, and changed since: its
            // replaced entry is kept, so this one is not displaced.
            let sib_name = full(dir, &sibling_name(name, &r.manifest.run_id));
            return Err(at(Refusal::ReplacedEntry, &sib_name.replacen("//", "/", 1)));
        } else {
            match (k.entries.is_empty(), now) {
                (true, None) => Plan::Skip,
                (true, Some(_)) => Plan::Remove,
                (false, None) => Plan::Put,
                (false, Some(_)) => Plan::Exchange,
            }
        };
        out.push(Target {
            k,
            dir,
            name,
            fd: Some(fd),
            plan,
            now,
            copy: None,
        });
    }
    Ok(out)
}

/// Removes the copies made so far (a restore that stopped before using
/// them), each by the retiring protocol; best effort (**designer's call**,
/// review P175 note): the request keeps its own refusal, and a cleanup
/// that did not complete (a removal's bound, a failure) is noted in the
/// log. The copy may remain, its record retiring if it got so far: the
/// next request's survey refuses a present one (`staging_entry`) until
/// the owner removes it, and reconciles an absent one (review P176-C1).
fn unbuild(r: &Restorable, rec: &mut Record, targets: &[Target<'_>]) {
    for t in targets {
        if let (Some(fd), Some(id)) = (&t.fd, t.copy)
            && retire(r, rec, fd.as_fd(), t.dir, &t.k.path, id).is_err()
        {
            let (_, name) = split(&t.k.path);
            let sib = full(t.dir, &sibling_name(name, &r.manifest.run_id)).replacen("//", "/", 1);
            note(&format!(
                "{sib}: the stopped restore's cleanup of its copy did not complete; a copy left there is refused by the next request, an absent one reconciled"
            ));
        }
    }
}

/// Makes every copy (review P172-C1): each recorded before its name is
/// made, and by inode once it is (two durable writes for all), then built
/// whole, its top root's and closed.
fn build_copies(r: &Restorable, rec: &mut Record, targets: &mut [Target<'_>]) -> Result<(), Fail> {
    let run = &r.manifest.run_id;
    for t in targets.iter().filter(|t| t.needs_copy()) {
        rec.set(&t.k.path, Role::Copy, None);
    }
    write_record(r, rec, "staged")?;
    crash("restore-named-crash");
    let mut tops = Vec::new();
    for t in targets.iter_mut().filter(|t| t.needs_copy()) {
        let Some(fd) = t.fd.as_ref() else { continue };
        let name = sibling_name(t.name, run);
        let (top, id) = make_top(fd.as_fd(), &name, &t.k.entries[0], &full(t.dir, &name))?;
        t.copy = Some(id);
        tops.push((t.k, full(t.dir, &name), top));
    }
    // Review P174-C1: each top, and its entry in its parent, durable
    // before the record names its inode; until then the record names the
    // copy by name alone, which refuses whatever occupies that name.
    for (_, path, top) in &tops {
        if let Some(top) = top {
            rfs::fsync(top).map_err(|_| io(path))?;
        }
    }
    let mut synced = BTreeSet::new();
    for t in targets.iter().filter(|t| t.copy.is_some()) {
        if let Some(fd) = t.fd.as_ref()
            && synced.insert(t.dir)
        {
            sync_parent(fd.as_fd(), t.dir, "staged")?;
        }
    }
    for t in targets.iter().filter(|t| t.needs_copy()) {
        rec.set(&t.k.path, Role::Copy, t.copy);
    }
    write_record(r, rec, "staged")?;
    for (k, path, top) in tops {
        if let Some(top) = top {
            fill_top(r, k, top, &path)?;
        }
    }
    Ok(())
}

/// Makes the change of one path: one rename, journalled (the module's
/// order), the identities checked immediately before it and after it
/// (review P173-C3). `began` is set once the rename may have happened.
fn replace(r: &Restorable, rec: &mut Record, t: &Target<'_>, began: &mut bool) -> Result<(), Fail> {
    let run = &r.manifest.run_id;
    let fd = t.fd.as_ref().ok_or_else(|| io(t.dir))?.as_fd();
    let sib = sibling_name(t.name, run);
    let path = &t.k.path;
    if t.plan == Plan::Skip {
        return Ok(());
    }
    if t.needs_copy() {
        finish_copy(fd, &sib, t.k, &full(t.dir, &sib), t.copy)?;
    }
    let how = match t.plan {
        Plan::Exchange => How::Exchange,
        Plan::Put => How::Put,
        _ => How::Remove,
    };
    let step = Pending {
        path: path.clone(),
        how,
        copy: t.copy,
        old: t.now,
        uncertain: false,
    };
    rec.pending = Some(step.clone());
    if let Err(f) = write_record(r, rec, "journal") {
        rec.pending = None;
        return Err(f);
    }
    // What the rename must find, and what it must leave: the destination,
    // and the sibling (the copy, or nothing for a removal).
    let (n_before, s_before, n_after, s_after) = match how {
        How::Exchange => (t.now, t.copy, t.copy, t.now),
        How::Put => (None, t.copy, t.copy, None),
        How::Remove => (t.now, None, None, t.now),
    };
    #[cfg(feature = "test-hooks")]
    crate::hooks::path_event("swap-before-check", path);
    let found = (ident_at(fd, t.name, t.dir)?, ident_at(fd, &sib, t.dir)?);
    if found != (n_before, s_before) {
        // Nothing renamed: the journal entry is cleared, or, if that write
        // fails, found not done by the next reconcile.
        note(&format!("{path} changed since the restore planned it"));
        rec.pending = None;
        let _ = write_record(r, rec, "clear");
        return Err(at(Refusal::DestinationChanged, path));
    }
    #[cfg(feature = "test-hooks")]
    crate::hooks::path_event("swap-before-rename", path);
    *began = true;
    let renamed = match how {
        How::Exchange => rfs::renameat_with(fd, &sib, fd, t.name, RenameFlags::EXCHANGE),
        How::Put => rfs::renameat_with(fd, &sib, fd, t.name, RenameFlags::NOREPLACE),
        How::Remove => rfs::renameat_with(fd, t.name, fd, &sib, RenameFlags::NOREPLACE),
    };
    if renamed.is_err() {
        // A rename that fails changes nothing; the journal entry stays for
        // the next reconcile, which finds it not done.
        return Err(io(path));
    }
    let left = (ident_at(fd, t.name, t.dir)?, ident_at(fd, &sib, t.dir)?);
    if left != (n_after, s_after) {
        return Err(uncertain(r, rec, path));
    }
    crash("restore-rename-crash");
    sync_parent(fd, t.dir, "rename")?;
    settled(rec, &step);
    rec.pending = None;
    write_record(r, rec, "clear")
}

/// `restore path <key> <manifest>` (see the module): the paths changed, in
/// `paths`, those whose stopped step it found done included; changed
/// exactly when one was. Each change is preceded by a durable provisional
/// outcome naming it (review P172-C4).
pub(crate) fn restore(id: &str, run_id: &str, item_id: &str, key: &str, digest: &str) -> Outcome {
    let o = outcome("restore");
    let mut changed = BTreeSet::new();
    note("reading the run's backup");
    let r = match backup::open_for_restore(run_id, item_id, key, digest, Blobs::Files) {
        Ok(r) => r,
        Err(f) => return ended(o, &changed, Some(&f)),
    };
    let mut rec = match no_collision(&r.manifest).and_then(|()| read_record(&r)) {
        Ok(rec) => rec,
        Err(f) => return ended(o, &changed, Some(&f)),
    };
    if let Some(p) = &rec.pending
        && let Err(f) = provisional(id, &o, &BTreeSet::from([p.path.clone()]))
    {
        return ended(o, &changed, Some(&f));
    }
    if let Err(f) = reconcile(&r, &mut rec, &mut changed) {
        return ended(o, &changed, Some(&f));
    }
    let mut targets = match plan(&r, &mut rec) {
        Ok(t) => t,
        Err(f) => return ended(o, &changed, Some(&f)),
    };
    // The renames this restore needs exist on each parent's file system
    // (review P173), before anything is built or moved.
    let mut probed = BTreeSet::new();
    for t in targets.iter().filter(|t| t.plan != Plan::Skip) {
        if let Some(fd) = &t.fd
            && probed.insert(t.dir)
            && let Err(f) = probe(fd.as_fd(), t.dir, &r.manifest.run_id)
        {
            return ended(o, &changed, Some(&f));
        }
    }
    // Every copy built, whole and synced, before anything is replaced.
    if let Err(f) = build_copies(&r, &mut rec, &mut targets) {
        unbuild(&r, &mut rec, &targets);
        return ended(o, &changed, Some(&f));
    }
    crash("restore-built-crash");
    let mut changing = changed.clone();
    changing.extend(
        targets
            .iter()
            .filter(|t| t.plan != Plan::Skip)
            .map(|t| t.k.path.clone()),
    );
    if let Err(f) = provisional(id, &o, &changing) {
        unbuild(&r, &mut rec, &targets);
        return ended(o, &changed, Some(&f));
    }
    for (i, t) in targets.iter().enumerate() {
        if t.plan == Plan::Skip {
            continue;
        }
        note(&format!("{:?} {}", t.plan, t.k.path));
        let mut began = false;
        let done = replace(&r, &mut rec, t, &mut began);
        if began {
            changed.insert(t.k.path.clone());
        }
        if let Err(f) = done {
            // Its copy, unless the rename may have used it: then the next
            // reconcile accounts for it.
            if !began {
                unbuild(&r, &mut rec, std::slice::from_ref(t));
            }
            unbuild(&r, &mut rec, &targets[i + 1..]);
            return ended(o, &changed, Some(&f));
        }
    }
    for k in &r.manifest.paths {
        if !matches(k) {
            return ended(o, &changed, Some(&at(Refusal::RestoreUnverified, &k.path)));
        }
    }
    note("every path reads as the run's backup recorded it");
    ended(o, &changed, None)
}

/// `discard-replaced <key> <manifest>` (**designer's call**, see the
/// module): when the item ends, removes each path's sibling the record
/// names (the entry its restore set aside, or a copy a stopped restore
/// left), by the retiring protocol, and only if it is still that inode.
/// Before anything is removed (review P173-C1): a step still journalled
/// refuses (`destination_changed` if uncertain, else `restore_unverified`:
/// the restore must finish first); every destination whose aside goes must
/// read as the manifest records it (`restore_unverified`), whatever this
/// or an earlier request did; and something the record does not account
/// for refuses (`staging_entry`, `replaced_entry`), and is left. A
/// provisional outcome names what it will remove (review P172-C4).
pub(crate) fn discard(id: &str, run_id: &str, item_id: &str, key: &str, digest: &str) -> Outcome {
    let o = outcome("discard-replaced");
    let mut changed = BTreeSet::new();
    let r = match backup::open_for_restore(run_id, item_id, key, digest, Blobs::Skip) {
        Ok(r) => r,
        Err(f) => return ended(o, &changed, Some(&f)),
    };
    let mut rec = match no_collision(&r.manifest).and_then(|()| read_record(&r)) {
        Ok(rec) => rec,
        Err(f) => return ended(o, &changed, Some(&f)),
    };
    if let Some(p) = &rec.pending {
        let code = if p.uncertain {
            Refusal::DestinationChanged
        } else {
            Refusal::RestoreUnverified
        };
        let f = at(code, &p.path);
        return ended(o, &changed, Some(&f));
    }
    let mut doomed = Vec::new();
    for k in &r.manifest.paths {
        let (dir, _) = split(&k.path);
        let fd = match open_parent(dir) {
            Ok(Parent::Open(fd, _)) => fd,
            Ok(Parent::Missing) => continue,
            Err(f) => return ended(o, &changed, Some(&f)),
        };
        match survey(&r, &mut rec, k, fd.as_fd(), dir) {
            Ok(Now::Nothing) => {}
            Ok(Now::Aside(id)) => {
                // Review P173-C1: every destination is verified before its
                // replaced entry goes, each time.
                if !matches(k) {
                    let f = at(Refusal::RestoreUnverified, &k.path);
                    return ended(o, &changed, Some(&f));
                }
                doomed.push((k, fd, dir, id, true));
            }
            Ok(Now::Copy(id)) => doomed.push((k, fd, dir, id, false)),
            Err(f) => return ended(o, &changed, Some(&f)),
        }
    }
    let removing: BTreeSet<String> = doomed
        .iter()
        .filter(|d| d.4)
        .map(|d| d.0.path.clone())
        .collect();
    if let Err(f) = provisional(id, &o, &removing) {
        return ended(o, &changed, Some(&f));
    }
    for (k, fd, dir, id, aside) in doomed {
        let (_, name) = split(&k.path);
        let sib_path = full(dir, &sibling_name(name, &r.manifest.run_id)).replacen("//", "/", 1);
        note(&format!("removing {sib_path}"));
        #[cfg(feature = "test-hooks")]
        crate::hooks::path_event("swap-before-remove", &sib_path);
        // Review P173-C6: a path joins `changed` once its removal may
        // begin, and is never taken out again; one whose entry is found
        // replaced before anything is removed never joins.
        let there = match ident_at(fd.as_fd(), &sibling_name(name, &r.manifest.run_id), dir) {
            Ok(x) => x,
            Err(f) => return ended(o, &changed, Some(&f)),
        };
        if there != Some(id) {
            let f = at(Refusal::ReplacedEntry, &sib_path);
            return ended(o, &changed, Some(&f));
        }
        if aside {
            changed.insert(k.path.clone());
        }
        if let Err(f) = retire(&r, &mut rec, fd.as_fd(), dir, &k.path, id) {
            return ended(o, &changed, Some(&f));
        }
    }
    ended(o, &changed, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(rel: &str, kind: PathKind) -> Entry {
        Entry {
            rel: rel.into(),
            kind,
            mode: 0o755,
            uid: 0,
            gid: 0,
            mtime: 1_800_000_000,
            mtime_nsec: 5,
            size: (kind == PathKind::File).then_some(3),
            sha256: (kind == PathKind::File).then(|| "a".repeat(64)),
            target: (kind == PathKind::Symlink).then(|| "../x".into()),
            xattrs: Vec::new(),
        }
    }

    fn tree() -> KeptPath {
        KeptPath {
            path: "/opt/demo".into(),
            entries: vec![
                entry("", PathKind::Directory),
                entry("a", PathKind::Directory),
                entry("a-b", PathKind::File),
                entry("a/c", PathKind::Symlink),
                entry("z", PathKind::File),
            ],
        }
    }

    #[test]
    fn kept_paths_as_the_walk_records_them() {
        assert!(tree().valid());
        let absent = KeptPath {
            path: "/srv/new".into(),
            entries: Vec::new(),
        };
        assert!(absent.valid());
        assert_eq!(absent.covered().kind, None);
        let c = tree().covered();
        assert_eq!(
            (c.kind, c.entries, c.size),
            (Some(PathKind::Directory), 5, 6)
        );
        let bad: Vec<fn(&mut KeptPath)> = vec![
            |k| k.path = "/etc".into(),
            |k| k.path = "/opt/demo/".into(),
            |k| k.entries[0].rel = "x".into(),
            |k| k.entries[0].kind = PathKind::File,
            |k| k.entries.swap(2, 3),
            |k| k.entries[3].rel = "q/c".into(),
            |k| k.entries[2].rel = "a/../b".into(),
            |k| k.entries[4].rel = ".ssh".into(),
            |k| k.entries[2].sha256 = None,
            |k| k.entries[2].target = Some("x".into()),
            |k| k.entries[1].size = Some(1),
            |k| k.entries[3].target = None,
            |k| {
                k.entries[3].xattrs = vec![Xattr {
                    name: "security.selinux".into(),
                    value: "00".into(),
                }]
            },
            |k| k.entries[1].mode = 0o10_000,
            |k| k.entries[1].mtime_nsec = 1_000_000_000,
            |k| {
                k.entries[1].xattrs = vec![
                    Xattr {
                        name: "user.b".into(),
                        value: "00".into(),
                    },
                    Xattr {
                        name: "user.a".into(),
                        value: "00".into(),
                    },
                ]
            },
            |k| {
                k.entries[1].xattrs = vec![Xattr {
                    name: "user.a".into(),
                    value: "0".into(),
                }]
            },
            |k| {
                k.entries[1].xattrs = vec![Xattr {
                    name: "user.a".into(),
                    value: "00".repeat(MAX_XATTR_BYTES),
                }]
            },
        ];
        for (i, f) in bad.iter().enumerate() {
            let mut k = tree();
            f(&mut k);
            assert!(!k.valid(), "{i}");
        }
        // A file, alone.
        let file = KeptPath {
            path: "/srv/stack/.env".into(),
            entries: vec![entry("", PathKind::File)],
        };
        assert!(file.valid());
        let mut two = file.clone();
        two.entries.push(entry("x", PathKind::File));
        assert!(!two.valid());
    }

    #[test]
    fn a_run_of_paths() {
        let other = KeptPath {
            path: "/srv/x".into(),
            entries: vec![entry("", PathKind::File)],
        };
        assert!(paths_valid(&[tree(), other.clone()]));
        assert!(!paths_valid(&[other.clone(), tree()]), "sorted");
        let inner = KeptPath {
            path: "/opt/demo/a".into(),
            entries: Vec::new(),
        };
        assert!(!paths_valid(&[tree(), inner]), "nested");
        // One content, one size; stored once.
        let mut resized = other.clone();
        resized.entries[0].size = Some(4);
        assert!(!paths_valid(&[tree(), resized]));
        assert_eq!(stored_bytes(&[tree(), other]), Some(3));
    }

    #[test]
    fn names_and_hex() {
        assert!(name_ok("a b") && name_ok("é") && !name_ok("a/b") && !name_ok(".."));
        assert!(!name_ok(&"a".repeat(256)));
        assert_eq!(unhex("00ff10"), Some(vec![0, 255, 16]));
        assert_eq!(unhex("0"), None);
        assert_eq!(unhex("FF"), None);
        assert_eq!(split("/opt/demo"), ("/opt", "demo"));
        assert_eq!(split("/opt"), ("/", "opt"));
        assert_eq!(full("/opt", ""), "/opt");
        assert_eq!(parent_rel("a/b/c"), "a/b");
        assert_eq!(last_name("a/b/c"), "c");
        assert_eq!(sibling_name("demo", "run-1"), "demo.ud-restore-run-1");
    }
}
