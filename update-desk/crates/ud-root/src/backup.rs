//! `backup apt` and the kept apt backups the apt `restore` reads (PLAN Task
//! 27 Part D1; DESIGN 14.5 *Backups*, *Restore material, by kind*, the
//! `apt` row; DESIGN 14.13, decision 41).
//!
//! **Layout** (**designer's call**, reconciling DESIGN 14.5's
//! `backup/<item>/<run>/` with the saved store's eviction contract): one
//! run's backup of one item is the directory
//! `/var/lib/update-desk/backup/<key>/<run>/`, where `<key>` is the hex of
//! the item's stable key (`item1-sha256:<key>`, the click snapshot's
//! `item_key`; a click's item ids are its own, so they cannot group an
//! item's runs) and `<run>` the signed message's run id ([`path_id_ok`]).
//! It holds `manifest.json` and one `<sha256>.deb` per kept package, all
//! root's, directories mode 0700 and files 0600. The saved store reads the
//! same two levels ([`kept_shas`]), with the same reader
//! ([`read_manifest`]), so the two sides agree by construction. The store's
//! fail-safe is kept: anything it cannot read as a committed manifest, a
//! run directory whose first backup is still being written included, names
//! everything, and nothing is evicted.
//!
//! **The run's own manifest** (**designer's call**): the directory comes
//! from the signed message's run id and the signed key, never from a path
//! argument; the manifest records the key, run and item ids and is read
//! only where they match. `backup` names the manifest's SHA-256 as the desk
//! last saw it (or `none` before the first) and `restore` names the one it
//! restores, so neither can act on a manifest the desk has not seen.
//!
//! **Written last, and durable** (review P168-C2, C4, P169). Every kept
//! file, whatever its source, is synced before it is renamed into place,
//! and the run directory synced after. Every backup, under the lock, syncs
//! each level's directory entry (`backup/` in `/var/lib/update-desk`, the
//! key's in `backup/`, the run's in the key's), whether or not it made the
//! directory, so one an earlier failed request left is made durable too.
//! The manifest is then written whole: a temporary file, synced; the
//! request's **intent record** (its outcome, the new manifest's report
//! marked `unconfirmed`), durable; the rename over the old manifest (the
//! **commit point**); the directory synced. A request that fails before the
//! commit point leaves the manifest as it was: the files it added are
//! removed, and a run's first backup removes its directory. After it, the
//! outcome is the new report, marked `unconfirmed` if the directory sync
//! failed. Whatever stops the worker after the intent record (a crash, the
//! deadline), the request's `status` reconciles the stored report with the
//! run's manifest ([`reconcile`]), and the desk signs nothing on the run's
//! backup until it has.
//!
//! **Each package** is recorded once, at its first `backup`: installed as
//! `install ok installed` (`ii`, no trigger work), its version with a kept
//! `.deb`; not on disk (not installed, or configuration files only), as
//! *absent*, and among them those with their configuration files only
//! (`config_files`, review P168-C1). Anything else refuses
//! (`not_installed`, naming it); so does a package installed for two
//! architectures (`no_restore_material`).
//!
//! **The `.deb` of a version** (DESIGN 14.13's order): `apt-keep`'s saved
//! copy, apt's archive cache, `apt-get download`, then a `dpkg-repack`
//! rebuild, marked *rebuilt* (`DebSource::Rebuilt`). Each candidate file
//! must be a root-owned regular file no group or other can write, whose
//! `dpkg-deb --show` is the installed package's name, version and
//! `Architecture`, which the manifest records; a source that gives none
//! passes to the next. None at all is `no_restore_material`. A kept file a
//! later `backup` of the run relies on, or a restore, is checked the same
//! way again. An earlier build's manifest records no architecture: no
//! `backup` extends it and no restore uses it (`architecture_unrecorded`,
//! **designer's call**), since nothing on the host says what was installed
//! when it was written.
//!
//! **`dpkg-repack`** (**designer's calls**): `/usr/bin/dpkg-repack` and
//! the interpreter its first line names, `/usr/bin/perl`, root-owned and
//! writable by no one else, with every directory above them; run only when
//! the three other sources failed, with the fixed environment plus
//! `TMPDIR` set to its own staging directory (mode 0700, inside the run's
//! backup directory), which is also its working directory, where it writes
//! the archive; 600 s at most. It runs no maintainer script: it reads
//! dpkg's database (the package's status record and its control files in
//! `/var/lib/dpkg/info/`, maintainer scripts included, which it copies as
//! files) and the package's installed files, and builds with `dpkg-deb
//! --build`. Its archive is not the repository's: its SHA-256 is its own,
//! and the restore's hook binds the transaction to that hash, the hash of
//! the file it was given.
//!
//! **Limits** (DESIGN 14.5, **designer's calls**): one run's backup of one
//! item holds at most 2 GiB of kept files (`backup_limit` naming the
//! package that would pass it) and [`MAX_COVERED`] packages. The last 3
//! runs of each item are kept: when a run's first backup is committed, the
//! item's older runs beyond the newest 3 (this one included), by the
//! manifest's `created_at`, are removed, as is any run directory without a
//! manifest (a first backup that never committed). A run directory whose
//! manifest cannot be read is left, and logged.
//!
//! **Paths** (PLAN Task 27 Part D2a, `backup path`; [`crate::paths`]): the
//! same request, lock, manifest, commit point, intent record and
//! reconciliation, so one digest chain covers the run's packages and paths
//! (**designer's call**: one manifest per run). The manifest gains `paths`,
//! left out when empty, so an apt-only manifest is the bytes Part D1 wrote
//! and every D1 digest stands (`format` stays 1: a D1 reader never sees a
//! manifest with paths, since none was written before this part, and a
//! manifest is read only as exactly the bytes this build writes). A path's
//! regular files are stored once per content as `<sha256>.file` (synced
//! before their rename, the run directory synced before the manifest is
//! written); directories and links live in the manifest only. The 2 GiB
//! limit counts the kept `.deb` files and each stored content once; the
//! run's restore record (`restore.json`) is kept beside them.
//!
//! **Serialised** by `/var/lib/update-desk/backup.lock` (`flock`), outside
//! the backup tree so the store never sees it, taken without waiting (a
//! held lock is `apt_locked`): one `backup` or `restore` reads or writes
//! the tree at a time, and a restore holds it from reading its backup to
//! the check after it (review P168-C3), so no `backup` can prune its run
//! or extend its manifest meanwhile. The saved store's own lock is taken,
//! without waiting, only while its copy is read.

use std::collections::BTreeSet;
use std::fs::{DirBuilder, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use ud_root_proto::grammar::{
    ITEM_KEY_PREFIX, deb_package_ok, deb_version_ok, detail_path_ok, item_key_ok, path_id_ok,
    record_id_ok, sha256_ok,
};
use ud_root_proto::{
    BackupReport, Covered, DebSource, KeptDeb, MAX_COVERED, Outcome, Refusal, Refused,
};

use crate::Fail;
use crate::apt::{self, Out, PackageStatus, arch_ok, quoted};
use crate::checks::{self, Want};
use crate::units::dpkg;
use crate::verify::sha256_file;

/// The wrapper's state directory, root's and writable by no one else.
pub(crate) const STATE_DIR: &str = "/var/lib/update-desk";
/// The kept backups.
pub(crate) const BACKUP_DIR: &str = "/var/lib/update-desk/backup";
/// Serialises every `backup` and `restore`; outside the tree the store
/// reads.
const LOCK_PATH: &str = "/var/lib/update-desk/backup.lock";
const MANIFEST: &str = "manifest.json";
/// The mark of the item's run whose backup is kept (PLAN Task 33 Batch 3;
/// DESIGN 15.2.8 *Backups kept*): `<key dir>/kept`, holding that run's id.
const KEPT: &str = "kept";
/// One run's backup of one item (DESIGN 14.5: 2 GiB per item).
pub(crate) const ITEM_LIMIT: u64 = 2 << 30;
/// The runs of one item kept (DESIGN 14.5: the last 3).
pub(crate) const KEEP_RUNS: usize = 3;
/// The last source of a kept `.deb` (DESIGN 14.13), and the interpreter
/// its first line names.
pub(crate) const DPKG_REPACK: &str = "/usr/bin/dpkg-repack";
pub(crate) const PERL: &str = "/usr/bin/perl";
/// Bounds (**designer's calls**): a rebuild's time; a manifest's size; the
/// entries of the tree the store reads.
const REPACK_TIME: Duration = Duration::from_secs(600);
/// 48 MiB (PLAN Task 27 Part D2a, from Part D1's 16): room for
/// [`crate::paths::MAX_PATH_ENTRIES`] entries of a few hundred bytes each.
const MAX_MANIFEST: u64 = 48 << 20;
const MAX_ENTRIES: usize = 65_536;
/// The manifest's format.
const FORMAT: u32 = 1;

/// One kept `.deb`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct KeptFile {
    pub package: String,
    /// The version installed before the run.
    pub version: String,
    /// Of the file `<sha256>.deb` beside the manifest.
    pub sha256: String,
    pub size: u64,
    pub source: DebSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub architecture: Option<String>,
}

impl KeptFile {
    fn is(&self, i: &dpkg::Identity) -> bool {
        self.package == i.package
            && self.version == i.version
            && self.architecture.as_ref() == Some(&i.architecture)
    }
}

/// `manifest.json`: one run's apt backup of one item. `debs` is the
/// store's contract (DESIGN 14.4 *As built (Part C2b)*, *How a kept backup
/// names a file*): every file it names is kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Manifest {
    pub format: u32,
    pub item_key: String,
    pub run_id: String,
    pub item_id: String,
    /// Unix seconds on the host's clock when the run's first backup was
    /// written; orders an item's runs for keeping the last 3.
    pub created_at: i64,
    /// Sorted by package, each once.
    pub debs: Vec<KeptFile>,
    /// The packages not on disk before the run, sorted, each once.
    pub absent: Vec<String>,
    /// Those of `absent` that had their configuration files only before
    /// the run (`rc`), sorted: after a restore they must again (review
    /// P168-C1: removed, not purged).
    pub config_files: Vec<String>,
    /// The backed-up paths, sorted (PLAN Task 27 Part D2a); left out when
    /// empty, so an apt-only manifest keeps Part D1's bytes and digest.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<crate::paths::KeptPath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compose: Option<crate::docker::KeptCompose>,
}

impl Manifest {
    fn new(key: &str, run_id: &str, item_id: &str) -> Manifest {
        Manifest {
            format: FORMAT,
            item_key: key.to_owned(),
            run_id: run_id.to_owned(),
            item_id: item_id.to_owned(),
            created_at: crate::now_secs(),
            debs: Vec::new(),
            absent: Vec::new(),
            config_files: Vec::new(),
            paths: Vec::new(),
            compose: None,
        }
    }

    /// As [`backup`] writes it.
    pub(crate) fn valid(&self) -> bool {
        let file_ok = |d: &KeptFile| {
            deb_package_ok(&d.package)
                && deb_version_ok(&d.version)
                && sha256_ok(&d.sha256)
                && d.architecture.as_deref().is_none_or(arch_ok)
        };
        let shas: BTreeSet<&str> = self.debs.iter().map(|d| d.sha256.as_str()).collect();
        let size = self.stored();
        self.format == FORMAT
            && item_key_ok(&self.item_key)
            && path_id_ok(&self.run_id)
            && record_id_ok(&self.item_id)
            && self.created_at > 0
            && self.debs.windows(2).all(|w| w[0].package < w[1].package)
            && self.debs.iter().all(file_ok)
            && shas.len() == self.debs.len()
            && self.absent.windows(2).all(|w| w[0] < w[1])
            && self.absent.iter().all(|p| deb_package_ok(p))
            && !self.absent.iter().any(|p| self.covers_file(p))
            && self.config_files.windows(2).all(|w| w[0] < w[1])
            && self.config_files.iter().all(|p| self.absent.contains(p))
            && self.debs.len() + self.absent.len() <= MAX_COVERED
            && crate::paths::paths_valid(&self.paths)
            && self
                .compose
                .as_ref()
                .is_none_or(crate::docker::KeptCompose::valid)
            && size.is_some_and(|s| s <= ITEM_LIMIT)
    }

    /// The bytes the run's backup keeps: its `.deb` files, and each stored
    /// path content once (PLAN Task 27 Part D2a: one 2 GiB limit).
    fn stored(&self) -> Option<u64> {
        self.debs
            .iter()
            .try_fold(0u64, |t, d| t.checked_add(d.size))?
            .checked_add(crate::paths::stored_bytes(&self.paths)?)?
            .checked_add(self.compose.as_ref().map_or(0, |c| c.image_bytes))
    }

    pub(crate) fn stored_bytes(&self) -> u64 {
        self.stored().unwrap_or(u64::MAX)
    }

    fn covers_file(&self, package: &str) -> bool {
        self.debs.iter().any(|d| d.package == package)
    }

    pub(crate) fn covers(&self, package: &str) -> bool {
        self.covers_file(package) || self.absent.iter().any(|p| p == package)
    }

    fn sort(&mut self) {
        self.debs.sort_by(|a, b| a.package.cmp(&b.package));
        self.absent.sort();
        self.config_files.sort();
    }

    /// What the desk is told: every package, with its file or *absent*;
    /// `unconfirmed` when the manifest's directory could not be synced
    /// after its rename (review P168-C4).
    fn report(&self, digest: &str, unconfirmed: bool) -> BackupReport {
        let mut packages: Vec<Covered> = self
            .debs
            .iter()
            .map(|d| Covered {
                package: d.package.clone(),
                version: Some(d.version.clone()),
                deb: Some(KeptDeb {
                    sha256: d.sha256.clone(),
                    size: d.size,
                    source: d.source,
                    architecture: d.architecture.clone(),
                }),
            })
            .chain(self.absent.iter().map(|p| Covered {
                package: p.clone(),
                version: None,
                deb: None,
            }))
            .collect();
        packages.sort_by(|a, b| a.package.cmp(&b.package));
        BackupReport {
            manifest_sha256: digest.to_owned(),
            packages,
            paths: self
                .paths
                .iter()
                .map(crate::paths::KeptPath::covered)
                .collect(),
            compose: self.compose.as_ref().map(|c| c.report.clone()),
            unconfirmed,
        }
    }
}

fn note(line: &str) {
    let _ = writeln!(std::io::stdout(), "ud-root: backup: {line}");
}

/// A refusal and the package it names.
pub(crate) type Stop = (Fail, Option<String>);

/// A file placed in the run directory: its SHA-256 and size.
struct Placed {
    sha256: String,
    size: u64,
}

fn io(path: &str) -> Fail {
    Fail::at(Refusal::Io, path)
}

fn unusable(path: &str) -> Fail {
    Fail::at(Refusal::BackupUnusable, path)
}

fn hex_of(key: &str) -> &str {
    key.strip_prefix(ITEM_KEY_PREFIX).unwrap_or(key)
}

fn key_dir(key: &str) -> String {
    format!("{BACKUP_DIR}/{}", hex_of(key))
}

/// The directory of one run's backup of the item `key`.
pub(crate) fn run_dir(key: &str, run_id: &str) -> String {
    format!("{}/{run_id}", key_dir(key))
}

/// Whether `path` is a kept file of some run's backup named by its content,
/// `<backup>/<64 hex>/<run>/<sha256>.deb` (the restore's checked set,
/// [`crate::verify::CheckedSet::valid`]).
pub(crate) fn kept_path_ok(path: &str, sha256: &str) -> bool {
    let Some(rest) = path
        .strip_prefix(BACKUP_DIR)
        .and_then(|r| r.strip_prefix('/'))
    else {
        return false;
    };
    let parts: Vec<&str> = rest.split('/').collect();
    let [key, run, file] = parts[..] else {
        return false;
    };
    sha256_ok(key)
        && path_id_ok(run)
        && sha256_ok(sha256)
        && file.strip_suffix(".deb") == Some(sha256)
}

/// A test build's injected failure of a `backup` stage (`/hook/fail-backup`
/// in the synthetic root, review P168-C2, C4); nothing in a release build.
fn fault(stage: &str) -> Result<(), ()> {
    #[cfg(feature = "test-hooks")]
    if crate::hooks::fail_backup(stage) {
        return Err(());
    }
    let _ = stage;
    Ok(())
}

/// [`checks::sync_dir`], the store's helper too.
fn sync_dir(path: &str) -> Result<(), Fail> {
    checks::sync_dir(path).map_err(|_| io(path))
}

/// The level of the tree a directory entry is in, for the test hook's
/// `dir-sync <level>` (review P169-C1).
#[cfg(feature = "test-hooks")]
fn level(parent: &str) -> &'static str {
    if parent == STATE_DIR {
        "state"
    } else if parent == BACKUP_DIR {
        "backup"
    } else {
        "key"
    }
}

/// Syncs `parent`, making the entries in it durable (`dir-sync <level>`
/// fails it in a test build).
fn sync_entry(parent: &str) -> Result<(), Fail> {
    #[cfg(feature = "test-hooks")]
    if crate::hooks::fail_backup(&format!("dir-sync {}", level(parent))) {
        return Err(io(parent));
    }
    sync_dir(parent)
}

/// `path` as a directory of the tree: made (mode 0700) if missing, then its
/// entry made durable by syncing its parent **whether or not this request
/// made it** (review P169-C1: a directory an earlier, failed request made
/// may never have had its entry synced), then root's alone, under
/// root-owned directories. Called under the backup lock.
fn ensure_dir(path: &str) -> Result<(), Fail> {
    let parent = path.rsplit_once('/').map_or("/", |(p, _)| p);
    match DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err(io(path)),
    }
    sync_entry(parent)?;
    checks::trusted(path, Want::PrivateDir, Refusal::InsecurePath)
}

/// The lock, held until the file is dropped, taken without waiting
/// (**designer's call**, review P168-C3, as C2a's apt and dpkg locks): a
/// `backup` or `restore` running now is `apt_locked`, naming the lock.
fn lock() -> Result<File, Fail> {
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(LOCK_PATH)
        .map_err(|_| Fail::at(Refusal::InsecurePath, LOCK_PATH))?;
    let m = f.metadata().map_err(|_| io(LOCK_PATH))?;
    if !m.file_type().is_file() || m.uid() != 0 {
        return Err(Fail::at(Refusal::InsecurePath, LOCK_PATH));
    }
    match f.try_lock() {
        Ok(()) => Ok(f),
        // No log line here: `status` takes this lock too, and its standard
        // output is its answer. The refusal names the lock.
        Err(std::fs::TryLockError::WouldBlock) => Err(Fail::at(Refusal::AptLocked, LOCK_PATH)),
        Err(std::fs::TryLockError::Error(_)) => Err(io(LOCK_PATH)),
    }
}

/// The committed manifest of the run directory `dir`, which must be `run`
/// of the item `key_hex`, and the SHA-256 of its bytes; `None` if it has
/// none. One that is not a regular file, does not parse, is not exactly
/// as [`write_manifest`] writes it, or names another run or item, is
/// `backup_unusable`. The saved store reads kept backups through this too.
pub(crate) fn read_manifest(
    dir: &str,
    key_hex: &str,
    run: &str,
) -> Result<Option<(Manifest, String)>, Fail> {
    let path = format!("{dir}/{MANIFEST}");
    let f = match checks::open_regular(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(unusable(&path)),
    };
    let raw = checks::read_capped(f, MAX_MANIFEST)
        .map_err(|_| unusable(&path))?
        .ok_or_else(|| unusable(&path))?;
    let m: Manifest = serde_json::from_slice(&raw).map_err(|_| unusable(&path))?;
    let exact = serde_json::to_vec(&m).is_ok_and(|b| b == raw);
    if !exact
        || !m.valid()
        || m.item_key != format!("{ITEM_KEY_PREFIX}{key_hex}")
        || m.run_id != run
    {
        return Err(unusable(&path));
    }
    let digest = ud_root_proto::message::hex_encode(&Sha256::digest(&raw));
    Ok(Some((m, digest)))
}

/// What writing the manifest did (review P168-C4).
enum Commit {
    /// Renamed into place and its directory synced: its SHA-256.
    Done(String),
    /// Renamed into place (the commit point: it is the manifest now), but
    /// its directory could not be synced, so it may not survive a crash.
    Unconfirmed(String),
}

/// Writes `m` as the manifest of `dir`: a temporary file, synced; then
/// `intent` with its SHA-256 (the request's intent record, review
/// P169-C2), durable before anything is committed; then the rename over
/// the old manifest (the commit point); then the directory synced. `Err`
/// means nothing was committed (the temporary file is removed; the
/// manifest is as it was).
fn write_manifest(
    dir: &str,
    m: &Manifest,
    intent: impl FnOnce(&str) -> Result<(), Fail>,
) -> Result<Commit, Fail> {
    let body = serde_json::to_vec(m).map_err(|_| io(dir))?;
    if !m.valid() || body.len() as u64 > MAX_MANIFEST {
        return Err(io(dir));
    }
    let path = format!("{dir}/{MANIFEST}");
    let tmp = format!("{path}.tmp");
    let digest = ud_root_proto::message::hex_encode(&Sha256::digest(&body));
    let written = (|| {
        fault("manifest-write").map_err(|()| io(&tmp))?;
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&tmp)
            .map_err(|_| io(&tmp))?;
        f.write_all(&body)
            .and_then(|()| f.sync_all())
            .map_err(|_| io(&tmp))?;
        drop(f);
        fault("manifest-intent").map_err(|()| io(&tmp))?;
        intent(&digest)?;
        fault("manifest-rename").map_err(|()| io(&tmp))?;
        std::fs::rename(&tmp, &path).map_err(|_| io(&tmp))
    })();
    if let Err(f) = written {
        remove(&tmp);
        return Err(f);
    }
    // A test build may end the worker here, as a crash between the commit
    // point and its outcome (review P169-C2).
    #[cfg(feature = "test-hooks")]
    if crate::hooks::fail_backup("manifest-crash") {
        std::process::abort();
    }
    if fault("manifest-sync").is_err() || sync_dir(dir).is_err() {
        return Ok(Commit::Unconfirmed(digest));
    }
    Ok(Commit::Done(digest))
}

/// The run whose backup the item keeps ([`KEPT`]): `Ok(None)` when no
/// mark exists, `Err` when one exists but cannot be read or is not a
/// root-owned regular file naming a run (review P324-C5: then the kept run
/// cannot be established, and nothing is pruned).
fn kept_run(key_dir: &str) -> Result<Option<String>, ()> {
    use std::io::Read as _;
    let f = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(format!("{key_dir}/{KEPT}"))
    {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    let m = f.metadata().map_err(|_| ())?;
    if !m.file_type().is_file() || m.uid() != 0 || m.len() > 64 {
        return Err(());
    }
    let mut s = String::new();
    f.take(64).read_to_string(&mut s).map_err(|_| ())?;
    let s = s.trim();
    if ud_root_proto::grammar::path_id_ok(s) {
        Ok(Some(s.to_owned()))
    } else {
        Err(())
    }
}

/// `backup-keep <item-key>` (PLAN Task 33 Batch 3; DESIGN 15.2.8 *Backups
/// kept*): marks run `run_id`'s committed backup of `key` as the item's
/// last successful update's, in place of any earlier mark, so the
/// last-3-runs rule keeps it until another run is marked.
pub(crate) fn keep(run_id: &str, key: &str) -> Outcome {
    let mut o = crate::step::outcome("backup-keep");
    let marked = (|| {
        if !path_id_ok(run_id) || !item_key_ok(key) {
            return Err(Fail::new(Refusal::BadArgument));
        }
        checks::trusted(STATE_DIR, Want::RootDir, Refusal::InsecurePath)?;
        let kdir = key_dir(key);
        let rdir = run_dir(key, run_id);
        let gone = |p: &str| Fail::at(Refusal::BackupGone, p);
        for d in [BACKUP_DIR, kdir.as_str(), rdir.as_str()] {
            match std::fs::symlink_metadata(d) {
                Ok(_) => {}
                // Review P325-C4: absent is shown only for the run's own
                // directory, under a key directory that is there.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound && d == rdir => {
                    return Err(gone(d));
                }
                Err(_) => return Err(unusable(d)),
            }
            checks::trusted(d, Want::PrivateDir, Refusal::InsecurePath)?;
        }
        let _held = lock()?;
        read_manifest(&rdir, hex_of(key), run_id)?
            .ok_or_else(|| gone(&format!("{rdir}/{MANIFEST}")))?;
        let path = format!("{kdir}/{KEPT}");
        let tmp = format!("{path}.tmp");
        let written = (|| {
            let mut f = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW)
                .open(&tmp)
                .map_err(|_| io(&tmp))?;
            f.write_all(run_id.as_bytes())
                .and_then(|()| f.sync_all())
                .map_err(|_| io(&tmp))?;
            drop(f);
            std::fs::rename(&tmp, &path).map_err(|_| io(&tmp))
        })();
        if let Err(f) = written {
            remove(&tmp);
            return Err(f);
        }
        sync_dir(&kdir)
    })();
    if let Err(f) = marked {
        o.refused = Some(ud_root_proto::Refused {
            code: f.code,
            detail: f.detail,
        });
    }
    o
}

/// Removes `path`, a directory (not followed) or anything else.
pub(crate) fn remove(path: impl AsRef<std::path::Path>) {
    let path = path.as_ref();
    let dir = std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_dir());
    let _ = if dir {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
}

/// Everything in the run directory but its manifest, the files it names
/// (the kept `.deb` files, and the paths' stored contents, PLAN Task 27
/// Part D2a) and the run's restore record (a request's staging, a
/// temporary manifest, a file a failed request left).
fn clean(dir: &str, m: &Manifest) -> Result<(), Fail> {
    for e in std::fs::read_dir(dir).map_err(|_| io(dir))? {
        let e = e.map_err(|_| io(dir))?;
        let name = e.file_name();
        let named = name.to_str().is_some_and(|n| {
            n == MANIFEST
                || n == crate::paths::RECORD
                || m.debs
                    .iter()
                    .any(|d| n.strip_suffix(".deb") == Some(d.sha256.as_str()))
                || n.strip_suffix(".file").is_some_and(|sha| {
                    m.paths
                        .iter()
                        .flat_map(crate::paths::KeptPath::blobs)
                        .any(|(s, _)| s == sha)
                })
        });
        if !named {
            remove(e.path());
        }
    }
    sync_dir(dir)
}

/// The SHA-256 values every kept backup names, for the saved store's
/// eviction (DESIGN 14.4 *As built (Part C2b)*, *How a kept backup names a
/// file*, as Part D1 lays the tree out): `backup/` absent names nothing;
/// else it must be root's alone, every entry a directory (not a link)
/// named by 64 hex digits, each of their entries a run directory (not a
/// link) with a manifest [`read_manifest`] reads. Anything else, a run
/// directory with no manifest yet included, is `None`: taken to name
/// everything, so nothing is evicted.
pub(crate) fn kept_shas() -> Option<BTreeSet<String>> {
    match std::fs::symlink_metadata(BACKUP_DIR) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(BTreeSet::new()),
        Err(_) => return None,
        Ok(_) => {}
    }
    checks::trusted(BACKUP_DIR, Want::PrivateDir, Refusal::InsecurePath).ok()?;
    let is_dir = |p: &str| {
        std::fs::symlink_metadata(p)
            .ok()
            .is_some_and(|m| m.file_type().is_dir())
    };
    let mut names = BTreeSet::new();
    let mut seen = 0usize;
    for k in std::fs::read_dir(BACKUP_DIR).ok()? {
        let key = k.ok()?.file_name().into_string().ok()?;
        let kdir = format!("{BACKUP_DIR}/{key}");
        if !sha256_ok(&key) || !is_dir(&kdir) {
            return None;
        }
        for r in std::fs::read_dir(&kdir).ok()? {
            seen += 1;
            if seen > MAX_ENTRIES {
                return None;
            }
            let run = r.ok()?.file_name().into_string().ok()?;
            let rdir = format!("{kdir}/{run}");
            if !is_dir(&rdir) {
                return None;
            }
            let (m, _) = read_manifest(&rdir, &key, &run).ok()??;
            names.extend(m.debs.into_iter().map(|d| d.sha256));
        }
    }
    Some(names)
}

/// A package before the run.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Prior {
    /// `install ok installed`, no trigger work.
    Installed {
        version: String,
        architecture: String,
    },
    /// Not on disk: not installed, or (`config_files`) with its
    /// configuration files only.
    Absent { config_files: bool },
}

/// Each package's entries in `all` whose files are on disk (any state but
/// configuration files only or not installed).
pub(crate) fn on_disk<'a>(all: &'a [PackageStatus], package: &str) -> Vec<&'a PackageStatus> {
    all.iter()
        .filter(|s| s.package == package && !b"cn".contains(&s.abbrev[1]))
        .collect()
}

/// `package` before the run, from dpkg's whole database: installed as
/// `install ok installed` with no trigger work, or not on disk (not
/// installed, or configuration files only).
fn prior(all: &[PackageStatus], package: &str) -> Result<Prior, Stop> {
    let named = || Some(package.to_owned());
    match on_disk(all, package)[..] {
        [] => Ok(Prior::Absent {
            config_files: all
                .iter()
                .any(|s| s.package == package && s.abbrev[1] == b'c'),
        }),
        [s] if &s.abbrev == b"ii "
            && s.pending.is_empty()
            && s.awaited.is_empty()
            && deb_version_ok(&s.version) =>
        {
            if s.architecture.is_empty() {
                let f = Fail::at(Refusal::PackageQueryFailed, dpkg::DPKG_QUERY);
                return Err((f, named()));
            }
            Ok(Prior::Installed {
                version: s.version.clone(),
                architecture: s.architecture.clone(),
            })
        }
        [_] => Err((Fail::new(Refusal::NotInstalled), named())),
        _ => Err((Fail::new(Refusal::NoRestoreMaterial), named())),
    }
}

/// Copies the regular file `from` (not followed) to the new file `to`,
/// synced.
fn copy_in(from: &str, to: &str) -> bool {
    let copy = || -> std::io::Result<()> {
        let mut src = checks::open_regular(from)?;
        let mut dst = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(to)?;
        std::io::copy(&mut src, &mut dst)?;
        dst.sync_all()
    };
    copy().is_ok()
}

/// The one regular `*.deb` in `dir`, whatever its name (`dpkg-repack`'s
/// archive name drops an epoch; nothing is predicted).
fn only_deb(dir: &str) -> Option<String> {
    let mut found = Vec::new();
    for e in std::fs::read_dir(dir).ok()? {
        let name = e.ok()?.file_name().into_string().ok()?;
        let path = format!("{dir}/{name}");
        let file = std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_file());
        if name.ends_with(".deb") && file {
            found.push(path);
        }
    }
    match found.len() {
        1 => found.pop(),
        _ => None,
    }
}

/// `apt-keep`'s saved copy of the archive `want`, copied into `dir`, its
/// hash the one it is saved under. The store's lock is taken without
/// waiting: an `apt-keep` running now means this source is skipped.
fn from_store(want: &dpkg::Identity, dir: &str) -> Option<String> {
    use crate::store::{DEBS_DIR, deb_path, inventory};
    if checks::trusted(DEBS_DIR, Want::PrivateDir, Refusal::InsecurePath).is_err() {
        return None;
    }
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(format!("{DEBS_DIR}/.lock"))
        .ok()?;
    if lock.try_lock().is_err() {
        note("the saved store is busy: skipped");
        return None;
    }
    let (entries, _) = inventory().ok()?;
    let e = entries.iter().find(|e| {
        e.package == want.package
            && e.version == want.version
            && dpkg::identity(&deb_path(&e.sha256), &want.package).as_ref() == Ok(want)
    })?;
    let to = format!("{dir}/saved.deb");
    (copy_in(&deb_path(&e.sha256), &to) && sha256_file(&to).as_deref() == Some(e.sha256.as_str()))
        .then_some(to)
}

/// The archive `want` of apt's cache, under apt's name for the package and
/// version with any architecture, copied into `dir`.
fn from_cache(want: &dpkg::Identity, dir: &str) -> Option<String> {
    let prefix = format!("{}_{}_", want.package, quoted(&want.version));
    let mut named = Vec::new();
    for e in std::fs::read_dir(apt::ARCHIVES).ok()? {
        let name = e.ok()?.file_name().into_string().ok()?;
        if name
            .strip_prefix(&prefix)
            .and_then(|r| r.strip_suffix(".deb"))
            .is_some_and(arch_ok)
        {
            named.push(format!("{}/{name}", apt::ARCHIVES));
        }
    }
    named.sort();
    let from = named.iter().find(|p| {
        checks::trusted(p, Want::PackageFile, Refusal::InsecurePath).is_ok()
            && dpkg::identity(p, &want.package).as_ref() == Ok(want)
    })?;
    let to = format!("{dir}/cache.deb");
    copy_in(from, &to).then_some(to)
}

/// `apt-get download <package>=<version>` in `dir` (apt checks the archive
/// against the repository's signed index).
fn by_download(package: &str, version: &str, dir: &str) -> Option<String> {
    let ran = apt::run_program(
        apt::APT_GET,
        &apt::fetch_args(&format!("{package}={version}")),
        Out::Inherit,
        Some(apt::DOWNLOAD_TIME),
        Some(dir),
        &[],
    );
    if !ran.is_ok_and(|r| r.status.success()) {
        return None;
    }
    only_deb(dir)
}

/// `dpkg-repack <package>` in `dir`, also its `TMPDIR`. A host without
/// `dpkg-repack` has no rebuild; one whose `dpkg-repack` or `perl` is not
/// root's alone refuses the request (`insecure_path`).
fn by_repack(package: &str, dir: &str) -> Result<Option<String>, Fail> {
    if std::fs::symlink_metadata(DPKG_REPACK)
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    {
        note("dpkg-repack is not installed: no rebuild");
        return Ok(None);
    }
    for exe in [DPKG_REPACK, PERL] {
        checks::trusted(exe, Want::Executable, Refusal::InsecurePath)?;
    }
    note(&format!("rebuilding {package} with dpkg-repack"));
    let ran = apt::run_program(
        DPKG_REPACK,
        &[package.to_owned()],
        Out::Inherit,
        Some(REPACK_TIME),
        Some(dir),
        &[("TMPDIR", dir)],
    );
    if !ran.is_ok_and(|r| r.status.success()) {
        return Ok(None);
    }
    Ok(only_deb(dir))
}

/// Moves the staged `path` into the run directory `dir` as
/// `<sha256>.deb`, if it is a root-owned regular file no group or other
/// can write whose `dpkg-deb --show` is `want`, and fits in `room`.
/// `None`: not usable, the next source is tried.
fn place(path: &str, dir: &str, want: &dpkg::Identity, room: u64) -> Result<Option<Placed>, Stop> {
    if checks::trusted(path, Want::PackageFile, Refusal::InsecurePath).is_err() {
        return Ok(None);
    }
    match dpkg::identity(path, &want.package) {
        Ok(i) if i == *want => {}
        Ok(i) => {
            note(&format!(
                "not {} {} {}: an archive of {} {} {}",
                want.package, want.version, want.architecture, i.package, i.version, i.architecture
            ));
            return Ok(None);
        }
        Err(_) => return Ok(None),
    }
    let (Some(sha), Ok(meta)) = (sha256_file(path), std::fs::symlink_metadata(path)) else {
        return Ok(None);
    };
    let size = meta.len();
    if size > room {
        return Err((Fail::new(Refusal::BackupLimit), Some(want.package.clone())));
    }
    // Every kept file 0600, whatever the source left (a download keeps
    // apt's mode).
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .map_err(|_| (io(path), None))?;
    // Its data durable before it is published (review P168-C2), whatever
    // its source: the hash read its bytes, it did not flush them.
    let synced = fault("archive-sync").is_ok()
        && checks::open_regular(path)
            .and_then(|f| f.sync_all())
            .is_ok();
    if !synced {
        return Err((io(path), None));
    }
    let to = format!("{dir}/{sha}.deb");
    std::fs::rename(path, &to).map_err(|_| (io(&to), None))?;
    let placed = sync_dir(dir).and_then(|()| {
        if sha256_file(&to).as_deref() == Some(sha.as_str()) {
            Ok(())
        } else {
            Err(unusable(&to))
        }
    });
    if let Err(f) = placed {
        remove(&to);
        return Err((f, None));
    }
    Ok(Some(Placed { sha256: sha, size }))
}

/// A kept `.deb` that is `want`, from the first source that gives a usable
/// one (DESIGN 14.13's order), placed in `dir`; each source works in its
/// own staging subdirectory of `staging`.
fn obtain(want: &dpkg::Identity, dir: &str, staging: &str, room: u64) -> Result<KeptFile, Stop> {
    let dpkg::Identity {
        package,
        version,
        architecture,
    } = want;
    for (n, source) in [
        DebSource::Saved,
        DebSource::Cache,
        DebSource::Download,
        DebSource::Rebuilt,
    ]
    .into_iter()
    .enumerate()
    {
        let sub = format!("{staging}/{package}.{n}");
        DirBuilder::new()
            .mode(0o700)
            .create(&sub)
            .map_err(|_| (io(&sub), None))?;
        let staged = match source {
            DebSource::Saved => from_store(want, &sub),
            DebSource::Cache => from_cache(want, &sub),
            DebSource::Download => by_download(package, version, &sub),
            DebSource::Rebuilt => by_repack(package, &sub).map_err(|f| (f, None))?,
        };
        if let Some(path) = staged
            && let Some(Placed { sha256, size }) = place(&path, dir, want, room)?
        {
            note(&format!(
                "kept {package} {version} {architecture} ({source:?})"
            ));
            return Ok(KeptFile {
                package: package.clone(),
                version: version.clone(),
                sha256,
                size,
                source,
                architecture: Some(architecture.clone()),
            });
        }
        remove(&sub);
    }
    note(&format!(
        "no .deb of {package} {version} {architecture} from any source"
    ));
    Err((Fail::new(Refusal::NoRestoreMaterial), Some(package.clone())))
}

fn still_kept(k: &KeptFile, dir: &str, all: &[PackageStatus]) -> Result<(), Stop> {
    let path = format!("{dir}/{}.deb", k.sha256);
    let no = |code: Refusal, why: &str| {
        note(&format!("the kept {} {}: {why}", k.package, k.version));
        Err((Fail::new(code), Some(k.package.clone())))
    };
    if k.architecture.is_none() {
        return no(
            Refusal::ArchitectureUnrecorded,
            "the architecture installed when it was kept is not recorded",
        );
    }
    let material = Refusal::NoRestoreMaterial;
    if sha256_file(&path).as_deref() != Some(k.sha256.as_str()) {
        return no(material, "not the bytes the manifest names");
    }
    if !dpkg::identity(&path, &k.package).is_ok_and(|i| k.is(&i)) {
        return no(material, "not an archive of the package as recorded");
    }
    match on_disk(all, &k.package)[..] {
        [s] if s.version == k.version && Some(&s.architecture) != k.architecture.as_ref() => {
            no(material, "not of the installed architecture")
        }
        [] | [_] => Ok(()),
        _ => no(material, "the package is on disk for two architectures"),
    }
}

/// Adds every package of `packages` the manifest does not cover yet;
/// `added` gathers the files placed, for undoing a failure.
fn add(
    m: &mut Manifest,
    dir: &str,
    staging: &str,
    packages: &[String],
    added: &mut Vec<String>,
) -> Result<(), Stop> {
    let all = apt::statuses()?;
    for k in &m.debs {
        if k.architecture.is_none() || packages.contains(&k.package) {
            still_kept(k, dir, &all)?;
        }
    }
    // The limit is shared with the paths' stored contents (Part D2a).
    let mut used: u64 = m.stored_bytes();
    for p in packages {
        if m.covers(p) {
            continue;
        }
        if m.debs.len() + m.absent.len() >= MAX_COVERED {
            return Err((Fail::new(Refusal::BackupLimit), Some(p.clone())));
        }
        match prior(&all, p)? {
            Prior::Absent { config_files } => {
                note(&format!("{p} is absent"));
                m.absent.push(p.clone());
                if config_files {
                    m.config_files.push(p.clone());
                }
            }
            Prior::Installed {
                version,
                architecture,
            } => {
                let want = dpkg::Identity {
                    package: p.clone(),
                    version,
                    architecture,
                };
                let kept = obtain(&want, dir, staging, ITEM_LIMIT.saturating_sub(used))?;
                used = used.saturating_add(kept.size);
                added.push(format!("{dir}/{}.deb", kept.sha256));
                m.debs.push(kept);
            }
        }
    }
    m.sort();
    Ok(())
}

/// When a run's first backup is committed: the item's other runs beyond
/// the newest [`KEEP_RUNS`] (this one counted) are removed, and so is any
/// other run directory without a manifest (a first backup that never
/// committed; the lock rules out one in progress).
fn prune(key_dir: &str, key_hex: &str, current: &str) {
    let Ok(rd) = std::fs::read_dir(key_dir) else {
        note("the item's backups cannot be listed: none pruned");
        return;
    };
    // PLAN Task 33 Batch 3: the backup of the item's last successful update
    // is never pruned, nor counted among the last 3.
    let Ok(kept) = kept_run(key_dir) else {
        note("the item's kept backup cannot be established: none pruned");
        return;
    };
    let mut runs: Vec<(i64, String)> = Vec::new();
    for e in rd.flatten() {
        let Ok(name) = e.file_name().into_string() else {
            continue;
        };
        let path = format!("{key_dir}/{name}");
        let dir = std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_dir());
        if name == current || !dir || kept.as_deref() == Some(name.as_str()) {
            continue;
        }
        match read_manifest(&path, key_hex, &name) {
            Ok(Some((m, _))) => runs.push((m.created_at, name)),
            Ok(None) => {
                note(&format!("removing {name}: a backup that never committed"));
                remove(&path);
            }
            Err(_) => note(&format!("kept {name}: its manifest cannot be read")),
        }
    }
    runs.sort_by(|a, b| b.cmp(a));
    for (_, name) in runs.into_iter().skip(KEEP_RUNS - 1) {
        let path = format!("{key_dir}/{name}");
        if let Ok(Some((m, _))) = read_manifest(&path, key_hex, &name)
            && let Err(f) = crate::docker::prune_images(&m)
        {
            note(&format!(
                "kept {name}: image cleanup refused ({})",
                f.code.as_str()
            ));
            continue;
        }
        note(&format!("removing the item's older backup {name}"));
        remove(path);
    }
    let _ = sync_dir(key_dir);
}

/// What a `backup` adds to the run's manifest.
#[derive(Clone, Copy)]
enum Adding<'a> {
    Packages(&'a [String]),
    /// PLAN Task 27 Part D2a.
    Paths(&'a [String]),
    Compose(&'a str, &'a [String]),
}

/// `backup apt` and `backup path` (see the module): the report of the
/// manifest as written.
fn take(
    id: &str,
    run_id: &str,
    item_id: &str,
    key: &str,
    prev: Option<&str>,
    adding: Adding<'_>,
) -> Result<BackupReport, Stop> {
    if !path_id_ok(run_id) || !item_key_ok(key) {
        return Err((Fail::new(Refusal::BadArgument), None));
    }
    let f = |f: Fail| (f, None);
    checks::trusted(STATE_DIR, Want::RootDir, Refusal::InsecurePath).map_err(f)?;
    // The lock first (it is outside `backup/`): every level's entry is
    // then synced under it, each time (review P169-C1).
    let _lock = lock().map_err(f)?;
    ensure_dir(BACKUP_DIR).map_err(f)?;
    let kdir = key_dir(key);
    ensure_dir(&kdir).map_err(f)?;
    let rdir = run_dir(key, run_id);
    let existing = match std::fs::symlink_metadata(&rdir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return Err(f(io(&rdir))),
        Ok(m) if m.file_type().is_dir() => {
            checks::trusted(&rdir, Want::PrivateDir, Refusal::InsecurePath).map_err(f)?;
            read_manifest(&rdir, hex_of(key), run_id).map_err(f)?
        }
        Ok(_) => return Err(f(unusable(&rdir))),
    };
    if existing.as_ref().map(|(_, d)| d.as_str()) != prev {
        note("the run's manifest is not the one the desk named");
        return Err(f(Fail::new(Refusal::ManifestChanged)));
    }
    let first = existing.is_none();
    let mut m = match existing {
        Some((m, _)) if m.item_id != item_id => {
            return Err(f(unusable(&format!("{rdir}/{MANIFEST}"))));
        }
        Some((m, _)) => {
            // The run directory's entry and the directory itself, so an
            // earlier commit whose syncs failed is durable before anything
            // more is done (review P168-C4, P169-C1).
            sync_entry(&kdir).map_err(f)?;
            sync_dir(&rdir).map_err(f)?;
            m
        }
        None => Manifest::new(key, run_id, item_id),
    };
    let staging = format!("{rdir}/.staging-{id}");
    let mut added = Vec::new();
    let built = (|| {
        if first {
            // A first backup that never committed left this, or nothing.
            remove(&rdir);
            ensure_dir(&rdir).map_err(f)?;
        }
        clean(&rdir, &m).map_err(f)?;
        DirBuilder::new()
            .mode(0o700)
            .create(&staging)
            .map_err(|_| f(io(&staging)))?;
        match adding {
            Adding::Packages(p) => add(&mut m, &rdir, &staging, p, &mut added),
            Adding::Paths(p) => crate::paths::add(&mut m, &rdir, &staging, p, &mut added),
            Adding::Compose(file, services) => {
                crate::docker::keep(&mut m, file, services).map_err(f)
            }
        }?;
        // The manifest within its bound, else the request is refused
        // (Part D2a: a path's entries are bounded by number, their sizes by
        // this).
        let body = serde_json::to_vec(&m).map_err(|_| f(io(&rdir)))?.len() as u64;
        if body > MAX_MANIFEST {
            return Err(f(Fail::new(Refusal::BackupLimit)));
        }
        Ok(())
    })();
    remove(&staging);
    // Before the commit point, a failure undoes everything this request
    // added: its files, and a run directory it made (review P168-C4).
    let undo = |added: &[String]| {
        for p in added {
            remove(p);
        }
        if first {
            remove(&rdir);
            let _ = sync_dir(&kdir);
        } else {
            let _ = sync_dir(&rdir);
        }
    };
    if let Err(e) = built {
        undo(&added);
        return Err(e);
    }
    // The intent record (review P169-C2): this request's outcome, durable
    // before the rename, as the new manifest's report marked unconfirmed,
    // so a crash after the commit point leaves `status` what to reconcile.
    let intent =
        |digest: &str| crate::state::write_outcome(id, &outcome_of(Ok(m.report(digest, true))));
    match write_manifest(&rdir, &m, intent) {
        Err(fail) => {
            note("the manifest could not be written: it is as it was");
            undo(&added);
            Err(f(fail))
        }
        Ok(Commit::Done(digest)) => {
            if first {
                prune(&kdir, hex_of(key), run_id);
            }
            Ok(m.report(&digest, false))
        }
        Ok(Commit::Unconfirmed(digest)) => {
            // The commit point is passed: this is the manifest now, so the
            // desk is told its digest, marked unconfirmed (review P168-C4).
            note("the manifest is committed, but its directory could not be synced");
            if first {
                prune(&kdir, hex_of(key), run_id);
            }
            Ok(m.report(&digest, true))
        }
    }
}

/// `backup apt` (see the module): complete, unchanged, with the report or
/// the refusal.
pub(crate) fn backup(
    id: &str,
    run_id: &str,
    item_id: &str,
    key: &str,
    prev: Option<&str>,
    packages: &[String],
) -> Outcome {
    finished(take(
        id,
        run_id,
        item_id,
        key,
        prev,
        Adding::Packages(packages),
    ))
}

/// `backup path` (PLAN Task 27 Part D2a; see the module and
/// [`crate::paths`]): complete, unchanged, with the report or the refusal.
pub(crate) fn backup_paths(
    id: &str,
    run_id: &str,
    item_id: &str,
    key: &str,
    prev: Option<&str>,
    paths: &[String],
) -> Outcome {
    finished(take(id, run_id, item_id, key, prev, Adding::Paths(paths)))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn backup_compose(
    id: &str,
    run_id: &str,
    item_id: &str,
    key: &str,
    prev: Option<&str>,
    file: &str,
    services: &[String],
) -> Outcome {
    finished(take(
        id,
        run_id,
        item_id,
        key,
        prev,
        Adding::Compose(file, services),
    ))
}

fn finished(taken: Result<BackupReport, Stop>) -> Outcome {
    match &taken {
        Ok(r) => note(&format!(
            "the run's manifest covers {} packages and {} paths",
            r.packages.len(),
            r.paths.len()
        )),
        Err((fail, package)) => note(&format!(
            "refused: {} {} {}",
            fail.code.as_str(),
            fail.detail.as_deref().unwrap_or("-"),
            package.as_deref().unwrap_or("-")
        )),
    }
    outcome_of(taken)
}

/// A `backup`'s outcome: complete, unchanged, with the report or the
/// refusal.
fn outcome_of(taken: Result<BackupReport, Stop>) -> Outcome {
    let mut o = Outcome {
        verb: "backup".to_owned(),
        effect_set: None,
        changed: false,
        complete: true,
        refused: None,
        parser_mismatch: false,
        package: None,
        pending: None,
        kept: None,
        backup: None,
        paths: None,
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
    };
    match taken {
        Ok(r) => o.backup = Some(r),
        Err((fail, package)) => {
            o.refused = Some(Refused {
                code: fail.code,
                detail: fail.detail.filter(|d| detail_path_ok(d)),
            });
            o.package = package;
        }
    }
    o
}

/// `status`'s reconciliation of a `backup` whose stored outcome is its
/// intent record or an unconfirmed report (review P169-C2), once its
/// request is no longer running: `key`, `prev` (the manifest it named) and
/// the ids are the signed request's own, `report` the stored one. Taken
/// without waiting for the backup lock: held, `None` (the outcome is
/// reported as it is). Then the run's manifest decides:
/// - its SHA-256 is the report's: the rename happened and survived; its
///   entry in the item's directory and the run directory are synced, and
///   the report is confirmed (`None` if a sync fails: still unconfirmed);
/// - it is `prev`'s, or there is none and `prev` was none: the rename
///   never happened or did not survive, so the manifest is unchanged, and
///   the outcome is a refusal (`io`, naming the manifest);
/// - anything else (another manifest, one that cannot be read or is of
///   another item): `backup_unusable`.
///
/// The caller rewrites the request's outcome with the answer, under the
/// request's lock. It writes nothing to standard output, which is
/// `status`'s answer.
pub(crate) fn reconcile(
    run_id: &str,
    item_id: &str,
    key: &str,
    prev: Option<&str>,
    report: &BackupReport,
) -> Option<Outcome> {
    if !path_id_ok(run_id) || !item_key_ok(key) {
        return None;
    }
    checks::trusted(STATE_DIR, Want::RootDir, Refusal::InsecurePath).ok()?;
    let _held = lock().ok()?;
    let kdir = key_dir(key);
    let rdir = run_dir(key, run_id);
    let path = format!("{rdir}/{MANIFEST}");
    let now = read_manifest(&rdir, hex_of(key), run_id);
    let unchanged = || outcome_of(Err((Fail::at(Refusal::Io, &path), None)));
    match now {
        Ok(Some((m, d))) if d == report.manifest_sha256 && m.item_id == item_id => {
            if fault("reconcile-sync").is_err()
                || sync_dir(&kdir).is_err()
                || sync_dir(&rdir).is_err()
            {
                return None;
            }
            Some(outcome_of(Ok(BackupReport {
                unconfirmed: false,
                ..report.clone()
            })))
        }
        Ok(Some((_, d))) if Some(d.as_str()) == prev => Some(unchanged()),
        Ok(None) if prev.is_none() => Some(unchanged()),
        _ => Some(outcome_of(Err((unusable(&path), None)))),
    }
}

/// A run's backup, read for its restore: the manifest, and where its files
/// are.
///
/// It holds the backup lock (review P168-C3) for as long as it lives,
/// which is the whole restore: its simulation, checks, the package step,
/// the trigger stage, the live check and the check after it. A `backup`
/// meanwhile, which could prune this run or extend its manifest, finds the
/// lock held and refuses (`apt_locked`) without changing anything.
pub(crate) struct Restorable {
    pub manifest: Manifest,
    pub dir: String,
    _lock: File,
}

impl Restorable {
    pub(crate) fn path(&self, d: &KeptFile) -> String {
        format!("{}/{}.deb", self.dir, d.sha256)
    }
}

/// Which stored files a restore checks before it changes anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Blobs {
    /// The kept `.deb` files (the apt `restore`).
    Debs,
    /// The paths' stored contents (`restore path`, PLAN Task 27 Part D2a).
    Files,
    /// None (`discard-replaced`, which only removes what a restore set
    /// aside).
    Skip,
}

/// The run's own backup for `restore` (see the module): its manifest must
/// be the one the desk named (`digest`), of this run, item and key, and
/// every stored file `blobs` names still the bytes it names, of its size,
/// root's alone.
pub(crate) fn open_for_restore(
    run_id: &str,
    item_id: &str,
    key: &str,
    digest: &str,
    blobs: Blobs,
) -> Result<Restorable, Fail> {
    if !path_id_ok(run_id) || !item_key_ok(key) {
        return Err(Fail::new(Refusal::BadArgument));
    }
    checks::trusted(STATE_DIR, Want::RootDir, Refusal::InsecurePath)?;
    let kdir = key_dir(key);
    let rdir = run_dir(key, run_id);
    for d in [BACKUP_DIR, kdir.as_str(), rdir.as_str()] {
        if std::fs::symlink_metadata(d).is_err() {
            return Err(unusable(d));
        }
        checks::trusted(d, Want::PrivateDir, Refusal::InsecurePath)?;
    }
    let held = lock()?;
    let (m, d) = read_manifest(&rdir, hex_of(key), run_id)?
        .ok_or_else(|| unusable(&format!("{rdir}/{MANIFEST}")))?;
    if d != digest {
        return Err(Fail::new(Refusal::ManifestChanged));
    }
    if m.item_id != item_id {
        return Err(unusable(&format!("{rdir}/{MANIFEST}")));
    }
    let r = Restorable {
        manifest: m,
        dir: rdir,
        _lock: held,
    };
    let stored: BTreeSet<(String, u64)> = match blobs {
        Blobs::Debs => r
            .manifest
            .debs
            .iter()
            .map(|k| (r.path(k), k.size))
            .collect(),
        Blobs::Files => r
            .manifest
            .paths
            .iter()
            .flat_map(crate::paths::KeptPath::blobs)
            .map(|(sha, size)| (crate::paths::blob_path(&r.dir, sha), size))
            .collect(),
        Blobs::Skip => BTreeSet::new(),
    };
    for (p, want) in &stored {
        let sha = p
            .rsplit_once('/')
            .and_then(|(_, n)| n.split_once('.'))
            .map(|(s, _)| s);
        let size = std::fs::symlink_metadata(p).map(|m| m.len()).ok();
        if sha256_file(p).as_deref() != sha || size != Some(*want) {
            return Err(unusable(p));
        }
    }
    if blobs == Blobs::Debs {
        restorable_archives(&r)?;
    }
    Ok(r)
}

fn restorable_archives(r: &Restorable) -> Result<(), Fail> {
    for k in &r.manifest.debs {
        let path = r.path(k);
        if k.architecture.is_none() {
            note(&format!(
                "the kept {} {}: the architecture installed when it was kept is not recorded: \
                 nothing is restored",
                k.package, k.version
            ));
            return Err(Fail::at(Refusal::ArchitectureUnrecorded, &path));
        }
        let i = dpkg::identity(&path, &k.package).map_err(|_| unusable(&path))?;
        if !k.is(&i) {
            note(&format!(
                "the kept {} {} is an archive of {} {} {}: nothing is restored",
                k.package, k.version, i.package, i.version, i.architecture
            ));
            return Err(unusable(&path));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept(p: &str, v: &str, sha: char, size: u64) -> KeptFile {
        KeptFile {
            package: p.into(),
            version: v.into(),
            sha256: sha.to_string().repeat(64),
            size,
            source: DebSource::Cache,
            architecture: None,
        }
    }

    fn manifest() -> Manifest {
        Manifest {
            format: 1,
            item_key: format!("item1-sha256:{}", "0c".repeat(32)),
            run_id: "run-1".into(),
            item_id: "item-1".into(),
            created_at: 1_800_000_000,
            debs: vec![
                kept("demo-tool", "1.0-1", 'a', 100),
                kept("libdemo1", "2.0-1", 'b', 200),
            ],
            absent: vec!["demo-new".into()],
            config_files: Vec::new(),
            paths: Vec::new(),
            compose: None,
        }
    }

    #[test]
    fn manifests_as_written() {
        let m = manifest();
        assert!(m.valid());
        assert!(m.covers("demo-new") && m.covers("libdemo1") && !m.covers("demo-other"));
        let r = m.report(&"d".repeat(64), false);
        assert!(r.valid());
        assert_eq!(
            r.packages
                .iter()
                .map(|c| (c.package.as_str(), c.version.as_deref()))
                .collect::<Vec<_>>(),
            [
                ("demo-new", None),
                ("demo-tool", Some("1.0-1")),
                ("libdemo1", Some("2.0-1"))
            ]
        );
        let bad: Vec<fn(&mut Manifest)> = vec![
            |m| m.format = 2,
            |m| m.item_key = "apt:demo-tool".into(),
            |m| m.run_id = "..".into(),
            |m| m.run_id = ".hidden".into(),
            |m| m.created_at = 0,
            |m| m.debs.reverse(),
            |m| m.debs[1].sha256 = "a".repeat(64),
            |m| m.debs[0].sha256 = "A".repeat(64),
            |m| m.debs[0].version = "-1".into(),
            |m| m.absent.push("demo-tool".into()),
            |m| m.absent = vec!["zz".into(), "demo-new".into()],
            |m| m.debs[0].size = ITEM_LIMIT,
            |m| m.debs[0].size = u64::MAX,
            |m| m.config_files.push("demo-tool".into()),
            |m| m.config_files.push("demo-other".into()),
            |m| m.debs[0].architecture = Some("no arch".into()),
        ];
        for (i, f) in bad.iter().enumerate() {
            let mut m = manifest();
            f(&mut m);
            assert!(!m.valid(), "{i}");
        }
        // Up to the limits exactly.
        let mut m = manifest();
        m.debs[0].size = ITEM_LIMIT - 200;
        assert!(m.valid());
    }

    #[test]
    fn kept_paths() {
        let sha = "e".repeat(64);
        let key = "0c".repeat(32);
        assert!(kept_path_ok(
            &format!("{BACKUP_DIR}/{key}/run-1/{sha}.deb"),
            &sha
        ));
        for bad in [
            format!("{BACKUP_DIR}/{key}/run-1/{}.deb", "f".repeat(64)),
            format!("{BACKUP_DIR}/{key}/../{sha}.deb"),
            format!("{BACKUP_DIR}/{key}/.x/{sha}.deb"),
            format!("{BACKUP_DIR}/demo/run-1/{sha}.deb"),
            format!("{BACKUP_DIR}/{key}/run-1/sub/{sha}.deb"),
            format!("/var/cache/apt/archives/{sha}.deb"),
            format!("{BACKUP_DIR}/{key}/run-1/{sha}"),
        ] {
            assert!(!kept_path_ok(&bad, &sha), "{bad}");
        }
    }

    #[test]
    fn prior_versions_from_dpkgs_database() {
        let st = |p: &str, v: &str, a: &str| PackageStatus {
            package: p.into(),
            version: v.into(),
            abbrev: a.as_bytes().try_into().unwrap(),
            pending: Vec::new(),
            awaited: Vec::new(),
            provides: Vec::new(),
            binary: p.into(),
            architecture: "amd64".into(),
        };
        let all = [
            st("demo-tool", "1.0-1", "ii "),
            st("demo-conf", "0.9", "rc "),
            st("demo-held", "1.0", "hi "),
            st("demo-half", "1.0", "iU "),
            st("libmulti1", "1.0", "ii "),
            st("libmulti1", "1.0", "ii "),
        ];
        assert_eq!(
            prior(&all, "demo-tool"),
            Ok(Prior::Installed {
                version: "1.0-1".into(),
                architecture: "amd64".into()
            })
        );
        assert_eq!(
            prior(&all, "demo-conf"),
            Ok(Prior::Absent { config_files: true })
        );
        assert_eq!(
            prior(&all, "demo-none"),
            Ok(Prior::Absent {
                config_files: false
            })
        );
        for (p, code) in [
            ("demo-held", Refusal::NotInstalled),
            ("demo-half", Refusal::NotInstalled),
            ("libmulti1", Refusal::NoRestoreMaterial),
        ] {
            assert_eq!(prior(&all, p).unwrap_err().0.code, code, "{p}");
        }
        let of = |v: &str, a: &str, architecture: &str| PackageStatus {
            architecture: architecture.into(),
            ..st("demo-two", v, a)
        };
        assert_eq!(
            prior(
                &[of("0.9", "rc ", "i386"), of("1.0", "ii ", "all")],
                "demo-two"
            ),
            Ok(Prior::Installed {
                version: "1.0".into(),
                architecture: "all".into()
            }),
            "the instance on disk, not the record of configuration files"
        );
        assert_eq!(
            prior(&[of("1.0", "rc ", "i386")], "demo-two"),
            Ok(Prior::Absent { config_files: true })
        );
        assert_eq!(
            prior(&[of("1.0", "ii ", "")], "demo-two")
                .unwrap_err()
                .0
                .code,
            Refusal::PackageQueryFailed
        );
        let mut pending = st("demo-trig", "1.0", "ii ");
        pending.pending = vec!["demo-trigger".into()];
        assert_eq!(
            prior(&[pending], "demo-trig").unwrap_err().0.code,
            Refusal::NotInstalled
        );
    }
    /// PLAN Task 27 Part D2a: a manifest with paths. An apt-only one keeps
    /// Part D1's bytes (no `paths`); one with paths is valid as written;
    /// the 2 GiB limit counts the `.deb` files and each path content once.
    #[test]
    fn manifests_with_paths() {
        use crate::paths::{Entry, KeptPath};
        use ud_root_proto::PathKind;
        let text = serde_json::to_string(&manifest()).unwrap();
        assert!(!text.contains("paths"), "{text}");
        let file = |rel: &str, sha: char, size: u64| Entry {
            rel: rel.into(),
            kind: PathKind::File,
            mode: 0o644,
            uid: 0,
            gid: 0,
            mtime: 1_800_000_000,
            mtime_nsec: 0,
            size: Some(size),
            sha256: Some(sha.to_string().repeat(64)),
            target: None,
            xattrs: Vec::new(),
        };
        let dir = Entry {
            kind: PathKind::Directory,
            size: None,
            sha256: None,
            ..file("", 'a', 0)
        };
        let mut m = manifest();
        m.paths = vec![KeptPath {
            path: "/opt/demo".into(),
            entries: vec![dir, file("a", 'e', 7), file("b", 'e', 7)],
        }];
        assert!(m.valid());
        assert_eq!(m.stored_bytes(), 300 + 7);
        assert_eq!(m.report(&"d".repeat(64), false).paths[0].size, 14);
        // Up to the limit, the content once.
        m.debs[0].size = ITEM_LIMIT - 200 - 7;
        assert!(m.valid());
        m.debs[0].size += 1;
        assert!(!m.valid());
        let mut nested = manifest();
        nested.paths = vec![
            KeptPath {
                path: "/opt".into(),
                entries: Vec::new(),
            },
            KeptPath {
                path: "/opt/demo".into(),
                entries: Vec::new(),
            },
        ];
        assert!(!nested.valid());
    }
}
