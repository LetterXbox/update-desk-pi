//! unit: the credential journal (DESIGN 6.5; PLAN Task 13). A replace is
//! failed at each of its four steps; the status stays truthful and, after
//! reconciliation, the store holds exactly the slot the configuration uses.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use ud_secrets::file::FileStore;
use ud_secrets::memory::MemoryStore;
use ud_secrets::ops::{
    CredentialRef, Journal, JournalError, KeyStatus, MemoryJournal, Op, OpState, Reconciled,
    SlotRef, delete, reconcile, replace, status,
};
use ud_secrets::{
    ApiKey, SecretBackend, SecretStore, SlotId, StoreError, StoreId, normalize_key_input,
};

const OLD: &str = "sk-old-key-0123456789ABCD";
const NEW: &str = "sk-new-key-9876543210WXYZ";

/// A memory store whose `put` (optionally after writing) or `delete` fails
/// while the flag is set.
#[derive(Default)]
struct Faulty {
    inner: MemoryStore,
    fail_put: AtomicBool,
    write_then_fail: AtomicBool,
    fail_delete: AtomicBool,
}

impl SecretStore for Faulty {
    fn backend(&self) -> SecretBackend {
        SecretBackend::Memory
    }
    fn store_id(&self) -> StoreId {
        self.inner.store_id()
    }
    fn put(&self, slot: &SlotId, value: &ApiKey) -> Result<(), StoreError> {
        if self.write_then_fail.load(Ordering::SeqCst) {
            self.inner.put(slot, value)?;
            return Err(StoreError::Io);
        }
        if self.fail_put.load(Ordering::SeqCst) {
            return Err(StoreError::Unavailable);
        }
        self.inner.put(slot, value)
    }
    fn get(&self, slot: &SlotId) -> Result<ApiKey, StoreError> {
        self.inner.get(slot)
    }
    fn delete(&self, slot: &SlotId) -> Result<(), StoreError> {
        if self.fail_delete.load(Ordering::SeqCst) {
            return Err(StoreError::Unavailable);
        }
        self.inner.delete(slot)
    }
}

/// A journal whose `begin` can fail.
#[derive(Default)]
struct Book {
    inner: MemoryJournal,
    fail_begin: AtomicBool,
}

impl Journal for Book {
    fn begin(&self, op: &Op) -> Result<(), JournalError> {
        if self.fail_begin.load(Ordering::SeqCst) {
            return Err(JournalError("disk full".into()));
        }
        self.inner.begin(op)
    }
    fn set_state(&self, op_id: &str, from: OpState, to: OpState) -> Result<bool, JournalError> {
        self.inner.set_state(op_id, from, to)
    }
    fn state(&self, op_id: &str) -> Result<Option<OpState>, JournalError> {
        self.inner.state(op_id)
    }
    fn unfinished(&self) -> Result<Vec<Op>, JournalError> {
        self.inner.unfinished()
    }
}

/// The configuration's credential (Task 14's revision, reduced).
#[derive(Default)]
struct Config {
    slot: Mutex<Option<SlotRef>>,
}

impl Config {
    fn cred(&self) -> Option<CredentialRef> {
        self.slot.lock().unwrap().clone().map(|r| CredentialRef {
            slot: r.slot,
            backend: r.backend,
            store: r.store,
            hint: Some("…ABCD".into()),
            bound_here: true,
        })
    }

    fn slot(&self) -> Option<SlotRef> {
        self.slot.lock().unwrap().clone()
    }
}

struct World {
    store: Faulty,
    journal: Book,
    config: Config,
}

impl World {
    /// A desk with `OLD` saved.
    fn new() -> World {
        let w = World {
            store: Faulty::default(),
            journal: Book::default(),
            config: Config::default(),
        };
        w.replace(OLD, false).unwrap();
        w
    }

    fn replace(&self, key: &str, fail_commit: bool) -> Result<ud_secrets::ops::Replaced, String> {
        let old = self.config.slot();
        replace(
            &self.store,
            &self.journal,
            &normalize_key_input(key).unwrap(),
            old.as_ref().map(|s| (s, &self.store as &dyn SecretStore)),
            |op: &Op| {
                if fail_commit {
                    return Err("crashed before the revision committed");
                }
                // One transaction: the revision and the op state.
                *self.config.slot.lock().unwrap() = op.new_slot.clone();
                self.journal
                    .set_state(&op.op_id, OpState::Writing, OpState::Committed)
                    .unwrap();
                Ok(())
            },
        )
        .map_err(|e| e.to_string())
    }

    fn status(&self) -> KeyStatus {
        let ops = self.journal.unfinished().unwrap();
        status(self.config.cred().as_ref(), &ops, |s| {
            self.store.get(s).map(drop)
        })
    }

    /// The key the configuration uses, compared through redaction.
    fn uses(&self, plain: &str) -> bool {
        let slot = self.config.slot().unwrap().slot;
        let key = self.store.get(&slot).unwrap();
        let r = ud_core::redact::Redactor::new(std::sync::Arc::new(ud_core::clock::SystemClock));
        r.add(key.redaction_matcher());
        r.redact(plain) == ud_core::redact::REDACTED
    }

    /// Slots the store holds, other than the one in use.
    fn orphans(&self) -> usize {
        let used = self.config.slot().map(|r| r.slot);
        let slots: std::collections::BTreeSet<SlotId> = self
            .journal
            .inner
            .all()
            .iter()
            .flat_map(|o| [o.new_slot.clone(), o.old_slot.clone()])
            .flatten()
            .map(|r| r.slot)
            .collect();
        slots
            .iter()
            .filter(|s| Some(*s) != used.as_ref() && self.store.inner.contains(s))
            .count()
    }
}

#[test]
fn replace_crash_after_put_reconciles() {
    // Step 1: the journal cannot record the op. Nothing is written.
    let w = World::new();
    w.journal.fail_begin.store(true, Ordering::SeqCst);
    assert!(w.replace(NEW, false).is_err());
    w.journal.fail_begin.store(false, Ordering::SeqCst);
    assert!(w.uses(OLD));
    assert!(matches!(w.status(), KeyStatus::Configured { .. }));
    assert_eq!(w.orphans(), 0);

    // Step 2: the store fails, before or after writing the new slot. The
    // op gives itself up at once: no slot is left (Task 14).
    for write_then_fail in [false, true] {
        let w = World::new();
        if write_then_fail {
            w.store.write_then_fail.store(true, Ordering::SeqCst);
        } else {
            w.store.fail_put.store(true, Ordering::SeqCst);
        }
        assert!(w.replace(NEW, false).is_err());
        w.store.write_then_fail.store(false, Ordering::SeqCst);
        w.store.fail_put.store(false, Ordering::SeqCst);
        // The old key is still the one in use, and says so.
        assert!(w.uses(OLD));
        assert!(matches!(w.status(), KeyStatus::Configured { .. }));
        assert_eq!(w.orphans(), 0);
        assert!(w.journal.unfinished().unwrap().is_empty());
    }

    // Step 3: the revision does not commit. Again nothing is left.
    let w = World::new();
    assert!(w.replace(NEW, true).is_err());
    assert!(w.uses(OLD));
    assert!(matches!(w.status(), KeyStatus::Configured { .. }));
    assert_eq!(w.orphans(), 0);
    assert!(w.journal.unfinished().unwrap().is_empty());

    // A crash after step 2 or 3 (here: the slot cannot be removed while
    // giving up) leaves the op `writing`; reconciliation removes the slot.
    for fail_commit in [false, true] {
        let w = World::new();
        w.store.fail_delete.store(true, Ordering::SeqCst);
        if !fail_commit {
            w.store.write_then_fail.store(true, Ordering::SeqCst);
        }
        assert!(w.replace(NEW, fail_commit).is_err());
        w.store.write_then_fail.store(false, Ordering::SeqCst);
        assert_eq!(w.orphans(), 1);
        assert!(matches!(w.status(), KeyStatus::Configured { .. }));
        w.store.fail_delete.store(false, Ordering::SeqCst);
        let r = reconcile(&[&w.store], &w.journal).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].1, Reconciled::Abandoned);
        assert_eq!(w.orphans(), 0, "the never-used slot is gone");
        assert!(w.uses(OLD));
    }

    // Step 4: the old slot cannot be deleted after the commit.
    let w = World::new();
    w.store.fail_delete.store(true, Ordering::SeqCst);
    let r = w.replace(NEW, false).unwrap();
    assert_eq!(r.old_removed, Err(StoreError::Unavailable));
    assert!(w.uses(NEW));
    assert_eq!(
        w.status(),
        KeyStatus::ReplaceIncomplete(SecretBackend::Memory)
    );
    assert_eq!(w.orphans(), 1);
    // Still failing: the op stays and says why.
    let r = reconcile(&[&w.store], &w.journal).unwrap();
    assert_eq!(r[0].1, Reconciled::StillPending(StoreError::Unavailable));
    w.store.fail_delete.store(false, Ordering::SeqCst);
    let r = reconcile(&[&w.store], &w.journal).unwrap();
    assert_eq!(r[0].1, Reconciled::Finished);
    assert_eq!(w.orphans(), 0);
    assert!(matches!(w.status(), KeyStatus::Configured { .. }));
    // Reconciling again changes nothing.
    assert!(reconcile(&[&w.store], &w.journal).unwrap().is_empty());
}

#[test]
fn delete_failure_reports_incomplete_not_unconfigured() {
    let w = World::new();
    let slot = w.config.cred().unwrap().slot_ref();
    w.store.fail_delete.store(true, Ordering::SeqCst);
    assert!(delete(&w.store, &w.journal, &slot, |_: &Op| Ok::<(), String>(())).is_err());
    // The configuration may already say "no key"; the status must not.
    *w.config.slot.lock().unwrap() = None;
    let s = w.status();
    assert_eq!(s, KeyStatus::DeleteIncomplete(SecretBackend::Memory));
    assert_eq!(
        s.text(),
        "Delete incomplete: the key may still be stored in memory"
    );
    w.store.fail_delete.store(false, Ordering::SeqCst);
    let r = reconcile(&[&w.store], &w.journal).unwrap();
    assert_eq!(r[0].1, Reconciled::Finished);
    assert!(!w.store.inner.contains(&slot.slot));
    assert_eq!(w.status(), KeyStatus::NotConfigured);
}

#[test]
fn status_states_are_distinct() {
    let w = World::new();
    let ops = Vec::new();
    let cred = w.config.cred().unwrap();
    let with = |r: Result<(), StoreError>| status(Some(&cred), &ops, |_| r);
    assert_eq!(
        with(Err(StoreError::NotFound)),
        KeyStatus::KeyMissing(SecretBackend::Memory)
    );
    assert_eq!(
        with(Err(StoreError::Unavailable)),
        KeyStatus::BackendUnavailable(SecretBackend::Memory)
    );
    assert_eq!(
        with(Err(StoreError::Denied)),
        KeyStatus::AccessDenied(SecretBackend::Memory)
    );
    assert_eq!(
        with(Err(StoreError::Corrupt)),
        KeyStatus::KeyUnreadable(SecretBackend::Memory)
    );
    assert_eq!(
        with(Ok(())),
        KeyStatus::Configured {
            backend: SecretBackend::Memory,
            hint: Some("…ABCD".into())
        }
    );
    let mut unbound = cred.clone();
    unbound.bound_here = false;
    assert_eq!(
        status(Some(&unbound), &ops, |_| Ok(())),
        KeyStatus::KeyNotSetForDestination
    );
    assert_eq!(status(None, &ops, |_| Ok(())), KeyStatus::NotConfigured);
    assert_eq!(
        KeyStatus::KeyMissing(SecretBackend::Keyring).text(),
        "Key missing from the OS keyring"
    );
    assert_eq!(
        KeyStatus::BackendUnavailable(SecretBackend::Keyring).text(),
        "The OS keyring unavailable"
    );
}

/// Review P24-C7: the old slot is removed from the store it was in, not
/// the new key's store.
#[test]
fn replace_across_backends_cleans_the_old_store() {
    let dir = tempfile::Builder::new()
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir()
        .unwrap();
    let file = FileStore::create(&dir.path().join("secrets")).unwrap();
    let memory = MemoryStore::new();
    let journal = MemoryJournal::new();
    let old = SlotId::new().unwrap();
    memory
        .put(&old, &normalize_key_input(OLD).unwrap())
        .unwrap();
    let r = replace(
        &file,
        &journal,
        &normalize_key_input(NEW).unwrap(),
        Some((&SlotRef::new(&old, &memory), &memory as &dyn SecretStore)),
        |op: &Op| {
            journal
                .set_state(&op.op_id, OpState::Writing, OpState::Committed)
                .map(drop)
        },
    )
    .unwrap();
    assert_eq!(r.old_removed, Ok(()));
    assert!(
        !memory.contains(&old),
        "the old key is gone from its own store"
    );
    assert!(file.get(&r.new_slot).is_ok());
    let op = &journal.all()[0];
    assert_eq!(op.old_slot, Some(SlotRef::new(&old, &memory)));
    let new = op.new_slot.as_ref().unwrap();
    assert_eq!(new.backend, SecretBackend::PrivateFile);
    assert_eq!(new.store, file.store_id());
}

/// Review P24-C8: a hook that returns without recording the commit leaves
/// the old key in use and untouched.
#[test]
fn uncommitted_hook_keeps_the_old_key() {
    let w = World::new();
    let old = w.config.slot().unwrap();
    let r = replace(
        &w.store,
        &w.journal,
        &normalize_key_input(NEW).unwrap(),
        Some((&old, &w.store as &dyn SecretStore)),
        |_: &Op| Ok::<(), String>(()),
    );
    assert!(r.is_err());
    assert!(
        w.store.inner.contains(&old.slot),
        "the old key was not deleted"
    );
    assert!(w.uses(OLD));
    reconcile(&[&w.store], &w.journal).unwrap();
    assert!(w.uses(OLD));
    assert_eq!(w.orphans(), 0);
}

/// A recorded backend this desk does not have stays pending.
#[test]
fn reconcile_with_an_absent_backend_stays_pending() {
    let journal = MemoryJournal::new();
    let slot = SlotId::new().unwrap();
    journal
        .begin(&Op {
            op_id: "op-1".into(),
            kind: ud_secrets::ops::OpKind::Delete,
            new_slot: None,
            old_slot: Some(SlotRef {
                slot,
                backend: SecretBackend::Keyring,
                store: StoreId::parse("keyring:update-desk").unwrap(),
            }),
            state: OpState::Deleting,
        })
        .unwrap();
    let memory = MemoryStore::new();
    let r = reconcile(&[&memory], &journal).unwrap();
    assert_eq!(
        r,
        [(
            "op-1".to_owned(),
            Reconciled::StillPending(StoreError::Unavailable)
        )]
    );
    assert_eq!(
        status(None, &journal.unfinished().unwrap(), |_| Ok(())),
        KeyStatus::DeleteIncomplete(SecretBackend::Keyring)
    );
}

fn private_dir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir()
        .unwrap()
}

/// Review P26-C4: a store moved away and made anew at its path is not the
/// store the slot was deleted from; the delete stays incomplete.
#[test]
fn a_new_store_at_the_old_path_does_not_finish_a_delete() {
    let d = private_dir();
    let path = d.path().join("secrets");
    let journal = MemoryJournal::new();
    let store = FileStore::create(&path).unwrap();
    let slot = SlotId::new().unwrap();
    store
        .put(&slot, &normalize_key_input(OLD).unwrap())
        .unwrap();
    let moved = d.path().join("moved");
    std::fs::rename(&path, &moved).unwrap();
    assert!(
        delete(&store, &journal, &SlotRef::new(&slot, &store), |_: &Op| {
            Ok::<(), String>(())
        })
        .is_err()
    );
    drop(store);
    // Opening never makes a store.
    assert_eq!(FileStore::open(&path).err(), Some(StoreError::Unavailable));
    assert!(!path.exists());
    // Nor does an empty private directory count as one.
    std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700)
        .create(&path)
        .unwrap();
    assert_eq!(FileStore::open(&path).err(), Some(StoreError::Unavailable));
    std::fs::remove_dir(&path).unwrap();
    // A store created anew is another instance.
    let fresh = FileStore::create(&path).unwrap();
    let r = reconcile(&[&fresh], &journal).unwrap();
    assert_eq!(r[0].1, Reconciled::StillPending(StoreError::Unavailable));
    assert_eq!(journal.unfinished().unwrap()[0].state, OpState::Deleting);
    assert!(moved.join(slot.as_str()).exists());
    // The original store, back in place, finishes it.
    drop(fresh);
    std::fs::remove_dir_all(&path).unwrap();
    std::fs::rename(&moved, &path).unwrap();
    let back = FileStore::open(&path).unwrap();
    let r = reconcile(&[&back], &journal).unwrap();
    assert_eq!(r[0].1, Reconciled::Finished);
    assert_eq!(back.get(&slot).err(), Some(StoreError::NotFound));
}

/// The original store, made anew at its path after the key was saved.
fn substituted() -> (tempfile::TempDir, SlotRef, FileStore) {
    let d = private_dir();
    let path = d.path().join("secrets");
    let original = FileStore::create(&path).unwrap();
    let slot = SlotId::new().unwrap();
    original
        .put(&slot, &normalize_key_input(OLD).unwrap())
        .unwrap();
    let recorded = SlotRef::new(&slot, &original);
    drop(original);
    std::fs::rename(&path, d.path().join("moved")).unwrap();
    FileStore::create(&path).unwrap();
    let reopened = FileStore::open(&path).unwrap();
    (d, recorded, reopened)
}

/// Puts the original store back and reconciles: the op finishes there.
fn restore_and_reconcile(d: &tempfile::TempDir, journal: &MemoryJournal, slot: &SlotId) {
    let path = d.path().join("secrets");
    std::fs::remove_dir_all(&path).unwrap();
    std::fs::rename(d.path().join("moved"), &path).unwrap();
    let back = FileStore::open(&path).unwrap();
    let r = reconcile(&[&back], journal).unwrap();
    assert_eq!(r[0].1, Reconciled::Finished);
    assert_eq!(back.get(slot).err(), Some(StoreError::NotFound));
}

/// Review P27-C2: a delete asked of another store than the slot's records
/// the slot as configured and stays incomplete.
#[test]
fn delete_through_another_store_stays_incomplete() {
    let (d, recorded, reopened) = substituted();
    let journal = MemoryJournal::new();
    assert!(matches!(
        delete(
            &reopened,
            &journal,
            &recorded,
            |_: &Op| Ok::<(), String>(())
        ),
        Err(ud_secrets::ops::OpError::Store(StoreError::Unavailable))
    ));
    let op = &journal.all()[0];
    assert_eq!(op.old_slot.as_ref(), Some(&recorded));
    assert_eq!(op.state, OpState::Deleting);
    assert!(d.path().join("moved").join(recorded.slot.as_str()).exists());
    restore_and_reconcile(&d, &journal, &recorded.slot);
}

/// Review P27-C2: a replace whose old slot is in another store keeps it
/// recorded and reports the replace incomplete.
#[test]
fn replace_through_another_store_stays_incomplete() {
    let (d, recorded, reopened) = substituted();
    let journal = MemoryJournal::new();
    let r = replace(
        &reopened,
        &journal,
        &normalize_key_input(NEW).unwrap(),
        Some((&recorded, &reopened as &dyn SecretStore)),
        |op: &Op| {
            journal
                .set_state(&op.op_id, OpState::Writing, OpState::Committed)
                .map(drop)
        },
    )
    .unwrap();
    assert_eq!(r.old_removed, Err(StoreError::Unavailable));
    let op = &journal.all()[0];
    assert_eq!(op.old_slot.as_ref(), Some(&recorded));
    assert_eq!(op.state, OpState::Committed);
    assert!(d.path().join("moved").join(recorded.slot.as_str()).exists());
    restore_and_reconcile(&d, &journal, &recorded.slot);
}

/// Task 14: a delete whose revision does not commit deletes nothing and
/// leaves no op for reconciliation to act on.
#[test]
fn delete_without_its_revision_touches_nothing() {
    let w = World::new();
    let slot = w.config.cred().unwrap().slot_ref();
    let r = delete(&w.store, &w.journal, &slot, |_: &Op| Err("stale revision"));
    assert!(matches!(
        r,
        Err(ud_secrets::ops::OpError::Commit("stale revision"))
    ));
    assert!(w.store.inner.contains(&slot.slot));
    assert!(w.journal.unfinished().unwrap().is_empty());
    reconcile(&[&w.store], &w.journal).unwrap();
    assert!(w.uses(OLD));
}
