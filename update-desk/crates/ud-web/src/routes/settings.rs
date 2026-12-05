//! Settings → Assistant (DESIGN 6.1–6.6, 6.8; PLAN Task 14).
//!
//! Every change is one configuration revision saved by compare-and-set on
//! `expected_rev`. A key is saved, replaced or deleted through the
//! credential journal, so no revision pairs new settings with a missing key
//! or a new key with old settings, and a refused save leaves no key behind.
//! No response can carry the key: the status view has no field for it.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use ud_assistant::providers::{Provider, catalog, destination, key_input_refusal, valid_model};
use ud_secrets::ops::{self, Journal, KeyStatus, OpError, OpState};
use ud_secrets::{ApiKey, SecretBackend, normalize_key_input};
use ud_store::{Actor, ConfigFields, ConfigRevision, KeyChange, OpMove, StoreError};
use zeroize::Zeroize;

use crate::body::SecretJson;
use crate::errors::WebError;
use crate::secrets::{KeyStoreError, Recording};
use crate::view::{SettingsView, chrome, settings_assistant};
use crate::{AppState, OwnerSession, RecentAuth};

const STALE: &str = "Settings changed in another tab; reload";

pub(crate) enum SettingsError {
    Invalid(String),
    Stale(i64),
    /// The destination changes while a key is saved: use it or detach it.
    NeedsAnswer,
    Reauth,
    Unavailable(String),
    /// 409 with this text.
    Conflict(&'static str),
    Web(WebError),
}

impl From<WebError> for SettingsError {
    fn from(e: WebError) -> Self {
        SettingsError::Web(e)
    }
}

impl From<StoreError> for SettingsError {
    fn from(e: StoreError) -> Self {
        match e {
            StoreError::Conflict { current, .. } => SettingsError::Stale(current),
            e => SettingsError::Web(e.into()),
        }
    }
}

impl From<KeyStoreError> for SettingsError {
    fn from(e: KeyStoreError) -> Self {
        match e {
            KeyStoreError::Secret(e) => {
                SettingsError::Unavailable(format!("The key store cannot be used: {e}"))
            }
            KeyStoreError::Db(e) => e.into(),
        }
    }
}

impl IntoResponse for SettingsError {
    fn into_response(self) -> Response {
        let body = |s: StatusCode, v: Value| (s, Json(v)).into_response();
        match self {
            SettingsError::Invalid(m) => {
                body(StatusCode::UNPROCESSABLE_ENTITY, json!({ "error": m }))
            }
            SettingsError::Stale(current) => body(
                StatusCode::CONFLICT,
                json!({ "error": STALE, "current_rev": current }),
            ),
            SettingsError::NeedsAnswer => body(
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({
                    "error": "This changes where the saved key would be sent. Use the saved key with the new destination, or detach it.",
                    "needs": "key_on_destination_change",
                }),
            ),
            SettingsError::Reauth => (
                StatusCode::FORBIDDEN,
                "Enter your password again to continue",
            )
                .into_response(),
            SettingsError::Unavailable(m) => {
                body(StatusCode::SERVICE_UNAVAILABLE, json!({ "error": m }))
            }
            SettingsError::Conflict(m) => body(StatusCode::CONFLICT, json!({ "error": m })),
            SettingsError::Web(e) => e.into_response(),
        }
    }
}

type Result<T> = std::result::Result<T, SettingsError>;

/// The key status as a response shows it. Its only free text is the
/// masked hint and the destination the key is bound to.
#[derive(Serialize)]
pub(crate) struct KeyView {
    pub state: &'static str,
    pub text: String,
    pub backend: Option<&'static str>,
    pub hint: Option<String>,
    pub bound_provider: Option<String>,
    pub bound_origin: Option<String>,
    pub saved_at: Option<String>,
    /// A leftover slot can be retried.
    pub retry: bool,
}

fn state_name(s: &KeyStatus) -> &'static str {
    match s {
        KeyStatus::NotConfigured => "not_configured",
        KeyStatus::Configured { .. } => "configured",
        KeyStatus::KeyNotSetForDestination => "key_not_set_for_destination",
        KeyStatus::KeyMissing(_) => "key_missing",
        KeyStatus::BackendUnavailable(_) => "backend_unavailable",
        KeyStatus::AccessDenied(_) => "access_denied",
        KeyStatus::KeyUnreadable(_) => "key_unreadable",
        KeyStatus::DeleteIncomplete(_) => "delete_incomplete",
        KeyStatus::ReplaceIncomplete(_) => "replace_incomplete",
    }
}

fn backend_of(s: &KeyStatus) -> Option<SecretBackend> {
    match s {
        KeyStatus::Configured { backend, .. }
        | KeyStatus::KeyMissing(backend)
        | KeyStatus::BackendUnavailable(backend)
        | KeyStatus::AccessDenied(backend)
        | KeyStatus::KeyUnreadable(backend)
        | KeyStatus::DeleteIncomplete(backend)
        | KeyStatus::ReplaceIncomplete(backend) => Some(*backend),
        KeyStatus::NotConfigured | KeyStatus::KeyNotSetForDestination => None,
    }
}

/// The key status for the current revision.
pub(crate) fn key_status(
    state: &AppState,
    rev: Option<&ConfigRevision>,
) -> Result<(KeyStatus, KeyView)> {
    let db = &state.0.store;
    let now = state.0.clock.now_utc();
    // Every key a store may hold is redacted before its status is shown.
    {
        let _ops = state.0.keys.exclusive();
        state.0.keys.sync(db, &state.0.redactor, now);
    }
    let unfinished = db
        .credential_journal()
        .unfinished()
        .map_err(|e| SettingsError::Web(WebError::Internal(e.0)))?;
    let cred = rev.and_then(ConfigRevision::credential_ref);
    let status = ops::status(cred.as_ref(), &unfinished, |_| {
        let r = cred
            .as_ref()
            .map(|c| c.slot_ref())
            .ok_or(ud_secrets::StoreError::NotFound)?;
        let store = state.0.keys.for_slot(db, &r, now);
        if !r.is_in(&*store) {
            return Err(ud_secrets::StoreError::Unavailable);
        }
        // A key the status reads is known before it is called usable.
        store
            .get(&r.slot)
            .map(|k| state.0.keys.learn(&state.0.redactor, &r.slot, &k))
    });
    let stored = rev.and_then(|r| r.credential.as_ref());
    let view = KeyView {
        state: state_name(&status),
        text: status.text(),
        backend: backend_of(&status).map(SecretBackend::label),
        hint: stored.and_then(|c| c.hint.clone()),
        bound_provider: stored.map(|c| state.0.redactor.redact(&c.bound_provider)),
        bound_origin: stored.map(|c| state.0.redactor.redact(&c.bound_origin)),
        saved_at: stored.map(|c| c.saved_at.to_rfc3339()),
        retry: !unfinished.is_empty(),
    };
    Ok((status, view))
}

/// The settings response (DESIGN 6.8).
fn view(state: &AppState) -> Result<Json<Value>> {
    let rev = state.0.store.current_config()?;
    let (_, key) = key_status(state, rev.as_ref())?;
    // Saved before keys were refused there, a field could hold one.
    let shown = |t: &str| state.0.redactor.redact(t);
    Ok(Json(json!({
        "rev": rev.as_ref().map_or(0, |r| r.rev),
        "provider": rev.as_ref().map(|r| shown(&r.provider_id)),
        "model": rev.as_ref().map(|r| shown(&r.model)),
        "base_url": rev.as_ref().and_then(|r| r.base_url.as_deref().map(shown)),
        "origin": rev.as_ref().map(|r| shown(&r.origin)),
        "key": key,
    })))
}

/// Refuses settings text holding a saved (or retired) key, or `typed`:
/// they are stored, shown and written to Pi's configuration (review
/// P31-C2).
fn no_key_in(state: &AppState, typed: Option<&ApiKey>, texts: &[&str]) -> Result<()> {
    let fresh = typed.map(|k| {
        let r = ud_core::redact::Redactor::new(state.0.clock.clone());
        r.add(k.redaction_matcher());
        r
    });
    let holds = |t: &str| {
        state.0.redactor.contains_secret(t) || fresh.as_ref().is_some_and(|r| r.contains_secret(t))
    };
    if texts.iter().any(|t| holds(t)) {
        return Err(SettingsError::Invalid(
            "The provider, model and address must not contain an API key".into(),
        ));
    }
    Ok(())
}

/// The same for every field a revision would store, after normalization
/// (review P32-C3).
fn no_key_in_fields(state: &AppState, typed: Option<&ApiKey>, f: &ConfigFields) -> Result<()> {
    no_key_in(
        state,
        typed,
        &[
            &f.provider_id,
            &f.model,
            f.base_url.as_deref().unwrap_or_default(),
            &f.origin,
        ],
    )
}

/// The settings fields, validated.
fn fields(
    state: &AppState,
    typed: Option<&ApiKey>,
    provider: &str,
    model: &str,
    base_url: Option<&str>,
) -> Result<(&'static Provider, ConfigFields)> {
    no_key_in(
        state,
        typed,
        &[provider, model, base_url.unwrap_or_default()],
    )?;
    let p = catalog()
        .get(provider)
        .ok_or_else(|| SettingsError::Invalid("Choose a provider from the list".into()))?;
    if let Some(why) = &p.disabled {
        return Err(SettingsError::Invalid(format!("{}: {why}", p.name)));
    }
    if !valid_model(model) {
        return Err(SettingsError::Invalid(
            "The model ID may use letters, digits and . _ : / @ + - (up to 128, not starting with -)".into(),
        ));
    }
    let d = destination(p, base_url).map_err(|e| SettingsError::Invalid(e.to_string()))?;
    let f = ConfigFields {
        provider_id: p.id.clone(),
        base_url: d.base_url,
        origin: d.origin,
        model: model.to_owned(),
    };
    no_key_in_fields(state, typed, &f)?;
    Ok((p, f))
}

/// While a saved key is unresolved (unreadable, or an unfinished write that
/// may have left a copy), its text cannot be checked for, so no new
/// settings text is saved; saves that keep the stored text still work
/// (review P33-C2).
fn no_new_text_while_unresolved(
    unresolved: usize,
    cur: Option<&ConfigRevision>,
    f: &ConfigFields,
) -> Result<()> {
    let same = cur.is_some_and(|c| {
        c.provider_id == f.provider_id
            && c.model == f.model
            && c.base_url == f.base_url
            && c.origin == f.origin
    });
    if unresolved > 0 && !same {
        return Err(SettingsError::Unavailable(
            "A saved key cannot be read right now, so new settings cannot be checked against it. Restore access to the key store or use Retry, then save again.".into(),
        ));
    }
    Ok(())
}

fn fields_of(rev: &ConfigRevision) -> ConfigFields {
    ConfigFields {
        provider_id: rev.provider_id.clone(),
        base_url: rev.base_url.clone(),
        origin: rev.origin.clone(),
        model: rev.model.clone(),
    }
}

fn current(state: &AppState, expected_rev: i64) -> Result<Option<ConfigRevision>> {
    let rev = state.0.store.current_config()?;
    let now = rev.as_ref().map_or(0, |r| r.rev);
    if now != expected_rev {
        return Err(SettingsError::Stale(now));
    }
    Ok(rev)
}

/// A new revision was saved: running sessions stop (DESIGN 6.4).
fn announce(state: &AppState, rev: i64) {
    let _ = state.0.settings_events.send(rev);
}

pub(crate) async fn get_settings(
    State(state): State<AppState>,
    _s: OwnerSession,
) -> Result<Json<Value>> {
    view(&state)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SaveBody {
    expected_rev: i64,
    provider: String,
    model: String,
    base_url: Option<String>,
    key_on_destination_change: Option<String>,
}

/// **Save settings**: provider, base URL and model, never the key. A
/// change of destination while a key is saved needs an answer: `use`
/// (with recent authentication) binds the key to the new destination,
/// `detach` leaves it bound where it was. `use` also attaches a detached
/// key to the current destination (review P31-C8).
pub(crate) async fn save_settings(
    State(state): State<AppState>,
    s: OwnerSession,
    SecretJson(b): SecretJson<SaveBody>,
) -> Result<Json<Value>> {
    {
        let _ops = state.0.keys.exclusive();
        // Keys that became readable are known before the fields are
        // checked against them (review P32-C4).
        let now = state.0.clock.now_utc();
        let unresolved = state.0.keys.sync(&state.0.store, &state.0.redactor, now);
        let (p, f) = fields(&state, None, &b.provider, &b.model, b.base_url.as_deref())?;
        let cur = current(&state, b.expected_rev)?;
        no_new_text_while_unresolved(unresolved, cur.as_ref(), &f)?;
        let moved = cur
            .as_ref()
            .is_some_and(|c| c.provider_id != f.provider_id || c.origin != f.origin);
        let saved_key = cur.as_ref().is_some_and(|c| c.credential.is_some());
        let detached = cur
            .as_ref()
            .and_then(ConfigRevision::credential_ref)
            .is_some_and(|c| !c.bound_here);
        let change = match (
            saved_key && moved,
            saved_key && detached,
            b.key_on_destination_change.as_deref(),
        ) {
            (false, _, None) => KeyChange::Keep,
            (true, _, None) => return Err(SettingsError::NeedsAnswer),
            (moved, detached, Some("use")) if moved || detached => {
                if !crate::auth::recently_authenticated(&state, &s)? {
                    return Err(SettingsError::Reauth);
                }
                // A key's prefix cannot be checked without reading it:
                // such a provider gets its key typed again (review P31-C6).
                if p.key_prefix.is_some() {
                    return Err(SettingsError::Invalid(format!(
                        "{} needs its key entered here: use Save settings and key",
                        p.name
                    )));
                }
                KeyChange::Rebind
            }
            (true, _, Some("detach")) => KeyChange::Keep,
            (_, _, Some("use" | "detach")) => {
                return Err(SettingsError::Invalid(
                    "Nothing to answer: the key's destination does not change".into(),
                ));
            }
            (_, _, Some(_)) => {
                return Err(SettingsError::Invalid(
                    "key_on_destination_change is \"use\" or \"detach\"".into(),
                ));
            }
        };
        let now = state.0.clock.now_utc();
        let rev = state
            .0
            .store
            .save_config(b.expected_rev, &f, change, None, Actor::Owner, now)?;
        announce(&state, rev);
    }
    view(&state)
}

/// The owner's typed key, wiped when dropped.
#[derive(Deserialize)]
#[serde(transparent)]
pub(crate) struct Typed(String);

impl Drop for Typed {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ConfigureBody {
    expected_rev: i64,
    provider: String,
    model: String,
    base_url: Option<String>,
    api_key: Typed,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct KeyBody {
    expected_rev: i64,
    api_key: Typed,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DeleteBody {
    expected_rev: i64,
}

fn typed_key(p: &Provider, typed: &Typed) -> Result<ApiKey> {
    if let Some(why) = key_input_refusal(p, &typed.0) {
        return Err(SettingsError::Invalid(why));
    }
    normalize_key_input(&typed.0)
        .map_err(|e| SettingsError::Invalid(format!("The API key is not valid: {e}")))
}

/// The revision number now (0 before the first).
fn rev_now(state: &AppState) -> Result<i64> {
    Ok(state.0.store.current_config()?.map_or(0, |c| c.rev))
}

/// After a credential operation, whatever its result: generations match
/// the slots that may hold keys, and a revision that was committed is
/// announced (review P31-C3, C4). Returns whether one was.
fn settle(state: &AppState, before: i64) -> Result<bool> {
    let now = state.0.clock.now_utc();
    state.0.keys.sync(&state.0.store, &state.0.redactor, now);
    let after = rev_now(state)?;
    if after != before {
        announce(state, after);
    }
    Ok(after != before)
}

/// Saves `key` with `f` as one revision through the journal, replacing the
/// current key if there is one. A revision that commits counts as saved,
/// even if cleaning up afterwards fails (the status then says so). Call
/// with the operations lock held.
fn save_with_key(
    state: &AppState,
    expected_rev: i64,
    f: &ConfigFields,
    key: &ApiKey,
) -> Result<()> {
    let cur = current(state, expected_rev)?;
    let db = &state.0.store;
    let now = state.0.clock.now_utc();
    let opened = state
        .0
        .keys
        .get(db, true, now)?
        .ok_or_else(|| SettingsError::Unavailable("Key storage is not set up".into()))?;
    let store = Recording {
        inner: &*opened,
        put_slot: std::sync::Mutex::new(None),
    };
    // Redacted from here on, before the key reaches any store or log.
    let generation = state.0.keys.watch(&state.0.redactor, key);
    let old = cur
        .as_ref()
        .and_then(|c| c.credential.clone())
        .map(|c| c.slot);
    let old_store = old.as_ref().map(|r| state.0.keys.for_slot(db, r, now));
    let journal = db.credential_journal();
    let result = ops::replace(
        &store,
        &journal,
        key,
        old.as_ref().zip(old_store.as_deref()),
        |op| {
            db.save_config(
                expected_rev,
                f,
                KeyChange::New {
                    slot: op.new_slot.clone().expect("a replace names its new slot"),
                    hint: key.hint().map(str::to_owned),
                },
                Some(OpMove {
                    op_id: &op.op_id,
                    from: OpState::Writing,
                    to: OpState::Committed,
                }),
                Actor::Owner,
                now,
            )
            .map(drop)
        },
    );
    // The key stays with the exact slot it was written to, whatever
    // happened after (review P32-C1, C2, C7); never written, it retires.
    let written = store
        .put_slot
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .take();
    match written {
        Some(slot) => state.0.keys.adopt(&state.0.redactor, &slot, generation),
        None => state.0.redactor.retire(generation),
    }
    let committed = settle(state, expected_rev)?;
    match result {
        Ok(_) => Ok(()),
        Err(_) if committed => Ok(()),
        Err(OpError::Commit(e)) => Err(e.into()),
        Err(OpError::Store(e)) => Err(SettingsError::Unavailable(format!(
            "The key could not be saved: {e}"
        ))),
        Err(OpError::Journal(e)) => Err(SettingsError::Web(WebError::Internal(e.to_string()))),
    }
}

/// **Save settings and key** (DESIGN 6.1): recent authentication; one
/// revision with the new settings and the new key.
pub(crate) async fn configure(
    State(state): State<AppState>,
    _s: RecentAuth,
    SecretJson(b): SecretJson<ConfigureBody>,
) -> Result<Json<Value>> {
    {
        let _ops = state.0.keys.exclusive();
        let now = state.0.clock.now_utc();
        let unresolved = state.0.keys.sync(&state.0.store, &state.0.redactor, now);
        let p = catalog()
            .get(&b.provider)
            .ok_or_else(|| SettingsError::Invalid("Choose a provider from the list".into()))?;
        let key = typed_key(p, &b.api_key)?;
        let (_, f) = fields(
            &state,
            Some(&key),
            &b.provider,
            &b.model,
            b.base_url.as_deref(),
        )?;
        let cur = current(&state, b.expected_rev)?;
        no_new_text_while_unresolved(unresolved, cur.as_ref(), &f)?;
        save_with_key(&state, b.expected_rev, &f, &key)?;
    }
    view(&state)
}

/// **Replace key…**: the current settings with a new key.
pub(crate) async fn replace_key(
    State(state): State<AppState>,
    _s: RecentAuth,
    SecretJson(b): SecretJson<KeyBody>,
) -> Result<Json<Value>> {
    {
        let _ops = state.0.keys.exclusive();
        let now = state.0.clock.now_utc();
        state.0.keys.sync(&state.0.store, &state.0.redactor, now);
        let cur = state
            .0
            .store
            .current_config()?
            .ok_or_else(|| SettingsError::Invalid("Save the provider settings first".into()))?;
        let p = catalog().get(&cur.provider_id).ok_or_else(|| {
            SettingsError::Invalid("The saved provider is not in this build's list".into())
        })?;
        if let Some(why) = &p.disabled {
            return Err(SettingsError::Invalid(format!("{}: {why}", p.name)));
        }
        let key = typed_key(p, &b.api_key)?;
        let f = fields_of(&cur);
        no_key_in_fields(&state, Some(&key), &f)?;
        save_with_key(&state, b.expected_rev, &f, &key)?;
    }
    view(&state)
}

/// **Delete key…**: the settings stay; the revision drops the key and the
/// slot is deleted. A store that fails leaves *Delete incomplete*, and the
/// key stays redacted while it may be stored.
pub(crate) async fn delete_key(
    State(state): State<AppState>,
    _s: RecentAuth,
    SecretJson(b): SecretJson<DeleteBody>,
) -> Result<Json<Value>> {
    {
        let _ops = state.0.keys.exclusive();
        let cur = current(&state, b.expected_rev)?;
        let (cur, cred) = match cur {
            Some(c) => match c.credential.clone() {
                Some(k) => (c, k),
                None => return Err(SettingsError::Invalid("No key is saved".into())),
            },
            None => return Err(SettingsError::Invalid("No key is saved".into())),
        };
        let db = &state.0.store;
        let now = state.0.clock.now_utc();
        let store = state.0.keys.for_slot(db, &cred.slot, now);
        let journal = db.credential_journal();
        let f = fields_of(&cur);
        let result = ops::delete(&*store, &journal, &cred.slot, |_| {
            db.save_config(
                b.expected_rev,
                &f,
                KeyChange::Remove,
                None,
                Actor::Owner,
                now,
            )
            .map(drop)
        });
        let committed = settle(&state, b.expected_rev)?;
        match result {
            Ok(()) => {}
            Err(_) if committed => {}
            Err(OpError::Commit(e)) => return Err(e.into()),
            Err(OpError::Store(e)) => {
                return Err(SettingsError::Unavailable(format!(
                    "The key could not be deleted: {e}"
                )));
            }
            Err(OpError::Journal(e)) => {
                return Err(SettingsError::Web(WebError::Internal(e.to_string())));
            }
        }
    }
    view(&state)
}

/// **Retry**: finishes leftover deletes and gives up interrupted saves.
/// With every credential operation serialized, none is in flight here.
pub(crate) async fn retry(State(state): State<AppState>, _s: OwnerSession) -> Result<Json<Value>> {
    {
        let _ops = state.0.keys.exclusive();
        let before = rev_now(&state)?;
        let db = &state.0.store;
        let now = state.0.clock.now_utc();
        let store = state.0.keys.get(db, false, now).ok().flatten();
        let stores: Vec<&dyn ud_secrets::SecretStore> = store.as_deref().into_iter().collect();
        let reconciled = ops::reconcile(&stores, &db.credential_journal());
        settle(&state, before)?;
        reconciled.map_err(|e| SettingsError::Web(WebError::Internal(e.to_string())))?;
    }
    view(&state)
}

/// **Check settings** (DESIGN 6.6): local only; the provider is never
/// contacted.
pub(crate) async fn check(State(state): State<AppState>, _s: OwnerSession) -> Result<Json<Value>> {
    let rev = state.0.store.current_config()?;
    let mut findings: Vec<String> = Vec::new();
    let mut ok = true;
    let Some(rev) = rev else {
        return Ok(Json(json!({
            "ok": false,
            "findings": ["Checked locally. Nothing is configured yet. The provider was not contacted."],
        })));
    };
    match catalog().get(&rev.provider_id) {
        Some(p) => match &p.disabled {
            Some(why) => {
                ok = false;
                findings.push(format!("{}: {why}", p.name));
            }
            None => findings.push(format!(
                "Provider {} (API {}), address {}.",
                p.name, p.api, rev.origin
            )),
        },
        None => {
            ok = false;
            findings.push("The saved provider is not in this build's list.".into());
        }
    }
    let (status, key) = key_status(&state, Some(&rev))?;
    match &status {
        KeyStatus::Configured { backend, .. } => {
            findings.push(format!("Key present in {}.", backend.label()))
        }
        KeyStatus::NotConfigured => {
            ok = false;
            findings.push("No key saved.".into());
        }
        _ => {
            ok = false;
            findings.push(format!("{}.", key.text));
        }
    }
    findings.push(match &state.0.assistant {
        None => {
            ok = false;
            "Pi was not found when Update Desk started.".into()
        }
        Some(_) => "Pi is not started by this check; Send test request starts it.".into(),
    });
    findings.push("Model not checked: Pi's local model list is not read by this build yet.".into());
    findings.push("Checked locally. The provider was not contacted.".into());
    let findings: Vec<String> = findings
        .iter()
        .map(|f| state.0.redactor.redact(f))
        .collect();
    Ok(Json(json!({ "ok": ok, "findings": findings })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TestBody {
    expected_rev: i64,
    #[serde(default)]
    acknowledge_billable: bool,
}

/// Holds the one-test-at-a-time flag; released when the test's own task
/// ends.
struct TestRunning(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl TestRunning {
    fn claim(f: &std::sync::Arc<std::sync::atomic::AtomicBool>) -> Option<TestRunning> {
        use std::sync::atomic::Ordering::SeqCst;
        f.compare_exchange(false, true, SeqCst, SeqCst)
            .ok()
            .map(|_| TestRunning(f.clone()))
    }
}

impl Drop for TestRunning {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

/// The key of the revision under test, known to the redactor before it
/// is used.
fn test_key(state: &AppState, rev: &ConfigRevision) -> Result<ApiKey> {
    let db = &state.0.store;
    let now = state.0.clock.now_utc();
    {
        let _ops = state.0.keys.exclusive();
        state.0.keys.sync(db, &state.0.redactor, now);
    }
    let r = rev
        .credential_ref()
        .map(|c| c.slot_ref())
        .ok_or_else(|| SettingsError::Invalid("No API key is configured".into()))?;
    let store = state.0.keys.for_slot(db, &r, now);
    let unreadable = || SettingsError::Unavailable("The saved key cannot be read".into());
    if !r.is_in(&*store) {
        return Err(unreadable());
    }
    let key = store.get(&r.slot).map_err(|_| unreadable())?;
    state.0.keys.learn(&state.0.redactor, &r.slot, &key);
    Ok(key)
}

/// Keeps `r` as the last result if its revision was still current.
fn publish(state: &AppState, r: &ud_assistant::conntest::TestResult) {
    if r.current {
        *state.0.last_test.lock().unwrap_or_else(|e| e.into_inner()) = Some(r.clone());
    }
}

/// A test result as the page shows it: the class, message and time of a
/// failure; labelled if its revision is no longer current (DESIGN 6.4).
pub(crate) fn test_text(r: &ud_assistant::conntest::TestResult, current_rev: i64) -> String {
    let text = match r.class {
        None => r.message.clone(),
        Some(c) => format!(
            "Test failed ({c}) at {} UTC: {}",
            r.at.format("%H:%M:%S"),
            r.message
        ),
    };
    if r.rev == current_rev {
        text
    } else {
        format!("For an earlier configuration: {text}")
    }
}

fn last_test_text(state: &AppState, current_rev: i64) -> String {
    let last = state.0.last_test.lock().unwrap_or_else(|e| e.into_inner());
    last.as_ref()
        .map(|r| state.0.redactor.redact(&test_text(r, current_rev)))
        .unwrap_or_default()
}

/// **Send test request** (DESIGN 6.7): one billable request with the
/// current revision, after the owner acknowledged the cost. One test runs
/// at a time, in a task of its own: a browser that goes away does not
/// cancel it once the request may have been sent.
pub(crate) async fn test(
    State(state): State<AppState>,
    _s: OwnerSession,
    SecretJson(b): SecretJson<TestBody>,
) -> Result<Json<Value>> {
    use ud_assistant::conntest::{self, ConnTestRequest, Refusal};
    let rev = conntest::admit(
        b.acknowledge_billable,
        b.expected_rev,
        &state.0.store,
        catalog(),
    )
    .map_err(|e| match e {
        Refusal::Stale { current } => SettingsError::Stale(current),
        Refusal::Store => SettingsError::Web(WebError::Internal("settings".into())),
        e => SettingsError::Invalid(e.to_string()),
    })?;
    let running = TestRunning::claim(&state.0.conntest_running).ok_or(SettingsError::Conflict(
        "A connection test is already running",
    ))?;
    let Some(launch) = state.0.assistant.clone() else {
        let r = conntest::pi_not_found(&rev, &state.0.store, &*state.0.clock);
        publish(&state, &r);
        return Ok(Json(json!(r)));
    };
    let key = test_key(&state, &rev)?;
    let req = ConnTestRequest {
        rev,
        catalog: catalog(),
        paths: launch.paths,
        key,
        store: state.0.store.clone(),
        clock: state.0.clock.clone(),
        redactor: state.0.redactor.clone(),
        rpc: launch.rpc,
        startup: launch.startup,
        options: launch.conntest,
    };
    let st = state.clone();
    let task = tokio::spawn(async move {
        let _running = running;
        let r = conntest::run(req).await;
        publish(&st, &r);
        r
    });
    let r = task
        .await
        .map_err(|_| SettingsError::Web(WebError::Internal("connection test".into())))?;
    Ok(Json(json!(r)))
}

/// The Settings page.
pub(crate) async fn page(
    State(state): State<AppState>,
    s: OwnerSession,
) -> std::result::Result<Html<String>, WebError> {
    let running = state
        .0
        .check_running
        .load(std::sync::atomic::Ordering::SeqCst);
    let c = chrome(
        &state,
        &s.csrf_token,
        "settings",
        running,
        state.0.clock.now_utc(),
    )?;
    let rev = state.0.store.current_config()?;
    let key = match key_status(&state, rev.as_ref()) {
        Ok((_, k)) => k,
        Err(_) => return Err(WebError::Internal("key status".into())),
    };
    let shown = |t: &str| state.0.redactor.redact(t);
    let auth_mode = match crate::auth::mode(&state)? {
        crate::auth::Mode::Open => "open",
        crate::auth::Mode::Password => "password",
        crate::auth::Mode::Proxy => "proxy",
    };
    Ok(Html(settings_assistant(
        c,
        SettingsView {
            auth_mode,
            rev: rev.as_ref().map_or(0, |r| r.rev),
            provider: rev
                .as_ref()
                .map(|r| shown(&r.provider_id))
                .unwrap_or_default(),
            model: rev.as_ref().map(|r| shown(&r.model)).unwrap_or_default(),
            base_url: rev
                .as_ref()
                .and_then(|r| r.base_url.as_deref().map(shown))
                .unwrap_or_default(),
            origin: rev.as_ref().map(|r| shown(&r.origin)).unwrap_or_default(),
            key,
            last_test: last_test_text(&state, rev.as_ref().map_or(0, |r| r.rev)),
            state_events: state
                .0
                .store
                .state_events()?
                .iter()
                .map(|e| {
                    let what = match e.kind.as_str() {
                        "enrolled" => "Identity enrolled",
                        "adopted" => "State directory adopted",
                        _ => "Restored from a backup and adopted",
                    };
                    format!("{what} {}", crate::view::fmt_time(e.at))
                })
                .collect(),
        },
    )?))
}
