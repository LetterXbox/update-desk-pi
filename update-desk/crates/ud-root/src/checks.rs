//! Ownership checks on every fixed path the wrapper trusts (DESIGN 14.4
//! §2): the path and every directory above it must be owned by root and
//! not writable by group or others, and none may be a symbolic link. A
//! directory owned by another user, such as a bind mount of another
//! namespace's files (seen as the overflow uid), is refused like any other.
//!
//! The wrapper itself needs no capability for what it does here: it reads
//! files root owns and creates files in a root-owned directory.
//!
//! The files it reads are opened with `O_NOFOLLOW` and checked again
//! through the opened descriptor. The executables are checked by path and
//! then run by path: between the two, only root could replace one, since
//! every directory above it is root's and not writable by anyone else
//! (**honest limit**, review P145-C7).

use std::fs::{File, Metadata, OpenOptions};
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

use ud_root_proto::Refusal;

use crate::Fail;

/// What the path itself must be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Want {
    /// A regular file with an execute bit.
    Executable,
    /// A regular file, mode exactly 0600.
    SecretFile,
    /// A directory no one but root can enter: mode 0700 or narrower.
    PrivateDir,
    /// A regular file no group or other can write: a downloaded package
    /// the unit check reads (PLAN Task 27 Part C1).
    PackageFile,
    /// P177-C1: fixed empty npm configuration, checked like a package file.
    EmptyFile,
    /// A directory no group or other can write: dpkg's trigger interest
    /// database (review P163-C1).
    RootDir,
}

fn unsafe_dir(m: &Metadata) -> bool {
    !m.file_type().is_dir() || m.uid() != 0 || m.mode() & 0o022 != 0
}

/// Checks `path` and its ancestors; `refusal` names the failure.
pub(crate) fn trusted(path: &str, want: Want, refusal: Refusal) -> Result<(), Fail> {
    let p = Path::new(path);
    let plain = p.is_absolute()
        && p.components()
            .all(|c| matches!(c, Component::RootDir | Component::Normal(_)));
    if !plain {
        return Err(Fail::at(refusal, path));
    }
    let mut at = PathBuf::from("/");
    let mut parts: Vec<_> = p.components().skip(1).collect();
    parts.pop();
    let lstat = |q: &Path| std::fs::symlink_metadata(q);
    match lstat(&at) {
        Ok(m) if !unsafe_dir(&m) => {}
        _ => return Err(Fail::at(refusal, "/")),
    }
    for c in parts {
        at.push(c);
        match lstat(&at) {
            Ok(m) if !unsafe_dir(&m) => {}
            _ => return Err(Fail::at(refusal, &at.to_string_lossy())),
        }
    }
    let m = lstat(p).map_err(|_| Fail::at(refusal, path))?;
    let ft = m.file_type();
    let mode = m.mode() & 0o7777;
    let ok = m.uid() == 0
        && match want {
            Want::Executable => ft.is_file() && mode & 0o022 == 0 && mode & 0o111 != 0,
            Want::SecretFile => ft.is_file() && mode == 0o600,
            Want::PrivateDir => ft.is_dir() && mode & 0o077 == 0,
            Want::PackageFile => ft.is_file() && mode & 0o022 == 0,
            Want::EmptyFile => ft.is_file() && mode & 0o022 == 0 && m.len() == 0,
            Want::RootDir => ft.is_dir() && mode & 0o022 == 0,
        }
        && !ft.is_symlink()
        && !ft.is_fifo();
    if ok {
        Ok(())
    } else {
        Err(Fail::at(refusal, path))
    }
}

/// Opens `path` for reading without following a final symbolic link and
/// without blocking on a FIFO, and refuses anything but a regular file,
/// judged from the opened descriptor (review P145-C7).
pub(crate) fn open_regular(path: &str) -> std::io::Result<File> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if f.metadata()?.file_type().is_file() {
        Ok(f)
    } else {
        Err(std::io::Error::other("not a regular file"))
    }
}

/// Syncs the directory `path`, so the entries made, renamed or removed in
/// it are durable: every writer of the wrapper's state does this after
/// changing a directory (the request files, the saved store, the backup
/// tree).
pub(crate) fn sync_dir(path: &str) -> std::io::Result<()> {
    File::open(path)?.sync_all()
}

/// At most `cap` bytes of `f`; `None` if it holds more.
pub(crate) fn read_capped(f: File, cap: u64) -> std::io::Result<Option<Vec<u8>>> {
    use std::io::Read;
    let mut out = Vec::new();
    f.take(cap + 1).read_to_end(&mut out)?;
    Ok((out.len() as u64 <= cap).then_some(out))
}

/// Reads a small secret file that [`trusted`] has checked by path, and
/// checks it again through the descriptor actually read: a regular file
/// owned by root, mode exactly 0600.
pub(crate) fn read_secret(path: &str, cap: u64, refusal: Refusal) -> Result<Vec<u8>, Fail> {
    let fail = || Fail::at(refusal, path);
    let f = open_regular(path).map_err(|_| fail())?;
    let m = f.metadata().map_err(|_| fail())?;
    if m.uid() != 0 || m.mode() & 0o7777 != 0o600 {
        return Err(fail());
    }
    read_capped(f, cap).map_err(|_| fail())?.ok_or_else(fail)
}
