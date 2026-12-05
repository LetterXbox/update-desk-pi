//! The OS keyring store (DESIGN 6.5), over a small [`KeyringApi`], so the
//! error mapping is tested without a keyring. This build has no OS keyring
//! backend ([`NotBuilt`]): every call is *unavailable*, never *not found*,
//! and nothing falls back to another store.

use zeroize::Zeroizing;

use crate::{ApiKey, SecretBackend, SecretStore, SlotId, StoreError, StoreId};

/// What a keyring answers, as the `keyring` crate classifies it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyringError {
    /// No such entry.
    NoEntry,
    /// The keyring service is missing or failed.
    PlatformFailure,
    /// The keyring refused access (locked, or denied).
    NoStorageAccess,
    /// The stored value is not valid text.
    BadEncoding,
    /// More than one entry matched.
    Ambiguous,
    /// `add` found an entry already there.
    AlreadyExists,
    Other,
}

/// The calls the store needs from a keyring. `add` must be an atomic
/// insert-if-absent (for Secret Service, a create without replace): a slot
/// is never overwritten, even by two concurrent writers (review P24-C13).
pub trait KeyringApi: Send + Sync {
    fn add(&self, service: &str, user: &str, secret: &str) -> Result<(), KeyringError>;
    fn get(&self, service: &str, user: &str) -> Result<Zeroizing<String>, KeyringError>;
    fn delete(&self, service: &str, user: &str) -> Result<(), KeyringError>;
}

/// No OS keyring in this build.
pub struct NotBuilt;

impl KeyringApi for NotBuilt {
    fn add(&self, _: &str, _: &str, _: &str) -> Result<(), KeyringError> {
        Err(KeyringError::PlatformFailure)
    }
    fn get(&self, _: &str, _: &str) -> Result<Zeroizing<String>, KeyringError> {
        Err(KeyringError::PlatformFailure)
    }
    fn delete(&self, _: &str, _: &str) -> Result<(), KeyringError> {
        Err(KeyringError::PlatformFailure)
    }
}

fn map(e: KeyringError) -> StoreError {
    match e {
        KeyringError::NoEntry => StoreError::NotFound,
        KeyringError::PlatformFailure => StoreError::Unavailable,
        KeyringError::NoStorageAccess => StoreError::Denied,
        KeyringError::BadEncoding | KeyringError::Ambiguous | KeyringError::AlreadyExists => {
            StoreError::Corrupt
        }
        KeyringError::Other => StoreError::Io,
    }
}

pub struct KeyringStore<A: KeyringApi> {
    api: A,
    service: String,
}

impl<A: KeyringApi> KeyringStore<A> {
    /// Entries are `(service, slot)`.
    pub fn new(api: A, service: &str) -> KeyringStore<A> {
        KeyringStore {
            api,
            service: service.to_owned(),
        }
    }
}

impl<A: KeyringApi> SecretStore for KeyringStore<A> {
    fn backend(&self) -> SecretBackend {
        SecretBackend::Keyring
    }

    fn store_id(&self) -> StoreId {
        StoreId::named(format!("keyring:{}", self.service))
    }

    fn put(&self, slot: &SlotId, value: &ApiKey) -> Result<(), StoreError> {
        // Atomic insert-if-absent: a slot is never overwritten.
        self.api
            .add(&self.service, slot.as_str(), value.plain_for_store())
            .map_err(map)
    }

    fn get(&self, slot: &SlotId) -> Result<ApiKey, StoreError> {
        let plain = self.api.get(&self.service, slot.as_str()).map_err(map)?;
        let key = crate::normalize_key_input(&plain).map_err(|_| StoreError::Corrupt)?;
        if key.plain_for_store().len() != plain.len() {
            return Err(StoreError::Corrupt);
        }
        Ok(key)
    }

    fn delete(&self, slot: &SlotId) -> Result<(), StoreError> {
        self.api.delete(&self.service, slot.as_str()).map_err(map)
    }
}
