mod common;

use std::os::unix::fs::PermissionsExt;
use std::process::Command;

use chrono::NaiveTime;
use common::*;
use ud_store::{Actor, Schedule, ScheduleSpec, Store, StoreError};

#[test]
fn catalog_revisions_are_immutable_and_reload() {
    let dir = private_tempdir();
    {
        let store = Store::open(dir.path()).unwrap();
        assert!(store.current_catalog().unwrap().is_none());
        let r1 = store.save_catalog(&examples(), Actor::Owner, 0).unwrap();
        assert_eq!(r1, 1);
        let mut cat = examples();
        edit_record(&mut cat, "example-cli", |r| {
            r.replace("Example CLI\"", "Example CLI 2\"")
        });
        let r2 = store.save_catalog(&cat, Actor::Owner, r1).unwrap();
        assert_eq!(r2, 2);
        assert_eq!(store.catalog_at(1).unwrap(), examples());
    }
    let store = Store::open(dir.path()).unwrap();
    let (rev, cat) = store.current_catalog().unwrap().unwrap();
    assert_eq!(rev, 2);
    assert_eq!(cat.record("example-cli").unwrap().name, "Example CLI 2");
}

#[test]
fn stale_expected_rev_conflicts() {
    let (_dir, store) = open_with_catalog();
    // Catalog.
    let err = store
        .save_catalog(&examples(), Actor::Owner, 0)
        .unwrap_err();
    assert!(matches!(
        err,
        StoreError::Conflict {
            expected: 0,
            current: 1
        }
    ));
    // Scope.
    let scope = store.scope().unwrap();
    assert!(matches!(
        store.save_scope(&scope.set, Actor::Owner, 0),
        Err(StoreError::Conflict { .. })
    ));
    // Schedule: two writers both read rev 0; the second loses.
    let spec = ScheduleSpec {
        time_of_day: NaiveTime::from_hms_opt(3, 30, 0).unwrap(),
        tz: "Europe/Berlin".into(),
        enabled: true,
    };
    store
        .set_schedule_at(Some(spec.clone()), Actor::Owner, 0, chrono::Utc::now())
        .unwrap();
    assert!(matches!(
        store.set_schedule_at(Some(spec), Actor::Owner, 0, chrono::Utc::now()),
        Err(StoreError::Conflict {
            expected: 0,
            current: 1
        })
    ));
}

#[test]
fn fresh_store_scope_is_draft() {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    let s = store.scope().unwrap();
    assert!(s.draft);
    assert_eq!(s.rev, 0);
    store.save_catalog(&examples(), Actor::Owner, 0).unwrap();
    let s = store.scope().unwrap();
    assert!(s.draft, "loading a catalog does not save scope");
    // Proposed: apps, components and OS entries on; excluded entries off.
    assert_eq!(s.set.get("example-cli"), Some(true));
    assert_eq!(s.set.get("example-cli-plugin"), Some(true));
    assert_eq!(s.set.get("demo-remote-os"), Some(true));
    assert_eq!(s.set.get("demo-legacy-alias"), Some(false));
    assert!(!s.set.in_scope("demo-legacy-alias"));
}

#[test]
fn fresh_store_schedule_is_unset() {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    assert_eq!(store.schedule().unwrap(), Schedule::Unset { rev: 0 });
}

#[test]
fn set_schedule_rejects_unknown_tz() {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    for tz in ["Mars/Olympus", "", "UTC+2", "../etc/passwd", "local"] {
        let spec = ScheduleSpec {
            time_of_day: NaiveTime::from_hms_opt(3, 0, 0).unwrap(),
            tz: tz.into(),
            enabled: true,
        };
        assert!(
            matches!(
                store.set_schedule_at(Some(spec), Actor::Owner, 0, chrono::Utc::now()),
                Err(StoreError::Invalid(_))
            ),
            "accepted {tz:?}"
        );
    }
    assert_eq!(store.schedule().unwrap(), Schedule::Unset { rev: 0 });
}

#[test]
fn schedule_set_and_unset_are_revisions() {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    let spec = ScheduleSpec {
        time_of_day: NaiveTime::from_hms_opt(3, 30, 0).unwrap(),
        tz: "America/New_York".into(),
        enabled: true,
    };
    let s = store
        .set_schedule_at(Some(spec), Actor::Owner, 0, chrono::Utc::now())
        .unwrap();
    match &s {
        Schedule::Daily {
            time_of_day,
            tz,
            enabled,
            rev,
        } => {
            assert_eq!(time_of_day.to_string(), "03:30:00");
            assert_eq!(tz.name(), "America/New_York");
            assert!(*enabled);
            assert_eq!(*rev, 1);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(store.schedule().unwrap(), s);
    let s = store
        .set_schedule_at(None, Actor::Owner, 1, chrono::Utc::now())
        .unwrap();
    assert_eq!(s, Schedule::Unset { rev: 2 });
}

#[test]
fn clock_high_water_only_moves_forward() {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    assert_eq!(store.clock_high_water().unwrap(), None);
    assert_eq!(store.bump_clock_high_water(t(100)).unwrap(), t(100));
    assert_eq!(store.bump_clock_high_water(t(50)).unwrap(), t(100));
    assert_eq!(store.clock_high_water().unwrap(), Some(t(100)));
}

#[test]
fn state_files_are_private() {
    let dir = private_tempdir();
    let state = dir.path().join("state");
    let _store = Store::open(&state).unwrap();
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&state), 0o700);
    assert_eq!(mode(&state.join("desk.db")), 0o600);
    assert_eq!(mode(&state.join("instance.lock")), 0o600);
}

#[test]
fn group_readable_state_dir_refused() {
    let dir = private_tempdir();
    let state = dir.path().join("state");
    std::fs::create_dir(&state).unwrap();
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o750)).unwrap();
    assert!(matches!(
        Store::open(&state),
        Err(StoreError::InsecureStateDir(_))
    ));
}

/// Child half of `second_instance_refused_by_lock`; does nothing unless the
/// parent sets UD_TEST_STATE.
#[test]
#[ignore = "run as a child process by second_instance_refused_by_lock"]
fn child_open_store() {
    let Ok(state) = std::env::var("UD_TEST_STATE") else {
        return;
    };
    match Store::open(std::path::Path::new(&state)) {
        Ok(_) => std::process::exit(0),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(if matches!(e, StoreError::AlreadyRunning) {
                3
            } else {
                4
            });
        }
    }
}

#[test]
fn second_instance_refused_by_lock() {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    let child = || {
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "child_open_store", "--ignored", "--nocapture"])
            .env("UD_TEST_STATE", dir.path())
            .output()
            .unwrap()
    };
    let out = child();
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("already running"));
    // Released when the holder goes away.
    drop(store);
    assert_eq!(child().status.code(), Some(0));
}

// --- Astra M1-A finding 6 and Minor 1 ---

#[test]
fn concurrent_identical_evidence_writes_all_succeed() {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    const THREADS: usize = 16;
    const ROUNDS: usize = 8;
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(THREADS));
    let handles: Vec<_> = (0..THREADS)
        .map(|_| {
            let s = store.connection().unwrap();
            let b = barrier.clone();
            std::thread::spawn(move || {
                (0..ROUNDS)
                    .map(|round| {
                        // New content each round, so every writer misses the
                        // existence check and writes at the same moment.
                        let body = vec![b'a' + round as u8; 2 * 1024 * 1024];
                        b.wait();
                        s.put_evidence(&body)
                    })
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    let results: Vec<_> = handles
        .into_iter()
        .flat_map(|h| h.join().unwrap())
        .collect();
    let failures: Vec<_> = results.iter().filter(|r| r.is_err()).collect();
    assert!(
        failures.is_empty(),
        "{} of {} writes failed: {:?}",
        failures.len(),
        results.len(),
        failures[0]
    );
    let mut shas: Vec<String> = results.into_iter().map(Result::unwrap).collect();
    shas.sort();
    shas.dedup();
    assert_eq!(shas.len(), ROUNDS);
    for sha in &shas {
        assert_eq!(store.evidence(sha).unwrap().len(), 2 * 1024 * 1024);
    }
    // No temporary files are left behind.
    let names: Vec<_> = std::fs::read_dir(dir.path().join("evidence"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names.len(), ROUNDS, "{names:?}");
}

/// Reopens a store this test just closed. Another test in this binary
/// spawns a child process; between its fork and exec the child holds a copy
/// of every open descriptor, including a just-closed store's lock, so the
/// flock can outlive the drop by a moment (review P2-C3). Production
/// locking is unchanged: only `AlreadyRunning` is retried, briefly.
fn reopen(dir: &std::path::Path) -> Store {
    open_retrying(dir).unwrap()
}

/// [`reopen`]'s retry, returning what `Store::open` finally answers, for a
/// test that expects a refusal (review P156: the first open after a close
/// could see the lock still held and answer `AlreadyRunning`).
fn open_retrying(dir: &std::path::Path) -> Result<Store, StoreError> {
    for _ in 0..100 {
        match Store::open(dir) {
            Err(StoreError::AlreadyRunning) => {
                std::thread::sleep(std::time::Duration::from_millis(20))
            }
            other => return other,
        }
    }
    panic!("store still locked after 2 s");
}

#[test]
fn existing_state_files_are_tightened_on_open() {
    let dir = private_tempdir();
    let sha = {
        let store = Store::open(dir.path()).unwrap();
        store.put_evidence(b"x").unwrap()
    };
    let loosen = |p: &std::path::Path| {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o644)).unwrap()
    };
    // The database is refused rather than tightened: something else wrote
    // its mode, and it is opened only as the desk left it (DESIGN 5.7,
    // review P88-C8).
    loosen(&dir.path().join("desk.db"));
    assert!(matches!(
        open_retrying(dir.path()),
        Err(StoreError::Refused(m)) if m.contains("more open than 0600")
    ));
    std::fs::set_permissions(
        dir.path().join("desk.db"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let ev = dir.path().join("evidence").join(&sha);
    loosen(&dir.path().join("instance.lock"));
    loosen(&ev);
    std::fs::set_permissions(
        dir.path().join("evidence"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let _store = reopen(dir.path());
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&dir.path().join("instance.lock")), 0o600);
    assert_eq!(mode(&dir.path().join("evidence")), 0o700);
    assert_eq!(mode(&ev), 0o600);
}

// --- M1-A2 Minor 1: non-regular state entries are refused ---

#[test]
fn evidence_symlinks_and_odd_entries_refused() {
    let dir = private_tempdir();
    let sha = {
        let s = Store::open(dir.path()).unwrap();
        s.put_evidence(b"x").unwrap()
    };
    let other = private_tempdir();
    let target = other.path().join("t");
    std::fs::write(&target, b"other bytes").unwrap();
    // A hash-named symlink in evidence/.
    let ev = dir.path().join("evidence");
    std::fs::remove_file(ev.join(&sha)).unwrap();
    std::os::unix::fs::symlink(&target, ev.join(&sha)).unwrap();
    assert!(matches!(
        Store::open(dir.path()),
        Err(StoreError::InsecureStateDir(_))
    ));
    std::fs::remove_file(ev.join(&sha)).unwrap();
    // A directory entry in evidence/.
    std::fs::create_dir(ev.join("subdir")).unwrap();
    assert!(matches!(
        Store::open(dir.path()),
        Err(StoreError::InsecureStateDir(_))
    ));
    std::fs::remove_dir(ev.join("subdir")).unwrap();
    // evidence/ itself as a symlink.
    std::fs::remove_dir(&ev).unwrap();
    std::os::unix::fs::symlink(other.path(), &ev).unwrap();
    assert!(matches!(
        Store::open(dir.path()),
        Err(StoreError::InsecureStateDir(_))
    ));
    std::fs::remove_file(&ev).unwrap();
    // desk.db as a symlink: the database file rules refuse it (DESIGN 5.7).
    let db = dir.path().join("desk.db");
    std::fs::rename(&db, other.path().join("db")).unwrap();
    std::os::unix::fs::symlink(other.path().join("db"), &db).unwrap();
    assert!(matches!(
        Store::open(dir.path()),
        Err(StoreError::Refused(m)) if m.contains("not a regular file")
    ));
}

#[test]
fn evidence_read_refuses_symlink() {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    let sha = store.put_evidence(b"x").unwrap();
    let other = private_tempdir();
    std::fs::write(other.path().join("t"), b"other").unwrap();
    let p = dir.path().join("evidence").join(&sha);
    std::fs::remove_file(&p).unwrap();
    std::os::unix::fs::symlink(other.path().join("t"), &p).unwrap();
    assert!(store.evidence(&sha).is_err());
    assert!(store.put_evidence(b"x").is_err());
}

// --- M1-A2 Minor 2: a stale temporary file does not break writes ---

#[test]
fn stale_temp_file_does_not_fail_write() {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    let body = b"fresh content";
    let sha = ud_store::sha256_hex(body);
    // Leftovers from an interrupted earlier process with this PID.
    let ev = dir.path().join("evidence");
    for n in 0..64 {
        std::fs::write(
            ev.join(format!(".{sha}.{}.{n}.tmp", std::process::id())),
            b"stale",
        )
        .unwrap();
    }
    assert_eq!(store.put_evidence(body).unwrap(), sha);
    assert_eq!(store.evidence(&sha).unwrap(), body);
    // Stale files are not this writer's to delete.
    assert!(
        ev.join(format!(".{sha}.{}.0.tmp", std::process::id()))
            .exists()
    );
}

// --- Astra M1-B4: any catalog save voids enrollment of changed hosts -------

#[test]
fn catalog_save_clears_enrollment_of_changed_or_removed_hosts() {
    use ud_store::{HostIdentity, HostKey};
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    store.save_catalog(&examples(), Actor::Owner, 0).unwrap();
    let key = HostKey {
        fingerprint: "SHA256:synthetic".into(),
        key_type: "ssh-ed25519".into(),
        enrolled_at: t(0),
    };
    let id = HostIdentity {
        user_name: "deploy".into(),
        uid: 1001,
        quoting_ok: true,
        observed_at: t(0),
    };
    for h in ["demo-remote", "demo-local"] {
        store.set_host_key(h, &key).unwrap();
        store.set_host_identity(h, &id).unwrap();
    }
    // An unrelated record edit keeps both hosts' enrollment.
    let mut cat = examples();
    edit_record(&mut cat, "example-cli", |r| {
        r.replace("Example CLI\"", "Example CLI 2\"")
    });
    store.save_catalog(&cat, Actor::Owner, 1).unwrap();
    assert!(store.host_key("demo-remote").unwrap().is_some());
    // demo-remote's destination changes: its enrollment is void.
    let mut src = cat.to_sources();
    src.hosts = src
        .hosts
        .replace("demo-remote.example", "demo-moved.example");
    let moved = ud_core::catalog::Catalog::from_sources(
        &src,
        &ud_core::templates::ProbeRegistry::builtin(),
    )
    .unwrap();
    store.save_catalog(&moved, Actor::Owner, 2).unwrap();
    assert!(store.host_key("demo-remote").unwrap().is_none());
    assert!(store.host_identity("demo-remote").unwrap().is_none());
    assert!(store.host_identity("demo-local").unwrap().is_some());
    // Removing a host and adding it back needs fresh enrollment too.
    store.set_host_key("demo-remote", &key).unwrap();
    let mut src = moved.to_sources();
    let without: toml::Table = {
        let mut t: toml::Table = src.hosts.parse().unwrap();
        let hosts = t["host"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|h| h["id"].as_str() != Some("demo-remote"))
            .cloned()
            .collect();
        t.insert("host".into(), toml::Value::Array(hosts));
        t
    };
    let before = src.hosts.clone();
    src.hosts = toml::to_string(&without).unwrap();
    src.records
        .retain(|r| !r.contains("host = \"demo-remote\""));
    let removed = ud_core::catalog::Catalog::from_sources(
        &src,
        &ud_core::templates::ProbeRegistry::builtin(),
    )
    .unwrap();
    store.save_catalog(&removed, Actor::Owner, 3).unwrap();
    assert!(store.host_key("demo-remote").unwrap().is_none());
    src.hosts = before;
    let back = ud_core::catalog::Catalog::from_sources(
        &src,
        &ud_core::templates::ProbeRegistry::builtin(),
    )
    .unwrap();
    store.save_catalog(&back, Actor::Owner, 4).unwrap();
    assert!(store.host_key("demo-remote").unwrap().is_none());
}

/// DESIGN 2.1 item 7 (PLAN Task 33 Batch 6; review P341 finding 2): the
/// scope write checks its record ids against the current catalog in its
/// own transaction. A scope naming a record that a catalog save removed
/// after the page was built is refused, with nothing written.
#[test]
fn a_scope_naming_a_record_deleted_meanwhile_is_refused() {
    let (_dir, store) = open_with_catalog();
    let scope = store.scope().unwrap();
    let (rev, cat) = store.current_catalog().unwrap().unwrap();
    let gone = cat.records()[0].id.clone();
    let mut src = cat.to_sources();
    src.records = cat
        .records()
        .iter()
        .filter(|r| r.id != gone)
        .map(|r| r.to_toml())
        .collect();
    let fewer = ud_core::catalog::Catalog::from_sources(
        &src,
        &ud_core::templates::ProbeRegistry::builtin(),
    )
    .unwrap();
    store.save_catalog(&fewer, Actor::Owner, rev).unwrap();
    let mut set = ud_store::ScopeSet::draft_from(&cat);
    set.set(&gone, true);
    let err = store.save_scope(&set, Actor::Owner, scope.rev).unwrap_err();
    assert!(
        matches!(&err, StoreError::Invalid(why) if why.contains(&gone)),
        "{err}"
    );
    assert_eq!(store.scope().unwrap().rev, scope.rev);
}

/// DESIGN 2.1 item 12 (PLAN Task 33 Batch 6; review P342 finding 1): the
/// cleanup of a host's destination change turns its discovery off and
/// clears its roots, keeping the owner's denylist, so roots approved for
/// the old destination cannot apply to the new one.
#[test]
fn a_destination_change_ends_the_hosts_discovery_permission() {
    let (_dir, store) = open_with_catalog();
    store
        .set_discovery_host(&ud_store::DiscoveryHost {
            host_id: "demo-remote".into(),
            enabled: true,
            roots: vec!["/srv".into()],
            denylist: vec!["*.key".into()],
        })
        .unwrap();
    store
        .clear_host_state("demo-remote", chrono::Utc::now())
        .unwrap();
    let h = store.discovery_host("demo-remote").unwrap().unwrap();
    assert!(!h.enabled);
    assert!(h.roots.is_empty());
    assert_eq!(h.denylist, vec!["*.key".to_owned()]);
}

/// `host`'s bindings: a request key, an open discovery session whose
/// owner allowed one read of `/srv/app`, user files on network storage,
/// and discovery turned on under `/srv`. The key's slot and the session.
fn bind_host(store: &Store, host: &str) -> (String, i64) {
    use ud_secrets::SlotId;
    use ud_secrets::memory::MemoryStore;
    use ud_secrets::ops::SlotRef;
    let now = chrono::Utc::now();
    let slot = SlotRef::new(&SlotId::new().unwrap(), &MemoryStore::new());
    store.record_host_request_key(host, &slot, now).unwrap();
    let session = store
        .start_discovery(host, None, host, ud_store::Budget::default(), now)
        .unwrap();
    store.request_consent(session, "/srv/app", now).unwrap();
    assert!(
        store
            .answer_consent(
                session,
                "/srv/app",
                store
                    .pending_consent(session, "/srv/app")
                    .unwrap()
                    .unwrap_or(0),
                true,
                now
            )
            .unwrap()
    );
    store.set_user_files_on_network(host, true, now).unwrap();
    store
        .set_discovery_host(&ud_store::DiscoveryHost {
            host_id: host.into(),
            enabled: true,
            roots: vec!["/srv".into()],
            denylist: vec!["*.key".into()],
        })
        .unwrap();
    (slot.slot.as_str().to_owned(), session)
}

fn retired(dir: &std::path::Path, host: &str) -> Vec<String> {
    let c = rusqlite::Connection::open(dir.join("desk.db")).unwrap();
    let mut st = c
        .prepare(
            "SELECT slot FROM host_request_key_retirements WHERE host_id = ?1 ORDER BY retired_at",
        )
        .unwrap();
    st.query_map([host], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Whether `host` keeps every binding `bind_host` gave it.
fn bound(store: &Store, host: &str, session: i64) -> bool {
    let key = store.host_request_key(host).unwrap().is_some();
    let open = store
        .discovery_session(session)
        .unwrap()
        .unwrap()
        .ended_at
        .is_none();
    let storage = store.user_files_on_network(host).unwrap();
    let d = store.discovery_host(host).unwrap().unwrap();
    assert_eq!(d.denylist, vec!["*.key".to_owned()]);
    let explore = d.enabled || !d.roots.is_empty();
    assert!(
        key == open && open == storage && storage == explore,
        "{key} {open} {storage} {explore}"
    );
    key
}

fn catalog_of(src: &ud_core::catalog::CatalogSources) -> ud_core::catalog::Catalog {
    ud_core::catalog::Catalog::from_sources(src, &ud_core::templates::ProbeRegistry::builtin())
        .unwrap()
}

fn without_demo_remote(cat: &ud_core::catalog::Catalog) -> ud_core::catalog::Catalog {
    let mut src = cat.to_sources();
    let mut t: toml::Table = src.hosts.parse().unwrap();
    let hosts = t["host"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|h| h["id"].as_str() != Some("demo-remote"))
        .cloned()
        .collect();
    t.insert("host".into(), toml::Value::Array(hosts));
    src.hosts = toml::to_string(&t).unwrap();
    src.records
        .retain(|r| !r.contains("host = \"demo-remote\""));
    catalog_of(&src)
}

/// Review P409 Majors 1 and 2: a host whose destination changes, or that
/// is removed, loses its request key binding (kept for audit), its open
/// discovery sessions, so an allowed read can no longer be taken, and its
/// network-storage setting, in the catalog save itself, whatever path
/// saves it. A host saved back under the same id has none of them.
#[test]
fn a_moved_or_removed_host_loses_its_request_key_sessions_and_storage_setting() {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    store.save_catalog(&examples(), Actor::Owner, 0).unwrap();
    let (local_slot, local) = bind_host(&store, "demo-local");
    let (slot, session) = bind_host(&store, "demo-remote");
    let mut cat = examples();
    edit_record(&mut cat, "example-cli", |r| {
        r.replace("Example CLI\"", "Example CLI 2\"")
    });
    store.save_catalog(&cat, Actor::Owner, 1).unwrap();
    assert!(bound(&store, "demo-remote", session));
    let mut src = cat.to_sources();
    src.hosts = src
        .hosts
        .replace("demo-remote.example", "demo-moved.example");
    let moved = catalog_of(&src);
    store.save_catalog(&moved, Actor::Owner, 2).unwrap();
    assert!(!bound(&store, "demo-remote", session));
    assert!(
        !store
            .take_consent(session, "/srv/app", chrono::Utc::now())
            .unwrap()
    );
    assert_eq!(
        retired(dir.path(), "demo-remote"),
        std::slice::from_ref(&slot)
    );
    assert!(bound(&store, "demo-local", local));
    assert!(retired(dir.path(), "demo-local").is_empty());
    let (again, session) = bind_host(&store, "demo-remote");
    let removed = without_demo_remote(&moved);
    store.save_catalog(&removed, Actor::Owner, 3).unwrap();
    assert!(!bound(&store, "demo-remote", session));
    assert!(
        !store
            .take_consent(session, "/srv/app", chrono::Utc::now())
            .unwrap()
    );
    assert_eq!(retired(dir.path(), "demo-remote"), [slot, again]);
    store.save_catalog(&moved, Actor::Owner, 4).unwrap();
    assert!(store.host_request_key("demo-remote").unwrap().is_none());
    assert!(!store.user_files_on_network("demo-remote").unwrap());
    assert!(bound(&store, "demo-local", local));
    assert_eq!(
        store
            .host_request_key("demo-local")
            .unwrap()
            .unwrap()
            .slot
            .as_str(),
        local_slot
    );
}

/// Review P416 (browser observation; P421 item 4c): a host moved or
/// removed forgets the read helper staged on it, in the catalog save, so a
/// host saved back under the same id shows none until it is staged again.
/// Another host keeps its own.
#[test]
fn a_moved_or_removed_host_forgets_its_staged_read_helper() {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    store.save_catalog(&examples(), Actor::Owner, 0).unwrap();
    let helper = |host: &str| ud_store::ReadHelper {
        host: host.into(),
        platform: "linux-x86_64".into(),
        sha256: "a".repeat(64),
        path: "/var/cache/update-desk/helper/ud-read-helper".into(),
        hash_program: "sha256sum".into(),
        staged_at: chrono::Utc::now(),
    };
    store.set_read_helper(&helper("demo-local")).unwrap();
    store.set_read_helper(&helper("demo-remote")).unwrap();
    let mut src = examples().to_sources();
    src.hosts = src
        .hosts
        .replace("demo-remote.example", "demo-moved.example");
    let moved = catalog_of(&src);
    store.save_catalog(&moved, Actor::Owner, 1).unwrap();
    let mut gone = Vec::new();
    if store.read_helper("demo-remote").unwrap().is_some() {
        gone.push("moved");
    }
    store.set_read_helper(&helper("demo-remote")).unwrap();
    store
        .save_catalog(&without_demo_remote(&moved), Actor::Owner, 2)
        .unwrap();
    store.save_catalog(&moved, Actor::Owner, 3).unwrap();
    if store.read_helper("demo-remote").unwrap().is_some() {
        gone.push("removed and added again");
    }
    assert!(
        gone.is_empty(),
        "the staged helper is still shown: {gone:?}"
    );
    assert!(store.read_helper("demo-local").unwrap().is_some());
}

/// Review P409 Majors 1 and 2, on upgrade: a desk whose host moved before
/// version 62 kept that host's request key, open sessions and storage
/// setting. The upgrade retires, ends and resets every one whose host the
/// catalog history does not prove unchanged since it was made; a host
/// whose history does keeps them.
#[test]
fn the_upgrade_retires_bindings_the_catalog_history_does_not_prove() {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    store.save_catalog(&examples(), Actor::Owner, 0).unwrap();
    let (local_slot, local) = bind_host(&store, "demo-local");
    let (slot, session) = bind_host(&store, "demo-remote");
    drop(store);
    let mut src = examples().to_sources();
    src.hosts = src
        .hosts
        .replace("demo-remote.example", "demo-moved.example");
    let later = (chrono::Utc::now() + chrono::Duration::seconds(10))
        .to_rfc3339_opts(chrono::SecondsFormat::Micros, true);
    let raw = rusqlite::Connection::open(dir.path().join("desk.db")).unwrap();
    raw.execute(
        "INSERT INTO catalog_revs (rev, created_at, actor, sources) VALUES (2, ?1, 'owner', ?2)",
        rusqlite::params![later, serde_json::to_string(&src).unwrap()],
    )
    .unwrap();
    raw.execute_batch(
        "DROP TABLE IF EXISTS host_request_key_retirements;
         PRAGMA user_version = 61;",
    )
    .unwrap();
    drop(raw);
    let store = Store::open(dir.path()).unwrap();
    assert!(!bound(&store, "demo-remote", session));
    assert!(
        !store
            .take_consent(session, "/srv/app", chrono::Utc::now())
            .unwrap()
    );
    assert_eq!(retired(dir.path(), "demo-remote"), [slot]);
    assert!(bound(&store, "demo-local", local));
    assert!(
        store
            .take_consent(local, "/srv/app", chrono::Utc::now())
            .unwrap()
    );
    assert_eq!(
        store
            .host_request_key("demo-local")
            .unwrap()
            .unwrap()
            .slot
            .as_str(),
        local_slot
    );
}

/// Review P410 Major 1: no binding names the catalog revision it was made
/// under, and the desk's clock gives no sound order, so the upgrade proves
/// nothing from timestamps. A host whose card history holds any move loses
/// its bindings, even when the move's revision is stamped before them (a
/// clock stepped back); a host whose card never changed keeps them.
#[test]
fn the_upgrade_retires_bindings_when_a_clock_step_hides_the_move() {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    store.save_catalog(&examples(), Actor::Owner, 0).unwrap();
    let (_, local) = bind_host(&store, "demo-local");
    let (slot, session) = bind_host(&store, "demo-remote");
    drop(store);
    let mut src = examples().to_sources();
    src.hosts = src
        .hosts
        .replace("demo-remote.example", "demo-moved.example");
    let earlier = (chrono::Utc::now() - chrono::Duration::seconds(60))
        .to_rfc3339_opts(chrono::SecondsFormat::Micros, true);
    let raw = rusqlite::Connection::open(dir.path().join("desk.db")).unwrap();
    raw.execute(
        "INSERT INTO catalog_revs (rev, created_at, actor, sources) VALUES (2, ?1, 'owner', ?2)",
        rusqlite::params![earlier, serde_json::to_string(&src).unwrap()],
    )
    .unwrap();
    raw.execute_batch(
        "DROP TABLE IF EXISTS host_request_key_retirements;
         PRAGMA user_version = 61;",
    )
    .unwrap();
    drop(raw);
    let store = Store::open(dir.path()).unwrap();
    assert!(!bound(&store, "demo-remote", session));
    assert!(
        !store
            .take_consent(session, "/srv/app", chrono::Utc::now())
            .unwrap()
    );
    assert_eq!(retired(dir.path(), "demo-remote"), [slot]);
    assert!(bound(&store, "demo-local", local));
}

/// Review P410 Minor: a retirement is never replaced, not even by SQLite's
/// `REPLACE`, whose delete fires no trigger under default settings.
#[test]
fn a_retirement_is_never_replaced() {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    store.save_catalog(&examples(), Actor::Owner, 0).unwrap();
    let (slot, _) = bind_host(&store, "demo-remote");
    let removed = without_demo_remote(&examples());
    store.save_catalog(&removed, Actor::Owner, 1).unwrap();
    drop(store);
    let raw = rusqlite::Connection::open(dir.path().join("desk.db")).unwrap();
    let row = || -> (String, String) {
        raw.query_row(
            "SELECT host_id, retired_at FROM host_request_key_retirements WHERE slot = ?1",
            [&slot],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    };
    let kept = row();
    assert_eq!(kept.0, "demo-remote");
    for verb in ["INSERT OR REPLACE INTO", "REPLACE INTO"] {
        let r = raw.execute(
            &format!(
                "{verb} host_request_key_retirements
                     (host_id, slot, backend, store_id, created_at, retired_at)
                 VALUES ('demo-other', ?1, 'memory', 'store-x', 'then', 'now')"
            ),
            [&slot],
        );
        assert!(r.is_err(), "{verb}");
        assert_eq!(row(), kept, "{verb}");
    }
    let other = format!("cred-{}", "e".repeat(32));
    let r = raw.execute(
        "INSERT OR REPLACE INTO host_request_key_retirements
             (rowid, host_id, slot, backend, store_id, created_at, retired_at)
         VALUES ((SELECT rowid FROM host_request_key_retirements WHERE slot = ?1),
                 'demo-other', ?2, 'memory', 'store-x', 'then', 'now')",
        [&slot, &other],
    );
    assert!(r.is_err(), "a REPLACE on the rowid (review P412)");
    assert_eq!(row(), kept, "a REPLACE on the rowid");
}

/// Every file in `dir`, by name, with its bytes.
fn files_of(dir: &std::path::Path) -> Vec<(String, Vec<u8>)> {
    let mut out: Vec<(String, Vec<u8>)> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap())
        .filter(|e| e.file_type().unwrap().is_file())
        .map(|e| {
            (
                e.file_name().to_string_lossy().into_owned(),
                std::fs::read(e.path()).unwrap(),
            )
        })
        .collect();
    out.sort();
    out
}

/// Review P411: migration 62's preview reads a desk at schema 61 read-only
/// and names, per host, what the migration then does, with the product's
/// own parser and decision: a move hidden by a clock step, a removal, a
/// removal and reappearance, and a revision this build cannot read (one
/// whose sources lack `records`) all retire, and a card that never changed
/// keeps. The preview writes nothing, and runs no migration.
#[test]
fn the_preview_names_what_migration_62_keeps_and_retires() {
    use ud_store::CardHistory::{Moved, Reappeared, Removed, Unchanged, Unreadable};
    let ex = examples().to_sources();
    let mut moved = ex.clone();
    moved.hosts = moved
        .hosts
        .replace("demo-remote.example", "demo-moved.example");
    let gone = without_demo_remote(&examples()).to_sources();
    let json = |s: &ud_core::catalog::CatalogSources| serde_json::to_string(s).unwrap();
    let unreadable = serde_json::json!({ "hosts": ex.hosts }).to_string();
    let earlier = chrono::Utc::now() - chrono::Duration::seconds(60);
    let cases: Vec<(&str, Vec<String>, [ud_store::CardHistory; 2])> = vec![
        ("clock step", vec![json(&moved)], [Unchanged, Moved]),
        ("removal", vec![json(&gone)], [Unchanged, Removed]),
        (
            "removal and reappearance",
            vec![json(&gone), json(&ex)],
            [Unchanged, Reappeared],
        ),
        (
            "unreadable revision",
            vec![unreadable, json(&ex)],
            [Unreadable, Unreadable],
        ),
        ("no change", vec![json(&ex)], [Unchanged, Unchanged]),
    ];
    for (case, later, want) in cases {
        let dir = private_tempdir();
        let store = Store::open(dir.path()).unwrap();
        store.save_catalog(&examples(), Actor::Owner, 0).unwrap();
        let (_, local) = bind_host(&store, "demo-local");
        let (_, remote) = bind_host(&store, "demo-remote");
        drop(store);
        let raw = rusqlite::Connection::open(dir.path().join("desk.db")).unwrap();
        for (i, sources) in later.iter().enumerate() {
            raw.execute(
                "INSERT INTO catalog_revs (rev, created_at, actor, sources)
                 VALUES (?1, ?2, 'owner', ?3)",
                rusqlite::params![
                    i64::try_from(i).unwrap() + 2,
                    earlier.to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
                    sources
                ],
            )
            .unwrap();
        }
        raw.execute_batch(
            "DROP TABLE IF EXISTS host_request_key_retirements;
             PRAGMA user_version = 61;",
        )
        .unwrap();
        drop(raw);
        if case == "no change" {
            let open = rusqlite::Connection::open(dir.path().join("desk.db")).unwrap();
            let revs: i64 = open
                .query_row("SELECT count(*) FROM catalog_revs", [], |r| r.get(0))
                .unwrap();
            assert_eq!(revs, 2);
            assert!(dir.path().join("desk.db-wal").exists());
            let refused = ud_store::preview_binding_retirements(&dir.path().join("desk.db"));
            assert!(
                matches!(&refused, Err(StoreError::Refused(why)) if why.contains("may be running")),
                "{refused:?}"
            );
        }
        let before = files_of(dir.path());
        assert!(!dir.path().join("desk.db-wal").exists(), "{case}");
        let (schema, plan) =
            ud_store::preview_binding_retirements(&dir.path().join("desk.db")).unwrap();
        assert_eq!(files_of(dir.path()), before, "{case}: the preview wrote");
        assert_eq!(schema, 61, "{case}");
        let got: Vec<(&str, ud_store::CardHistory, bool)> = plan
            .iter()
            .map(|p| (p.host_id.as_str(), p.history, p.kept()))
            .collect();
        assert_eq!(
            got,
            [
                ("demo-local", want[0], want[0] == Unchanged),
                ("demo-remote", want[1], want[1] == Unchanged),
            ],
            "{case}"
        );
        assert!(
            plan.iter()
                .all(|p| p.request_key && p.open_sessions == 1 && p.network_storage && p.discovery)
        );
        let store = Store::open(dir.path()).unwrap();
        for (host, session, p) in [
            ("demo-local", local, &plan[0]),
            ("demo-remote", remote, &plan[1]),
        ] {
            assert_eq!(bound(&store, host, session), p.kept(), "{case}: {host}");
            assert_eq!(
                retired(dir.path(), host).len(),
                usize::from(!p.kept()),
                "{case}: {host}"
            );
        }
        drop(store);
        let (schema, plan) =
            ud_store::preview_binding_retirements(&dir.path().join("desk.db")).unwrap();
        assert!(
            schema >= 62 && plan.is_empty(),
            "{case}: after the migration"
        );
    }
}

/// Review P412: the preview given a symbolic link to a database reads
/// the link's target, and refuses when a WAL lies beside that target.
#[test]
fn the_preview_follows_a_link_to_the_database_before_looking_for_its_wal() {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    store.save_catalog(&examples(), Actor::Owner, 0).unwrap();
    bind_host(&store, "demo-remote");
    drop(store);
    let db = dir.path().join("desk.db");
    let raw = rusqlite::Connection::open(&db).unwrap();
    raw.execute_batch(
        "DROP TABLE IF EXISTS host_request_key_retirements;
         PRAGMA user_version = 61;",
    )
    .unwrap();
    drop(raw);
    let links = private_tempdir();
    let link = links.path().join("copy.db");
    std::os::unix::fs::symlink(&db, &link).unwrap();
    assert!(ud_store::preview_binding_retirements(&link).is_ok());
    let open = rusqlite::Connection::open(&db).unwrap();
    let revs: i64 = open
        .query_row("SELECT count(*) FROM catalog_revs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(revs, 1);
    assert!(dir.path().join("desk.db-wal").exists());
    let refused = ud_store::preview_binding_retirements(&link);
    assert!(
        matches!(&refused, Err(StoreError::Refused(why)) if why.contains("may be running")),
        "{refused:?}"
    );
}

/// A desk at schema 62, as `main27` left it: `history` recorded (catalog
/// saves and enrolment revisions), then both demo hosts bound.
fn desk_at_62(history: impl FnOnce(&Store)) -> (tempfile::TempDir, i64, i64) {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    store.save_catalog(&examples(), Actor::Owner, 0).unwrap();
    store.trust_wrapper_release(&click_wrapper(), t(0)).unwrap();
    history(&store);
    let (_, local) = bind_host(&store, "demo-local");
    let (_, remote) = bind_host(&store, "demo-remote");
    drop(store);
    let raw = rusqlite::Connection::open(dir.path().join("desk.db")).unwrap();
    raw.execute_batch(
        "DROP TABLE IF EXISTS host_binding_epochs;
         PRAGMA user_version = 62;",
    )
    .unwrap();
    drop(raw);
    (dir, local, remote)
}

fn remote_enrolled_with(store: &Store, host_key: &str) {
    let mut e = click_remote_enrolment(0);
    e.host_key = Some(host_key.into());
    store.record_host_enrolment(&e).unwrap();
}

/// Review P416 item 1, on upgrade: migration 63 reads each bound host's
/// enrolment history at its card's current destination. Another
/// machine's host key there (a replacement at the same address), or a
/// revision this build cannot read, retires the host's bindings, as a move
/// does; one host key, a host that only moved (migration 62's case, not
/// read again), and the desk's own machine keep them.
#[test]
fn migration_63_retires_the_bindings_of_a_host_whose_machine_was_replaced() {
    let other = format!("SHA256:{}", "B".repeat(43));
    type Case<'a> = (&'static str, Box<dyn FnOnce(&Store) + 'a>, bool);
    let cases: Vec<Case<'_>> = vec![
        (
            "replaced",
            Box::new(|s: &Store| {
                remote_enrolled_with(s, CLICK_FP);
                remote_enrolled_with(s, &other);
            }),
            false,
        ),
        (
            "one machine",
            Box::new(|s: &Store| {
                remote_enrolled_with(s, CLICK_FP);
                remote_enrolled_with(s, CLICK_FP);
            }),
            true,
        ),
        (
            "moved, then enrolled once there",
            Box::new(|s: &Store| {
                remote_enrolled_with(s, CLICK_FP);
                let mut src = examples().to_sources();
                src.hosts = src
                    .hosts
                    .replace("demo-remote.example", "demo-moved.example");
                s.save_catalog(&catalog_of(&src), Actor::Owner, 1).unwrap();
                let mut e = click_remote_enrolment(0);
                e.destination = ud_core::enrolment::Destination::Ssh {
                    address: "demo-moved.example".into(),
                    port: 22,
                };
                e.host_key = Some(format!("SHA256:{}", "C".repeat(43)));
                s.record_host_enrolment(&e).unwrap();
            }),
            true,
        ),
        (
            "unreadable revision",
            Box::new(|s: &Store| remote_enrolled_with(s, CLICK_FP)),
            false,
        ),
    ];
    for (case, history, kept) in cases {
        let unreadable = case == "unreadable revision";
        let (dir, local, remote) = desk_at_62(history);
        if unreadable {
            let raw = rusqlite::Connection::open(dir.path().join("desk.db")).unwrap();
            raw.execute(
                "INSERT INTO host_enrolments (host_id, rev, content_json, content_sha256,
                     clock_offset_ms, first_observed_at, last_observed_at)
                 SELECT 'demo-remote', max(rev) + 1, '{\"not\":\"an enrolment\"}', ?1, 0,
                        '2026-01-01T00:00:00.000000Z', '2026-01-01T00:00:00.000000Z'
                 FROM host_enrolments WHERE host_id = 'demo-remote'",
                ["a".repeat(64)],
            )
            .unwrap();
        }
        let store = Store::open(dir.path()).unwrap();
        assert_eq!(bound(&store, "demo-remote", remote), kept, "{case}");
        assert_eq!(
            retired(dir.path(), "demo-remote").len(),
            usize::from(!kept),
            "{case}"
        );
        assert!(
            bound(&store, "demo-local", local),
            "{case}: the desk's own machine"
        );
    }
}
