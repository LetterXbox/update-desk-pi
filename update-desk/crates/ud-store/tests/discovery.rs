//! sqlite: assistant-led discovery's sessions, budgets, log and consents
//! (DESIGN 7.8; PLAN Task 20b Part 1).

mod common;

use std::sync::Arc;

use common::{private_tempdir, t};
use ud_store::{
    Budget, DiscoveryHost, REFUSALS_LOGGED_MAX, REFUSED_BEFORE_CHECKER, RESOURCES_MAX, Reservation,
    Store,
};

fn budget(ops: i64, bytes: i64) -> Budget {
    Budget {
        ops,
        bytes,
        minutes: 15,
    }
}

#[test]
fn host_settings_round_trip() {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    assert_eq!(store.discovery_host("demo-local").unwrap(), None);
    let h = DiscoveryHost {
        host_id: "demo-local".into(),
        enabled: true,
        roots: vec!["/usr/local".into(), "/opt".into()],
        denylist: vec!["vault".into()],
    };
    store.set_discovery_host(&h).unwrap();
    assert_eq!(store.discovery_host("demo-local").unwrap(), Some(h.clone()));
    let off = DiscoveryHost {
        enabled: false,
        ..h
    };
    store.set_discovery_host(&off).unwrap();
    assert!(!store.discovery_host("demo-local").unwrap().unwrap().enabled);
}

/// Each reservation takes one operation and its bytes in one statement:
/// many threads at once take exactly what the budget holds.
#[test]
fn parallel_calls_cannot_overspend_budget() {
    let dir = private_tempdir();
    let store = Arc::new(Store::open(dir.path()).unwrap());
    let id = store
        .start_discovery("demo-local", None, "launch-a", budget(5, 1_000_000), t(0))
        .unwrap();
    let outcomes = std::thread::scope(|s| {
        let handles: Vec<_> = (0..40)
            .map(|_| {
                let store = store.clone();
                s.spawn(move || store.reserve_discovery(id, 10, "run", "x", t(1)).unwrap())
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .collect::<Vec<_>>()
    });
    let count = |r| outcomes.iter().filter(|o| **o == r).count();
    assert_eq!(
        (
            count(Reservation::Granted),
            count(Reservation::Ended),
            count(Reservation::Inactive)
        ),
        (5, 1, 34)
    );
    let s = store.discovery_session(id).unwrap().unwrap();
    assert_eq!((s.ops_left, s.bytes_left), (0, 1_000_000 - 50));
    // One entry records the exhaustion, however many calls raced it
    // (review P64-C4).
    let log = store.discovery_log(id).unwrap();
    assert_eq!(log.len(), 1);
    assert_eq!(
        (log[0].op.as_str(), log[0].outcome.as_str()),
        ("run", "budget_exhausted")
    );
    // The bytes bound too.
    let id = store
        .start_discovery("demo-local", None, "launch-a", budget(100, 25), t(0))
        .unwrap();
    let reserve = |n, at| store.reserve_discovery(id, n, "run", "x", at).unwrap();
    assert_eq!(reserve(10, t(1)), Reservation::Granted);
    assert_eq!(reserve(10, t(1)), Reservation::Granted);
    assert_eq!(reserve(10, t(1)), Reservation::Ended);
}

/// The same across connections to one database (review P66-C2).
#[test]
fn reservations_on_separate_connections_cannot_overspend() {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    let id = store
        .start_discovery("demo-local", None, "launch-a", budget(5, 1_000_000), t(0))
        .unwrap();
    let conns: Vec<Store> = (0..8).map(|_| store.connection().unwrap()).collect();
    let outcomes: Vec<Reservation> = std::thread::scope(|s| {
        let handles: Vec<_> = conns
            .iter()
            .flat_map(|c| {
                (0..4).map(move |_| {
                    s.spawn(move || c.reserve_discovery(id, 10, "run", "x", t(1)).unwrap())
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let count = |r| outcomes.iter().filter(|o| **o == r).count();
    assert_eq!(
        (
            count(Reservation::Granted),
            count(Reservation::Ended),
            count(Reservation::Inactive)
        ),
        (5, 1, 26)
    );
    let s = store.discovery_session(id).unwrap().unwrap();
    assert_eq!((s.ops_left, s.bytes_left), (0, 1_000_000 - 50));
    assert_eq!(store.discovery_log(id).unwrap().len(), 1);
}

/// A refused reservation ends the session: nothing runs on it afterwards,
/// whatever is given back.
#[test]
fn budget_exhausted_stops_session() {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    let id = store
        .start_discovery("demo-local", None, "launch-a", budget(2, 1000), t(0))
        .unwrap();
    let reserve = |id, n, at| store.reserve_discovery(id, n, "run", "x", at).unwrap();
    assert_eq!(reserve(id, 100, t(1)), Reservation::Granted);
    store.refund_discovery(id, 60).unwrap();
    assert_eq!(
        store.discovery_session(id).unwrap().unwrap().bytes_left,
        960
    );
    assert_eq!(reserve(id, 100, t(2)), Reservation::Granted);
    assert_eq!(reserve(id, 100, t(3)), Reservation::Ended);
    let s = store.discovery_session(id).unwrap().unwrap();
    assert_eq!(s.ended_at, Some(t(3)));
    store.refund_discovery(id, 1000).unwrap();
    assert_eq!(reserve(id, 1, t(4)), Reservation::Inactive, "ended");
    // Only the refusal that ended it is logged.
    assert_eq!(store.discovery_log(id).unwrap().len(), 1);
    // Expiry ends it too: 15 minutes.
    let id = store
        .start_discovery("demo-local", None, "launch-a", budget(10, 1000), t(0))
        .unwrap();
    assert_eq!(reserve(id, 1, t(14 * 60)), Reservation::Granted);
    assert_eq!(reserve(id, 1, t(15 * 60)), Reservation::Ended);
    // Ended by the owner: refused, nothing logged.
    let id = store
        .start_discovery("demo-local", None, "launch-a", budget(10, 1000), t(0))
        .unwrap();
    assert!(store.end_discovery(id, t(1)).unwrap());
    assert_eq!(reserve(id, 1, t(2)), Reservation::Inactive);
    assert!(store.discovery_log(id).unwrap().is_empty());
}

/// A reserved operation is given back and logged together.
#[test]
fn settling_refunds_and_logs() {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    let id = store
        .start_discovery("demo-local", None, "launch-a", budget(10, 1000), t(0))
        .unwrap();
    assert_eq!(
        store
            .reserve_discovery(id, 100, "list_dir", "/opt", t(1))
            .unwrap(),
        Reservation::Granted
    );
    store
        .settle_discovery(id, 70, "list_dir", "/opt", 30, "ok", t(1))
        .unwrap();
    let s = store.discovery_session(id).unwrap().unwrap();
    assert_eq!((s.ops_left, s.bytes_left), (9, 970));
    let log = store.discovery_log(id).unwrap();
    assert_eq!(
        (log.len(), log[0].bytes, log[0].outcome.as_str()),
        (1, 30, "ok")
    );
}

/// A refusal before a reservation is logged with no bytes and no
/// operation spent, only in an open session of its launch, and at most
/// `REFUSALS_LOGGED_MAX` times a session, as many as a default budget's
/// operations.
#[test]
fn refusals_before_a_reservation_are_logged_within_bounds() {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    assert_eq!(REFUSALS_LOGGED_MAX, Budget::default().ops);
    let id = store
        .start_discovery("demo-local", None, "launch-a", budget(10, 1000), t(0))
        .unwrap();
    let refuse = |id, launch, at| {
        store
            .log_discovery_refusal(id, launch, "record_suggest", "name", at)
            .unwrap()
    };
    assert!(!refuse(id, "launch-b", t(1)));
    for _ in 0..REFUSALS_LOGGED_MAX {
        assert!(refuse(id, "launch-a", t(1)));
    }
    assert!(!refuse(id, "launch-a", t(1)));
    let log = store.discovery_log(id).unwrap();
    assert_eq!(log.len(), usize::try_from(REFUSALS_LOGGED_MAX).unwrap());
    assert!(log.iter().all(|e| (
        e.op.as_str(),
        e.target.as_str(),
        e.bytes,
        e.outcome.as_str()
    ) == ("record_suggest", "name", 0, REFUSED_BEFORE_CHECKER)));
    let s = store.discovery_session(id).unwrap().unwrap();
    assert_eq!((s.ops_left, s.bytes_left), (10, 1000));

    let expiring = store
        .start_discovery("demo-local", None, "launch-a", budget(10, 1000), t(0))
        .unwrap();
    assert!(!refuse(expiring, "launch-a", t(15 * 60)));
    let ended = store
        .start_discovery("demo-local", None, "launch-a", budget(10, 1000), t(0))
        .unwrap();
    assert!(store.end_discovery(ended, t(1)).unwrap());
    assert!(!refuse(ended, "launch-a", t(2)));
    assert!(!refuse(i64::MAX, "launch-a", t(1)));
    assert!(store.discovery_log(expiring).unwrap().is_empty());
    assert!(store.discovery_log(ended).unwrap().is_empty());
}

#[test]
fn session_belongs_to_the_launch_it_was_started_for() {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    let id = store
        .start_discovery(
            "demo-local",
            Some("find the plugins"),
            "launch-a",
            Budget::default(),
            t(0),
        )
        .unwrap();
    let s = store.discovery_session(id).unwrap().unwrap();
    assert_eq!(s.request.as_deref(), Some("find the plugins"));
    assert_eq!(s.launch_id.as_deref(), Some("launch-a"));
    assert_eq!((s.ops_left, s.bytes_left), (200, 8 * 1024 * 1024));
}

/// One allowed read, taken once, however many reads race for it (review
/// P63-C6).
#[test]
fn consent_allows_one_read() {
    let dir = private_tempdir();
    let store = Arc::new(Store::open(dir.path()).unwrap());
    let id = store
        .start_discovery("demo-local", None, "launch-a", Budget::default(), t(0))
        .unwrap();
    let p = "/opt/app/settings.yml";
    assert!(!store.take_consent(id, p, t(1)).unwrap(), "nothing to take");
    store.request_consent(id, p, t(1)).unwrap();
    assert!(
        store
            .answer_consent(
                id,
                p,
                store.pending_consent(id, p).unwrap().unwrap_or(0),
                true,
                t(2)
            )
            .unwrap()
    );
    let taken: usize = std::thread::scope(|s| {
        let hs: Vec<_> = (0..20)
            .map(|_| {
                let store = store.clone();
                s.spawn(move || store.take_consent(id, p, t(3)).unwrap())
            })
            .collect();
        hs.into_iter().map(|h| usize::from(h.join().unwrap())).sum()
    });
    assert_eq!(taken, 1);
    assert_eq!(store.consent(id, p).unwrap().as_deref(), Some("used"));
    // Asked again: a new request for the owner.
    store.request_consent(id, p, t(4)).unwrap();
    assert_eq!(store.consent(id, p).unwrap().as_deref(), Some("requested"));
    // An answer for a path never asked for is not recorded.
    assert!(
        !store
            .answer_consent(
                id,
                "/etc/hosts",
                store
                    .pending_consent(id, "/etc/hosts")
                    .unwrap()
                    .unwrap_or(0),
                true,
                t(5)
            )
            .unwrap()
    );
}

/// No answer once the session has ended or expired, and no read taken
/// (review P63-C7).
#[test]
fn consent_closed_with_the_session() {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    let p = "/opt/app/settings.yml";
    let id = store
        .start_discovery("demo-local", None, "launch-a", Budget::default(), t(0))
        .unwrap();
    store.request_consent(id, p, t(1)).unwrap();
    assert!(
        store
            .answer_consent(
                id,
                p,
                store.pending_consent(id, p).unwrap().unwrap_or(0),
                true,
                t(2)
            )
            .unwrap()
    );
    // Expired (15 minutes): neither taken nor answered.
    assert!(!store.take_consent(id, p, t(15 * 60)).unwrap());
    assert!(
        !store
            .answer_consent(
                id,
                p,
                store.pending_consent(id, p).unwrap().unwrap_or(0),
                false,
                t(15 * 60)
            )
            .unwrap()
    );
    let id = store
        .start_discovery("demo-local", None, "launch-a", Budget::default(), t(0))
        .unwrap();
    store.request_consent(id, p, t(1)).unwrap();
    store.end_discovery(id, t(2)).unwrap();
    assert!(
        !store
            .answer_consent(
                id,
                p,
                store.pending_consent(id, p).unwrap().unwrap_or(0),
                true,
                t(3)
            )
            .unwrap()
    );
}

#[test]
fn consents_and_log() {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    let id = store
        .start_discovery("demo-local", None, "launch-a", Budget::default(), t(0))
        .unwrap();
    assert_eq!(store.consent(id, "/opt/app/settings.yml").unwrap(), None);
    store
        .request_consent(id, "/opt/app/settings.yml", t(1))
        .unwrap();
    assert_eq!(
        store
            .consent(id, "/opt/app/settings.yml")
            .unwrap()
            .as_deref(),
        Some("requested")
    );
    assert!(
        store
            .answer_consent(
                id,
                "/opt/app/settings.yml",
                store
                    .pending_consent(id, "/opt/app/settings.yml")
                    .unwrap()
                    .unwrap_or(0),
                true,
                t(2)
            )
            .unwrap()
    );
    // Asking again does not undo the owner's answer.
    store
        .request_consent(id, "/opt/app/settings.yml", t(3))
        .unwrap();
    assert_eq!(
        store
            .consent(id, "/opt/app/settings.yml")
            .unwrap()
            .as_deref(),
        Some("allowed")
    );
    store
        .settle_discovery(id, 0, "read_file", "/opt/app/settings.yml", 42, "ok", t(4))
        .unwrap();
    let log = store.discovery_log(id).unwrap();
    assert_eq!(log.len(), 1);
    assert_eq!((log[0].op.as_str(), log[0].bytes), ("read_file", 42));
    assert!(store.end_discovery(id, t(5)).unwrap());
    assert!(!store.end_discovery(id, t(6)).unwrap());
}

/// Documentation resources belong to one session, are listed once, only
/// while the session is active, and at most `RESOURCES_MAX` of them (PLAN
/// Task 20b Part 2).
#[test]
fn resources_listed_per_active_session() {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    let a = store
        .start_discovery("demo-local", None, "launch-a", Budget::default(), t(0))
        .unwrap();
    let b = store
        .start_discovery("demo-local", None, "launch-a", Budget::default(), t(0))
        .unwrap();
    let url = "https://docs.example.org/guide";
    let ra = store
        .add_discovery_resource(a, url, "extracted", t(1))
        .unwrap()
        .unwrap();
    assert_eq!(
        store.add_discovery_resource(a, url, "owner", t(2)).unwrap(),
        Some(ra),
        "listed once"
    );
    let rb = store
        .add_discovery_resource(b, url, "owner", t(2))
        .unwrap()
        .unwrap();
    assert_ne!(ra, rb);
    let r = store.discovery_resource(ra).unwrap().unwrap();
    assert_eq!(
        (r.session, r.url.as_str(), r.source.as_str()),
        (a, url, "extracted")
    );
    assert_eq!(store.discovery_resource(rb + 1000).unwrap(), None);
    for i in 1..RESOURCES_MAX {
        let u = format!("https://docs.example.org/p{i}");
        assert!(
            store
                .add_discovery_resource(a, &u, "upstream", t(3))
                .unwrap()
                .is_some()
        );
    }
    assert_eq!(
        store
            .add_discovery_resource(a, "https://docs.example.org/over", "owner", t(3))
            .unwrap(),
        None,
        "capped"
    );
    assert_eq!(
        store.discovery_resources(a).unwrap().len(),
        RESOURCES_MAX as usize
    );
    // Not for an ended or expired session.
    store.end_discovery(b, t(4)).unwrap();
    assert_eq!(
        store
            .add_discovery_resource(b, "https://docs.example.org/new", "owner", t(5))
            .unwrap(),
        None
    );
    let c = store
        .start_discovery("demo-local", None, "launch-a", Budget::default(), t(0))
        .unwrap();
    assert_eq!(
        store
            .add_discovery_resource(c, url, "owner", t(15 * 60))
            .unwrap(),
        None
    );
}

/// Eval 7 (2026-12-03): a resource listed again from a source that links
/// an upstream (the host's metadata, or the owner) takes that source,
/// even in a full session; nothing moves it back to one that does not.
#[test]
fn a_listed_resource_rises_to_a_linking_source_and_never_falls() {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    let a = store
        .start_discovery("demo-local", None, "launch-a", Budget::default(), t(0))
        .unwrap();
    let source = |url: &str| {
        store
            .discovery_resources(a)
            .unwrap()
            .into_iter()
            .find(|r| r.url == url)
            .map(|r| r.source)
    };
    for (first, then, want) in [
        ("record", "extracted", "extracted"),
        ("upstream", "owner", "owner"),
        ("extracted", "record", "extracted"),
        ("owner", "upstream", "owner"),
        ("record", "upstream", "record"),
    ] {
        let url = format!("https://docs.example.org/{first}-{then}");
        let id = store.add_discovery_resource(a, &url, first, t(1)).unwrap();
        assert_eq!(
            store.add_discovery_resource(a, &url, then, t(2)).unwrap(),
            id,
            "listed once"
        );
        assert_eq!(source(&url).as_deref(), Some(want), "{first} then {then}");
    }
    let full = "https://docs.example.org/full";
    store
        .add_discovery_resource(a, full, "record", t(3))
        .unwrap();
    let mut i = 0;
    while store
        .add_discovery_resource(a, &format!("https://docs.example.org/f{i}"), "record", t(3))
        .unwrap()
        .is_some()
    {
        i += 1;
    }
    assert!(
        store
            .add_discovery_resource(a, full, "extracted", t(4))
            .unwrap()
            .is_some()
    );
    assert_eq!(source(full).as_deref(), Some("extracted"));
}

/// Eval 7 (2026-12-03): an `owner` resource listed before record URLs had
/// their own source cannot show whether the owner added it or a record
/// named it. The upgrade makes one whose URL a record's `about` names, in
/// any catalog revision, a record's, which links nothing (the owner adds
/// it again in a later session if it is theirs); any other stays the
/// owner's.
/// A version-60 desk whose catalog holds the examples, plus `old` as an
/// older revision's sources when given, and a session listing an
/// extracted, an upstream and three owner resources, two of which the
/// example records' `about` names; then upgraded. Each resource's URL and
/// source after the upgrade.
fn upgraded_resources(old: Option<&str>) -> Vec<(String, String)> {
    let (dir, store) = common::open_with_catalog();
    let a = store
        .start_discovery("demo-local", None, "launch-a", Budget::default(), t(0))
        .unwrap();
    drop(store);
    let raw = rusqlite::Connection::open(dir.path().join("desk.db")).unwrap();
    raw.execute_batch("DROP TABLE discovery_resources;")
        .unwrap();
    raw.execute_batch(include_str!(
        "../src/migrations/0020_discovery_resources.sql"
    ))
    .unwrap();
    raw.execute_batch(&format!(
        "INSERT INTO discovery_resources (session, url, source, added_at) VALUES
             ({a}, 'https://github.com/example/cli', 'owner', '2026-01-01T00:00:00Z'),
             ({a}, 'https://example.invalid/cli/docs/upgrade', 'owner', '2026-01-01T00:00:00Z'),
             ({a}, 'https://docs.example.org/added-by-the-owner', 'owner', '2026-01-01T00:00:00Z'),
             ({a}, 'https://github.com/example/tool', 'extracted', '2026-01-01T00:00:00Z'),
             ({a}, 'https://github.com/example/cli/releases/tag/v1', 'upstream', '2026-01-01T00:00:00Z');
         PRAGMA user_version = 60;"
    ))
    .unwrap();
    if let Some(old) = old {
        raw.execute(
            "INSERT INTO catalog_revs (rev, created_at, actor, sources) VALUES (0, '2026-01-01T00:00:00Z', 'owner', ?1)",
            [old],
        )
        .unwrap();
    }
    drop(raw);
    let store = Store::open(dir.path()).unwrap();
    store
        .discovery_resources(a)
        .unwrap()
        .into_iter()
        .map(|r| (r.url, r.source))
        .collect()
}

fn pairs(want: &[(&str, &str)]) -> Vec<(String, String)> {
    want.iter()
        .map(|(u, s)| ((*u).to_owned(), (*s).to_owned()))
        .collect()
}

#[test]
fn owner_resources_a_record_names_become_records_on_upgrade() {
    assert_eq!(
        upgraded_resources(None),
        pairs(&[
            ("https://github.com/example/cli", "record"),
            ("https://example.invalid/cli/docs/upgrade", "record"),
            ("https://docs.example.org/added-by-the-owner", "owner"),
            ("https://github.com/example/tool", "extracted"),
            ("https://github.com/example/cli/releases/tag/v1", "upstream"),
        ])
    );
}

/// Review P387 M3: an older revision's record whose `about` gives a URL
/// field with the wrong type could name any URL, so it is unreadable and
/// every `owner` resource becomes a `record` one.
#[test]
fn a_mistyped_about_field_makes_every_owner_resource_a_record_on_upgrade() {
    let all = pairs(&[
        ("https://github.com/example/cli", "record"),
        ("https://example.invalid/cli/docs/upgrade", "record"),
        ("https://docs.example.org/added-by-the-owner", "record"),
        ("https://github.com/example/tool", "extracted"),
        ("https://github.com/example/cli/releases/tag/v1", "upstream"),
    ]);
    for about in [
        "docs = \"https://docs.example.org/added-by-the-owner\"",
        "docs = [\"https://docs.example.org/added-by-the-owner\", 1]",
        "homepage = [\"https://docs.example.org/added-by-the-owner\"]",
        "source_repo = 7",
    ] {
        let record = format!("id = \"demo-local-old\"\nhost = \"demo-local\"\n[about]\n{about}\n");
        let sources = serde_json::json!({ "hosts": "", "records": [record] }).to_string();
        assert_eq!(upgraded_resources(Some(&sources)), all, "{about}");
    }
    let sources = serde_json::json!({ "hosts": "", "records": ["id = \"demo-local-old\"\nabout = \"https://docs.example.org/added-by-the-owner\"\n"] }).to_string();
    assert_eq!(upgraded_resources(Some(&sources)), all, "about not a table");
}

/// Discover's session: opened only while the host's discovery is on, with
/// nothing left when the check of its message fails, and usable by no
/// launch until it is bound, once (review P369).
#[test]
fn opened_session_needs_enablement_a_passing_check_and_a_binding() {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    let open = |s: &Store| {
        s.open_discovery("demo-local", None, Budget::default(), t(0), |id| {
            Ok::<_, ud_store::StoreError>(id)
        })
        .unwrap()
    };
    assert_eq!(open(&store), None, "never enabled");
    let mut h = DiscoveryHost {
        host_id: "demo-local".into(),
        enabled: false,
        roots: vec!["/opt".into()],
        denylist: vec![],
    };
    store.set_discovery_host(&h).unwrap();
    assert_eq!(open(&store), None, "switched off");
    h.enabled = true;
    store.set_discovery_host(&h).unwrap();
    let refused = store.open_discovery("demo-local", Some("r"), Budget::default(), t(0), |_| {
        Err::<(), _>(ud_store::StoreError::Invalid("refused".into()))
    });
    assert!(refused.is_err());
    assert!(
        store
            .discovery_sessions("demo-local", 20)
            .unwrap()
            .is_empty()
    );
    let (id, seen) = open(&store).unwrap();
    assert_eq!(id, seen);
    assert_eq!(
        store.discovery_session(id).unwrap().unwrap().launch_id,
        None
    );
    assert!(store.bind_discovery(id, "launch-a").unwrap());
    assert!(!store.bind_discovery(id, "launch-b").unwrap(), "bound once");
    let id2 = open(&store).unwrap().0;
    store.end_discovery(id2, t(1)).unwrap();
    assert!(
        !store.bind_discovery(id2, "launch-a").unwrap(),
        "not once ended"
    );
    assert_eq!(
        store
            .discovery_session(id)
            .unwrap()
            .unwrap()
            .launch_id
            .as_deref(),
        Some("launch-a")
    );
}
