//! sqlite: what the assistant's tool socket stores (DESIGN 7.4; PLAN
//! Task 16).

mod common;

use common::{open_with_catalog, t};
use ud_store::{DraftItem, ReleaseNote};

#[test]
fn drafts_round_trip_and_touch_no_plan() {
    let (_d, store) = open_with_catalog();
    let items = vec![
        DraftItem {
            record_id: "demo-node".into(),
            target_version: Some("22.1.0".into()),
        },
        DraftItem {
            record_id: "example-cli".into(),
            target_version: None,
        },
    ];
    let id = store.add_draft(1, &items, Some("why"), t(10)).unwrap();
    let id2 = store.add_draft(1, &items[..1], None, t(20)).unwrap();
    assert!(id2 > id);
    let all = store.drafts().unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].items, items);
    assert_eq!(all[0].source, "assistant");
    assert_eq!(all[0].note.as_deref(), Some("why"));
    assert_eq!(all[1].created_at, t(20));
    assert!(store.batches().unwrap().is_empty());
}

#[test]
fn release_notes_cached_per_version() {
    let (_d, store) = open_with_catalog();
    assert!(store.release_notes("demo-node").unwrap().is_empty());
    let note = |v: &str, body: &str, at| ReleaseNote {
        record_id: "demo-node".into(),
        source: "github:example/node".into(),
        version: v.into(),
        url: format!("https://releases.example/{v}"),
        body: body.into(),
        fetched_at: t(at),
    };
    let fetch = |notes: &[ReleaseNote]| {
        store
            .replace_release_notes("demo-node", "github:example/node", notes)
            .unwrap()
    };
    fetch(&[note("22.0.0", "first", 1), note("22.1.0", "second", 2)]);
    // Fetched again: replaced, and listed oldest fetch first.
    fetch(&[note("22.1.0", "second", 2), note("22.0.0", "again", 3)]);
    let got = store.release_notes("demo-node").unwrap();
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].version, "22.1.0");
    assert_eq!(got[1].body, "again");
    assert!(store.release_notes("example-cli").unwrap().is_empty());
}

/// A successful fetch replaces its source's notes; a source the record
/// no longer uses is removed with its notes (review P61-C2).
#[test]
fn release_notes_kept_per_source() {
    let (_d, store) = open_with_catalog();
    let note = |source: &str, v: &str, body: &str| ReleaseNote {
        record_id: "demo-node".into(),
        source: source.into(),
        version: v.into(),
        url: String::new(),
        body: body.into(),
        fetched_at: t(1),
    };
    let a = "github:example/a";
    let b = "github:example/b";
    store
        .replace_release_notes(
            "demo-node",
            a,
            &[note(a, "1.0.0", "a one"), note(a, "1.1.0", "a two")],
        )
        .unwrap();
    store
        .replace_release_notes("demo-node", b, &[note(b, "1.0.0", "b one")])
        .unwrap();
    assert_eq!(store.release_notes("demo-node").unwrap().len(), 3);
    // A's 1.1.0 lost its text: fetched again, it is gone.
    store
        .replace_release_notes("demo-node", a, &[note(a, "1.0.0", "a one")])
        .unwrap();
    let got = store.release_notes("demo-node").unwrap();
    assert_eq!(got.len(), 2);
    assert!(!got.iter().any(|n| n.body == "a two"));
    // The record now uses only B.
    assert_eq!(
        store
            .retain_release_note_sources("demo-node", &[b.to_owned()])
            .unwrap(),
        1
    );
    let got = store.release_notes("demo-node").unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!((got[0].source.as_str(), got[0].body.as_str()), (b, "b one"));
}

#[test]
fn unknown_batch_has_no_delegation() {
    let (_d, store) = open_with_catalog();
    assert_eq!(
        store
            .delegation("b-1")
            .unwrap()
            .filter(|(_, revoked)| !revoked)
            .map(|(launch, _)| launch),
        None
    );
    assert_eq!(store.delegation("b-1").unwrap(), None);
}

/// Delegations and step requests are history: a delegation is made once
/// and revoked once, and a request's answer is written once (migration
/// 0021).
#[test]
fn delegations_and_step_requests_are_append_only() {
    let (d, store) = open_with_catalog();
    let raw = rusqlite::Connection::open(d.path().join("desk.db")).unwrap();
    let ok = |sql: &str| raw.execute_batch(sql).unwrap();
    let refused = |sql: &str| assert!(raw.execute_batch(sql).is_err(), "{sql}");
    ok("INSERT INTO batch_delegations (batch_id, launch_id, bound_at) VALUES ('b-1', 'l-1', 't')");
    refused(
        "INSERT OR REPLACE INTO batch_delegations (batch_id, launch_id, bound_at) VALUES ('b-1', 'l-2', 't')",
    );
    refused("UPDATE batch_delegations SET launch_id = 'l-2'");
    refused("DELETE FROM batch_delegations");
    ok("UPDATE batch_delegations SET revoked_at = 't2'");
    refused("UPDATE batch_delegations SET revoked_at = NULL");
    assert_eq!(
        store
            .delegation("b-1")
            .unwrap()
            .filter(|(_, revoked)| !revoked)
            .map(|(launch, _)| launch),
        None
    );
    assert_eq!(
        store.delegation("b-1").unwrap(),
        Some(("l-1".to_owned(), true))
    );
    // Remedy obligations (migration 0022): never deleted, cleared once.
    ok("INSERT INTO remedy_obligations (remedy_id, record_id, resource, source_batch, source_item, added_at)
        VALUES ('remedy-1', 'r', 'h/x', 'b-1', 'i1', 't')");
    refused("DELETE FROM remedy_obligations");
    refused("UPDATE remedy_obligations SET resource = 'h/y'");
    refused("UPDATE remedy_obligations SET cleared_by = 'b-2/i1'");
    ok("UPDATE remedy_obligations SET cleared_by = 'b-2/i1', cleared_at = 't2'");
    refused("UPDATE remedy_obligations SET cleared_by = NULL, cleared_at = NULL");
    assert!(store.open_obligations("r").unwrap().is_empty());
}

/// A database at migration 0016 that cached notes before they had a
/// source: 0017 drops them on purpose, since their source cannot be known,
/// and keeps everything else (review P62-C1). The next successful check
/// fetches them again.
#[test]
fn migration_0017_invalidates_unattributed_notes() {
    let dir = common::private_tempdir();
    {
        let raw = rusqlite::Connection::open(dir.path().join("desk.db")).unwrap();
        let migrations = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/migrations");
        let mut files: Vec<_> = std::fs::read_dir(&migrations)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|x| x == "sql"))
            .collect();
        files.sort();
        for f in files.iter().take(16) {
            raw.execute_batch(&std::fs::read_to_string(f).unwrap())
                .unwrap();
        }
        raw.pragma_update(None, "user_version", 16).unwrap();
        raw.execute(
            "INSERT INTO release_notes (record_id, version, url, body, fetched_at) \
             VALUES ('example-cli', '3.5.0', 'u', 'old text', '2026-10-28T00:00:00.000000Z')",
            [],
        )
        .unwrap();
        raw.execute(
            "INSERT INTO drafts (source, catalog_rev, items, note, created_at) \
             VALUES ('assistant', 1, '[]', 'kept', '2026-10-28T00:00:00.000000Z')",
            [],
        )
        .unwrap();
    }
    // As the store creates it: the desk refuses a database more open than
    // 0600 (DESIGN 5.7).
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            dir.path().join("desk.db"),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();
    }
    let store = ud_store::Store::open(dir.path()).unwrap();
    assert!(store.release_notes("example-cli").unwrap().is_empty());
    assert_eq!(store.drafts().unwrap()[0].note.as_deref(), Some("kept"));
    store
        .replace_release_notes(
            "example-cli",
            "github:example/cli",
            &[ReleaseNote {
                record_id: "example-cli".into(),
                source: "github:example/cli".into(),
                version: "3.5.0".into(),
                url: String::new(),
                body: "new text".into(),
                fetched_at: t(1),
            }],
        )
        .unwrap();
    assert_eq!(store.release_notes("example-cli").unwrap().len(), 1);
}
