//! dpkg's frontend lock, for the dpkg runs the wrapper makes itself
//! (review P164-C2; DESIGN 14.4 *As built (Part C2a)*, *dpkg's frontend
//! lock*).
//!
//! dpkg's frontend protocol (`/usr/share/doc/dpkg/spec/frontend-api.txt`):
//! a frontend first takes the frontend lock `<admindir>/lock-frontend`,
//! then the database lock `<admindir>/lock`, both as `fcntl(2)` record
//! locks on the whole file (start 0, length 0, `SEEK_SET`); when it runs
//! dpkg, it sets `DPKG_FRONTEND_LOCKED` in dpkg's environment (so dpkg does
//! not take the frontend lock itself) and releases the database lock, which
//! dpkg takes. No other frontend following the protocol (apt, dpkg run by
//! hand, another `ud-root`) can then change dpkg's database while the
//! frontend lock is held.
//!
//! [`Frontend::take`] does exactly that, non-blocking: a lock held by
//! another process is `apt_locked`, naming the lock file, at once (C2a's
//! fail-fast rule). The database lock is taken to confirm that no
//! non-frontend dpkg user holds it, and released at once. The guard holds
//! the frontend lock until it is dropped; `step::run_dpkg` takes it as a
//! proof, so no dpkg that writes (`--configure`, `--triggers-only`) can be
//! run without it. The read-only calls (`dpkg --audit`, `dpkg
//! --compare-versions`, `dpkg-query`) take no lock and need none.
//!
//! **Released at once** (**designer's call**): the protocol has a
//! frontend hold the database lock until it invokes dpkg; we hold it only
//! to confirm it is free, then release it, and run dpkg possibly several
//! times under the frontend lock alone. A process that takes the database
//! lock without the frontend lock could slip in between; every dpkg since
//! the frontend lock was introduced (1.19.1), apt since 1.7 and the tools
//! built on them take the frontend lock first, so on Debian 13 that is
//! only a program ignoring the protocol, the residual DESIGN 14.4 states.
//! Should one hold the database lock when dpkg starts, dpkg fails, which
//! is `apt_locked`.
//!
//! A record lock belongs to the process, not the descriptor: closing any
//! descriptor of the file releases it, so nothing else in the wrapper
//! opens `lock-frontend`; and a child does not inherit it, so the dpkg the
//! wrapper starts runs under the wrapper's lock, told so by
//! `DPKG_FRONTEND_LOCKED`. `fcntl` itself comes from `nix`, so the wrapper
//! still has no `unsafe` code (**designer's call**).

use std::fs::{File, OpenOptions};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

use nix::errno::Errno;
use nix::fcntl::{FcntlArg, fcntl};
use ud_root_proto::Refusal;

use crate::Fail;
use crate::checks::{self, Want};

/// dpkg's administrative directory.
pub(crate) const ADMINDIR: &str = "/var/lib/dpkg";
/// The frontend lock.
pub(crate) const LOCK_FRONTEND: &str = "/var/lib/dpkg/lock-frontend";
/// The database lock.
pub(crate) const LOCK_DATABASE: &str = "/var/lib/dpkg/lock";
/// What dpkg is told when it runs under our frontend lock.
pub(crate) const LOCKED_ENV: (&str, &str) = ("DPKG_FRONTEND_LOCKED", "1");

/// The frontend lock, held until dropped.
pub(crate) struct Frontend {
    _file: File,
}

/// Opens a lock file for writing (a write lock needs it), creating it as
/// dpkg would if it is missing (mode 0640), without following a link or
/// blocking; it must be a regular file owned by root (**designer's call**:
/// its mode is not checked, since a lock file holds nothing, and another
/// process able to lock it can only make us refuse).
fn open(path: &str) -> Result<File, Fail> {
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o640)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| {
            if e.raw_os_error() == Some(libc::ELOOP) {
                Fail::at(Refusal::InsecurePath, path)
            } else {
                Fail::at(Refusal::Io, path)
            }
        })?;
    let m = f.metadata().map_err(|_| Fail::at(Refusal::Io, path))?;
    if !m.file_type().is_file() || m.uid() != 0 {
        return Err(Fail::at(Refusal::InsecurePath, path));
    }
    Ok(f)
}

/// A write lock on the whole of `f`, not waiting: held elsewhere is
/// `apt_locked`, naming `path`.
fn lock(f: &File, path: &str) -> Result<(), Fail> {
    let whole = libc::flock {
        l_type: libc::F_WRLCK as libc::c_short,
        l_whence: libc::SEEK_SET as libc::c_short,
        l_start: 0,
        l_len: 0,
        l_pid: 0,
    };
    match fcntl(f, FcntlArg::F_SETLK(&whole)) {
        Ok(_) => Ok(()),
        Err(Errno::EACCES | Errno::EAGAIN) => Err(Fail::at(Refusal::AptLocked, path)),
        Err(_) => Err(Fail::at(Refusal::Io, path)),
    }
}

impl Frontend {
    /// The protocol's first half: the frontend lock, then the database
    /// lock, confirmed and released. dpkg's directory must be root's and
    /// writable by no one else, under root-owned directories.
    pub(crate) fn take() -> Result<Frontend, Fail> {
        checks::trusted(ADMINDIR, Want::RootDir, Refusal::InsecurePath)?;
        let file = open(LOCK_FRONTEND)?;
        lock(&file, LOCK_FRONTEND)?;
        let database = open(LOCK_DATABASE)?;
        lock(&database, LOCK_DATABASE)?;
        // Released: dpkg takes it itself.
        drop(database);
        Ok(Frontend { _file: file })
    }
}

/// Review P329-4: the process that holds the frontend lock, asked of the
/// kernel (`F_GETLK`), not of `/proc`; `None` when it is free. Only for a
/// process that holds no lock of its own on the file (apt's hooks): opening
/// and closing the file here would release one ([`Frontend`]).
fn holder() -> Result<Option<i32>, Fail> {
    checks::trusted(ADMINDIR, Want::RootDir, Refusal::InsecurePath)?;
    let f = open(LOCK_FRONTEND)?;
    let mut probe = libc::flock {
        l_type: libc::F_WRLCK as libc::c_short,
        l_whence: libc::SEEK_SET as libc::c_short,
        l_start: 0,
        l_len: 0,
        l_pid: 0,
    };
    fcntl(&f, FcntlArg::F_GETLK(&mut probe)).map_err(|_| Fail::at(Refusal::Io, LOCK_FRONTEND))?;
    Ok((probe.l_type != libc::F_UNLCK as libc::c_short).then_some(probe.l_pid))
}

/// Review P329-4: from one of apt's hooks of request `id`, that dpkg's
/// frontend lock is held, and by that request's own `apt-get` (its pid as
/// the step recorded it when it started apt): `lock_not_held`, naming the
/// lock file, otherwise. A host setting that turned apt's locking off, or
/// any other holder, fails closed before dpkg runs.
pub(crate) fn held_by_request(id: &str) -> Result<(), (Fail, Option<String>)> {
    let not = || (Fail::at(Refusal::LockNotHeld, LOCK_FRONTEND), None);
    // The step records apt's pid right after starting it; a hook that ran
    // before the record landed waits for it a little (**designer's call**:
    // 2 seconds, far more than the step needs, far less than apt takes to
    // reach a hook on a real host).
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let apt = loop {
        match crate::state::read_apt_pid(id) {
            Some(p) => break p,
            None if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            None => return Err(not()),
        }
    };
    match holder() {
        Ok(Some(pid)) if u32::try_from(pid).ok() == Some(apt) => Ok(()),
        _ => Err(not()),
    }
}
