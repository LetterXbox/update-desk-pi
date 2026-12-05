//! The helper on the host (Linux): one request in, one answer out
//! ([`serve`]), as the item's account (DESIGN 14.5 *As built (PLAN Task 28
//! Part B2)*).
//!
//! **The read contract** (3.7.0), as the wrapper's `paths` module applies
//! it: `/` and every directory down to a path's parent opened, each from
//! the one before, with `O_DIRECTORY | O_NOFOLLOW`; below the parent each
//! entry looked at with `statx(AT_SYMLINK_NOFOLLOW)`, opened from its
//! directory's descriptor with `O_NOFOLLOW | O_NONBLOCK`, and recorded from
//! that descriptor, whose metadata must be exactly the first look's, and
//! again after the read. A FIFO, socket or device, a regular file with more
//! than one link, an entry on another mount than the parent's, or a name,
//! target or attribute that is not UTF-8 or beyond its bound, is
//! `entry_unsupported`; the shared refused paths are checked on each path
//! and on every entry found (`path_refused`).
//!
//! **Mount boundaries** (review P219-C9): every entry's metadata carries
//! its mount id (`statx`'s `STATX_MNT_ID`; a kernel that does not report
//! it, before Linux 5.8, is `io`), and the walk, a copy's building and a
//! removal compare it, with the device, against the directory they came
//! from: through a bind mount the device is the same, the mount id not.
//! An entry looked at by name that is a mountpoint shows the mounted root's
//! id; a directory opened is checked again through its descriptor, so what
//! is read, built in or removed is always on the parent's mount.
//!
//! **The account's rules** (**designer's calls**, in place of the
//! wrapper's root-only parents):
//! - every directory from `/` to the parent's parent is a real directory
//!   owned by root or the helper's account, writable by no group or other
//!   unless it is root's and sticky (3.7.0's rule for the staged helper's
//!   way); the parent itself is the account's own and writable by no group
//!   or other, so nobody but the account (and root) can make, rename or
//!   remove a name in it while the helper works there
//!   (`path_parent_unusable`, naming it, with the one-line `chmod` that
//!   closes a directory of the account's that only its mode leaves open);
//! - every kept entry is owned by the account, its group the account's or
//!   one of its groups, since a restore as the account cannot give an
//!   entry another owner (`entry_unsupported`);
//! - of the extended attributes, `user.*` and the two POSIX ACLs are kept,
//!   `security.*` is left out (a restored entry gets the policy's default
//!   label), and any other is `entry_unsupported`.
//!
//! **One rename per path** (the wrapper's, review P173): a copy built
//! whole at the sibling's name, `<name>.ud-restore-<run>`, its top the
//! account's and closed (0700 or 0600) until it is used; then one
//! `renameat2`, `RENAME_EXCHANGE` or `RENAME_NOREPLACE`, with the
//! destination and the sibling checked by inode immediately before and
//! after it. Each parent is probed for both renames first
//! (`restore_unsupported` without them). Unlike the wrapper, the helper
//! keeps no record on the host: the desk journals each rename before the
//! one request that makes it, and settles a lost answer with the read-only
//! `status`, since the account could alter a record kept here. A failure
//! once the rename was made (what it left cannot be read, the parent
//! cannot be synced) is `unsettled`, never a refusal (review P219-C1).
//!
//! **The item's lock** (review P219-C2; see [`crate::proto`]): every
//! request holds the item's `flock` while it works, in the account's
//! runtime directory (review P221-C3), and checks before its final answer
//! that the lock's path still names the inode it holds. `flock` belongs to
//! the open file description, so two requests of one process (the tests'
//! threads) contend as two processes do.
//!
//! **Admission** (review P221-C2): a mutating request reads its body only
//! after it holds the lock and has answered `locked`, and only within
//! [`Config::body_wait`] of that answer; the program polls its standard
//! input for it ([`serve_fd`]), so a helper whose desk has gone gives the
//! lock up without changing anything.
//!
//! **What a `status` establishes** (review P221-C1, C6): under the lock it
//! syncs each path's parent before it says anything of the path, so a
//! rename it finds done is durable (or the answer is `unsettled`); and a
//! destination whose contents it cannot compare is reported `unreadable`
//! only once a separate walk has found no mount anywhere beneath it.
//!
//! **Test hooks** (`test-hooks` feature, test builds only; the release
//! artifact has none, which its scan checks through the marker): a
//! [`Config`] may carry [`hooks::Hooks`], called at fixed points of a
//! request (to pause it, or to make a step there fail), and lower bounds.

use std::ffi::CStr;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::time::{Duration, Instant};

use rustix::fs::{
    self as rfs, AtFlags, FlockOperation, Mode, OFlags, RenameFlags, StatxFlags, XattrFlags,
};
use rustix::io::Errno;
use sha2::{Digest, Sha256};
use ud_root_proto::paths::{path_refusal, within};
use ud_root_proto::{PathKind, Refusal};

use crate::proto::{
    BODY_WAIT_MS, Budget, Entry, Frame, How, Ident, KeptPath, LOCK_DIR_NAME, MAX_BACKUP_BYTES,
    MAX_DEPTH, MAX_LOCK_WAIT_MS, MAX_META_BYTES, MAX_PATH_ENTRIES, MAX_REL_BYTES, MAX_TARGET_BYTES,
    MAX_XATTR_BYTES, MAX_XATTRS, Msg, Op, PROTOCOL, RUNTIME_PARENT, VERSION, Xattr, copy_matches,
    entry_cost, full, hex, item_ok, last_name, name_ok, parent_rel, paths_refusal, read_frame,
    run_ok, sibling_name, split, unhex, write_data, write_msg, xattr_kept, xattr_skipped,
};

const S_IFMT: u32 = 0o170_000;
const S_IFREG: u32 = 0o100_000;
const S_IFDIR: u32 = 0o040_000;
const S_IFLNK: u32 = 0o120_000;
const S_ISVTX: u32 = 0o1000;

/// A refusal and the path it is about. `hard`: about a destination's
/// identity or a mount boundary, not about what an entry holds; a
/// `status` refuses on it, where it only reports contents it cannot
/// compare (review P219-C8).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Fail {
    code: Refusal,
    detail: Option<String>,
    hard: bool,
}

fn at(code: Refusal, path: &str) -> Fail {
    Fail {
        code,
        detail: Some(path.to_owned()),
        hard: false,
    }
}

fn hard(code: Refusal, path: &str) -> Fail {
    Fail {
        hard: true,
        ..at(code, path)
    }
}

fn io(path: &str) -> Fail {
    at(Refusal::Io, path)
}

fn bad() -> Fail {
    Fail {
        code: Refusal::BadMessage,
        detail: None,
        hard: false,
    }
}

/// Why a request stopped.
enum Stop {
    /// Refused, with exit status 2; or a request that could not be read,
    /// with 1. Nothing the request was to change has changed.
    Refused(Fail, i32),
    /// A rename that left something else than planned.
    Uncertain(String),
    /// A rename was made, but what it left or its durability could not be
    /// established (review P219-C1): the path and why.
    Unsettled(String, String),
    /// The item's lock was not had in time: nothing done.
    Busy,
    /// Standard output failed: nothing more can be said.
    Out,
}

/// What the helper finds beyond its request: the account's runtime
/// directory, where the item's lock is ([`LOCK_DIR_NAME`]), how long it
/// waits for a request's body, and, in a test build, its hooks.
pub struct Config {
    /// The account's runtime directory (review P221-C3), `/run/user/<uid>`
    /// ([`runtime_dir`]); none when the login's `XDG_RUNTIME_DIR` names
    /// another, so no lock can be had.
    pub runtime: Option<String>,
    /// How long a mutating request's body may take to begin once the
    /// helper has answered `locked` (review P221-C2; [`BODY_WAIT_MS`]).
    pub body_wait: Duration,
    #[cfg(feature = "test-hooks")]
    pub hooks: Option<std::sync::Arc<hooks::Hooks>>,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            runtime: None,
            body_wait: Duration::from_millis(BODY_WAIT_MS),
            #[cfg(feature = "test-hooks")]
            hooks: None,
        }
    }
}

impl Config {
    /// The program's: the runtime directory from its environment.
    pub fn from_env() -> Config {
        let xdg = std::env::var("XDG_RUNTIME_DIR").ok();
        Config {
            runtime: runtime_dir(xdg.as_deref(), nix::unistd::geteuid().as_raw()),
            ..Config::default()
        }
    }

    /// With `dir` as the account's runtime directory (the tests').
    pub fn at_runtime(dir: &str) -> Config {
        Config {
            runtime: Some(dir.to_owned()),
            ..Config::default()
        }
    }
}

/// The account's runtime directory (review P221-C3, **designer's call**):
/// `/run/user/<uid>`, the account's own, which logind keeps while the
/// account lingers. The login's `XDG_RUNTIME_DIR` (`xdg`) is taken only if
/// it names exactly that directory; none (unset or empty) means that
/// directory; any other is refused (`None`): the lock is never somewhere a
/// restore could reach.
pub fn runtime_dir(xdg: Option<&str>, uid: u32) -> Option<String> {
    let want = format!("{RUNTIME_PARENT}/{uid}");
    match xdg.filter(|x| !x.is_empty()) {
        None => Some(want),
        Some(x) if x.trim_end_matches('/') == want => Some(want),
        Some(_) => None,
    }
}

/// Present only in a build with the test hooks, so the release scan can
/// tell such a build apart.
#[cfg(feature = "test-hooks")]
#[used]
static TEST_HOOKS_MARK: [u8; 24] = *b"UD-XFER-TEST-HOOKS-BUILT";

/// Test hooks (`test-hooks` builds only).
#[cfg(feature = "test-hooks")]
pub mod hooks {
    use crate::proto::Budget;

    /// Where a hook is called, with the request's path (the item, at
    /// [`Point::BeforeLock`]).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Point {
        /// Any request: just before it tries to take the item's lock
        /// (review P221-C2); its value is not used.
        BeforeLock,
        /// `stage`: the sibling's name found free, before the copy is
        /// made there (true: nothing more, the hook acts as another
        /// process would).
        StageNameFree,
        /// `stage`: the copy's top directory made, before it is opened
        /// (review P221-C4); its value is not used, the hook acting as
        /// another process would.
        TopMade,
        /// `rename`: everything checked, just before `renameat2`.
        BeforeRename,
        /// `rename`: just after `renameat2` succeeded; true makes reading
        /// what it left fail.
        AfterRename,
        /// `rename`: what it left checked, before the parent's sync; true
        /// makes the sync fail.
        BeforeSync,
        /// `status`: a path's destination and sibling looked at, before its
        /// parent's sync (review P221-C1); true makes the sync fail.
        StatusSync,
    }

    /// What a hook does at a [`Point`]: true makes the step there fail
    /// (where the point says so); it may block, which pauses the request.
    pub type At = dyn Fn(Point, &str) -> bool + Send + Sync;

    /// A test's hooks: called at each [`Point`], and bounds lower than the
    /// real ones.
    pub struct Hooks {
        pub at: Box<At>,
        pub limits: Option<Budget>,
    }

    pub(crate) fn fire(cfg: &super::Config, p: Point, path: &str) -> bool {
        cfg.hooks.as_ref().is_some_and(|h| (h.at)(p, path))
    }
}

/// A hook's answer at `$point` (always false without `test-hooks`).
macro_rules! fault {
    ($cfg:expr, $point:ident, $path:expr) => {{
        #[cfg(feature = "test-hooks")]
        let hit = hooks::fire($cfg, hooks::Point::$point, $path);
        #[cfg(not(feature = "test-hooks"))]
        let hit = {
            let _ = (&$cfg, &$path);
            false
        };
        hit
    }};
}

impl From<Fail> for Stop {
    fn from(f: Fail) -> Stop {
        Stop::Refused(f, 2)
    }
}

/// Who the helper runs as.
struct Me {
    uid: u32,
    gid: u32,
    groups: Vec<u32>,
}

impl Me {
    fn now() -> Me {
        Me {
            uid: nix::unistd::geteuid().as_raw(),
            gid: nix::unistd::getegid().as_raw(),
            groups: nix::unistd::getgroups()
                .map(|g| g.iter().map(|x| x.as_raw()).collect())
                .unwrap_or_default(),
        }
    }

    fn group_ok(&self, g: u32) -> bool {
        g == self.gid || self.groups.contains(&g)
    }
}

// --- metadata, through descriptors (the wrapper's) ---

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Meta {
    kind: Option<PathKind>,
    mode: u32,
    uid: u32,
    gid: u32,
    nlink: u32,
    size: u64,
    mtime: (i64, u32),
    ctime: (i64, u32),
    id: Ident,
    /// The mount it is on (`STATX_MNT_ID`).
    mnt: u64,
}

/// What every look asks of `statx`: the basic fields and the mount id.
const STATX_WANT: StatxFlags = StatxFlags::BASIC_STATS.union(StatxFlags::MNT_ID);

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
            id: Ident {
                dev_major: s.stx_dev_major,
                dev_minor: s.stx_dev_minor,
                ino: s.stx_ino,
            },
            mnt: s.stx_mnt_id,
        })
    }

    fn dev(&self) -> (u32, u32) {
        (self.id.dev_major, self.id.dev_minor)
    }

    /// On the same mount as `other` (review P219-C9): the same device and
    /// the same mount id.
    fn same_mount(&self, other: &Meta) -> bool {
        self.dev() == other.dev() && self.mnt == other.mnt
    }
}

fn meta_at(dir: BorrowedFd<'_>, name: &str) -> Result<Option<Meta>, Errno> {
    match rfs::statx(dir, name, AtFlags::SYMLINK_NOFOLLOW, STATX_WANT) {
        Ok(s) => Meta::of(&s).map(Some),
        Err(Errno::NOENT) => Ok(None),
        Err(e) => Err(e),
    }
}

fn meta_of(fd: BorrowedFd<'_>) -> Result<Meta, Errno> {
    rfs::statx(fd, "", AtFlags::EMPTY_PATH, STATX_WANT).and_then(|s| Meta::of(&s))
}

fn ident_at(dir: BorrowedFd<'_>, name: &str, shown: &str) -> Result<Option<Ident>, Fail> {
    meta_at(dir, name)
        .map(|m| m.map(|m| m.id))
        .map_err(|_| io(shown))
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

/// The names in the directory `fd`, sorted; more than `max` is
/// `backup_limit`, found before more are read.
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

enum Parent {
    Open(OwnedFd, Meta),
    Missing,
}

/// A refused directory as a refusal names it: with the `chmod` that
/// closes it when it is the account's own directory and only its group or
/// other write bit leaves it open. On a directory with an access ACL the
/// group bits are the ACL's mask, so the same `chmod` closes every named
/// entry too.
fn unusable_dir(here: &str, m: &Meta, me: &Me) -> String {
    let who = match (m.mode & 0o020 != 0, m.mode & 0o002 != 0) {
        (true, true) => "go",
        (true, false) => "g",
        (false, true) => "o",
        (false, false) => return here.to_owned(),
    };
    if m.kind == Some(PathKind::Directory) && m.uid == me.uid {
        format!("{here}: chmod {who}-w {here}")
    } else {
        here.to_owned()
    }
}

/// The directory `dir` opened from `/` one component at a time, under the
/// account's rules (see the module): an ancestor root's or the account's,
/// writable by no group or other unless root's and sticky; `dir` itself
/// the account's own, writable by no group or other. A link on the way,
/// or anything else, is `path_parent_unusable`, naming the directory
/// ([`unusable_dir`]); a component that does not exist is
/// [`Parent::Missing`].
fn open_parent(dir: &str, me: &Me) -> Result<Parent, Fail> {
    let ancestor_ok = |m: &Meta| {
        m.kind == Some(PathKind::Directory)
            && (m.uid == 0 || m.uid == me.uid)
            && (m.mode & 0o022 == 0 || (m.uid == 0 && m.mode & S_ISVTX != 0))
    };
    let parent_ok =
        |m: &Meta| m.kind == Some(PathKind::Directory) && m.uid == me.uid && m.mode & 0o022 == 0;
    let parts: Vec<&str> = dir.split('/').filter(|c| !c.is_empty()).collect();
    let check = |fd: &OwnedFd, here: &str, last: bool| -> Result<Meta, Fail> {
        let m = meta_of(fd.as_fd()).map_err(|_| io(here))?;
        let ok = if last { parent_ok(&m) } else { ancestor_ok(&m) };
        if !ok {
            return Err(at(Refusal::PathParentUnusable, &unusable_dir(here, &m, me)));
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
    let mut m = check(&fd, "/", parts.is_empty())?;
    let mut here = String::new();
    for (i, c) in parts.iter().enumerate() {
        here.push('/');
        here.push_str(c);
        match open_dir_at(fd.as_fd(), c) {
            Ok(next) => {
                m = check(&next, &here, i + 1 == parts.len())?;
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

/// The item's lock, held, open, while it lives (review P219-C2, P221-C3):
/// its file, and where it is.
struct ItemLock {
    fd: OwnedFd,
    /// Its directory, `<runtime>/`[`LOCK_DIR_NAME`].
    dir: String,
    name: String,
    shown: String,
}

impl ItemLock {
    /// Whether the lock's path, resolved again from `/` under the same
    /// rules, still names the inode held, with its one link (review
    /// P221-C3).
    fn intact(&self, me: &Me) -> bool {
        let held = meta_of(self.fd.as_fd()).ok();
        let now = match open_parent(&self.dir, me) {
            Ok(Parent::Open(fd, _)) => meta_at(fd.as_fd(), &self.name).ok().flatten(),
            _ => None,
        };
        matches!((held, now), (Some(h), Some(n)) if h.id == n.id && h.nlink == 1)
    }

    /// Before a request's final answer: the lock still intact, or
    /// [`Stop::Unsettled`] about `path` (nothing the request said may be
    /// concluded from, since another helper of the item may have run).
    fn check(&self, me: &Me, path: &str) -> Result<(), Stop> {
        if self.intact(me) {
            Ok(())
        } else {
            Err(Stop::Unsettled(
                path.to_owned(),
                format!(
                    "the item's lock {} came to name another file while it was held",
                    self.shown
                ),
            ))
        }
    }
}

/// Takes the item's lock (review P219-C2, P221-C3): `<runtime>/`
/// [`LOCK_DIR_NAME`]`/<item>.lock`, an exclusive `flock` tried every 10 ms
/// for at most `wait_ms`; not had by then is [`Stop::Busy`]. The runtime
/// directory must be the account's own, mode 0700, every directory above it
/// under the ancestor rule; [`LOCK_DIR_NAME`] is made (0700) when missing
/// and must be the account's own and writable by no group or other; the
/// lock file a regular file of the account's with one link. No runtime
/// directory, a missing one, or anything breaking the rules is
/// `path_parent_unusable`, naming it and why.
fn lock_item(runtime: Option<&str>, me: &Me, item: &str, wait_ms: u64) -> Result<ItemLock, Stop> {
    let unusable = |what: &str| Stop::from(at(Refusal::PathParentUnusable, what));
    let Some(rt) = runtime else {
        return Err(unusable(&format!(
            "XDG_RUNTIME_DIR (not the account's {RUNTIME_PARENT}/<uid>)"
        )));
    };
    let (rt_fd, rt_m) = match open_parent(rt, me)? {
        Parent::Open(fd, m) => (fd, m),
        Parent::Missing => {
            return Err(unusable(&format!(
                "{rt} (the account's runtime directory is missing: is lingering enabled \
                 for the account?)"
            )));
        }
    };
    if rt_m.mode & 0o7777 != 0o700 {
        return Err(unusable(&format!("{rt} (not mode 0700)")));
    }
    let dir = format!("{rt}/{LOCK_DIR_NAME}");
    let fd = match open_dir_at(rt_fd.as_fd(), LOCK_DIR_NAME) {
        Ok(fd) => fd,
        Err(Errno::NOENT) => {
            match rfs::mkdirat(&rt_fd, LOCK_DIR_NAME, Mode::from_bits_truncate(0o700)) {
                Ok(()) | Err(Errno::EXIST) => {}
                Err(_) => return Err(io(&dir).into()),
            }
            match open_dir_at(rt_fd.as_fd(), LOCK_DIR_NAME) {
                Ok(fd) => fd,
                Err(Errno::LOOP | Errno::NOTDIR) => return Err(unusable(&dir)),
                Err(_) => return Err(io(&dir).into()),
            }
        }
        Err(Errno::LOOP | Errno::NOTDIR) => return Err(unusable(&dir)),
        Err(_) => return Err(io(&dir).into()),
    };
    let m = meta_of(fd.as_fd()).map_err(|_| io(&dir))?;
    if m.kind != Some(PathKind::Directory)
        || m.uid != me.uid
        || m.mode & 0o022 != 0
        || !m.same_mount(&rt_m)
    {
        return Err(unusable(&dir));
    }
    let name = format!("{item}.lock");
    let shown = format!("{dir}/{name}");
    let f = rfs::openat(
        &fd,
        name.as_str(),
        OFlags::RDWR
            | OFlags::CREATE
            | OFlags::NOFOLLOW
            | OFlags::NONBLOCK
            | OFlags::NOCTTY
            | OFlags::CLOEXEC,
        Mode::from_bits_truncate(0o600),
    )
    .map_err(|_| at(Refusal::PathParentUnusable, &shown))?;
    let m = meta_of(f.as_fd()).map_err(|_| io(&shown))?;
    if m.kind != Some(PathKind::File) || m.uid != me.uid || m.nlink != 1 {
        return Err(unusable(&shown));
    }
    let deadline = Instant::now() + Duration::from_millis(wait_ms.min(MAX_LOCK_WAIT_MS));
    loop {
        match rfs::flock(&f, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => {
                return Ok(ItemLock {
                    fd: f,
                    dir,
                    name,
                    shown,
                });
            }
            Err(Errno::AGAIN) => {}
            Err(Errno::INTR) => continue,
            Err(_) => return Err(io(&shown).into()),
        }
        if Instant::now() >= deadline {
            return Err(Stop::Busy);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The extended attributes of `fd` a backup keeps, sorted; `strict`
/// refuses any other but `security.*` (`entry_unsupported`), else keeps
/// it, so a comparison with what was kept sees it.
fn read_xattrs(
    fd: BorrowedFd<'_>,
    path: &str,
    buf: &mut [u8],
    strict: bool,
) -> Result<Vec<Xattr>, Fail> {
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
    let mut out = Vec::new();
    let mut total = 0usize;
    for name in names {
        if xattr_skipped(&name) {
            continue;
        }
        if !name_ok(&name) || (strict && !xattr_kept(&name)) {
            return Err(unsupported());
        }
        let k = match rfs::fgetxattr(fd, name.as_str(), &mut *buf) {
            Ok(k) => k,
            Err(Errno::RANGE) => return Err(unsupported()),
            Err(_) => return Err(io(path)),
        };
        total += name.len() + k;
        if total > MAX_XATTR_BYTES || out.len() >= MAX_XATTRS {
            return Err(unsupported());
        }
        out.push(Xattr {
            value: hex(&buf[..k]),
            name,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// Where [`hash_copy`] passes each chunk it read.
type Pass<'a> = dyn FnMut(&[u8]) -> Result<(), Fail> + 'a;

/// Reads `f` to its end, its bytes to `to` (if any): their SHA-256 and
/// number, at most `limit` plus one byte read (one more is `io`, refused
/// before that chunk is passed on).
fn hash_copy(
    f: &mut impl Read,
    mut to: Option<&mut Pass<'_>>,
    path: &str,
    limit: u64,
) -> Result<(String, u64), Fail> {
    let mut h = Sha256::new();
    let mut buf = vec![0u8; crate::proto::MAX_DATA_FRAME];
    let mut n = 0u64;
    let mut f = f.take(limit.saturating_add(1));
    loop {
        let k = f.read(&mut buf).map_err(|_| io(path))?;
        if k == 0 {
            break;
        }
        if n + k as u64 > limit {
            return Err(io(path));
        }
        h.update(&buf[..k]);
        if let Some(t) = to.as_deref_mut() {
            t(&buf[..k])?;
        }
        n += k as u64;
    }
    Ok((hex(&h.finalize()), n))
}

// --- the walk ---

/// What a walk does with each regular file: streams it (a backup) or only
/// hashes it (a status); the SHA-256 of its bytes.
type Sink<'a> = dyn FnMut(&mut File, &Meta, &str) -> Result<String, Fail> + 'a;

fn queued_cost(rel_len: usize) -> usize {
    rel_len + 32
}

/// What a request's walks may still take, shared by its paths.
struct Room {
    entries: usize,
    meta: usize,
}

struct Walk<'p, 's, 'r> {
    path: &'p str,
    /// The path's parent: every entry must be on its mount.
    mount: Meta,
    entries: Vec<Entry>,
    room: &'r mut Room,
    buf: Vec<u8>,
    sink: &'s mut Sink<'s>,
    /// A backup: the account's rules on owners and attributes.
    owner: Option<&'r Me>,
}

impl Walk<'_, '_, '_> {
    fn charge(&mut self, cost: usize, path: &str) -> Result<(), Fail> {
        if cost > self.room.meta {
            return Err(at(Refusal::BackupLimit, path));
        }
        self.room.meta -= cost;
        Ok(())
    }

    fn take(&mut self, e: Entry, path: &str) -> Result<(), Fail> {
        self.charge(entry_cost(&e), path)?;
        self.entries.push(e);
        Ok(())
    }

    /// One entry, whose place its caller has already taken.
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
        if !m.same_mount(&self.mount) {
            return Err(hard(Refusal::EntryUnsupported, &path));
        }
        if let Some(me) = self.owner
            && (m.uid != me.uid || !me.group_ok(m.gid))
        {
            return Err(unsupported());
        }
        let strict = self.owner.is_some();
        let opened_as = |fd: BorrowedFd<'_>, before: &Meta| -> Result<Meta, Fail> {
            let now = meta_of(fd).map_err(|_| io(&path))?;
            if now != *before {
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
                let fd = open_dir_at(dir, name).map_err(|_| io(&path))?;
                let opened = opened_as(fd.as_fd(), &m)?;
                let mut e = entry(&opened, PathKind::Directory);
                e.xattrs = read_xattrs(fd.as_fd(), &path, &mut self.buf, strict)?;
                let names = list_dir(fd.as_fd(), &path, self.room.entries)?;
                opened_as(fd.as_fd(), &opened)?;
                self.room.entries -= names.len();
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
                let fd = open_file_at(dir, name).map_err(|_| io(&path))?;
                let opened = opened_as(fd.as_fd(), &m)?;
                let mut e = entry(&opened, PathKind::File);
                e.xattrs = read_xattrs(fd.as_fd(), &path, &mut self.buf, strict)?;
                let mut f = File::from(fd);
                let sha = (self.sink)(&mut f, &opened, &path)?;
                opened_as(f.as_fd(), &opened)?;
                if read_xattrs(f.as_fd(), &path, &mut self.buf, strict)? != e.xattrs {
                    return Err(io(&path));
                }
                e.size = Some(opened.size);
                e.sha256 = Some(sha);
                self.take(e, &path)?;
            }
            Some(PathKind::Symlink) => {
                let target = rfs::readlinkat(dir, name, Vec::new()).map_err(|_| io(&path))?;
                if meta_at(dir, name).ok().flatten() != Some(m) {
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

/// What `name` in the open directory `dir` holds now, shown as `path`:
/// its entries, the top first, sorted (none: absent), each file given to
/// `sink`, within `room`. `owner`: a backup's rules. Failing to look at
/// the top, and any mount boundary, is `hard` (review P219-C8).
fn walk_at(
    dir: BorrowedFd<'_>,
    dir_meta: &Meta,
    name: &str,
    path: &str,
    room: &mut Room,
    sink: &mut Sink<'_>,
    owner: Option<&Me>,
) -> Result<Vec<Entry>, Fail> {
    if meta_at(dir, name)
        .map_err(|_| hard(Refusal::Io, path))?
        .is_none()
    {
        return Ok(Vec::new());
    }
    if room.entries == 0 {
        return Err(at(Refusal::BackupLimit, path));
    }
    room.entries -= 1;
    let mut w = Walk {
        path,
        mount: *dir_meta,
        entries: Vec::new(),
        room,
        buf: vec![0u8; MAX_XATTR_BYTES],
        sink,
        owner,
    };
    w.entry(dir, name, "", 0)?;
    let mut entries = w.entries;
    entries.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok(entries)
}

/// Each file only hashed.
fn hash_only(f: &mut File, m: &Meta, path: &str) -> Result<String, Fail> {
    hash_copy(f, None, path, m.size).map(|(s, _)| s)
}

// --- mount safety (review P221-C6) ---

/// The most bytes of the kernel's mount table read.
const MAX_MOUNTINFO: u64 = 16 << 20;

/// Whether nothing at or beneath `name` in `dir` (whose mount is `mount`)
/// is on another mount, whatever it holds (review P221-C6): every entry
/// looked at with `statx`, readable or not, each directory listed, the
/// walk stopping only to report a mount (`entry_unsupported`, naming it).
/// A directory it cannot open, list or look into (one the account cannot
/// read, say), or beyond the bounds, is checked against the kernel's mount
/// table instead (`/proc/self/mountinfo`, whose mount points are relative
/// to the program's root, as these paths are): a mount at or beneath it is
/// reported the same way, and without that table it is `io`. Every failure
/// is hard: contents that cannot be compared authorise a replacement only
/// once this has passed.
fn mount_safe(dir: BorrowedFd<'_>, mount: &Meta, name: &str, path: &str) -> Result<(), Fail> {
    let mut unseen: Vec<Vec<u8>> = Vec::new();
    let mut room = MAX_PATH_ENTRIES;
    match meta_at(dir, name) {
        Ok(None) => return Ok(()),
        Ok(Some(m)) if !m.same_mount(mount) => return Err(hard(Refusal::EntryUnsupported, path)),
        Ok(Some(m)) if m.kind == Some(PathKind::Directory) => match open_dir_at(dir, name) {
            Ok(fd) => {
                let opened = meta_of(fd.as_fd()).map_err(|_| hard(Refusal::Io, path))?;
                if opened.id != m.id || !opened.same_mount(mount) {
                    return Err(hard(Refusal::EntryUnsupported, path));
                }
                scan_dir(
                    fd.as_fd(),
                    mount,
                    path.as_bytes(),
                    0,
                    &mut room,
                    &mut unseen,
                )?;
            }
            Err(_) => unseen.push(path.as_bytes().to_vec()),
        },
        Ok(Some(_)) => return Ok(()),
        Err(_) => return Err(hard(Refusal::Io, path)),
    }
    if unseen.is_empty() {
        return Ok(());
    }
    let shown = |p: &[u8]| String::from_utf8_lossy(p).into_owned();
    let mounts = mount_points().map_err(|()| hard(Refusal::Io, &shown(&unseen[0])))?;
    for u in &unseen {
        if let Some(mp) = mounts.iter().find(|mp| within_bytes(mp, u)) {
            return Err(hard(Refusal::EntryUnsupported, &shown(mp)));
        }
    }
    Ok(())
}

/// One directory of [`mount_safe`]'s walk, `fd` at `path`: each name
/// looked at; a mount reported; each directory opened and walked in turn.
/// What it cannot see joins `unseen`.
fn scan_dir(
    fd: BorrowedFd<'_>,
    mount: &Meta,
    path: &[u8],
    depth: usize,
    room: &mut usize,
    unseen: &mut Vec<Vec<u8>>,
) -> Result<(), Fail> {
    let below = |name: &[u8]| {
        let mut p = path.to_vec();
        p.push(b'/');
        p.extend_from_slice(name);
        p
    };
    let shown = |p: &[u8]| String::from_utf8_lossy(p).into_owned();
    let Ok(entries) = rfs::Dir::read_from(fd) else {
        unseen.push(path.to_vec());
        return Ok(());
    };
    for e in entries {
        let Ok(e) = e else {
            unseen.push(path.to_vec());
            return Ok(());
        };
        let name: &CStr = e.file_name();
        let raw = name.to_bytes();
        if raw == b"." || raw == b".." {
            continue;
        }
        if *room == 0 {
            unseen.push(path.to_vec());
            return Ok(());
        }
        *room -= 1;
        let m = match rfs::statx(fd, name, AtFlags::SYMLINK_NOFOLLOW, STATX_WANT) {
            Ok(s) => Meta::of(&s).map_err(|_| hard(Refusal::Io, &shown(&below(raw))))?,
            Err(Errno::NOENT) => continue,
            Err(_) => {
                unseen.push(path.to_vec());
                return Ok(());
            }
        };
        let here = below(raw);
        if !m.same_mount(mount) {
            return Err(hard(Refusal::EntryUnsupported, &shown(&here)));
        }
        if m.kind != Some(PathKind::Directory) {
            continue;
        }
        if depth >= MAX_DEPTH {
            unseen.push(here);
            continue;
        }
        let child = rfs::openat(
            fd,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        );
        match child {
            Ok(c) => {
                let opened = meta_of(c.as_fd()).map_err(|_| hard(Refusal::Io, &shown(&here)))?;
                if opened.id != m.id || !opened.same_mount(mount) {
                    return Err(hard(Refusal::EntryUnsupported, &shown(&here)));
                }
                scan_dir(c.as_fd(), mount, &here, depth + 1, room, unseen)?;
            }
            Err(_) => unseen.push(here),
        }
    }
    Ok(())
}

/// Whether the path `p` is `root` or lies beneath it, as bytes.
fn within_bytes(p: &[u8], root: &[u8]) -> bool {
    p == root || (p.starts_with(root) && p.get(root.len()) == Some(&b'/'))
}

/// Every mount point of the program's mount table, relative to its root
/// (`/proc/self/mountinfo`'s fifth field, its `\ooo` escapes undone).
fn mount_points() -> Result<Vec<Vec<u8>>, ()> {
    let mut raw = Vec::new();
    File::open("/proc/self/mountinfo")
        .and_then(|f| f.take(MAX_MOUNTINFO + 1).read_to_end(&mut raw))
        .map_err(|_| ())?;
    if raw.len() as u64 > MAX_MOUNTINFO {
        return Err(());
    }
    let mut out = Vec::new();
    for line in raw.split(|b| *b == b'\n').filter(|l| !l.is_empty()) {
        let field = line.split(|b| *b == b' ').nth(4).ok_or(())?;
        out.push(unescape_octal(field));
    }
    Ok(out)
}

/// A mount table field with its `\ooo` escapes undone.
fn unescape_octal(f: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(f.len());
    let mut i = 0;
    while i < f.len() {
        let oct = f
            .get(i + 1..i + 4)
            .filter(|d| d[0] <= b'3' && d.iter().all(|b| (b'0'..=b'7').contains(b)));
        match (f[i], oct) {
            (b'\\', Some(d)) => {
                out.push((d[0] - b'0') * 64 + (d[1] - b'0') * 8 + (d[2] - b'0'));
                i += 4;
            }
            (b, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    out
}

// --- the probe (the wrapper's, in the account's directory) ---

/// Whether the file system of `fd` (`dir`) has the two renames a restore
/// uses: two files of the account's, `.ud-probe-<run>-a` and `-b`, made in
/// it, exchanged with `RENAME_EXCHANGE`, the first renamed to `-c` with
/// `RENAME_NOREPLACE`, all removed and the directory synced. `EINVAL` from
/// either rename is `restore_unsupported`; a name holding something not the
/// probe's own is never moved or removed (`staging_entry`, naming it), and
/// outranks everything; any other failure is `io`. Only its own two files,
/// held open and checked by inode before and after each rename, are
/// touched (reviews P174-C3, P175-C1, C2).
fn probe(fd: BorrowedFd<'_>, dir: &str, run: &str) -> Result<(), Fail> {
    let names: Vec<String> = ["a", "b", "c"]
        .iter()
        .map(|s| format!("{}{run}-{s}", ud_root_proto::paths::PROBE_PREFIX))
        .collect();
    let named = |n: &str| full(dir, n);
    let foreign = |n: &str| at(Refusal::StagingEntry, &named(n));
    for n in &names {
        if ident_at(fd, n, dir)?.is_some() {
            return Err(foreign(n));
        }
    }
    enum Halt {
        Unsupported,
        Foreign(usize),
        Io,
    }
    let mut held: Vec<(OwnedFd, Ident)> = Vec::new();
    let mut made = || -> Result<(), Halt> {
        for (i, n) in names[..2].iter().enumerate() {
            let f = match rfs::openat(
                fd,
                n.as_str(),
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::from_bits_truncate(0o600),
            ) {
                Ok(f) => f,
                Err(Errno::EXIST) => return Err(Halt::Foreign(i)),
                Err(_) => return Err(Halt::Io),
            };
            let id = meta_of(f.as_fd()).map_err(|_| Halt::Io)?.id;
            held.push((f, id));
        }
        Ok(())
    };
    let created = made();
    let ours: Vec<Ident> = held.iter().map(|h| h.1).collect();
    let at_is = |i: usize, want: Ident| -> Result<(), Halt> {
        match ident_at(fd, &names[i], dir) {
            Ok(Some(x)) if x == want => Ok(()),
            Ok(_) => Err(Halt::Foreign(i)),
            Err(_) => Err(Halt::Io),
        }
    };
    let result = created.and_then(|()| {
        let (ia, ib) = (ours[0], ours[1]);
        at_is(0, ia)?;
        at_is(1, ib)?;
        match rfs::renameat_with(fd, &names[0], fd, &names[1], RenameFlags::EXCHANGE) {
            Ok(()) => {}
            Err(Errno::INVAL) => return Err(Halt::Unsupported),
            Err(_) => return Err(Halt::Io),
        }
        at_is(1, ia)?;
        at_is(0, ib)?;
        match rfs::renameat_with(fd, &names[0], fd, &names[2], RenameFlags::NOREPLACE) {
            Ok(()) => {}
            Err(Errno::INVAL) => return Err(Halt::Unsupported),
            Err(Errno::EXIST) => return Err(Halt::Foreign(2)),
            Err(_) => return Err(Halt::Io),
        }
        at_is(2, ib)
    });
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
    let synced = rfs::fsync(fd).is_ok();
    match (result, stranger) {
        (Err(Halt::Foreign(i)), _) | (_, Some(i)) => Err(foreign(&names[i])),
        (Err(Halt::Unsupported), None) => Err(at(Refusal::RestoreUnsupported, dir)),
        (Ok(()), None) if cleaned && synced => Ok(()),
        (Ok(()) | Err(Halt::Io), None) => Err(io(dir)),
    }
}

// --- building a copy, attributes, removal (the wrapper's) ---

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

/// An entry's group (its owner is the account's), then exactly its kept
/// extended attributes (one inherited from a default ACL above it
/// removed; `security.*` left as the policy set it), its mode (which, set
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
        if xattr_kept(name) && !e.xattrs.iter().any(|x| x.name == name) {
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

/// What one removal may still take: entries and bytes of names, shared by
/// the whole removal and charged when a name is queued.
struct Removal {
    room: usize,
    meta_room: usize,
}

impl Removal {
    fn new() -> Removal {
        Removal {
            room: MAX_PATH_ENTRIES,
            meta_room: MAX_META_BYTES,
        }
    }
}

/// Gives the directory `name` in `dir`, which the account cannot open
/// for reading, mode 0700: opened `O_PATH` (which needs no permission on
/// it) without following, checked to be `m` on the parent's mount, then
/// changed through that descriptor's `/proc/self/fd` link, which names
/// exactly what was opened. Without `/proc` it stays as it is (`io`).
fn open_closed_dir(
    dir: BorrowedFd<'_>,
    name: &str,
    m: &Meta,
    parent: &Meta,
    path: &str,
) -> Result<(), Fail> {
    use std::os::fd::AsRawFd;
    let p = rfs::openat(
        dir,
        name,
        OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|_| io(path))?;
    let got = meta_of(p.as_fd()).map_err(|_| io(path))?;
    if got.id != m.id || !got.same_mount(parent) {
        return Err(at(Refusal::EntryUnsupported, path));
    }
    rfs::chmod(
        format!("/proc/self/fd/{}", p.as_raw_fd()).as_str(),
        Mode::from_bits_truncate(0o700),
    )
    .map_err(|_| io(path))
}

/// Removes `name` in `dir` and everything beneath it, through descriptors,
/// following no link and staying on `dir`'s mount (review P219-C9: an
/// entry on another mount, a bind mount of the same file system included,
/// is `entry_unsupported` and nothing beneath it is touched); with
/// `expect`, only if `name` is still that inode (`replaced_entry`
/// otherwise, nothing removed). More than the bound allows is
/// `removal_limit`, partly done.
fn remove_tree(
    dir: BorrowedFd<'_>,
    name: &str,
    path: &str,
    depth: usize,
    expect: Option<Ident>,
    bound: &mut Removal,
) -> Result<(), Fail> {
    let failed = |_| io(path);
    let parent = meta_of(dir).map_err(failed)?;
    let Some(m) = meta_at(dir, name).map_err(failed)? else {
        return Ok(());
    };
    if expect.is_some_and(|id| id != m.id) {
        return Err(at(Refusal::ReplacedEntry, path));
    }
    if !m.same_mount(&parent) {
        return Err(at(Refusal::EntryUnsupported, path));
    }
    if m.kind == Some(PathKind::Directory) {
        let limited = || at(Refusal::RemovalLimit, path);
        if depth > MAX_DEPTH {
            return Err(limited());
        }
        let fd = match open_dir_at(dir, name) {
            Ok(fd) => fd,
            // One the account cannot even open (mode 0000, say; review
            // P219-C8's unreadable directory) is made readable first.
            Err(Errno::ACCESS) => {
                open_closed_dir(dir, name, &m, &parent, path)?;
                open_dir_at(dir, name).map_err(failed)?
            }
            Err(_) => return Err(io(path)),
        };
        let opened = meta_of(fd.as_fd()).map_err(failed)?;
        if opened.id != m.id || !opened.same_mount(&parent) {
            return Err(at(Refusal::EntryUnsupported, path));
        }
        // A directory the account cannot list or write (mode 0500, say) is
        // made its own first: it is the account's, being removed.
        if opened.mode & 0o700 != 0o700 {
            rfs::fchmod(&fd, Mode::from_bits_truncate(0o700)).map_err(failed)?;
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

// --- the request ---

struct Out<'w> {
    w: &'w mut dyn Write,
}

impl Out<'_> {
    fn msg(&mut self, m: &Msg) -> Result<(), Stop> {
        write_msg(self.w, m).map_err(|_| Stop::Out)
    }

    fn flush(&mut self) -> Result<(), Stop> {
        self.w.flush().map_err(|_| Stop::Out)
    }
}

/// The next message of the request; anything else is a request that
/// cannot be read.
fn next_msg(r: &mut dyn Read) -> Result<Msg, Stop> {
    match read_frame(r) {
        Ok(Some(Frame::Msg(m))) => Ok(m),
        _ => Err(Stop::Refused(bad(), 1)),
    }
}

fn expect_end(r: &mut dyn Read) -> Result<(), Stop> {
    match next_msg(r)? {
        Msg::End => Ok(()),
        _ => Err(Stop::Refused(bad(), 1)),
    }
}

/// Whether more of the request can be read within the given time (the
/// program polls its standard input; an in-memory request always can).
type Ready<'a> = dyn Fn(Duration) -> bool + 'a;

/// The program (`main`): one request on standard input `input`, polled for
/// its body (review P221-C2), with [`Config::from_env`]; see [`serve_fd`].
pub fn serve(input: &mut (impl Read + AsFd), output: &mut dyn Write) -> i32 {
    serve_fd(&Config::from_env(), input, output)
}

/// [`serve_with`], `input` a descriptor (the program's standard input, a
/// test's pipe) that is polled, once the helper has answered `locked`, for
/// the request's body: one that has not begun within
/// [`Config::body_wait`] is given up, nothing changed (review P221-C2).
pub fn serve_fd(cfg: &Config, input: &mut (impl Read + AsFd), output: &mut dyn Write) -> i32 {
    // A second descriptor of the same open file, polled while `input` is
    // read; none (a failed `dup`) means the body is refused (`expired`).
    let polled = input.as_fd().try_clone_to_owned().ok();
    let ready = |d: Duration| polled.as_ref().is_some_and(|fd| readable(fd.as_fd(), d));
    serve_inner(cfg, input, &ready, output)
}

/// Whether `fd` has something to read (or its end) within `d`.
fn readable(fd: BorrowedFd<'_>, d: Duration) -> bool {
    use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
    let until = Instant::now() + d;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        let ms = u16::try_from(left.as_micros().div_ceil(1000)).unwrap_or(u16::MAX);
        let mut fds = [PollFd::new(fd, PollFlags::POLLIN)];
        match poll(&mut fds, PollTimeout::from(ms)) {
            Ok(0) if Instant::now() < until => {}
            Ok(0) => return false,
            Ok(_) => return true,
            Err(nix::errno::Errno::EINTR) => {}
            Err(_) => return false,
        }
    }
}

/// Serves one request read from `input`, answering on `output`; the exit
/// status: 0 after [`Msg::Done`], 2 after a refusal, [`Msg::Busy`], the
/// uncertain or the unsettled state, 1 for a request that could not be
/// read or an answer that could not be written. A mutating request's body
/// is checked, once read, to have begun within [`Config::body_wait`] of
/// `locked`, but not waited for: see [`serve_fd`].
pub fn serve_with(cfg: &Config, input: &mut dyn Read, output: &mut dyn Write) -> i32 {
    serve_inner(cfg, input, &|_| true, output)
}

fn serve_inner(
    cfg: &Config,
    input: &mut dyn Read,
    ready: &Ready<'_>,
    output: &mut dyn Write,
) -> i32 {
    // Reached from the program's code, so a build with the hooks links the
    // marker its release scan looks for (review P221's note).
    #[cfg(feature = "test-hooks")]
    std::hint::black_box(&TEST_HOOKS_MARK);
    let mut out = Out { w: output };
    let ready_msg = Msg::Ready {
        protocol: PROTOCOL.into(),
        version: VERSION.into(),
    };
    if out.msg(&ready_msg).is_err() {
        return 1;
    }
    let me = Me::now();
    let status = match request(input, ready, &mut out, &me, cfg) {
        Ok(()) => out.msg(&Msg::Done).map(|()| 0),
        Err(Stop::Refused(f, code)) => out
            .msg(&Msg::Refused {
                code: f.code,
                detail: f.detail,
            })
            .map(|()| code),
        Err(Stop::Uncertain(path)) => out.msg(&Msg::Uncertain { path }).map(|()| 2),
        Err(Stop::Unsettled(path, detail)) => out.msg(&Msg::Unsettled { path, detail }).map(|()| 2),
        Err(Stop::Busy) => out.msg(&Msg::Busy).map(|()| 2),
        Err(Stop::Out) => Err(Stop::Out),
    };
    match status {
        Ok(code) if out.w.flush().is_ok() => code,
        _ => 1,
    }
}

/// One request's context.
struct Req<'a> {
    me: &'a Me,
    run: &'a str,
    item: &'a str,
    wait_ms: u64,
    cfg: &'a Config,
}

impl Req<'_> {
    /// The item's lock (review P219-C2, P221-C3), held by the caller until
    /// its operation has finished.
    fn lock(&self) -> Result<ItemLock, Stop> {
        let _ = fault!(self.cfg, BeforeLock, self.item);
        lock_item(
            self.cfg.runtime.as_deref(),
            self.me,
            self.item,
            self.wait_ms,
        )
    }

    /// The request's budget (review P219-C4): the real bounds, or a test
    /// build's lower ones.
    fn budget(&self) -> Budget {
        #[cfg(feature = "test-hooks")]
        if let Some(b) = self.cfg.hooks.as_ref().and_then(|h| h.limits) {
            return b;
        }
        Budget::new()
    }

    /// The paths a request names: in their grammar, not refused, none
    /// colliding (the wrapper's rules), and none at, beneath or above the
    /// runtime directory that holds the item's lock (review P221-C3:
    /// `path_refused`, naming it). In use `/run` is refused already; this
    /// holds wherever the runtime directory is.
    fn paths_ok(&self, paths: &[String]) -> Result<(), Stop> {
        if let Some((code, detail)) = paths_refusal(paths, self.run) {
            return Err(Fail {
                code,
                detail,
                hard: false,
            }
            .into());
        }
        if let Some(rt) = self.cfg.runtime.as_deref()
            && let Some(p) = paths.iter().find(|p| within(p, rt) || within(rt, p))
        {
            return Err(at(Refusal::PathRefused, p).into());
        }
        Ok(())
    }
}

/// Admission (review P221-C2): `locked` answered (and flushed, so the desk
/// sees it), then the first message of the request's body, which must
/// begin within [`Config::body_wait`]: one later, or none (its connection
/// lost, the stream ended), changes nothing (`expired`, or a request that
/// cannot be read).
fn admit(r: &mut dyn Read, ready: &Ready<'_>, out: &mut Out<'_>, q: &Req<'_>) -> Result<Msg, Stop> {
    out.msg(&Msg::Locked)?;
    out.flush()?;
    let admitted = Instant::now();
    let wait = q.cfg.body_wait;
    let late = || {
        Stop::Refused(
            Fail {
                code: Refusal::Expired,
                detail: Some("the request's body did not begin in time".into()),
                hard: false,
            },
            2,
        )
    };
    if !ready(wait.saturating_sub(admitted.elapsed())) {
        return Err(late());
    }
    let first = next_msg(r)?;
    if admitted.elapsed() > wait {
        return Err(late());
    }
    Ok(first)
}

fn request(
    r: &mut dyn Read,
    ready: &Ready<'_>,
    out: &mut Out<'_>,
    me: &Me,
    cfg: &Config,
) -> Result<(), Stop> {
    let (op, run, item, wait_ms) = match next_msg(r)? {
        Msg::Hello {
            protocol,
            op,
            run,
            item,
            wait_ms,
        } if protocol == PROTOCOL
            && run_ok(&run)
            && item_ok(&item)
            && wait_ms <= MAX_LOCK_WAIT_MS =>
        {
            (op, run, item, wait_ms)
        }
        _ => return Err(Stop::Refused(bad(), 1)),
    };
    let q = Req {
        me,
        run: &run,
        item: &item,
        wait_ms,
        cfg,
    };
    match op {
        Op::Backup | Op::Status => {
            let (paths, entries) = match next_msg(r)? {
                Msg::Paths { paths, entries } => (paths, entries),
                _ => return Err(Stop::Refused(bad(), 1)),
            };
            expect_end(r)?;
            q.paths_ok(&paths)?;
            // A status is final only once no mutating helper of the item
            // runs. A backup takes the lock too (review P221-C3), so an
            // account without its runtime directory refuses before the
            // item starts, not at its restore.
            let lock = q.lock()?;
            if op == Op::Backup {
                backup(out, &q, &paths)?;
            } else {
                status(out, &q, &paths, entries)?;
            }
            lock.check(me, &lock.shown)
        }
        Op::Stage | Op::Rename | Op::Discard => {
            // Nothing of the body is read before the lock is had and
            // `locked` answered (review P221-C2).
            let lock = q.lock()?;
            let first = admit(r, ready, out, &q)?;
            match op {
                Op::Stage => stage(first, r, out, &q, &lock),
                Op::Rename => rename(first, r, out, &q, &lock),
                _ => discard(first, r, out, &q, &lock),
            }
        }
    }
}

/// `backup`, under the item's lock: each path's parent probed, then the
/// path read whole, each file's bytes streamed and followed by its
/// SHA-256, then the path's entries.
fn backup(out: &mut Out<'_>, q: &Req<'_>, paths: &[String]) -> Result<(), Stop> {
    let (me, run) = (q.me, q.run);
    let mut room = Room {
        entries: MAX_PATH_ENTRIES,
        meta: MAX_META_BYTES,
    };
    let mut streamed = 0u64;
    for path in paths {
        let (dir, name) = split(path);
        out.msg(&Msg::Path {
            path: path.clone(),
            dest: None,
            sibling: None,
            parent: true,
        })?;
        let (fd, pm) = match open_parent(dir, me)? {
            Parent::Open(fd, m) => (fd, m),
            Parent::Missing => {
                out.msg(&Msg::PathEnd { path: path.clone() })?;
                continue;
            }
        };
        probe(fd.as_fd(), dir, run)?;
        // Each file streamed while it is hashed; a failure to write is the
        // answer's end (`Stop::Out`), told apart from a refusal.
        let mut lost = false;
        let entries = {
            let w = &mut *out.w;
            let lost = &mut lost;
            let streamed = &mut streamed;
            let mut sink = |f: &mut File, m: &Meta, shown: &str| -> Result<String, Fail> {
                if streamed.saturating_add(m.size) > MAX_BACKUP_BYTES {
                    return Err(at(Refusal::BackupLimit, shown));
                }
                let mut send = |b: &[u8]| -> Result<(), Fail> {
                    write_data(&mut *w, b).map_err(|_| {
                        *lost = true;
                        io(shown)
                    })
                };
                let (sha, n) = hash_copy(f, Some(&mut send), shown, m.size)?;
                if n != m.size {
                    return Err(io(shown));
                }
                *streamed += n;
                write_msg(
                    &mut *w,
                    &Msg::Hashed {
                        sha256: sha.clone(),
                    },
                )
                .map_err(|_| {
                    *lost = true;
                    io(shown)
                })?;
                Ok(sha)
            };
            walk_at(fd.as_fd(), &pm, name, path, &mut room, &mut sink, Some(me))
        };
        let entries = match entries {
            Ok(e) => e,
            Err(_) if lost => return Err(Stop::Out),
            Err(f) => return Err(f.into()),
        };
        for entry in entries {
            out.msg(&Msg::Entry { entry })?;
        }
        out.msg(&Msg::PathEnd { path: path.clone() })?;
    }
    Ok(())
}

/// `status`: read-only, under the item's lock. Each path's destination
/// and sibling by inode, and with `entries`, what the destination holds,
/// each file hashed; a destination whose contents cannot be compared (its
/// walk met a refusal that is not `hard`) is [`Msg::Unreadable`] in place
/// of its entries (review P219-C8), once [`mount_safe`] has found no mount
/// beneath it (review P221-C6). A refused parent, a top that cannot be
/// looked at, or a mount boundary, refuses.
///
/// **Durability** (review P221-C1): each existing parent is synced, under
/// the lock, before anything is said of its path, so a rename this status
/// finds made (one whose helper died, or whose answer was lost, before its
/// own sync) is durable when the desk records it done; a sync that fails
/// is [`Stop::Unsettled`]. The parent is what a rename changes: the copy
/// it put at the path (its files, directories and top) was synced before
/// the rename was made.
fn status(out: &mut Out<'_>, q: &Req<'_>, paths: &[String], entries: bool) -> Result<(), Stop> {
    let mut room = Room {
        entries: MAX_PATH_ENTRIES,
        meta: MAX_META_BYTES,
    };
    for path in paths {
        let (dir, name) = split(path);
        let sib = sibling_name(name, q.run);
        let (fd, pm) = match open_parent(dir, q.me)? {
            Parent::Open(fd, m) => (fd, m),
            Parent::Missing => {
                out.msg(&Msg::Path {
                    path: path.clone(),
                    dest: None,
                    sibling: None,
                    parent: false,
                })?;
                out.msg(&Msg::PathEnd { path: path.clone() })?;
                continue;
            }
        };
        let dest = ident_at(fd.as_fd(), name, path)?;
        let sibling = ident_at(fd.as_fd(), &sib, path)?;
        if fault!(q.cfg, StatusSync, path) || rfs::fsync(&fd).is_err() {
            return Err(Stop::Unsettled(
                path.clone(),
                format!("the parent {dir} could not be synced"),
            ));
        }
        out.msg(&Msg::Path {
            path: path.clone(),
            dest,
            sibling,
            parent: true,
        })?;
        if entries && dest.is_some() {
            let mut sink = hash_only;
            match walk_at(fd.as_fd(), &pm, name, path, &mut room, &mut sink, None) {
                Ok(found) => {
                    for entry in found {
                        out.msg(&Msg::Entry { entry })?;
                    }
                }
                Err(f) if !f.hard => {
                    // The content walk stopped early: what it did not reach
                    // is checked for mounts on its own (review P221-C6).
                    mount_safe(fd.as_fd(), &pm, name, path)?;
                    out.msg(&Msg::Unreadable {
                        code: f.code,
                        detail: f.detail,
                    })?;
                }
                Err(f) => return Err(f.into()),
            }
        }
        out.msg(&Msg::PathEnd { path: path.clone() })?;
    }
    Ok(())
}

/// A file's bytes from the request's data frames, exactly `size`, written
/// to `to` and hashed; a frame past the size, or a hash other than `sha`,
/// is `backup_unusable`.
fn receive_file(r: &mut dyn Read, to: &mut File, e: &Entry, path: &str) -> Result<(), Stop> {
    let size = e.size.unwrap_or_default();
    let mut h = Sha256::new();
    let mut got = 0u64;
    while got < size {
        match read_frame(r) {
            Ok(Some(Frame::Data(b))) if got + b.len() as u64 <= size => {
                h.update(&b);
                to.write_all(&b).map_err(|_| io(path))?;
                got += b.len() as u64;
            }
            _ => return Err(at(Refusal::BackupUnusable, path).into()),
        }
    }
    if Some(hex(&h.finalize())) != e.sha256 {
        return Err(at(Refusal::BackupUnusable, path).into());
    }
    Ok(())
}

/// The directory `rel` beneath the copy's top, opened one component at a
/// time without following, each on the top's mount (review P219-C9).
fn open_rel(top: BorrowedFd<'_>, top_meta: &Meta, rel: &str, path: &str) -> Result<OwnedFd, Fail> {
    let mut fd = rfs::openat(
        top,
        ".",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|_| io(path))?;
    for c in rel.split('/').filter(|c| !c.is_empty()) {
        fd = open_dir_at(fd.as_fd(), c).map_err(|_| io(path))?;
        let m = meta_of(fd.as_fd()).map_err(|_| io(path))?;
        if !m.same_mount(top_meta) {
            return Err(at(Refusal::EntryUnsupported, path));
        }
    }
    Ok(fd)
}

/// Whether the copy's top `m`, looked at once made, is what its creation
/// made, so it may be adopted (review P221-C4, C5; see [`build_copy`]):
/// on `parent`'s mount (else `entry_unsupported`, naming it: a mount is
/// never built in), of `kind`, the account's, with no group, other or
/// special bits but setgid (which a directory inherits from a setgid
/// parent), and `empty`; else `staging_entry`, naming it.
fn made_here(
    m: &Meta,
    parent: &Meta,
    me: &Me,
    kind: PathKind,
    empty: bool,
    shown: &str,
) -> Result<(), Fail> {
    if !m.same_mount(parent) {
        return Err(hard(Refusal::EntryUnsupported, shown));
    }
    let bits_ok = kind == PathKind::Symlink || m.mode & 0o5077 == 0;
    if m.kind != Some(kind) || m.uid != me.uid || !bits_ok || !empty {
        return Err(at(Refusal::StagingEntry, shown));
    }
    Ok(())
}

/// Why the copy's top could not be made at the sibling's name: something
/// is there now (`staging_entry`, naming it; nothing is adopted), or `io`.
fn not_created(e: Errno, sib_shown: &str, here: &str) -> Fail {
    match e {
        Errno::EXIST => at(Refusal::StagingEntry, sib_shown),
        _ => io(here),
    }
}

/// One path's copy from the stream: its top made the account's and closed
/// (a directory 0700, a file 0600) at the sibling's name, each entry built
/// beneath it as it arrives (files created `O_EXCL | O_NOFOLLOW`, written
/// and hashed again, then given their attributes and synced; links with
/// theirs), each directory's attributes set once everything beneath it is
/// built, deepest first, then synced; the top's own attributes wait for the
/// rename. Each entry and each file's size is charged to the request's
/// `budget` before it is built (review P219-C4, C5). Its identity.
///
/// **What it made** (review P219-C3): `made` is set to the top's inode as
/// soon as the top's creation succeeded (read from the descriptor it
/// created, or, for a link, right after `symlinkat`), and only then; a
/// creation that fails adopts nothing, so the caller's cleanup never
/// touches an entry another process put at the name.
///
/// **What it adopts** (review P221-C4, C5): the top it opened is adopted,
/// and anything built in it, only if it is what its creation made
/// ([`made_here`]): of its kind, the account's, on the parent's mount
/// (`parent`; else `entry_unsupported`), with no group, other or special
/// bits but an inherited setgid, and a directory empty. Anything else
/// (another process's entry put at the name between `mkdirat` and the
/// open, or a mount over it) is left alone (`staging_entry`).
fn build_copy(
    r: &mut dyn Read,
    (fd, parent): (BorrowedFd<'_>, &Meta),
    q: &Req<'_>,
    path: &str,
    n: u64,
    budget: &mut Budget,
    made: &mut Option<Ident>,
) -> Result<Ident, Stop> {
    let sib = sibling_name(split(path).1, q.run);
    let sib = sib.as_str();
    let shown = full(split(path).0, sib);
    let mut prev: Option<String> = None;
    let mut dirs: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut top: Option<(Option<OwnedFd>, Meta)> = None;
    let mut deferred: Vec<Entry> = Vec::new();
    for _ in 0..n {
        let e = match next_msg(r)? {
            Msg::Entry { entry } => entry,
            _ => return Err(Stop::Refused(bad(), 1)),
        };
        let in_order = match &prev {
            None => e.rel.is_empty(),
            Some(p) => !e.rel.is_empty() && e.rel > *p && dirs.contains(parent_rel(&e.rel)),
        };
        if !e.valid() || !in_order || path_refusal(&full(path, &e.rel)).is_some() {
            return Err(at(Refusal::BackupUnusable, path).into());
        }
        if e.rel.len() > MAX_REL_BYTES || e.rel.split('/').count() > MAX_DEPTH + 1 {
            return Err(at(Refusal::BackupLimit, path).into());
        }
        if !budget.entry(&e) || !budget.bytes(e.size.unwrap_or_default()) {
            return Err(at(Refusal::BackupLimit, path).into());
        }
        prev = Some(e.rel.clone());
        if e.kind == PathKind::Directory {
            dirs.insert(e.rel.clone());
        }
        let here = full(&shown, &e.rel);
        let failed = |_| io(&here);
        if e.rel.is_empty() {
            let (fd_top, m) = match e.kind {
                PathKind::File => {
                    let f = rfs::openat(
                        fd,
                        sib,
                        OFlags::WRONLY
                            | OFlags::CREATE
                            | OFlags::EXCL
                            | OFlags::NOFOLLOW
                            | OFlags::CLOEXEC,
                        Mode::from_bits_truncate(0o600),
                    )
                    .map_err(|x| not_created(x, &shown, &here))?;
                    let m = meta_of(f.as_fd()).map_err(failed)?;
                    made_here(&m, parent, q.me, PathKind::File, true, &shown)?;
                    *made = Some(m.id);
                    let mut file = File::from(f);
                    receive_file(r, &mut file, &e, &here)?;
                    file.sync_all().map_err(|_| io(&here))?;
                    (None, m)
                }
                PathKind::Directory => {
                    rfs::mkdirat(fd, sib, Mode::from_bits_truncate(0o700))
                        .map_err(|x| not_created(x, &shown, &here))?;
                    let _ = fault!(q.cfg, TopMade, path);
                    let d = match open_dir_at(fd, sib) {
                        Ok(d) => d,
                        Err(Errno::LOOP | Errno::NOTDIR) => {
                            return Err(at(Refusal::StagingEntry, &shown).into());
                        }
                        Err(_) => return Err(io(&here).into()),
                    };
                    let m = meta_of(d.as_fd()).map_err(failed)?;
                    let empty = list_dir(d.as_fd(), &here, 1).is_ok_and(|n| n.is_empty());
                    made_here(&m, parent, q.me, PathKind::Directory, empty, &shown)?;
                    *made = Some(m.id);
                    (Some(d), m)
                }
                PathKind::Symlink => {
                    rfs::symlinkat(e.target.as_deref().unwrap_or_default(), fd, sib)
                        .map_err(|x| not_created(x, &shown, &here))?;
                    let m = meta_at(fd, sib).map_err(failed)?.ok_or_else(|| io(&here))?;
                    made_here(&m, parent, q.me, PathKind::Symlink, true, &shown)?;
                    *made = Some(m.id);
                    (None, m)
                }
            };
            top = Some((fd_top, m));
            continue;
        }
        let Some((Some(top_fd), top_meta)) = &top else {
            return Err(at(Refusal::BackupUnusable, path).into());
        };
        let parent = open_rel(top_fd.as_fd(), top_meta, parent_rel(&e.rel), &here)?;
        let name = last_name(&e.rel);
        match e.kind {
            PathKind::File => {
                let f = rfs::openat(
                    &parent,
                    name,
                    OFlags::WRONLY
                        | OFlags::CREATE
                        | OFlags::EXCL
                        | OFlags::NOFOLLOW
                        | OFlags::CLOEXEC,
                    Mode::from_bits_truncate(0o600),
                )
                .map_err(failed)?;
                let mut file = File::from(f);
                receive_file(r, &mut file, &e, &here)?;
                attributes(file.as_fd(), &e, &here)?;
                file.sync_all().map_err(|_| io(&here))?;
            }
            PathKind::Directory => {
                rfs::mkdirat(&parent, name, Mode::from_bits_truncate(0o700)).map_err(failed)?;
                deferred.push(e);
            }
            PathKind::Symlink => {
                rfs::symlinkat(e.target.as_deref().unwrap_or_default(), &parent, name)
                    .map_err(failed)?;
                link_attributes(parent.as_fd(), name, &e, &here)?;
            }
        }
    }
    let Some((top_fd, top_meta)) = top else {
        return Err(at(Refusal::BackupUnusable, path).into());
    };
    if let Some(top_fd) = &top_fd {
        for e in deferred.iter().rev() {
            let here = full(&shown, &e.rel);
            let d = open_rel(top_fd.as_fd(), &top_meta, &e.rel, &here)?;
            attributes(d.as_fd(), e, &here)?;
            rfs::fsync(&d).map_err(|_| io(&here))?;
        }
        rfs::fsync(top_fd).map_err(|_| io(&shown))?;
    }
    rfs::fsync(fd).map_err(|_| io(split(path).0))?;
    Ok(top_meta.id)
}

/// `stage`, under the item's lock, its body from `first` on (review
/// P221-C2): each path's copy built whole at its sibling's name. The
/// sibling's name must be free (`staging_entry`) and the parent must have
/// both renames. Every entry, its metadata and every file's bytes are
/// charged to one budget for the whole request (review P219-C4, C5). A
/// failure removes the copies this request made, each by the inode its
/// creation gave (review P219-C3; best effort), and refuses. A lock found
/// replaced at the end (review P221-C3) leaves the copies, which the
/// answer has named, and is unsettled.
fn stage(
    first: Msg,
    r: &mut dyn Read,
    out: &mut Out<'_>,
    q: &Req<'_>,
    lock: &ItemLock,
) -> Result<(), Stop> {
    let mut made: Vec<(String, Ident)> = Vec::new();
    let mut paths: Vec<String> = Vec::new();
    let mut budget = q.budget();
    let mut next = Some(first);
    let result = (|| -> Result<(), Stop> {
        loop {
            let m = match next.take() {
                Some(m) => m,
                None => next_msg(r)?,
            };
            let (path, n) = match m {
                Msg::Stage { path, entries } => (path, entries),
                Msg::End => return Ok(()),
                _ => return Err(Stop::Refused(bad(), 1)),
            };
            paths.push(path.clone());
            let mut sorted = paths.clone();
            sorted.sort();
            if paths != sorted || n == 0 || n > MAX_PATH_ENTRIES as u64 {
                return Err(Stop::Refused(bad(), 1));
            }
            if n > budget.entries as u64 {
                return Err(at(Refusal::BackupLimit, &path).into());
            }
            q.paths_ok(&paths)?;
            let (dir, name) = split(&path);
            let sib = sibling_name(name, q.run);
            let (fd, pm) = match open_parent(dir, q.me)? {
                Parent::Open(fd, m) => (fd, m),
                Parent::Missing => return Err(at(Refusal::PathParentUnusable, dir).into()),
            };
            if ident_at(fd.as_fd(), &sib, &path)?.is_some() {
                return Err(at(Refusal::StagingEntry, &full(dir, &sib)).into());
            }
            probe(fd.as_fd(), dir, q.run)?;
            fault!(q.cfg, StageNameFree, &path);
            let mut mine = None;
            let copy = build_copy(r, (fd.as_fd(), &pm), q, &path, n, &mut budget, &mut mine);
            if let Some(id) = mine {
                made.push((path.clone(), id));
            }
            let copy = copy?;
            let now = ident_at(fd.as_fd(), name, &path)?;
            out.msg(&Msg::Staged {
                path: path.clone(),
                copy,
                now,
            })?;
        }
    })();
    if result.is_err() {
        for (path, id) in made {
            let (dir, name) = split(&path);
            if let Ok(Parent::Open(fd, _)) = open_parent(dir, q.me) {
                let sib = sibling_name(name, q.run);
                let _ = remove_tree(
                    fd.as_fd(),
                    &sib,
                    &full(dir, &sib),
                    0,
                    Some(id),
                    &mut Removal::new(),
                );
                let _ = rfs::fsync(&fd);
            }
        }
        return result;
    }
    lock.check(q.me, &lock.shown)
}

/// `rename`, under the item's lock, its body `first` and what follows
/// (review P221-C2): one path's one rename. For an exchange or a put, the
/// copy at the sibling's name must be the staged inode and read whole as
/// the path's entries (`restore_unverified`); only then does its top get
/// its recorded attributes. The destination and the sibling are checked by
/// inode immediately before the rename (`destination_changed`, nothing
/// renamed) and again after it (the uncertain state); then the parent is
/// synced, and the lock checked (review P221-C3). Every failure before
/// `renameat2` succeeds (its own included: a rename either happens whole or
/// not at all) is a refusal; every failure after it is [`Stop::Unsettled`]
/// (review P219-C1).
fn rename(
    first: Msg,
    r: &mut dyn Read,
    out: &mut Out<'_>,
    q: &Req<'_>,
    lock: &ItemLock,
) -> Result<(), Stop> {
    let (path, how, copy, planned, n) = match first {
        Msg::Rename {
            path,
            how,
            copy,
            planned,
            entries,
        } => (path, how, copy, planned, entries),
        _ => return Err(Stop::Refused(bad(), 1)),
    };
    if n > MAX_PATH_ENTRIES as u64 {
        return Err(Stop::Refused(bad(), 1));
    }
    // The entries are charged as they arrive (review P219-C4).
    let mut budget = q.budget();
    let mut entries = Vec::new();
    for _ in 0..n {
        match next_msg(r)? {
            Msg::Entry { entry } if budget.entry(&entry) => entries.push(entry),
            Msg::Entry { .. } => return Err(at(Refusal::BackupLimit, &path).into()),
            _ => return Err(Stop::Refused(bad(), 1)),
        }
    }
    expect_end(r)?;
    q.paths_ok(std::slice::from_ref(&path))?;
    let kept = KeptPath {
        path: path.clone(),
        entries,
    };
    let shape_ok = match how {
        How::Exchange => copy.is_some() && planned.is_some(),
        How::Put => copy.is_some() && planned.is_none(),
        How::Remove => copy.is_none() && planned.is_some(),
    };
    if !shape_ok || (how != How::Remove) == kept.entries.is_empty() || !kept.valid() {
        return Err(Stop::Refused(bad(), 1));
    }
    let (dir, name) = split(&path);
    let sib = sibling_name(name, q.run);
    let shown = full(dir, &sib);
    let (fd, pm) = match open_parent(dir, q.me)? {
        Parent::Open(fd, m) => (fd, m),
        Parent::Missing => return Err(at(Refusal::PathParentUnusable, dir).into()),
    };
    let fd = fd.as_fd();
    if how != How::Remove {
        if ident_at(fd, &sib, &shown)? != copy {
            return Err(at(Refusal::RestoreUnverified, &shown).into());
        }
        let mut room = Room {
            entries: MAX_PATH_ENTRIES,
            meta: MAX_META_BYTES,
        };
        let mut sink = hash_only;
        let got = walk_at(fd, &pm, &sib, &shown, &mut room, &mut sink, None)
            .map_err(|_| at(Refusal::RestoreUnverified, &shown))?;
        if !copy_matches(&got, &kept.entries) {
            return Err(at(Refusal::RestoreUnverified, &shown).into());
        }
        let top = &kept.entries[0];
        match top.kind {
            PathKind::Symlink => link_attributes(fd, &sib, top, &shown)?,
            kind => {
                let t = if kind == PathKind::Directory {
                    open_dir_at(fd, &sib)
                } else {
                    open_file_at(fd, &sib)
                }
                .map_err(|_| io(&shown))?;
                if Some(meta_of(t.as_fd()).map_err(|_| io(&shown))?.id) != copy {
                    return Err(at(Refusal::RestoreUnverified, &shown).into());
                }
                attributes(t.as_fd(), top, &shown)?;
                rfs::fsync(&t).map_err(|_| io(&shown))?;
            }
        }
    }
    // What the rename must find, and what it must leave: the destination,
    // and the sibling.
    let (n_before, s_before, n_after, s_after) = match how {
        How::Exchange => (planned, copy, copy, planned),
        How::Put => (None, copy, copy, None),
        How::Remove => (planned, None, None, planned),
    };
    let found = (ident_at(fd, name, &path)?, ident_at(fd, &sib, &shown)?);
    if found != (n_before, s_before) {
        return Err(at(Refusal::DestinationChanged, &path).into());
    }
    fault!(q.cfg, BeforeRename, &path);
    let renamed = match how {
        How::Exchange => rfs::renameat_with(fd, &sib, fd, name, RenameFlags::EXCHANGE),
        How::Put => rfs::renameat_with(fd, &sib, fd, name, RenameFlags::NOREPLACE),
        How::Remove => rfs::renameat_with(fd, name, fd, &sib, RenameFlags::NOREPLACE),
    };
    if renamed.is_err() {
        return Err(io(&path).into());
    }
    // From here on the rename was made: no failure says that nothing was.
    let left = if fault!(q.cfg, AfterRename, &path) {
        Err(io(&path))
    } else {
        (|| Ok::<_, Fail>((ident_at(fd, name, &path)?, ident_at(fd, &sib, &shown)?)))()
    };
    let left = match left {
        Ok(l) => l,
        Err(f) => {
            return Err(Stop::Unsettled(
                path,
                format!(
                    "what the rename left could not be read ({})",
                    f.code.as_str()
                ),
            ));
        }
    };
    if left != (n_after, s_after) {
        return Err(Stop::Uncertain(path));
    }
    if fault!(q.cfg, BeforeSync, &path) || rfs::fsync(fd).is_err() {
        let why = format!("the parent {dir} could not be synced");
        return Err(Stop::Unsettled(path.clone(), why));
    }
    lock.check(q.me, &path)?;
    out.msg(&Msg::Renamed { path })
}

/// `discard`, under the item's lock, its body `first` (review P221-C2):
/// the entry at `path`'s sibling removed, only while it is still `sibling`
/// (`replaced_entry` otherwise) and only on its parent's mount; an absent
/// one is nothing to do. The parent is synced and the lock checked (review
/// P221-C3).
fn discard(
    first: Msg,
    r: &mut dyn Read,
    out: &mut Out<'_>,
    q: &Req<'_>,
    lock: &ItemLock,
) -> Result<(), Stop> {
    let (path, sibling) = match first {
        Msg::Discard { path, sibling } => (path, sibling),
        _ => return Err(Stop::Refused(bad(), 1)),
    };
    expect_end(r)?;
    q.paths_ok(std::slice::from_ref(&path))?;
    let (dir, name) = split(&path);
    let sib = sibling_name(name, q.run);
    let fd = match open_parent(dir, q.me)? {
        Parent::Open(fd, _) => fd,
        Parent::Missing => {
            lock.check(q.me, &path)?;
            return out.msg(&Msg::Discarded { path });
        }
    };
    remove_tree(
        fd.as_fd(),
        &sib,
        &full(dir, &sib),
        0,
        Some(sibling),
        &mut Removal::new(),
    )?;
    rfs::fsync(&fd).map_err(|_| io(dir))?;
    lock.check(q.me, &path)?;
    out.msg(&Msg::Discarded { path })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(kind: PathKind, mode: u32, uid: u32, mnt: u64) -> Meta {
        Meta {
            kind: Some(kind),
            mode,
            uid,
            gid: uid,
            nlink: 1,
            size: 0,
            mtime: (0, 0),
            ctime: (0, 0),
            id: Ident {
                dev_major: 8,
                dev_minor: 1,
                ino: 42,
            },
            mnt,
        }
    }

    /// Review P221-C5 (a unit check: no namespace test can put a mount
    /// between the top's creation and its opening): a top on another mount
    /// than its parent's is never adopted, nor built in; and review
    /// P221-C4: only what the creation made is.
    #[test]
    fn a_top_is_adopted_only_as_its_creation_made_it() {
        let me = Me {
            uid: 1000,
            gid: 1000,
            groups: Vec::new(),
        };
        let parent = meta(PathKind::Directory, 0o755, 1000, 7);
        let dir = |mode, uid, mnt| meta(PathKind::Directory, mode, uid, mnt);
        let ok = |m: &Meta, empty| made_here(m, &parent, &me, PathKind::Directory, empty, "/s");
        assert_eq!(ok(&dir(0o700, 1000, 7), true), Ok(()));
        assert_eq!(
            ok(&dir(0o2700, 1000, 7), true),
            Ok(()),
            "an inherited setgid"
        );
        assert_eq!(ok(&dir(0o500, 1000, 7), true), Ok(()), "a stricter umask");
        // Another mount: refused as a mount boundary.
        assert_eq!(
            ok(&dir(0o700, 1000, 9), true),
            Err(hard(Refusal::EntryUnsupported, "/s"))
        );
        let mut other_dev = dir(0o700, 1000, 7);
        other_dev.id.dev_minor = 2;
        assert_eq!(
            ok(&other_dev, true),
            Err(hard(Refusal::EntryUnsupported, "/s"))
        );
        // Not what `mkdirat(0700)` made: left alone.
        for (m, empty) in [
            (dir(0o755, 1000, 7), true),
            (dir(0o700, 1001, 7), true),
            (dir(0o1700, 1000, 7), true),
            (dir(0o700, 1000, 7), false),
            (meta(PathKind::File, 0o600, 1000, 7), true),
        ] {
            assert_eq!(ok(&m, empty), Err(at(Refusal::StagingEntry, "/s")), "{m:?}");
        }
        // A link's mode is not its own.
        let link = meta(PathKind::Symlink, 0o777, 1000, 7);
        assert_eq!(
            made_here(&link, &parent, &me, PathKind::Symlink, true, "/s"),
            Ok(())
        );
    }

    /// Review P221-C3: the runtime directory is `/run/user/<uid>`, whatever
    /// the login says, or none.
    #[test]
    fn the_runtime_directory_is_the_accounts_own() {
        assert_eq!(runtime_dir(None, 1000).as_deref(), Some("/run/user/1000"));
        assert_eq!(
            runtime_dir(Some(""), 1000).as_deref(),
            Some("/run/user/1000")
        );
        assert_eq!(
            runtime_dir(Some("/run/user/1000/"), 1000).as_deref(),
            Some("/run/user/1000")
        );
        for other in ["/run/user/1001", "/home/demo/.run", "/tmp", "run/user/1000"] {
            assert_eq!(runtime_dir(Some(other), 1000), None, "{other}");
        }
    }

    /// Review P221-C6: the mount table's mount points, escapes undone, and
    /// what lies within a path.
    #[test]
    fn mount_points_are_read_as_the_kernel_writes_them() {
        assert_eq!(
            unescape_octal(br"/srv/a\040b\134c"),
            b"/srv/a b\\c".to_vec()
        );
        assert_eq!(unescape_octal(br"/srv/\9x\777"), br"/srv/\9x\777".to_vec());
        assert!(within_bytes(b"/srv/app/data", b"/srv/app"));
        assert!(within_bytes(b"/srv/app", b"/srv/app"));
        assert!(!within_bytes(b"/srv/app.x", b"/srv/app"));
        assert!(!within_bytes(b"/srv", b"/srv/app"));
    }
}
