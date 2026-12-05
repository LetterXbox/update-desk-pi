//! Credential storage (DESIGN 6.5): API keys, the stores that hold them in
//! versioned slots, and the journal that keeps replace and delete truthful
//! across failures.
//!
//! An [`ApiKey`] has no `Debug`, `Display`, `Serialize` or accessor. Its
//! plaintext is reachable only through the audited functions listed in
//! DESIGN 6.5; `tests/expose_secret_callsites.rs` fails on any other
//! `expose_secret` call.

use std::fmt;

use secrecy::{ExposeSecret, SecretString};

pub mod file;
pub mod keyring;
pub mod memory;
pub mod ops;

pub use ud_core::redact::SecretMatcher;

/// A saved provider key. It cannot be printed or serialized
/// (`debug_and_serialize_absent`: the three examples below must not
/// compile; this one, using the same imports, must):
///
/// ```
/// let key = ud_secrets::normalize_key_input("sk-test-0123456789").unwrap();
/// let _ = (key.hint(), serde_json::to_string(&key.hint()));
/// ```
///
/// ```compile_fail
/// let key = ud_secrets::normalize_key_input("sk-test-0123456789").unwrap();
/// println!("{key:?}");
/// ```
///
/// ```compile_fail
/// let key = ud_secrets::normalize_key_input("sk-test-0123456789").unwrap();
/// println!("{key}");
/// ```
///
/// ```compile_fail
/// let key = ud_secrets::normalize_key_input("sk-test-0123456789").unwrap();
/// let _ = serde_json::to_string(&key);
/// ```
pub struct ApiKey {
    secret: SecretString,
    /// The masked hint (owner decision 3): the last four characters, for
    /// keys of 20 or more characters. Not secret; never used to match.
    hint: Option<String>,
}

/// Minimum hinted key length (DESIGN 6.5).
const HINT_MIN_CHARS: usize = 20;

impl ApiKey {
    /// Wraps plaintext that is already normalized. Crate-internal: keys come
    /// from [`normalize_key_input`] or a store's `get`.
    pub(crate) fn from_plain(plain: String) -> ApiKey {
        let chars = plain.chars().count();
        let hint = (chars >= HINT_MIN_CHARS).then(|| {
            let tail: String = plain.chars().skip(chars - 4).collect();
            format!("…{tail}")
        });
        ApiKey {
            secret: SecretString::from(plain),
            hint,
        }
    }

    /// The masked hint, `…7Q2f`, or `None` for keys shorter than 20
    /// characters.
    pub fn hint(&self) -> Option<&str> {
        self.hint.as_deref()
    }

    /// Audited: the matcher [`ud_core::redact::Redactor`] redacts this key
    /// with.
    pub fn redaction_matcher(&self) -> SecretMatcher {
        SecretMatcher::new(self.secret.expose_secret())
    }

    /// Audited: sets the provider variable on a child process only.
    pub fn inject_env(&self, cmd: &mut std::process::Command, var: &EnvVarName) {
        cmd.env(&var.0, self.secret.expose_secret());
    }

    /// Audited, crate-internal: the plaintext for a store to write.
    pub(crate) fn plain_for_store(&self) -> &str {
        self.secret.expose_secret()
    }

    /// Audited: a host's root wrapper request key as text, for that host's
    /// install bundle (DESIGN 14.4 §2; PLAN Task 27 Part E, the one place
    /// it is shown), when it is a request key (64 lower-case hex digits);
    /// `None` for any other key. The copy is wiped when dropped.
    pub fn request_key_text(&self) -> Option<zeroize::Zeroizing<String>> {
        let plain = self.secret.expose_secret();
        let hex = plain.len() == 64
            && plain
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        hex.then(|| zeroize::Zeroizing::new(plain.to_owned()))
    }
}

impl ud_root_proto::RequestMac for ApiKey {
    /// Audited: the root wrapper request HMAC under this key (DESIGN 14.4
    /// §2), when it is a request key (64 lower-case hex digits); `None` for
    /// any other key. The decoded bytes are wiped after use.
    fn request_mac(&self, parts: &[&[u8]]) -> Option<ud_root_proto::hmac::Mac> {
        let key = zeroize::Zeroizing::new(ud_root_proto::message::parse_hex32(
            self.secret.expose_secret().as_bytes(),
        )?);
        Some(ud_root_proto::hmac::hmac_sha256(&*key, parts))
    }
}

/// A new root wrapper request key for a host (DESIGN 14.4 §2): 32 bytes
/// from the operating system's CSPRNG, as 64 lower-case hex digits. It has
/// no hint, since it is never shown in part.
pub fn generate_request_key() -> Result<ApiKey, StoreError> {
    let mut bytes = zeroize::Zeroizing::new([0u8; 32]);
    getrandom::fill(&mut *bytes).map_err(|_| StoreError::Io)?;
    let mut hex = zeroize::Zeroizing::new(String::with_capacity(64));
    for b in bytes.iter() {
        hex.push(char::from(b"0123456789abcdef"[usize::from(b >> 4)]));
        hex.push(char::from(b"0123456789abcdef"[usize::from(b & 0x0f)]));
    }
    Ok(ApiKey {
        secret: SecretString::from(hex.as_str()),
        hint: None,
    })
}

/// An environment variable name a key may be injected as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvVarName(String);

impl EnvVarName {
    /// `[A-Z_][A-Z0-9_]*`, at most 64 characters.
    pub fn new(name: &str) -> Option<EnvVarName> {
        let b = name.as_bytes();
        let ok = !b.is_empty()
            && b.len() <= 64
            && (b[0].is_ascii_uppercase() || b[0] == b'_')
            && b.iter()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == b'_');
        ok.then(|| EnvVarName(name.to_owned()))
    }
}

/// Why typed key input was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KeyInputError {
    #[error("the key is shorter than 8 characters")]
    TooShort,
    #[error("the key is longer than 512 characters")]
    TooLong,
    #[error("the key contains spaces or control characters")]
    BadCharacter,
}

/// Normalizes a key as typed or pasted: surrounding whitespace (a pasted
/// newline) is trimmed; internal whitespace or control characters are
/// refused; 8 to 512 characters.
pub fn normalize_key_input(input: &str) -> Result<ApiKey, KeyInputError> {
    let trimmed = input.trim();
    if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(KeyInputError::BadCharacter);
    }
    match trimmed.chars().count() {
        n if n < 8 => Err(KeyInputError::TooShort),
        n if n > 512 => Err(KeyInputError::TooLong),
        _ => Ok(ApiKey::from_plain(trimmed.to_owned())),
    }
}

/// A versioned slot: `cred-` and 32 lowercase hex digits. A key is never
/// overwritten in place.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SlotId(String);

impl SlotId {
    /// A fresh random slot.
    pub fn new() -> Result<SlotId, StoreError> {
        let mut b = [0u8; 16];
        getrandom::fill(&mut b).map_err(|_| StoreError::Io)?;
        Ok(SlotId(format!(
            "cred-{}",
            b.iter().map(|x| format!("{x:02x}")).collect::<String>()
        )))
    }

    /// A slot name read back from storage.
    pub fn parse(s: &str) -> Option<SlotId> {
        let hex = s.strip_prefix("cred-")?;
        (hex.len() == 32
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
        .then(|| SlotId(s.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SlotId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One store instance: the private file store's `store-` and 32 hex digits
/// (its marker file), `keyring:<service>`, or a memory store's own. Every
/// journalled slot records it, so a substituted or newly created store is
/// never taken for the one the slot was written to (review P26-C4).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StoreId(String);

impl StoreId {
    /// A fresh random file store identity.
    pub(crate) fn random() -> Result<StoreId, StoreError> {
        let mut b = [0u8; 16];
        getrandom::fill(&mut b).map_err(|_| StoreError::Io)?;
        Ok(StoreId(format!(
            "store-{}",
            b.iter().map(|x| format!("{x:02x}")).collect::<String>()
        )))
    }

    pub(crate) fn named(s: String) -> StoreId {
        StoreId(s)
    }

    /// An identity read back from storage: up to 128 of `[A-Za-z0-9:._-]`.
    pub fn parse(s: &str) -> Option<StoreId> {
        (!s.is_empty()
            && s.len() <= 128
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b":._-".contains(&b)))
        .then(|| StoreId(s.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Where keys are kept. Chosen at the first save and recorded; never
/// switched silently.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SecretBackend {
    Keyring,
    PrivateFile,
    Memory,
}

impl SecretBackend {
    /// For status text: *Key missing from {backend}*.
    pub fn label(self) -> &'static str {
        match self {
            SecretBackend::Keyring => "the OS keyring",
            SecretBackend::PrivateFile => "the private key file",
            SecretBackend::Memory => "memory",
        }
    }
}

/// A store's answer. `NotFound` and `Unavailable` are never conflated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum StoreError {
    #[error("not found")]
    NotFound,
    #[error("unavailable")]
    Unavailable,
    #[error("access denied")]
    Denied,
    #[error("corrupt")]
    Corrupt,
    #[error("input/output error")]
    Io,
}

/// A store of keys in slots (DESIGN 6.5).
pub trait SecretStore: Send + Sync {
    fn backend(&self) -> SecretBackend;
    /// This instance; fixed for the life of the handle.
    fn store_id(&self) -> StoreId;
    fn put(&self, slot: &SlotId, value: &ApiKey) -> Result<(), StoreError>;
    fn get(&self, slot: &SlotId) -> Result<ApiKey, StoreError>;
    fn delete(&self, slot: &SlotId) -> Result<(), StoreError>;
}

/// The store for a recorded backend. There is no fallback: a recorded
/// keyring that is unavailable stays unavailable until the owner chooses
/// the private file and enters the key again (DESIGN 6.5).
pub fn store_for<'a>(
    recorded: SecretBackend,
    stores: &[&'a dyn SecretStore],
) -> Result<&'a dyn SecretStore, StoreError> {
    stores
        .iter()
        .find(|s| s.backend() == recorded)
        .copied()
        .ok_or(StoreError::Unavailable)
}
