//! The credential journal (DESIGN 6.5): replace and delete in steps a
//! crash or a store failure can interrupt at any point without a status
//! that lies or a slot that is used after being given up.
//!
//! **Replace** (also the first save, with no old slot):
//! 1. journal a `writing` op naming the new slot;
//! 2. `put` the key in the new slot;
//! 3. the caller's one transaction creates the configuration revision and
//!    marks the op `committed` (Task 14 owns the revision);
//! 4. `delete` the old slot and mark the op `done`.
//!
//! If step 2 or 3 fails, the op gives itself up at once: its new slot is
//! deleted and the op marked `abandoned`, so a refused save (a stale
//! revision, say) leaves no key behind until the next start (Task 14).
//!
//! **Delete:** journal a `deleting` op (the assistant is disabled from
//! here); the caller's transaction creates the revision without the key;
//! `delete` the slot, mark it `done`. A failed store call leaves it
//! `deleting`: *Delete incomplete*, never *Not configured*. If the
//! caller's transaction fails, nothing was deleted and the op is
//! `abandoned`.
//!
//! **Reconcile** (at startup): a `writing` op's slot was never used and is
//! deleted; a `committed` op's old slot, or a `deleting` op's slot, is
//! deleted again.

use std::sync::Mutex;

use crate::{ApiKey, SecretBackend, SecretStore, SlotId, StoreError, StoreId};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpKind {
    Replace,
    Delete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpState {
    /// Replace: the new slot may be written; not used yet.
    Writing,
    /// Replace: the new slot is in use; the old one may remain.
    Committed,
    /// Delete: the slot may remain.
    Deleting,
    /// Finished.
    Done,
    /// Given up before its revision: a replace's new slot was removed, or
    /// a delete touched nothing.
    Abandoned,
}

impl OpState {
    pub fn finished(self) -> bool {
        matches!(self, OpState::Done | OpState::Abandoned)
    }
}

/// A slot and the store instance holding it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotRef {
    pub slot: SlotId,
    pub backend: SecretBackend,
    pub store: StoreId,
}

impl SlotRef {
    pub fn new(slot: &SlotId, store: &dyn SecretStore) -> SlotRef {
        SlotRef {
            slot: slot.clone(),
            backend: store.backend(),
            store: store.store_id(),
        }
    }

    /// Whether `store` is the instance this slot was written to.
    pub fn is_in(&self, store: &dyn SecretStore) -> bool {
        store.backend() == self.backend && store.store_id() == self.store
    }
}

/// Deletes `slot` from `store` only if it is the slot's own store: any
/// other store's *not found* says nothing about it (review P27-C2).
fn delete_from(slot: &SlotRef, store: &dyn SecretStore) -> Result<(), StoreError> {
    if !slot.is_in(store) {
        return Err(StoreError::Unavailable);
    }
    match store.delete(&slot.slot) {
        Ok(()) | Err(StoreError::NotFound) => Ok(()),
        Err(e) => Err(e),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Op {
    pub op_id: String,
    pub kind: OpKind,
    /// Replace: the slot being written, and the store it is in.
    pub new_slot: Option<SlotRef>,
    /// Replace: the slot being given up; Delete: the slot being deleted.
    /// Each slot is cleaned up in the store it was written to, which may
    /// differ from the new one (review P24-C7), and only in that same store
    /// instance (review P26-C4).
    pub old_slot: Option<SlotRef>,
    pub state: OpState,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("credential journal: {0}")]
pub struct JournalError(pub String);

/// Where ops are recorded. The SQLite journal arrives with configuration
/// revisions (Task 14); [`MemoryJournal`] serves tests.
pub trait Journal: Send + Sync {
    fn begin(&self, op: &Op) -> Result<(), JournalError>;
    /// Compare-and-set of an op's state; `false` if it was not `from`.
    fn set_state(&self, op_id: &str, from: OpState, to: OpState) -> Result<bool, JournalError>;
    /// An op's current state.
    fn state(&self, op_id: &str) -> Result<Option<OpState>, JournalError>;
    fn unfinished(&self) -> Result<Vec<Op>, JournalError>;
}

#[derive(Default)]
pub struct MemoryJournal {
    ops: Mutex<Vec<Op>>,
}

impl MemoryJournal {
    pub fn new() -> MemoryJournal {
        MemoryJournal::default()
    }

    pub fn all(&self) -> Vec<Op> {
        self.lock().clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Op>> {
        self.ops.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Journal for MemoryJournal {
    fn begin(&self, op: &Op) -> Result<(), JournalError> {
        let mut ops = self.lock();
        if ops.iter().any(|o| o.op_id == op.op_id) {
            return Err(JournalError("duplicate op".into()));
        }
        ops.push(op.clone());
        Ok(())
    }

    fn set_state(&self, op_id: &str, from: OpState, to: OpState) -> Result<bool, JournalError> {
        let mut ops = self.lock();
        match ops.iter_mut().find(|o| o.op_id == op_id && o.state == from) {
            Some(o) => {
                o.state = to;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    fn state(&self, op_id: &str) -> Result<Option<OpState>, JournalError> {
        Ok(self
            .lock()
            .iter()
            .find(|o| o.op_id == op_id)
            .map(|o| o.state))
    }

    fn unfinished(&self) -> Result<Vec<Op>, JournalError> {
        Ok(self
            .lock()
            .iter()
            .filter(|o| !o.state.finished())
            .cloned()
            .collect())
    }
}

/// What went wrong; `E` is the caller's commit error.
#[derive(Debug, thiserror::Error)]
pub enum OpError<E = String> {
    #[error("the key store refused: {0}")]
    Store(StoreError),
    #[error(transparent)]
    Journal(#[from] JournalError),
    #[error("saving the configuration failed: {0}")]
    Commit(E),
}

fn op_id<E>() -> Result<String, OpError<E>> {
    let mut b = [0u8; 12];
    getrandom::fill(&mut b).map_err(|_| OpError::Store(StoreError::Io))?;
    Ok(format!(
        "op-{}",
        b.iter().map(|x| format!("{x:02x}")).collect::<String>()
    ))
}

/// A replace that committed.
#[derive(Debug)]
pub struct Replaced {
    pub new_slot: SlotId,
    /// Whether the old slot was removed; if not, the status is *Replace
    /// incomplete* until [`reconcile`] removes it.
    pub old_removed: Result<(), StoreError>,
}

/// Gives up a replace before its revision: deletes its new slot, then
/// marks it `abandoned`. If the slot cannot be deleted the op stays
/// `writing` for startup reconciliation.
fn abandon(store: &dyn SecretStore, journal: &dyn Journal, op: &Op) {
    if let Some(r) = &op.new_slot
        && delete_from(r, store).is_ok()
    {
        let _ = journal.set_state(&op.op_id, OpState::Writing, OpState::Abandoned);
    }
}

/// Saves `key` in a new slot of `store`, replacing `old`: the slot as the
/// configuration recorded it, with the store to delete it from, which may
/// be another backend (DESIGN 6.5). The journal records `old` as given; it
/// is deleted only if the store is the one it names. `commit`
/// must create the configuration revision using the op's new slot **and**
/// mark the op `committed` in one transaction; the old slot is touched
/// only once the journal says `committed` (review P24-C8). If the store or
/// `commit` fails and the journal does not say `committed`, the new slot
/// is deleted at once.
pub fn replace<E>(
    store: &dyn SecretStore,
    journal: &dyn Journal,
    key: &ApiKey,
    old: Option<(&SlotRef, &dyn SecretStore)>,
    commit: impl FnOnce(&Op) -> Result<(), E>,
) -> Result<Replaced, OpError<E>> {
    let new_slot = SlotId::new().map_err(OpError::Store)?;
    let op = Op {
        op_id: op_id()?,
        kind: OpKind::Replace,
        new_slot: Some(SlotRef::new(&new_slot, store)),
        old_slot: old.map(|(r, _)| r.clone()),
        state: OpState::Writing,
    };
    journal.begin(&op)?;
    if let Err(e) = store.put(&new_slot, key) {
        abandon(store, journal, &op);
        return Err(OpError::Store(e));
    }
    let committed = commit(&op);
    if journal.state(&op.op_id)? != Some(OpState::Committed) {
        // The revision does not use the new slot: the old one stays in use
        // and the new one goes.
        abandon(store, journal, &op);
        return Err(match committed {
            Err(e) => OpError::Commit(e),
            Ok(()) => JournalError("the configuration did not record the new key".into()).into(),
        });
    }
    let old_removed = match old {
        None => Ok(()),
        Some((r, st)) => delete_from(r, st),
    };
    if old_removed.is_ok() && !journal.set_state(&op.op_id, OpState::Committed, OpState::Done)? {
        return Err(JournalError("the credential op changed while it ran".into()).into());
    }
    Ok(Replaced {
        new_slot,
        old_removed,
    })
}

/// Deletes the key in `slot`, as the configuration recorded it, from
/// `store` (DESIGN 6.5). The journal records `slot` as given; a store that
/// is not the one it names leaves the delete incomplete. `commit` creates
/// the revision without the key, in one transaction that either commits or
/// returns an error; on an error nothing is deleted and the op is
/// `abandoned`.
pub fn delete<E>(
    store: &dyn SecretStore,
    journal: &dyn Journal,
    slot: &SlotRef,
    commit: impl FnOnce(&Op) -> Result<(), E>,
) -> Result<(), OpError<E>> {
    let op = Op {
        op_id: op_id()?,
        kind: OpKind::Delete,
        new_slot: None,
        old_slot: Some(slot.clone()),
        state: OpState::Deleting,
    };
    journal.begin(&op)?;
    if let Err(e) = commit(&op) {
        journal.set_state(&op.op_id, OpState::Deleting, OpState::Abandoned)?;
        return Err(OpError::Commit(e));
    }
    delete_from(slot, store).map_err(OpError::Store)?;
    if !journal.set_state(&op.op_id, OpState::Deleting, OpState::Done)? {
        return Err(JournalError("the credential op changed while it ran".into()).into());
    }
    Ok(())
}

/// What reconciling one op did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reconciled {
    /// A replace that never committed: its slot is gone.
    Abandoned,
    /// The leftover slot is gone; the op is done.
    Finished,
    /// The store still refused; the op stays and its status says so.
    StillPending(StoreError),
}

/// Finishes interrupted ops at startup, each slot in the store recorded
/// for it (an absent backend counts as unavailable). Running it again
/// changes nothing once every op is finished.
pub fn reconcile(
    stores: &[&dyn SecretStore],
    journal: &dyn Journal,
) -> Result<Vec<(String, Reconciled)>, OpError> {
    let gone = |slot: Option<&SlotRef>| match slot {
        None => Ok(()),
        Some(r) => delete_from(r, crate::store_for(r.backend, stores)?),
    };
    let mut out = Vec::new();
    for op in journal.unfinished()? {
        let (slot, to, done) = match (op.kind, op.state) {
            (OpKind::Replace, OpState::Writing) => (
                op.new_slot.as_ref(),
                OpState::Abandoned,
                Reconciled::Abandoned,
            ),
            (OpKind::Replace, OpState::Committed) | (OpKind::Delete, OpState::Deleting) => {
                (op.old_slot.as_ref(), OpState::Done, Reconciled::Finished)
            }
            _ => continue,
        };
        match gone(slot) {
            Ok(()) => {
                if journal.set_state(&op.op_id, op.state, to)? {
                    out.push((op.op_id, done));
                }
            }
            Err(e) => out.push((op.op_id, Reconciled::StillPending(e))),
        }
    }
    Ok(out)
}

/// The saved credential, as the configuration records it.
#[derive(Debug, Clone)]
pub struct CredentialRef {
    pub slot: SlotId,
    pub backend: SecretBackend,
    /// The store instance the slot was written to; a store with another
    /// identity is unavailable for it, not missing the key.
    pub store: StoreId,
    pub hint: Option<String>,
    /// Whether its binding matches the configured provider and origin.
    pub bound_here: bool,
}

impl CredentialRef {
    /// The slot as recorded, for [`replace`] and [`delete`].
    pub fn slot_ref(&self) -> SlotRef {
        SlotRef {
            slot: self.slot.clone(),
            backend: self.backend,
            store: self.store.clone(),
        }
    }
}

/// The key states of DESIGN 6.5.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyStatus {
    NotConfigured,
    Configured {
        backend: SecretBackend,
        hint: Option<String>,
    },
    KeyNotSetForDestination,
    KeyMissing(SecretBackend),
    BackendUnavailable(SecretBackend),
    AccessDenied(SecretBackend),
    /// The store answered with something that is not a valid key.
    KeyUnreadable(SecretBackend),
    DeleteIncomplete(SecretBackend),
    ReplaceIncomplete(SecretBackend),
}

impl KeyStatus {
    pub fn text(&self) -> String {
        let cap = |b: SecretBackend| {
            let l = b.label();
            let mut c = l.chars();
            c.next()
                .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
                .unwrap_or_default()
        };
        match self {
            KeyStatus::NotConfigured => "Not configured".into(),
            KeyStatus::Configured { hint: Some(h), .. } => format!("Configured ({h})"),
            KeyStatus::Configured { hint: None, .. } => "Key configured".into(),
            KeyStatus::KeyNotSetForDestination => "Key not set for this destination".into(),
            KeyStatus::KeyMissing(b) => format!("Key missing from {}", b.label()),
            KeyStatus::BackendUnavailable(b) => format!("{} unavailable", cap(*b)),
            KeyStatus::AccessDenied(b) => format!("Access denied by {}", b.label()),
            KeyStatus::KeyUnreadable(b) => format!("The key in {} is unreadable", b.label()),
            KeyStatus::DeleteIncomplete(b) => format!(
                "Delete incomplete: the key may still be stored in {}",
                b.label()
            ),
            KeyStatus::ReplaceIncomplete(b) => format!(
                "Replace incomplete: the old key may still be stored in {}",
                b.label()
            ),
        }
    }
}

/// The status for `cred`, given the unfinished ops and what the store
/// says about the slot now. `NotFound` and `Unavailable` stay distinct; an
/// incomplete op names the store its leftover slot is in.
pub fn status(
    cred: Option<&CredentialRef>,
    unfinished: &[Op],
    probe: impl FnOnce(&SlotId) -> Result<(), StoreError>,
) -> KeyStatus {
    if let Some(r) = unfinished
        .iter()
        .find(|o| o.kind == OpKind::Delete && o.state == OpState::Deleting)
        .and_then(|o| o.old_slot.as_ref())
    {
        return KeyStatus::DeleteIncomplete(r.backend);
    }
    let Some(c) = cred else {
        return KeyStatus::NotConfigured;
    };
    if !c.bound_here {
        return KeyStatus::KeyNotSetForDestination;
    }
    match probe(&c.slot) {
        Ok(()) => {}
        Err(StoreError::NotFound) => return KeyStatus::KeyMissing(c.backend),
        Err(StoreError::Unavailable) => return KeyStatus::BackendUnavailable(c.backend),
        Err(StoreError::Denied) => return KeyStatus::AccessDenied(c.backend),
        Err(StoreError::Corrupt | StoreError::Io) => return KeyStatus::KeyUnreadable(c.backend),
    }
    if let Some(r) = unfinished
        .iter()
        .find(|o| o.kind == OpKind::Replace && o.state == OpState::Committed)
        .and_then(|o| o.old_slot.as_ref())
    {
        return KeyStatus::ReplaceIncomplete(r.backend);
    }
    KeyStatus::Configured {
        backend: c.backend,
        hint: c.hint.clone(),
    }
}
