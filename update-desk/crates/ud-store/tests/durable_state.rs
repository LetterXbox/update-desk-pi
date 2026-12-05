//! DESIGN 5.7, PLAN Task 21b: the state directory's path and database file
//! rules. Every refusal leaves the files as they were.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use common::private_tempdir;
use ud_store::{Store, StoreError};

fn chmod(p: &Path, mode: u32) {
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
}

fn fifo(p: &Path) {
    nix::unistd::mkfifo(p, nix::sys::stat::Mode::from_bits(0o600).unwrap()).unwrap();
}

fn refused(r: Result<Store, StoreError>, want: &str) {
    match r {
        Err(StoreError::Refused(m)) => assert!(m.contains(want), "{m}"),
        Err(e) => panic!("expected a refusal containing {want:?}, got {e}"),
        Ok(_) => panic!("expected a refusal containing {want:?}"),
    }
}

/// A closed state directory with a database.
fn made() -> (tempfile::TempDir, std::path::PathBuf) {
    let d = private_tempdir();
    let state = d.path().join("state");
    drop(Store::open(&state).unwrap());
    (d, state)
}

#[test]
fn symlink_in_any_state_path_component_refused() {
    let d = private_tempdir();
    let real = d.path().join("real");
    std::fs::create_dir(&real).unwrap();
    chmod(&real, 0o700);
    // An ancestor that is a link.
    std::os::unix::fs::symlink(&real, d.path().join("link")).unwrap();
    assert!(matches!(
        Store::open(&d.path().join("link/state")),
        Err(StoreError::InsecureStateDir(p)) if p.ends_with("link")
    ));
    // The root itself as a link.
    std::fs::create_dir(real.join("state")).unwrap();
    chmod(&real.join("state"), 0o700);
    std::os::unix::fs::symlink(real.join("state"), real.join("state-link")).unwrap();
    assert!(matches!(
        Store::open(&real.join("state-link")),
        Err(StoreError::InsecureStateDir(_))
    ));
    // A regular file in the path.
    std::fs::write(d.path().join("file"), b"x").unwrap();
    assert!(Store::open(&d.path().join("file/state")).is_err());
    // A relative path with `..` resolves through held descriptors. A
    // directory only passed through must exist, as for the kernel.
    assert!(Store::open(&real.join("x/../state")).is_err());
    assert!(!real.join("x").exists(), "not created");
    std::fs::create_dir(real.join("x")).unwrap();
    Store::open(&real.join("x/../state")).unwrap();
}

#[test]
fn untrusted_ancestor_refused() {
    let d = private_tempdir();
    for (name, mode) in [
        ("group-writable", 0o770),
        ("other-writable", 0o707),
        ("sticky-not-root", 0o1777),
    ] {
        let a = d.path().join(name);
        std::fs::create_dir(&a).unwrap();
        chmod(&a, mode);
        match Store::open(&a.join("state")) {
            Err(e @ StoreError::UntrustedAncestor(_)) => {
                let m = e.to_string();
                assert!(m.contains(name) && m.contains("chmod go-w"), "{m}");
                // Another account's folder cannot be fixed with chmod.
                assert!(m.contains("if another account owns it"), "{m}");
            }
            other => panic!("{name}: {:?}", other.err()),
        }
    }
    // Trusted: group- and other-readable is fine.
    let ok = d.path().join("readable");
    std::fs::create_dir(&ok).unwrap();
    chmod(&ok, 0o755);
    Store::open(&ok.join("state")).unwrap();
    // The root itself must be 0700.
    let root = d.path().join("root-open");
    std::fs::create_dir(&root).unwrap();
    chmod(&root, 0o750);
    assert!(matches!(
        Store::open(&root),
        Err(StoreError::InsecureStateDir(_))
    ));
}

/// Review P95-C4: a refusal beneath an untrusted ancestor creates nothing
/// and changes no mode; a trusted, narrower ancestor keeps its mode.
#[test]
fn refusal_beneath_untrusted_ancestor_creates_nothing() {
    use std::os::unix::fs::MetadataExt;
    let d = private_tempdir();
    let ok = d.path().join("ok");
    let mid = ok.join("mid");
    let bad = mid.join("bad");
    for (p, mode) in [(&ok, 0o755), (&mid, 0o750), (&bad, 0o770)] {
        std::fs::create_dir(p).unwrap();
        chmod(p, mode);
    }
    let mode = |p: &Path| std::fs::metadata(p).unwrap().mode() & 0o7777;
    match Store::open(&bad.join("state/deeper")) {
        Err(StoreError::UntrustedAncestor(p)) => assert_eq!(p, bad),
        other => panic!("{:?}", other.err()),
    }
    assert_eq!(std::fs::read_dir(&bad).unwrap().count(), 0, "nothing made");
    assert_eq!([mode(&ok), mode(&mid), mode(&bad)], [0o755, 0o750, 0o770]);
    // A missing root beneath trusted ancestors is made; they keep their
    // modes.
    drop(Store::open(&mid.join("state")).unwrap());
    assert_eq!([mode(&ok), mode(&mid)], [0o755, 0o750]);
    assert_eq!(mode(&mid.join("state")), 0o700);
    // A directory only passed through is opened, never created in.
    assert!(matches!(
        Store::open(&bad.join("missing/../../other")),
        Err(StoreError::Refused(m)) if m.contains("does not exist")
    ));
    assert_eq!(std::fs::read_dir(&bad).unwrap().count(), 0, "nothing made");
    assert!(!mid.join("other").exists());
    drop(Store::open(&bad.join("../other")).unwrap());
    assert_eq!(mode(&bad), 0o770);
}

#[test]
fn orphan_side_file_with_absent_database_refused() {
    for suffix in ["-wal", "-shm", "-journal"] {
        for kind in ["regular", "symlink", "fifo"] {
            let d = private_tempdir();
            let state = d.path().join("state");
            std::fs::create_dir(&state).unwrap();
            chmod(&state, 0o700);
            let side = state.join(format!("desk.db{suffix}"));
            match kind {
                "regular" => std::fs::write(&side, b"recovery state").unwrap(),
                "symlink" => std::os::unix::fs::symlink("/nonexistent", &side).unwrap(),
                _ => fifo(&side),
            }
            refused(Store::open(&state), &format!("desk.db{suffix} exists"));
            // Left untouched, and no database was made.
            assert!(std::fs::symlink_metadata(&side).is_ok(), "{suffix} {kind}");
            if kind == "regular" {
                assert_eq!(std::fs::read(&side).unwrap(), b"recovery state");
            }
            assert!(!state.join("desk.db").exists());
        }
    }
}

#[test]
fn existing_non_regular_or_foreign_database_refused() {
    // A FIFO.
    let (_d, state) = made();
    std::fs::remove_file(state.join("desk.db")).unwrap();
    fifo(&state.join("desk.db"));
    refused(Store::open(&state), "not a regular file");
    // A directory.
    std::fs::remove_file(state.join("desk.db")).unwrap();
    std::fs::create_dir(state.join("desk.db")).unwrap();
    refused(Store::open(&state), "not a regular file");
    // A second link.
    let (d, state) = made();
    std::fs::hard_link(state.join("desk.db"), d.path().join("other-link")).unwrap();
    refused(Store::open(&state), "more than one link");
    // Another account's file needs privileges to set up; the rule is
    // checked on the VM (PLAN VM stage A).
}

#[test]
fn nonregular_or_linked_side_file_refused() {
    let (_d, state) = made();
    fifo(&state.join("desk.db-wal"));
    refused(Store::open(&state), "desk.db-wal is not a regular file");
    std::fs::remove_file(state.join("desk.db-wal")).unwrap();
    std::fs::write(state.join("desk.db-shm"), b"").unwrap();
    chmod(&state.join("desk.db-shm"), 0o600);
    std::fs::hard_link(state.join("desk.db-shm"), state.join("shm-link")).unwrap();
    refused(Store::open(&state), "desk.db-shm has more than one link");
}

#[test]
fn side_file_link_present_at_startup_refused() {
    let (d, state) = made();
    std::fs::write(d.path().join("elsewhere"), b"").unwrap();
    std::os::unix::fs::symlink(d.path().join("elsewhere"), state.join("desk.db-wal")).unwrap();
    refused(Store::open(&state), "desk.db-wal is not a regular file");
    assert_eq!(std::fs::read(d.path().join("elsewhere")).unwrap(), b"");
}

#[test]
fn hot_rollback_journal_refused() {
    let (_d, state) = made();
    let j = state.join("desk.db-journal");
    std::fs::write(&j, b"").unwrap();
    chmod(&j, 0o600);
    refused(Store::open(&state), "rollback journal");
    assert!(j.exists(), "left untouched");
}

#[test]
fn empty_or_unmarked_database_refused() {
    // Empty.
    let (_d, state) = made();
    std::fs::write(state.join("desk.db"), b"").unwrap();
    refused(Store::open(&state), "empty");
    // Another program's database, with tables and no schema version.
    std::fs::remove_file(state.join("desk.db")).unwrap();
    {
        let c = rusqlite::Connection::open(state.join("desk.db")).unwrap();
        c.execute_batch("CREATE TABLE other(x);").unwrap();
    }
    chmod(&state.join("desk.db"), 0o600);
    refused(Store::open(&state), "no schema version");
    // A versioned database that is not ours.
    std::fs::remove_file(state.join("desk.db")).unwrap();
    {
        let c = rusqlite::Connection::open(state.join("desk.db")).unwrap();
        c.execute_batch("CREATE TABLE other(x); PRAGMA user_version = 3;")
            .unwrap();
    }
    chmod(&state.join("desk.db"), 0o600);
    refused(Store::open(&state), "marker");
    // A newer schema.
    std::fs::remove_file(state.join("desk.db")).unwrap();
    drop(Store::open(&state).unwrap());
    {
        let c = rusqlite::Connection::open(state.join("desk.db")).unwrap();
        c.execute_batch("PRAGMA user_version = 9999;").unwrap();
    }
    assert!(matches!(
        Store::open(&state),
        Err(StoreError::Corrupt(m)) if m.contains("newer")
    ));
}

/// A WAL that would fail the checks is found under the write lock and left
/// as it is; the main file alone passed the read-only inspection.
#[test]
fn schema_rechecked_under_immediate_before_journal_change() {
    let (_d, state) = made();
    {
        let c = rusqlite::Connection::open(state.join("desk.db")).unwrap();
        c.pragma_update(None, "journal_mode", "WAL").unwrap();
        c.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
        c.set_db_config(
            rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
            true,
        )
        .unwrap();
        c.execute_batch("PRAGMA user_version = 9999;").unwrap();
    }
    let wal = state.join("desk.db-wal");
    let before = std::fs::read(&wal).unwrap();
    assert!(!before.is_empty());
    chmod(&wal, 0o600);
    assert!(matches!(
        Store::open(&state),
        Err(StoreError::Corrupt(m)) if m.contains("newer")
    ));
    assert_eq!(
        std::fs::read(&wal).unwrap(),
        before,
        "the WAL is left as it was"
    );
}

/// DESIGN 5.7: after an adoption, nothing observed before it is published,
/// so approval needs a new check; a check after it publishes again.
#[test]
fn adoption_makes_earlier_evidence_history() {
    use common::{installed, open_with_catalog, t};
    use ud_core::evidence::{Axis, CheckOrigin, ObsState};
    use ud_store::CheckScope;
    let (dir, store) = open_with_catalog();
    let h = store
        .begin_check(CheckScope::All, CheckOrigin::Owner, t(0))
        .unwrap();
    store
        .append_observation(
            &h,
            installed("example-cli", ObsState::Verified, "3.4.0", t(1)),
            ud_core::evidence::ReadingSource::Desk,
        )
        .unwrap();
    assert!(
        store
            .published("example-cli", Axis::Installed)
            .unwrap()
            .is_some()
    );
    drop(store);
    let a = Store::open_for_adoption(dir.path()).unwrap();
    a.adopt(false, t(10)).unwrap();
    assert!(
        a.published("example-cli", Axis::Installed)
            .unwrap()
            .is_none()
    );
    drop(a);
    let store = Store::open(dir.path()).unwrap();
    assert!(
        store
            .published("example-cli", Axis::Installed)
            .unwrap()
            .is_none()
    );
    let h = store
        .begin_check(CheckScope::All, CheckOrigin::Owner, t(20))
        .unwrap();
    store
        .append_observation(
            &h,
            installed("example-cli", ObsState::Verified, "3.4.0", t(21)),
            ud_core::evidence::ReadingSource::Desk,
        )
        .unwrap();
    assert!(
        store
            .published("example-cli", Axis::Installed)
            .unwrap()
            .is_some()
    );
    // The history is kept.
    assert_eq!(
        store.history("example-cli", Axis::Installed).unwrap().len(),
        2
    );
}
