//! unit/fs: secret stores (DESIGN 6.5; PLAN Task 13).

use std::collections::HashMap;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::sync::Mutex;

use ud_secrets::file::FileStore;
use ud_secrets::keyring::{KeyringApi, KeyringError, KeyringStore, NotBuilt};
use ud_secrets::memory::MemoryStore;
use ud_secrets::{
    KeyInputError, SecretBackend, SecretStore, SlotId, StoreError, normalize_key_input, store_for,
};
use zeroize::Zeroizing;

const KEY: &str = "sk-test-0123456789abcdefXYZ";

fn private_dir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

/// Whether `a` and `b` would redact the same key (keys have no equality).
fn same(a: &ud_secrets::ApiKey, plain: &str) -> bool {
    let clock = std::sync::Arc::new(ud_core::clock::SystemClock);
    let r = ud_core::redact::Redactor::new(clock);
    r.add(a.redaction_matcher());
    r.redact(plain) == ud_core::redact::REDACTED
}

#[test]
fn normalize_trims_newline() {
    let k = normalize_key_input(&format!("  {KEY}\n")).unwrap();
    assert!(same(&k, KEY));
    assert_eq!(k.hint(), Some("…fXYZ"));
    assert!(normalize_key_input("short12").is_err());
    assert_eq!(
        normalize_key_input("abc def123456").err(),
        Some(KeyInputError::BadCharacter)
    );
    assert_eq!(
        normalize_key_input("abc\u{7}def123456").err(),
        Some(KeyInputError::BadCharacter)
    );
    assert_eq!(
        normalize_key_input(&"k".repeat(513)).err(),
        Some(KeyInputError::TooLong)
    );
    assert!(normalize_key_input(&"k".repeat(512)).is_ok());
    // Under 20 characters: no hint.
    assert_eq!(normalize_key_input("abcdefgh12345").unwrap().hint(), None);
}

#[test]
fn file_store_0600_atomic() {
    let d = private_dir();
    let dir = d.path().join("secrets");
    let s = FileStore::create(&dir).unwrap();
    assert_eq!(std::fs::metadata(&dir).unwrap().mode() & 0o777, 0o700);
    let slot = SlotId::new().unwrap();
    s.put(&slot, &normalize_key_input(KEY).unwrap()).unwrap();
    let f = dir.join(slot.as_str());
    assert_eq!(std::fs::metadata(&f).unwrap().mode() & 0o777, 0o600);
    assert_eq!(std::fs::read_to_string(&f).unwrap(), KEY);
    // No temporary file is left behind.
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, [slot.as_str(), "store-id"]);
    let marker = dir.join("store-id");
    assert_eq!(std::fs::metadata(&marker).unwrap().mode() & 0o777, 0o600);
    assert_eq!(
        std::fs::read_to_string(&marker).unwrap(),
        s.store_id().as_str()
    );
    assert!(same(&s.get(&slot).unwrap(), KEY));
    // A slot is never overwritten.
    assert_eq!(
        s.put(&slot, &normalize_key_input("other-key-123456").unwrap()),
        Err(StoreError::Corrupt)
    );
    assert_eq!(std::fs::read_to_string(&f).unwrap(), KEY);
    s.delete(&slot).unwrap();
    assert_eq!(s.get(&slot).err(), Some(StoreError::NotFound));
    assert_eq!(s.delete(&slot), Err(StoreError::NotFound));
}

#[test]
fn file_store_refuses_group_readable() {
    let d = private_dir();
    let dir = d.path().join("secrets");
    let s = FileStore::create(&dir).unwrap();
    let slot = SlotId::new().unwrap();
    s.put(&slot, &normalize_key_input(KEY).unwrap()).unwrap();
    let f = dir.join(slot.as_str());
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o640)).unwrap();
    let e = s.get(&slot).err();
    assert_eq!(e, Some(StoreError::Denied));
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(s.get(&slot).is_ok());
    // A symlink in the slot's place is not followed.
    let other = SlotId::new().unwrap();
    std::os::unix::fs::symlink(&f, dir.join(other.as_str())).unwrap();
    assert_eq!(s.get(&other).err(), Some(StoreError::Denied));
    // A directory others can enter is refused.
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o750)).unwrap();
    assert_eq!(s.get(&slot).err(), Some(StoreError::Denied));
    assert!(FileStore::open(&dir).is_err());
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    // A file that is not a normalized key is corrupt.
    std::fs::write(&f, format!("{KEY}\n")).unwrap();
    assert_eq!(s.get(&slot).err(), Some(StoreError::Corrupt));
}

/// A keyring with entries, failing with `fail` when set.
#[derive(Default)]
struct FakeKeyring {
    entries: Mutex<HashMap<(String, String), String>>,
    fail: Mutex<Option<KeyringError>>,
}

impl KeyringApi for &FakeKeyring {
    fn add(&self, s: &str, u: &str, secret: &str) -> Result<(), KeyringError> {
        if let Some(e) = *self.fail.lock().unwrap() {
            return Err(e);
        }
        // Insert-if-absent under one lock, as the trait requires.
        match self.entries.lock().unwrap().entry((s.into(), u.into())) {
            std::collections::hash_map::Entry::Occupied(_) => Err(KeyringError::AlreadyExists),
            std::collections::hash_map::Entry::Vacant(v) => {
                v.insert(secret.into());
                Ok(())
            }
        }
    }
    fn get(&self, s: &str, u: &str) -> Result<Zeroizing<String>, KeyringError> {
        if let Some(e) = *self.fail.lock().unwrap() {
            return Err(e);
        }
        self.entries
            .lock()
            .unwrap()
            .get(&(s.into(), u.into()))
            .map(|v| Zeroizing::new(v.clone()))
            .ok_or(KeyringError::NoEntry)
    }
    fn delete(&self, s: &str, u: &str) -> Result<(), KeyringError> {
        if let Some(e) = *self.fail.lock().unwrap() {
            return Err(e);
        }
        self.entries
            .lock()
            .unwrap()
            .remove(&(s.into(), u.into()))
            .map(drop)
            .ok_or(KeyringError::NoEntry)
    }
}

#[test]
fn keyring_unavailable_not_notfound() {
    let fake = FakeKeyring::default();
    let s = KeyringStore::new(&fake, "update-desk");
    let slot = SlotId::new().unwrap();
    assert_eq!(s.get(&slot).err(), Some(StoreError::NotFound));
    s.put(&slot, &normalize_key_input(KEY).unwrap()).unwrap();
    assert!(same(&s.get(&slot).unwrap(), KEY));
    for (e, want) in [
        (KeyringError::PlatformFailure, StoreError::Unavailable),
        (KeyringError::NoStorageAccess, StoreError::Denied),
        (KeyringError::BadEncoding, StoreError::Corrupt),
        (KeyringError::Ambiguous, StoreError::Corrupt),
        (KeyringError::Other, StoreError::Io),
    ] {
        *fake.fail.lock().unwrap() = Some(e);
        assert_eq!(s.get(&slot).err(), Some(want), "{e:?}");
        assert_eq!(s.delete(&slot), Err(want), "{e:?}");
    }
    *fake.fail.lock().unwrap() = None;
    // A slot is never overwritten.
    assert_eq!(
        s.put(&slot, &normalize_key_input("other-key-123456").unwrap()),
        Err(StoreError::Corrupt)
    );
    // This build has no OS keyring: unavailable, never not found.
    let none = KeyringStore::new(NotBuilt, "update-desk");
    assert_eq!(none.get(&slot).err(), Some(StoreError::Unavailable));
    assert_eq!(
        none.put(&slot, &normalize_key_input(KEY).unwrap()),
        Err(StoreError::Unavailable)
    );
    assert_eq!(none.delete(&slot), Err(StoreError::Unavailable));
}

#[test]
fn no_silent_backend_switch() {
    let d = private_dir();
    let file = FileStore::create(&d.path().join("secrets")).unwrap();
    let memory = MemoryStore::new();
    let keyring = KeyringStore::new(NotBuilt, "update-desk");
    // Recorded as the keyring, which is unavailable: no other store is
    // offered in its place.
    let stores: [&dyn SecretStore; 3] = [&file, &memory, &keyring];
    let s = store_for(SecretBackend::Keyring, &stores).unwrap();
    assert_eq!(s.backend(), SecretBackend::Keyring);
    let slot = SlotId::new().unwrap();
    assert_eq!(
        s.put(&slot, &normalize_key_input(KEY).unwrap()),
        Err(StoreError::Unavailable)
    );
    assert_eq!(file.get(&slot).err(), Some(StoreError::NotFound));
    // A recorded backend this desk does not have is unavailable too.
    assert_eq!(
        store_for(SecretBackend::Keyring, &[&file as &dyn SecretStore]).err(),
        Some(StoreError::Unavailable)
    );
    // Choosing the private file is explicit.
    let s = store_for(SecretBackend::PrivateFile, &stores).unwrap();
    assert_eq!(s.backend(), SecretBackend::PrivateFile);
}

#[test]
fn slot_ids_are_strict() {
    let s = SlotId::new().unwrap();
    assert_eq!(SlotId::parse(s.as_str()), Some(s.clone()));
    for bad in [
        "cred-",
        "cred-ABCDEF0123456789abcdef0123456789",
        "../cred-00",
        "x",
    ] {
        assert!(SlotId::parse(bad).is_none(), "{bad}");
    }
}

/// Review P24-C6: a temporary copy left by a crash goes with its slot.
#[test]
fn delete_removes_leftover_temporary_copies() {
    use std::os::unix::fs::OpenOptionsExt;
    let d = private_dir();
    let dir = d.path().join("secrets");
    let s = FileStore::create(&dir).unwrap();
    let slot = SlotId::new().unwrap();
    // A crash after the temporary file was synced, before it was linked.
    let tmp = dir.join(format!(".tmp-{}-deadbeef", slot.as_str()));
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .unwrap();
    std::fs::write(&tmp, KEY).unwrap();
    // Another slot's temporary file is left alone.
    let other = SlotId::new().unwrap();
    let other_tmp = dir.join(format!(".tmp-{}-cafe", other.as_str()));
    std::fs::write(&other_tmp, KEY).unwrap();
    assert_eq!(s.delete(&slot), Ok(()));
    assert!(!tmp.exists());
    assert!(other_tmp.exists());
    assert_eq!(s.delete(&slot), Err(StoreError::NotFound));
    // A slot and its temporary copy together.
    s.put(&slot, &normalize_key_input(KEY).unwrap()).unwrap();
    std::fs::write(&tmp, KEY).unwrap();
    assert_eq!(s.delete(&slot), Ok(()));
    assert!(!tmp.exists() && !dir.join(slot.as_str()).exists());
}

/// Review P24-C5: a directory replaced by a symlink after opening is
/// refused, and nothing is written where it points.
#[test]
fn replaced_directory_is_refused() {
    let d = private_dir();
    let dir = d.path().join("secrets");
    let s = FileStore::create(&dir).unwrap();
    let elsewhere = d.path().join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    std::fs::set_permissions(&elsewhere, std::fs::Permissions::from_mode(0o777)).unwrap();
    std::fs::rename(&dir, d.path().join("moved")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &dir).unwrap();
    let slot = SlotId::new().unwrap();
    assert_eq!(
        s.put(&slot, &normalize_key_input(KEY).unwrap()),
        Err(StoreError::Denied)
    );
    assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
    assert_eq!(s.get(&slot).err(), Some(StoreError::Denied));
    // Even a private directory reached through a symlink is refused.
    std::fs::set_permissions(&elsewhere, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(
        s.put(&slot, &normalize_key_input(KEY).unwrap()),
        Err(StoreError::Denied)
    );
    assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
}

/// Review P24-C13: two concurrent puts of one slot: exactly one wins.
#[test]
fn keyring_put_is_insert_if_absent() {
    let fake = FakeKeyring::default();
    let slot = SlotId::new().unwrap();
    let barrier = std::sync::Barrier::new(2);
    let results: Vec<Result<(), StoreError>> = std::thread::scope(|sc| {
        let hs: Vec<_> = (0..2)
            .map(|n| {
                let (fake, slot, barrier) = (&fake, &slot, &barrier);
                sc.spawn(move || {
                    let s = KeyringStore::new(fake, "update-desk");
                    let key = normalize_key_input(&format!("{KEY}{n}")).unwrap();
                    barrier.wait();
                    s.put(slot, &key)
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(
        results.iter().filter(|r| r.is_ok()).count(),
        1,
        "{results:?}"
    );
    assert!(results.contains(&Err(StoreError::Corrupt)));
}

/// Review P25-C5: a missing store directory is unavailable, never a
/// missing key, so a journalled delete is not marked done.
#[test]
fn missing_directory_is_not_missing_key() {
    use ud_secrets::ops::{MemoryJournal, OpState, delete};
    let d = private_dir();
    let dir = d.path().join("secrets");
    let s = FileStore::create(&dir).unwrap();
    let slot = SlotId::new().unwrap();
    s.put(&slot, &normalize_key_input(KEY).unwrap()).unwrap();
    let moved = d.path().join("moved");
    std::fs::rename(&dir, &moved).unwrap();
    assert_eq!(s.get(&slot).err(), Some(StoreError::Unavailable));
    let journal = MemoryJournal::new();
    assert!(
        delete(
            &s,
            &journal,
            &ud_secrets::ops::SlotRef::new(&slot, &s),
            |_| { Ok::<(), String>(()) }
        )
        .is_err()
    );
    assert_eq!(journal.all()[0].state, OpState::Deleting);
    assert!(
        moved.join(slot.as_str()).exists(),
        "the key was not touched"
    );
    std::fs::rename(&moved, &dir).unwrap();
    assert!(s.get(&slot).is_ok());
}

/// Review P26-C4: `create` makes a store once; `open` only opens one, with
/// the identity it was made with.
#[test]
fn create_once_open_many() {
    let d = private_dir();
    let dir = d.path().join("secrets");
    assert_eq!(FileStore::open(&dir).err(), Some(StoreError::Unavailable));
    assert!(!dir.exists(), "open made nothing");
    let s = FileStore::create(&dir).unwrap();
    assert!(
        FileStore::create(&dir).is_err(),
        "an existing store is not made again"
    );
    let empty = d.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    assert!(
        FileStore::create(&empty).is_err(),
        "nor is an existing directory adopted"
    );
    assert_eq!(FileStore::open(&dir).unwrap().store_id(), s.store_id());
    // Another store has another identity.
    let other = FileStore::create(&d.path().join("other")).unwrap();
    assert_ne!(other.store_id(), s.store_id());
    // A marker that is not an identity is corrupt.
    std::fs::remove_file(dir.join("store-id")).unwrap();
    std::fs::write(dir.join("store-id"), "not an id").unwrap();
    std::fs::set_permissions(dir.join("store-id"), std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(FileStore::open(&dir).err(), Some(StoreError::Corrupt));
    assert_eq!(
        s.get(&SlotId::new().unwrap()).err(),
        Some(StoreError::Corrupt)
    );
}

/// A handle never works on a store made anew at its path.
#[test]
fn substituted_store_is_unavailable_to_a_live_handle() {
    let d = private_dir();
    let dir = d.path().join("secrets");
    let s = FileStore::create(&dir).unwrap();
    let slot = SlotId::new().unwrap();
    s.put(&slot, &normalize_key_input(KEY).unwrap()).unwrap();
    std::fs::rename(&dir, d.path().join("moved")).unwrap();
    let fresh = FileStore::create(&dir).unwrap();
    assert_eq!(s.get(&slot).err(), Some(StoreError::Unavailable));
    assert_eq!(s.delete(&slot), Err(StoreError::Unavailable));
    assert_eq!(
        s.put(&SlotId::new().unwrap(), &normalize_key_input(KEY).unwrap()),
        Err(StoreError::Unavailable)
    );
    assert_eq!(fresh.get(&slot).err(), Some(StoreError::NotFound));
    assert!(d.path().join("moved").join(slot.as_str()).exists());
}

/// Review P27-C3: a marker is exactly `store-` and 32 lowercase hex digits.
#[test]
fn malformed_markers_are_corrupt() {
    let d = private_dir();
    let dir = d.path().join("secrets");
    let s = FileStore::create(&dir).unwrap();
    let good = s.store_id().as_str().to_owned();
    let marker = dir.join("store-id");
    for bad in [
        "store-".to_owned(),
        "store-0".to_owned(),
        "store-not-hex".to_owned(),
        good.to_uppercase(),
        format!("{good}0"),
        format!("{good}\n"),
        good.replace("store-", "keyring:"),
    ] {
        std::fs::remove_file(&marker).unwrap();
        std::fs::write(&marker, &bad).unwrap();
        std::fs::set_permissions(&marker, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            FileStore::open(&dir).err(),
            Some(StoreError::Corrupt),
            "{bad:?}"
        );
    }
    std::fs::remove_file(&marker).unwrap();
    std::fs::write(&marker, &good).unwrap();
    std::fs::set_permissions(&marker, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(FileStore::open(&dir).unwrap().store_id(), s.store_id());
}

/// The plaintext of `key`, through its audited environment injection.
fn plain_of(key: &ud_secrets::ApiKey) -> String {
    let mut c = std::process::Command::new("true");
    key.inject_env(&mut c, &ud_secrets::EnvVarName::new("K").unwrap());
    c.get_envs()
        .find_map(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
        .unwrap()
}

/// PLAN Task 27 Part B: a request key is 32 random bytes as 64 lower-case
/// hex digits, without a hint; its HMAC is the root protocol's.
#[test]
fn request_keys_are_random_hex_without_a_hint() {
    use ud_root_proto::RequestMac;
    let a = ud_secrets::generate_request_key().unwrap();
    let b = ud_secrets::generate_request_key().unwrap();
    let (pa, pb) = (plain_of(&a), plain_of(&b));
    assert_ne!(pa, pb);
    for p in [&pa, &pb] {
        assert_eq!(p.len(), 64);
        assert!(
            p.bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        );
    }
    assert_eq!(a.hint(), None);
    let bytes = ud_root_proto::message::parse_hex32(pa.as_bytes()).unwrap();
    assert_eq!(
        a.request_mac(&[b"x"]),
        ud_root_proto::KeyBytes(bytes).request_mac(&[b"x"])
    );
    // A provider key is not a request key.
    assert_eq!(normalize_key_input(KEY).unwrap().request_mac(&[b"x"]), None);
    // PLAN Task 27 Part E: only a request key has install text.
    assert_eq!(
        a.request_key_text().as_deref().map(String::as_str),
        Some(pa.as_str())
    );
    assert!(
        normalize_key_input(KEY)
            .unwrap()
            .request_key_text()
            .is_none()
    );
}
