//! Product backups (DESIGN 5.7, reviews P92-C2, P93-C2 and P94).
//!
//! A backup carries `needs_adoption`, so restoring it always goes through
//! `update-desk state adopt --restored`. It is published only once that
//! flag is committed and confirmed, and what is published is the very
//! file that was checked: `linkat()` from the kept descriptor.

use std::fs::File;
use std::os::fd::{AsFd, AsRawFd, IntoRawFd};
use std::path::{Path, PathBuf};
use std::time::Duration;

use nix::errno::Errno;
use nix::fcntl::{AtFlags, OFlag, openat};
use nix::sys::stat::{Mode, fstat};
use nix::unistd::{UnlinkatFlags, linkat, unlinkat};
use rusqlite::{Connection, OpenFlags};

use crate::{Store, StoreError, faults, open_conn, random_hex, root, vfs};

/// The private name's form; files named so are not backups.
pub const PRIVATE_PREFIX: &str = ".update-desk-backup-";
pub const PRIVATE_SUFFIX: &str = ".partial";

/// Local disk filesystems: WAL needs working POSIX locks, and `fsync`
/// must reach storage.
const SUPPORTED_FS: [(i64, &str); 5] = [
    (0xEF53, "ext4"),
    (0x5846_5342, "XFS"),
    (0x9123_683E, "Btrfs"),
    (0x2FC1_2FC1, "ZFS"),
    (0xF2F5_2010, "F2FS"),
];

/// A finished backup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupReport {
    pub path: PathBuf,
    /// Private files left by earlier interrupted backups in that directory,
    /// or by interference with this one. Never removed by the desk.
    pub leftovers: Vec<String>,
    /// The inode of the checked, published file.
    pub published_inode: u64,
}

/// How a step failed.
enum Failure {
    /// Remove the private file, where possible.
    Clean(StoreError),
    /// The private name no longer names the checked file: remove nothing.
    Interference,
}

impl From<StoreError> for Failure {
    fn from(e: StoreError) -> Failure {
        Failure::Clean(e)
    }
}

impl From<rusqlite::Error> for Failure {
    fn from(e: rusqlite::Error) -> Failure {
        Failure::Clean(e.into())
    }
}

fn errno(e: Errno) -> StoreError {
    StoreError::Io(e.into())
}

fn refuse(m: impl Into<String>) -> StoreError {
    StoreError::Refused(m.into())
}

/// The private name still names the kept file, with one link.
fn still_ours(dir: impl AsFd + Copy, name: &str, kept: (u64, u64)) -> Result<(), Failure> {
    match root::stat_at(dir, name)? {
        Some(st) if (st.st_dev, st.st_ino) == kept && st.st_nlink == 1 => Ok(()),
        _ => Err(Failure::Interference),
    }
}

/// Closes `conn` with `sqlite3_close`; on a refusal both it and its name
/// stay open for the process (review P93-C1).
fn close(conn: Connection, guard: vfs::NameGuard) -> Result<(), StoreError> {
    match conn.close() {
        Ok(()) => {
            drop(guard);
            Ok(())
        }
        Err((conn, e)) => {
            std::mem::forget(conn);
            std::mem::forget(guard);
            Err(e.into())
        }
    }
}

impl Store {
    /// Writes a product backup to `dest` (DESIGN 5.7): a file that refuses
    /// to start until `update-desk state adopt --restored`. Online or
    /// offline; the store keeps working meanwhile.
    pub fn backup(&self, dest: &Path) -> Result<BackupReport, StoreError> {
        let dest = std::path::absolute(dest)?;
        let (Some(dir_path), Some(name)) =
            (dest.parent(), dest.file_name().and_then(|n| n.to_str()))
        else {
            return Err(refuse("the backup needs a file name"));
        };
        if name.starts_with(PRIVATE_PREFIX) {
            return Err(refuse("that name is reserved for unfinished backups"));
        }
        // 1. The destination: trusted, outside the state root, on a
        //    supported filesystem, with nothing at the requested name.
        let chain = root::open_dir(dir_path, root::Last::BackupDir)?;
        let dir = chain.root;
        let ours = fstat(self.shared.root()).map_err(errno)?;
        for fd in chain.ancestors.iter().chain([&dir]) {
            let st = fstat(fd).map_err(errno)?;
            if (st.st_dev, st.st_ino) == (ours.st_dev, ours.st_ino) {
                return Err(refuse(
                    "a backup cannot be written into the state directory or a directory in it",
                ));
            }
        }
        drop(chain.ancestors);
        let fs = nix::sys::statfs::fstatfs(&dir).map_err(errno)?;
        let kind = faults::filesystem_type(fs.filesystem_type().0);
        if !SUPPORTED_FS.iter().any(|(m, _)| *m == kind) {
            return Err(refuse(format!(
                "{} is on a filesystem a backup cannot rely on (type {kind:#x}); use a local \
                 disk with ext4, XFS, Btrfs, ZFS or F2FS",
                dir_path.display()
            )));
        }
        if root::stat_at(&dir, name)?.is_some() {
            return Err(refuse(format!(
                "{} exists; remove it or choose another name",
                dest.display()
            )));
        }
        let mut leftovers = Vec::new();
        {
            let mut d = nix::dir::Dir::openat(
                &dir,
                ".",
                OFlag::O_RDONLY | OFlag::O_DIRECTORY,
                Mode::empty(),
            )
            .map_err(errno)?;
            for e in d.iter() {
                let e = e.map_err(errno)?;
                if let Ok(n) = e.file_name().to_str()
                    && n.starts_with(PRIVATE_PREFIX)
                    && [
                        PRIVATE_SUFFIX,
                        ".partial-wal",
                        ".partial-shm",
                        ".partial-journal",
                    ]
                    .iter()
                    .any(|s| n.ends_with(s))
                {
                    leftovers.push(n.to_owned());
                }
            }
        }
        leftovers.sort();
        let reg = vfs::RootRegistration::new(dir.as_fd())?;
        let result = self.backup_into(&dir, &reg, name, &dest, leftovers);
        if !reg.release() {
            // A connection that failed to close still holds a name.
            let _ = dir.into_raw_fd();
        }
        result
    }

    fn backup_into(
        &self,
        dir: &std::os::fd::OwnedFd,
        reg: &vfs::RootRegistration,
        name: &str,
        dest: &Path,
        mut leftovers: Vec<String>,
    ) -> Result<BackupReport, StoreError> {
        let private = format!("{PRIVATE_PREFIX}{}{PRIVATE_SUFFIX}", random_hex(8)?);
        // 2. The private file, kept open to the end.
        let kept = File::from(
            openat(
                dir,
                private.as_str(),
                OFlag::O_RDWR
                    | OFlag::O_CREAT
                    | OFlag::O_EXCL
                    | OFlag::O_NOFOLLOW
                    | OFlag::O_CLOEXEC,
                Mode::from_bits_truncate(0o600),
            )
            .map_err(errno)?,
        );
        let st = fstat(&kept).map_err(errno)?;
        let kept_id = (st.st_dev, st.st_ino);
        let built = self.build_flagged(dir, reg, &private, &kept, kept_id, name);
        match built {
            Ok(()) => {}
            Err(Failure::Interference) => {
                return Err(refuse(format!(
                    "the unfinished backup {private} was replaced while it was checked; \
                     nothing was published and nothing was removed"
                )));
            }
            Err(Failure::Clean(e)) => {
                root::abandon_build(dir, &private);
                return Err(e);
            }
        }
        faults::failpoint("backup.after_link");
        // The private name is removed only while it still names the
        // published file.
        if still_ours_linked(dir, &private, kept_id) {
            unlinkat(dir, private.as_str(), UnlinkatFlags::NoRemoveDir).map_err(errno)?;
        } else {
            leftovers.push(private.clone());
        }
        if let Err(e) = root::sync_dir(dir) {
            return Err(refuse(format!(
                "{} was published and carries the restore flag, but its directory could not \
                 be synced ({e}); it may not survive a power loss",
                dest.display()
            )));
        }
        Ok(BackupReport {
            path: dest.to_owned(),
            leftovers,
            published_inode: kept_id.1,
        })
    }

    /// Steps 2 to 6 up to and including the link.
    fn build_flagged(
        &self,
        dir: &std::os::fd::OwnedFd,
        reg: &vfs::RootRegistration,
        private: &str,
        kept: &File,
        kept_id: (u64, u64),
        name: &str,
    ) -> Result<(), Failure> {
        // 2. Copy the database into it.
        let guard = reg.reserve(private);
        let mut dst = open_conn(reg, private, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        dst.pragma_update(None, "journal_mode", "WAL")?;
        {
            let src = self.conn();
            let b = rusqlite::backup::Backup::new(&src, &mut dst)?;
            b.run_to_completion(256, Duration::ZERO, None)?;
        }
        faults::failpoint("backup.before_flag");
        // 3. The flag, committed.
        {
            let tx = dst.transaction()?;
            tx.execute(
                "INSERT INTO meta(key, value) VALUES ('needs_adoption', '1')
                 ON CONFLICT(key) DO UPDATE SET value = '1'",
                [],
            )?;
            tx.commit()?;
        }
        // 4. Checkpoint, close, no side file, fsync the kept descriptor.
        dst.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        close(dst, guard)?;
        for s in root::SIDE {
            if root::stat_at(dir, &format!("{private}{s}"))?.is_some() {
                return Err(Failure::Clean(refuse(format!(
                    "the backup left {private}{s} behind"
                ))));
            }
        }
        faults::file_fsync()?;
        nix::unistd::fsync(kept).map_err(errno)?;
        // 5. Reopen it read-only and confirm the flag, with the name
        //    checked before and after.
        still_ours(dir, private, kept_id)?;
        {
            let guard = reg.reserve(private);
            let uri = format!("file:{}?immutable=1", reg.path(private));
            let c = Connection::open_with_flags_and_vfs(
                &uri,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
                vfs::VFS_NAME,
            )?;
            let flag: Option<String> = c
                .query_row(
                    "SELECT value FROM meta WHERE key = 'needs_adoption'",
                    [],
                    |r| r.get(0),
                )
                .ok();
            close(c, guard)?;
            if flag.as_deref() != Some("1") {
                return Err(Failure::Clean(refuse(
                    "the backup does not carry the restore flag",
                )));
            }
        }
        still_ours(dir, private, kept_id)?;
        faults::failpoint("backup.before_publication");
        // The last check just before the link.
        still_ours(dir, private, kept_id)?;
        faults::failpoint("backup.before_link");
        // 6. Publish the kept, checked file itself; never replaces.
        let from = format!("/proc/self/fd/{}", kept.as_raw_fd());
        let flags = AtFlags::AT_SYMLINK_FOLLOW;
        let linked = match faults::link(&from, dir.as_fd(), name, flags) {
            Some(e) => Err(e),
            None => linkat(nix::fcntl::AT_FDCWD, from.as_str(), dir, name, flags),
        };
        match linked {
            Ok(()) => Ok(()),
            // The checked file lost its last name: Linux will not link a
            // file with none, so a replacement after the last check
            // publishes nothing rather than another file.
            Err(Errno::ENOENT) => Err(Failure::Interference),
            Err(Errno::EEXIST) => Err(Failure::Clean(refuse(format!(
                "{name} appeared while the backup was written; nothing was replaced"
            )))),
            Err(e) => Err(Failure::Clean(refuse(format!(
                "the destination cannot hard-link the backup into place ({e}); \
                 nothing was published"
            )))),
        }
    }
}

/// After the link: the private name is a second link to the kept file.
fn still_ours_linked(dir: impl AsFd + Copy, name: &str, kept: (u64, u64)) -> bool {
    matches!(
        root::stat_at(dir, name),
        Ok(Some(st)) if (st.st_dev, st.st_ino) == kept
    )
}
