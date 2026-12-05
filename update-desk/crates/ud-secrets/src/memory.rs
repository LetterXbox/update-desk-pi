//! An in-memory store, for tests and for a desk that keeps no key across
//! restarts.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use zeroize::Zeroizing;

use crate::{ApiKey, SecretBackend, SecretStore, SlotId, StoreError, StoreId};

pub struct MemoryStore {
    id: StoreId,
    slots: Mutex<HashMap<SlotId, Zeroizing<String>>>,
}

impl Default for MemoryStore {
    fn default() -> MemoryStore {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        MemoryStore {
            id: StoreId::named(format!(
                "memory-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            )),
            slots: Mutex::default(),
        }
    }
}

impl MemoryStore {
    pub fn new() -> MemoryStore {
        MemoryStore::default()
    }

    /// Whether `slot` holds a key (for tests).
    pub fn contains(&self, slot: &SlotId) -> bool {
        self.lock().contains_key(slot)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<SlotId, Zeroizing<String>>> {
        self.slots.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl SecretStore for MemoryStore {
    fn backend(&self) -> SecretBackend {
        SecretBackend::Memory
    }

    fn store_id(&self) -> StoreId {
        self.id.clone()
    }

    fn put(&self, slot: &SlotId, value: &ApiKey) -> Result<(), StoreError> {
        let mut slots = self.lock();
        if slots.contains_key(slot) {
            return Err(StoreError::Corrupt);
        }
        slots.insert(
            slot.clone(),
            Zeroizing::new(value.plain_for_store().to_owned()),
        );
        Ok(())
    }

    fn get(&self, slot: &SlotId) -> Result<ApiKey, StoreError> {
        self.lock()
            .get(slot)
            .map(|s| ApiKey::from_plain(s.as_str().to_owned()))
            .ok_or(StoreError::NotFound)
    }

    fn delete(&self, slot: &SlotId) -> Result<(), StoreError> {
        self.lock()
            .remove(slot)
            .map(drop)
            .ok_or(StoreError::NotFound)
    }
}
