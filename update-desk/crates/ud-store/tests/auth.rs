//! sqlite: the owner password and sessions across the three sign-in modes
//! (DESIGN 14.13; review P124).

mod common;

use std::sync::{Arc, Barrier};

use common::{private_tempdir, t};
use ud_store::{OpenSession, Store};

const HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$c3ludGhldGlj$c3ludGhldGljLWhhc2g";
const OTHER: &str = "$argon2id$v=19$m=19456,t=2,p=1$b3RoZXI$b3RoZXItaGFzaA";
const CAP: usize = 1000;

/// An installation that set its password before passwords became optional
/// keeps it: the row is read as before, so the desk stays in password mode,
/// and no session is made without signing in.
#[test]
fn existing_password_hash_keeps_password_mode() {
    let d = private_tempdir();
    let state = d.path().join("state");
    {
        let s = Store::open(&state).unwrap();
        assert!(!s.owner_exists().unwrap());
        assert!(!s.bind_session_realm("password").unwrap());
        s.create_session("signed-in", "token", t(0)).unwrap();
    }
    // The row as the first-run setup link wrote it.
    {
        let c = rusqlite::Connection::open(state.join("desk.db")).unwrap();
        c.execute(
            "INSERT INTO owner(id, password_hash, created_at, updated_at)
             VALUES (1, ?1, '2026-10-01T10:00:00Z', '2026-10-01T10:00:00Z')",
            [HASH],
        )
        .unwrap();
    }
    let s = Store::open(&state).unwrap();
    assert!(s.owner_exists().unwrap());
    assert_eq!(s.owner_password_hash().unwrap().as_deref(), Some(HASH));
    // The start binds the password realm: the signed-in session survives.
    assert!(!s.bind_session_realm("password").unwrap());
    assert!(s.session("signed-in").unwrap().is_some());
    // No automatic session, and no second password.
    assert_eq!(
        s.create_open_session("first-visit", "token", t(60), t(0), CAP)
            .unwrap(),
        OpenSession::PasswordSet
    );
    assert!(s.session("first-visit").unwrap().is_none());
    assert!(!s.enable_password(OTHER, "new", "t", t(60)).unwrap());
    assert_eq!(s.owner_password_hash().unwrap().as_deref(), Some(HASH));
    assert!(s.session("signed-in").unwrap().is_some());
    // Signing in with it works as before.
    assert!(
        s.create_password_session("login", "t", t(70), t(0), HASH)
            .unwrap()
    );
}

/// Turning the password on ends every session, the enabler's included,
/// and starts the enabler's new one (review P124-C1).
#[test]
fn enable_replaces_every_session_and_stops_automatic_ones() {
    let d = private_tempdir();
    let s = Store::open(&d.path().join("state")).unwrap();
    assert!(!s.bind_session_realm("open").unwrap());
    let open = |id: &str, at| s.create_open_session(id, "t", at, t(-1), CAP).unwrap();
    assert_eq!(open("a", t(0)), OpenSession::Created);
    assert_eq!(open("b", t(10)), OpenSession::Created);
    assert!(s.enable_password(HASH, "a2", "fresh", t(20)).unwrap());
    assert!(s.session("a").unwrap().is_none(), "the old ID is gone");
    assert!(s.session("b").unwrap().is_none());
    let a2 = s.session("a2").unwrap().unwrap();
    assert_eq!(a2.csrf_token, "fresh");
    assert_eq!((a2.auth_at, a2.last_seen), (t(20), t(20)));
    assert_eq!(open("c", t(30)), OpenSession::PasswordSet);
    assert!(s.session("c").unwrap().is_none());
    // Already the password realm: a restart keeps `a2`.
    assert!(!s.bind_session_realm("password").unwrap());
    // Turned off: sessions are kept and the realm is `open`.
    assert!(s.disable_password().unwrap());
    assert!(!s.disable_password().unwrap());
    assert!(!s.bind_session_realm("open").unwrap());
    assert!(s.session("a2").unwrap().is_some());
    // Reset: no password and no session.
    assert!(s.enable_password(HASH, "a3", "t", t(40)).unwrap());
    s.reset_password().unwrap();
    assert!(!s.owner_exists().unwrap());
    assert!(s.session("a3").unwrap().is_none());
    assert!(!s.bind_session_realm("open").unwrap());
}

#[test]
fn automatic_sessions_sweep_idle_ones_and_stop_at_the_cap() {
    let d = private_tempdir();
    let s = Store::open(&d.path().join("state")).unwrap();
    let open = |id: &str, at, cutoff, cap| s.create_open_session(id, "t", at, cutoff, cap).unwrap();
    assert_eq!(open("old", t(0), t(-1), CAP), OpenSession::Created);
    assert_eq!(open("new", t(100), t(50), CAP), OpenSession::Created);
    assert!(s.session("old").unwrap().is_none());
    assert_eq!(s.session("new").unwrap().unwrap().auth_at, t(100));
    // At the cap nothing is made and nothing evicted; once idle ones are
    // swept there is room again.
    assert_eq!(open("one", t(110), t(50), 2), OpenSession::Created);
    assert_eq!(open("two", t(120), t(50), 2), OpenSession::Full);
    assert!(s.session("two").unwrap().is_none());
    assert!(s.session("new").unwrap().is_some());
    assert!(s.session("one").unwrap().is_some());
    assert_eq!(open("three", t(130), t(105), 2), OpenSession::Created);
    assert!(s.session("new").unwrap().is_none(), "idle, swept");
}

/// Review P124-C3: a password checked against one hash makes a session, or
/// counts as re-entered, only while that hash is still the stored one.
#[test]
fn password_sessions_need_the_hash_that_was_checked() {
    let d = private_tempdir();
    let s = Store::open(&d.path().join("state")).unwrap();
    assert!(
        !s.create_password_session("x", "t", t(0), t(-1), HASH)
            .unwrap()
    );
    assert!(s.enable_password(HASH, "owner", "t", t(0)).unwrap());
    // Checked against HASH; meanwhile it is turned off and OTHER turned on.
    assert!(s.disable_password().unwrap());
    assert!(
        !s.create_password_session("stale", "t", t(10), t(-1), HASH)
            .unwrap()
    );
    assert!(!s.mark_session_auth_verified("owner", t(10), HASH).unwrap());
    assert!(s.enable_password(OTHER, "owner2", "t", t(20)).unwrap());
    assert!(
        !s.create_password_session("stale", "t", t(30), t(-1), HASH)
            .unwrap()
    );
    assert!(s.session("stale").unwrap().is_none());
    assert!(!s.mark_session_auth_verified("owner2", t(30), HASH).unwrap());
    assert_eq!(s.session("owner2").unwrap().unwrap().auth_at, t(20));
    // Against the current one, both work; a missing session is refused.
    assert!(
        s.create_password_session("fresh", "t", t(40), t(-1), OTHER)
            .unwrap()
    );
    assert!(
        s.mark_session_auth_verified("owner2", t(50), OTHER)
            .unwrap()
    );
    assert_eq!(s.session("owner2").unwrap().unwrap().auth_at, t(50));
    assert!(!s.mark_session_auth_verified("gone", t(50), OTHER).unwrap());
}

/// Review P124-C5: both orders of a first visit (which found no password)
/// and the password being turned on, on two threads held at a barrier.
#[test]
fn open_session_and_enable_in_both_orders_on_threads() {
    // The visit's session first: turning the password on ends it.
    let d = private_tempdir();
    let s = Arc::new(Store::open(&d.path().join("state")).unwrap());
    let b = Arc::new(Barrier::new(2));
    let visit = {
        let (s, b) = (s.clone(), b.clone());
        std::thread::spawn(move || {
            let made = s.create_open_session("early", "t", t(0), t(-1), CAP);
            b.wait();
            made.unwrap()
        })
    };
    let enable = {
        let (s, b) = (s.clone(), b.clone());
        std::thread::spawn(move || {
            b.wait();
            s.enable_password(HASH, "enabler", "t", t(1)).unwrap()
        })
    };
    assert_eq!(visit.join().unwrap(), OpenSession::Created);
    assert!(enable.join().unwrap());
    assert!(s.session("early").unwrap().is_none());
    assert!(s.session("enabler").unwrap().is_some());

    // The visit found no password, then the password is stored before the
    // visit's session is made: none is made.
    let d = private_tempdir();
    let s = Arc::new(Store::open(&d.path().join("state")).unwrap());
    let b = Arc::new(Barrier::new(2));
    let visit = {
        let (s, b) = (s.clone(), b.clone());
        std::thread::spawn(move || {
            assert!(!s.owner_exists().unwrap());
            b.wait();
            b.wait();
            s.create_open_session("late", "t", t(2), t(-1), CAP)
                .unwrap()
        })
    };
    let enable = {
        let (s, b) = (s.clone(), b.clone());
        std::thread::spawn(move || {
            b.wait();
            let done = s.enable_password(HASH, "enabler", "t", t(1)).unwrap();
            b.wait();
            done
        })
    };
    assert!(enable.join().unwrap());
    assert_eq!(visit.join().unwrap(), OpenSession::PasswordSet);
    assert!(s.session("late").unwrap().is_none());

    // Unordered, many times: every visit's session is either refused or
    // ended, never kept.
    for round in 0..20 {
        let d = private_tempdir();
        let s = Arc::new(Store::open(&d.path().join("state")).unwrap());
        let b = Arc::new(Barrier::new(5));
        let visits: Vec<_> = (0..4)
            .map(|i| {
                let (s, b) = (s.clone(), b.clone());
                std::thread::spawn(move || {
                    b.wait();
                    let id = format!("v{round}-{i}");
                    let made = s.create_open_session(&id, "t", t(0), t(-1), CAP).unwrap();
                    (id, made)
                })
            })
            .collect();
        b.wait();
        assert!(s.enable_password(HASH, "enabler", "t", t(1)).unwrap());
        for v in visits {
            let (id, _) = v.join().unwrap();
            assert!(s.session(&id).unwrap().is_none(), "{id} survived");
        }
    }
}

/// Migration 0027 on a database at schema 26 (before the index): the index
/// on `sessions(last_seen)` exists afterwards and sessions are kept.
#[test]
fn migration_0027_indexes_session_last_seen() {
    let d = private_tempdir();
    let state = d.path().join("state");
    {
        let s = Store::open(&state).unwrap();
        s.create_session("kept", "t", t(0)).unwrap();
    }
    // Back to schema 26: without the index, and with 0026's tables as 0028
    // found them (as the 0028 upgrade test rewinds them).
    {
        let c = rusqlite::Connection::open(state.join("desk.db")).unwrap();
        let v26 = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("src/migrations/0026_enrolments_and_clicks.sql"),
        )
        .unwrap();
        c.execute_batch(
            "DROP TABLE click_item_system; DROP TABLE system_vectors; DROP TABLE single_phase_acts; DROP TABLE signed_gos; DROP TABLE request_closures; DROP TABLE signed_acts; DROP TABLE trusted_xfer; DROP TABLE run_steps; DROP TABLE run_commands; DROP TABLE item_runs; DROP TRIGGER resource_holds_batch_exists; DROP TABLE trusted_wrapper; DROP TABLE host_request_keys; DROP TABLE card_not_tracked; DROP TABLE card_checks; \
             DROP TABLE click_items; DROP TABLE click_batches; DROP TABLE host_enrolments; \
             DROP TRIGGER catalog_revs_no_replace; DROP TRIGGER observations_no_replace; \
             DROP INDEX sessions_last_seen;",
        )
        .unwrap();
        c.execute_batch(&v26).unwrap();
        c.execute_batch("PRAGMA user_version = 26;").unwrap();
        assert_eq!(index_columns(&c), Vec::<String>::new());
    }
    let s = Store::open(&state).unwrap();
    assert!(s.session("kept").unwrap().is_some());
    drop(s);
    let c = rusqlite::Connection::open(state.join("desk.db")).unwrap();
    let v: i64 = c
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert!(v >= 27, "{v}");
    let table: String = c
        .query_row(
            "SELECT tbl_name FROM sqlite_schema WHERE type = 'index' AND name = 'sessions_last_seen'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(table, "sessions");
    assert_eq!(index_columns(&c), vec!["last_seen".to_owned()]);
}

/// The columns of the `sessions_last_seen` index; empty when there is none.
fn index_columns(c: &rusqlite::Connection) -> Vec<String> {
    let mut q = c.prepare("PRAGMA index_info(sessions_last_seen)").unwrap();
    q.query_map([], |r| r.get::<_, String>(2))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// Owner decision 62: the one-time setup code. One at a time, current for
/// its 30 minutes, used up by setting the first password in the same
/// transaction; none once a password exists, and none after it is turned
/// off until the next is issued.
#[test]
fn setup_code_is_single_current_and_used_once() {
    use ud_store::FirstPassword;
    let d = private_tempdir();
    let s = Store::open(&d.path().join("state")).unwrap();
    assert!(s.issue_setup_code("code-a", t(1800)).unwrap());
    assert!(s.setup_code_current("code-a", t(0)).unwrap());
    assert!(!s.setup_code_current("code-a", t(1800)).unwrap(), "expired");
    // A new code replaces the last.
    assert!(s.issue_setup_code("code-b", t(1800)).unwrap());
    assert!(!s.setup_code_current("code-a", t(0)).unwrap());
    assert_eq!(
        s.enable_password_with_setup_code("code-a", HASH, "s1", "t", t(10))
            .unwrap(),
        FirstPassword::CodeRefused
    );
    assert_eq!(
        s.enable_password_with_setup_code("code-b", HASH, "s1", "t", t(1800))
            .unwrap(),
        FirstPassword::CodeRefused,
        "expired"
    );
    assert!(!s.owner_exists().unwrap());
    assert_eq!(
        s.enable_password_with_setup_code("code-b", HASH, "s1", "t", t(10))
            .unwrap(),
        FirstPassword::Enabled
    );
    assert!(s.owner_exists().unwrap());
    assert!(!s.setup_code_current("code-b", t(10)).unwrap(), "used up");
    assert_eq!(
        s.enable_password_with_setup_code("code-b", OTHER, "s2", "t", t(20))
            .unwrap(),
        FirstPassword::PasswordSet
    );
    // No code while a password exists.
    assert!(!s.issue_setup_code("code-c", t(1800)).unwrap());
    assert!(!s.setup_code_current("code-c", t(0)).unwrap());
    // Turned off: still no code until one is issued.
    assert!(s.disable_password().unwrap());
    assert!(!s.setup_code_current("code-b", t(30)).unwrap());
    assert!(s.issue_setup_code("code-d", t(1800)).unwrap());
    s.reset_password().unwrap();
    assert!(
        !s.setup_code_current("code-d", t(30)).unwrap(),
        "reset clears it"
    );
}

/// Review P257-C1: the setup code's digest is compared whole, by the
/// store's own constant-time comparison rather than SQLite's: a digest
/// that differs in its last character, or is a prefix, an extension or of
/// another case of the stored one, is not current, and does not use the
/// code up; the stored digest itself still is.
#[test]
fn p257_c1_the_setup_codes_digest_is_compared_whole() {
    use ud_store::FirstPassword;
    let d = private_tempdir();
    let s = Store::open(&d.path().join("state")).unwrap();
    let digest = "0123456789abcdef".repeat(4);
    assert!(s.issue_setup_code(&digest, t(1800)).unwrap());
    let last = format!("{}0", &digest[..63]);
    let longer = format!("{digest}0");
    let upper = digest.to_uppercase();
    for wrong in [last.as_str(), &digest[..63], &longer, &upper, ""] {
        assert!(!s.setup_code_current(wrong, t(0)).unwrap(), "{wrong:?}");
        assert_eq!(
            s.enable_password_with_setup_code(wrong, HASH, "s1", "t", t(0))
                .unwrap(),
            FirstPassword::CodeRefused,
            "{wrong:?}"
        );
    }
    assert!(s.setup_code_current(&digest, t(0)).unwrap());
    assert_eq!(
        s.enable_password_with_setup_code(&digest, HASH, "s1", "t", t(0))
            .unwrap(),
        FirstPassword::Enabled
    );
}
