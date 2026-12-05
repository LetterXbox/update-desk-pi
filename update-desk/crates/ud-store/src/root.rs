//! The state root, held by descriptor (DESIGN 5.7, review P88-C7).
//!
//! The root is opened from `/`, component by component, each relative to
//! the previous descriptor and without following links. Every ancestor
//! must be one no other account can swap. Everything in it, including the
//! database through [`crate::vfs`], is then reached through that
//! descriptor, so renaming or replacing an ancestor afterwards changes
//! nothing.

use std::ffi::OsStr;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

use nix::errno::Errno;
use nix::fcntl::{AtFlags, OFlag, openat, renameat};
use nix::sys::stat::{FileStat, Mode, SFlag, fchmod, fstat, fstatat, mkdirat};
use nix::unistd::{UnlinkatFlags, geteuid, linkat, unlinkat};

use crate::StoreError;

const DIR_FLAGS: OFlag = OFlag::O_RDONLY
    .union(OFlag::O_DIRECTORY)
    .union(OFlag::O_NOFOLLOW)
    .union(OFlag::O_CLOEXEC);

fn io(e: Errno) -> StoreError {
    StoreError::Io(std::io::Error::from(e))
}

/// The held root and the descriptors of its ancestors, `/` first.
pub(crate) struct Chain {
    pub root: OwnedFd,
    pub ancestors: Vec<OwnedFd>,
}

/// No other account can replace an entry of this directory: owned by root
/// or the service user, and not writable by group or others unless it is
/// sticky and owned by root, as `/tmp` is.
fn trusted_ancestor(st: &FileStat) -> bool {
    let euid = geteuid().as_raw();
    let owner_ok = st.st_uid == 0 || st.st_uid == euid;
    let mode = st.st_mode;
    let open = mode & 0o022 != 0;
    let sticky_root = mode & 0o1000 != 0 && st.st_uid == 0;
    owner_ok && (!open || sticky_root)
}

/// The root itself: the service user's, `0700`.
fn trusted_root(st: &FileStat) -> bool {
    st.st_uid == geteuid().as_raw() && st.st_mode & 0o077 == 0
}

/// One step of the walk.
enum Step<'a> {
    Down(&'a OsStr),
    Up,
}

/// Opens `path` as the state root, creating missing directories `0700`.
///
/// `..` goes back to the previous held descriptor. Every component on the
/// way was opened without following a link, so that is its real parent,
/// as the kernel would resolve it (review P15-C3 allows relative paths).
pub(crate) fn open_root(path: &Path) -> Result<Chain, StoreError> {
    open_dir(path, Last::StateRoot)
}

/// What the last directory of a walk must be.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Last {
    /// The state root: created `0700` if missing; the service user's,
    /// `0700`.
    StateRoot,
    /// A backup destination (review P93-C2): it must exist, and be the
    /// service user's and not writable by group or others, with no sticky
    /// exception.
    BackupDir,
}

fn trusted_backup_dir(st: &FileStat) -> bool {
    st.st_uid == geteuid().as_raw() && st.st_mode & 0o022 == 0
}

/// Opens `path` component by component (see [`open_root`]).
pub(crate) fn open_dir(path: &Path, last: Last) -> Result<Chain, StoreError> {
    let refuse = |p: &Path| StoreError::InsecureStateDir(p.to_owned());
    let mut comps = path.components();
    if comps.next() != Some(Component::RootDir) {
        return Err(refuse(path));
    }
    let steps: Vec<Step<'_>> = comps
        .filter_map(|c| match c {
            Component::Normal(n) => Some(Ok(Step::Down(n))),
            Component::ParentDir => Some(Ok(Step::Up)),
            Component::CurDir => None,
            _ => Some(Err(refuse(path))),
        })
        .collect::<Result<_, _>>()?;
    // Which steps down stay on the way to the last directory; the others
    // are undone by a later `..`.
    let mut stays = vec![false; steps.len()];
    {
        let mut open: Vec<usize> = Vec::new();
        for (i, step) in steps.iter().enumerate() {
            match step {
                Step::Down(_) => open.push(i),
                Step::Up => {
                    open.pop();
                }
            }
        }
        for i in open {
            stays[i] = true;
        }
    }
    let untrusted = |p: &Path| StoreError::UntrustedAncestor(p.to_owned());
    let slash = nix::fcntl::open("/", DIR_FLAGS, Mode::empty()).map_err(io)?;
    if !trusted_ancestor(&fstat(&slash).map_err(io)?) {
        return Err(untrusted(Path::new("/")));
    }
    // The held directories from `/` down, whether each stays, and their
    // shown path.
    let mut stack: Vec<OwnedFd> = vec![slash];
    let mut held_stays = vec![true];
    let mut shown = PathBuf::from("/");
    for (step, child_stays) in steps.into_iter().zip(stays) {
        let name = match step {
            Step::Up => {
                if stack.len() > 1 {
                    stack.pop();
                    held_stays.pop();
                    shown.pop();
                }
                continue;
            }
            Step::Down(n) => n,
        };
        let cur = stack.last().expect("`/` stays on the stack");
        // A directory that stays an ancestor is trusted before anything
        // beneath it is opened or created (review P95-C4); `/` was checked
        // above. One only passed through holds nothing in the end, and
        // nothing is created beneath it.
        let cur_stays = *held_stays.last().expect("as the stack");
        if stack.len() > 1 && cur_stays && !trusted_ancestor(&fstat(cur).map_err(io)?) {
            return Err(untrusted(&shown));
        }
        shown.push(name);
        let next = match openat(cur, name, DIR_FLAGS, Mode::empty()) {
            Ok(fd) => fd,
            Err(Errno::ENOENT) if last == Last::BackupDir || !child_stays => {
                return Err(StoreError::Refused(format!(
                    "{} does not exist",
                    shown.display()
                )));
            }
            Err(Errno::ENOENT) => {
                let made = match mkdirat(cur, name, Mode::from_bits_truncate(0o700)) {
                    Ok(()) => true,
                    // Made meanwhile: judged as it is, never changed.
                    Err(Errno::EEXIST) => false,
                    Err(e) => return Err(io(e)),
                };
                let fd = openat(cur, name, DIR_FLAGS, Mode::empty()).map_err(|_| refuse(&shown))?;
                if made {
                    // The umask may have narrowed it; only ours is widened.
                    if fstat(&fd).map_err(io)?.st_uid != geteuid().as_raw() {
                        return Err(refuse(&shown));
                    }
                    fchmod(&fd, Mode::from_bits_truncate(0o700)).map_err(io)?;
                }
                fd
            }
            // A symlink or a non-directory in any component.
            Err(Errno::ELOOP | Errno::ENOTDIR) => return Err(refuse(&shown)),
            Err(e) => return Err(io(e)),
        };
        stack.push(next);
        held_stays.push(child_stays);
    }
    if stack.len() < 2 {
        return Err(refuse(path));
    }
    let root = stack.pop().expect("checked above");
    let st = fstat(&root).map_err(io)?;
    match last {
        Last::StateRoot if !trusted_root(&st) => return Err(refuse(&shown)),
        Last::BackupDir if !trusted_backup_dir(&st) => {
            return Err(StoreError::UntrustedAncestor(shown));
        }
        _ => {}
    }
    // Every ancestor left on the stack was checked before descending.
    Ok(Chain {
        root,
        ancestors: stack,
    })
}

/// The root's identity (DESIGN 5.7): its inode, and the filesystem ID
/// where it is not zero, otherwise the device number, which some volumes
/// change at boot.
pub(crate) fn identity(root: impl AsFd + Copy) -> Result<String, StoreError> {
    let st = fstat(root).map_err(io)?;
    let fsid = nix::sys::statvfs::fstatvfs(root)
        .map_err(io)?
        .filesystem_id();
    Ok(if fsid != 0 {
        format!("inode {} on filesystem {fsid:x}", st.st_ino)
    } else {
        format!("inode {} on device {}", st.st_ino, st.st_dev)
    })
}

/// `fstatat` without following; `None` when absent.
pub(crate) fn stat_at(dir: impl AsFd, name: &str) -> Result<Option<FileStat>, StoreError> {
    match fstatat(dir, name, AtFlags::AT_SYMLINK_NOFOLLOW) {
        Ok(st) => Ok(Some(st)),
        Err(Errno::ENOENT) => Ok(None),
        Err(e) => Err(io(e)),
    }
}

pub(crate) fn is_regular_file(st: &FileStat) -> bool {
    is_regular(st)
}

fn is_regular(st: &FileStat) -> bool {
    st.st_mode & SFlag::S_IFMT.bits() == SFlag::S_IFREG.bits()
}

/// A private `0700` subdirectory of the root, created if missing. Files
/// in it are tightened to `0600`; anything not a regular file is refused.
pub(crate) fn private_subdir(
    root: impl AsFd + Copy,
    name: &str,
    shown: &Path,
) -> Result<OwnedFd, StoreError> {
    let refuse = |p: PathBuf| StoreError::InsecureStateDir(p);
    let fd = match openat(root, name, DIR_FLAGS, Mode::empty()) {
        Ok(fd) => fd,
        Err(Errno::ENOENT) => {
            mkdirat(root, name, Mode::from_bits_truncate(0o700)).map_err(io)?;
            openat(root, name, DIR_FLAGS, Mode::empty()).map_err(io)?
        }
        Err(Errno::ELOOP | Errno::ENOTDIR) => return Err(refuse(shown.to_owned())),
        Err(e) => return Err(io(e)),
    };
    let st = fstat(&fd).map_err(io)?;
    if st.st_uid != geteuid().as_raw() {
        return Err(refuse(shown.to_owned()));
    }
    fchmod(&fd, Mode::from_bits_truncate(0o700)).map_err(io)?;
    let mut dir = nix::dir::Dir::openat(&fd, ".", DIR_FLAGS, Mode::empty()).map_err(io)?;
    let mut names = Vec::new();
    for e in dir.iter() {
        let e = e.map_err(io)?;
        let n = e.file_name().to_bytes();
        if n != b"." && n != b".." {
            names.push(OsStr::from_bytes(n).to_owned());
        }
    }
    for n in names {
        let st = fstatat(&fd, n.as_os_str(), AtFlags::AT_SYMLINK_NOFOLLOW).map_err(io)?;
        if !is_regular(&st) {
            return Err(refuse(shown.join(&n)));
        }
        if st.st_mode & 0o777 != 0o600 {
            let f = openat(
                &fd,
                n.as_os_str(),
                OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                Mode::empty(),
            )
            .map_err(io)?;
            fchmod(&f, Mode::from_bits_truncate(0o600)).map_err(io)?;
        }
    }
    Ok(fd)
}

/// A `0700` directory of the desk's own in the root, created if missing,
/// opened without following a link; unlike [`private_subdir`], what it
/// holds is its user's to check (PLAN Task 28 Part B2: the user-level
/// backups, a tree of runs).
pub(crate) fn own_dir(
    root: impl AsFd + Copy,
    name: &str,
    shown: &Path,
) -> Result<OwnedFd, StoreError> {
    let refuse = |p: &Path| StoreError::InsecureStateDir(p.to_owned());
    let fd = match openat(root, name, DIR_FLAGS, Mode::empty()) {
        Ok(fd) => fd,
        Err(Errno::ENOENT) => {
            mkdirat(root, name, Mode::from_bits_truncate(0o700)).map_err(io)?;
            sync_dir(root)?;
            openat(root, name, DIR_FLAGS, Mode::empty()).map_err(io)?
        }
        Err(Errno::ELOOP | Errno::ENOTDIR) => return Err(refuse(shown)),
        Err(e) => return Err(io(e)),
    };
    let st = fstat(&fd).map_err(io)?;
    if st.st_uid != geteuid().as_raw() {
        return Err(refuse(shown));
    }
    if st.st_mode & 0o777 != 0o700 {
        fchmod(&fd, Mode::from_bits_truncate(0o700)).map_err(io)?;
    }
    Ok(fd)
}

/// Opens (creating `0600`) a regular file in `dir` without following.
pub(crate) fn open_private_file(dir: impl AsFd, name: &str) -> Result<File, StoreError> {
    let fd = openat(
        dir,
        name,
        OFlag::O_RDWR | OFlag::O_CREAT | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
        Mode::from_bits_truncate(0o600),
    )
    .map_err(|e| match e {
        Errno::ELOOP => StoreError::InsecureStateDir(PathBuf::from(name)),
        e => io(e),
    })?;
    let f = File::from(fd);
    let st = fstat(&f).map_err(io)?;
    if !is_regular(&st) {
        return Err(StoreError::InsecureStateDir(PathBuf::from(name)));
    }
    if st.st_mode & 0o777 != 0o600 {
        fchmod(&f, Mode::from_bits_truncate(0o600)).map_err(io)?;
    }
    Ok(f)
}

/// Writes `bytes` to `dir/name` through a fresh, exclusively created
/// temporary file and an atomic rename, `0600`. Concurrent writers of the
/// same content each rename a complete copy of identical bytes. A name
/// left by an interrupted earlier process is skipped, never reused or
/// deleted.
pub(crate) fn write_atomic(
    dir: impl AsFd + Copy,
    name: &str,
    bytes: &[u8],
) -> Result<(), StoreError> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let (tmp, mut f) = loop {
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = format!(".{name}.{}.{n}.tmp", std::process::id());
        match openat(
            dir,
            tmp.as_str(),
            OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::from_bits_truncate(0o600),
        ) {
            Ok(fd) => break (tmp, File::from(fd)),
            Err(Errno::EEXIST) => continue,
            Err(e) => return Err(io(e)),
        }
    };
    let written = f
        .write_all(bytes)
        .and_then(|()| f.sync_all())
        .map_err(StoreError::from)
        .and_then(|()| renameat(dir, tmp.as_str(), dir, name).map_err(io));
    if let Err(e) = written {
        // Only the file this call created.
        let _ = unlinkat(dir, tmp.as_str(), UnlinkatFlags::NoRemoveDir);
        return Err(e);
    }
    Ok(())
}

/// Reads a regular file in `dir` without following a symlink.
pub(crate) fn read_plain(dir: impl AsFd, name: &str, shown: &Path) -> Result<Vec<u8>, StoreError> {
    let fd = openat(
        dir,
        name,
        OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC,
        Mode::empty(),
    )
    .map_err(|e| match e {
        Errno::ELOOP => StoreError::InsecureStateDir(shown.to_owned()),
        e => io(e),
    })?;
    let mut f = File::from(fd);
    if !is_regular(&fstat(&f).map_err(io)?) {
        return Err(StoreError::InsecureStateDir(shown.to_owned()));
    }
    let mut buf = Vec::new();
    f.read_to_end(&mut buf)?;
    Ok(buf)
}

/// Fsyncs a directory. Tests can make it fail (DESIGN 5.7).
pub(crate) fn sync_dir(fd: impl AsFd) -> Result<(), StoreError> {
    crate::faults::dir_fsync()?;
    nix::unistd::fsync(fd).map_err(io)
}

// ---------------------------------------------------------------------
// The database files (DESIGN 5.7, reviews P88-C8 and P89-C5).

pub(crate) const DB: &str = "desk.db";
pub(crate) const SIDE: [&str; 3] = ["-wal", "-shm", "-journal"];

/// A main or side file the desk may open: regular, the service user's,
/// no more open than `0600`, one link.
fn check_db_file(st: &FileStat, name: &str) -> Result<(), StoreError> {
    let refuse = |why: &str| StoreError::Refused(format!("{name} {why}"));
    if !is_regular(st) {
        return Err(refuse("is not a regular file"));
    }
    if st.st_uid != geteuid().as_raw() {
        return Err(refuse("is owned by another account"));
    }
    if st.st_mode & 0o777 & !0o600 != 0 {
        return Err(refuse("is more open than 0600"));
    }
    if st.st_nlink != 1 {
        return Err(refuse("has more than one link"));
    }
    Ok(())
}

/// What is on disk for `desk.db`.
pub(crate) enum DbOnDisk {
    Absent,
    /// The main file, checked, and its size.
    Present {
        size: i64,
    },
}

/// Checks the main file and its side files before any open.
pub(crate) fn inspect_files(root: impl AsFd + Copy) -> Result<DbOnDisk, StoreError> {
    let main = stat_at(root, DB)?;
    let Some(main) = main else {
        // A new database must never be paired with recovery state nobody
        // checked (review P89-C5). Any side file, of any type, refuses.
        for s in SIDE {
            let n = format!("{DB}{s}");
            if stat_at(root, &n)?.is_some() {
                return Err(StoreError::Refused(format!(
                    "{n} exists but {DB} does not; it was left untouched"
                )));
            }
        }
        return Ok(DbOnDisk::Absent);
    };
    check_db_file(&main, DB)?;
    for s in SIDE {
        let n = format!("{DB}{s}");
        if let Some(st) = stat_at(root, &n)? {
            if s == "-journal" {
                // The database runs in WAL mode: a rollback journal means
                // another program wrote to it (DESIGN 5.7).
                return Err(StoreError::Refused(format!(
                    "{n} exists: another program wrote to the database with a rollback \
                     journal, and opening it would roll back from a file nobody checked"
                )));
            }
            check_db_file(&st, &n)?;
        }
    }
    Ok(DbOnDisk::Present { size: main.st_size })
}

/// Publishes the private build `name` as `desk.db` with `linkat()`, which
/// never replaces a file, then removes the private name and fsyncs the
/// root. A file already there is left for the existing-file checks.
pub(crate) fn publish_build(root: impl AsFd + Copy, name: &str) -> Result<(), StoreError> {
    for s in SIDE {
        let n = format!("{name}{s}");
        if stat_at(root, &n)?.is_some() {
            return Err(StoreError::Refused(format!(
                "the new database left {n} behind"
            )));
        }
    }
    let f = openat(
        root,
        name,
        OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
        Mode::empty(),
    )
    .map_err(io)?;
    nix::unistd::fsync(&f).map_err(io)?;
    match linkat(root, name, root, DB, AtFlags::empty()) {
        Ok(()) | Err(Errno::EEXIST) => {}
        Err(e) => return Err(io(e)),
    }
    unlinkat(root, name, UnlinkatFlags::NoRemoveDir).map_err(io)?;
    sync_dir(root)
}

/// Removes an abandoned private build and its side files.
pub(crate) fn abandon_build(root: impl AsFd + Copy, name: &str) {
    for s in ["", "-wal", "-shm", "-journal"] {
        let _ = unlinkat(
            root,
            format!("{name}{s}").as_str(),
            UnlinkatFlags::NoRemoveDir,
        );
    }
}
