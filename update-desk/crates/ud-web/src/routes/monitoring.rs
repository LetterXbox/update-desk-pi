//! Monitoring editors (DESIGN 3.1, 3.4, 11): hosts with host-key enrollment
//! and identity probes, records limited to built-in templates, owner-trusted
//! custom commands behind recent auth, and scope.
//!
//! Every catalog change rebuilds the whole catalog from its canonical
//! sources and re-validates it with the same parser as imports, then saves
//! a new revision with compare-and-set on `expected_rev`.

use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};
use chrono::{DateTime, SecondsFormat, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use ud_adapters::enroll::{
    EnrollError, HostKeyLine, effective_identity, install_host_keys, known_hosts_pattern,
    parse_known_hosts, quoting_round_trips, remove_host_keys,
};
use ud_adapters::transport::{Transport, TransportError};
use ud_core::catalog::{Catalog, CatalogSources};
use ud_core::hosts::{HostSpec, Transport as HostKind};
use ud_core::templates::{CustomCommand, ProbeRegistry, Template};
use ud_store::{Actor, Continuity, HostIdentity, HostKey, ScopeSet, StoreError};

use crate::body::{SafePath, SecretJson};
use crate::errors::WebError;
use crate::view::{self, chrome};
use crate::{AppState, OwnerSession, RecentAuth};

const PROBE_TIMEOUT: Duration = Duration::from_secs(20);
/// Writing a helper build over a slow link takes longer than a probe.
const STAGE_TIMEOUT: Duration = Duration::from_secs(120);
const ENROLL_TTL_MINUTES: i64 = 10;

/// An enrollment waiting for the owner's fingerprint confirmation.
pub(crate) struct PendingEnroll {
    host_id: String,
    /// The host-edit generation the fetch started in.
    generation: u64,
    /// The host configuration the key was fetched for.
    spec: HostSpec,
    pattern: String,
    keys: Vec<HostKeyLine>,
    /// With `--pi-updates`: the fingerprint the owner expects (PLAN Task
    /// 26). `keys` then holds only the fetched key that matches it.
    expected: Option<String>,
    expires: DateTime<Utc>,
}

/// The owner's expected host key fingerprint did not match (PLAN Task 26).
const KEY_MISMATCH: &str = "The host presented a different key than expected.";

fn key_mismatch() -> ApiError {
    ApiError::Remote {
        class: "host_key_mismatch",
        message: KEY_MISMATCH.into(),
    }
}

/// `enroll`'s optional body with `--pi-updates`.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct EnrollBody {
    #[serde(default)]
    expected_fingerprint: Option<String>,
}

/// The expected fingerprint from `enroll`'s body. Without `--pi-updates`
/// the body is ignored, as before (PLAN M8). With it, an empty body or
/// field means none; anything else must be `SHA256:` and 43 unpadded
/// base64 characters, as `ssh-keygen -l` shows.
fn expected_fingerprint(state: &AppState, body: &[u8]) -> Result<Option<String>, ApiError> {
    if !state.pi_updates() || body.iter().all(u8::is_ascii_whitespace) {
        return Ok(None);
    }
    let b: EnrollBody = serde_json::from_slice(body)
        .map_err(|_| invalid("The body must be JSON with an optional expected_fingerprint."))?;
    match b.expected_fingerprint.as_deref().map(str::trim) {
        None | Some("") => Ok(None),
        Some(fp) if ud_core::enrolment::fingerprint_ok(fp) => Ok(Some(fp.to_owned())),
        Some(_) => Err(invalid(
            "The expected fingerprint must be SHA256: followed by 43 base64 characters, as \
             ssh-keygen -l shows it.",
        )),
    }
}

/// JSON errors: 422 invalid, 409 stale, 502 the host did not answer as
/// required, 503 not available on this installation.
pub(crate) enum ApiError {
    Invalid(String),
    /// The resource changed while the request was in progress.
    Changed(String),
    Stale {
        expected: i64,
        current: i64,
    },
    Remote {
        class: &'static str,
        message: String,
    },
    Unavailable(&'static str),
    /// The card checker refused a version-2 card (DESIGN 14.2).
    Checker {
        step: u8,
        class: String,
        reason: String,
    },
    Web(WebError),
}

impl From<WebError> for ApiError {
    fn from(e: WebError) -> Self {
        ApiError::Web(e)
    }
}

impl From<StoreError> for ApiError {
    fn from(e: StoreError) -> Self {
        match e {
            StoreError::Conflict { expected, current } => ApiError::Stale { expected, current },
            StoreError::Invalid(m) => ApiError::Invalid(m),
            e => ApiError::Web(WebError::Store(e)),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        match self {
            ApiError::Invalid(m) => (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({ "error": m })),
            )
                .into_response(),
            ApiError::Changed(m) => {
                (StatusCode::CONFLICT, Json(json!({ "error": m }))).into_response()
            }
            ApiError::Stale { expected, current } => (
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "Changed elsewhere since you opened this page. Reload and try again.",
                    "expected_rev": expected,
                    "current_rev": current,
                })),
            )
                .into_response(),
            ApiError::Remote { class, message } => (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": message, "error_class": class })),
            )
                .into_response(),
            ApiError::Unavailable(m) => {
                (StatusCode::SERVICE_UNAVAILABLE, Json(json!({ "error": m }))).into_response()
            }
            ApiError::Checker {
                step,
                class,
                reason,
            } => (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({
                    "error": format!("The card checker refused this card at step {step}: {reason}"),
                    "checker_step": step,
                    "checker_class": class,
                })),
            )
                .into_response(),
            ApiError::Web(e) => e.into_response(),
        }
    }
}

pub(crate) type ApiResult = Result<Json<Value>, ApiError>;

pub(crate) fn invalid(m: impl std::fmt::Display) -> ApiError {
    ApiError::Invalid(m.to_string())
}

fn transport_class(e: &TransportError) -> &'static str {
    match e {
        TransportError::HostKey => "host_key",
        TransportError::AuthDenied => "auth",
        TransportError::Connect(_) => "connect",
        TransportError::Timeout => "timeout",
        TransportError::NotFound => "not_found",
        TransportError::PermissionDenied => "permission_denied",
        TransportError::Refused(_) => "refused",
        TransportError::OutputTooLarge | TransportError::Io(_) => "io",
    }
}

/// A fixed message for each transport failure (review P143-C1): what
/// `ssh` or the login printed (an SSH failure's last stderr line, for
/// example) never reaches a response, the page or storage, redacted or
/// not. The class says which failure it was.
fn transport_message(e: &TransportError) -> &'static str {
    match e {
        TransportError::HostKey => "The host did not present the trusted host key.",
        TransportError::AuthDenied => "The host refused the login.",
        TransportError::Connect(_) => "Could not connect to the host.",
        TransportError::Timeout => "The host did not answer in time.",
        TransportError::NotFound => "The command was not found on the host.",
        TransportError::PermissionDenied => "The host denied permission to run the command.",
        TransportError::Refused(_) => "The command was refused before it ran.",
        TransportError::OutputTooLarge | TransportError::Io(_) => {
            "The connection to the host failed."
        }
    }
}

/// A host's error for the response, from enrolment's fetch and its login
/// probes. Every message is fixed (review P143-C1); earlier the host's or
/// the transport's text was redacted and shown (review P26-C2).
fn remote(e: EnrollError) -> ApiError {
    match e {
        EnrollError::Transport(t) => ApiError::Remote {
            class: transport_class(&t),
            message: transport_message(&t).into(),
        },
        EnrollError::Quoting | EnrollError::NoKey | EnrollError::NotSsh => invalid(e),
        EnrollError::Identity(_) => ApiError::Remote {
            class: "identity",
            message: "The host did not answer the identity probe as expected.".into(),
        },
        EnrollError::Io(m) => ApiError::Web(WebError::Internal(m)),
    }
}

// --- catalog editing ----------------------------------------------------------

/// Applies `edit` to the current catalog's sources and saves the result as
/// a new revision if `expected_rev` is still current.
fn edit_catalog(
    state: &AppState,
    expected_rev: i64,
    edit: impl FnOnce(&mut CatalogSources) -> Result<(), ApiError>,
) -> Result<i64, ApiError> {
    edit_catalog_with(state, expected_rev, edit, |cat| {
        state.0.store.save_catalog(cat, Actor::Owner, expected_rev)
    })
}

/// As [`edit_catalog`], with the caller's own save (for saves that must
/// commit together with other state).
fn edit_catalog_with(
    state: &AppState,
    expected_rev: i64,
    edit: impl FnOnce(&mut CatalogSources) -> Result<(), ApiError>,
    save: impl FnOnce(&Catalog) -> Result<i64, StoreError>,
) -> Result<i64, ApiError> {
    let store = &state.0.store;
    let (rev, before) = match store.current_catalog()? {
        Some((rev, cat)) => (rev, Some(cat)),
        None => (0, None),
    };
    if rev != expected_rev {
        return Err(ApiError::Stale {
            expected: expected_rev,
            current: rev,
        });
    }
    let mut src = before.as_ref().map_or_else(
        || CatalogSources {
            hosts: String::new(),
            records: Vec::new(),
        },
        Catalog::to_sources,
    );
    edit(&mut src)?;
    let cat = Catalog::from_sources(&src, &ProbeRegistry::builtin()).map_err(invalid)?;
    // Catalog text is stored and shown: the parsed catalog, as stored, may
    // not show a saved key anywhere it did not before, checked with every
    // key the stores hold known. The operations lock is held until the
    // catalog is saved, so no key can be saved in between (reviews P34-C1,
    // P35-C2, P36-C1..C3).
    let _ops = state.0.keys.exclusive();
    let now = state.0.clock.now_utc();
    let unresolved = state.0.keys.sync(store, &state.0.redactor, now);
    match crate::secrets::check_catalog_text(&state.0.redactor, unresolved, before.as_ref(), &cat) {
        Ok(()) => {}
        Err(e @ crate::secrets::CatalogTextError::HoldsKey) => return Err(invalid(e)),
        Err(crate::secrets::CatalogTextError::Unresolved) => {
            return Err(ApiError::Unavailable(
                "A saved key cannot be read right now, so new catalog text cannot be checked against it. Restore access to the key store or use Retry in Settings, then try again.",
            ));
        }
    }
    Ok(save(&cat)?)
}

fn parse_table(src: &str) -> Result<toml::Table, ApiError> {
    src.parse::<toml::Table>()
        .map_err(|e| ApiError::Web(WebError::Internal(e.to_string())))
}

fn to_toml(t: &toml::Table) -> Result<String, ApiError> {
    toml::to_string(t).map_err(|e| ApiError::Web(WebError::Internal(e.to_string())))
}

/// JSON to TOML; `null` members are dropped.
fn json_to_toml(v: &Value) -> Option<toml::Value> {
    Some(match v {
        Value::Null => return None,
        Value::Bool(b) => toml::Value::Boolean(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => toml::Value::Integer(i),
            None => toml::Value::Float(n.as_f64()?),
        },
        Value::String(s) => toml::Value::String(s.clone()),
        Value::Array(a) => toml::Value::Array(a.iter().filter_map(json_to_toml).collect()),
        Value::Object(o) => toml::Value::Table(
            o.iter()
                .filter_map(|(k, v)| json_to_toml(v).map(|t| (k.clone(), t)))
                .collect(),
        ),
    })
}

fn host_tables(src: &CatalogSources) -> Result<Vec<toml::Table>, ApiError> {
    if src.hosts.trim().is_empty() {
        return Ok(Vec::new());
    }
    let t = parse_table(&src.hosts)?;
    Ok(match t.get("host") {
        Some(toml::Value::Array(a)) => a.iter().filter_map(|v| v.as_table().cloned()).collect(),
        _ => Vec::new(),
    })
}

fn set_hosts(src: &mut CatalogSources, hosts: Vec<toml::Table>) -> Result<(), ApiError> {
    let mut t = toml::Table::new();
    t.insert(
        "host".into(),
        toml::Value::Array(hosts.into_iter().map(toml::Value::Table).collect()),
    );
    src.hosts = to_toml(&t)?;
    Ok(())
}

fn record_index(src: &CatalogSources, id: &str) -> Result<Option<usize>, ApiError> {
    for (i, r) in src.records.iter().enumerate() {
        if parse_table(r)?.get("id").and_then(toml::Value::as_str) == Some(id) {
            return Ok(Some(i));
        }
    }
    Ok(None)
}

// --- page ---------------------------------------------------------------------

pub(crate) async fn page(
    State(state): State<AppState>,
    s: OwnerSession,
) -> Result<Html<String>, WebError> {
    let running = state.0.check_running.load(Ordering::SeqCst);
    let c = chrome(
        &state,
        &s.csrf_token,
        "monitoring",
        running,
        state.0.clock.now_utc(),
    )?;
    Ok(Html(view::monitoring_page(
        &state.0.store,
        c,
        state.0.enroll.is_some(),
        state.pi_updates(),
        state.0.clock.now_utc(),
    )?))
}

// --- scope --------------------------------------------------------------------

#[derive(Deserialize)]
pub(crate) struct ScopeBody {
    expected_rev: i64,
    records: std::collections::BTreeMap<String, bool>,
}

pub(crate) async fn save_scope(
    State(state): State<AppState>,
    _s: OwnerSession,
    SecretJson(b): SecretJson<ScopeBody>,
) -> ApiResult {
    let store = &state.0.store;
    let Some((_, cat)) = store.current_catalog()? else {
        return Err(invalid("There is no catalog to scope yet."));
    };
    if b.records.keys().any(|id| cat.record(id).is_none()) {
        return Err(invalid("Unknown record"));
    }
    let mut set = ScopeSet::default();
    for r in cat.records() {
        set.set(&r.id, b.records.get(&r.id).copied().unwrap_or(false));
    }
    let rev = store.save_scope(&set, Actor::Owner, b.expected_rev)?;
    Ok(Json(json!({ "scope_rev": rev })))
}

// --- hosts --------------------------------------------------------------------

#[derive(Deserialize)]
pub(crate) struct HostBody {
    expected_rev: i64,
    id: String,
    name: String,
    transport: String,
    user: Option<String>,
    host: Option<String>,
    port: Option<u32>,
    identity: Option<String>,
    /// With `--pi-updates`: the host's per-user account logins (PLAN Task
    /// 27). Absent keeps the saved ones; without the switch it is ignored.
    #[serde(default)]
    accounts: Option<Vec<AccountBody>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AccountBody {
    user: String,
    #[serde(default)]
    identity: Option<String>,
}

pub(crate) async fn upsert_host(
    State(state): State<AppState>,
    _s: OwnerSession,
    SecretJson(b): SecretJson<HostBody>,
) -> ApiResult {
    let nonempty = |o: &Option<String>| o.as_deref().filter(|s| !s.is_empty()).map(str::to_owned);
    let (user, host, identity) = (nonempty(&b.user), nonempty(&b.host), nonempty(&b.identity));
    // Validate before anything is stored or run.
    let spec = match b.transport.as_str() {
        "local" => HostSpec::local(&b.id, &b.name),
        "ssh" => HostSpec::ssh(
            &b.id,
            &b.name,
            user.as_deref().unwrap_or(""),
            host.as_deref().unwrap_or(""),
            b.port,
            identity.as_deref(),
        ),
        _ => return Err(invalid("Transport must be local or ssh")),
    }
    .map_err(invalid)?;
    // Per-user logins: the request's with `--pi-updates`, else the saved
    // host's (a local host has none).
    let saved = state
        .0
        .store
        .current_catalog()?
        .and_then(|(_, c)| c.host(&spec.id).cloned());
    let logins: Vec<(String, Option<String>)> = match (&b.accounts, state.pi_updates()) {
        (Some(a), true) => a
            .iter()
            .map(|a| (a.user.clone(), nonempty(&a.identity)))
            .collect(),
        _ if spec.transport == HostKind::Local => Vec::new(),
        _ => saved
            .iter()
            .flat_map(|h| &h.accounts)
            .map(|a| {
                (
                    a.user.clone(),
                    a.identity
                        .as_ref()
                        .map(|i| i.to_string_lossy().into_owned()),
                )
            })
            .collect(),
    };
    let refs: Vec<(&str, Option<&str>)> = logins
        .iter()
        .map(|(u, i)| (u.as_str(), i.as_deref()))
        .collect();
    let spec = spec.with_accounts(&refs).map_err(invalid)?;
    let mut t = toml::Table::new();
    t.insert("id".into(), spec.id.clone().into());
    t.insert("name".into(), spec.name.clone().into());
    match &spec.transport {
        HostKind::Local => {
            t.insert("transport".into(), "local".into());
        }
        HostKind::Ssh {
            user,
            host,
            port,
            identity,
        } => {
            t.insert("transport".into(), "ssh".into());
            t.insert("user".into(), user.clone().into());
            t.insert("host".into(), host.argv_form().into());
            t.insert("port".into(), i64::from(*port).into());
            if let Some(i) = identity {
                t.insert("identity".into(), i.to_string_lossy().into_owned().into());
            }
            if !spec.accounts.is_empty() {
                let accounts: Vec<toml::Value> = spec
                    .accounts
                    .iter()
                    .map(|a| {
                        let mut at = toml::Table::new();
                        at.insert("user".into(), a.user.clone().into());
                        if let Some(i) = &a.identity {
                            at.insert("identity".into(), i.to_string_lossy().into_owned().into());
                        }
                        toml::Value::Table(at)
                    })
                    .collect();
                t.insert("account".into(), toml::Value::Array(accounts));
            }
        }
    }
    let mut ops = state.0.host_ops.lock().unwrap_or_else(|p| p.into_inner());
    *ops += 1;
    let previous = state
        .0
        .store
        .current_catalog()?
        .and_then(|(_, c)| c.host(&spec.id).cloned());
    let rev = edit_catalog(&state, b.expected_rev, |src| {
        let mut hosts = host_tables(src)?;
        match hosts
            .iter_mut()
            .find(|h| h.get("id").and_then(toml::Value::as_str) == Some(spec.id.as_str()))
        {
            Some(h) => *h = t,
            None => hosts.push(t),
        }
        set_hosts(src, hosts)
    })?;
    // A changed destination needs a fresh enrollment and identity.
    if let Some(p) = previous.filter(|p| p.transport != spec.transport) {
        forget_host(&state, &p)?;
    }
    Ok(Json(json!({ "catalog_rev": rev })))
}

/// Clears what was established for a host's *previous* destination: its
/// recorded key and identity, any pending enrollment, and its
/// `known_hosts` entry unless another host in the saved catalog still uses
/// that destination.
fn forget_host(state: &AppState, old: &HostSpec) -> Result<(), ApiError> {
    state
        .0
        .store
        .clear_host_state(&old.id, state.0.clock.now_utc())?;
    state
        .0
        .pending
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .retain(|_, p| p.host_id != old.id);
    let (Some(ssh), Ok(pattern)) = (&state.0.enroll, known_hosts_pattern(old)) else {
        return Ok(());
    };
    let still_used = state.0.store.current_catalog()?.is_some_and(|(_, cat)| {
        cat.hosts()
            .iter()
            .any(|h| known_hosts_pattern(h).is_ok_and(|p| p == pattern))
    });
    if !still_used {
        remove_host_keys(ssh.known_hosts(), &pattern).map_err(remote)?;
    }
    Ok(())
}

#[derive(Deserialize)]
pub(crate) struct RevBody {
    expected_rev: i64,
}

pub(crate) async fn delete_host(
    State(state): State<AppState>,
    _s: OwnerSession,
    SafePath(id): SafePath<String>,
    SecretJson(b): SecretJson<RevBody>,
) -> ApiResult {
    let mut ops = state.0.host_ops.lock().unwrap_or_else(|p| p.into_inner());
    *ops += 1;
    let Some((_, cat)) = state.0.store.current_catalog()? else {
        return Err(invalid("No catalog"));
    };
    let Some(spec) = cat.host(&id).cloned() else {
        return Err(invalid("Unknown host"));
    };
    if let Some(r) = cat.records().iter().find(|r| r.host == id) {
        return Err(invalid(format!(
            "Host {id} is used by record {}; move or remove its records first.",
            r.id
        )));
    }
    let rev = edit_catalog(&state, b.expected_rev, |src| {
        let hosts = host_tables(src)?
            .into_iter()
            .filter(|h| h.get("id").and_then(toml::Value::as_str) != Some(id.as_str()))
            .collect();
        set_hosts(src, hosts)
    })?;
    forget_host(&state, &spec)?;
    Ok(Json(json!({ "catalog_rev": rev })))
}

fn ssh_host(state: &AppState, id: &str) -> Result<HostSpec, ApiError> {
    let cat = state
        .0
        .store
        .current_catalog()?
        .map(|(_, c)| c)
        .ok_or_else(|| invalid("No catalog"))?;
    let spec = cat
        .host(id)
        .cloned()
        .ok_or_else(|| invalid("Unknown host"))?;
    if spec.transport == HostKind::Local {
        return Err(invalid("Host keys apply to SSH hosts only"));
    }
    Ok(spec)
}

fn token() -> Result<String, ApiError> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| ApiError::Web(WebError::Internal(e.to_string())))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

fn ssh_dir(ssh: &ud_adapters::transport::SshTransport) -> Result<std::path::PathBuf, ApiError> {
    let dir = ssh
        .known_hosts()
        .parent()
        .map(std::path::Path::to_path_buf)
        .ok_or_else(|| ApiError::Web(WebError::Internal("known_hosts has no parent".into())))?;
    let io = |e: std::io::Error| ApiError::Web(WebError::Internal(e.to_string()));
    std::fs::create_dir_all(&dir).map_err(io)?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).map_err(io)?;
    Ok(dir)
}

/// The current host-edit generation.
fn generation(state: &AppState) -> u64 {
    *state.0.host_ops.lock().unwrap_or_else(|p| p.into_inner())
}

/// No host was edited or deleted since `started` (`ops` is the held
/// `host_ops` guard's value), and the host's configuration still equals
/// `expected`. Equality alone would miss an edit that was reverted.
fn unchanged_since(
    state: &AppState,
    ops: u64,
    started: u64,
    expected: &HostSpec,
) -> Result<(), ApiError> {
    if ops != started {
        return Err(ApiError::Changed(
            "A host was edited while this was in progress; nothing was saved. Try again.".into(),
        ));
    }
    unchanged(state, expected)
}

/// The host's current configuration, which must still equal `expected`.
fn unchanged(state: &AppState, expected: &HostSpec) -> Result<(), ApiError> {
    let current = state
        .0
        .store
        .current_catalog()?
        .and_then(|(_, c)| c.host(&expected.id).cloned());
    if current.as_ref() != Some(expected) {
        return Err(ApiError::Changed(
            "The host was edited while this was in progress; nothing was saved. Try again.".into(),
        ));
    }
    Ok(())
}

/// Step 1: fetch the host's key with `accept-new` into a temporary file and
/// show its fingerprint. Nothing is trusted yet. The pending enrollment is
/// published only if the host was not edited during the fetch.
///
/// With `--pi-updates`, the owner may give the fingerprint they expect
/// (PLAN Task 26): only the fetched key that matches it is kept, so the
/// confirmation's own connection can succeed only if the host presents
/// that key; none matching stops here, and nothing is kept.
pub(crate) async fn enroll_fetch(
    State(state): State<AppState>,
    _s: OwnerSession,
    SafePath(id): SafePath<String>,
    body: axum::body::Bytes,
) -> ApiResult {
    let Some(ssh) = state.0.enroll.clone() else {
        return Err(ApiError::Unavailable(
            "SSH is not available on this installation",
        ));
    };
    let expected = expected_fingerprint(&state, &body)?;
    let started = generation(&state);
    let spec = ssh_host(&state, &id)?;
    let pattern = known_hosts_pattern(&spec).map_err(remote)?;
    let token = token()?;
    // Removed on every exit, cancellation and unwinding included.
    let temp = TempFile(ssh_dir(&ssh)?.join(format!("enroll-{token}.known_hosts")));
    let fetched = ssh.fetch_host_keys(&spec, &temp.0, PROBE_TIMEOUT).await;
    drop(temp);
    let text = fetched.map_err(|e| remote(EnrollError::Transport(e)))?;
    let mut keys = parse_known_hosts(&text, &pattern);
    if keys.is_empty() {
        return Err(remote(EnrollError::NoKey));
    }
    if let Some(fp) = &expected {
        keys.retain(|k| &k.fingerprint == fp);
        if keys.is_empty() {
            return Err(key_mismatch());
        }
    }
    let first = keys[0].clone();
    let expires = state.0.clock.now_utc() + chrono::Duration::minutes(ENROLL_TTL_MINUTES);
    {
        let ops = state.0.host_ops.lock().unwrap_or_else(|p| p.into_inner());
        unchanged_since(&state, *ops, started, &spec)?;
        state
            .0
            .pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(
                token.clone(),
                PendingEnroll {
                    host_id: id,
                    generation: started,
                    spec,
                    pattern: pattern.clone(),
                    keys,
                    expected: expected.clone(),
                    expires,
                },
            );
    }
    Ok(Json(json!({
        "token": token,
        "fingerprint": first.fingerprint,
        "key_type": first.key_type,
        "pattern": pattern,
        "expected_matched": expected.is_some(),
    })))
}

#[derive(Deserialize)]
pub(crate) struct TokenBody {
    token: String,
}

/// Runs the fixed quoting and identity probes through `transport`. Stores
/// nothing; callers publish the result after re-checking the host.
async fn probe(
    state: &AppState,
    spec: &HostSpec,
    transport: &dyn Transport,
) -> Result<HostIdentity, ApiError> {
    let checks = state
        .0
        .checks
        .as_ref()
        .ok_or(ApiError::Unavailable("Checks are not configured"))?;
    let quoting_ok = quoting_round_trips(transport, spec, &checks.env, PROBE_TIMEOUT)
        .await
        .map_err(remote)?;
    if !quoting_ok {
        return Err(remote(EnrollError::Quoting));
    }
    let (user_name, uid) = effective_identity(transport, spec, &checks.env, PROBE_TIMEOUT)
        .await
        .map_err(remote)?;
    // The identity becomes configuration: one holding a saved secret is
    // refused, not stored or shown (review P26-C3).
    let r = state.redactor();
    if r.contains_secret(&user_name) || r.contains_secret(&uid.to_string()) {
        return Err(ApiError::Remote {
            class: "identity",
            message: "the host's identity contains a saved secret; it was not recorded".into(),
        });
    }
    Ok(HostIdentity {
        user_name,
        uid,
        quoting_ok,
        observed_at: state.0.clock.now_utc(),
    })
}

/// Step 2: the owner compared the fingerprint and confirms with recent
/// authentication. The quoting and identity probes run against a private
/// candidate file trusting only the fetched key; the app's `known_hosts`,
/// the recorded key and the identity are written only if every probe
/// passes and the host was not edited meanwhile. A failure publishes
/// nothing, so there is nothing to roll back.
pub(crate) async fn enroll_confirm(
    State(state): State<AppState>,
    _auth: RecentAuth,
    SafePath(id): SafePath<String>,
    SecretJson(b): SecretJson<TokenBody>,
) -> ApiResult {
    let Some(ssh) = state.0.enroll.clone() else {
        return Err(ApiError::Unavailable(
            "SSH is not available on this installation",
        ));
    };
    let now = state.0.clock.now_utc();
    let pending = {
        let mut map = state.0.pending.lock().unwrap_or_else(|p| p.into_inner());
        map.retain(|_, p| p.expires > now);
        match map.get(&b.token) {
            Some(p) if p.host_id == id => map.remove(&b.token),
            _ => None,
        }
    };
    let Some(p) = pending else {
        return Err(invalid(
            "This enrollment expired or was already used. Fetch the key again.",
        ));
    };
    // Only the expected key may be trusted (PLAN Task 26).
    if let Some(fp) = &p.expected
        && (p.keys.is_empty() || p.keys.iter().any(|k| &k.fingerprint != fp))
    {
        return Err(key_mismatch());
    }
    {
        let ops = state.0.host_ops.lock().unwrap_or_else(|q| q.into_inner());
        unchanged_since(&state, *ops, p.generation, &p.spec)?;
    }
    // What the capability record is built from may not change while the
    // probes run (review P142-C1).
    let capability_started = capability_generation(&state);
    let candidate = trust_file(&ssh, &p.keys)?;
    let first = &p.keys[0];
    let trusting = ssh.with_known_hosts(candidate.0.clone());
    let probed = probe(&state, &p.spec, &trusting).await;
    // With `--pi-updates`, enrolment also writes the host's capability
    // record (PLAN Task 27), probed through the same candidate trust; a
    // failure publishes nothing.
    if probed.is_ok() && state.pi_updates() {
        resume_enrolled_machine(&state, &p.spec, &trusting, &first.fingerprint).await?;
    }
    let capability = match (&probed, state.pi_updates()) {
        (Ok(_), true) => Some(
            capability_probe(
                &state,
                &p.spec,
                &trusting,
                Some(first.fingerprint.clone()),
                kept_roots(&state, &id)?,
            )
            .await,
        ),
        _ => None,
    };
    let machine_id = match (&probed, &capability) {
        (_, Some(Ok(c))) => c.machine_id.clone(),
        (Ok(_), None) => {
            let checks = state
                .0
                .checks
                .as_ref()
                .ok_or(ApiError::Unavailable("Checks are not configured"))?;
            ud_adapters::enroll::machine_id(&trusting, &p.spec, &checks.env, PROBE_TIMEOUT).await
        }
        _ => None,
    };
    drop(trusting);
    drop(candidate);
    let identity = probed?;
    let mut capability = capability.transpose()?;
    let mut recorded = None;
    let machine = {
        let ops = state.0.host_ops.lock().unwrap_or_else(|q| q.into_inner());
        unchanged_since(&state, *ops, p.generation, &p.spec)?;
        if capability.is_some() && capability_generation(&state) != capability_started {
            return Err(ApiError::Changed(
                "The host changed during enrolment (a key, its exploration roots or its \
                 record); nothing was saved. Enrol it again."
                    .into(),
            ));
        }
        let cat = state.0.store.current_catalog()?.map(|(_, c)| c);
        let siblings: Vec<String> = cat
            .iter()
            .flat_map(|c| c.hosts())
            .filter(|h| h.id != id && known_hosts_pattern(h).is_ok_and(|q| q == p.pattern))
            .map(|h| h.id.clone())
            .collect();
        for sibling in &siblings {
            if state.0.store.host_key(sibling)?.is_some()
                && let Some(why) = state.0.store.host_unresolved(sibling)?
            {
                return Err(invalid(format!(
                    "Host {sibling:?} shares this destination and its machine is unresolved \
                     ({why}): resolve it first (Restore or Accept the host as it is). Nothing \
                     was saved."
                )));
            }
        }
        let mut keyed = Vec::new();
        for sibling in &siblings {
            if state.0.store.host_key(sibling)?.is_some() {
                keyed.push(sibling.clone());
            }
        }
        let machine = match state.0.store.record_enrolled_machine(
            &id,
            Some(&first.fingerprint),
            machine_id.as_deref(),
            &keyed,
            state.0.clock.now_utc(),
        ) {
            Ok(m) => m,
            Err(StoreError::Invalid(why)) => return Err(invalid(why)),
            Err(e) => return Err(e.into()),
        };
        if machine != Continuity::Kept
            && let Some(c) = capability.as_mut()
        {
            c.enrolment.exploration_roots.clear();
        }
        // Every key enrolment moves the capability generation (review
        // P142-C1/C2), with or without a record.
        bump_capability(&state);
        bump_machine(&state, &id);
        if let Some(c) = &capability {
            recorded = Some(
                state
                    .0
                    .store
                    .record_host_enrolment_for(&c.enrolment, &p.spec)?,
            );
        } else if matches!(
            state.0.store.host_enrolment(&id),
            Err(StoreError::Corrupt(_))
        ) {
            let e = card_enrolment(&p.spec, &identity.user_name, &first.fingerprint, now)?;
            state.0.store.record_unobserved_enrolment_for(&e, &p.spec)?;
        }
        install_host_keys(ssh.known_hosts(), &p.pattern, &p.keys).map_err(remote)?;
        let key = HostKey {
            fingerprint: first.fingerprint.clone(),
            key_type: first.key_type.clone(),
            enrolled_at: now,
        };
        // Every host using this destination now trusts the same entry.
        state.0.store.set_host_key(&id, &key)?;
        for sibling in &siblings {
            if state.0.store.host_key(sibling)?.is_some() {
                state.0.store.share_enrolled_host_key(sibling, &key, now)?;
            }
        }
        state.0.store.set_host_identity(&id, &identity)?;
        machine
    };
    let mut out = json!({
        "fingerprint": first.fingerprint,
        "user": identity.user_name,
        "uid": identity.uid,
    });
    match machine {
        Continuity::Kept => {}
        Continuity::Another => out["machine"] = "another".into(),
        Continuity::Unconfirmed => out["machine"] = "unconfirmed".into(),
    }
    if let (Some(c), Some(rev)) = (&capability, recorded) {
        out["enrolment_rev"] = rev.into();
        out["capability"] = capability_json(c, &probe_display(&state, &p.spec, rev, c)?);
    }
    Ok(Json(out))
}

/// The separation state a probe's answer shows (PLAN Task 28b Part 2
/// Batch 1.2): from the revision it recorded, with the result the probe
/// recorded or, where Pi's account is not in place, would have.
fn probe_display(
    state: &AppState,
    spec: &HostSpec,
    rev: i64,
    p: &ud_adapters::capability::Probed,
) -> Result<ud_core::separation::Display, ApiError> {
    let stored = state
        .0
        .store
        .host_enrolment_rev(&spec.id, rev)?
        .ok_or(ApiError::Unavailable("The recorded revision is gone"))?;
    Ok(crate::view::separation_display(
        &state.0.store,
        spec,
        &stored,
        p.separation_result.as_ref(),
    )?)
}

/// What an API answer says about a host's state (DESIGN 15.6, A9): the
/// evidence labels of its readings, and no separation wording.
pub(crate) fn separation_json(d: &ud_core::separation::Display) -> Value {
    json!({ "evidence_labels": d.shown() })
}

/// The current capability generation ([`crate::Inner::capability_ops`]).
pub(crate) fn capability_generation(state: &AppState) -> u64 {
    state.0.capability_ops.load(Ordering::SeqCst)
}

/// `host_id`'s machine generation ([`crate::Inner::machine_ops`]).
fn machine_generation(state: &AppState, host_id: &str) -> u64 {
    state
        .0
        .machine_ops
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(host_id)
        .copied()
        .unwrap_or_default()
}

/// Moves `host_id`'s machine generation: a machine identity was published
/// for it. Call with `host_ops` held.
fn bump_machine(state: &AppState, host_id: &str) {
    *state
        .0
        .machine_ops
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .entry(host_id.to_owned())
        .or_default() += 1;
}

/// Moves the capability generation. Call with `host_ops` held.
pub(crate) fn bump_capability(state: &AppState) {
    state.0.capability_ops.fetch_add(1, Ordering::SeqCst);
}

/// A private `known_hosts` trusting exactly `keys`, removed on every exit,
/// cancellation and unwinding included.
fn trust_file(
    ssh: &ud_adapters::transport::SshTransport,
    keys: &[HostKeyLine],
) -> Result<TempFile, ApiError> {
    let candidate = TempFile(ssh_dir(ssh)?.join(format!("candidate-{}.known_hosts", token()?)));
    let lines: String = keys.iter().map(|k| format!("{}\n", k.line)).collect();
    let written = {
        use std::io::Write as _;
        use std::os::unix::fs::OpenOptionsExt as _;
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&candidate.0)
            .and_then(|mut f| f.write_all(lines.as_bytes()))
    };
    if let Err(e) = written {
        return Err(ApiError::Web(WebError::Internal(e.to_string())));
    }
    Ok(candidate)
}

/// The exploration roots a new enrolment revision keeps (PLAN Task 27):
/// the host's current record's; for a host without one, the roots the
/// discovery settings saved before they lived in the record; else, and
/// for a record this build cannot read, none.
fn kept_roots(state: &AppState, host_id: &str) -> Result<Vec<String>, ApiError> {
    match state.0.store.host_enrolment(host_id) {
        Ok(Some(e)) => return Ok(e.enrolment.exploration_roots),
        Err(ud_store::StoreError::Corrupt(_)) => return Ok(Vec::new()),
        Ok(None) => {}
        Err(e) => return Err(e.into()),
    }
    Ok(state
        .0
        .store
        .discovery_host(host_id)?
        .map(|h| h.roots)
        .unwrap_or_default())
}

/// Runs the capability probe (DESIGN 14.4; PLAN Task 27) on `spec`
/// through `transport`. Stores nothing.
async fn capability_probe(
    state: &AppState,
    spec: &HostSpec,
    transport: &dyn Transport,
    host_key: Option<String>,
    roots: Vec<String>,
) -> Result<ud_adapters::capability::Probed, ApiError> {
    use ud_adapters::capability::{ProbeDeps, ProbeError, probe};
    let checks = state
        .0
        .checks
        .as_ref()
        .ok_or(ApiError::Unavailable("Checks are not configured"))?;
    let staged = state
        .0
        .store
        .read_helper(&spec.id)?
        .as_ref()
        .and_then(ud_adapters::helper::StagedHelper::from_row);
    let clock = state.0.clock.clone();
    let now = move || clock.now_utc();
    let redactor = state.redactor().clone();
    let contains_secret = move |t: &str| redactor.contains_secret(t);
    // Review P194-C1: only the desk's trusted release is recorded as
    // trusted.
    let trusted = state.0.store.trusted_wrapper()?.map(|t| t.release);
    let deps = ProbeDeps {
        transport,
        env: &checks.env,
        timeout: PROBE_TIMEOUT,
        staged,
        now: &now,
        contains_secret: &contains_secret,
        // PLAN Task 27 Part E: the wrapper is asked with the host's key,
        // when it has one.
        wrapper: Some(ud_adapters::capability::WrapperProbe {
            signer: state,
            redactor: state.redactor().clone(),
            trusted,
        }),
    };
    probe(&deps, spec, host_key, roots).await.map_err(|e| {
        let message = state.redactor().redact(&e.to_string());
        match e {
            // Never the transport's own text (review P143-C1).
            ProbeError::Transport(t) => ApiError::Remote {
                class: transport_class(&t),
                message: transport_message(&t).into(),
            },
            ProbeError::LoginKey(_) => invalid(message),
            ProbeError::Login(_) | ProbeError::Answer(_) => ApiError::Remote {
                class: "capability",
                message,
            },
        }
    })
}

/// The enrolment of `spec` as its card and confirmation give it, with
/// nothing observed of the host (review P421 finding 2): written without
/// `--pi-updates` only in place of a latest revision this build cannot
/// read, so enrolling the host again is its way out. `user` is the
/// dedicated account the confirmation read, `key` the trusted key.
fn card_enrolment(
    spec: &HostSpec,
    user: &str,
    key: &str,
    at: DateTime<Utc>,
) -> Result<ud_core::enrolment::HostEnrolment, ApiError> {
    use ud_core::enrolment::{Destination, EnrolledAccount, HostCapability, HostEnrolment};
    let mut logins = vec![(user.to_owned(), spec.clone())];
    for a in &spec.accounts {
        let login = spec
            .login_as(&a.user)
            .ok_or_else(|| invalid(format!("The host card has no login for {}", a.user)))?;
        logins.push((a.user.clone(), login));
    }
    let accounts = logins
        .iter()
        .enumerate()
        .map(|(i, (name, login))| {
            Ok(EnrolledAccount {
                name: name.clone(),
                dedicated: i == 0,
                login_key_id: ud_adapters::capability::login_key_id(login)
                    .map_err(|e| invalid(e.to_string()))?,
                user_manager: false,
            })
        })
        .collect::<Result<Vec<_>, ApiError>>()?;
    Ok(HostEnrolment {
        host_id: spec.id.clone(),
        destination: Destination::of(spec),
        host_key: Some(key.to_owned()),
        accounts,
        exploration_roots: Vec::new(),
        account_homes: None,
        capability: HostCapability {
            systemd: false,
            wrapper: None,
            wrapper_trusted: false,
            dpkg_repack: false,
            clock_offset_ms: 0,
            observed_at: at,
            separation: None,
            separation_result: None,
        },
    })
}

/// Records `host_id`'s machine identity (PLAN Task 33 Batch 2; DESIGN
/// 15.2.5), first of everything a confirmation or a re-check publishes, and
/// says whether it was another machine than the recorded one, whose
/// bindings and enrolment the store then retired (reviews P416, P417): a
/// machine already enrolled as another host (the same host key or
/// `/etc/machine-id`) is refused as a duplicate, naming that host, and
/// nothing is saved. The host's lock is fixed per host id, so this refusal
/// is what keeps one lock per machine.
fn record_machine(
    state: &AppState,
    host_id: &str,
    host_key: Option<&str>,
    probed: Option<Option<&str>>,
) -> Result<bool, ApiError> {
    let store = &state.0.store;
    let at = state.0.clock.now_utc();
    match match probed {
        Some(machine_id) => store.record_probed_machine(host_id, host_key, machine_id, at),
        None => store.record_host_machine(host_id, host_key, None, at),
    } {
        Ok(replaced) => Ok(replaced),
        Err(ud_store::StoreError::Invalid(why)) => Err(invalid(why)),
        Err(e) => Err(e.into()),
    }
}

/// What the response says about a probed record: the facts it holds and
/// what the probe could not establish, and the host's separation state
/// `d` (PLAN Task 28b Part 2 Batch 1.2). No home directory is listed, only
/// how many.
fn capability_json(p: &ud_adapters::capability::Probed, d: &ud_core::separation::Display) -> Value {
    let e = &p.enrolment;
    json!({
        "systemd": e.capability.systemd,
        "wrapper": p.wrapper.as_str(),
        "wrapper_note": p.wrapper_note,
        "wrapper_sha256": e.capability.wrapper.as_ref().map(|w| w.sha256.clone()),
        "wrapper_trusted": e.capability.wrapper_trusted,
        "dpkg_repack": e.capability.dpkg_repack,
        "paths_read": p.paths_read,
        "clock_offset_ms": e.capability.clock_offset_ms,
        "account_homes": e.account_homes.as_ref().map(Vec::len),
        "accounts": e.accounts.iter().map(|a| json!({
            "name": a.name,
            "dedicated": a.dedicated,
            "login_key_id": a.login_key_id,
            "user_manager": a.user_manager,
        })).collect::<Vec<_>>(),
        "exploration_roots": e.exploration_roots,
        // PLAN Task 28b Part 1: Pi's account, when Part 1's accounts check
        // passed, and why not otherwise.
        "separation": e.capability.separation.as_ref().map(|s| json!({
            "pi_account": s.pi_account,
            "login_key_id": s.login_key_id,
            "user_manager": s.user_manager,
        })),
        "separation_note": p.separation_note,
        // Part 2 Batch 1: the system-item control separation state.
        "separation_result": separation_json(d),
    })
}

/// Re-probes an enrolled host and records the answer under its current
/// host card (PLAN Task 27), with `roots` as its exploration roots, or
/// the ones it keeps. The store keeps the revision when nothing it covers
/// changed, so a new revision means something did. Returns the revision,
/// whether it is new, and the probe's answer. With `shown`, the card must
/// still have that settings digest, the one the owner's page showed
/// (review P412).
pub(crate) async fn recheck_host(
    state: &AppState,
    host_id: &str,
    roots: Option<Vec<String>>,
    shown: Option<&str>,
) -> Result<(i64, bool, ud_adapters::capability::Probed), ApiError> {
    if !state.pi_updates() {
        return Err(ApiError::Unavailable(
            "Re-checking a host's capabilities needs serve --pi-updates",
        ));
    }
    // Taken before anything the record is built from is read (review
    // P142-C1): a later change of roots, key or record refuses the write.
    let started = generation(state);
    let mut capability_started = capability_generation(state);
    let mut machine_started = machine_generation(state, host_id);
    let spec = state
        .0
        .store
        .current_catalog()?
        .and_then(|(_, c)| c.host(host_id).cloned())
        .ok_or_else(|| invalid("Unknown host"))?;
    if let Some(d) = shown
        && state.0.store.destination_token(host_id)?.as_deref() != Some(d)
    {
        return Err(ApiError::Changed(
            "This host's destination changed after its settings were shown; nothing was saved. \
             Reload them."
                .into(),
        ));
    }
    let checks = state
        .0
        .checks
        .as_ref()
        .ok_or(ApiError::Unavailable("Checks are not configured"))?;
    let roots = match roots {
        Some(r) => r,
        None => kept_roots(state, host_id)?,
    };
    let before = match state.0.store.host_enrolment(host_id) {
        Err(StoreError::Corrupt(_)) => None,
        r => r?.map(|e| e.rev),
    };
    // An SSH host is probed through a private `known_hosts` holding only
    // the key with the recorded fingerprint, as enrolment's confirmation
    // is (review P142-C2): a key enrolled meanwhile, for this host or one
    // sharing its destination, cannot answer any probe command.
    let begun = (started, capability_started, machine_started);
    let mut another_first = |first: Option<(u64, u64)>| match first {
        Some((capability, machine)) => {
            capability_started = capability;
            machine_started = machine;
            true
        }
        None => false,
    };
    let (probed, host_key, another) = match (&spec.transport, &state.0.enroll) {
        (HostKind::Local, _) => {
            let transport = checks.transport.as_ref();
            let first = confirm_machine_first(state, &spec, checks, transport, None, begun).await?;
            let another = another_first(first);
            let roots = if another { Vec::new() } else { roots };
            (
                capability_probe(state, &spec, transport, None, roots).await,
                None,
                another,
            )
        }
        (HostKind::Ssh { .. }, Some(ssh)) => {
            let key = state.0.store.host_key(host_id)?.ok_or_else(|| {
                invalid("Enroll this host's key first; the record holds its fingerprint")
            })?;
            let pattern = known_hosts_pattern(&spec).map_err(remote)?;
            let text = std::fs::read_to_string(ssh.known_hosts()).unwrap_or_default();
            let keys: Vec<HostKeyLine> = parse_known_hosts(&text, &pattern)
                .into_iter()
                .filter(|k| k.fingerprint == key.fingerprint)
                .collect();
            if keys.is_empty() {
                return Err(ApiError::Changed(
                    "The host's trusted key is not the one recorded; nothing was probed. \
                     Enroll its key again."
                        .into(),
                ));
            }
            let candidate = trust_file(ssh, &keys)?;
            let pinned = ssh.with_known_hosts(candidate.0.clone());
            let first =
                confirm_machine_first(state, &spec, checks, &pinned, Some(&key.fingerprint), begun)
                    .await?;
            let another = another_first(first);
            let roots = if another { Vec::new() } else { roots };
            let probed =
                capability_probe(state, &spec, &pinned, Some(key.fingerprint.clone()), roots).await;
            drop(pinned);
            drop(candidate);
            (probed, Some(key.fingerprint), another)
        }
        (HostKind::Ssh { .. }, None) => {
            return Err(ApiError::Unavailable(
                "SSH is not available on this installation",
            ));
        }
    };
    let ops = state.0.host_ops.lock().unwrap_or_else(|p| p.into_inner());
    let published = probed.and_then(|probed| {
        unchanged_since(state, *ops, started, &spec)?;
        let recorded_key = state.0.store.host_key(host_id)?.map(|k| k.fingerprint);
        if !generations_kept(state, host_id, capability_started, machine_started)
            || (host_key.is_some() && recorded_key != host_key)
        {
            return Err(changed_during_recheck());
        }
        let mut probed = probed;
        let replaced = record_machine(
            state,
            host_id,
            host_key.as_deref(),
            Some(probed.machine_id.as_deref()),
        )?;
        if probed.machine_id.is_none() && state.0.store.machine_suspended(host_id)? {
            return Err(machine_unread());
        }
        if let Some(d) = shown
            && state.0.store.destination_token(host_id)?.as_deref() != Some(d)
        {
            bump_capability(state);
            bump_machine(state, host_id);
            return Err(ApiError::Changed(
                "This host's destination changed after its settings were shown; nothing was \
                 saved. Reload them."
                    .into(),
            ));
        }
        if replaced || another {
            probed.enrolment.exploration_roots.clear();
        }
        let rev = state
            .0
            .store
            .record_host_enrolment_for(&probed.enrolment, &spec)?;
        bump_capability(state);
        bump_machine(state, host_id);
        Ok((rev, probed))
    });
    match published {
        Ok((rev, probed)) => Ok((rev, before != Some(rev), probed)),
        Err(e) => {
            if machine_generation(state, host_id) == machine_started {
                state.0.store.machine_not_current(host_id)?;
                bump_machine(state, host_id);
            }
            drop(ops);
            Err(e)
        }
    }
}

/// No key, roots or record changed (the capability generation), nor did
/// `host_id`'s machine (its machine generation), since they read
/// `capability` and `machine`. Call with `host_ops` held.
fn generations_kept(state: &AppState, host_id: &str, capability: u64, machine: u64) -> bool {
    capability_generation(state) == capability && machine_generation(state, host_id) == machine
}

fn changed_during_recheck() -> ApiError {
    ApiError::Changed(
        "The host changed during the re-check (a key, its exploration roots, its record or its \
         machine); nothing was saved. Re-check it again."
            .into(),
    )
}

/// Why a Re-check of a host whose recorded machine id did not read saved
/// nothing (review P422 finding 1b): the host's set-up is kept and used
/// for nothing until a Re-check reads the id.
fn machine_unread() -> ApiError {
    ApiError::Remote {
        class: "capability",
        message: "The host's machine id could not be read, so its discovery, read helpers and \
                  request key stay suspended. Re-check it once /etc/machine-id reads."
            .into(),
    }
}

/// A host whose machine is unconfirmed is asked its machine id through
/// `transport` before anything the probe would use (review P422 finding
/// 1b): the id is recorded, which confirms the machine or retires what was
/// bound to it, or the Re-check stops there. `started` holds the host,
/// capability and machine generations the Re-check began at: the id is
/// recorded only while none moved (review P423 A.1). When it met another
/// machine, the capability and machine generations it moved, read under
/// the host lock: what the Re-check then publishes is measured from them.
async fn confirm_machine_first(
    state: &AppState,
    spec: &HostSpec,
    checks: &crate::Checks,
    transport: &dyn Transport,
    host_key: Option<&str>,
    started: (u64, u64, u64),
) -> Result<Option<(u64, u64)>, ApiError> {
    let (started, capability_started, machine_started) = started;
    if !state.0.store.machine_suspended(&spec.id)? {
        return Ok(None);
    }
    let id = ud_adapters::enroll::machine_id(transport, spec, &checks.env, PROBE_TIMEOUT)
        .await
        .ok_or_else(machine_unread)?;
    let ops = state.0.host_ops.lock().unwrap_or_else(|p| p.into_inner());
    unchanged_since(state, *ops, started, spec)?;
    if !generations_kept(state, &spec.id, capability_started, machine_started) {
        return Err(changed_during_recheck());
    }
    if host_key.is_some()
        && state
            .0
            .store
            .host_key(&spec.id)?
            .map(|k| k.fingerprint)
            .as_deref()
            != host_key
    {
        return Err(ApiError::Changed(
            "The host's trusted key changed during the re-check; nothing was saved. Re-check \
             it again."
                .into(),
        ));
    }
    if !record_machine(state, &spec.id, host_key, Some(Some(&id)))? {
        return Ok(None);
    }
    bump_capability(state);
    bump_machine(state, &spec.id);
    Ok(Some((
        capability_generation(state),
        machine_generation(state, &spec.id),
    )))
}

/// Enrolling a suspended host again through the key it trusts, at the
/// machine id recorded for it (review P422 finding 1b): its machine is
/// confirmed before the enrolment's probe, so the probe uses the host's
/// set-up as a Re-check's does. Another key or id is left to the
/// confirmation, which resets the host.
async fn resume_enrolled_machine(
    state: &AppState,
    spec: &HostSpec,
    transport: &dyn Transport,
    key: &str,
) -> Result<(), ApiError> {
    let store = &state.0.store;
    if !store.machine_suspended(&spec.id)?
        || store.host_key(&spec.id)?.map(|k| k.fingerprint).as_deref() != Some(key)
    {
        return Ok(());
    }
    let Some(checks) = state.0.checks.as_ref() else {
        return Ok(());
    };
    let Some(id) =
        ud_adapters::enroll::machine_id(transport, spec, &checks.env, PROBE_TIMEOUT).await
    else {
        return Ok(());
    };
    let _ops = state.0.host_ops.lock().unwrap_or_else(|p| p.into_inner());
    if store.recorded_machine_id(&spec.id)?.as_deref() == Some(id.as_str())
        && store.host_key(&spec.id)?.map(|k| k.fingerprint).as_deref() == Some(key)
    {
        record_machine(state, &spec.id, Some(key), Some(Some(&id)))?;
    }
    Ok(())
}

/// `POST /api/hosts/{id}/capability`, with `--pi-updates`: re-probes the
/// host and records its capability record (PLAN Task 27). A new
/// enrolment revision is written only when something it covers changed.
pub(crate) async fn recheck_capability(
    State(state): State<AppState>,
    _s: OwnerSession,
    SafePath(id): SafePath<String>,
) -> ApiResult {
    let (rev, new_revision, probed) = recheck_host(&state, &id, None, None).await?;
    let spec = state
        .0
        .store
        .current_catalog()?
        .and_then(|(_, c)| c.host(&id).cloned())
        .ok_or_else(|| invalid("Unknown host"))?;
    let d = probe_display(&state, &spec, rev, &probed)?;
    Ok(Json(json!({
        "enrolment_rev": rev,
        "new_revision": new_revision,
        "capability": capability_json(&probed, &d),
    })))
}

/// Re-runs the fixed identity and quoting probes and records the result if
/// the host was not edited meanwhile.
pub(crate) async fn check_identity(
    State(state): State<AppState>,
    _s: OwnerSession,
    SafePath(id): SafePath<String>,
) -> ApiResult {
    let started = generation(&state);
    let cat = state
        .0
        .store
        .current_catalog()?
        .map(|(_, c)| c)
        .ok_or_else(|| invalid("No catalog"))?;
    let spec = cat
        .host(&id)
        .cloned()
        .ok_or_else(|| invalid("Unknown host"))?;
    let checks = state
        .0
        .checks
        .as_ref()
        .ok_or(ApiError::Unavailable("Checks are not configured"))?;
    let transport: &dyn Transport = match (&spec.transport, &state.0.enroll) {
        (HostKind::Local, _) => checks.transport.as_ref(),
        (HostKind::Ssh { .. }, Some(ssh)) => ssh,
        (HostKind::Ssh { .. }, None) => {
            return Err(ApiError::Unavailable(
                "SSH is not available on this installation",
            ));
        }
    };
    let i = probe(&state, &spec, transport).await?;
    {
        let ops = state.0.host_ops.lock().unwrap_or_else(|p| p.into_inner());
        unchanged_since(&state, *ops, started, &spec)?;
        state.0.store.set_host_identity(&id, &i)?;
    }
    Ok(Json(json!({ "user": i.user_name, "uid": i.uid })))
}

/// Stages the read helper on a host (DESIGN 3.7.0): its platform from
/// `uname`, the matching shipped build written by standard input and its
/// hash checked; then recorded, if the host was not edited meanwhile.
pub(crate) async fn stage_read_helper(
    State(state): State<AppState>,
    _s: OwnerSession,
    SafePath(id): SafePath<String>,
) -> ApiResult {
    use ud_adapters::helper::{self, HelperError};
    let started = generation(&state);
    let cat = state
        .0
        .store
        .current_catalog()?
        .map(|(_, c)| c)
        .ok_or_else(|| invalid("No catalog"))?;
    let spec = cat
        .host(&id)
        .cloned()
        .ok_or_else(|| invalid("Unknown host"))?;
    if helper::reads_in_process(&spec) {
        return Err(invalid("This host is read in the desk's own process"));
    }
    let store = &state.0.store;
    let checked = store.account_binding(&spec)?;
    if checked.withdrawn {
        return Err(ApiError::Changed(
            "The host's destination changed since it was enrolled; nothing was staged. Enrol it \
             again."
                .into(),
        ));
    }
    let builds = state
        .0
        .helpers
        .as_ref()
        .ok_or(ApiError::Unavailable("No read helper builds are installed"))?;
    let checks = state
        .0
        .checks
        .as_ref()
        .ok_or(ApiError::Unavailable("Checks are not configured"))?;
    let transport: &dyn Transport = match (&spec.transport, &state.0.enroll) {
        (HostKind::Local, _) => checks.transport.as_ref(),
        (HostKind::Ssh { .. }, Some(ssh)) => ssh,
        (HostKind::Ssh { .. }, None) => {
            return Err(ApiError::Unavailable(
                "SSH is not available on this installation",
            ));
        }
    };
    let fail = |e: HelperError| {
        let message = state.redactor().redact(&e.to_string());
        match e {
            HelperError::Transport(t) => ApiError::Remote {
                class: transport_class(&t),
                message,
            },
            HelperError::NoBuild(_) | HelperError::Platform(_) => invalid(message),
            _ => ApiError::Remote {
                class: "read_helper",
                message,
            },
        }
    };
    let platform = helper::platform(transport, &spec, &checks.env, PROBE_TIMEOUT)
        .await
        .map_err(fail)?;
    let build = builds.load(platform).map_err(fail)?;
    let staged = transport
        .stage_helper(&spec, &build, &checks.env, STAGE_TIMEOUT)
        .await
        .map_err(fail)?;
    let enrolled = checked
        .enrolment
        .as_ref()
        .map(|r| r.enrolment.accounts.clone())
        .unwrap_or_default();
    let control_account = enrolled
        .iter()
        .find(|a| a.dedicated)
        .map(|a| a.name.clone())
        .unwrap_or_default();
    let desk_id = ud_store::desk_machine_id();
    let recorded_id = checked.machine.clone();
    let machine =
        ud_core::identity::DeskMachine::of(false, desk_id.as_deref(), recorded_id.as_deref());
    let mut accounts = Vec::new();
    let mut outcome = Vec::new();
    for a in enrolled.iter().filter(|a| !a.dedicated) {
        let login = spec.login_as(&a.name);
        let s = helper::AccountStaging {
            control: &spec,
            control_account: &control_account,
            account: a,
            login: login.as_ref(),
            machine,
            desk_id: desk_id.as_deref(),
            recorded_id: recorded_id.as_deref(),
        };
        let r = helper::stage_for_account(transport, &s, &build, &checks.env, STAGE_TIMEOUT).await;
        match &r {
            Ok(h) => outcome.push(json!({ "account": a.name, "sha256": h.sha256 })),
            Err(why) => {
                outcome.push(json!({ "account": a.name, "refused": state.redactor().redact(why) }))
            }
        }
        accounts.push((a.name.clone(), r.ok()));
    }
    {
        let ops = state.0.host_ops.lock().unwrap_or_else(|p| p.into_inner());
        unchanged_since(&state, *ops, started, &spec)?;
        let now = state.0.clock.now_utc();
        let rows: Vec<(String, Option<ud_store::ReadHelper>)> = accounts
            .iter()
            .map(|(a, h)| (a.clone(), h.as_ref().map(|h| h.to_row(&id, now))))
            .collect();
        let publication = ud_store::StagePublication {
            control: &staged.to_row(&id, now),
            accounts: &rows,
            checked: &checked,
        };
        if !store.publish_staging(&spec, &publication)? {
            return Err(ApiError::Changed(
                "The host's machine or an account's login key changed while staging; nothing \
                 was saved. Stage again."
                    .into(),
            ));
        }
    }
    Ok(Json(json!({
        "platform": platform.name(),
        "sha256": staged.sha256,
        "accounts": outcome,
    })))
}

// --- records ------------------------------------------------------------------

#[derive(Deserialize)]
pub(crate) struct RecordBody {
    expected_rev: i64,
    record: serde_json::Map<String, Value>,
}

const EDITABLE: [&str; 9] = [
    "id",
    "name",
    "kind",
    "host",
    "parent",
    "coordination_group",
    "about",
    "installed",
    "upstream",
];

/// Records who supplied `section` (DESIGN 3.6): `Some(at)` marks it as
/// the owner's from `at`, `None` removes the entry with the section.
/// Provenance is never taken from the request.
fn set_provenance(t: &mut toml::Table, section: &str, owner_at: Option<&str>) {
    let prov = t
        .entry("provenance")
        .or_insert_with(|| toml::Value::Table(toml::Table::new()));
    let Some(prov) = prov.as_table_mut() else {
        return;
    };
    match owner_at {
        Some(at) => {
            let mut e = toml::Table::new();
            e.insert("source".into(), "owner".into());
            e.insert("at".into(), at.into());
            prov.insert(section.into(), toml::Value::Table(e));
        }
        None => {
            prov.remove(section);
        }
    }
    if prov.is_empty() {
        t.remove("provenance");
    }
}

fn now_rfc3339(state: &AppState) -> String {
    state
        .0
        .clock
        .now_utc()
        .to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// A version-2 card's own fields, editable with `--pi-updates` (PLAN M8).
const EDITABLE_V2: [&str; 4] = ["card_version", "update", "health", "backup"];

/// Adds or edits a record. The installed probe may use built-in templates
/// only; custom commands go through the trust confirmation. With
/// `--pi-updates`, a version-2 card the owner adds or edits is saved only
/// when the card checker passes it (DESIGN 14.2), as `authored_by: owner`
/// and with no attempt limit; without the switch, nothing changes.
pub(crate) async fn upsert_record(
    State(state): State<AppState>,
    _s: OwnerSession,
    SecretJson(b): SecretJson<RecordBody>,
) -> ApiResult {
    let pi_updates = state.0.pi_updates.clone();
    let editable =
        |k: &str| EDITABLE.contains(&k) || (pi_updates.is_some() && EDITABLE_V2.contains(&k));
    if b.record.keys().any(|k| !editable(k)) {
        return Err(invalid("A field in the request cannot be edited here"));
    }
    if let Some(Value::Object(inst)) = b.record.get("installed") {
        let custom = inst.get("template").and_then(Value::as_str) == Some("custom_command")
            || inst
                .keys()
                .any(|k| k == "argv" || k.starts_with("custom_command_"));
        if custom {
            return Err(invalid(
                "Custom commands are set with the trust confirmation, not the record editor",
            ));
        }
    }
    let id = b
        .record
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("The record needs an id"))?
        .to_owned();
    let at = now_rfc3339(&state);
    let edit = |src: &mut CatalogSources| -> Result<(), ApiError> {
        let idx = record_index(src, &id)?;
        let mut t = match idx {
            Some(i) => parse_table(&src.records[i])?,
            None => toml::Table::new(),
        };
        for (k, v) in &b.record {
            let section = ud_core::card::SECTIONS.contains(&k.as_str());
            match json_to_toml(v) {
                Some(tv) => {
                    // Editing a section makes it the owner's; resubmitting
                    // it unchanged keeps its provenance.
                    if section && t.get(k) != Some(&tv) {
                        set_provenance(&mut t, k, Some(&at));
                    }
                    t.insert(k.clone(), tv);
                }
                // `null` removes an optional part.
                None => {
                    if section {
                        set_provenance(&mut t, k, None);
                    }
                    t.remove(k);
                }
            }
        }
        let text = to_toml(&t)?;
        match idx {
            Some(i) => src.records[i] = text,
            None => src.records.push(text),
        }
        Ok(())
    };
    if let Some(http) = pi_updates {
        // The record as it would be saved: a version-2 card goes through
        // the checker first.
        let mut dry = match state.0.store.current_catalog()? {
            Some((rev, cat)) if rev == b.expected_rev => cat.to_sources(),
            None if b.expected_rev == 0 => CatalogSources {
                hosts: String::new(),
                records: Vec::new(),
            },
            Some((rev, _)) => {
                return Err(ApiError::Stale {
                    expected: b.expected_rev,
                    current: rev,
                });
            }
            None => {
                return Err(ApiError::Stale {
                    expected: b.expected_rev,
                    current: 0,
                });
            }
        };
        edit(&mut dry)?;
        let text = record_index(&dry, &id)?
            .map(|i| dry.records[i].clone())
            .unwrap_or_default();
        let v2 = parse_table(&text)?
            .get("card_version")
            .and_then(toml::Value::as_integer)
            == Some(ud_core::machine::CARD_VERSION);
        if v2 {
            return checked_edit(&state, &http, b.expected_rev, &edit, &text).await;
        }
    }
    let rev = edit_catalog(&state, b.expected_rev, edit)?;
    Ok(Json(json!({ "catalog_rev": rev })))
}

/// Saves the owner's version-2 card if the card checker passes it
/// (accepted, or monitor only), in the transaction that records the run.
async fn checked_edit(
    state: &AppState,
    http: &ud_adapters::checker_fetch::CheckerHttp,
    expected_rev: i64,
    edit: &(dyn Fn(&mut CatalogSources) -> Result<(), ApiError> + Sync),
    text: &str,
) -> ApiResult {
    use ud_core::checker::{Author, Verdict};
    let store = &state.0.store;
    let checks = state.0.checks.as_ref().ok_or(ApiError::Unavailable(
        "Checks are not configured, so the card checker cannot run",
    ))?;
    let host_id = parse_table(text)?
        .get("host")
        .and_then(toml::Value::as_str)
        .map(str::to_owned)
        .unwrap_or_default();
    let host = store
        .current_catalog()?
        .and_then(|(_, c)| c.host(&host_id).cloned())
        .ok_or_else(|| invalid(format!("Unknown host {host_id:?}")))?;
    let now = state.0.clock.now_utc();
    // Review P326-C4: the owner's check reads the host as any re-check
    // does, admitted under the host's lock epoch; its evidence is saved
    // (with the catalog) or abandoned in the transaction that ends the read.
    let read = ud_adapters::root::RequestId::random()
        .map_err(|_| ApiError::Unavailable("no random read id"))?;
    let read = read.as_str().to_owned();
    let key = ud_core::machine::machine_lock_key(&host_id);
    if store.admit_read(&read, &key, now)?.is_none() {
        return Err(invalid(
            "The host is busy with an update, a restore or apt maintenance; check the card again \
             once it ends",
        ));
    }
    // A request dropped mid-check (the owner's connection closed) still
    // ends its read; after a normal end there is none left to end.
    let _ended = EndRead(store, &read);
    let prepared = match ud_adapters::checker::prepare(
        store,
        &host,
        text,
        ud_store::CardCheckOrigin::Owner,
        Author::Owner,
        now,
    ) {
        Ok(Ok(p)) => p,
        other => {
            let _ = store.end_read(&read);
            return Err(match other {
                Err(e) => e.into(),
                Ok(Err(ud_store::ClaimRefusal::HostSettingsChanged)) => {
                    invalid(ud_store::HOST_SETTINGS_CHANGED)
                }
                Ok(_) => invalid("The card checker could not start"),
            });
        }
    };
    let overlapped = || {
        invalid(
            "Another operation took the host while the card was checked, so this check's \
             evidence was discarded; check the card again",
        )
    };
    let redactor = state.0.redactor.clone();
    let redact = move |s: &str| redactor.redact(s);
    let pin = crate::pi_runs::desk_pin(state);
    let commands = crate::command_checks::DeskCommands {
        store: &state.0.store,
        env: &checks.env,
        pin: &pin,
        desk_machine: ud_store::desk_machine_id(),
    };
    let deps = ud_adapters::checker::CheckerDeps {
        transport: checks.transport.as_ref(),
        upstream: http,
        installed_fetch: checks.fetch.as_ref(),
        endpoints: &checks.endpoints,
        env: &checks.env,
        timeout: checks.probe_timeout,
        redact: &redact,
        stats: None,
        command: Some(&commands),
        wrapper: Some(ud_adapters::checker_root::WrapperAccess {
            signer: state,
            redactor: state.0.redactor.clone(),
            maintenance: None,
        }),
    };
    let (id, input, result) = ud_adapters::checker::run_prepared(&deps, &host, prepared).await;
    let stored = ud_adapters::checker::input_json(&input);
    if let Verdict::Failed {
        step,
        class,
        reason,
    } = &result.verdict
    {
        let (end, _) = store.finish_card_check_read(
            &read,
            id,
            &stored,
            &result,
            ud_store::OnPass::Nothing,
            text,
            now,
        )?;
        if end == ud_store::ReadEnd::Overlapped {
            return Err(overlapped());
        }
        return Err(ApiError::Checker {
            step: *step,
            class: class.clone(),
            reason: reason.clone(),
        });
    }
    let was_overlapped = std::cell::Cell::new(false);
    let saved = edit_catalog_with(state, expected_rev, edit, |cat| {
        match store.finish_card_check_read(
            &read,
            id,
            &stored,
            &result,
            ud_store::OnPass::Save {
                catalog: cat,
                expected_rev,
            },
            text,
            now,
        )? {
            (ud_store::ReadEnd::Published, Some(o)) => Ok(o.catalog_rev.unwrap_or(expected_rev)),
            _ => {
                was_overlapped.set(true);
                Err(ud_store::StoreError::Invalid(OVERLAPPED.into()))
            }
        }
    });
    match saved {
        Ok(rev) => Ok(Json(json!({
            "catalog_rev": rev,
            "checker": result.verdict.state(),
            "checker_class": match &result.verdict {
                Verdict::MonitorOnly { class, .. } => Some(class.clone()),
                _ => None,
            },
            "checker_reason": match &result.verdict {
                Verdict::MonitorOnly { reason, .. } => Some(reason.clone()),
                _ => None,
            },
        }))),
        Err(e) => {
            // Not saved: the run is recorded all the same, saving nothing,
            // and the read ends with it (an overlapped one already ended,
            // its run abandoned).
            let _ = store.finish_card_check_read(
                &read,
                id,
                &stored,
                &result,
                ud_store::OnPass::Nothing,
                text,
                now,
            );
            if was_overlapped.get() {
                return Err(overlapped());
            }
            Err(e)
        }
    }
}

/// Review P326-C4: why an owner's check saved nothing.
const OVERLAPPED: &str = "the host changed while the card was checked";

/// Ends the owner's check's host read when dropped, if it is still in
/// flight (review P326-C4).
struct EndRead<'a>(&'a ud_store::Store, &'a str);

impl Drop for EndRead<'_> {
    fn drop(&mut self) {
        let _ = self.0.end_read(self.1);
    }
}

pub(crate) async fn delete_record(
    State(state): State<AppState>,
    _s: OwnerSession,
    SafePath(id): SafePath<String>,
    SecretJson(b): SecretJson<RevBody>,
) -> ApiResult {
    let rev = edit_catalog(&state, b.expected_rev, |src| {
        let Some(i) = record_index(src, &id)? else {
            return Err(invalid("Unknown record"));
        };
        src.records.remove(i);
        Ok(())
    })?;
    Ok(Json(json!({ "catalog_rev": rev })))
}

#[derive(Deserialize)]
pub(crate) struct RetireBody {
    expected_rev: i64,
    reason: String,
}

/// Retires a record (DESIGN 3.7.6): it leaves the catalog and the scope in
/// one revision, and the reason is kept so a lister does not offer it again.
/// Unlike other catalog edits it does not go through [`edit_catalog`]: a
/// pure removal adds no catalog text that could show a saved key, and the
/// only new text, the reason, is screened here.
pub(crate) async fn retire_record(
    State(state): State<AppState>,
    _s: OwnerSession,
    SafePath(id): SafePath<String>,
    SecretJson(b): SecretJson<RetireBody>,
) -> ApiResult {
    // The reason is stored and shown, so it may not hold a saved key.
    if state.redactor().contains_secret(&b.reason) {
        return Err(invalid("The reason may not contain a saved key"));
    }
    let now = state.0.clock.now_utc();
    let rev = state
        .0
        .store
        .retire_record(&id, &b.reason, Actor::Owner, b.expected_rev, now)?;
    Ok(Json(json!({ "catalog_rev": rev })))
}

#[derive(Deserialize)]
pub(crate) struct CustomBody {
    expected_rev: i64,
    argv: Vec<String>,
    version_regex: Option<String>,
    #[serde(default)]
    acknowledged: bool,
}

/// Trusts a raw argv as a record's installed probe (DESIGN 3.1 tier 2):
/// the owner saw the warning, confirmed it, and authenticated recently.
pub(crate) async fn set_custom_command(
    State(state): State<AppState>,
    _auth: RecentAuth,
    SafePath(id): SafePath<String>,
    SecretJson(b): SecretJson<CustomBody>,
) -> ApiResult {
    if !b.acknowledged {
        return Err(invalid(
            "Confirm that you read the warning: this command runs with the full rights of the host account",
        ));
    }
    let at = state
        .0
        .clock
        .now_utc()
        .to_rfc3339_opts(SecondsFormat::Secs, true);
    let cc = CustomCommand::with_parser(
        b.argv,
        Some("owner"),
        Some(&at),
        b.version_regex.as_deref().filter(|r| !r.is_empty()),
    )
    .map_err(invalid)?;
    // Bind the trust to the record's current execution context.
    let cat = state
        .0
        .store
        .current_catalog()?
        .map(|(_, c)| c)
        .ok_or_else(|| invalid("No catalog"))?;
    let host = cat
        .record(&id)
        .map(|r| r.host.clone())
        .ok_or_else(|| invalid("Unknown record"))?;
    let context = cat
        .trust_context(&host)
        .ok_or_else(|| invalid("Unknown host"))?;
    let table = Template::Custom(cc.for_context(&context)).to_table();
    let rev = edit_catalog(&state, b.expected_rev, |src| {
        let Some(i) = record_index(src, &id)? else {
            return Err(invalid("Unknown record"));
        };
        let mut t = parse_table(&src.records[i])?;
        // Renewing trust in the same command (argv and parser) keeps who
        // wrote it; a different command is the owner's.
        let old = t.get("installed").cloned();
        let same = |k: &str| old.as_ref().and_then(|o| o.get(k)) == table.get(k);
        let unchanged = old
            .as_ref()
            .and_then(|o| o.get("template"))
            .and_then(toml::Value::as_str)
            == Some("custom_command")
            && same("argv")
            && same("version_regex");
        t.insert("installed".into(), toml::Value::Table(table));
        if !unchanged {
            set_provenance(&mut t, "installed", Some(&at));
        }
        src.records[i] = to_toml(&t)?;
        Ok(())
    })?;
    Ok(Json(json!({ "catalog_rev": rev })))
}

// --- discovery and suggestions --------------------------------------------------

#[derive(Deserialize)]
pub(crate) struct DiscoverBody {
    template: String,
    /// `brew_list` only: one of the standard Homebrew prefixes.
    prefix: Option<String>,
}

/// Runs one bounded listing on a host and stores unsaved suggestions.
/// Never changes the catalog or scope.
pub(crate) async fn discover(
    State(state): State<AppState>,
    _s: OwnerSession,
    SafePath(id): SafePath<String>,
    SecretJson(b): SecretJson<DiscoverBody>,
) -> ApiResult {
    use ud_adapters::discovery::{DiscoveryTemplate, discover};
    let Some(t) = DiscoveryTemplate::parse(&b.template) else {
        return Err(invalid(
            "Discovery template must be npm_global_list, dpkg_list, pip_list or brew_list",
        ));
    };
    let checks = state
        .0
        .checks
        .as_ref()
        .ok_or(ApiError::Unavailable("Checks are not configured"))?;
    let cat = state
        .0
        .store
        .current_catalog()?
        .map(|(_, c)| c)
        .ok_or_else(|| invalid("No catalog"))?;
    let host = cat
        .host(&id)
        .cloned()
        .ok_or_else(|| invalid("Unknown host"))?;
    if state.0.store.enrolment_withdrawn(&host)? {
        return Err(ApiError::Changed(
            "Enrol this host again before discovery.".into(),
        ));
    }
    let brew = match b.prefix {
        Some(prefix) => Some(ud_adapters::discovery::BrewSource {
            prefix,
            staged: state
                .0
                .store
                .read_helper(&host.id)?
                .as_ref()
                .and_then(ud_adapters::helper::StagedHelper::from_row),
        }),
        None => None,
    };
    let found = discover(
        &host,
        false,
        t,
        checks.transport.as_ref(),
        &checks.env,
        PROBE_TIMEOUT,
        brew,
    )
    .await
    .map_err(|e| match e {
        ud_adapters::discovery::DiscoveryError::Transport(t) => ApiError::Remote {
            class: transport_class(&t),
            message: state.redactor().redact(&t.to_string()),
        },
        e @ (ud_adapters::discovery::DiscoveryError::Prefix(_)
        | ud_adapters::discovery::DiscoveryError::SystemContext) => invalid(e),
        other => ApiError::Remote {
            class: "discovery",
            message: state.redactor().redact(&other.to_string()),
        },
    })?;
    // Shared with the assistant's `ud_discovery_run`.
    let retired = state.0.store.retirements()?;
    let ud_adapters::discovery::Screened {
        fresh,
        withheld,
        retired,
    } = ud_adapters::discovery::screen(found.suggestions, &cat, &retired, state.redactor());
    let added = state
        .0
        .store
        .add_suggestions(&fresh, state.0.clock.now_utc())?;
    Ok(Json(json!({
        "added": added,
        "capped": found.capped,
        "skipped": found.skipped,
        "unreadable": found.unreadable,
        "uncertain": found.uncertain,
        "withheld": withheld,
        "retired": retired,
    })))
}

fn current_trust_context(state: &AppState, host: &str) -> Result<String, ApiError> {
    state
        .0
        .store
        .current_catalog()?
        .and_then(|(_, c)| c.trust_context(host))
        .ok_or_else(|| invalid("Unknown host"))
}

#[derive(Deserialize)]
pub(crate) struct AckBody {
    #[serde(default)]
    acknowledged: bool,
}

/// Trusts one proposed command of an unsaved suggestion (DESIGN 3.1 tier
/// 2): the owner saw it verbatim with the warning, confirmed, and
/// authenticated recently. The trust is bound to the whole command and the
/// host's current execution context.
pub(crate) async fn trust_proposed_command(
    State(state): State<AppState>,
    _auth: RecentAuth,
    SafePath((id, cid)): SafePath<(i64, String)>,
    SecretJson(b): SecretJson<AckBody>,
) -> ApiResult {
    if !b.acknowledged {
        return Err(invalid(
            "Confirm that you read the warning: this command runs with the full rights of the host account",
        ));
    }
    let stored = state
        .0
        .store
        .suggestion(id)?
        .ok_or_else(|| invalid("Unknown suggestion"))?;
    if stored.status != "unsaved" {
        return Err(invalid("This suggestion was already accepted or dismissed"));
    }
    let s = stored.suggestion;
    if stored.remedy.is_some() {
        ud_core::suggestion::validate_remedy(&s).map_err(invalid)?;
    } else {
        ud_core::suggestion::validate(&s, &ProbeRegistry::builtin()).map_err(invalid)?;
    }
    let cmd = s
        .proposed
        .iter()
        .find(|p| p.spec.id == cid)
        .ok_or_else(|| invalid("Unknown proposed command"))?;
    let ctx = current_trust_context(&state, &s.host)?;
    if cmd.execution_context != ctx {
        return Err(invalid(
            "The host or account changed since this command was proposed; it cannot be trusted for the new one",
        ));
    }
    let trust = ud_core::suggestion::CommandTrust {
        at: state.0.clock.now_utc(),
        digest: cmd.spec.trust_digest(&ctx),
    };
    if !state.0.store.trust_proposed(id, &cid, &trust)? {
        return Err(invalid("This suggestion was already accepted or dismissed"));
    }
    Ok(Json(json!({ "ok": true })))
}

/// Accepting re-validates the stored suggestion and adds its record as a
/// new catalog revision. Every proposed command must be trusted, unchanged,
/// for the host's current execution context. The record is not in scope
/// until scope is saved.
pub(crate) async fn accept_suggestion(
    State(state): State<AppState>,
    _s: OwnerSession,
    SafePath(id): SafePath<i64>,
    SecretJson(b): SecretJson<RevBody>,
) -> ApiResult {
    let stored = state
        .0
        .store
        .suggestion(id)?
        .ok_or_else(|| invalid("Unknown suggestion"))?;
    if stored.status != "unsaved" {
        return Err(invalid("This suggestion was already accepted or dismissed"));
    }
    if let Some(remedy) = stored.remedy.clone() {
        return accept_remedy(&state, id, stored, remedy, b.expected_rev);
    }
    let s = stored.suggestion;
    ud_core::suggestion::validate(&s, &ProbeRegistry::builtin()).map_err(invalid)?;
    let trust = state.0.store.proposed_trust(id)?;
    let ctx = if s.proposed.is_empty() {
        String::new()
    } else {
        current_trust_context(&state, &s.host)?
    };
    let assistant_at =
        (s.source == ud_core::suggestion::SuggestionSource::Assistant).then_some(stored.created_at);
    let record = s
        .accepted_record(&trust, &ctx, assistant_at)
        .map_err(invalid)?;
    // The catalog save, the decision and consuming the trust commit
    // together, and only if the suggestion and its trust are as validated.
    let now = state.0.clock.now_utc();
    let rev = edit_catalog_with(
        &state,
        b.expected_rev,
        |src| {
            if record_index(src, &s.record_id)?.is_some() {
                return Err(invalid(format!(
                    "A record {:?} already exists",
                    s.record_id
                )));
            }
            src.records.push(record);
            Ok(())
        },
        |cat| {
            state
                .0
                .store
                .accept_suggestion(id, &trust, cat, b.expected_rev, now)
        },
    )?;
    Ok(Json(
        json!({ "catalog_rev": rev, "record_id": s.record_id }),
    ))
}

/// Accepting a remedy (DESIGN 5.3 point 9): its record, which must still
/// be on the host the remedy was proposed for, gains a `[remedy]` section
/// whose custom steps are built from the trusted commands exactly as a new
/// record's are. The record's update plan is unchanged. The store installs
/// the obligations and supersedes open plans in the catalog's transaction.
fn accept_remedy(
    state: &AppState,
    id: i64,
    stored: ud_store::StoredSuggestion,
    remedy: ud_store::RemedyFor,
    expected_rev: i64,
) -> ApiResult {
    let s = stored.suggestion;
    ud_core::suggestion::validate_remedy(&s).map_err(invalid)?;
    let trust = state.0.store.proposed_trust(id)?;
    let ctx = current_trust_context(state, &s.host)?;
    let built: toml::Table = s
        .accepted_record(&trust, &ctx, Some(stored.created_at))
        .map_err(invalid)?
        .parse()
        .map_err(|_| invalid("The remedy could not be built"))?;
    let steps = built
        .get("update_plan")
        .and_then(|p| p.get("custom_steps"))
        .cloned()
        .ok_or_else(|| invalid("The remedy has no update step"))?;
    let remedy_id = format!("remedy-{id}");
    let now = state.0.clock.now_utc();
    let rev = edit_catalog_with(
        state,
        expected_rev,
        |src| {
            let Some(i) = record_index(src, &s.record_id)? else {
                return Err(invalid("The remedy's record is no longer in the catalog"));
            };
            let mut t = parse_table(&src.records[i])?;
            if t.get("host").and_then(toml::Value::as_str) != Some(s.host.as_str()) {
                return Err(invalid("The remedy's record moved to another host"));
            }
            if t.contains_key("remedy") {
                return Err(invalid(
                    "This record already has a remedy; delete it in the record editor first",
                ));
            }
            let mut rt = toml::Table::new();
            rt.insert("id".into(), remedy_id.as_str().into());
            rt.insert("batch".into(), remedy.batch.as_str().into());
            rt.insert("item".into(), remedy.item.as_str().into());
            rt.insert("custom_steps".into(), steps);
            t.insert("remedy".into(), rt.into());
            src.records[i] = to_toml(&t)?;
            Ok(())
        },
        |cat| {
            state
                .0
                .store
                .accept_remedy(id, &trust, cat, expected_rev, &remedy_id, now)
        },
    )?;
    Ok(Json(json!({
        "catalog_rev": rev,
        "record_id": s.record_id,
        "remedy_id": remedy_id,
    })))
}

#[derive(Deserialize)]
pub(crate) struct DismissNotice {
    notice: i64,
}

/// `POST /api/hosts/{id}/reset-notice/dismiss`: the owner has seen the
/// host's reset notice `notice` (review P422 finding 1d). A later reset
/// is another notice, which stays (review P423 A.2).
pub(crate) async fn dismiss_reset_notice(
    State(state): State<AppState>,
    _s: OwnerSession,
    SafePath(id): SafePath<String>,
    SecretJson(body): SecretJson<DismissNotice>,
) -> ApiResult {
    let dismissed = state.0.store.dismiss_reset_notice(&id, body.notice)?;
    Ok(Json(json!({ "ok": true, "dismissed": dismissed })))
}

pub(crate) async fn dismiss_suggestion(
    State(state): State<AppState>,
    _s: OwnerSession,
    SafePath(id): SafePath<i64>,
) -> ApiResult {
    if !state
        .0
        .store
        .decide_suggestion(id, false, state.0.clock.now_utc())?
    {
        return Err(invalid("This suggestion was already accepted or dismissed"));
    }
    Ok(Json(json!({ "ok": true })))
}

/// Attests a custom step's pair (DESIGN 4.2): the owner states that its
/// candidate and collateral commands model what the step installs and
/// changes. A separate act from trusting each command; needs recent
/// authentication, a complete pair and every member trusted for the
/// record's current execution context.
pub(crate) async fn attest_pair(
    State(state): State<AppState>,
    _auth: RecentAuth,
    SafePath((id, sid)): SafePath<(String, String)>,
    SecretJson(b): SecretJson<RevAckBody>,
) -> ApiResult {
    if !b.acknowledged {
        return Err(invalid(
            "Confirm the attestation: Update Desk cannot verify that the candidate check reflects what the update command installs",
        ));
    }
    let cat = state
        .0
        .store
        .current_catalog()?
        .map(|(_, c)| c)
        .ok_or_else(|| invalid("No catalog"))?;
    let rec = cat.record(&id).ok_or_else(|| invalid("Unknown record"))?;
    let ctx = cat
        .trust_context(&rec.host)
        .ok_or_else(|| invalid("Unknown host"))?;
    // A custom step of the update plan, or of an accepted remedy (DESIGN
    // 5.3 point 9).
    let in_plan = rec
        .update_plan
        .as_ref()
        .and_then(|p| p.custom_steps.iter().find(|s| s.id == sid));
    let in_remedy = rec
        .remedy
        .as_ref()
        .and_then(|m| m.custom_steps.iter().find(|s| s.id == sid));
    let section = if in_plan.is_some() {
        "update_plan"
    } else {
        "remedy"
    };
    let mut step = in_plan
        .or(in_remedy)
        .cloned()
        .ok_or_else(|| invalid("Unknown custom step"))?;
    step.attest(&ctx, state.0.clock.now_utc())
        .map_err(invalid)?;
    let rev = edit_catalog(&state, b.expected_rev, |src| {
        let Some(i) = record_index(src, &id)? else {
            return Err(invalid("Unknown record"));
        };
        let mut t = parse_table(&src.records[i])?;
        let steps = t
            .get_mut(section)
            .and_then(|p| p.get_mut("custom_steps"))
            .and_then(toml::Value::as_array_mut)
            .ok_or_else(|| invalid("The record has no custom steps"))?;
        let slot = steps
            .iter_mut()
            .find(|s| s.get("id").and_then(toml::Value::as_str) == Some(sid.as_str()))
            .ok_or_else(|| invalid("Unknown custom step"))?;
        // The attestation is the owner's act; the commands keep their
        // provenance (an assistant proposal stays labelled as such).
        *slot = toml::Value::Table(step.to_table());
        src.records[i] = to_toml(&t)?;
        Ok(())
    })?;
    Ok(Json(json!({ "catalog_rev": rev })))
}

#[derive(Deserialize)]
pub(crate) struct RevAckBody {
    expected_rev: i64,
    #[serde(default)]
    acknowledged: bool,
}

// --- schedule -------------------------------------------------------------------

#[derive(Deserialize)]
pub(crate) struct ScheduleBody {
    expected_rev: i64,
    time_of_day: Option<String>,
    tz: Option<String>,
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    unset: bool,
}

/// Sets or unsets the daily check schedule. The timezone is the owner's
/// explicit IANA choice; nothing is inferred.
pub(crate) async fn save_schedule(
    State(state): State<AppState>,
    _s: OwnerSession,
    SecretJson(b): SecretJson<ScheduleBody>,
) -> ApiResult {
    let spec = if b.unset {
        None
    } else {
        let time = b
            .time_of_day
            .as_deref()
            .and_then(|t| chrono::NaiveTime::parse_from_str(t, "%H:%M").ok())
            .ok_or_else(|| invalid("Choose a time of day (HH:MM)"))?;
        let tz =
            b.tz.filter(|t| !t.is_empty())
                .ok_or_else(|| invalid("Choose a timezone"))?;
        Some(ud_store::ScheduleSpec {
            time_of_day: time,
            tz,
            enabled: b.enabled,
        })
    };
    let s = state.0.store.set_schedule_at(
        spec,
        Actor::Owner,
        b.expected_rev,
        state.0.clock.now_utc(),
    )?;
    Ok(Json(json!({ "schedule_rev": s.rev() })))
}

/// A file removed when dropped: on return, on error, on request
/// cancellation and on unwinding.
struct TempFile(std::path::PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, mpsc};
    use ud_core::clock::{Clock, TestClock};

    /// Review P36-C1: a key saved while a catalog edit is being saved waits
    /// for it, so the check before the save saw every key there is.
    #[test]
    fn key_saves_wait_for_catalog_saves() {
        let key = "SyntheticConcurrentCatalog42";
        let d = tempfile::Builder::new()
            .permissions(
                <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700),
            )
            .tempdir()
            .unwrap();
        let store = Arc::new(ud_store::Store::open(&d.path().join("state")).unwrap());
        let clock = Arc::new(TestClock::new(chrono::Utc::now()));
        let state = AppState::new(
            store.clone(),
            clock.clone(),
            crate::WebConfig {
                origin: "http://127.0.0.1".into(),
                secure_cookies: false,
            },
            None,
        )
        .with_secrets(crate::SecretHome::Given(Arc::new(
            ud_secrets::memory::MemoryStore::new(),
        )));
        let worker_state = state.clone();
        let (go_tx, go_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            go_rx.recv_timeout(Duration::from_secs(10)).unwrap();
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let body = serde_json::from_value(json!({
                "expected_rev": 0,
                "provider": "openai-compatible",
                "model": "demo-model",
                "base_url": "https://llm.example/v1",
                "api_key": key
            }))
            .unwrap();
            let auth = RecentAuth(OwnerSession {
                id_hash: "synthetic".into(),
                csrf_token: "synthetic".into(),
                auth_at: clock.now_utc(),
            });
            let result = rt.block_on(crate::routes::settings::configure(
                State(worker_state),
                auth,
                SecretJson(body),
            ));
            assert!(result.is_ok(), "configure failed");
            done_tx.send(()).unwrap();
        });
        let mut key_saved_first = false;
        let result = edit_catalog_with(
            &state,
            0,
            |src| {
                src.hosts = format!(
                    "[[host]]\nid = \"race-host\"\nname = \"{key}\"\ntransport = \"local\"\n"
                );
                Ok(())
            },
            |cat| {
                // Let the key save start now, and give it time to finish.
                go_tx.send(()).unwrap();
                key_saved_first = done_rx.recv_timeout(Duration::from_secs(2)).is_ok();
                store.save_catalog(cat, Actor::Owner, 0)
            },
        );
        assert!(result.is_ok());
        assert!(!key_saved_first, "a key was saved during a catalog save");
        if !key_saved_first {
            done_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        }
        worker.join().unwrap();
        assert!(
            store
                .current_config()
                .unwrap()
                .unwrap()
                .credential
                .is_some()
        );
    }
}

#[cfg(test)]
mod separation_tests {
    use super::separation_json;
    use crate::view::SeparationRow;
    use ud_core::admission::{Admission, Missing, Route};
    use ud_core::enrolment::ProfileRef;
    use ud_core::separation::{self as sep, AccountLine, AccountStatus, Display, HostState};

    fn at() -> chrono::DateTime<chrono::Utc> {
        chrono::DateTime::from_timestamp(1_800_000_000, 0).unwrap()
    }

    fn profile() -> ProfileRef {
        ProfileRef {
            name: "debian13-stock".into(),
            version: 1,
            family: "cloud".into(),
        }
    }

    fn accounts() -> Vec<AccountLine> {
        let line = |name: &str, status| AccountLine {
            name: name.into(),
            uid: Some(1001),
            status,
        };
        vec![
            line(
                "alice",
                AccountStatus::Admission(Admission::NoListedTrigger),
            ),
            line(
                "bob",
                AccountStatus::Admission(Admission::CheckedAuthority { route: Route::Sudo }),
            ),
            line(
                "carol",
                AccountStatus::Admission(Admission::Unknown {
                    missing: Missing::NoSealedResult,
                }),
            ),
        ]
    }

    /// DESIGN 15.6 (A9, Stage 1: hide): whatever the host's recorded state,
    /// its answer and its row show the evidence labels of its readings
    /// (15.2.4's *Account evidence*) and no separation wording: no state, no
    /// label, no limits, no account admission lines, no trust assumption.
    #[test]
    fn a_host_shows_its_evidence_labels_and_no_separation_wording() {
        let states = [
            HostState::Passed {
                profile: profile(),
                checked_at: at(),
            },
            HostState::Refused {
                reason: sep::ROUTES_NOT_BUILT.into(),
                profile: Some(profile()),
                checked_at: Some(at()),
            },
            HostState::Unknown {
                missing: "the installed root wrapper answers no separation check".into(),
            },
            HostState::Stale {
                checked_at: Some(at()),
                why: "the host's settings changed since".into(),
            },
            HostState::Local,
        ];
        for state in states {
            for labelled in [true, false] {
                let name = state.as_str();
                let d = Display {
                    accounts: accounts(),
                    state: state.clone(),
                    notes: if labelled {
                        vec![sep::TRANSPORT_EVIDENCE_LABEL]
                    } else {
                        Vec::new()
                    },
                };
                let v = separation_json(&d);
                let row = SeparationRow::of(&d);
                let html = row.html().unwrap();
                let labels = if labelled {
                    serde_json::json!([sep::TRANSPORT_EVIDENCE_LABEL])
                } else {
                    serde_json::json!([])
                };
                assert_eq!(
                    v,
                    serde_json::json!({ "evidence_labels": labels }),
                    "{name}"
                );
                assert_eq!(
                    html.contains(sep::TRANSPORT_EVIDENCE_LABEL),
                    labelled,
                    "{html}"
                );
                for words in [
                    "separation",
                    "monitor only",
                    "watch-only",
                    "Trust assumption",
                    sep::PASSED_LABEL,
                    sep::TRUST_ASSUMPTION,
                    sep::POLKIT_SCOPE,
                    sep::LIMITS[0].text,
                    "Checked authority",
                ] {
                    assert!(!html.contains(words), "{name}: {words}: {html}");
                    assert!(!v.to_string().contains(words), "{name}: {words}: {v}");
                }
            }
        }
    }
}
