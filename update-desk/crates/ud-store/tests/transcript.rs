//! sqlite: the assistant panel's conversations and transcript (DESIGN
//! 5.3, 7.6; PLAN Task 19).

mod common;

use common::{private_tempdir, t};
use ud_store::{Role, Store};

fn delegate(dir: &std::path::Path, batch: &str, launch: &str) {
    let raw = rusqlite::Connection::open(dir.join("desk.db")).unwrap();
    raw.execute(
        "INSERT INTO batch_delegations (batch_id, launch_id, bound_at) VALUES (?1, ?2, ?3)",
        [batch, launch, "2026-10-28T00:00:00.000000Z"],
    )
    .unwrap();
}

#[test]
fn rows_kept_in_order_per_conversation() {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    assert_eq!(store.latest_conversation().unwrap(), None);
    let a = store.start_conversation("launch-a", 3, t(1)).unwrap();
    store
        .append_transcript(a, Role::Notice, "disclosed", t(1))
        .unwrap();
    store
        .append_transcript(a, Role::User, "hello", t(2))
        .unwrap();
    store
        .append_transcript(a, Role::Assistant, "hi", t(3))
        .unwrap();
    let b = store.start_conversation("launch-b", 3, t(4)).unwrap();
    store
        .append_transcript(b, Role::Tool, "ud_x()", t(5))
        .unwrap();
    let rows = store.transcript(a).unwrap();
    assert_eq!(
        rows.iter()
            .map(|r| (r.role, r.text.as_str()))
            .collect::<Vec<_>>(),
        [
            (Role::Notice, "disclosed"),
            (Role::User, "hello"),
            (Role::Assistant, "hi")
        ]
    );
    assert_eq!(rows[1].created_at, t(2));
    let latest = store.latest_conversation().unwrap().unwrap();
    assert_eq!((latest.id, latest.launch_id.as_str()), (b, "launch-b"));
    assert_eq!(latest.config_rev, 3);
    assert_eq!(latest.ended_at, None);
}

/// Stop and End revoke the delegations of their own launch only, in the
/// transaction that records them (DESIGN 5.3, 7.6).
#[test]
fn stop_and_end_revoke_their_launchs_delegations() {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    let a = store.start_conversation("launch-a", 1, t(1)).unwrap();
    // Nothing bound: nothing revoked.
    assert_eq!(store.record_run_stop(a, "stopped", t(2)).unwrap().1, 0);
    delegate(dir.path(), "batch-1", "launch-a");
    delegate(dir.path(), "batch-2", "launch-other");
    let (_, revoked) = store.record_run_stop(a, "stopped", t(3)).unwrap();
    assert_eq!(revoked, 1);
    assert_eq!(
        store
            .delegation("batch-1")
            .unwrap()
            .filter(|(_, revoked)| !revoked)
            .map(|(launch, _)| launch),
        None
    );
    assert_eq!(
        store
            .delegation("batch-2")
            .unwrap()
            .filter(|(_, revoked)| !revoked)
            .map(|(launch, _)| launch)
            .as_deref(),
        Some("launch-other")
    );

    let b = store.start_conversation("launch-b", 1, t(4)).unwrap();
    delegate(dir.path(), "batch-3", "launch-b");
    let (id, revoked) = store
        .end_conversation(b, "owner_ended", "Session ended", t(5))
        .unwrap()
        .unwrap();
    assert_eq!(revoked, 1);
    assert_eq!(
        store
            .delegation("batch-3")
            .unwrap()
            .filter(|(_, revoked)| !revoked)
            .map(|(launch, _)| launch),
        None
    );
    let rows = store.transcript(b).unwrap();
    assert_eq!(
        rows.last().map(|r| (r.id, r.role)),
        Some((id, Role::Notice))
    );
    let c = store.latest_conversation().unwrap().unwrap();
    assert_eq!(c.ended_at, Some(t(5)));
    assert_eq!(c.end_reason.as_deref(), Some("owner_ended"));
    // Once only.
    assert_eq!(store.end_conversation(b, "again", "x", t(6)).unwrap(), None);
    assert_eq!(store.transcript(b).unwrap().len(), 1);
}

#[test]
fn open_conversations_ended_at_start_and_old_ones_pruned() {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    let a = store.start_conversation("launch-a", 1, t(1)).unwrap();
    store.append_transcript(a, Role::User, "x", t(1)).unwrap();
    store
        .end_conversation(a, "owner_ended", "ended", t(2))
        .unwrap();
    let b = store.start_conversation("launch-b", 1, t(3)).unwrap();
    delegate(dir.path(), "batch-1", "launch-b");
    assert_eq!(
        store
            .end_open_conversations("restarted", "Update Desk restarted", t(4))
            .unwrap(),
        1
    );
    assert_eq!(
        store
            .delegation("batch-1")
            .unwrap()
            .filter(|(_, revoked)| !revoked)
            .map(|(launch, _)| launch),
        None
    );
    assert_eq!(
        store
            .latest_conversation()
            .unwrap()
            .unwrap()
            .end_reason
            .as_deref(),
        Some("restarted")
    );
    // Only conversations that ended before the cut go, with their rows.
    assert_eq!(store.prune_transcript(t(3)).unwrap(), 1);
    assert!(store.transcript(a).unwrap().is_empty());
    assert_eq!(store.transcript(b).unwrap().len(), 1);
    assert_eq!(store.prune_transcript(t(3)).unwrap(), 0);
}

/// The newest conversation is never pruned, so ids are never reused: a
/// late writer holding an old id cannot reach a newer conversation
/// (review P59-C2).
#[test]
fn pruning_never_reuses_ids() {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    let mut last = 0;
    for i in 0..4 {
        let c = store.start_conversation("launch", 1, t(i * 10)).unwrap();
        assert!(c > last, "{c} after {last}");
        last = c;
        store
            .end_conversation(c, "owner_ended", "ended", t(i * 10 + 1))
            .unwrap();
        // Everything has ended long ago; only the newest stays.
        store.prune_transcript(t(1_000)).unwrap();
        assert_eq!(store.latest_conversation().unwrap().unwrap().id, c);
    }
}
