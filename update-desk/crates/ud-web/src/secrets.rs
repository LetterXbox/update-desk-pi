//! The desk's key store and the redactor generations of saved keys
//! (DESIGN 6.5, 9.4; PLAN Task 14).
//!
//! The private file store is made once, on the first save that needs it:
//! `FileStore::create`, then its identity is recorded in the database
//! before any key is put in it. Afterwards it is only opened, and only if
//! its identity is the recorded one. A `secrets/` directory with no
//! recorded identity is never adopted: the store is unavailable until the
//! owner resolves it. A crash between creating the store and recording it
//! leaves exactly that state, holding no key.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use chrono::{DateTime, Utc};
use ud_core::redact::{GenId, KeyUse, Redactor};
use ud_secrets::file::FileStore;
use ud_secrets::ops::SlotRef;
use ud_secrets::{ApiKey, SecretBackend, SecretStore, SlotId, StoreError, StoreId};
use ud_store::Store;

/// Where keys are kept.
pub enum SecretHome {
    /// Key storage is not set up on this installation.
    None,
    /// The private file store in this directory (`<state>/secrets`).
    Dir(PathBuf),
    /// A given store (tests, or a desk that keeps keys in memory).
    Given(Arc<dyn SecretStore>),
}

/// Why the key store cannot be used.
#[derive(Debug, thiserror::Error)]
pub(crate) enum KeyStoreError {
    #[error("{0}")]
    Secret(StoreError),
    #[error("{0}")]
    Db(#[from] ud_store::StoreError),
}

/// A backend this desk cannot reach: every call is `Unavailable`, so a
/// journalled delete through it stays incomplete.
pub(crate) struct Absent(pub SecretBackend);

impl SecretStore for Absent {
    fn backend(&self) -> SecretBackend {
        self.0
    }
    fn store_id(&self) -> StoreId {
        StoreId::parse("absent").expect("static id")
    }
    fn put(&self, _: &SlotId, _: &ApiKey) -> Result<(), StoreError> {
        Err(StoreError::Unavailable)
    }
    fn get(&self, _: &SlotId) -> Result<ApiKey, StoreError> {
        Err(StoreError::Unavailable)
    }
    fn delete(&self, _: &SlotId) -> Result<(), StoreError> {
        Err(StoreError::Unavailable)
    }
}

pub(crate) struct KeyStore {
    home: SecretHome,
    open: Mutex<Option<Arc<dyn SecretStore>>>,
    /// Redactor generations of the keys this process knows, by slot.
    generations: Mutex<HashMap<SlotId, GenId>>,
    /// Held for every credential operation, so none is in flight while
    /// another runs (one process per state directory).
    ops: Mutex<()>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl KeyStore {
    pub(crate) fn new(home: SecretHome) -> KeyStore {
        KeyStore {
            home,
            open: Mutex::new(None),
            generations: Mutex::new(HashMap::new()),
            ops: Mutex::new(()),
        }
    }

    /// Serializes credential operations.
    pub(crate) fn exclusive(&self) -> MutexGuard<'_, ()> {
        lock(&self.ops)
    }

    /// The store, opened (or, with `create`, made) as described above.
    /// `None` when no store exists yet and `create` is false.
    pub(crate) fn get(
        &self,
        db: &Store,
        create: bool,
        now: DateTime<Utc>,
    ) -> Result<Option<Arc<dyn SecretStore>>, KeyStoreError> {
        let mut open = lock(&self.open);
        if let Some(s) = open.as_ref() {
            return Ok(Some(s.clone()));
        }
        let store: Arc<dyn SecretStore> = match &self.home {
            SecretHome::None if create => {
                return Err(KeyStoreError::Secret(StoreError::Unavailable));
            }
            SecretHome::None => return Ok(None),
            SecretHome::Given(s) => {
                match db.secret_store_id(s.backend())? {
                    Some(id) if id != s.store_id() => {
                        return Err(KeyStoreError::Secret(StoreError::Unavailable));
                    }
                    Some(_) => {}
                    None => db.record_secret_store(s.backend(), &s.store_id(), now)?,
                }
                s.clone()
            }
            SecretHome::Dir(dir) => match db.secret_store_id(SecretBackend::PrivateFile)? {
                Some(id) => {
                    let s = FileStore::open(dir).map_err(KeyStoreError::Secret)?;
                    if s.store_id() != id {
                        return Err(KeyStoreError::Secret(StoreError::Unavailable));
                    }
                    Arc::new(s)
                }
                // A directory this desk did not record is never adopted.
                None if std::fs::symlink_metadata(dir).is_ok() => {
                    return Err(KeyStoreError::Secret(StoreError::Unavailable));
                }
                None if !create => return Ok(None),
                None => {
                    let s = FileStore::create(dir).map_err(KeyStoreError::Secret)?;
                    db.record_secret_store(SecretBackend::PrivateFile, &s.store_id(), now)?;
                    Arc::new(s)
                }
            },
        };
        *open = Some(store.clone());
        Ok(Some(store))
    }

    /// The store a recorded slot is in, or an [`Absent`] one.
    pub(crate) fn for_slot(
        &self,
        db: &Store,
        slot: &SlotRef,
        now: DateTime<Utc>,
    ) -> Arc<dyn SecretStore> {
        match self.get(db, false, now) {
            Ok(Some(s)) if s.backend() == slot.backend => s,
            _ => Arc::new(Absent(slot.backend)),
        }
    }

    /// Starts redacting `key` before it is stored anywhere.
    pub(crate) fn watch(&self, redactor: &Redactor, key: &ApiKey) -> GenId {
        redactor.add(key.redaction_matcher())
    }

    /// `slot` may hold the key watched as `generation`: they stay together
    /// until no revision or unfinished op names the slot, even if the slot
    /// reads as missing (a failed write can leave a temporary copy) or the
    /// list of slots cannot be read for a while (review P32-C1, C2, C7).
    pub(crate) fn adopt(&self, redactor: &Redactor, slot: &SlotId, generation: GenId) {
        let mut generations = lock(&self.generations);
        if generations.contains_key(slot) {
            redactor.retire(generation);
        } else {
            generations.insert(slot.clone(), generation);
        }
    }

    /// Makes the redactor's generations match the slots a store may still
    /// hold: the current revision's and every unfinished op's (review
    /// P31-C3, C5, C7). A slot no longer named retires its generation (the
    /// key stays redacted for the minimum time); a named slot without one
    /// is read and its key added. Returns how many named slots hold a key
    /// this process does not know: unreadable ones, and an unfinished
    /// write's slot that reads as missing (a temporary copy may remain)
    /// (review P33-C2). While any is unresolved, no new settings text is
    /// saved. Hosts' retired request keys (review P410) are kept too, each
    /// for as long as it can be read; one that cannot is left out without
    /// counting as unresolved, so a detached store never blocks a save.
    /// Call with the operations lock held.
    pub(crate) fn sync(&self, db: &Store, redactor: &Redactor, now: DateTime<Utc>) -> usize {
        // Without the lists nothing retires, and nothing counts as known.
        let Ok(needed) = db.credential_slots_in_use() else {
            return 1;
        };
        let Ok(unfinished) = ud_secrets::ops::Journal::unfinished(&db.credential_journal()) else {
            return 1;
        };
        let Ok(retired) = db.retired_request_key_slots() else {
            return 1;
        };
        let writing: Vec<&SlotId> = unfinished
            .iter()
            .filter(|o| o.state == ud_secrets::ops::OpState::Writing)
            .filter_map(|o| o.new_slot.as_ref().map(|r| &r.slot))
            .collect();
        let mut generations = lock(&self.generations);
        let gone: Vec<SlotId> = generations
            .keys()
            .filter(|s| !needed.iter().chain(&retired).any(|r| &r.slot == *s))
            .cloned()
            .collect();
        for s in gone {
            if let Some(g) = generations.remove(&s) {
                redactor.retire(g);
            }
        }
        let mut unreadable = 0;
        for r in &needed {
            if generations.contains_key(&r.slot) {
                continue;
            }
            let store = self.for_slot(db, r, now);
            let read = if r.is_in(&*store) {
                store.get(&r.slot)
            } else {
                Err(StoreError::Unavailable)
            };
            match read {
                Ok(key) => {
                    generations.insert(r.slot.clone(), self.watch(redactor, &key));
                }
                Err(StoreError::NotFound) if !writing.contains(&&r.slot) => {}
                Err(_) => unreadable += 1,
            }
        }
        for r in &retired {
            if generations.contains_key(&r.slot) {
                continue;
            }
            let store = self.for_slot(db, r, now);
            if r.is_in(&*store)
                && let Ok(key) = store.get(&r.slot)
            {
                generations.insert(r.slot.clone(), self.watch(redactor, &key));
            }
        }
        unreadable
    }

    /// A guard keeping the key in `slot` redacted, retired or not, while
    /// it is held (DESIGN 9.4): `None` if this process does not know the
    /// key.
    pub(crate) fn key_use(&self, redactor: &Redactor, slot: &SlotId) -> Option<KeyUse> {
        let generation = *lock(&self.generations).get(slot)?;
        redactor.key_use(generation)
    }

    /// A key read from `slot` (by a status probe, say) is known from now
    /// on, if it was not already (review P33-C2).
    pub(crate) fn learn(&self, redactor: &Redactor, slot: &SlotId, key: &ApiKey) {
        let mut generations = lock(&self.generations);
        if !generations.contains_key(slot) {
            generations.insert(slot.clone(), self.watch(redactor, key));
        }
    }
}

/// A store that remembers which slot it was asked to write, so the key's
/// generation can follow exactly that slot whatever happens next.
pub(crate) struct Recording<'a> {
    pub inner: &'a dyn SecretStore,
    pub put_slot: Mutex<Option<SlotId>>,
}

impl SecretStore for Recording<'_> {
    fn backend(&self) -> SecretBackend {
        self.inner.backend()
    }
    fn store_id(&self) -> StoreId {
        self.inner.store_id()
    }
    fn put(&self, slot: &SlotId, value: &ApiKey) -> Result<(), StoreError> {
        *lock(&self.put_slot) = Some(slot.clone());
        self.inner.put(slot, value)
    }
    fn get(&self, slot: &SlotId) -> Result<ApiKey, StoreError> {
        self.inner.get(slot)
    }
    fn delete(&self, slot: &SlotId) -> Result<(), StoreError> {
        self.inner.delete(slot)
    }
}

/// Why catalog text was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CatalogTextError {
    #[error("The catalog text must not contain an API key")]
    HoldsKey,
    #[error(
        "A saved key cannot be read right now, so new catalog text cannot be checked against it. Restore access to the key store or use Retry in Settings, then try again."
    )]
    Unresolved,
}

/// Where text is shown, and the text: every string value of the catalog's
/// documents (`host:<id>:v:<path>`, `record:<id>:v:<path>`) and every text a
/// page builds from catalog values alone ([`crate::view::catalog_texts`]).
/// Table keys are not values: the catalog parser refuses any key that is
/// not a fixed schema label or a value checked elsewhere (review P35-C4).
/// Array elements that are tables with an `id` are labelled by it, so
/// removing one leaves the others where they were; a list of strings is one
/// place.
fn catalog_slots(cat: &ud_core::catalog::Catalog) -> std::collections::BTreeMap<String, String> {
    fn walk(path: &str, v: &toml::Value, out: &mut Vec<(String, String)>) {
        match v {
            toml::Value::String(s) => out.push((path.to_owned(), s.clone())),
            // A list of strings is one place: removing or reordering
            // entries moves nothing (review P37).
            toml::Value::Array(a) if a.iter().all(toml::Value::is_str) => out.push((
                path.to_owned(),
                a.iter()
                    .filter_map(toml::Value::as_str)
                    .collect::<Vec<_>>()
                    .join("\n"),
            )),
            toml::Value::Array(a) => {
                for (i, x) in a.iter().enumerate() {
                    let label = x
                        .get("id")
                        .and_then(toml::Value::as_str)
                        .map_or_else(|| i.to_string(), |id| format!("id={id}"));
                    walk(&format!("{path}[{label}]"), x, out);
                }
            }
            toml::Value::Table(t) => {
                for (k, x) in t {
                    walk(&format!("{path}.{k}"), x, out);
                }
            }
            _ => {}
        }
    }
    let src = cat.to_sources();
    let mut all = Vec::new();
    let hosts = src.hosts.parse::<toml::Table>().unwrap_or_default();
    if let Some(toml::Value::Array(hs)) = hosts.get("host") {
        for (i, h) in hs.iter().enumerate() {
            let id = h
                .get("id")
                .and_then(toml::Value::as_str)
                .map_or_else(|| i.to_string(), str::to_owned);
            walk(&format!("host:{id}:v"), h, &mut all);
        }
    }
    for (i, doc) in src.records.iter().enumerate() {
        let t = toml::Value::Table(doc.parse::<toml::Table>().unwrap_or_default());
        let id = t
            .get("id")
            .and_then(toml::Value::as_str)
            .map_or_else(|| i.to_string(), str::to_owned);
        walk(&format!("record:{id}:v"), &t, &mut all);
    }
    all.extend(crate::view::catalog_texts(cat));
    let mut out = std::collections::BTreeMap::new();
    for (label, text) in all {
        let mut l = label.clone();
        let mut n = 1;
        while out.contains_key(&l) {
            n += 1;
            l = format!("{label}#{n}");
        }
        out.insert(l, text);
    }
    out
}

/// Refuses a catalog revision after which some text shows more saved-key
/// text than before at the same place, or that changes any text while a
/// saved key is unresolved (reviews P34-C1, P35-C2, P36-C2, C3). Both
/// catalogs are the parsed, canonical ones, as stored and shown. Text
/// saved before a matching key keeps working where it is.
pub(crate) fn check_catalog_text(
    redactor: &Redactor,
    unresolved: usize,
    before: Option<&ud_core::catalog::Catalog>,
    after: &ud_core::catalog::Catalog,
) -> Result<(), CatalogTextError> {
    let old = before.map(catalog_slots).unwrap_or_default();
    let new = catalog_slots(after);
    let changed: Vec<(&String, &String)> = new
        .iter()
        .filter(|(k, v)| old.get(*k) != Some(*v))
        .collect();
    if changed.is_empty() {
        return Ok(());
    }
    if unresolved > 0 {
        return Err(CatalogTextError::Unresolved);
    }
    // A key hidden by `{:?}` quoting in an argv list counts too.
    // Too many matches to count is more than any count (review P39-C1).
    let shows = |t: &str| {
        let n = |t: &str| redactor.count_keys(t).unwrap_or(usize::MAX);
        n(t).max(n(&crate::errors::debug_unescaped(t)))
    };
    for (k, v) in changed {
        if shows(v) > old.get(k).map_or(0, |o| shows(o)) {
            return Err(CatalogTextError::HoldsKey);
        }
    }
    Ok(())
}

/// The same check for `update-desk import-catalog`, with the keys the
/// desk's store holds (review P35-C3). Run while no server holds the state
/// directory (the store's instance lock ensures that).
pub fn check_catalog_import(
    db: &Store,
    secrets_dir: &std::path::Path,
    clock: Arc<dyn ud_core::clock::Clock>,
    catalog: &ud_core::catalog::Catalog,
) -> Result<(), String> {
    let redactor = Redactor::new(clock.clone());
    let keys = KeyStore::new(SecretHome::Dir(secrets_dir.to_owned()));
    let unresolved = {
        let _ops = keys.exclusive();
        keys.sync(db, &redactor, clock.now_utc())
    };
    let before = db
        .current_catalog()
        .map_err(|e| e.to_string())?
        .map(|(_, c)| c);
    check_catalog_text(&redactor, unresolved, before.as_ref(), catalog).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::{CatalogTextError, check_catalog_text};
    use std::sync::Arc;
    use ud_core::catalog::{Catalog, CatalogSources};
    use ud_core::redact::{Redactor, SecretMatcher};

    fn examples() -> CatalogSources {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/catalog-v1");
        let mut records: Vec<String> = std::fs::read_dir(dir.join("records"))
            .unwrap()
            .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
            .collect();
        records.sort();
        CatalogSources {
            hosts: std::fs::read_to_string(dir.join("hosts.toml")).unwrap(),
            records,
        }
    }

    fn parse(src: &CatalogSources) -> Catalog {
        Catalog::from_sources(src, &ud_core::templates::ProbeRegistry::builtin()).unwrap()
    }

    fn redactor(keys: &[&str]) -> Redactor {
        let r = Redactor::new(Arc::new(ud_core::clock::TestClock::new(chrono::Utc::now())));
        for k in keys {
            r.add(SecretMatcher::new(k));
        }
        r
    }

    fn with_host(src: &CatalogSources, host: &str) -> CatalogSources {
        let mut out = src.clone();
        out.hosts.push_str(host);
        out
    }

    /// Review P35-C4: schema names are not values. Adding a host and
    /// renaming another is fine with keys that are schema words. (Page
    /// labels inside built texts, such as `pointer=` in a probe's text,
    /// count where that text is new.)
    #[test]
    fn schema_names_are_not_catalog_values() {
        let r = redactor(&[
            "transport",
            "identity",
            "installed",
            "upstream",
            "template",
            "pointer",
        ]);
        let src = examples();
        let cat = parse(&src);
        let mut plain = with_host(
            &src,
            "\n[[host]]\nid = \"plain-new\"\nname = \"Plain new\"\ntransport = \"local\"\n",
        );
        plain.hosts = plain.hosts.replacen("name = \"", "name = \"Renamed ", 1);
        let plain = parse(&plain);
        assert_eq!(check_catalog_text(&r, 0, Some(&cat), &plain), Ok(()));
        let mut bad = src.clone();
        bad.hosts = bad.hosts.replacen("name = \"", "name = \"upstream ", 1);
        assert_eq!(
            check_catalog_text(&r, 0, Some(&cat), &parse(&bad)),
            Err(CatalogTextError::HoldsKey)
        );
        // Unresolved keys block only changed text.
        assert_eq!(check_catalog_text(&r, 1, Some(&cat), &parse(&src)), Ok(()));
        assert_eq!(
            check_catalog_text(&r, 1, Some(&cat), &plain),
            Err(CatalogTextError::Unresolved)
        );
    }

    /// The stored form is stable, so an unchanged catalog changes no text.
    #[test]
    fn canonical_form_is_a_fixed_point() {
        let once = parse(&examples()).to_sources();
        assert_eq!(parse(&once).to_sources(), once);
    }

    /// Review P39-C1: text with too many matches to count is refused.
    #[test]
    fn uncountable_text_is_refused() {
        let keys: Vec<String> = (8..=64).map(|n| "a".repeat(n)).collect();
        let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
        let r = redactor(&keys);
        let src = examples();
        let before = parse(&src);
        let mut after = src.clone();
        let note = "Upgrade guide asks to re-run `example login` after a major release.";
        let i = after.records.iter().position(|d| d.contains(note)).unwrap();
        after.records[i] = after.records[i].replace(note, &"a".repeat(3000));
        assert_eq!(
            check_catalog_text(&r, 0, Some(&before), &parse(&after)),
            Err(CatalogTextError::HoldsKey)
        );
    }

    /// Review P36-C2: the parsed form is checked, after normalization.
    #[test]
    fn normalized_values_are_checked() {
        let r = redactor(&["syntheticnormalizedsecret42"]);
        let src = examples();
        let before = parse(&src);
        let mut after = src.clone();
        let i = after
            .records
            .iter()
            .position(|d| d.contains("adapter = \"http_json\""))
            .expect("an http_json record");
        let url = after.records[i]
            .lines()
            .find(|l| l.starts_with("url = "))
            .unwrap()
            .to_owned();
        after.records[i] = after.records[i].replace(
            &url,
            "url = \"https://SYNTHETICNORMALIZEDSECRET42.example/version\"",
        );
        assert_eq!(
            check_catalog_text(&r, 0, Some(&before), &parse(&after)),
            Err(CatalogTextError::HoldsKey)
        );
    }

    /// Review P36-C3: text pages build from several values is checked.
    #[test]
    fn composed_texts_are_checked() {
        let src = examples();
        let before = parse(&src);
        // Monitoring and Review join user and host.
        let r = redactor(&["synthetic@split.example"]);
        let split = with_host(
            &src,
            "\n[[host]]\nid = \"split-host\"\nname = \"Split host\"\ntransport = \"ssh\"\nuser = \"synthetic\"\nhost = \"split.example\"\nport = 22\n",
        );
        assert_eq!(
            check_catalog_text(&r, 0, Some(&before), &parse(&split)),
            Err(CatalogTextError::HoldsKey)
        );
        // Monitoring shows an argv list as `["a", "b"]`.
        let r = redactor(&["synthA\", \"synthB"]);
        let mut custom = src.clone();
        custom.records.push(
            "id = \"argv-join\"\nname = \"Argv join\"\nkind = \"app\"\nhost = \"demo-local\"\n\n[installed]\ntemplate = \"custom_command\"\nargv = [\"synthA\", \"synthB\"]\ncustom_command_trusted_by = \"owner\"\ncustom_command_trusted_at = \"2000-01-01T00:00:00Z\"\n".into(),
        );
        assert_eq!(
            check_catalog_text(&r, 0, Some(&before), &parse(&custom)),
            Err(CatalogTextError::HoldsKey)
        );
    }

    /// Review P37-C2: a record shows its host's texts (the custom-command
    /// warning ends the host name with a full stop), so adding a record
    /// on a host adds those places.
    #[test]
    fn host_texts_count_at_each_record() {
        let r = redactor(&["syntheticwarning.example."]);
        let src = with_host(
            &examples(),
            "\n[[host]]\nid = \"warn-host\"\nname = \"Warn host\"\ntransport = \"ssh\"\nuser = \"deploy\"\nhost = \"syntheticwarning.example\"\nport = 22\n",
        );
        let before = parse(&src);
        let mut after = src.clone();
        after.records.push(
            "id = \"on-warn\"\nname = \"On warn\"\nkind = \"app\"\nhost = \"warn-host\"\n".into(),
        );
        assert_eq!(
            check_catalog_text(&r, 0, Some(&before), &parse(&after)),
            Err(CatalogTextError::HoldsKey)
        );
        // Moving an existing record onto that host too.
        let mut moved = src.clone();
        let i = moved
            .records
            .iter()
            .position(|d| d.contains("host = \"demo-local\""))
            .unwrap();
        moved.records[i] =
            moved.records[i].replace("host = \"demo-local\"", "host = \"warn-host\"");
        assert_eq!(
            check_catalog_text(&r, 0, Some(&before), &parse(&moved)),
            Err(CatalogTextError::HoldsKey)
        );
    }

    /// Review P38-C2: Review lists a record's coordination-group peers, so
    /// joining a group, or another record joining it, adds those places.
    #[test]
    fn coordination_members_count_at_each_record() {
        let r = redactor(&["synthetic-peer42"]);
        let mut src = examples();
        src.records.push(
            "id = \"synthetic-peer42\"\nname = \"Peer\"\nkind = \"app\"\nhost = \"demo-local\"\ncoordination_group = \"plain-group\"\n".into(),
        );
        src.records.push(
            "id = \"plain\"\nname = \"Plain\"\nkind = \"app\"\nhost = \"demo-local\"\n".into(),
        );
        let before = parse(&src);
        let mut joined = src.clone();
        let n = joined.records.len();
        joined.records[n - 1].push_str("coordination_group = \"plain-group\"\n");
        assert_eq!(
            check_catalog_text(&r, 0, Some(&before), &parse(&joined)),
            Err(CatalogTextError::HoldsKey)
        );
        // The peer joining the group of a record already in one.
        let mut other = src.clone();
        other.records[n - 1].push_str("coordination_group = \"other-group\"\n");
        let before = parse(&other);
        let mut moved = other.clone();
        moved.records[n - 2] = moved.records[n - 2].replace("plain-group", "other-group");
        assert_eq!(
            check_catalog_text(&r, 0, Some(&before), &parse(&moved)),
            Err(CatalogTextError::HoldsKey)
        );
    }

    /// Review P38-C3: each custom step shows its host's execution context,
    /// so adding a step to an existing record adds that place.
    #[test]
    fn step_contexts_count_at_each_step() {
        let r = redactor(&["demo-local"]);
        let src = examples();
        let before = parse(&src);
        let ctx = before.trust_context("demo-local").unwrap();
        let trust = format!(
            "custom_command_trusted_by = \"owner\"\ncustom_command_trusted_at = \"2026-10-26T10:00:00Z\"\ncustom_command_trusted_for = \"{ctx}\"\n"
        );
        let mut after = src.clone();
        let i = after
            .records
            .iter()
            .position(|d| d.contains("id = \"example-cli-plugin\""))
            .unwrap();
        after.records[i].push_str(&format!(
            "\n[[update_plan.custom_steps]]\nid = \"plugin-update\"\nargv = [\"example-cli\", \"plugins\", \"update\", \"cli-plugin\"]\n{trust}"
        ));
        assert_eq!(
            check_catalog_text(&r, 0, Some(&before), &parse(&after)),
            Err(CatalogTextError::HoldsKey)
        );
    }

    /// An argv list as Monitoring shows it (`{:?}`) is also checked with
    /// the quoting undone: a key with U+200B across two entries.
    #[test]
    fn debug_quoted_argv_is_checked() {
        let r = redactor(&["synthA\u{200b}\", \"synthB"]);
        let src = examples();
        let before = parse(&src);
        let mut after = src.clone();
        after.records.push(
            "id = \"argv-zw\"\nname = \"Argv zw\"\nkind = \"app\"\nhost = \"demo-local\"\n\n[installed]\ntemplate = \"custom_command\"\nargv = [\"synthA\u{200b}\", \"synthB\"]\ncustom_command_trusted_by = \"owner\"\ncustom_command_trusted_at = \"2000-01-01T00:00:00Z\"\n".into(),
        );
        assert_eq!(
            check_catalog_text(&r, 0, Some(&before), &parse(&after)),
            Err(CatalogTextError::HoldsKey)
        );
    }

    /// A list of strings is one place: removing an entry before a matching
    /// one moves nothing.
    #[test]
    fn string_lists_are_one_place() {
        let r = redactor(&["syntheticDocsKey42"]);
        let mut src = examples();
        let i = src
            .records
            .iter()
            .position(|d| d.contains("docs = ["))
            .unwrap();
        src.records[i] = src.records[i].replace(
            "docs = [\"",
            "docs = [\"https://example.invalid/first\", \"https://example.invalid/syntheticDocsKey42\", \"",
        );
        let before = parse(&src);
        let mut after = src.clone();
        after.records[i] = after.records[i].replace("\"https://example.invalid/first\", ", "");
        assert_eq!(
            check_catalog_text(&r, 0, Some(&before), &parse(&after)),
            Ok(())
        );
    }

    /// The record editor's JSON joins fields: `"host":"…","id":"…"`.
    #[test]
    fn editor_json_is_checked() {
        let src = examples();
        let before = parse(&src);
        let r = redactor(&["demo-local\",\"id\":\"edit-join"]);
        let mut after = src.clone();
        after.records.push(
            "id = \"edit-join\"\nname = \"Edit join\"\nkind = \"app\"\nhost = \"demo-local\"\n"
                .into(),
        );
        assert_eq!(
            check_catalog_text(&r, 0, Some(&before), &parse(&after)),
            Err(CatalogTextError::HoldsKey)
        );
    }

    /// Text saved before a matching key stays where it is: removing another
    /// host or editing another field of the same host is not refused.
    #[test]
    fn existing_text_keeps_its_place() {
        let r = redactor(&["syntheticKeepPlace42", "PrefixsyntheticKeepPlace42"]);
        let two = with_host(
            &examples(),
            "\n[[host]]\nid = \"first\"\nname = \"First\"\ntransport = \"local\"\n\n[[host]]\nid = \"second\"\nname = \"Second syntheticKeepPlace42\"\ntransport = \"local\"\n",
        );
        let before = parse(&two);
        let mut removed = two.clone();
        removed.hosts = removed.hosts.replace(
            "\n[[host]]\nid = \"first\"\nname = \"First\"\ntransport = \"local\"\n",
            "",
        );
        let removed = parse(&removed);
        assert!(removed.host("first").is_none());
        assert_eq!(check_catalog_text(&r, 0, Some(&before), &removed), Ok(()));
        // Editing around it keeps it where it is.
        let mut around = two.clone();
        around.hosts = around.hosts.replace(
            "Second syntheticKeepPlace42",
            "Second host syntheticKeepPlace42",
        );
        assert_eq!(
            check_catalog_text(&r, 0, Some(&before), &parse(&around)),
            Ok(())
        );
        // Next to it is another occurrence (review P37-C1).
        let mut adjacent = two.clone();
        adjacent.hosts = adjacent.hosts.replace(
            "Second syntheticKeepPlace42",
            "Second syntheticKeepPlace42syntheticKeepPlace42",
        );
        assert_eq!(
            check_catalog_text(&r, 0, Some(&before), &parse(&adjacent)),
            Err(CatalogTextError::HoldsKey)
        );
        // A newer key around the older one is another occurrence (review
        // P38-C1).
        let mut nested = two.clone();
        nested.hosts = nested.hosts.replace(
            "Second syntheticKeepPlace42",
            "Second PrefixsyntheticKeepPlace42",
        );
        assert_eq!(
            check_catalog_text(&r, 0, Some(&before), &parse(&nested)),
            Err(CatalogTextError::HoldsKey)
        );
        // Another occurrence at the same place is new.
        let mut twice = two.clone();
        twice.hosts = twice.hosts.replace(
            "Second syntheticKeepPlace42",
            "Second syntheticKeepPlace42 syntheticKeepPlace42",
        );
        assert_eq!(
            check_catalog_text(&r, 0, Some(&before), &parse(&twice)),
            Err(CatalogTextError::HoldsKey)
        );
        // Moving it to another host is new there.
        let mut moved = two.clone();
        moved.hosts = moved
            .hosts
            .replace("Second syntheticKeepPlace42", "Second")
            .replace("name = \"First\"", "name = \"First syntheticKeepPlace42\"");
        assert_eq!(
            check_catalog_text(&r, 0, Some(&before), &parse(&moved)),
            Err(CatalogTextError::HoldsKey)
        );
    }
}
