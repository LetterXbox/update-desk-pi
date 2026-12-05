//! Test hooks, compiled only with the `test-hooks` feature. The release
//! artifact built as documented (no `--features`, no test targets; PLAN
//! Task 27, As built Part B) contains none of this module: no test verb
//! and no reading of these variables or files. A build that selects the
//! feature, or builds the crate's tests, does.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ud_root_proto::grammar::deb_package_ok;
use ud_root_proto::{Act, Refusal};

use crate::Fail;
use crate::verbs::Parsed;

/// `test-echo <name>…`: runs [`TEST_EXEC`] with up to 8 package-name
/// arguments.
pub(crate) const TEST_VERB: &str = "test-echo";
pub(crate) const TEST_EXEC: &str = "/usr/bin/true";

/// A directory: `act` creates `paused` there after its claim, then waits
/// (at most 60 s) for `go` before taking the lock.
pub(crate) const PAUSE_ENV: &str = "UD_ROOT_TEST_PAUSE_AFTER_CLAIM";
/// Set: `act` aborts as soon as `systemd-run` returns, before *started*.
pub(crate) const ABORT_ENV: &str = "UD_ROOT_TEST_ABORT_AFTER_SUBMIT";

pub(crate) fn parse_test_verb(a: &Act) -> Result<Parsed, Fail> {
    let ok = a.args.len() <= 8
        && a.args.iter().all(|x| deb_package_ok(x))
        && a.effect_set.is_none()
        && a.approval_id.is_none();
    if ok {
        Ok(Parsed::TestEcho(a.args.clone()))
    } else {
        Err(Fail::new(Refusal::BadArgument))
    }
}

pub(crate) fn pause_after_claim() {
    let Some(dir) = std::env::var_os(PAUSE_ENV) else {
        return;
    };
    let dir = Path::new(&dir);
    let _ = std::fs::write(dir.join("paused"), b"");
    let deadline = Instant::now() + Duration::from_secs(60);
    while !dir.join("go").exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub(crate) fn abort_after_submit() {
    if std::env::var_os(ABORT_ENV).is_some() {
        std::process::abort();
    }
}

/// A file: `apt-keep` fails just after renaming a download into the store
/// (PLAN Task 27 review P161-C2). A file, not a variable, since the unit's
/// `env -i` clears the environment the step sees.
const FAIL_STORE_FILE: &str = "/hook/fail-store-after-rename";

/// Whether [`fail_store_after_rename`] has injected its failure in this
/// process.
static RENAME_FAILED: AtomicBool = AtomicBool::new(false);

pub(crate) fn fail_store_after_rename() -> bool {
    let fail = Path::new(FAIL_STORE_FILE).exists();
    if fail {
        RENAME_FAILED.store(true, Ordering::SeqCst);
    }
    fail
}

/// A file listing stages of `backup` (review P168-C2, C4, P169), one a
/// line: each listed stage fails as if its write or sync had:
/// `dir-sync state`, `dir-sync backup`, `dir-sync key` (the sync of a
/// directory entry in `/var/lib/update-desk`, `backup/` or the item's
/// directory), `archive-sync` (a kept file), `manifest-write`,
/// `manifest-intent` (the intent record), `manifest-rename`,
/// `manifest-sync` (the run directory after the manifest's rename),
/// `reconcile-sync` (`status`'s sync); and `manifest-crash` ends the worker
/// (`abort`) just after the manifest's rename, before its outcome.
///
/// The path kind (PLAN Task 27 Part D2a, reviews P172, P173) adds:
/// `path-file-sync` (a stored file before its rename), `path-dir-sync`
/// (the run directory once a path's files are placed), `probe-unsupported`
/// (the probe's `RENAME_EXCHANGE` answers `EINVAL`), `probe-sync` (the
/// probe's sync of its directory after its cleanup, PLAN Task 27 Part D2b);
/// for `restore path`,
/// `restore-file-sync` (an entry of a built copy), `restore-record <what>`
/// and `restore-record-sync <what>` (one write of the run's restore record,
/// before or after its rename: `staged`, `journal`, `clear`, `retire`),
/// `restore-parent-sync <what>` (one parent sync: `staged`, `rename`,
/// `reconcile`, `retire`); and the worker ends (`abort`) at `restore-named-crash` (a
/// copy recorded, its name not yet made), `restore-built-crash` (every copy
/// built), `restore-rename-crash` (a path's rename made, its parent not yet
/// synced) and `retire-crash` (a recorded sibling removed, its parent not
/// yet synced). Each line may be a stage alone or a stage and its `<what>`.
const FAIL_BACKUP_FILE: &str = "/hook/fail-backup";

pub(crate) fn fail_backup(stage: &str) -> bool {
    std::fs::read_to_string(FAIL_BACKUP_FILE).is_ok_and(|t| t.lines().any(|l| l.trim() == stage))
}

/// A file: reading a request's outcome fails (review P170-C1). Holding
/// `once`, the first read fails and the file is removed; holding `always`,
/// every read fails.
const FAIL_OUTCOME_READ_FILE: &str = "/hook/fail-outcome-read";

pub(crate) fn fail_outcome_read() -> bool {
    match std::fs::read_to_string(FAIL_OUTCOME_READ_FILE)
        .as_deref()
        .map(str::trim)
    {
        Ok("always") => true,
        Ok("once") => {
            let _ = std::fs::remove_file(FAIL_OUTCOME_READ_FILE);
            true
        }
        _ => false,
    }
}

/// A file of bounds for the path backup (PLAN Task 27 review P172-C5,
/// C6), one a line, `<name> <value>`: `entries`, `meta` (manifest bytes)
/// and `bytes` (the 2 GiB limit), each lowering its bound.
const PATH_LIMITS_FILE: &str = "/hook/path-limits";

pub(crate) fn path_limit(name: &str) -> Option<u64> {
    let t = std::fs::read_to_string(PATH_LIMITS_FILE).ok()?;
    t.lines()
        .filter_map(|l| l.trim().split_once(' '))
        .find(|(n, _)| *n == name)
        .and_then(|(_, v)| v.trim().parse().ok())
}

/// A file of bounds for the root read (PLAN Task 28 Part B2d), one a
/// line, `<name> <value>`: `entries`, `bytes`, `file` and `secs`, each
/// lowering its bound; and (PLAN Task 28 Part B2d, second slice)
/// `file-read`'s `version` (its bytes) and `names` (a venv directory's
/// names).
const READ_LIMITS_FILE: &str = "/hook/read-limits";

pub(crate) fn read_limit(name: &str) -> Option<u64> {
    let t = std::fs::read_to_string(READ_LIMITS_FILE).ok()?;
    t.lines()
        .filter_map(|l| l.trim().split_once(' '))
        .find(|(n, _)| *n == name)
        .and_then(|(_, v)| v.trim().parse().ok())
}

/// A file naming the mount table the root read reads in place of
/// `/proc/self/mountinfo` (PLAN Task 28 Part B2d): the root-ns tests keep
/// a synthetic `/proc`, and bind the kernel's elsewhere.
const MOUNTINFO_FILE: &str = "/hook/mountinfo";

pub(crate) fn mountinfo_path() -> Option<String> {
    let t = std::fs::read_to_string(MOUNTINFO_FILE).ok()?;
    Some(t.trim().to_owned()).filter(|p| p.starts_with('/'))
}

/// A file of lines `<path> <type>` (PLAN Task 28 Part B2d): the root read
/// reports the mount of the component at `<path>` as that type, a
/// stand-in for a FUSE or network mount the namespace cannot make.
const FS_AS_FILE: &str = "/hook/fs-as";

pub(crate) fn fs_as(path: &str) -> Option<String> {
    let t = std::fs::read_to_string(FS_AS_FILE).ok()?;
    t.lines().find_map(|l| {
        let mut w = l.split_whitespace();
        (w.next()? == path).then(|| w.next().unwrap_or_default().to_owned())
    })
}

/// A file of lines `<path> <uid>` (PLAN Task 28 Part B2d, second slice;
/// review P238): `file-read` takes the owner of the entry at `<path>`, or
/// beneath it, to be that uid, the longest matching path winning, a
/// stand-in for files of another account (the namespace maps one uid
/// only). Only the owner comparison and the access judgement see it.
const UID_AS_FILE: &str = "/hook/uid-as";

pub(crate) fn uid_as(path: &str) -> Option<u32> {
    let t = std::fs::read_to_string(UID_AS_FILE).ok()?;
    t.lines()
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            let at = w.next()?;
            let uid = w.next()?.parse::<u32>().ok()?;
            let under = path == at
                || at == "/"
                || path
                    .strip_prefix(at)
                    .is_some_and(|rest| rest.starts_with('/'));
            under.then_some((at.len(), uid))
        })
        .max_by_key(|(len, _)| *len)
        .map(|(_, uid)| uid)
}

/// A file of paths, one a line (review P233-C2): the root read's look at
/// each reports an unresolved automount point (`STATX_ATTR_AUTOMOUNT`), a
/// stand-in for an `autofs` trigger the namespace cannot make.
const AUTOMOUNT_FILE: &str = "/hook/automount";

pub(crate) fn automount_at(path: &str) -> bool {
    std::fs::read_to_string(AUTOMOUNT_FILE).is_ok_and(|t| t.lines().any(|l| l.trim() == path))
}

/// A file of events, one a line, `<event> <path>` (PLAN Task 27 review
/// P172-C5, C7, C8): when the wrapper reaches the event's point for that
/// path, the hook changes the path as another process would:
/// `chmod-before-open` (between an entry's first look and its open: mode
/// 0600), `grow-on-read` (after a file is opened, before it is read:
/// 1 MiB appended), `swap-before-check` and `swap-before-rename` (a
/// destination, before the restore's check of it or just after, before its
/// rename), `swap-before-remove` (a replaced entry, before
/// `discard-replaced` removes it), `swap-probe` (a probe name, once the
/// probe made its files, before its checks and its exchange, review
/// P174-C3) and `swap-probe-cleanup` (a probe name, after its renames,
/// before its cleanup, review P175-C2): the entry renamed to
/// `<path>.swapped` and a new directory made in its place; and
/// `occupy-probe` (a probe name, once the probe made its files) and
/// `occupy-probe-create` (a probe name, after the probe found its names
/// free, before it makes its files, review P175-C2): an empty file made
/// there.
const PATH_EVENTS_FILE: &str = "/hook/path-event";

pub(crate) fn path_event(event: &str, path: &str) {
    use std::os::unix::fs::PermissionsExt;
    let armed = std::fs::read_to_string(PATH_EVENTS_FILE)
        .is_ok_and(|t| t.lines().any(|l| l.trim() == format!("{event} {path}")));
    if !armed {
        return;
    }
    let _ = match event {
        "chmod-before-open" => {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        }
        "occupy-probe" | "occupy-probe-create" => std::fs::write(path, b""),
        "grow-on-read" => std::fs::OpenOptions::new()
            .append(true)
            .open(path)
            .and_then(|mut f| std::io::Write::write_all(&mut f, &vec![0u8; 1 << 20])),
        _ => std::fs::rename(path, format!("{path}.swapped"))
            .and_then(|()| std::fs::create_dir(path)),
    };
}

/// A file listing stages of an outcome's write (PLAN Task 27 review P171
/// note), one a line: `write`, `sync`, `rename` (of the temporary file)
/// and `dir-sync` (of the request directory after the rename), each
/// failing as if it had.
const FAIL_OUTCOME_WRITE_FILE: &str = "/hook/fail-outcome-write";

pub(crate) fn fail_outcome_write(stage: crate::state::Stage) -> bool {
    use crate::state::Stage;
    let name = match stage {
        Stage::Write => "write",
        Stage::Sync => "sync",
        Stage::Rename => "rename",
        Stage::DirSync => "dir-sync",
    };
    std::fs::read_to_string(FAIL_OUTCOME_WRITE_FILE)
        .is_ok_and(|t| t.lines().any(|l| l.trim() == name))
}

/// A file listing stages of a request's state write, as
/// `/hook/fail-outcome-write` does for its outcome (PLAN Task 28 review
/// P236: `record-result`'s directory sync failing after its rename).
const FAIL_STATE_WRITE_FILE: &str = "/hook/fail-state-write";

pub(crate) fn fail_state_write(stage: crate::state::Stage) -> bool {
    use crate::state::Stage;
    let name = match stage {
        Stage::Write => "write",
        Stage::Sync => "sync",
        Stage::Rename => "rename",
        Stage::DirSync => "dir-sync",
    };
    std::fs::read_to_string(FAIL_STATE_WRITE_FILE)
        .is_ok_and(|t| t.lines().any(|l| l.trim() == name))
}

/// `status` ends (`abort`) while reconciling a backup (review P170 note):
/// `reconcile-crash before` or `reconcile-crash after` in
/// `/hook/fail-backup`, before or after it stores the answer.
pub(crate) fn reconcile_crash(when: &str) {
    if fail_backup(&format!("reconcile-crash {when}")) {
        std::process::abort();
    }
}

/// A file naming one store entry: once a failure after a rename has been
/// injected, reading that entry's metadata fails (review P162-C2), so the
/// store's listing again fails.
const FAIL_METADATA_FILE: &str = "/hook/fail-store-metadata";

pub(crate) fn fail_store_metadata(name: &str) -> bool {
    RENAME_FAILED.load(Ordering::SeqCst)
        && std::fs::read_to_string(FAIL_METADATA_FILE).is_ok_and(|n| n.trim() == name)
}
