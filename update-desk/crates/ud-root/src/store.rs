//! `apt-keep <pkg>=<ver>…`: the saved `.deb` store (PLAN Task 27 Part C2b;
//! DESIGN 14.13, decision 41; DESIGN 14.4 *As built (Part C2b)*).
//!
//! **Layout** (**designer's call**): `/var/lib/update-desk/debs/`, which
//! must exist, root-owned, mode 0700 or narrower, under root-owned
//! directories (Part E's bundle makes it). Each saved package is
//! `<sha256>.deb` with a sidecar `<sha256>.json` holding its package,
//! version, architecture, SHA-256 and size; files are named by content, so
//! a backup manifest (Part D) names a file by its SHA-256. `.lock` is the
//! store's lock (`flock`, held for the whole step, so two `apt-keep`s never
//! interleave); `.staging-<id>/` is the request's own download directory,
//! mode 0700, removed at the end. Anything else is left alone and never
//! read.
//!
//! **One package** (**designer's call**): its version must be the one
//! installed, or the whole request refuses as `not_installed` before
//! anything is downloaded. Already saved with a matching hash: kept as it
//! is. Otherwise `apt-get download <pkg>=<ver>` in the staging directory
//! (apt verifies the archive against the repository's signed index); the
//! one file there under apt's archive name, a root-owned regular file no
//! group or other can write, whose `dpkg-deb --show` is the package and
//! version, of the installed architecture; its SHA-256 and size; the
//! sidecar written atomically, then the file renamed in (the same file
//! system), then the directory synced. A sidecar without its file, or one
//! that disagrees with it, is not an entry.
//!
//! **The 2 GiB limit and eviction** (**designer's call**): before the
//! first save, every entry whose version is no longer installed and whose
//! SHA-256 no kept backup names is removed. Kept backups are
//! [`crate::backup`]'s (PLAN Task 27 Part D1), read by [`backup_names`]
//! with the same reader the restore uses. If a backup manifest cannot be
//! read, it is taken to name everything, so nothing is removed.
//! A package whose file would take the store above 2 GiB is not saved
//! (`no_room`); the others go on. Each package's result is in the outcome.
//! A file replacing one already at its name (a corrupt copy of the same
//! content) is charged only the difference; after any failure once the
//! sidecar is written, the store is listed again before the next package,
//! so the count is of the files present (review P161-C2). If that listing
//! fails, the count is unknown for the rest of the request, and every
//! later package that would need a save is `no_room` before anything is
//! downloaded, whatever its size (review P162-C2).

use std::collections::BTreeSet;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

use serde::{Deserialize, Serialize};
use ud_root_proto::grammar::{deb_package_ok, deb_version_ok};
use ud_root_proto::{KeepResult, Kept, Outcome, Refusal, Refused};

use crate::Fail;
use crate::apt::{self, Out, arch_ok, quoted};
use crate::checks::{self, Want};
use crate::units::dpkg;
use crate::verify::sha256_file;

/// The store (DESIGN 14.13).
pub(crate) const DEBS_DIR: &str = "/var/lib/update-desk/debs";
/// The store's limit per host (DESIGN 14.13: 2 GiB).
pub(crate) const STORE_LIMIT: u64 = 2 << 30;
/// Bounds (**designer's calls**): entries read in the store, and one
/// sidecar's size.
const MAX_ENTRIES: usize = 65_536;
const MAX_SIDECAR: u64 = 64 * 1024;

/// `<sha256>.json`: what a saved file is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Sidecar {
    pub package: String,
    pub version: String,
    pub arch: String,
    pub sha256: String,
    pub size: u64,
}

fn hex64(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl Sidecar {
    fn valid(&self) -> bool {
        deb_package_ok(&self.package)
            && deb_version_ok(&self.version)
            && arch_ok(&self.arch)
            && hex64(&self.sha256)
    }
}

pub(crate) fn deb_path(sha: &str) -> String {
    format!("{DEBS_DIR}/{sha}.deb")
}

fn sidecar_path(sha: &str) -> String {
    format!("{DEBS_DIR}/{sha}.json")
}

fn note(line: &str) {
    let _ = writeln!(std::io::stdout(), "ud-root: apt-keep: {line}");
}

fn io(path: &str) -> Fail {
    Fail::at(Refusal::Io, path)
}

fn sync_store() -> Result<(), Fail> {
    checks::sync_dir(DEBS_DIR).map_err(|_| io(DEBS_DIR))
}

/// The store's entries (each sidecar that agrees with its file) and the
/// size of every `<sha256>.deb` in it, entry or not. Only those two name
/// shapes are read. For either, a failure to read its metadata, or a
/// sidecar's bytes, is an error, not an absence (review P162-C2): the
/// count is of the files present or it is not established. A sidecar
/// whose content is not a valid record of its own name is no entry.
pub(crate) fn inventory() -> Result<(Vec<Sidecar>, u64), Fail> {
    let rd = std::fs::read_dir(DEBS_DIR).map_err(|_| io(DEBS_DIR))?;
    let mut entries = Vec::new();
    let mut total: u64 = 0;
    for (n, e) in rd.enumerate() {
        if n >= MAX_ENTRIES {
            return Err(Fail::at(Refusal::UnitCheckLimit, DEBS_DIR));
        }
        let e = e.map_err(|_| io(DEBS_DIR))?;
        let Ok(name) = e.file_name().into_string() else {
            continue;
        };
        let deb = name.strip_suffix(".deb").filter(|s| hex64(s));
        let side = name.strip_suffix(".json").filter(|s| hex64(s));
        if deb.is_none() && side.is_none() {
            continue;
        }
        let path = format!("{DEBS_DIR}/{name}");
        metadata_hook(&name).map_err(|()| io(&path))?;
        let m = std::fs::symlink_metadata(&path).map_err(|_| io(&path))?;
        if !m.file_type().is_file() {
            continue;
        }
        let Some(sha) = side else {
            total = total.saturating_add(m.len());
            continue;
        };
        let raw = checks::open_regular(&path)
            .and_then(|f| checks::read_capped(f, MAX_SIDECAR))
            .map_err(|_| io(&path))?;
        let read = raw
            .and_then(|b| serde_json::from_slice::<Sidecar>(&b).ok())
            .filter(|s| s.valid() && s.sha256 == sha);
        let Some(s) = read else {
            continue;
        };
        let file = deb_path(sha);
        match std::fs::symlink_metadata(&file) {
            Ok(f) if f.file_type().is_file() && f.len() == s.size => entries.push(s),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(io(&file)),
        }
    }
    Ok((entries, total))
}

/// The SHA-256 values the kept backups name: [`crate::backup::kept_shas`],
/// which reads the backup tree as Part D1 lays it out
/// (`backup/<key>/<run>/manifest.json`) with the same reader the restore
/// uses. `None`, any entry it cannot read as a committed manifest included,
/// is taken to name everything, so nothing is evicted.
pub(crate) fn backup_names() -> Option<BTreeSet<String>> {
    crate::backup::kept_shas()
}

/// Whether `package` is on disk at `version` (**designer's call**): its
/// files unpacked, as the unit check reads "installed" (installed,
/// unpacked, half-configured, half-installed, awaiting or pending
/// triggers), so the copy of what is on disk now is never evicted; a failed
/// query counts as installed, so nothing is evicted on it.
fn installed_at(package: &str, version: &str) -> bool {
    match dpkg::status(package) {
        Ok(Some(s)) => s.installed() && s.version == version,
        Ok(None) => false,
        Err(_) => true,
    }
}

/// Removes every entry no longer installed that no kept backup names.
fn evict(entries: &mut Vec<Sidecar>, total: &mut u64) {
    let Some(names) = backup_names() else {
        note("a kept backup's manifest cannot be read: nothing is evicted");
        return;
    };
    entries.retain(|s| {
        if names.contains(&s.sha256) || installed_at(&s.package, &s.version) {
            return true;
        }
        // The file first: a sidecar without its file is no entry.
        if std::fs::remove_file(deb_path(&s.sha256)).is_err() {
            return true;
        }
        let _ = std::fs::remove_file(sidecar_path(&s.sha256));
        *total = total.saturating_sub(s.size);
        note(&format!("evicted {} {}", s.package, s.version));
        false
    });
    let _ = sync_store();
}

/// Writes `body` to `path` in the store whole: a temporary file, synced,
/// renamed over it.
fn replace(path: &str, body: &[u8]) -> Result<(), Fail> {
    let tmp = format!("{path}.tmp");
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&tmp)
        .map_err(|_| io(&tmp))?;
    f.write_all(body)
        .and_then(|()| f.sync_all())
        .map_err(|_| io(&tmp))?;
    drop(f);
    std::fs::rename(&tmp, path).map_err(|_| io(&tmp))?;
    sync_store()
}

fn result(package: &str, version: &str, result: KeepResult, sha256: Option<String>) -> Kept {
    Kept {
        package: package.to_owned(),
        version: version.to_owned(),
        result,
        sha256,
    }
}

/// The one file of `staging` under apt's archive name for `package` at
/// `version`, any architecture.
fn downloaded(staging: &str, package: &str, version: &str) -> Option<(String, String)> {
    let prefix = format!("{package}_{}_", quoted(version));
    let mut found = Vec::new();
    for e in std::fs::read_dir(staging).ok()? {
        let name = e.ok()?.file_name().into_string().ok()?;
        if let Some(arch) = name
            .strip_prefix(&prefix)
            .and_then(|r| r.strip_suffix(".deb"))
            .filter(|a| arch_ok(a))
        {
            found.push((format!("{staging}/{name}"), arch.to_owned()));
        }
    }
    match found.len() {
        1 => found.pop(),
        _ => None,
    }
}

/// `total` is the size of every saved file, `None` once it is unknown (a
/// listing after a failure failed, review P162-C2).
fn keep_one(
    staging: &str,
    package: &str,
    version: &str,
    architecture: &str,
    entries: &mut Vec<Sidecar>,
    total: &mut Option<u64>,
) -> Kept {
    let is_wanted = |path: &str| {
        dpkg::identity(path, package).is_ok_and(|i| {
            i.package == package && i.version == version && i.architecture == architecture
        })
    };
    if let Some(e) = entries.iter().find(|e| {
        e.package == package
            && e.version == version
            && sha256_file(&deb_path(&e.sha256)).as_deref() == Some(e.sha256.as_str())
            && is_wanted(&deb_path(&e.sha256))
    }) {
        return result(
            package,
            version,
            KeepResult::AlreadySaved,
            Some(e.sha256.clone()),
        );
    }
    // The count unknown: nothing more is saved (**designer's call**:
    // `no_room`, since the limit cannot be shown to hold).
    let Some(present) = *total else {
        note(&format!(
            "the store's size is unknown: no room for {package} {version}"
        ));
        return result(package, version, KeepResult::NoRoom, None);
    };
    let pin = format!("{package}={version}");
    let ran = apt::run_program(
        apt::APT_GET,
        &apt::fetch_args(&pin),
        Out::Inherit,
        Some(apt::DOWNLOAD_TIME),
        Some(staging),
        &[],
    );
    if !ran.is_ok_and(|r| r.status.success()) {
        return result(package, version, KeepResult::NotOffered, None);
    }
    let unconfirmed = || result(package, version, KeepResult::Unconfirmed, None);
    let Some((path, arch)) = downloaded(staging, package, version) else {
        return unconfirmed();
    };
    if checks::trusted(&path, Want::PackageFile, Refusal::InsecurePath).is_err()
        || !is_wanted(&path)
    {
        return unconfirmed();
    }
    let (Some(sha), Ok(meta)) = (sha256_file(&path), std::fs::symlink_metadata(&path)) else {
        return unconfirmed();
    };
    let size = meta.len();
    // A file already at the destination (a corrupt copy of this very
    // content, say) is replaced, so only the difference is charged (review
    // P161-C2).
    let existing = std::fs::symlink_metadata(deb_path(&sha))
        .ok()
        .filter(|m| m.file_type().is_file())
        .map_or(0, |m| m.len());
    let after = present.saturating_sub(existing).saturating_add(size);
    if after > STORE_LIMIT {
        let _ = std::fs::remove_file(&path);
        note(&format!("no room for {package} {version}"));
        return result(package, version, KeepResult::NoRoom, None);
    }
    let sidecar = Sidecar {
        package: package.to_owned(),
        version: version.to_owned(),
        arch,
        sha256: sha.clone(),
        size,
    };
    let saved = serde_json::to_vec(&sidecar)
        .map_err(|_| io(DEBS_DIR))
        .and_then(|b| replace(&sidecar_path(&sha), &b))
        .and_then(|()| std::fs::rename(&path, deb_path(&sha)).map_err(|_| io(DEBS_DIR)))
        .and_then(|()| after_rename())
        .and_then(|()| sync_store());
    if saved.is_err() {
        // What is in the store now, whichever step failed (the file may be
        // in place): the next package is judged against the files present
        // (review P161-C2).
        reconcile(entries, total);
        return unconfirmed();
    }
    *total = Some(after);
    entries.retain(|e| e.sha256 != sha);
    entries.push(sidecar);
    note(&format!("saved {package} {version}"));
    result(package, version, KeepResult::Saved, Some(sha))
}

/// The store listed again: its entries and the size of every saved file.
/// If it cannot be listed, the size is unknown (`None`) for the rest of
/// the request (review P162-C2, **designer's call**), so nothing more is
/// saved; the entries are kept as they were, for `already_saved`, which
/// confirms each file's hash and writes nothing.
fn reconcile(entries: &mut Vec<Sidecar>, total: &mut Option<u64>) {
    match inventory() {
        Ok((e, t)) => {
            *entries = e;
            *total = Some(t);
        }
        Err(_) => {
            note("the store cannot be listed again: its size is unknown");
            *total = None;
        }
    }
}

/// A test build's injected failure just after a file is renamed into the
/// store (`/hook/fail-store-after-rename` in the synthetic root); nothing
/// in a release build.
fn after_rename() -> Result<(), Fail> {
    #[cfg(feature = "test-hooks")]
    if crate::hooks::fail_store_after_rename() {
        return Err(io(DEBS_DIR));
    }
    Ok(())
}

/// A test build's injected failure to read the metadata of the store entry
/// `name`, once a failure after a rename has been injected
/// (`/hook/fail-store-metadata` in the synthetic root, review P162-C2);
/// nothing in a release build.
fn metadata_hook(name: &str) -> Result<(), ()> {
    #[cfg(feature = "test-hooks")]
    if crate::hooks::fail_store_metadata(name) {
        return Err(());
    }
    let _ = name;
    Ok(())
}

fn refused(verb: &str, f: Fail, package: Option<String>) -> Outcome {
    Outcome {
        verb: verb.to_owned(),
        effect_set: None,
        changed: false,
        complete: true,
        refused: Some(Refused {
            code: f.code,
            detail: f
                .detail
                .filter(|d| ud_root_proto::grammar::detail_path_ok(d)),
        }),
        parser_mismatch: false,
        package,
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
    }
}

/// `apt-keep` (see the module).
pub(crate) fn keep(id: &str, pairs: &[(String, String)]) -> Outcome {
    let verb = "apt-keep";
    if let Err(f) = checks::trusted(DEBS_DIR, Want::PrivateDir, Refusal::InsecurePath) {
        return refused(verb, f, None);
    }
    let lock_path = format!("{DEBS_DIR}/.lock");
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&lock_path)
        .and_then(|f| f.lock().map(|()| f));
    let Ok(_lock) = lock else {
        return refused(verb, io(&lock_path), None);
    };
    let mut wanted = Vec::new();
    for (p, v) in pairs {
        match dpkg::status(p) {
            Ok(Some(s)) if s.abbrev[1] == b'i' && s.version == *v => {
                if s.architecture.is_empty() {
                    let f = Fail::at(Refusal::PackageQueryFailed, dpkg::DPKG_QUERY);
                    return refused(verb, f, Some(p.clone()));
                }
                wanted.push((p, v, s.architecture));
            }
            Ok(_) => return refused(verb, Fail::new(Refusal::NotInstalled), Some(p.clone())),
            Err(r) => return refused(verb, r.into(), Some(p.clone())),
        }
    }
    let (mut entries, mut size) = match inventory() {
        Ok(x) => x,
        Err(f) => return refused(verb, f, None),
    };
    evict(&mut entries, &mut size);
    let mut total = Some(size);
    let staging = format!("{DEBS_DIR}/.staging-{id}");
    if std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&staging)
        .is_err()
    {
        return refused(verb, io(&staging), None);
    }
    let kept = wanted
        .iter()
        .map(|(p, v, a)| keep_one(&staging, p, v, a, &mut entries, &mut total))
        .collect();
    let _ = std::fs::remove_dir_all(&staging);
    Outcome {
        verb: verb.to_owned(),
        effect_set: None,
        changed: false,
        complete: true,
        refused: None,
        parser_mismatch: false,
        package: None,
        pending: None,
        kept: Some(kept),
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
    }
}

/// `deb-installed` (review P226): dpkg's record of each named package,
/// read as root through `dpkg-query --show` with fixed arguments (the
/// unit check's [`crate::units::dpkg::status`]: one package per query,
/// its name already checked against the package grammar, so never an
/// option; at most 4 KiB of output and 60 s each, one line strictly read;
/// a package of two architectures, or any other output, refuses as
/// `package_query_failed`). Only reads: dpkg runs no package code for it.
/// The answer reaches the desk sealed, inside `status`. With no package
/// named, [`installed_set`].
pub(crate) fn installed(packages: &[String]) -> Outcome {
    if packages.is_empty() {
        return installed_set();
    }
    let mut o = crate::step::outcome("deb-installed");
    let mut found = Vec::new();
    let mut failed = None;
    if let Err(f) = checks::trusted(
        crate::units::dpkg::DPKG_QUERY,
        Want::Executable,
        Refusal::InsecurePath,
    ) {
        failed = Some(ud_root_proto::Refused {
            code: f.code,
            detail: f.detail,
        });
    }
    for p in packages {
        if failed.is_some() {
            break;
        }
        match crate::units::dpkg::status(p) {
            Ok(None) => found.push(ud_root_proto::InstalledDeb {
                package: p.clone(),
                status: None,
                version: None,
            }),
            Ok(Some(s)) => found.push(ud_root_proto::InstalledDeb {
                package: p.clone(),
                status: Some(String::from_utf8_lossy(&s.abbrev).into_owned()),
                version: (!s.version.is_empty()).then_some(s.version),
            }),
            Err(_) => {
                failed = Some(ud_root_proto::Refused {
                    code: Refusal::PackageQueryFailed,
                    detail: Some(crate::units::dpkg::DPKG_QUERY.to_owned()),
                });
            }
        }
    }
    match failed {
        Some(r) => o.refused = Some(r),
        None => {
            found.sort_by(|a, b| a.package.cmp(&b.package));
            o.installed = Some(found);
        }
    }
    o
}

/// Read-only inventory for a card's packages. Hash the bytes again: a
/// matching sidecar and length alone are not restore evidence.
pub(crate) fn report(packages: &[String]) -> Outcome {
    let mut o = crate::step::outcome("deb-inventory");
    let result = (|| {
        checks::trusted(DEBS_DIR, Want::PrivateDir, Refusal::InsecurePath)?;
        let (entries, _) = inventory()?;
        let mut found = Vec::new();
        for s in entries
            .into_iter()
            .filter(|s| packages.contains(&s.package))
        {
            let path = deb_path(&s.sha256);
            checks::trusted(&path, Want::PackageFile, Refusal::InsecurePath)?;
            let hash = crate::verify::sha256_file(&path).ok_or_else(|| io(&path))?;
            if hash == s.sha256 {
                found.push(ud_root_proto::SavedDeb {
                    package: s.package,
                    version: s.version,
                    sha256: s.sha256,
                });
            }
        }
        found.sort();
        found.dedup();
        if found.len() > 4096 {
            return Err(Fail::new(Refusal::DebInventoryTooLarge));
        }
        o.saved_debs = Some(found);
        if serde_json::to_vec(&o).map_err(|_| io(DEBS_DIR))?.len()
            > ud_root_proto::MAX_OUTCOME_BYTES
        {
            o.saved_debs = None;
            return Err(Fail::new(Refusal::DebInventoryTooLarge));
        }
        Ok(())
    })();
    if let Err(f) = result {
        o.saved_debs = None;
        o.refused = Some(ud_root_proto::Refused {
            code: f.code,
            detail: None,
        });
    }
    o
}

/// `deb-installed` with no package (DESIGN 15.2.6, *nothing was removed*):
/// every package dpkg records, in one `dpkg-query --show` of the whole
/// database ([`apt::statuses`]), whole or refused, never in parts. A
/// package dpkg records only as not installed is left out. A name dpkg
/// records twice, or an instance on disk of an architecture other than
/// `dpkg --print-architecture`'s, refuses as `system_vector_multiarch`;
/// more than [`ud_root_proto::MAX_INSTALLED_SET`] packages, or an outcome
/// past [`ud_root_proto::MAX_OUTCOME_BYTES`], as `installed_set_too_large`.
pub(crate) fn installed_set() -> Outcome {
    let mut o = crate::step::outcome("deb-installed");
    let refuse = |o: &mut Outcome, code: Refusal, detail: Option<String>| {
        o.installed = None;
        o.refused = Some(Refused { code, detail });
    };
    let read = apt::statuses()
        .map_err(|(f, _)| f)
        .and_then(|all| apt::native_architecture().map(|native| (all, native)));
    match read {
        Err(f) => refuse(&mut o, f.code, f.detail),
        Ok((all, native)) => match whole_set(&all, &native) {
            Err(code) => refuse(&mut o, code, None),
            Ok(set) => {
                o.installed = Some(set);
                if serde_json::to_vec(&o)
                    .map_or(true, |b| b.len() > ud_root_proto::MAX_OUTCOME_BYTES)
                {
                    refuse(&mut o, Refusal::InstalledSetTooLarge, None);
                }
            }
        },
    }
    o
}

fn whole_set(
    all: &[apt::PackageStatus],
    native: &str,
) -> Result<Vec<ud_root_proto::InstalledDeb>, Refusal> {
    if all
        .iter()
        .any(|s| !b"nc".contains(&s.abbrev[1]) && apt::foreign_instance(&s.binary, native))
    {
        return Err(Refusal::SystemVectorMultiarch);
    }
    let mut set: Vec<ud_root_proto::InstalledDeb> = all
        .iter()
        .filter(|s| s.abbrev[1] != b'n')
        .map(|s| ud_root_proto::InstalledDeb {
            package: s.package.clone(),
            status: Some(String::from_utf8_lossy(&s.abbrev).into_owned()),
            version: (!s.version.is_empty()).then(|| s.version.clone()),
        })
        .collect();
    set.sort_by(|a, b| a.package.cmp(&b.package));
    if set.windows(2).any(|w| w[0].package == w[1].package) {
        return Err(Refusal::SystemVectorMultiarch);
    }
    if set.is_empty() || set.len() > ud_root_proto::MAX_INSTALLED_SET {
        return Err(Refusal::InstalledSetTooLarge);
    }
    Ok(set)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(rows: &[(&str, &str, &str, &str)]) -> Vec<apt::PackageStatus> {
        let text: String = rows
            .iter()
            .map(|(p, v, st, bin)| format!("{p}\t{v}\t{st}\t\t\t\t{bin}\tamd64\n"))
            .collect();
        apt::parse_statuses(&text).unwrap()
    }

    #[test]
    fn the_whole_set_is_every_recorded_package_but_the_not_installed() {
        let set = whole_set(
            &all(&[
                ("demo-tool", "1.0", "ii ", "demo-tool"),
                ("demo-old", "0.9", "rc ", "demo-old"),
                ("demo-held", "2.0", "hi ", "demo-held"),
                ("demo-gone", "", "un ", "demo-gone"),
                ("libsame", "1.0", "ii ", "libsame:amd64"),
                ("libgone", "1.0", "rc ", "libgone:i386"),
            ]),
            "amd64",
        )
        .unwrap();
        let names: Vec<&str> = set.iter().map(|d| d.package.as_str()).collect();
        assert_eq!(
            names,
            ["demo-held", "demo-old", "demo-tool", "libgone", "libsame"]
        );
        assert!(set.iter().all(ud_root_proto::InstalledDeb::valid));
        assert_eq!(set[1].status.as_deref(), Some("rc "));
    }

    #[test]
    fn a_foreign_instance_a_name_twice_or_too_many_refuses_the_whole_set() {
        assert_eq!(
            whole_set(&all(&[("libfoo", "1.0", "ii ", "libfoo:i386")]), "amd64"),
            Err(Refusal::SystemVectorMultiarch)
        );
        assert_eq!(
            whole_set(
                &all(&[
                    ("libfoo", "1.0", "ii ", "libfoo:amd64"),
                    ("libfoo", "1.0", "ii ", "libfoo:amd64"),
                ]),
                "amd64"
            ),
            Err(Refusal::SystemVectorMultiarch)
        );
        assert_eq!(whole_set(&[], "amd64"), Err(Refusal::InstalledSetTooLarge));
        let names: Vec<String> = (0..=ud_root_proto::MAX_INSTALLED_SET)
            .map(|i| format!("demo{i:05}"))
            .collect();
        let rows: Vec<(&str, &str, &str, &str)> = names
            .iter()
            .map(|n| (n.as_str(), "1.0", "ii ", n.as_str()))
            .collect();
        assert_eq!(
            whole_set(&all(&rows), "amd64"),
            Err(Refusal::InstalledSetTooLarge)
        );
        assert_eq!(
            whole_set(&all(&rows[..ud_root_proto::MAX_INSTALLED_SET]), "amd64").map(|s| s.len()),
            Ok(ud_root_proto::MAX_INSTALLED_SET)
        );
    }
}
