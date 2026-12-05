//! The desk's own store of user-level backups (DESIGN 14.5 *Backups*:
//! "streamed over SSH into the desk's own state directory (owner-only,
//! 0700), with the same manifest"; *As built (PLAN Task 28 Part B2)*).
//!
//! **Layout** (**designer's calls**, as the wrapper's on the host):
//! `<state>/user-backups/<item>/<run>/`, `<item>` the hex of the item's
//! stable key, `<run>` the run id, each directory the desk's own, mode
//! 0700, opened from the one above without following a link. In a run's
//! directory:
//! - `<sha256>.file`, each regular file's bytes once per content (0600),
//!   written to a private temporary name while hashed, synced, then
//!   renamed into place, the directory synced;
//! - `manifest.json`, the run's [`Manifest`], written last, whole (a
//!   temporary file, synced, renamed, the directory synced): its SHA-256 is
//!   the run's covered set's `manifest_sha256`;
//! - `restore.json`, the run's [`Record`]: each sibling a restore made or
//!   left on the host, by inode, and the one rename in flight, journalled
//!   (synced) before the request that makes it is sent. It is the dispatch
//!   journal of those renames, kept on the desk (P205's direction) because
//!   the account could alter a record kept on the host.
//!
//! Every function works through descriptors beneath the directory the
//! store holds (`ud_store::Store::user_backups`), and refuses
//! anything there that is not the desk's own directory or regular file.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};

use rustix::fs::{self as rfs, AtFlags, Mode, OFlags};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use ud_root_proto::grammar::{ITEM_KEY_PREFIX, item_key_ok, sha256_ok};

use crate::proto::{
    How, Ident, KeptPath, MAX_BACKUP_BYTES, hex, paths_valid, run_ok, stored_bytes, total_bytes,
};

/// The manifest's name in a run's directory.
pub const MANIFEST: &str = "manifest.json";
/// The restore record's name.
pub const RECORD: &str = "restore.json";
/// The manifest's bound (the wrapper's: 48 MiB).
pub const MAX_MANIFEST_BYTES: u64 = 48 << 20;
/// The record's bound (**designer's call**): a sibling per path at most.
pub const MAX_RECORD_BYTES: u64 = 1 << 20;
/// The runs kept per item (14.5 *Backups*: the last 3).
pub const KEEP_RUNS: usize = 3;

/// Why the desk's store refused, with the path it is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeskError(pub String);

impl std::fmt::Display for DeskError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DeskError {}

fn err(what: &str, shown: &str) -> DeskError {
    DeskError(format!("{what}: {shown}"))
}

/// One run's user-level backup, as the desk keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// 1.
    pub format: u32,
    pub item_key: String,
    pub run_id: String,
    /// The account the paths were read as (the item's).
    pub account: String,
    /// When the desk wrote it (its clock, RFC 3339): which runs are the
    /// item's last 3.
    pub created_at: String,
    pub paths: Vec<KeptPath>,
}

impl Manifest {
    /// In its bounds: format 1, the key and run in their grammars, the
    /// paths as a backup records them, at most 2 GiB of files counted each
    /// time they occur (review P219-C5: what a restore stages, not only
    /// what the store keeps once).
    pub fn valid(&self) -> bool {
        self.format == 1
            && item_key_ok(&self.item_key)
            && run_ok(&self.run_id)
            && !self.account.is_empty()
            && self.account.len() <= 32
            && paths_valid(&self.paths, &self.run_id)
            && total_bytes(&self.paths).is_some_and(|b| b <= MAX_BACKUP_BYTES)
            && stored_bytes(&self.paths).is_some_and(|b| b <= MAX_BACKUP_BYTES)
    }

    /// Whether `path` is one of its paths.
    pub fn has(&self, path: &str) -> bool {
        self.paths.iter().any(|k| k.path == path)
    }
}

/// What a sibling on the host is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// A copy a `stage` built, not yet renamed in.
    Copy,
    /// The entry a rename set aside, kept until the item ends.
    Replaced,
}

/// A sibling the record accounts for: by name alone (`ident` none: a copy
/// whose `stage` was sent but not answered) or by inode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sibling {
    pub role: Role,
    pub ident: Option<Ident>,
}

/// The one rename in flight, journalled before its request is sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pending {
    pub path: String,
    pub how: How,
    pub copy: Option<Ident>,
    pub planned: Option<Ident>,
    /// The rename left something else than planned: every later restore
    /// and discard of the run refuses until the owner has dealt with it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub uncertain: bool,
}

/// A run's restore record (see the module).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    #[serde(default)]
    pub siblings: BTreeMap<String, Sibling>,
    #[serde(default)]
    pub pending: Option<Pending>,
}

impl Pending {
    /// The rename's shape: an exchange names the copy and the entry it
    /// replaces, a put the copy alone, a removal the entry alone.
    pub fn shaped(&self) -> bool {
        match self.how {
            How::Exchange => self.copy.is_some() && self.planned.is_some(),
            How::Put => self.copy.is_some() && self.planned.is_none(),
            How::Remove => self.copy.is_none() && self.planned.is_some(),
        }
    }
}

impl Record {
    /// Whether every path it names is one of `m`'s and its rename in
    /// flight is shaped (review P219-C6): checked before anything it
    /// names is sent to the host, so a record never directs a request
    /// beyond the manifest's paths. A sibling set aside is named by inode.
    pub fn fits(&self, m: &Manifest) -> bool {
        self.siblings
            .iter()
            .all(|(p, s)| m.has(p) && (s.role == Role::Copy || s.ident.is_some()))
            && self
                .pending
                .as_ref()
                .is_none_or(|p| m.has(&p.path) && p.shaped())
    }
}

/// The directory name of `item_key` (its hex), if it is one.
pub fn key_dir(item_key: &str) -> Option<&str> {
    item_key_ok(item_key)
        .then(|| item_key.strip_prefix(ITEM_KEY_PREFIX))
        .flatten()
}

const DIR_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

fn euid() -> u32 {
    nix::unistd::geteuid().as_raw()
}

/// `name` in `dir`, a directory of the desk's own, mode 0700, made if
/// missing and `create`; `None` if missing otherwise.
fn own_dir(
    dir: BorrowedFd<'_>,
    name: &str,
    shown: &str,
    create: bool,
) -> Result<Option<OwnedFd>, DeskError> {
    let fd = match rfs::openat(dir, name, DIR_FLAGS, Mode::empty()) {
        Ok(fd) => fd,
        Err(Errno::NOENT) if create => {
            rfs::mkdirat(dir, name, Mode::from_bits_truncate(0o700))
                .map_err(|e| err(&format!("cannot make the directory ({e})"), shown))?;
            rfs::fsync(dir).map_err(|_| err("cannot sync the directory above", shown))?;
            rfs::openat(dir, name, DIR_FLAGS, Mode::empty())
                .map_err(|_| err("cannot open the directory", shown))?
        }
        Err(Errno::NOENT) => return Ok(None),
        Err(_) => return Err(err("not a directory of the desk's own", shown)),
    };
    let st = rfs::fstat(&fd).map_err(|_| err("cannot read", shown))?;
    if st.st_uid != euid() {
        return Err(err("not the desk's own", shown));
    }
    if st.st_mode & 0o777 != 0o700 {
        rfs::fchmod(&fd, Mode::from_bits_truncate(0o700))
            .map_err(|_| err("cannot make private", shown))?;
    }
    Ok(Some(fd))
}

/// The names in `fd`, `.` and `..` left out.
fn names(fd: BorrowedFd<'_>, shown: &str) -> Result<Vec<String>, DeskError> {
    let mut out = Vec::new();
    for e in rfs::Dir::read_from(fd).map_err(|_| err("cannot list", shown))? {
        let e = e.map_err(|_| err("cannot list", shown))?;
        let raw = e.file_name().to_bytes();
        if raw == b"." || raw == b".." {
            continue;
        }
        out.push(
            std::str::from_utf8(raw)
                .map_err(|_| err("a name that is not UTF-8 in", shown))?
                .to_owned(),
        );
    }
    out.sort();
    Ok(out)
}

/// A regular file of the desk's own in `dir`, opened without following;
/// `None` if there is none.
fn open_own_file(dir: BorrowedFd<'_>, name: &str, shown: &str) -> Result<Option<File>, DeskError> {
    let fd = match rfs::openat(
        dir,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => fd,
        Err(Errno::NOENT) => return Ok(None),
        Err(_) => return Err(err("not a file of the desk's own", shown)),
    };
    let st = rfs::fstat(&fd).map_err(|_| err("cannot read", shown))?;
    if st.st_mode & 0o170_000 != 0o100_000 || st.st_uid != euid() {
        return Err(err("not a file of the desk's own", shown));
    }
    Ok(Some(File::from(fd)))
}

/// A file of at most `max` bytes, whole.
fn read_capped(f: File, max: u64, shown: &str) -> Result<Vec<u8>, DeskError> {
    let mut buf = Vec::new();
    f.take(max + 1)
        .read_to_end(&mut buf)
        .map_err(|_| err("cannot read", shown))?;
    if buf.len() as u64 > max {
        return Err(err("larger than its bound", shown));
    }
    Ok(buf)
}

/// A private temporary name in a run's directory, never reused.
fn temp_name(what: &str) -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!(".{what}.{}.{n}.tmp", std::process::id())
}

/// A new private file in `dir`, made `O_EXCL`, mode 0600.
fn create_temp(dir: BorrowedFd<'_>, what: &str, shown: &str) -> Result<(String, File), DeskError> {
    let name = temp_name(what);
    let fd = rfs::openat(
        dir,
        name.as_str(),
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_bits_truncate(0o600),
    )
    .map_err(|_| err("cannot write in", shown))?;
    Ok((name, File::from(fd)))
}

/// One run's directory in the desk's store.
pub struct RunDir {
    fd: OwnedFd,
    /// Shown in messages: `user-backups/<item>/<run>`.
    pub shown: String,
}

/// A regular file's bytes on their way into a run's directory: hashed as
/// they are written to a private temporary file, then kept as
/// `<sha256>.file` ([`RunDir::keep`]).
pub struct Incoming {
    name: String,
    file: File,
    hash: Sha256,
    size: u64,
}

impl Incoming {
    pub fn write(&mut self, b: &[u8]) -> Result<(), DeskError> {
        self.file
            .write_all(b)
            .map_err(|_| DeskError("cannot write a kept file".into()))?;
        self.hash.update(b);
        self.size += b.len() as u64;
        Ok(())
    }

    pub fn size(&self) -> u64 {
        self.size
    }
}

impl RunDir {
    /// A new run directory for `item_key` and `run` beneath `base` (the
    /// store's `user-backups`): its item directory made if missing, the
    /// run's made fresh (one there already is refused).
    pub fn create(base: BorrowedFd<'_>, item_key: &str, run: &str) -> Result<RunDir, DeskError> {
        let (key, shown) = Self::names(item_key, run)?;
        let item = own_dir(base, key, &format!("user-backups/{key}"), true)?
            .ok_or_else(|| err("cannot make", &shown))?;
        match rfs::mkdirat(&item, run, Mode::from_bits_truncate(0o700)) {
            Ok(()) => {}
            Err(Errno::EXIST) => return Err(err("a backup of this run is already kept", &shown)),
            Err(e) => return Err(err(&format!("cannot make the directory ({e})"), &shown)),
        }
        rfs::fsync(&item).map_err(|_| err("cannot sync", &shown))?;
        let fd =
            own_dir(item.as_fd(), run, &shown, false)?.ok_or_else(|| err("cannot open", &shown))?;
        Ok(RunDir { fd, shown })
    }

    /// The run directory of `item_key` and `run`, if the desk keeps one.
    pub fn open(
        base: BorrowedFd<'_>,
        item_key: &str,
        run: &str,
    ) -> Result<Option<RunDir>, DeskError> {
        let (key, shown) = Self::names(item_key, run)?;
        let Some(item) = own_dir(base, key, &format!("user-backups/{key}"), false)? else {
            return Ok(None);
        };
        Ok(own_dir(item.as_fd(), run, &shown, false)?.map(|fd| RunDir { fd, shown }))
    }

    fn names<'k>(item_key: &'k str, run: &str) -> Result<(&'k str, String), DeskError> {
        let key = key_dir(item_key).ok_or_else(|| DeskError("not an item key".into()))?;
        if !run_ok(run) {
            return Err(DeskError("not a run id".into()));
        }
        Ok((key, format!("user-backups/{key}/{run}")))
    }

    /// A file's bytes arriving.
    pub fn incoming(&self) -> Result<Incoming, DeskError> {
        let (name, file) = create_temp(self.fd.as_fd(), "file", &self.shown)?;
        Ok(Incoming {
            name,
            file,
            hash: Sha256::new(),
            size: 0,
        })
    }

    /// Keeps `inc` as `<sha256>.file` if its bytes hash to `sha256` (the
    /// helper's claim), synced first; a content kept already costs
    /// nothing. Its SHA-256 and size; `Err` (the temporary file removed)
    /// if the hash differs.
    pub fn keep(&self, inc: Incoming, sha256: &str) -> Result<(String, u64), DeskError> {
        let Incoming {
            name,
            file,
            hash,
            size,
        } = inc;
        let got = hex(&hash.finalize());
        let drop_temp = || {
            let _ = rfs::unlinkat(&self.fd, name.as_str(), AtFlags::empty());
        };
        if got != sha256 {
            drop_temp();
            return Err(err(
                "a file's bytes do not hash to what the helper said",
                &self.shown,
            ));
        }
        let blob = format!("{got}.file");
        if open_own_file(self.fd.as_fd(), &blob, &self.shown)?.is_some() {
            drop_temp();
            return Ok((got, size));
        }
        if file.sync_all().is_err() {
            drop_temp();
            return Err(err("cannot sync a kept file in", &self.shown));
        }
        drop(file);
        if rfs::renameat(&self.fd, name.as_str(), &self.fd, blob.as_str()).is_err() {
            drop_temp();
            return Err(err("cannot keep a file in", &self.shown));
        }
        Ok((got, size))
    }

    /// Drops what [`RunDir::incoming`] began.
    pub fn abandon(&self, inc: Incoming) {
        let _ = rfs::unlinkat(&self.fd, inc.name.as_str(), AtFlags::empty());
    }

    /// The kept content `sha256`, opened.
    pub fn blob(&self, sha256: &str) -> Result<File, DeskError> {
        if !sha256_ok(sha256) {
            return Err(DeskError("not a SHA-256".into()));
        }
        open_own_file(self.fd.as_fd(), &format!("{sha256}.file"), &self.shown)?.ok_or_else(|| {
            err(
                &format!("the kept file {sha256} is missing from"),
                &self.shown,
            )
        })
    }

    /// Every content `m` names is kept, with its size and SHA-256 (the
    /// wrapper's check before a restore uses anything).
    pub fn check_blobs(&self, m: &Manifest) -> Result<(), DeskError> {
        let mut seen = std::collections::BTreeSet::new();
        for (sha, size) in m.paths.iter().flat_map(KeptPath::blobs) {
            if !seen.insert(sha) {
                continue;
            }
            let mut f = self.blob(sha)?;
            let mut h = Sha256::new();
            let mut buf = vec![0u8; 64 * 1024];
            let mut n = 0u64;
            let mut f2 = (&mut f).take(size + 1);
            loop {
                let k = f2
                    .read(&mut buf)
                    .map_err(|_| err("cannot read a kept file in", &self.shown))?;
                if k == 0 {
                    break;
                }
                h.update(&buf[..k]);
                n += k as u64;
            }
            if n != size || hex(&h.finalize()) != sha {
                return Err(err(
                    &format!("the kept file {sha} is not what the manifest says, in"),
                    &self.shown,
                ));
            }
        }
        Ok(())
    }

    /// Syncs the directory (every kept file's name made durable).
    pub fn sync(&self) -> Result<(), DeskError> {
        rfs::fsync(&self.fd).map_err(|_| err("cannot sync", &self.shown))
    }

    /// Writes `name` whole: a temporary file, synced, renamed, the
    /// directory synced.
    fn write_whole(&self, name: &str, bytes: &[u8]) -> Result<(), DeskError> {
        let (tmp, mut f) = create_temp(self.fd.as_fd(), name, &self.shown)?;
        let done = f
            .write_all(bytes)
            .and_then(|()| f.sync_all())
            .map_err(|_| err(&format!("cannot write {name} in"), &self.shown))
            .and_then(|()| {
                rfs::renameat(&self.fd, tmp.as_str(), &self.fd, name)
                    .map_err(|_| err(&format!("cannot write {name} in"), &self.shown))
            });
        if done.is_err() {
            let _ = rfs::unlinkat(&self.fd, tmp.as_str(), AtFlags::empty());
        }
        done?;
        self.sync()
    }

    /// Writes the manifest, last: its SHA-256.
    pub fn write_manifest(&self, m: &Manifest) -> Result<String, DeskError> {
        if !m.valid() {
            return Err(err("the manifest is not valid for", &self.shown));
        }
        let bytes =
            serde_json::to_vec(m).map_err(|_| err("cannot encode the manifest of", &self.shown))?;
        if bytes.len() as u64 > MAX_MANIFEST_BYTES {
            return Err(err(
                "the manifest is larger than its bound, in",
                &self.shown,
            ));
        }
        self.write_whole(MANIFEST, &bytes)?;
        Ok(hex(&Sha256::digest(&bytes)))
    }

    /// The manifest and its SHA-256; `None` if none was written.
    pub fn read_manifest(&self) -> Result<Option<(Manifest, String)>, DeskError> {
        let Some(f) = open_own_file(self.fd.as_fd(), MANIFEST, &self.shown)? else {
            return Ok(None);
        };
        let bytes = read_capped(f, MAX_MANIFEST_BYTES, &self.shown)?;
        let m: Manifest = serde_json::from_slice(&bytes)
            .map_err(|_| err("the manifest does not parse, in", &self.shown))?;
        if !m.valid() {
            return Err(err("the manifest is not valid, in", &self.shown));
        }
        Ok(Some((m, hex(&Sha256::digest(&bytes)))))
    }

    /// The restore record; empty if none was written.
    pub fn read_record(&self) -> Result<Record, DeskError> {
        let Some(f) = open_own_file(self.fd.as_fd(), RECORD, &self.shown)? else {
            return Ok(Record::default());
        };
        let bytes = read_capped(f, MAX_RECORD_BYTES, &self.shown)?;
        serde_json::from_slice(&bytes)
            .map_err(|_| err("the restore record does not parse, in", &self.shown))
    }

    /// Writes the restore record whole (durably, before anything it
    /// journals is sent).
    pub fn write_record(&self, r: &Record) -> Result<(), DeskError> {
        let bytes =
            serde_json::to_vec(r).map_err(|_| err("cannot encode the record of", &self.shown))?;
        if bytes.len() as u64 > MAX_RECORD_BYTES {
            return Err(err(
                "the restore record is larger than its bound, in",
                &self.shown,
            ));
        }
        self.write_whole(RECORD, &bytes)
    }

    /// Removes the run's directory (only regular files of the desk's own
    /// in it; anything else is refused and left).
    pub fn remove(self, base: BorrowedFd<'_>, item_key: &str, run: &str) -> Result<(), DeskError> {
        let (key, _) = Self::names(item_key, run)?;
        remove_run(base, key, run, &self.fd, &self.shown)
    }
}

fn remove_run(
    base: BorrowedFd<'_>,
    key: &str,
    run: &str,
    fd: &OwnedFd,
    shown: &str,
) -> Result<(), DeskError> {
    for n in names(fd.as_fd(), shown)? {
        if open_own_file(fd.as_fd(), &n, shown)?.is_none() {
            continue;
        }
        rfs::unlinkat(fd, n.as_str(), AtFlags::empty())
            .map_err(|_| err("cannot remove a file in", shown))?;
    }
    let item = own_dir(base, key, &format!("user-backups/{key}"), false)?
        .ok_or_else(|| err("missing", shown))?;
    rfs::unlinkat(&item, run, AtFlags::REMOVEDIR).map_err(|_| err("cannot remove", shown))?;
    rfs::fsync(&item).map_err(|_| err("cannot sync the directory above", shown))
}

/// Keeps the item's last [`KEEP_RUNS`] runs (14.5 *Backups*), by their
/// manifests' times, `current` always; a run directory without a manifest
/// (a backup that never finished) is removed too. The runs removed.
///
/// **The calling invariant** (review P219's note): `prune` cannot tell a
/// backup still being taken (its manifest not yet written) from one that
/// never finished. Its caller holds the item's host-and-account run lock
/// (14.5 *Locks*), so no other run of the item, and so no other backup of
/// it, is in progress; only the caller's own `current` run is, and that
/// is never removed.
pub fn prune(
    base: BorrowedFd<'_>,
    item_key: &str,
    current: &str,
) -> Result<Vec<String>, DeskError> {
    let key = key_dir(item_key).ok_or_else(|| DeskError("not an item key".into()))?;
    let shown = format!("user-backups/{key}");
    let Some(item) = own_dir(base, key, &shown, false)? else {
        return Ok(Vec::new());
    };
    let mut runs: Vec<(String, String)> = Vec::new();
    let mut unfinished = Vec::new();
    for run in names(item.as_fd(), &shown)? {
        if run == current || !run_ok(&run) {
            continue;
        }
        let Some(d) = RunDir::open(base, item_key, &run)? else {
            continue;
        };
        match d.read_manifest() {
            Ok(Some((m, _))) => runs.push((m.created_at, run)),
            Ok(None) => unfinished.push(run),
            // One the desk cannot read is left for the owner.
            Err(_) => {}
        }
    }
    runs.sort();
    let surplus = runs.len().saturating_sub(KEEP_RUNS.saturating_sub(1));
    let mut removed = Vec::new();
    for run in unfinished
        .into_iter()
        .chain(runs.into_iter().take(surplus).map(|(_, r)| r))
    {
        if let Some(d) = RunDir::open(base, item_key, &run)? {
            d.remove(base, item_key, &run)?;
            removed.push(run);
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    const KEY: &str =
        "item1-sha256:00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

    fn base() -> (tempfile::TempDir, OwnedFd) {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("user-backups");
        std::fs::create_dir(&p).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700)).unwrap();
        let fd = rfs::openat(rfs::CWD, &p, DIR_FLAGS, Mode::empty()).unwrap();
        (t, fd)
    }

    fn manifest(run: &str, at: &str) -> Manifest {
        Manifest {
            format: 1,
            item_key: KEY.into(),
            run_id: run.into(),
            account: "demo".into(),
            created_at: at.into(),
            paths: vec![KeptPath {
                path: "/srv/demo/app".into(),
                entries: Vec::new(),
            }],
        }
    }

    #[test]
    fn a_run_keeps_contents_once_a_manifest_and_a_record() {
        let (_t, base) = base();
        let d = RunDir::create(base.as_fd(), KEY, "run-1").unwrap();
        assert!(RunDir::create(base.as_fd(), KEY, "run-1").is_err());
        let sha = hex(&Sha256::digest(b"hello"));
        for _ in 0..2 {
            let mut inc = d.incoming().unwrap();
            inc.write(b"hello").unwrap();
            assert_eq!(d.keep(inc, &sha).unwrap(), (sha.clone(), 5));
        }
        let mut inc = d.incoming().unwrap();
        inc.write(b"other").unwrap();
        assert!(d.keep(inc, &sha).is_err(), "a hash that differs");
        let mut f = d.blob(&sha).unwrap();
        let mut s = String::new();
        f.read_to_string(&mut s).unwrap();
        assert_eq!(s, "hello");
        let m = manifest("run-1", "2026-11-08T10:00:00Z");
        let digest = d.write_manifest(&m).unwrap();
        assert_eq!(d.read_manifest().unwrap(), Some((m, digest)));
        assert_eq!(d.read_record().unwrap(), Record::default());
        let r = Record {
            pending: Some(Pending {
                path: "/srv/demo/app".into(),
                how: How::Put,
                copy: None,
                planned: None,
                uncertain: false,
            }),
            ..Record::default()
        };
        d.write_record(&r).unwrap();
        assert_eq!(d.read_record().unwrap(), r);
        // Only the kept file, the manifest and the record remain.
        let left = names(d.fd.as_fd(), "run").unwrap();
        assert_eq!(
            left,
            vec![format!("{sha}.file"), MANIFEST.into(), RECORD.into()]
        );
    }

    #[test]
    fn the_last_three_runs_are_kept() {
        let (_t, base) = base();
        for (i, run) in ["run-1", "run-2", "run-3", "run-4"].iter().enumerate() {
            let d = RunDir::create(base.as_fd(), KEY, run).unwrap();
            d.write_manifest(&manifest(run, &format!("2026-11-08T10:00:0{i}Z")))
                .unwrap();
        }
        RunDir::create(base.as_fd(), KEY, "run-0").unwrap();
        let removed = prune(base.as_fd(), KEY, "run-4").unwrap();
        assert_eq!(removed, vec!["run-0".to_owned(), "run-1".to_owned()]);
        for run in ["run-2", "run-3", "run-4"] {
            assert!(RunDir::open(base.as_fd(), KEY, run).unwrap().is_some());
        }
    }

    #[test]
    fn a_manifest_counts_each_file_against_two_gib() {
        let file = |rel: &str| crate::proto::Entry {
            rel: rel.into(),
            kind: ud_root_proto::PathKind::File,
            mode: 0o644,
            uid: 1000,
            gid: 1000,
            mtime: 1,
            mtime_nsec: 0,
            size: Some(1 << 30),
            sha256: Some("ab".repeat(32)),
            target: None,
            xattrs: Vec::new(),
        };
        let mut m = manifest("run-1", "2026-11-08T10:00:00Z");
        let mut top = file("");
        top.kind = ud_root_proto::PathKind::Directory;
        (top.size, top.sha256) = (None, None);
        m.paths[0].entries = vec![top, file("a"), file("b")];
        assert!(m.valid(), "2 GiB in all");
        // One stored content of 1 GiB, staged three times: 3 GiB.
        m.paths[0].entries.push(file("c"));
        assert_eq!(stored_bytes(&m.paths), Some(1 << 30));
        assert!(!m.valid(), "duplicates count each time (review P219-C5)");
    }

    #[test]
    fn a_record_names_only_the_manifests_paths() {
        let m = manifest("run-1", "2026-11-08T10:00:00Z");
        let id = Ident {
            dev_major: 0,
            dev_minor: 1,
            ino: 2,
        };
        let mut r = Record::default();
        r.siblings.insert(
            "/srv/demo/app".into(),
            Sibling {
                role: Role::Replaced,
                ident: Some(id),
            },
        );
        assert!(r.fits(&m));
        r.siblings.insert(
            "/srv/demo/other".into(),
            Sibling {
                role: Role::Copy,
                ident: Some(id),
            },
        );
        assert!(!r.fits(&m), "a path beyond the manifest");
        r.siblings.remove("/srv/demo/other");
        r.pending = Some(Pending {
            path: "/srv/demo/app".into(),
            how: How::Exchange,
            copy: Some(id),
            planned: None,
            uncertain: false,
        });
        assert!(!r.fits(&m), "an exchange names what it replaces");
    }

    #[test]
    fn a_link_in_the_store_is_refused() {
        let (t, base) = base();
        let key = key_dir(KEY).unwrap();
        std::os::unix::fs::symlink(t.path(), t.path().join("user-backups").join(key)).unwrap();
        assert!(RunDir::create(base.as_fd(), KEY, "run-1").is_err());
        assert!(RunDir::open(base.as_fd(), KEY, "run-1").is_err());
    }
}
