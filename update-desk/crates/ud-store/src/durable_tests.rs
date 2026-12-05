//! DESIGN 5.7, PLAN Task 21b: the store reaches its files through the held
//! state root, observed in the VFS call log.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use crate::Store;
use crate::vfs::log;

/// `Store::open`, retrying briefly while a child process another test
/// spawns still holds an inherited copy of the lock until it execs.
fn open_settled(state: &Path) -> Result<Store, crate::StoreError> {
    for _ in 0..100 {
        match Store::open(state) {
            Err(crate::StoreError::AlreadyRunning) => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            r => return r,
        }
    }
    Store::open(state)
}

/// [`Store::open_for_adoption`], retrying as [`open_settled`] does.
fn adoptable(state: &Path) -> Store {
    for _ in 0..100 {
        match Store::open_for_adoption(state) {
            Err(crate::StoreError::AlreadyRunning) => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            r => return r.unwrap(),
        }
    }
    panic!("the store stayed locked");
}

fn tmp() -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

fn identity(p: &Path) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(p).unwrap();
    (m.dev(), m.ino())
}

fn write(store: &Store, n: i64) {
    store
        .bump_clock_high_water(chrono::DateTime::from_timestamp(1_800_000_000 + n, 0).unwrap())
        .unwrap();
}

/// A decoy tree at the old name, with its own `desk.db`.
fn plant_decoy(at: &Path) -> Vec<u8> {
    std::fs::create_dir_all(at).unwrap();
    std::fs::set_permissions(at, std::fs::Permissions::from_mode(0o700)).unwrap();
    let bytes = b"decoy database bytes".to_vec();
    std::fs::write(at.join("desk.db"), &bytes).unwrap();
    bytes
}

/// PLAN `ancestor_swapped_after_open_does_not_redirect_store` and
/// `side_files_created_after_swap_and_dir_fsync_use_root_descriptor`.
#[test]
fn ancestor_swapped_after_open_does_not_redirect_store() {
    let d = tmp();
    let parent = d.path().join("parent");
    let state = parent.join("state");
    let store = open_settled(&state).unwrap();
    let root = identity(&state);
    write(&store, 1);
    // The ancestor is renamed, and a decoy put at the old name.
    let moved = d.path().join("moved");
    std::fs::rename(&parent, &moved).unwrap();
    let decoy = plant_decoy(&state);
    let prefix = crate::vfs::db_filename(&store.conn())
        .unwrap()
        .trim_end_matches("desk.db")
        .to_owned();
    let mark = log::mark();
    // A write, new side files (WAL off and on again), a checkpoint, and a
    // second connection.
    write(&store, 2);
    store
        .conn()
        .pragma_update(None, "journal_mode", "DELETE")
        .unwrap();
    assert!(!moved.join("state/desk.db-wal").exists());
    // A write in rollback mode makes and removes a -journal.
    write(&store, 2);
    store
        .conn()
        .pragma_update(None, "journal_mode", "WAL")
        .unwrap();
    write(&store, 3);
    store
        .conn()
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .unwrap();
    let second = store.connection().unwrap();
    write(&second, 4);
    // The decoy is untouched, byte for byte, and gained no file.
    assert_eq!(std::fs::read(state.join("desk.db")).unwrap(), decoy);
    let names: Vec<_> = std::fs::read_dir(&state)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, ["desk.db"]);
    // The changes are in the original directory.
    assert!(moved.join("state/desk.db-wal").exists());
    assert_eq!(
        store.clock_high_water().unwrap().unwrap().timestamp(),
        1_800_000_004
    );
    // Every call after the swap acted on the held root, including the new
    // -wal and -shm, a -journal probe and the directory fsync.
    let calls = log::since(mark);
    let ours: Vec<_> = calls
        .iter()
        .filter(|c| c.path.starts_with(&prefix))
        .collect();
    assert!(ours.iter().all(|c| c.root == Some(root)), "{ours:?}");
    let did = |call: &str, suffix: &str| {
        ours.iter()
            .any(|c| c.call == call && c.path.ends_with(suffix))
    };
    assert!(did("open", "desk.db-wal"), "{ours:?}");
    assert!(did("open", "desk.db-shm"), "{ours:?}");
    assert!(
        did("openDirectory", "desk.db-wal") || did("openDirectory", "desk.db"),
        "{ours:?}"
    );
    assert!(
        ours.iter().any(|c| c.path.ends_with("desk.db-journal")),
        "{ours:?}"
    );
}

#[test]
fn fresh_database_built_through_shim_then_published_and_reopened() {
    let d = tmp();
    let state = d.path().join("state");
    std::fs::create_dir(&state).unwrap();
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = identity(&state);
    let mark = log::mark();
    let store = open_settled(&state).unwrap();
    let calls = log::since(mark);
    let built: Vec<_> = calls
        .iter()
        .filter(|c| c.root == Some(root) && c.path.contains("desk.db.new-"))
        .collect();
    assert!(built.iter().any(|c| c.call == "open"), "{calls:?}");
    // Published, with no private name or side file left.
    let mut names: Vec<_> = std::fs::read_dir(&state)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.starts_with("desk.db"))
        .collect();
    names.sort();
    assert_eq!(names, ["desk.db", "desk.db-shm", "desk.db-wal"]);
    let mode = std::fs::metadata(state.join("desk.db"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    let app: i32 = store
        .conn()
        .query_row("PRAGMA application_id", [], |r| r.get(0))
        .unwrap();
    assert_eq!(app, crate::APPLICATION_ID);
    drop(store);
    let again = open_settled(&state).unwrap();
    assert!(again.synchronous_level().unwrap() == 2);
}

/// PLAN `ancestor_swapped_during_initialization_does_not_redirect`.
#[test]
fn ancestor_swapped_during_initialization_does_not_redirect() {
    let d = tmp();
    let parent = d.path().join("parent");
    let state = parent.join("state");
    let moved = d.path().join("moved");
    let decoy = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    {
        let (parent, state, moved, decoy) =
            (parent.clone(), state.clone(), moved.clone(), decoy.clone());
        crate::faults::on_failpoint("build.before_publish", move || {
            std::fs::rename(&parent, &moved).unwrap();
            *decoy.borrow_mut() = plant_decoy(&state);
        });
    }
    let store = open_settled(&state).unwrap();
    write(&store, 1);
    // The decoy is untouched, and gained no file.
    assert_eq!(
        std::fs::read(state.join("desk.db")).unwrap(),
        *decoy.borrow()
    );
    let names: Vec<_> = std::fs::read_dir(&state)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, ["desk.db"]);
    // The database was published in the original directory.
    assert!(moved.join("state/desk.db").exists());
    assert!(
        !moved.join("state").read_dir().unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains(".new-"))
    );
}

#[test]
fn two_stores_and_a_private_build_route_to_their_own_roots() {
    let (a, b) = (tmp(), tmp());
    let (sa, sb) = (a.path().join("state"), b.path().join("state"));
    let mark = log::mark();
    let store_a = open_settled(&sa).unwrap();
    let store_b = open_settled(&sb).unwrap();
    let (ra, rb) = (identity(&sa), identity(&sb));
    let a2 = store_a.connection().unwrap();
    for i in 0..5 {
        write(&store_a, i);
        write(&store_b, i);
        write(&a2, 100 + i);
    }
    let calls = log::since(mark);
    let fd_of = |c: &log::Call| {
        c.path
            .strip_prefix("/proc/self/fd/")
            .and_then(|r| r.split('/').next())
            .map(str::to_owned)
    };
    // Each root's calls all used one descriptor number, and the two
    // stores' numbers differ.
    let numbers = |root| {
        let mut n: Vec<_> = calls
            .iter()
            .filter(|c| c.root == Some(root))
            .filter_map(fd_of)
            .collect();
        n.sort();
        n.dedup();
        n
    };
    let (na, nb) = (numbers(ra), numbers(rb));
    assert_eq!(na.len(), 1, "{na:?}");
    assert_eq!(nb.len(), 1, "{nb:?}");
    assert_ne!(na, nb);
    assert!(
        calls
            .iter()
            .filter(|c| fd_of(c).as_ref() == na.first() || fd_of(c).as_ref() == nb.first())
            .all(|c| c.root.is_some()),
        "a refused call"
    );
}

#[test]
fn db_filename_stays_descriptor_relative() {
    let d = tmp();
    let store = open_settled(&d.path().join("state")).unwrap();
    let shown = crate::vfs::db_filename(&store.conn()).unwrap();
    assert!(shown.starts_with("/proc/self/fd/"), "{shown}");
    assert!(shown.ends_with("/desk.db"), "{shown}");
    let second = store.connection().unwrap();
    let shown = crate::vfs::db_filename(&second.conn()).unwrap();
    assert!(shown.starts_with("/proc/self/fd/"), "{shown}");
}

#[test]
fn every_connection_keeps_temporary_tables_in_memory() {
    let d = tmp();
    let store = open_settled(&d.path().join("state")).unwrap();
    for s in [&store, &store.connection().unwrap()] {
        let t: i64 = s
            .conn()
            .query_row("PRAGMA temp_store", [], |r| r.get(0))
            .unwrap();
        assert_eq!(t, 2, "MEMORY");
    }
}

#[test]
fn close_and_reopen_reregisters_root() {
    let d = tmp();
    let state = d.path().join("state");
    for i in 0..3 {
        let s = open_settled(&state).unwrap();
        let c = s.connection().unwrap();
        write(&c, i);
        drop(s);
        write(&c, 10 + i);
        drop(c);
        assert!(
            !state.join("desk.db-wal").exists(),
            "the last close checkpoints"
        );
    }
}

#[test]
fn proc_not_matching_root_refused() {
    let d = tmp();
    std::fs::write(d.path().join("f"), b"x").unwrap();
    let file = std::fs::File::open(d.path().join("f")).unwrap();
    use std::os::fd::AsFd;
    assert!(crate::vfs::check_proc(file.as_fd()).is_err());
    let dir = std::fs::File::open(d.path()).unwrap();
    crate::vfs::check_proc(dir.as_fd()).unwrap();
}

#[test]
fn new_database_published_without_replacing() {
    let d = tmp();
    let state = d.path().join("state");
    std::fs::create_dir(&state).unwrap();
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = nix::fcntl::open(
        &state,
        nix::fcntl::OFlag::O_RDONLY | nix::fcntl::OFlag::O_DIRECTORY,
        nix::sys::stat::Mode::empty(),
    )
    .unwrap();
    std::fs::write(state.join("desk.db"), b"already here").unwrap();
    std::fs::write(state.join("desk.db.new-test"), b"the private build").unwrap();
    crate::root::publish_build(&root, "desk.db.new-test").unwrap();
    assert_eq!(
        std::fs::read(state.join("desk.db")).unwrap(),
        b"already here"
    );
    assert!(!state.join("desk.db.new-test").exists());
}

// ---------------------------------------------------------------------
// The root identity (DESIGN 5.7, review P89-C6).

fn chmod(p: &Path, mode: u32) {
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
}

fn refused(r: Result<Store, crate::StoreError>, want: &str) {
    match r {
        Err(crate::StoreError::Refused(m)) => assert!(m.contains(want), "{m}"),
        Err(e) => panic!("expected a refusal containing {want:?}, got {e}"),
        Ok(_) => panic!("expected a refusal containing {want:?}"),
    }
}

/// A private directory to put a state directory in.
fn new_state(parent: &Path, name: &str) -> std::path::PathBuf {
    let p = parent.join(name);
    std::fs::create_dir(&p).unwrap();
    chmod(&p, 0o700);
    p
}

#[test]
fn copied_state_dir_identity_mismatch_refused() {
    let d = tmp();
    let a = d.path().join("a");
    drop(open_settled(&a).unwrap());
    let recorded = open_settled(&a).unwrap().state_identity().to_owned();
    let b = new_state(d.path(), "b");
    std::fs::copy(a.join("desk.db"), b.join("desk.db")).unwrap();
    match open_settled(&b) {
        Err(crate::StoreError::Refused(m)) => {
            assert!(m.contains(&recorded), "{m}");
            assert!(m.contains("state adopt"), "{m}");
        }
        other => panic!("{:?}", other.err()),
    }
    // Adopting it records the new identity, and it starts.
    let s = adoptable(&b);
    let plan = s.adopt(false, chrono::Utc::now()).unwrap();
    assert_eq!(plan.recorded.as_deref(), Some(recorded.as_str()));
    let events = s.state_events().unwrap();
    assert_eq!(events.last().unwrap().kind, "adopted");
    drop(s);
    open_settled(&b).unwrap();
}

#[test]
fn legacy_database_enrolled_with_migration_once() {
    let d = tmp();
    let state = new_state(d.path(), "state");
    {
        let c = rusqlite::Connection::open(state.join("desk.db")).unwrap();
        for (i, sql) in crate::MIGRATIONS.iter().take(23).enumerate() {
            c.execute_batch(sql).unwrap();
            c.pragma_update(None, "user_version", i64::try_from(i + 1).unwrap())
                .unwrap();
        }
    }
    chmod(&state.join("desk.db"), 0o600);
    let s = open_settled(&state).unwrap();
    let events = s.state_events().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, "enrolled");
    assert_eq!(events[0].current, s.state_identity());
    drop(s);
    let s = open_settled(&state).unwrap();
    assert_eq!(s.state_events().unwrap().len(), 1, "enrolled once");
}

#[test]
fn enrolled_schema_missing_identity_refused() {
    let d = tmp();
    let state = d.path().join("state");
    drop(open_settled(&state).unwrap());
    {
        let c = rusqlite::Connection::open(state.join("desk.db")).unwrap();
        c.execute("DELETE FROM meta WHERE key = 'root_identity'", [])
            .unwrap();
    }
    refused(open_settled(&state), "records no state directory identity");
}

#[test]
fn adopt_refused_while_desk_running() {
    let d = tmp();
    let state = d.path().join("state");
    let running = open_settled(&state).unwrap();
    assert!(matches!(
        Store::open_for_adoption(&state),
        Err(crate::StoreError::AlreadyRunning)
    ));
    drop(running);
}

// ---------------------------------------------------------------------
// Product backups (DESIGN 5.7, reviews P92-C2, P93-C2, P94).

/// PLAN `side_file_link_swap_refused_by_nofollow` (review P95-C3): a WAL
/// replaced by a link after the files were inspected is refused by the
/// shim's `O_NOFOLLOW` open, and its target is never touched.
#[test]
fn side_file_swapped_after_preflight_refused_by_nofollow() {
    use std::os::unix::fs::MetadataExt;
    let d = tmp();
    let state = d.path().join("state");
    drop(open_settled(&state).unwrap());
    let elsewhere = d.path().join("elsewhere");
    std::fs::write(&elsewhere, b"not a WAL").unwrap();
    let mtime = std::fs::metadata(&elsewhere).unwrap().mtime_nsec();
    let wal = state.join("desk.db-wal");
    assert!(!wal.exists(), "inspection saw no WAL");
    let (target, link) = (elsewhere.clone(), wal.clone());
    crate::faults::on_failpoint("open.before_write", move || {
        std::os::unix::fs::symlink(&target, &link).unwrap();
    });
    let mark = log::mark();
    assert!(open_settled(&state).is_err());
    let root = identity(&state);
    assert!(
        log::since(mark)
            .iter()
            .any(|c| c.call == "open" && c.path.ends_with("/desk.db-wal") && c.root == Some(root)),
        "the WAL was opened through the root"
    );
    assert!(std::fs::symlink_metadata(&wal).unwrap().is_symlink());
    assert_eq!(std::fs::read(&elsewhere).unwrap(), b"not a WAL");
    assert_eq!(std::fs::metadata(&elsewhere).unwrap().mtime_nsec(), mtime);
}

const EXT4: i64 = 0xEF53;

/// A running store with something in it, and a trusted destination.
fn backup_setup() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let d = tmp();
    let state = d.path().join("state");
    let s = open_settled(&state).unwrap();
    write(&s, 1);
    drop(s);
    let dest = new_state(d.path(), "backups");
    (d, state, dest)
}

fn flag_of(file: &Path) -> Option<String> {
    let c = rusqlite::Connection::open_with_flags(
        format!("file:{}?immutable=1", file.display()),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI,
    )
    .unwrap();
    c.query_row(
        "SELECT value FROM meta WHERE key = 'needs_adoption'",
        [],
        |r| r.get(0),
    )
    .ok()
}

fn privates(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.starts_with(crate::PRIVATE_PREFIX))
        .collect();
    v.sort();
    v
}

#[test]
fn published_backup_always_carries_needs_adoption() {
    let (d, state, dest) = backup_setup();
    crate::faults::pretend_filesystem(Some(EXT4));
    let s = open_settled(&state).unwrap();
    let r = s.backup(&dest.join("desk-backup.db")).unwrap();
    assert!(r.leftovers.is_empty());
    assert_eq!(flag_of(&r.path).as_deref(), Some("1"));
    assert!(privates(&dest).is_empty());
    // `needs_adoption_set_only_in_the_copy`.
    let live: Option<String> = s
        .conn()
        .query_row(
            "SELECT value FROM meta WHERE key = 'needs_adoption'",
            [],
            |r| r.get(0),
        )
        .ok();
    assert_eq!(live, None);
    drop(s);
    // Restored elsewhere: refused until `adopt --restored`.
    let other = new_state(d.path(), "restored");
    std::fs::copy(&r.path, other.join("desk.db")).unwrap();
    refused(open_settled(&other), "adopt --restored");
    let a = adoptable(&other);
    a.adopt(true, chrono::Utc::now()).unwrap();
    assert_eq!(a.state_events().unwrap().last().unwrap().kind, "restored");
    drop(a);
    open_settled(&other).unwrap();
}

#[test]
fn product_backup_restored_in_place_refuses_startup_until_adopt() {
    let (_d, state, dest) = backup_setup();
    crate::faults::pretend_filesystem(Some(EXT4));
    let s = open_settled(&state).unwrap();
    let identity = s.state_identity().to_owned();
    let r = s.backup(&dest.join("b.db")).unwrap();
    write(&s, 2);
    drop(s);
    // The same root: the identity check alone cannot see the restore.
    std::fs::remove_file(state.join("desk.db")).unwrap();
    std::fs::copy(&r.path, state.join("desk.db")).unwrap();
    refused(open_settled(&state), "adopt --restored");
    let a = adoptable(&state);
    assert_eq!(a.state_identity(), identity);
    // Adopted without `--restored`: a product backup is recorded as a
    // restore all the same (VM stage A finding).
    let plan = a.adopt(false, chrono::Utc::now()).unwrap();
    assert!(plan.needs_adoption);
    assert_eq!(a.state_events().unwrap().last().unwrap().kind, "restored");
    drop(a);
    let s = open_settled(&state).unwrap();
    // The restored state is the backup's.
    assert_eq!(
        s.clock_high_water().unwrap().unwrap().timestamp(),
        1_800_000_001
    );
}

#[test]
fn backup_never_replaces_destination() {
    let (_d, state, dest) = backup_setup();
    crate::faults::pretend_filesystem(Some(EXT4));
    std::fs::write(dest.join("b.db"), b"keep me").unwrap();
    let s = open_settled(&state).unwrap();
    assert!(matches!(
        s.backup(&dest.join("b.db")),
        Err(crate::StoreError::Refused(m)) if m.contains("exists")
    ));
    assert_eq!(std::fs::read(dest.join("b.db")).unwrap(), b"keep me");
    assert!(privates(&dest).is_empty());
}

#[test]
fn backup_destination_inside_state_root_refused() {
    let (_d, state, _dest) = backup_setup();
    crate::faults::pretend_filesystem(Some(EXT4));
    let s = open_settled(&state).unwrap();
    for at in [state.join("b.db"), state.join("evidence/b.db")] {
        assert!(
            matches!(s.backup(&at), Err(crate::StoreError::Refused(m)) if m.contains("state directory")),
            "{}",
            at.display()
        );
    }
}

#[test]
fn backup_destination_untrusted_refused() {
    let (d, state, _dest) = backup_setup();
    crate::faults::pretend_filesystem(Some(EXT4));
    let s = open_settled(&state).unwrap();
    for (name, mode) in [("g", 0o770), ("o", 0o707), ("sticky", 0o1777)] {
        let dir = new_state(d.path(), name);
        chmod(&dir, mode);
        assert!(
            matches!(
                s.backup(&dir.join("b.db")),
                Err(crate::StoreError::UntrustedAncestor(_))
            ),
            "{name}"
        );
    }
    let real = new_state(d.path(), "real");
    std::os::unix::fs::symlink(&real, d.path().join("link")).unwrap();
    assert!(s.backup(&d.path().join("link/b.db")).is_err());
    assert!(s.backup(&d.path().join("missing/b.db")).is_err());
    assert!(privates(&real).is_empty());
}

#[test]
fn backup_unsupported_filesystem_refused() {
    let (_d, state, dest) = backup_setup();
    let s = open_settled(&state).unwrap();
    // tmpfs, NFS, FUSE, SMB.
    for magic in [0x0102_1994, 0x6969, 0x6573_5546, 0xFE53_4D42] {
        crate::faults::pretend_filesystem(Some(magic));
        assert!(
            matches!(
                s.backup(&dest.join("b.db")),
                Err(crate::StoreError::Refused(m)) if m.contains("filesystem")
            ),
            "{magic:#x}"
        );
    }
    assert!(privates(&dest).is_empty());
    assert!(!dest.join("b.db").exists());
}

#[test]
fn backup_leftover_private_file_reported_not_removed() {
    let (_d, state, dest) = backup_setup();
    crate::faults::pretend_filesystem(Some(EXT4));
    let left = format!("{}dead{}", crate::PRIVATE_PREFIX, crate::PRIVATE_SUFFIX);
    std::fs::write(dest.join(&left), b"from a crash").unwrap();
    // Its side files, as a reset leaves them (VM stage A finding).
    let sides: Vec<String> = ["-journal", "-shm", "-wal"]
        .iter()
        .map(|s| format!("{left}{s}"))
        .collect();
    for f in &sides {
        std::fs::write(dest.join(f), b"").unwrap();
    }
    // Names that only resemble them are not leftovers.
    for other in [
        "notes.txt".to_owned(),
        format!("{left}.bak"),
        format!("{left}-other"),
        format!("{}dead.db", crate::PRIVATE_PREFIX),
    ] {
        std::fs::write(dest.join(other), b"").unwrap();
    }
    let s = open_settled(&state).unwrap();
    let r = s.backup(&dest.join("b.db")).unwrap();
    let mut want = vec![left.clone()];
    want.extend(sides.iter().cloned());
    assert_eq!(r.leftovers, want);
    assert!(
        sides.iter().all(|f| dest.join(f).exists()),
        "nothing removed"
    );
    assert_eq!(std::fs::read(dest.join(&left)).unwrap(), b"from a crash");
}

#[test]
fn backup_without_hard_links_refused_and_cleaned_up() {
    let (_d, state, dest) = backup_setup();
    crate::faults::pretend_filesystem(Some(EXT4));
    let s = open_settled(&state).unwrap();
    let before = crate::faults::link_failures();
    crate::faults::fail_next_link(nix::libc::EPERM);
    assert!(matches!(
        s.backup(&dest.join("b.db")),
        Err(crate::StoreError::Refused(m)) if m.contains("hard-link")
    ));
    assert_eq!(crate::faults::link_failures(), before + 1, "injected once");
    assert!(!dest.join("b.db").exists());
    assert!(privates(&dest).is_empty());
}

#[test]
fn backup_interference_before_link_publishes_nothing() {
    let (_d, state, dest) = backup_setup();
    crate::faults::pretend_filesystem(Some(EXT4));
    let dir = dest.clone();
    crate::faults::on_failpoint("backup.before_publication", move || {
        let p = privates(&dir);
        let other = dir.join("other");
        std::fs::write(&other, b"not the backup").unwrap();
        std::fs::rename(&other, dir.join(&p[0])).unwrap();
    });
    let s = open_settled(&state).unwrap();
    assert!(matches!(
        s.backup(&dest.join("b.db")),
        Err(crate::StoreError::Refused(m)) if m.contains("replaced")
    ));
    assert!(!dest.join("b.db").exists());
    let p = privates(&dest);
    assert_eq!(p.len(), 1, "nothing was removed");
    assert_eq!(std::fs::read(dest.join(&p[0])).unwrap(), b"not the backup");
}

#[test]
fn backup_links_the_kept_descriptor() {
    use std::os::unix::fs::MetadataExt;
    let (_d, state, dest) = backup_setup();
    crate::faults::pretend_filesystem(Some(EXT4));
    let s = open_settled(&state).unwrap();
    // What is published is the kept, checked file, linked from its
    // descriptor into the destination directory's (review P95-C3).
    let r = s.backup(&dest.join("a.db")).unwrap();
    assert_eq!(std::fs::metadata(&r.path).unwrap().ino(), r.published_inode);
    let l = crate::faults::last_link().expect("the link was recorded");
    let fd = l
        .from
        .strip_prefix("/proc/self/fd/")
        .expect("a descriptor path");
    assert!(fd.parse::<u32>().is_ok(), "{}", l.from);
    assert_eq!(l.source_inode, Some(r.published_inode));
    assert_eq!(l.dir, identity(&dest));
    assert_eq!(l.name, "a.db");
    assert_eq!(l.flags, nix::fcntl::AtFlags::AT_SYMLINK_FOLLOW);
    // A replacement after the last check cannot change what is linked: the
    // checked file lost its last name, Linux will not link it, and the
    // other file is never published.
    let dir = dest.clone();
    crate::faults::on_failpoint("backup.before_link", move || {
        let p = privates(&dir);
        let other = dir.join("other");
        std::fs::write(&other, b"not the backup").unwrap();
        std::fs::rename(&other, dir.join(&p[0])).unwrap();
    });
    assert!(matches!(
        s.backup(&dest.join("b.db")),
        Err(crate::StoreError::Refused(m)) if m.contains("replaced")
    ));
    assert!(!dest.join("b.db").exists());
    let p = privates(&dest);
    assert_eq!(p.len(), 1, "the other file is not removed");
    assert_eq!(std::fs::read(dest.join(&p[0])).unwrap(), b"not the backup");
}

#[test]
fn backup_file_sync_failure_publishes_nothing() {
    let (_d, state, dest) = backup_setup();
    crate::faults::pretend_filesystem(Some(EXT4));
    let s = open_settled(&state).unwrap();
    let before = crate::faults::file_fsync_failures();
    crate::faults::fail_next_file_fsync();
    assert!(s.backup(&dest.join("b.db")).is_err());
    assert_eq!(
        crate::faults::file_fsync_failures(),
        before + 1,
        "injected once"
    );
    assert!(!dest.join("b.db").exists());
    assert!(privates(&dest).is_empty(), "the private file was removed");
}

#[test]
fn backup_directory_sync_failure_reported() {
    let (_d, state, dest) = backup_setup();
    crate::faults::pretend_filesystem(Some(EXT4));
    let s = open_settled(&state).unwrap();
    let before = crate::faults::dir_fsync_failures();
    crate::faults::fail_next_dir_fsync();
    match s.backup(&dest.join("b.db")) {
        Err(crate::StoreError::Refused(m)) => assert!(m.contains("power loss"), "{m}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        crate::faults::dir_fsync_failures(),
        before + 1,
        "injected once"
    );
    // Published and flagged all the same.
    assert_eq!(flag_of(&dest.join("b.db")).as_deref(), Some("1"));
}

/// Run by [`backup_killed_at_each_step`] in a child process. With
/// `UD_TEST_KILL_FILE` set to `write` or `sync`, it dies at the flag
/// commit's write of the flag or at the sync after it.
#[test]
#[ignore = "run as a child process by backup_killed_at_each_step"]
fn backup_child() {
    let state = std::env::var("UD_TEST_STATE").unwrap();
    let dest = std::path::PathBuf::from(std::env::var("UD_TEST_DEST").unwrap());
    let fault = match std::env::var("UD_TEST_KILL_FILE").as_deref() {
        Ok("write") => Some(crate::faults::FileFault::KillWrite),
        Ok("sync") => Some(crate::faults::FileFault::KillSync),
        _ => None,
    };
    if let Some(fault) = fault {
        // Armed only after the copy, so only the flag's commit matches.
        let dir = dest.parent().unwrap().to_owned();
        crate::faults::on_failpoint("backup.before_flag", move || {
            std::mem::forget(crate::faults::FileWatch::new(
                &dir,
                b"needs_adoption",
                fault,
            ));
        });
    }
    let s = open_settled(Path::new(&state)).unwrap();
    s.backup(&dest).unwrap();
}

/// PLAN `backup_killed_before_flag_publishes_nothing`,
/// `backup_killed_during_flag_commit_publishes_nothing`,
/// `backup_killed_before_publication_publishes_nothing` and
/// `backup_killed_after_link_leaves_only_flagged_links`. Each child must
/// die by `SIGKILL` at the point named, not in any other way (review
/// P95-C1).
#[test]
fn backup_killed_at_each_step() {
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::process::ExitStatusExt;
    for (point, kill_file, reached, linked) in [
        ("backup.before_flag", "", "backup.before_flag", false),
        ("", "write", "marked write", false),
        ("", "sync", "sync after the marked write", false),
        (
            "backup.before_publication",
            "",
            "backup.before_publication",
            false,
        ),
        ("backup.after_link", "", "backup.after_link", true),
    ] {
        let (d, state, dest) = backup_setup();
        let target = dest.join("b.db");
        let report = d.path().join("reached");
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "durable_tests::backup_child",
                "--ignored",
                "--test-threads=1",
            ])
            .env("UD_TEST_STATE", &state)
            .env("UD_TEST_DEST", &target)
            .env("UD_TEST_FAILPOINT", point)
            .env("UD_TEST_KILL_FILE", kill_file)
            .env("UD_TEST_REACHED", &report)
            .env("UD_TEST_PRETEND_FS", EXT4.to_string())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert_eq!(
            status.signal(),
            Some(nix::libc::SIGKILL),
            "{reached}: {status}"
        );
        assert_eq!(
            std::fs::read_to_string(&report).ok().as_deref(),
            Some(reached),
            "the child died where intended"
        );
        if linked {
            assert_eq!(flag_of(&target).as_deref(), Some("1"), "{reached}");
            for p in privates(&dest) {
                let m = std::fs::metadata(dest.join(&p)).unwrap();
                assert_eq!(
                    m.ino(),
                    std::fs::metadata(&target).unwrap().ino(),
                    "{reached}"
                );
            }
        } else {
            assert!(!target.exists(), "{reached}: nothing published");
        }
        // The live state still opens.
        drop(open_settled(&state).unwrap());
    }
}

/// VM stage A: a process asked to pause at a point reports it and stays
/// there, alive, until it is killed; the point's work never happens.
#[test]
fn pause_hook_holds_the_process_at_its_point() {
    use std::os::unix::process::ExitStatusExt;
    /// Kills and reaps the child however the test ends (review P110-C2).
    struct Reaped(std::process::Child);
    impl Drop for Reaped {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    const POINT: &str = "backup.before_publication";
    let (d, state, dest) = backup_setup();
    let target = dest.join("b.db");
    let report = d.path().join("reached");
    let mut child = Reaped(
        std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "durable_tests::backup_child",
                "--ignored",
                "--test-threads=1",
            ])
            .env("UD_TEST_STATE", &state)
            .env("UD_TEST_DEST", &target)
            .env("UD_TEST_PAUSE_AT", POINT)
            .env("UD_TEST_REACHED", &report)
            .env("UD_TEST_PRETEND_FS", EXT4.to_string())
            .env_remove("UD_TEST_FAILPOINT")
            .env_remove("UD_TEST_KILL_FILE")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    // The whole report, within a deadline; a child that ends first fails.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        if std::fs::read_to_string(&report).is_ok_and(|r| r == POINT) {
            break;
        }
        assert!(
            child.0.try_wait().unwrap().is_none(),
            "the child ended before pausing"
        );
        assert!(std::time::Instant::now() < deadline, "never paused");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(child.0.try_wait().unwrap().is_none(), "still paused");
    assert!(!target.exists(), "nothing published while paused");
    child.0.kill().unwrap();
    let status = child.0.wait().unwrap();
    assert_eq!(status.signal(), Some(nix::libc::SIGKILL));
    drop(open_settled(&state).unwrap());
}
