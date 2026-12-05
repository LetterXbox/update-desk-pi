//! sqlite: assistant configuration revisions, credential versions and the
//! credential journal (DESIGN 6.4, 6.5; PLAN Task 14).

mod common;

use chrono::{DateTime, Utc};
use common::private_tempdir;
use ud_secrets::memory::MemoryStore;
use ud_secrets::ops::{Journal, KeyStatus, OpState, SlotRef, delete, replace, status};
use ud_secrets::{SecretBackend, SecretStore, SlotId, StoreId, normalize_key_input};
use ud_store::{Actor, ConfigFields, KeyChange, OpMove, Store, StoreError};

fn t0() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-10-27T10:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
}

fn fields(provider: &str, origin: &str) -> ConfigFields {
    ConfigFields {
        provider_id: provider.into(),
        base_url: Some(format!("{origin}/v1")),
        origin: origin.into(),
        model: "demo-model".into(),
    }
}

fn new_key(store: &MemoryStore) -> KeyChange {
    KeyChange::New {
        slot: SlotRef::new(&SlotId::new().unwrap(), store),
        hint: Some("…WXYZ".into()),
    }
}

#[test]
fn revisions_compare_and_set() {
    let d = private_tempdir();
    let s = Store::open(d.path()).unwrap();
    let mem = MemoryStore::new();
    assert_eq!(s.current_config().unwrap(), None);
    let a = fields("compat-openai", "https://a.example");
    assert_eq!(
        s.save_config(0, &a, new_key(&mem), None, Actor::Owner, t0())
            .unwrap(),
        1
    );
    // A stale expected revision is refused and saves nothing.
    let b = fields("compat-openai", "https://b.example");
    assert!(matches!(
        s.save_config(0, &b, KeyChange::Keep, None, Actor::Owner, t0()),
        Err(StoreError::Conflict {
            expected: 0,
            current: 1
        })
    ));
    let cur = s.current_config().unwrap().unwrap();
    assert_eq!((cur.rev, cur.origin.as_str()), (1, "https://a.example"));
    let cred = cur.credential.clone().unwrap();
    assert_eq!(cred.bound_origin, "https://a.example");
    assert!(cur.credential_ref().unwrap().bound_here);
    // Keep: the same credential version, now bound elsewhere.
    s.save_config(1, &b, KeyChange::Keep, None, Actor::Owner, t0())
        .unwrap();
    let kept = s.current_config().unwrap().unwrap();
    assert_eq!(kept.credential.as_ref().unwrap(), &cred);
    assert!(!kept.credential_ref().unwrap().bound_here);
    // Rebind: a new version, same slot, bound to the new destination.
    s.save_config(2, &b, KeyChange::Rebind, None, Actor::Owner, t0())
        .unwrap();
    let re = s.current_config().unwrap().unwrap();
    let rc = re.credential.as_ref().unwrap();
    assert_eq!(
        (rc.credential_id.as_str(), rc.version),
        (cred.credential_id.as_str(), 2)
    );
    assert_eq!(rc.slot, cred.slot);
    assert!(re.credential_ref().unwrap().bound_here);
    // Remove: no credential; earlier revisions are unchanged.
    s.save_config(3, &b, KeyChange::Remove, None, Actor::Owner, t0())
        .unwrap();
    assert_eq!(s.current_config().unwrap().unwrap().credential, None);
    assert_eq!(
        s.config_revision(1).unwrap().unwrap().credential,
        Some(cred)
    );
    // Rebind with no key is refused.
    assert!(
        s.save_config(4, &b, KeyChange::Rebind, None, Actor::Owner, t0())
            .is_err()
    );
}

#[test]
fn revisions_and_credentials_are_immutable() {
    let d = private_tempdir();
    let s = Store::open(d.path()).unwrap();
    let mem = MemoryStore::new();
    s.save_config(
        0,
        &fields("p", "https://a.example"),
        new_key(&mem),
        None,
        Actor::Owner,
        t0(),
    )
    .unwrap();
    s.record_secret_store(SecretBackend::Memory, &mem.store_id(), t0())
        .unwrap();
    let c = rusqlite::Connection::open(d.path().join("desk.db")).unwrap();
    for sql in [
        "UPDATE config_revisions SET model = 'x'",
        "DELETE FROM config_revisions",
        "UPDATE credentials SET bound_origin = 'https://evil.example'",
        "DELETE FROM credentials",
        "UPDATE secret_stores SET store_id = 'store-x'",
        "DELETE FROM secret_stores",
    ] {
        assert!(c.execute(sql, []).is_err(), "{sql}");
    }
    // One store per backend.
    assert!(
        s.record_secret_store(SecretBackend::Memory, &MemoryStore::new().store_id(), t0())
            .is_err()
    );
    assert_eq!(
        s.secret_store_id(SecretBackend::Memory).unwrap(),
        Some(mem.store_id())
    );
}

/// The replace hook's revision and op state commit together, and a
/// stale revision leaves no slot behind.
#[test]
fn replace_through_the_sql_journal() {
    let d = private_tempdir();
    let s = Store::open(d.path()).unwrap();
    let mem = MemoryStore::new();
    let j = s.credential_journal();
    let f = fields("p", "https://a.example");
    let key = normalize_key_input("sk-test-0123456789abcdefWXYZ").unwrap();
    let r = replace(&mem, &j, &key, None, |op| {
        s.save_config(
            0,
            &f,
            KeyChange::New {
                slot: op.new_slot.clone().unwrap(),
                hint: key.hint().map(str::to_owned),
            },
            Some(OpMove {
                op_id: &op.op_id,
                from: OpState::Writing,
                to: OpState::Committed,
            }),
            Actor::Owner,
            t0(),
        )
        .map(drop)
    })
    .unwrap();
    let cur = s.current_config().unwrap().unwrap();
    assert_eq!(cur.credential.as_ref().unwrap().slot.slot, r.new_slot);
    assert!(j.unfinished().unwrap().is_empty());
    assert!(mem.contains(&r.new_slot));
    // A save against a stale revision: nothing saved, no slot left.
    let before = s.credential_slots_in_use().unwrap();
    let err = replace(&mem, &j, &key, None, |op| {
        s.save_config(
            0,
            &f,
            KeyChange::New {
                slot: op.new_slot.clone().unwrap(),
                hint: None,
            },
            Some(OpMove {
                op_id: &op.op_id,
                from: OpState::Writing,
                to: OpState::Committed,
            }),
            Actor::Owner,
            t0(),
        )
        .map(drop)
    })
    .unwrap_err();
    assert!(matches!(
        err,
        ud_secrets::ops::OpError::Commit(StoreError::Conflict { .. })
    ));
    assert!(j.unfinished().unwrap().is_empty());
    assert_eq!(s.current_config().unwrap().unwrap().rev, 1);
    assert_eq!(s.credential_slots_in_use().unwrap(), before);
    // Only the slot in use is in the store.
    assert!(mem.contains(&r.new_slot));
    let stale_op = s
        .connection()
        .unwrap()
        .credential_journal()
        .unfinished()
        .unwrap();
    assert!(stale_op.is_empty());
}

/// An op that cannot move leaves the revision unsaved.
#[test]
fn op_move_is_part_of_the_revision() {
    let d = private_tempdir();
    let s = Store::open(d.path()).unwrap();
    let mem = MemoryStore::new();
    let r = s.save_config(
        0,
        &fields("p", "https://a.example"),
        new_key(&mem),
        Some(OpMove {
            op_id: "op-missing",
            from: OpState::Writing,
            to: OpState::Committed,
        }),
        Actor::Owner,
        t0(),
    );
    assert!(r.is_err());
    assert_eq!(s.current_config().unwrap(), None);
}

/// Delete: the revision without the key and the op; a failed store call
/// reads as *Delete incomplete*; the slots in use include the op's.
#[test]
fn delete_through_the_sql_journal() {
    let d = private_tempdir();
    let s = Store::open(d.path()).unwrap();
    let mem = MemoryStore::new();
    let j = s.credential_journal();
    let f = fields("p", "https://a.example");
    let slot = SlotId::new().unwrap();
    mem.put(
        &slot,
        &normalize_key_input("sk-test-0123456789abcdefWXYZ").unwrap(),
    )
    .unwrap();
    s.save_config(
        0,
        &f,
        KeyChange::New {
            slot: SlotRef::new(&slot, &mem),
            hint: None,
        },
        None,
        Actor::Owner,
        t0(),
    )
    .unwrap();
    let recorded = s
        .current_config()
        .unwrap()
        .unwrap()
        .credential_ref()
        .unwrap();
    // Through another store instance: the delete stays incomplete.
    let other = MemoryStore::new();
    let r = delete(&other, &j, &recorded.slot_ref(), |_| {
        s.save_config(1, &f, KeyChange::Remove, None, Actor::Owner, t0())
            .map(drop)
    });
    assert!(r.is_err());
    let cur = s.current_config().unwrap().unwrap();
    assert_eq!(cur.credential, None);
    let ops = j.unfinished().unwrap();
    assert_eq!(ops.len(), 1);
    assert_eq!(ops[0].state, OpState::Deleting);
    assert_eq!(
        status(cur.credential_ref().as_ref(), &ops, |_| Ok(())),
        KeyStatus::DeleteIncomplete(SecretBackend::Memory)
    );
    assert_eq!(s.credential_slots_in_use().unwrap(), [recorded.slot_ref()]);
    // Reconciled with the right store, it finishes.
    let done = ud_secrets::ops::reconcile(&[&mem], &j).unwrap();
    assert_eq!(done.len(), 1);
    assert!(!mem.contains(&slot));
    assert!(s.credential_slots_in_use().unwrap().is_empty());
    let _ = StoreId::parse("unused");
}

// --- PLAN Task 27 Part B: hosts' request keys ---

/// A host's request key slot is recorded once, never changed, and joins
/// the slots whose keys the redactor must know at start.
#[test]
fn host_request_key_slots_recorded_once_and_redacted() {
    let d = private_tempdir();
    let s = Store::open(d.path()).unwrap();
    let mem = MemoryStore::new();
    assert_eq!(s.host_request_key("demo-web").unwrap(), None);
    let slot = SlotRef::new(&SlotId::new().unwrap(), &mem);
    s.record_host_request_key("demo-web", &slot, t0()).unwrap();
    assert_eq!(s.host_request_key("demo-web").unwrap(), Some(slot.clone()));
    assert_eq!(s.host_request_key("demo-db").unwrap(), None);
    let other = SlotRef::new(&SlotId::new().unwrap(), &mem);
    assert!(s.record_host_request_key("demo-web", &other, t0()).is_err());
    assert_eq!(
        s.credential_slots_in_use().unwrap(),
        std::slice::from_ref(&slot)
    );
    let c = rusqlite::Connection::open(d.path().join("desk.db")).unwrap();
    assert!(
        c.execute("UPDATE host_request_keys SET slot = slot", [])
            .unwrap_err()
            .to_string()
            .contains("never changed in place")
    );
    assert_eq!(
        s.host_request_keys().unwrap(),
        [("demo-web".to_owned(), slot)]
    );
}
