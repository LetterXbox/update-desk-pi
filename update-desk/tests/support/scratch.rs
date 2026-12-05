//! Scratch space for the namespace tests (test hygiene; PLAN Task 28c
//! Part D), included by path like `skip.rs`:
//! `#[path = "<to update-desk>/tests/support/scratch.rs"] mod scratch;`.
//!
//! A test process's synthetic roots and its once-per-process copies (the
//! wrapper, the tools) live in one **session** directory under a fixed
//! base (`CARGO_TARGET_TMPDIR/<name>`), never in the system's temporary
//! directory. The session holds an exclusive lock on its `lock` file.
//!
//! **Every consumer holds it** (reviews P296-C3, P300). A `flock` belongs
//! to the open file description, and lasts while any descriptor of it is
//! open in any process. The session keeps one descriptor of its locked
//! file that is not close-on-exec, so every process the test process
//! starts (a namespace launcher, `unshare`, `bwrap` and its child, a
//! `chroot`, the wrapper and the stubs it runs, from the moment of the
//! `exec`) inherits it and holds the lock with it, until the last of them
//! ends, however the test process itself ends (a pass, a failure, an
//! abort, a kill). None of them closes descriptors it did not open. Each
//! new session first removes, under the base's lock, every session whose
//! lock it can take, which then means that no process holds it; its own is
//! made under the same lock, so no session is seen half made. Anything it
//! cannot establish keeps a session: a lock it cannot open or test, or a
//! session without a lock file that is not empty. So what a run leaves is
//! removed by a later one, once its last consumer is gone.
//!
//! **Scope:** this is test hygiene among cooperating processes, not a
//! defence: a consumer that closed the inherited descriptor itself, or a
//! process started some other way than as the test process's descendant,
//! is not covered.
//!
//! A tree is removed by [`remove_tree`], which also removes what a test
//! made unremovable by its modes (a directory without write or search
//! permission): every directory in it is first opened to its owner.
//! Ownership cannot stand in the way: in the user namespaces these tests
//! use, everything made inside belongs to the test's own account.

use std::fs::{File, Permissions, TryLockError};
use std::io::ErrorKind;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};

/// One test process's directory under a base, locked while it lives.
pub struct Session {
    dir: PathBuf,
    _lock: File,
    /// The locked file's descriptor that every child inherits.
    _inherited: Option<OwnedFd>,
    /// Sessions of earlier processes found under the base, and removed.
    pub swept: usize,
    /// Entries those sessions still held (bar their copies and lock): what
    /// their processes did not remove.
    pub left: usize,
    /// Sessions some process still holds (a test process, or a child of
    /// one that is gone), kept.
    pub live: usize,
    /// Sessions whose state could not be established, kept.
    pub kept: usize,
}

impl Session {
    /// Removes the sessions no process holds from `base`, then makes and
    /// locks this process's own, whose descriptor every child inherits.
    pub fn new(base: &Path) -> Session {
        Session::make(base, true)
    }

    /// [`Session::new`], but a session no child inherits: for a test that
    /// only observes a sweep, so that a child another test starts at the
    /// same time does not hold it.
    pub fn uninherited(base: &Path) -> Session {
        Session::make(base, false)
    }

    fn make(base: &Path, inherit: bool) -> Session {
        std::fs::create_dir_all(base).unwrap();
        // Sweeping and making a session are one step under the base's lock.
        let guard = File::create(base.join(".lock")).unwrap();
        guard.lock().unwrap();
        let (mut swept, mut left, mut live, mut kept) = (0, 0, 0, 0);
        for e in std::fs::read_dir(base).unwrap() {
            let e = e.unwrap();
            if !e.file_type().unwrap().is_dir() {
                continue;
            }
            let dir = e.path();
            // A lock that can be taken is held by no process. A session's
            // lock file is made before anything is put in it (under the
            // base's lock), so a session without one is removed only while
            // it is empty (its maker stopped in between).
            match File::open(dir.join("lock")).map(|f| (f.try_lock(), f)) {
                Ok((Ok(()), _held)) => {}
                Ok((Err(TryLockError::WouldBlock), _)) => {
                    live += 1;
                    continue;
                }
                Err(e)
                    if e.kind() == ErrorKind::NotFound
                        && std::fs::read_dir(&dir).is_ok_and(|mut d| d.next().is_none()) => {}
                Ok((Err(TryLockError::Error(_)), _)) | Err(_) => {
                    kept += 1;
                    continue;
                }
            }
            left += std::fs::read_dir(&dir)
                .map(|d| {
                    d.flatten()
                        .filter(|e| {
                            !matches!(e.file_name().to_str(), Some("lock" | "bin" | "tools"))
                        })
                        .count()
                })
                .unwrap_or(0);
            remove_tree(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
            swept += 1;
        }
        let dir = tempfile::Builder::new()
            .prefix("s")
            .tempdir_in(base)
            .unwrap()
            .keep();
        std::fs::set_permissions(&dir, Permissions::from_mode(0o755)).unwrap();
        let lock = File::create(dir.join("lock")).unwrap();
        lock.lock().unwrap();
        // `dup` makes a descriptor without close-on-exec.
        let inherited = inherit.then(|| rustix::io::dup(&lock).unwrap());
        drop(guard);
        Session {
            dir,
            _lock: lock,
            _inherited: inherited,
            swept,
            left,
            live,
            kept,
        }
    }

    /// The session's directory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

/// A Unix socket bound at `path`, through the short name
/// `/proc/self/fd/<its directory>/<name>` (review P296-C1): a socket's name
/// is limited to 107 bytes, and the full path of a fixture under a long
/// target directory can be longer. The process's working directory is
/// not changed.
pub fn bind_socket(path: &Path) -> UnixListener {
    let dir = File::open(path.parent().unwrap()).unwrap();
    let name = path.file_name().unwrap().to_str().unwrap();
    UnixListener::bind(format!("/proc/self/fd/{}/{name}", dir.as_raw_fd()))
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Removes the tree at `p` (nothing to remove is success), opening every
/// directory in it to its owner first if the plain removal fails; then
/// the plain removal's error is given back, for the record.
pub fn remove_tree(p: &Path) -> std::io::Result<Option<std::io::Error>> {
    match std::fs::remove_dir_all(p) {
        Err(first) if first.kind() != ErrorKind::NotFound => {
            open_up(p);
            match std::fs::remove_dir_all(p) {
                Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
                _ => Ok(Some(first)),
            }
        }
        _ => Ok(None),
    }
}

/// Gives every directory under `p` (not following links) its owner's
/// read, write and search permission.
fn open_up(p: &Path) {
    let Ok(m) = std::fs::symlink_metadata(p) else {
        return;
    };
    if !m.is_dir() {
        return;
    }
    let _ = std::fs::set_permissions(p, Permissions::from_mode(m.permissions().mode() | 0o700));
    if let Ok(d) = std::fs::read_dir(p) {
        for e in d.flatten() {
            open_up(&e.path());
        }
    }
}
