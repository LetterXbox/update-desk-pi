//! The private file store (DESIGN 6.5): one file per slot under
//! `secrets/`. The files are not encrypted.
//!
//! Every operation opens the directory with `O_DIRECTORY | O_NOFOLLOW` and
//! checks that descriptor (a directory, owned by this user, no group or
//! other bits); everything else is done relative to it, so replacing the
//! path afterwards cannot redirect a write (review P24-C5). A slot is
//! written to a temporary file (0600, `O_EXCL`, `O_NOFOLLOW`), synced, then
//! linked to its name, which refuses an existing slot, and the temporary
//! name is removed. A temporary copy that cannot be removed is reported as
//! a failure, and `delete` removes a slot's temporary copies along with it,
//! so reconciling an interrupted write leaves no plaintext behind (review
//! P24-C6).
//!
//! A store is made once, by [`FileStore::create`], which writes its
//! identity to a `store-id` marker; [`FileStore::open`] never creates
//! anything. Every operation checks the marker against the identity the
//! handle was opened with, so a directory moved away and replaced, or made
//! anew, is *unavailable*, never an empty store whose missing slots look
//! deleted (review P26-C4).

use std::fs::{DirBuilder, File};
use std::io::{ErrorKind, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use nix::errno::Errno;
use nix::fcntl::{AtFlags, OFlag};
use nix::sys::stat::{Mode, SFlag, fstat};
use nix::unistd::UnlinkatFlags;
use zeroize::Zeroizing;

use crate::{ApiKey, SecretBackend, SecretStore, SlotId, StoreError, StoreId};

pub struct FileStore {
    dir: PathBuf,
    id: StoreId,
}

/// The marker naming the store. Slots are `cred-…` and temporary copies
/// `.tmp-…`, so neither can collide with it.
const MARKER: &str = "store-id";

fn errno(e: Errno) -> StoreError {
    match e {
        Errno::ENOENT => StoreError::NotFound,
        // A symlink where a file or the directory should be, or no access.
        Errno::EACCES | Errno::EPERM | Errno::ELOOP | Errno::ENOTDIR => StoreError::Denied,
        _ => StoreError::Io,
    }
}

fn euid() -> u32 {
    nix::unistd::geteuid().as_raw()
}

/// The descriptor is ours and private, and of the expected type.
fn check(fd: &OwnedFd, kind: SFlag) -> Result<(), StoreError> {
    let st = fstat(fd).map_err(errno)?;
    let mode = st.st_mode as u32;
    if SFlag::from_bits_truncate(mode & SFlag::S_IFMT.bits()) != kind
        || st.st_uid != euid()
        || mode & 0o077 != 0
    {
        return Err(StoreError::Denied);
    }
    Ok(())
}

fn temp_prefix(slot: &SlotId) -> String {
    format!(".tmp-{}-", slot.as_str())
}

impl FileStore {
    /// Makes a new store: `dir` must not exist yet. It is created 0700
    /// with a fresh identity.
    pub fn create(dir: &Path) -> Result<FileStore, StoreError> {
        match DirBuilder::new().mode(0o700).create(dir) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::AlreadyExists => return Err(StoreError::Corrupt),
            Err(e) if e.kind() == ErrorKind::PermissionDenied => return Err(StoreError::Denied),
            Err(_) => return Err(StoreError::Io),
        }
        let fd = Self::open_dir(dir)?;
        let id = StoreId::random()?;
        Self::write_new(&fd, MARKER, id.as_str().as_bytes())?;
        Ok(FileStore {
            dir: dir.to_owned(),
            id,
        })
    }

    /// Opens the existing store at `dir`. A missing directory, or one
    /// without a marker, is `Unavailable`: it is not the store.
    pub fn open(dir: &Path) -> Result<FileStore, StoreError> {
        let fd = Self::open_dir(dir)?;
        let id = Self::read_marker(&fd)?;
        Ok(FileStore {
            dir: dir.to_owned(),
            id,
        })
    }

    fn open_dir(dir: &Path) -> Result<OwnedFd, StoreError> {
        let fd = nix::fcntl::open(
            dir,
            OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::empty(),
        )
        .map_err(|e| match e {
            // The store itself is gone (moved, unmounted): that says nothing
            // about the key, so it is never "not found" (review P25-C5).
            Errno::ENOENT => StoreError::Unavailable,
            e => errno(e),
        })?;
        check(&fd, SFlag::S_IFDIR)?;
        Ok(fd)
    }

    fn read_marker(dir: &OwnedFd) -> Result<StoreId, StoreError> {
        let fd = nix::fcntl::openat(
            dir,
            MARKER,
            OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::empty(),
        )
        .map_err(|e| match e {
            Errno::ENOENT => StoreError::Unavailable,
            e => errno(e),
        })?;
        check(&fd, SFlag::S_IFREG)?;
        let mut buf = Vec::new();
        File::from(fd)
            .take(129)
            .read_to_end(&mut buf)
            .map_err(|_| StoreError::Io)?;
        // Exactly what `create` writes (review P27-C3).
        std::str::from_utf8(&buf)
            .ok()
            .filter(|t| {
                t.strip_prefix("store-").is_some_and(|hex| {
                    hex.len() == 32
                        && hex
                            .bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                })
            })
            .and_then(StoreId::parse)
            .ok_or(StoreError::Corrupt)
    }

    /// The checked directory descriptor every operation works through, of
    /// this store and no other.
    fn dir_fd(&self) -> Result<OwnedFd, StoreError> {
        let fd = Self::open_dir(&self.dir)?;
        match Self::read_marker(&fd) {
            Ok(id) if id == self.id => Ok(fd),
            Ok(_) => Err(StoreError::Unavailable),
            Err(e) => Err(e),
        }
    }

    /// Writes a new file `name` in `dir` (0600) through a synced temporary
    /// copy linked into place, which refuses an existing name. The
    /// temporary name must go whatever happened; if it cannot, the write is
    /// not reported as done.
    fn write_new(dir: &OwnedFd, name: &str, bytes: &[u8]) -> Result<(), StoreError> {
        let mut rnd = [0u8; 8];
        getrandom::fill(&mut rnd).map_err(|_| StoreError::Io)?;
        let tmp = format!(
            ".tmp-{name}-{}",
            rnd.iter().map(|b| format!("{b:02x}")).collect::<String>()
        );
        let fd = nix::fcntl::openat(
            dir,
            tmp.as_str(),
            OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::from_bits_truncate(0o600),
        )
        .map_err(errno)?;
        let written = (|| {
            let mut f = File::from(fd);
            f.write_all(bytes).map_err(|_| StoreError::Io)?;
            f.sync_all().map_err(|_| StoreError::Io)?;
            // Linking refuses an existing name: a slot is never overwritten.
            nix::unistd::linkat(dir, tmp.as_str(), dir, name, AtFlags::empty()).map_err(|e| match e
            {
                Errno::EEXIST => StoreError::Corrupt,
                e => errno(e),
            })
        })();
        let cleaned = Self::unlink(dir, &tmp);
        written?;
        cleaned?;
        nix::unistd::fsync(dir).map_err(errno)
    }

    /// Removes `name` in `dir`; `Ok(false)` if it was not there.
    fn unlink(dir: &OwnedFd, name: &str) -> Result<bool, StoreError> {
        match nix::unistd::unlinkat(dir, name, UnlinkatFlags::NoRemoveDir) {
            Ok(()) => Ok(true),
            Err(Errno::ENOENT) => Ok(false),
            Err(e) => Err(errno(e)),
        }
    }

    /// The names of `slot`'s temporary copies in `dir`.
    fn temps(dir: &OwnedFd, slot: &SlotId) -> Result<Vec<String>, StoreError> {
        let prefix = temp_prefix(slot);
        let dup = dir.try_clone().map_err(|_| StoreError::Io)?;
        let mut d = nix::dir::Dir::from_fd(dup).map_err(errno)?;
        let mut out = Vec::new();
        for entry in d.iter() {
            let entry = entry.map_err(errno)?;
            if let Ok(name) = entry.file_name().to_str()
                && name.starts_with(&prefix)
            {
                out.push(name.to_owned());
            }
        }
        Ok(out)
    }
}

impl SecretStore for FileStore {
    fn backend(&self) -> SecretBackend {
        SecretBackend::PrivateFile
    }

    fn store_id(&self) -> StoreId {
        self.id.clone()
    }

    fn put(&self, slot: &SlotId, value: &ApiKey) -> Result<(), StoreError> {
        let dir = self.dir_fd()?;
        Self::write_new(&dir, slot.as_str(), value.plain_for_store().as_bytes())
    }

    fn get(&self, slot: &SlotId) -> Result<ApiKey, StoreError> {
        let dir = self.dir_fd()?;
        let fd = nix::fcntl::openat(
            &dir,
            slot.as_str(),
            OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::empty(),
        )
        .map_err(errno)?;
        // Refused, not read, if anyone else could have read or changed it.
        check(&fd, SFlag::S_IFREG)?;
        let mut buf = Zeroizing::new(Vec::new());
        File::from(fd)
            .take(4096)
            .read_to_end(&mut buf)
            .map_err(|_| StoreError::Io)?;
        let plain = std::str::from_utf8(&buf).map_err(|_| StoreError::Corrupt)?;
        let key = crate::normalize_key_input(plain).map_err(|_| StoreError::Corrupt)?;
        if key.plain_for_store().len() != plain.len() {
            // Stored keys are already normalized.
            return Err(StoreError::Corrupt);
        }
        Ok(key)
    }

    /// Removes the slot and any temporary copy of it. `NotFound` only when
    /// neither existed.
    fn delete(&self, slot: &SlotId) -> Result<(), StoreError> {
        let dir = self.dir_fd()?;
        let mut removed = Self::unlink(&dir, slot.as_str())?;
        for t in Self::temps(&dir, slot)? {
            removed |= Self::unlink(&dir, &t)?;
        }
        nix::unistd::fsync(&dir).map_err(errno)?;
        if removed {
            Ok(())
        } else {
            Err(StoreError::NotFound)
        }
    }
}
