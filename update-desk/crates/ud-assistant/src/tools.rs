//! The assistant's tool socket (DESIGN 7.4; PLAN Task 16). The Pi
//! extension calls these tools over a Unix socket with the launch's token;
//! nothing else is reachable from the child. The router has no approval,
//! settings, credential, catalog, host, suggestion-acceptance, scope or
//! schedule handler: proposals become drafts and suggestions the owner
//! reviews, and the only work it causes is a built-in-template re-check, a
//! discovery, or the next step of a batch the owner approved and delegated
//! to this launch (`ud_step_next`, DESIGN 5.3). The one exception, behind
//! `--pi-updates` (PLAN Task 25): a version-2 card in `ud_record_suggest`
//! is accepted or refused by the deterministic card checker (DESIGN 14.2),
//! never by the model; the router still has no route that accepts a
//! suggestion.
//!
//! Every response is redacted value by value and capped at
//! [`MAX_RESPONSE`] bytes after redaction (review P40-C1: never the other
//! way round).

use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::oneshot;
use ud_adapters::fetch::HttpFetch;
use ud_adapters::runner::{CheckContext, run_check};
use ud_adapters::transport::{FixedEnv, Transport};
use ud_adapters::upstream::Endpoints;
use ud_core::catalog::{Catalog, Kind};
use ud_core::clock::Clock;
use ud_core::evidence::{Axis, CheckOrigin};
use ud_core::redact::Redactor;
use ud_core::status::{AxisState, AxisView, Decision, Freshness, derive};
use ud_core::templates::ProbeRegistry;
use ud_exec::StepStart;
use ud_store::{AdmitRefusal, CheckScope, DraftItem, ReportOutcome, Store};

/// The tools of DESIGN 7.4.
pub const TOOLS: [&str; 13] = [
    "ud_inventory_list",
    "ud_record_get",
    "ud_evidence_get",
    "ud_release_notes_get",
    "ud_batch_get",
    "ud_recheck_request",
    "ud_discovery_run",
    "ud_host_explore",
    "ud_docs_fetch",
    "ud_record_suggest",
    "ud_update_propose",
    "ud_item_report",
    "ud_step_next",
];

/// The most a response may be, after redaction.
pub const MAX_RESPONSE: usize = 32 * 1024;

/// The most a request may be.
pub const MAX_REQUEST: usize = 64 * 1024;

/// Every path the router serves: one per tool, and the handshake.
pub fn routes() -> Vec<String> {
    std::iter::once("/handshake".to_owned())
        .chain(TOOLS.iter().map(|t| format!("/tools/{t}")))
        .collect()
}

/// What a re-check and a discovery need.
pub struct ToolChecks {
    pub transport: Arc<dyn Transport>,
    pub fetch: Arc<dyn HttpFetch>,
    /// Documentation lookup's fetcher: no redirects, public addresses only
    /// (`ReqwestFetch::for_docs`).
    pub docs: Arc<dyn HttpFetch>,
    pub endpoints: Endpoints,
    pub env: FixedEnv,
    pub probe_timeout: Duration,
}

/// Re-check budget: one per record per five minutes, twenty an hour. It
/// belongs to the process, not to a launch, so a new session does not
/// reset it.
#[derive(Debug, Default)]
pub struct RecheckBudget {
    per_record: HashMap<String, Instant>,
    recent: VecDeque<Instant>,
}

const PER_RECORD: Duration = Duration::from_secs(5 * 60);
const PER_HOUR: usize = 20;
const HOUR: Duration = Duration::from_secs(3600);

impl RecheckBudget {
    /// Takes one re-check of `record` at `now`, if the budget allows it.
    fn take(&mut self, record: &str, now: Instant) -> bool {
        while self
            .recent
            .front()
            .is_some_and(|t| now.duration_since(*t) >= HOUR)
        {
            self.recent.pop_front();
        }
        if self.recent.len() >= PER_HOUR
            || self
                .per_record
                .get(record)
                .is_some_and(|t| now.duration_since(*t) < PER_RECORD)
        {
            return false;
        }
        self.per_record.insert(record.to_owned(), now);
        self.recent.push_back(now);
        true
    }
}

/// What the tools work with; shared with the owner's side where it must be
/// (one check at a time, one re-check budget).
pub struct ToolDeps {
    pub root_signer: Option<Arc<dyn ud_adapters::checker_root::CheckSigner>>,
    pub store: Arc<Store>,
    pub clock: Arc<dyn Clock>,
    pub redactor: Arc<Redactor>,
    pub checks: Option<ToolChecks>,
    /// The same flag the owner's *Run check now* takes, so checks never
    /// overlap.
    pub check_gate: Arc<AtomicBool>,
    pub budget: Arc<Mutex<RecheckBudget>>,
    /// The desk's supervisor, shared by every launch: `None` where updating
    /// is not configured.
    pub supervisor: Option<Arc<ud_exec::Supervisor>>,
    /// With `--pi-updates` (PLAN M8): the card checker's HTTPS client, and
    /// `ud_record_suggest` accepts version-2 cards through the checker.
    /// `None`: suggestions are the owner's to accept, as before.
    pub pi_updates: Option<Arc<ud_adapters::checker_fetch::CheckerHttp>>,
}

/// The extension's report from `session_start`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Handshake {
    pub active_tools: Vec<String>,
}

/// The launch's token. It is never shown; `as_str` is for the child's
/// environment only.
pub struct ToolToken(String);

impl ToolToken {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for ToolToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ToolToken(..)")
    }
}

struct Inner {
    deps: ToolDeps,
    launch_id: String,
    token: String,
    /// False once the child has exited: every request is refused. Every
    /// tool's own store write and every re-check start happens under its
    /// read lock, and `retire` takes its write lock, so once `retire`
    /// returns no tool writes and no re-check starts (review P46-C4). A
    /// re-check started before still writes its results until it ends;
    /// shutdown waits for it (`drain`, review P47-C3).
    alive: RwLock<bool>,
    handshake: Mutex<Option<oneshot::Sender<Handshake>>>,
    handshaken: AtomicBool,
    /// Re-checks started by this launch, drained at shutdown.
    rechecks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

/// The router's state.
#[derive(Clone)]
pub struct ToolState(Arc<Inner>);

impl ToolState {
    /// A state for `launch_id` with a fresh 256-bit token, and the receiver
    /// of the extension's handshake.
    pub fn new(
        deps: ToolDeps,
        launch_id: &str,
    ) -> std::io::Result<(ToolState, ToolToken, oneshot::Receiver<Handshake>)> {
        let token = new_token()?;
        let (tx, rx) = oneshot::channel();
        Ok((
            ToolState(Arc::new(Inner {
                deps,
                launch_id: launch_id.to_owned(),
                token: token.clone(),
                alive: RwLock::new(true),
                handshake: Mutex::new(Some(tx)),
                handshaken: AtomicBool::new(false),
                rechecks: Mutex::new(Vec::new()),
            })),
            ToolToken::new(token),
            rx,
        ))
    }

    /// Refuses every later request: the child has exited.
    /// Refuses every later request and write; returns once any write in
    /// progress has finished.
    pub fn retire(&self) {
        *self.0.alive.write().unwrap_or_else(|e| e.into_inner()) = false;
    }

    /// Waits for the re-checks this launch started; each is bounded by its
    /// probes' timeouts, and records its results and finish like any check.
    pub async fn drain(&self) {
        let tasks = std::mem::take(&mut *lock(&self.0.rechecks));
        for t in tasks {
            let _ = t.await;
        }
    }

    fn alive(&self) -> bool {
        *self.0.alive.read().unwrap_or_else(|e| e.into_inner())
    }

    /// Runs `f` (a store write) only while the session lives (review
    /// P46-C4).
    fn mutate<T>(&self, f: impl FnOnce() -> Result<T, ToolError>) -> Result<T, ToolError> {
        let g = self.0.alive.read().unwrap_or_else(|e| e.into_inner());
        if !*g {
            return Err(ended());
        }
        f()
    }
}

/// A fresh 256-bit token, as hex.
pub(crate) fn new_token() -> std::io::Result<String> {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).map_err(|_| std::io::Error::other("no randomness"))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

impl ToolToken {
    pub(crate) fn new(token: String) -> ToolToken {
        ToolToken(token)
    }
}

fn ended() -> ToolError {
    ToolError(StatusCode::GONE, Cow::Borrowed("This session has ended"))
}

/// Holds the shared check flag; released however the holder ends
/// (review P46-C3).
struct GateGuard(Arc<AtomicBool>);

impl Drop for GateGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Every decoded string value and key in `v` checked for a saved key, as
/// stored, not the serialized text, whose escaping hides encoded forms
/// (review P46-C2).
pub(crate) fn holds_secret(v: &Value, r: &Redactor) -> bool {
    match v {
        Value::String(s) => r.contains_secret(s),
        Value::Array(a) => a.iter().any(|x| holds_secret(x, r)),
        Value::Object(o) => o
            .iter()
            .any(|(k, x)| r.contains_secret(k) || holds_secret(x, r)),
        _ => false,
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A refusal: a fixed message, never the request's content.
pub(crate) fn refuse(status: StatusCode, message: &str) -> Response {
    (status, axum::Json(json!({ "error": message }))).into_response()
}

/// Compares in time independent of where the inputs differ.
pub(crate) fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn authorized(state: &ToolState, headers: &HeaderMap) -> bool {
    if !state.alive() {
        return false;
    }
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|t| same(t.as_bytes(), state.0.token.as_bytes()))
}

/// Every string in `v` passed through the redactor; keys are the tools'
/// own field names and stay.
fn redact_value(v: &mut Value, r: &Redactor) {
    match v {
        Value::String(s) => *s = r.redact(s),
        Value::Array(a) => a.iter_mut().for_each(|x| redact_value(x, r)),
        Value::Object(o) => o.values_mut().for_each(|x| redact_value(x, r)),
        _ => {}
    }
}

/// The response body: redacted value by value, then capped. Over the cap,
/// the start of the redacted JSON text is returned as a string with
/// `truncated: true`.
pub(crate) fn finish(mut v: Value, r: &Redactor) -> Vec<u8> {
    redact_value(&mut v, r);
    let text = v.to_string();
    if text.len() <= MAX_RESPONSE {
        return text.into_bytes();
    }
    // Redaction can lengthen text, so an untrusted block sized before it
    // may no longer fit: its body is cut again, after redaction, keeping
    // its tags and the other fields (review P70-C2).
    if let Some(fitted) = refit_untrusted(&v) {
        return fitted.into_bytes();
    }
    let mut n = MAX_RESPONSE - 64;
    loop {
        let mut cut = n.min(text.len());
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        let out = json!({ "truncated": true, "text": &text[..cut] }).to_string();
        if out.len() <= MAX_RESPONSE {
            return out.into_bytes();
        }
        n = n.saturating_sub(out.len() - MAX_RESPONSE + 16);
    }
}

fn reply(state: &ToolState, status: StatusCode, v: Value) -> Response {
    let body = finish(v, &state.0.deps.redactor);
    (status, [(header::CONTENT_TYPE, "application/json")], body).into_response()
}

/// The tools' router (`tools_router_route_set_exact`).
pub fn tools_router(state: ToolState) -> Router {
    let mut r = Router::new().route("/handshake", post(handshake));
    for name in TOOLS {
        r = r.route(
            &format!("/tools/{name}"),
            post(
                move |State(st): State<ToolState>, headers: HeaderMap, body: Bytes| async move {
                    call(name, st, headers, body).await
                },
            ),
        );
    }
    r.layer(DefaultBodyLimit::max(MAX_REQUEST))
        .with_state(state)
}

async fn handshake(State(st): State<ToolState>, headers: HeaderMap, body: Bytes) -> Response {
    if !authorized(&st, &headers) {
        return refuse(StatusCode::UNAUTHORIZED, "Not authorized");
    }
    let Ok(h) = serde_json::from_slice::<Handshake>(&body) else {
        return refuse(
            StatusCode::UNPROCESSABLE_ENTITY,
            "The handshake is not valid",
        );
    };
    match lock(&st.0.handshake).take() {
        Some(tx) => {
            st.0.handshaken.store(true, Ordering::SeqCst);
            let _ = tx.send(h);
            reply(&st, StatusCode::OK, json!({ "ok": true }))
        }
        None => refuse(StatusCode::CONFLICT, "The handshake was already made"),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    tool: String,
    #[serde(default)]
    args: Value,
    request_id: String,
}

/// A tool's refusal: status and a fixed message.
struct ToolError(StatusCode, Cow<'static, str>);

type ToolResult = Result<Value, ToolError>;

fn invalid(message: impl Into<Cow<'static, str>>) -> ToolError {
    ToolError(StatusCode::UNPROCESSABLE_ENTITY, message.into())
}

fn args<T: serde::de::DeserializeOwned>(v: Value) -> Result<T, ToolError> {
    serde_json::from_value(v).map_err(|_| invalid("The tool's arguments are not valid"))
}

async fn call(name: &'static str, st: ToolState, headers: HeaderMap, body: Bytes) -> Response {
    if !authorized(&st, &headers) {
        return refuse(StatusCode::UNAUTHORIZED, "Not authorized");
    }
    // An extension that skipped `session_start` gets no tools.
    if !st.0.handshaken.load(Ordering::SeqCst) {
        return refuse(
            StatusCode::CONFLICT,
            "The extension has not made its handshake",
        );
    }
    let Ok(c) = serde_json::from_slice::<Call>(&body) else {
        return refuse(StatusCode::UNPROCESSABLE_ENTITY, "The request is not valid");
    };
    if c.tool != name || c.request_id.is_empty() || c.request_id.len() > 128 {
        return refuse(StatusCode::UNPROCESSABLE_ENTITY, "The request is not valid");
    }
    // Pi's tool-call id is kept as it is (`ud_step_next` stores it as the
    // step's request), so a decoded id holding a saved key is refused
    // before any tool sees it, as the update socket refuses one (review
    // P215-C1; DESIGN 9.4).
    if st.0.deps.redactor.contains_secret(&c.request_id) {
        return refuse(
            StatusCode::UNPROCESSABLE_ENTITY,
            "The call holds a saved key and is refused",
        );
    }
    let r = match name {
        "ud_inventory_list" => inventory_list(&st, c.args),
        "ud_record_get" => record_get(&st, c.args),
        "ud_evidence_get" => evidence_get(&st, c.args),
        "ud_release_notes_get" => release_notes_get(&st, c.args),
        "ud_batch_get" => batch_get(&st, c.args),
        "ud_recheck_request" => recheck_request(&st, c.args).await,
        "ud_discovery_run" => discovery_run(&st, c.args).await,
        "ud_host_explore" => host_explore(&st, c.args).await,
        "ud_docs_fetch" => docs_fetch(&st, c.args).await,
        "ud_record_suggest" => match record_suggest(&st, c.args).await {
            Err(Refused {
                error: ToolError(status, message),
                next: Some(next),
            }) => return reply(&st, status, json!({ "error": message, "next": next })),
            r => r.map_err(|e| e.error),
        },
        "ud_update_propose" => update_propose(&st, c.args),
        "ud_item_report" => item_report(&st, c.args),
        "ud_step_next" => step_next(&st, c.args, &c.request_id).await,
        _ => Err(ToolError(
            StatusCode::NOT_FOUND,
            Cow::Borrowed("No such tool"),
        )),
    };
    match r {
        Ok(v) => reply(&st, StatusCode::OK, v),
        Err(ToolError(status, message)) => refuse(status, &message),
    }
}

fn store_failed<E>(_: E) -> ToolError {
    ToolError(
        StatusCode::INTERNAL_SERVER_ERROR,
        Cow::Borrowed("The desk could not read its data"),
    )
}

fn catalog(st: &ToolState) -> Result<Catalog, ToolError> {
    st.0.deps
        .store
        .current_catalog()
        .map_err(store_failed)?
        .map(|(_, c)| c)
        .ok_or(invalid("There is no catalog yet"))
}

fn axis_state(s: AxisState) -> String {
    match s {
        AxisState::Observed(o) => o.as_str().to_owned(),
        AxisState::Stale => "stale".into(),
        AxisState::ClockSuspect => "clock_suspect".into(),
        AxisState::NotChecked => "not_checked".into(),
        AxisState::NotComparable => "not_comparable".into(),
        AxisState::NoChecker => "no_checker".into(),
    }
}

fn axis(v: &AxisView) -> Value {
    json!({
        "state": axis_state(v.state),
        "version": v.version,
        "finished_at": v.finished_at.map(|t| t.to_rfc3339()),
        "age_seconds": v.age.map(|a| a.num_seconds()),
        "historical": v.historical,
    })
}

/// An installed version as Pi is shown it (review P246-C2): the value,
/// unless an assistant card's run recorded it under a checker before the
/// provenance rule, when it is the fixed text.
fn pi_installed(st: &ToolState, seq: Option<i64>, v: Option<&str>) -> Result<Value, ToolError> {
    let Some(v) = v else {
        return Ok(Value::Null);
    };
    let shown = match seq {
        Some(seq) => st.0.deps.store.installed_shown(seq).map_err(store_failed)?,
        None => true,
    };
    Ok(Value::String(if shown {
        v.to_owned()
    } else {
        ud_core::checker::MASKED_INSTALLED.to_owned()
    }))
}

fn row(st: &ToolState, cat: &Catalog, r: &ud_core::catalog::Record) -> Result<Value, ToolError> {
    let store = &st.0.deps.store;
    let in_scope = store.scope().map_err(store_failed)?.in_scope(&r.id);
    let published = |a| -> Result<_, ToolError> {
        if in_scope {
            store.published(&r.id, a).map_err(store_failed)
        } else {
            Ok(None)
        }
    };
    let (inst, up) = (published(Axis::Installed)?, published(Axis::Upstream)?);
    let row = derive(
        r,
        inst.as_ref(),
        up.as_ref(),
        &Decision {
            now: st.0.deps.clock.now_utc(),
            in_scope,
            fresh: Freshness::product_default(),
        },
    );
    let ready = ud_core::readiness::readiness(&row, r, cat);
    let mut installed = axis(&row.installed);
    installed["version"] = pi_installed(
        st,
        inst.as_ref().map(|o| o.seq),
        row.installed.version.as_deref(),
    )?;
    Ok(json!({
        "id": r.id,
        "name": r.name,
        "host": r.host,
        "kind": r.kind.as_str(),
        "in_scope": in_scope,
        "status": row.display.label(),
        "installed": installed,
        "upstream": axis(&row.upstream),
        "latest_upstream": row.latest_upstream,
        "latest_eligible": row.latest_eligible,
        "outside_pin": row.outside_pin,
        "selectable": ready.selectable(),
        "not_ready": ready.caption(),
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InventoryArgs {
    host: Option<String>,
    status: Option<String>,
}

fn inventory_list(st: &ToolState, a: Value) -> ToolResult {
    let a: InventoryArgs = args(a)?;
    let cat = catalog(st)?;
    let mut rows = Vec::new();
    for r in cat.records() {
        if r.kind == Kind::ExcludedEntry || a.host.as_ref().is_some_and(|h| h != &r.host) {
            continue;
        }
        let v = row(st, &cat, r)?;
        if a.status.as_ref().is_some_and(|s| v["status"] != *s) {
            continue;
        }
        rows.push(v);
    }
    Ok(json!({ "records": rows }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordArgs {
    record_id: String,
}

fn toml_json(t: &toml::Value) -> Value {
    match t {
        toml::Value::String(s) => Value::String(s.clone()),
        toml::Value::Integer(i) => json!(i),
        toml::Value::Float(f) => json!(f),
        toml::Value::Boolean(b) => json!(b),
        toml::Value::Datetime(d) => Value::String(d.to_string()),
        toml::Value::Array(a) => Value::Array(a.iter().map(toml_json).collect()),
        toml::Value::Table(t) => {
            Value::Object(t.iter().map(|(k, v)| (k.clone(), toml_json(v))).collect())
        }
    }
}

fn record_get(st: &ToolState, a: Value) -> ToolResult {
    let a: RecordArgs = args(a)?;
    let cat = catalog(st)?;
    let r = cat.record(&a.record_id).ok_or(invalid("Unknown record"))?;
    // The record as the catalog holds it. A custom command is shown: the
    // owner trusted it, and the response is redacted like every other.
    let table: toml::Table = r.to_toml().parse().map_err(store_failed)?;
    Ok(json!({
        "record": toml_json(&toml::Value::Table(table)),
        "row": row(st, &cat, r)?,
        "guarantee": r.update_plan.as_ref().and_then(|p| p.guarantee()).map(|g| format!("{g:?}")),
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EvidenceArgs {
    record_id: String,
    axis: Option<String>,
}

fn evidence_get(st: &ToolState, a: Value) -> ToolResult {
    let a: EvidenceArgs = args(a)?;
    let cat = catalog(st)?;
    cat.record(&a.record_id).ok_or(invalid("Unknown record"))?;
    let axes = match a.axis.as_deref() {
        None => vec![Axis::Installed, Axis::Upstream],
        Some("installed") => vec![Axis::Installed],
        Some("upstream") => vec![Axis::Upstream],
        Some(_) => return Err(invalid("The axis must be installed or upstream")),
    };
    let mut out = Vec::new();
    for ax in axes {
        let hist =
            st.0.deps
                .store
                .history(&a.record_id, ax)
                .map_err(store_failed)?;
        // Summaries and hashes only: raw output never leaves the desk.
        for o in hist.iter().rev().take(20) {
            out.push(json!({
                "axis": ax.as_str(),
                "seq": o.seq,
                "origin": o.origin.as_str(),
                "state": o.obs.state.as_str(),
                "version": match ax {
                    Axis::Installed => {
                        pi_installed(st, Some(o.seq), o.obs.parsed_version.as_deref())?
                    }
                    _ => json!(o.obs.parsed_version),
                },
                "error_class": o.obs.error_class,
                "target": o.obs.target,
                "raw_sha256": o.obs.raw_sha256,
                "finished_at": o.obs.finished_at.to_rfc3339(),
            }));
        }
    }
    Ok(json!({ "observations": out }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NotesArgs {
    record_id: String,
    after: Option<String>,
    up_to: Option<String>,
}

/// The most of one note's body returned.
const NOTE_BODY: usize = 8 * 1024;

fn release_notes_get(st: &ToolState, a: Value) -> ToolResult {
    let a: NotesArgs = args(a)?;
    let cat = catalog(st)?;
    let r = cat.record(&a.record_id).ok_or(invalid("Unknown record"))?;
    let scheme = r.upstream.as_ref().map(|u| u.scheme);
    let in_range = |v: &str| -> bool {
        let Some(s) = scheme else {
            return a.after.is_none() && a.up_to.is_none();
        };
        let cmp = |x: &str| ud_core::version::compare(s, v, x).ok();
        a.after
            .as_deref()
            .is_none_or(|x| cmp(x) == Some(std::cmp::Ordering::Greater))
            && a.up_to.as_deref().is_none_or(|x| {
                matches!(
                    cmp(x),
                    Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
                )
            })
    };
    // Only from the sources the record uses now (review P61-C2).
    let sources = r.notes_sources();
    let notes: Vec<Value> =
        st.0.deps
            .store
            .release_notes(&a.record_id)
            .map_err(store_failed)?
            .into_iter()
            .filter(|n| sources.contains(&n.source) && in_range(&n.version))
            .map(|n| {
                // Redacted whole before it is cut, so a key across the cut
                // is still recognized (reviews P40-C1, P46-C1).
                let body = st.0.deps.redactor.redact(&n.body);
                let mut cut = body.len().min(NOTE_BODY);
                while !body.is_char_boundary(cut) {
                    cut -= 1;
                }
                // Untrusted data, marked as such for the model (DESIGN 7.7).
                json!({
                    "version": n.version,
                    "url": n.url,
                    "fetched_at": n.fetched_at.to_rfc3339(),
                    "untrusted": format!(
                        "<untrusted_source url=\"{}\">\n{}\n</untrusted_source>",
                        n.url.replace('"', "%22"),
                        &body[..cut]
                    ),
                })
            })
            .collect();
    Ok(json!({ "notes": notes }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BatchArgs {
    batch_id: String,
}

fn batch_get(st: &ToolState, a: Value) -> ToolResult {
    let a: BatchArgs = args(a)?;
    let store = &st.0.deps.store;
    let b = store
        .batches()
        .map_err(store_failed)?
        .into_iter()
        .find(|b| b.batch_id == a.batch_id)
        .ok_or(invalid("Unknown batch"))?;
    let items: Vec<Value> = store
        .batch_items(&a.batch_id)
        .map_err(store_failed)?
        .into_iter()
        .map(|i| {
            json!({
                "item_id": i.item_id,
                "host": i.host_id,
                "record_id": i.record_id,
                "state": i.state,
                "step_index": i.step_index,
                "detail": i.detail,
            })
        })
        .collect();
    let events: Vec<Value> = store
        .item_events(&a.batch_id)
        .map_err(store_failed)?
        .into_iter()
        .rev()
        .take(50)
        .map(|(item, at, kind, detail)| json!({ "item_id": item, "at": at.to_rfc3339(), "kind": kind, "detail": detail }))
        .collect();
    Ok(json!({
        "batch_id": b.batch_id,
        "state": b.state,
        "approved_at": b.approved_at.to_rfc3339(),
        "expires_at": b.expires_at.to_rfc3339(),
        "stop_requested": b.stop_requested,
        "items": items,
        "recent_events": events,
    }))
}

async fn recheck_request(st: &ToolState, a: Value) -> ToolResult {
    let a: RecordArgs = args(a)?;
    let d = &st.0.deps;
    let cat = catalog(st)?;
    let r = cat.record(&a.record_id).ok_or(invalid("Unknown record"))?;
    // Built-in templates only (DESIGN 7.4); the runner refuses custom
    // commands for assistant checks too.
    if r.installed.as_ref().is_some_and(|t| t.is_custom()) {
        return Err(ToolError(
            StatusCode::FORBIDDEN,
            Cow::Borrowed("Custom commands are never run by assistant re-checks"),
        ));
    }
    if d.checks.is_none() {
        return Err(ToolError(
            StatusCode::SERVICE_UNAVAILABLE,
            Cow::Borrowed("Checks are not configured"),
        ));
    }
    // The flag first: a busy refusal charges no budget (review P46-C5).
    if d.check_gate
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err(ToolError(
            StatusCode::CONFLICT,
            Cow::Borrowed("A check is already running"),
        ));
    }
    let gate = GateGuard(d.check_gate.clone());
    // Read outside the lock: the clock is the caller's.
    let now = d.clock.monotonic();
    // The check runs in its own task, holding the flag: a caller that goes
    // away does not cut it short, and the flag is released when it ends
    // (review P46-C3). The budget is charged, and the task started and
    // registered, only while the session lives, so shutdown waits for it and
    // a refusal at retirement charges nothing (reviews P46-C4, P47-C1).
    let (tx, rx) = oneshot::channel();
    {
        let alive = st.0.alive.read().unwrap_or_else(|e| e.into_inner());
        if !*alive {
            return Err(ended());
        }
        if !lock(&d.budget).take(&a.record_id, now) {
            return Err(ToolError(
                StatusCode::TOO_MANY_REQUESTS,
                Cow::Borrowed(
                    "Re-checks are limited to one per record every five minutes and twenty an hour",
                ),
            ));
        }
        let task_st = st.clone();
        let record_id = a.record_id.clone();
        let task = tokio::spawn(async move {
            let _gate = gate;
            let d = &task_st.0.deps;
            let checks = d.checks.as_ref().expect("checked above");
            let redact = |s: &str| d.redactor.redact(s);
            let ctx = CheckContext {
                store: &d.store,
                transport: checks.transport.as_ref(),
                fetch: checks.fetch.as_ref(),
                endpoints: &checks.endpoints,
                redact: &redact,
                clock: d.clock.as_ref(),
                env: checks.env.clone(),
                probe_timeout: checks.probe_timeout,
            };
            let r = run_check(
                &ctx,
                CheckScope::Records(vec![record_id]),
                CheckOrigin::Assistant,
            )
            .await;
            let _ = tx.send(r.map_err(|_| ()));
        });
        lock(&st.0.rechecks).push(task);
    }
    let s = rx
        .await
        .map_err(|_| {
            ToolError(
                StatusCode::CONFLICT,
                Cow::Borrowed("The re-check could not run"),
            )
        })?
        .map_err(|()| {
            ToolError(
                StatusCode::CONFLICT,
                Cow::Borrowed("The re-check could not run"),
            )
        })?;
    Ok(json!({
        "check_id": s.check_id,
        "observations": s.observations,
        "refused": s.refused.iter().map(|(r, why)| json!({ "record_id": r, "reason": why })).collect::<Vec<_>>(),
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DiscoveryArgs {
    /// The discovery session the owner started for this launch and host
    /// (audit A-M7): a listing is one of its operations.
    session_id: i64,
    host_id: String,
    template: String,
    /// `brew_list` only: one of the standard Homebrew prefixes.
    prefix: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExploreArgs {
    session_id: i64,
    op: String,
    path: Option<String>,
    program: Option<String>,
    args: Option<Vec<String>>,
}

/// What one operation may use of a session's byte budget; the unused part
/// is given back.
const EXPLORE_RESERVE: i64 = 64 * 1024;

fn explore_refusal(e: &ud_adapters::explore::ExploreError) -> ToolError {
    use ud_adapters::explore::ExploreError as E;
    let m = match e {
        E::BadPath => "The path must be absolute and plain, without `.` or `..`",
        E::OutsideRoots => "The path is outside the exploration roots",
        E::Denied => "The path is on the denylist",
        E::Symlink => "The path is a symbolic link or passes through one",
        E::NotAFile => "The path is not a regular file",
        E::OtherFilesystem => {
            "The path is on another filesystem than its root; add that filesystem as a root of its own"
        }
        E::HardLinked => "The file has other names (hard links), so it is not read",
        E::NotADirectory => "The path is not a directory",
        E::NotFound => "The path does not exist",
        E::NeedsConsent => "Needs owner consent",
        E::Refused => "The owner refused this read",
        E::Unparsable => "This file could not be read as its format",
        E::NotAllowed => "Not in the probe registry's exploration list",
        E::TooLarge => "The file is larger than this read takes",
        E::Unreadable => "The path cannot be read by the host's login",
        E::HelperUnstaged => {
            "The read helper is not staged on this host: the owner stages it in Monitoring, Hosts"
        }
        E::HelperFailed => "The host's read helper did not answer as expected",
        E::SystemContext => ud_core::templates::SYSTEM_CONTEXT_REFUSAL,
        E::RunFailed => "The command failed to run",
        E::Io => "The file could not be read",
    };
    ToolError(StatusCode::UNPROCESSABLE_ENTITY, Cow::Borrowed(m))
}

/// `ud_host_explore` (DESIGN 7.8; PLAN Task 20b): one operation in a
/// discovery session (`in_session`). Output is untrusted data.
async fn host_explore(st: &ToolState, a: Value) -> ToolResult {
    let a: ExploreArgs = args(a)?;
    let now = st.0.deps.clock.now_utc();
    let target = match a.op.as_str() {
        "session" => String::new(),
        "list_dir" | "read_file" => a.path.clone().unwrap_or_default(),
        _ => a
            .program
            .iter()
            .cloned()
            .chain(a.args.clone().unwrap_or_default())
            .collect::<Vec<_>>()
            .join(" "),
    };
    let op = if ["session", "list_dir", "read_file", "run"].contains(&a.op.as_str()) {
        a.op.clone()
    } else {
        "invalid".to_owned()
    };
    let mut v = in_session(st, a.session_id, &op, &target, now, async |session| {
        explore_op(st, &a, session, &target, now).await
    })
    .await?;
    if a.op == "session" || v.get("needs_owner_consent").is_some() {
        return Ok(v);
    }
    // The resource ids are the backend's, for `ud_docs_fetch`; they stay
    // outside the file's untrusted data.
    let resources = v.as_object_mut().and_then(|o| o.remove("resources"));
    // Untrusted data, marked as such for the model (DESIGN 7.7, 7.8).
    let (block, cut) = untrusted(&format!("explore:{}", a.op), &v.to_string());
    let mut out = json!({ "untrusted": block });
    if cut {
        out["truncated"] = Value::Bool(true);
    }
    if let Some(r) = resources {
        out["resources"] = r;
    }
    if a.op == "read_file"
        && ud_core::denylist::metadata_file(Path::new(&target))
            == Some(ud_core::denylist::MetadataFile::Version)
    {
        out["next"] = json!(VERSION_READ_NEXT);
    }
    Ok(out)
}

/// The commands `ud_host_explore` op `run` takes, exactly: the probe
/// registry's exploration entries that run in system context, as the
/// assistant's always do (DESIGN 7.8, 15.3).
fn explore_commands() -> Vec<Value> {
    ProbeRegistry::builtin()
        .explore_commands()
        .filter(|(program, _)| ud_core::templates::SYSTEM_CONTEXT_PROGRAMS.contains(program))
        .flat_map(|(program, shapes)| {
            shapes
                .iter()
                .map(move |args| json!({ "program": program, "args": args }))
        })
        .collect()
}

/// One operation of a discovery session the owner started for this launch
/// (review P63-C5), for `ud_host_explore` and `ud_docs_fetch` alike: the
/// session must be active, the operation reserves budget first, and it is
/// settled and logged as `op` on `target` (redacted) however it ends, with
/// what it did not use given back (reviews P63-C7, C10, P64-C3, C4).
async fn in_session(
    st: &ToolState,
    session_id: i64,
    op: &str,
    target: &str,
    now: chrono::DateTime<chrono::Utc>,
    body: impl AsyncFnOnce(&ud_store::DiscoverySession) -> ToolResult,
) -> ToolResult {
    let d = &st.0.deps;
    let session = d
        .store
        .discovery_session(session_id)
        .map_err(store_failed)?
        .ok_or(invalid("Unknown discovery session"))?;
    // Only the launch the owner started it for; nothing else is logged
    // against it.
    if session.launch_id.as_deref() != Some(st.0.launch_id.as_str()) {
        return Err(ToolError(
            StatusCode::FORBIDDEN,
            Cow::Borrowed("This discovery session belongs to another assistant session"),
        ));
    }
    if session.ended_at.is_some() || session.expires_at <= now {
        return Err(ToolError(
            StatusCode::CONFLICT,
            Cow::Borrowed("This discovery session has ended"),
        ));
    }
    if d.store
        .machine_suspended(&session.host_id)
        .map_err(store_failed)?
    {
        return Err(ToolError(
            StatusCode::CONFLICT,
            Cow::Borrowed(ud_store::SUSPENDED),
        ));
    }
    let logged = d.redactor.redact(target);
    // Reserved like any action: nothing new once the launch is retired.
    let reservation = st.mutate(|| {
        d.store
            .reserve_discovery(session_id, EXPLORE_RESERVE, op, &logged, now)
            .map_err(store_failed)
    })?;
    match reservation {
        ud_store::Reservation::Granted => {}
        ud_store::Reservation::Ended => {
            return Err(ToolError(
                StatusCode::TOO_MANY_REQUESTS,
                Cow::Borrowed(
                    "The discovery session's budget is used up or its time is over; the session has ended",
                ),
            ));
        }
        ud_store::Reservation::Inactive => {
            return Err(ToolError(
                StatusCode::CONFLICT,
                Cow::Borrowed("This discovery session has ended"),
            ));
        }
    }
    let reserved = Reserved {
        store: &d.store,
        session: session_id,
        op,
        target: &logged,
        now,
        open: true,
    };
    let (outcome, result) = match body(&session).await {
        Ok(v) if v.get("needs_owner_consent").is_some() => ("needs_consent".to_owned(), Ok(v)),
        Ok(v) if v.get("moved_to").is_some() => {
            let to = v["moved_to"].as_str().unwrap_or("(not a resource)");
            (format!("moved: {}", d.redactor.redact(to)), Ok(v))
        }
        Ok(v) if op == "record_suggest" => (checker_outcome(&v), Ok(v)),
        Ok(v) => ("ok".to_owned(), Ok(v)),
        Err(e) => (format!("refused: {}", e.1), Err(e)),
    };
    // A launch retired meanwhile gets nothing; its operation is settled
    // all the same (review P64-C3).
    if !st.alive() {
        reserved.finish(0, "launch_ended")?;
        return Err(ended());
    }
    let used = result
        .as_ref()
        .map_or(0, |v| {
            i64::try_from(v.to_string().len()).unwrap_or(i64::MAX)
        })
        .min(EXPLORE_RESERVE);
    reserved.finish(used, &outcome)?;
    result
}

/// A card's line in the discovery log (review P409): the desk's verdict,
/// and its class when it gave one, both fixed words of the desk's own; a
/// verdict or class outside them is `unknown` (review P410).
fn checker_outcome(v: &Value) -> String {
    let fixed = |k: &str| {
        v.get(k).and_then(Value::as_str).filter(|w| {
            (1..=64).contains(&w.len()) && w.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        })
    };
    match (fixed("verdict"), v.get("class").filter(|c| !c.is_null())) {
        (None, _) => "unknown".to_owned(),
        (Some(verdict), _) if verdict == "accepted" => verdict.to_owned(),
        (Some(verdict), None) => verdict.to_owned(),
        (Some(verdict), Some(_)) => {
            format!("{verdict}: {}", fixed("class").unwrap_or("unknown"))
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DocsArgs {
    session_id: i64,
    resource_id: i64,
}

/// The most of a page's text returned: the whole response is capped at
/// `MAX_RESPONSE`.
const PAGE_TEXT_MAX: usize = 24 * 1024;

/// `ud_docs_fetch` (DESIGN 7.8; PLAN Task 20b Part 2): one page, named by
/// a resource the session lists; the model never gives a URL. Budgeted and
/// logged like an exploration operation (`in_session`); the page is
/// untrusted data.
async fn docs_fetch(st: &ToolState, a: Value) -> ToolResult {
    let a: DocsArgs = args(a)?;
    let d = &st.0.deps;
    let now = d.clock.now_utc();
    // Only a resource listed for this session.
    let resource = d
        .store
        .discovery_resource(a.resource_id)
        .map_err(store_failed)?
        .filter(|r| r.session == a.session_id);
    let target = resource
        .as_ref()
        .map_or_else(|| format!("resource {}", a.resource_id), |r| r.url.clone());
    let v = in_session(
        st,
        a.session_id,
        "docs_fetch",
        &target,
        now,
        async |session| {
            let r = resource.as_ref().ok_or(invalid(
                "Unknown resource for this session; use an id the session lists",
            ))?;
            docs_op(st, session, r).await
        },
    )
    .await?;
    if v.get("moved_to").is_some() {
        return Ok(v);
    }
    let (block, cut) = untrusted(
        &format!("docs:{}", target.replace('"', "%22")),
        v["text"].as_str().unwrap_or_default(),
    );
    Ok(json!({
        "url": v["url"],
        "truncated": cut || v["truncated"] == true,
        "untrusted": block,
    }))
}

/// `v` with its untrusted block's body cut until the whole response fits
/// `MAX_RESPONSE`, or `None` if `v` has no whole block. Nothing is
/// redacted again: `v` is already redacted, and a cut keeps a prefix.
fn refit_untrusted(v: &Value) -> Option<String> {
    const CLOSE: &str = "\n</untrusted_source>";
    const CUT: &str = "\n[cut]";
    let block = v.get("untrusted")?.as_str()?;
    if !block.starts_with("<untrusted_source") || !block.ends_with(CLOSE) {
        return None;
    }
    let open_end = block.find('\n')? + 1;
    let inner = &block[open_end..block.len() - CLOSE.len()];
    let body = inner.strip_suffix(CUT).unwrap_or(inner);
    let mut n = body.len();
    loop {
        let mut out = v.clone();
        out["untrusted"] =
            Value::String(format!("{}{}{CUT}{CLOSE}", &block[..open_end], &body[..n]));
        out["truncated"] = Value::Bool(true);
        let text = out.to_string();
        if text.len() <= MAX_RESPONSE {
            return Some(text);
        }
        if n == 0 {
            return None;
        }
        n = (n * MAX_RESPONSE / text.len()).min(n - 1);
        while !body.is_char_boundary(n) {
            n -= 1;
        }
    }
}

/// The most an untrusted block may take of a response, serialized; the
/// rest of `MAX_RESPONSE` is left for the other fields.
const UNTRUSTED_MAX: usize = MAX_RESPONSE - 2048;

/// `body` as untrusted data from `origin` (DESIGN 7.7), cut so that the
/// block, serialized as a JSON string, fits `UNTRUSTED_MAX` with its
/// closing tag. Escaping can double a body's size, and a response the
/// generic cap cuts would lose the tag (review P69-C3). Returns the block
/// and whether the body was cut.
fn untrusted(origin: &str, body: &str) -> (String, bool) {
    untrusted_within(origin, body, UNTRUSTED_MAX)
}

/// [`untrusted`], with the block's escaped size at most `max`.
fn untrusted_within(origin: &str, body: &str, max: usize) -> (String, bool) {
    let wrap = |b: &str, cut: bool| {
        format!(
            "<untrusted_source origin=\"{origin}\">\n{b}{}\n</untrusted_source>",
            if cut { "\n[cut]" } else { "" }
        )
    };
    let size = |s: &str| serde_json::to_string(s).map_or(usize::MAX, |j| j.len());
    let whole = wrap(body, false);
    if size(&whole) <= max {
        return (whole, false);
    }
    let mut n = body.len();
    loop {
        let block = wrap(&body[..n], true);
        let s = size(&block);
        if s <= max || n == 0 {
            return (block, true);
        }
        // Shrink in proportion to the overshoot, by at least one byte.
        n = (n * max / s).min(n - 1);
        while !body.is_char_boundary(n) {
            n -= 1;
        }
    }
}

/// Fetches resource `r`: one GET, no redirect followed (one is reported
/// for the owner, who may add its target), text only, redacted whole and
/// then cut.
async fn docs_op(
    st: &ToolState,
    session: &ud_store::DiscoverySession,
    r: &ud_store::DiscoveryResource,
) -> ToolResult {
    use ud_adapters::docs;
    use ud_adapters::fetch::{DEFAULT_MAX_BYTES, FetchError};
    let d = &st.0.deps;
    d.store
        .discovery_host(&session.host_id)
        .map_err(store_failed)?
        .filter(|h| h.enabled)
        .ok_or(ToolError(
            StatusCode::FORBIDDEN,
            Cow::Borrowed("Discovery is not enabled for this host"),
        ))?;
    let checks = d.checks.as_ref().ok_or(ToolError(
        StatusCode::SERVICE_UNAVAILABLE,
        Cow::Borrowed("Checks are not configured"),
    ))?;
    let moved = |to: Option<String>| {
        json!({
            "moved_to": to,
            "message": "The page has moved; the redirect was not followed. The owner can add the new address to this session.",
        })
    };
    let resp = match checks
        .docs
        .get(
            &r.url,
            "text/html, text/plain;q=0.9, text/markdown;q=0.9",
            DEFAULT_MAX_BYTES,
        )
        .await
    {
        Ok(resp) if (300..400).contains(&resp.status) => {
            return Ok(moved(
                resp.header("location")
                    .and_then(|l| docs::moved_to(&r.url, l)),
            ));
        }
        // A fetcher that reports redirects as errors.
        Err(FetchError::CrossOriginRedirect { to }) => {
            return Ok(moved(docs::moved_to(&r.url, &to)));
        }
        Ok(resp) => resp,
        Err(FetchError::TooLarge) => {
            return Err(ToolError(
                StatusCode::UNPROCESSABLE_ENTITY,
                Cow::Borrowed("The page is larger than 5 MiB"),
            ));
        }
        Err(_) => {
            return Err(ToolError(
                StatusCode::BAD_GATEWAY,
                Cow::Borrowed("The page could not be fetched; its host may have no public address"),
            ));
        }
    };
    if resp.status != 200 {
        return Err(ToolError(
            StatusCode::BAD_GATEWAY,
            Cow::Borrowed("The page did not answer 200 OK"),
        ));
    }
    let text = docs::page_text(&resp).map_err(|_| {
        ToolError(
            StatusCode::UNPROCESSABLE_ENTITY,
            Cow::Borrowed("The page is not text (HTML, plain text or Markdown)"),
        )
    })?;
    // Redacted whole before it is cut (review P61-C1).
    let text = d.redactor.redact(&text);
    let mut cut = text.len().min(PAGE_TEXT_MAX);
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    Ok(json!({
        "url": r.url,
        "text": &text[..cut],
        "truncated": cut < text.len(),
    }))
}

/// Lists for the session the documentation of the host's records (DESIGN
/// 7.8): the URLs on their record cards, for documentation only
/// (`record`), and the release pages the backend fetched itself
/// (`upstream`). Then returns every resource the session lists.
fn session_resources(
    st: &ToolState,
    session: &ud_store::DiscoverySession,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<Vec<Value>, ToolError> {
    use ud_adapters::docs;
    let d = &st.0.deps;
    let add = |url: Result<String, docs::DocsError>, source: &str| -> Result<(), ToolError> {
        if let Ok(u) = url {
            st.mutate(|| {
                d.store
                    .add_discovery_resource(session.id, &u, source, now)
                    .map_err(store_failed)
            })?;
        }
        Ok(())
    };
    let cat = catalog(st)?;
    for r in cat.records().iter().filter(|r| r.host == session.host_id) {
        if let Some(about) = &r.about {
            for u in about.homepage.iter().chain(&about.docs) {
                add(docs::canonical(u), "record")?;
            }
            if let Some(u) = &about.source_repo {
                add(docs::repository(u), "record")?;
            }
        }
        let sources = r.notes_sources();
        for n in d
            .store
            .release_notes(&r.id)
            .map_err(store_failed)?
            .iter()
            .rev()
            .filter(|n| sources.contains(&n.source))
            .take(5)
        {
            add(docs::canonical(&n.url), "upstream")?;
        }
    }
    Ok(d.store
        .discovery_resources(session.id)
        .map_err(store_failed)?
        .into_iter()
        .map(|r| json!({ "resource_id": r.id, "url": r.url, "source": r.source }))
        .collect())
}

/// Lists the documentation URLs a structured extraction found (homepage,
/// repository, documentation), and returns them with their ids. A value
/// that was redacted or may have been cut is not a URL to fetch.
fn extracted_resources(
    st: &ToolState,
    session_id: i64,
    extraction: &Value,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<Vec<Value>, ToolError> {
    use ud_adapters::docs;
    let d = &st.0.deps;
    let mut out = Vec::new();
    for key in ["homepage", "repository", "documentation"] {
        let Some(raw) = extraction.get(key).and_then(Value::as_str) else {
            continue;
        };
        if raw.contains(ud_core::redact::REDACTED) || raw.len() >= ud_adapters::explore::FIELD_MAX {
            continue;
        }
        let url = if key == "repository" {
            docs::repository(raw)
        } else {
            docs::canonical(raw)
        };
        let Ok(url) = url else { continue };
        if let Some(id) = st.mutate(|| {
            d.store
                .add_discovery_resource(session_id, &url, "extracted", now)
                .map_err(store_failed)
        })? && !out.iter().any(|v: &Value| v["resource_id"] == id)
        {
            out.push(json!({ "resource_id": id, "url": url }));
        }
    }
    Ok(out)
}

/// A reserved operation, settled once however its call ends: by `finish`,
/// or, if the call is dropped first (cancelled), as `cancelled` with its
/// bytes given back. Settling writes the store directly, not through
/// `ToolState::mutate`, so an operation running when its launch is retired
/// is still refunded and logged (review P64-C3); the retired launch cannot
/// reserve anything new. Settling is attempted once: if that transaction
/// fails, or the process ends first, the reservation stays spent and
/// unlogged, still bounded by the session's budget and expiry (review
/// P65).
struct Reserved<'a> {
    store: &'a ud_store::Store,
    session: i64,
    op: &'a str,
    target: &'a str,
    now: chrono::DateTime<chrono::Utc>,
    open: bool,
}

impl Reserved<'_> {
    fn finish(mut self, used: i64, outcome: &str) -> Result<(), ToolError> {
        self.open = false;
        self.settle(used, outcome)
    }

    fn settle(&self, used: i64, outcome: &str) -> Result<(), ToolError> {
        self.store
            .settle_discovery(
                self.session,
                EXPLORE_RESERVE - used,
                self.op,
                self.target,
                used,
                outcome,
                self.now,
            )
            .map_err(store_failed)
    }
}

impl Drop for Reserved<'_> {
    fn drop(&mut self) {
        if self.open {
            let _ = self.settle(0, "cancelled");
        }
    }
}

/// A directed session's procedure, in fixed words (DESIGN 7.4).
const DIRECTED_NEXT: &str = "A directed request: run the listings, then use run with a listing \
     command to see the packages' names, and card each listed package the request asks for. \
     Keep exploring for each requested item still unresolved, neither carded yet nor found \
     missing, only where it needs. Card nothing the request does not ask for. For a requested \
     item no listing shows, use list_dir on the roots to find it and read its metadata file \
     before its card.";

/// After a read of a `VERSION` file, in fixed words (DESIGN 7.4).
const VERSION_READ_NEXT: &str = "A VERSION file names no repository: before this app's card, \
     read the metadata file beside it that does (Cargo.toml, package.json, pyproject.toml or \
     *.dist-info/METADATA).";

/// After an accepted card in a directed session, in fixed words (DESIGN 7.4).
const DIRECTED_ACCEPTED_NEXT: &str = "If the request asks for other items, keep discovering each \
     one still unresolved, neither carded yet nor found missing; otherwise stop and summarize.";

/// One reserved operation; every exit is logged by the caller.
async fn explore_op(
    st: &ToolState,
    a: &ExploreArgs,
    session: &ud_store::DiscoverySession,
    target: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> ToolResult {
    use ud_adapters::explore::{self, Consent, Denylist, Roots};
    let d = &st.0.deps;
    let cfg = d
        .store
        .discovery_host(&session.host_id)
        .map_err(store_failed)?
        .filter(|h| h.enabled)
        .ok_or(ToolError(
            StatusCode::FORBIDDEN,
            Cow::Borrowed("Discovery is not enabled for this host"),
        ))?;
    // The host is resolved once: its destination, and the enrolment bound
    // to that destination, come from the same card.
    let host = d
        .store
        .current_catalog()
        .map_err(store_failed)?
        .and_then(|(_, c)| c.host(&session.host_id).cloned());
    let local = host
        .as_ref()
        .is_some_and(|h| h.transport == ud_core::hosts::Transport::Local);
    let enrolled_roots = match &host {
        Some(h) => d
            .store
            .current_enrolment(h)
            .map_err(store_failed)?
            .map(|e| e.enrolment.exploration_roots),
        None => None,
    };
    // With `--pi-updates`, and always on an SSH host, the exploration
    // roots live in the host's current enrolment only (PLAN Task 27,
    // DESIGN 15.3); a host without one has none.
    let roots_of_host: Vec<String> = if d.pi_updates.is_some() || !local {
        enrolled_roots.clone().unwrap_or_default()
    } else {
        cfg.roots.clone()
    };
    if a.op == "session" {
        // Seeds the session: the owner's request, where to look, and the
        // documentation it may fetch.
        let resources = session_resources(st, session, now)?;
        let mut answer = json!({
            "session_id": session.id,
            "host_id": session.host_id,
            "request": session.request,
            "roots": roots_of_host,
            "operations_left": session.ops_left - 1,
            "bytes_left": session.bytes_left,
            "listers": ["npm_global_list", "pip_list", "dpkg_list", "brew_list"],
            "run": explore_commands(),
            "resources": resources,
        });
        if session.request.is_some() {
            answer["next"] = json!(DIRECTED_NEXT);
        }
        return Ok(answer);
    }
    if !["list_dir", "read_file", "run"].contains(&a.op.as_str()) {
        return Err(invalid(
            "The op must be session, list_dir, read_file or run",
        ));
    }
    if a.op != "run" && a.path.is_none() {
        return Err(invalid("A path is needed"));
    }
    if a.op == "run" && a.program.is_none() {
        return Err(invalid("A program is needed"));
    }
    let host = host.ok_or(invalid("Unknown host"))?;
    if a.op != "run" && !local && enrolled_roots.is_none() {
        return Err(ToolError(
            StatusCode::CONFLICT,
            Cow::Borrowed("Enrol this host before exploring its files"),
        ));
    }
    let redactor = d.redactor.clone();
    let redact = move |t: &str| redactor.redact(t);
    let deny = Denylist::new(&cfg.denylist).map_err(|e| explore_refusal(&e.into()))?;
    let result = match a.op.as_str() {
        "list_dir" | "read_file" => {
            let roots = Roots::new(&roots_of_host).map_err(|e| explore_refusal(&e))?;
            let consent = if a.op == "list_dir" {
                Consent::None
            } else if st.mutate(|| {
                d.store
                    .take_consent(a.session_id, target, now)
                    .map_err(store_failed)
            })? {
                Consent::Allowed
            } else if d
                .store
                .consent(a.session_id, target)
                .map_err(store_failed)?
                .as_deref()
                == Some("refused")
            {
                Consent::Refused
            } else {
                Consent::None
            };
            if !local {
                // Through the read helper staged for the host's login: the
                // control login reads every root (DESIGN 15.3).
                let checks = d.checks.as_ref().ok_or(ToolError(
                    StatusCode::SERVICE_UNAVAILABLE,
                    Cow::Borrowed("Checks are not configured"),
                ))?;
                let staged = d
                    .store
                    .read_helper(&host.id)
                    .map_err(store_failed)?
                    .as_ref()
                    .and_then(ud_adapters::helper::StagedHelper::from_row);
                let remote = explore::Remote {
                    transport: checks.transport.as_ref(),
                    host: &host,
                    staged: staged.as_ref(),
                    env: &checks.env,
                    timeout: checks.probe_timeout,
                };
                return finish_read(
                    st,
                    a,
                    session,
                    target,
                    now,
                    if a.op == "list_dir" {
                        explore::remote_list_dir(&remote, target, &roots, &deny).await
                    } else {
                        explore::remote_read_file(&remote, target, &roots, &deny, consent, &redact)
                            .await
                    },
                );
            }
            let (op, path) = (a.op.clone(), target.to_owned());
            tokio::task::spawn_blocking(move || {
                if op == "list_dir" {
                    explore::list_dir(&path, &roots, &deny)
                } else {
                    explore::read_file(&path, &roots, &deny, consent, &redact)
                }
            })
            .await
            .map_err(store_failed)?
        }
        _ => {
            let checks = d.checks.as_ref().ok_or(ToolError(
                StatusCode::SERVICE_UNAVAILABLE,
                Cow::Borrowed("Checks are not configured"),
            ))?;
            explore::run(
                &ud_core::templates::ProbeRegistry::builtin(),
                checks.transport.as_ref(),
                &host,
                false,
                &checks.env,
                a.program.as_deref().unwrap_or_default(),
                &a.args.clone().unwrap_or_default(),
                checks.probe_timeout,
                &deny,
                &redact,
            )
            .await
        }
    };
    finish_read(st, a, session, target, now, result)
}

/// An exploration operation's answer: the resources an extraction names,
/// or the owner asked for consent, or the refusal in fixed words.
fn finish_read(
    st: &ToolState,
    a: &ExploreArgs,
    session: &ud_store::DiscoverySession,
    target: &str,
    now: chrono::DateTime<chrono::Utc>,
    result: Result<Value, ud_adapters::explore::ExploreError>,
) -> ToolResult {
    let d = &st.0.deps;
    match result {
        Ok(mut v) => {
            // Documentation the extraction names, by resource id.
            if let Some(ex) = v.get("extraction").cloned() {
                let found = extracted_resources(st, session.id, &ex, now)?;
                if !found.is_empty() {
                    v["resources"] = Value::Array(found);
                }
            }
            Ok(v)
        }
        Err(ud_adapters::explore::ExploreError::NeedsConsent) => {
            // Recorded for the owner, who allows or refuses one read of
            // that one path.
            st.mutate(|| {
                d.store
                    .request_consent(a.session_id, target, now)
                    .map_err(store_failed)
            })?;
            Ok(json!({
                "needs_owner_consent": true,
                "message": "This file is not a known metadata file. The owner has been asked to allow or refuse one read of it.",
            }))
        }
        Err(ud_adapters::explore::ExploreError::NotFound) if a.op == "read_file" => Err(invalid(
            "The path does not exist: use list_dir on its directory to see the files there, \
                 then read one of them.",
        )),
        Err(e) => Err(explore_refusal(&e)),
    }
}

/// Why npm and pip listings are refused in a discovery session (review
/// P409): its listings run in system context, where a listing that runs a
/// program is not allowed (DESIGN 15.3).
const SYSTEM_CONTEXT_LISTING: &str = "npm_global_list and pip_list are refused in a discovery \
     session: its listings run in system context (the host's control login), where a listing \
     that runs a program is not allowed. Use dpkg_list or brew_list, or read the item's own \
     files with ud_host_explore";

/// `ud_discovery_run` (DESIGN 7.4): a host's built-in listing, only
/// within a discovery session the owner started for this launch and that
/// host, on a host whose discovery the owner has switched on, and as one
/// operation of the session's budget, reserved first and charged however
/// it ends, as an exploration call is (`in_session`; audit A-M7). The
/// listings run programs exploration's `run` does not admit (`npm ls`
/// writes logs and may check for its own update over the network), so
/// they are the owner's to allow, by the session.
async fn discovery_run(st: &ToolState, a: Value) -> ToolResult {
    let a: DiscoveryArgs = args(a)?;
    let now = st.0.deps.clock.now_utc();
    let target = format!("{} {}", a.host_id, a.template);
    in_session(
        st,
        a.session_id,
        "discovery_run",
        &target,
        now,
        async |session| discovery_listing(st, &a, session).await,
    )
    .await
}

/// [`discovery_run`]'s listing, inside its reserved operation.
async fn discovery_listing(
    st: &ToolState,
    a: &DiscoveryArgs,
    session: &ud_store::DiscoverySession,
) -> ToolResult {
    use ud_adapters::discovery::{DiscoveryTemplate, Screened, discover, screen};
    let d = &st.0.deps;
    if session.host_id != a.host_id {
        return Err(invalid("The discovery session is for another host"));
    }
    // The owner's per-host switch, as for every exploration call.
    if !d
        .store
        .discovery_host(&a.host_id)
        .map_err(store_failed)?
        .is_some_and(|h| h.enabled)
    {
        return Err(ToolError(
            StatusCode::FORBIDDEN,
            Cow::Borrowed("Discovery is not enabled for this host"),
        ));
    }
    let t = DiscoveryTemplate::parse(&a.template).ok_or(invalid(
        "The template must be npm_global_list, dpkg_list, pip_list or brew_list",
    ))?;
    let checks = d.checks.as_ref().ok_or(ToolError(
        StatusCode::SERVICE_UNAVAILABLE,
        Cow::Borrowed("Checks are not configured"),
    ))?;
    let cat = catalog(st)?;
    let host = cat
        .host(&a.host_id)
        .cloned()
        .ok_or(invalid("Unknown host"))?;
    if d.store.enrolment_withdrawn(&host).map_err(store_failed)? {
        return Err(ToolError(
            StatusCode::CONFLICT,
            Cow::Borrowed("Enrol this host again before discovery"),
        ));
    }
    let brew = match a.prefix.clone() {
        Some(prefix) => Some(ud_adapters::discovery::BrewSource {
            prefix,
            staged: d
                .store
                .read_helper(&host.id)
                .map_err(store_failed)?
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
        checks.probe_timeout,
        brew,
    )
    .await
    .map_err(|e| match e {
        ud_adapters::discovery::DiscoveryError::ReaderUnavailable(_) => ToolError(
            StatusCode::UNPROCESSABLE_ENTITY,
            Cow::Borrowed("Reader unavailable: this listing cannot run on this host yet"),
        ),
        ud_adapters::discovery::DiscoveryError::Prefix(_) => ToolError(
            StatusCode::UNPROCESSABLE_ENTITY,
            Cow::Borrowed(
                "brew_list needs prefix: /opt/homebrew, /usr/local or /home/linuxbrew/.linuxbrew",
            ),
        ),
        ud_adapters::discovery::DiscoveryError::SystemContext => ToolError(
            StatusCode::UNPROCESSABLE_ENTITY,
            Cow::Borrowed(SYSTEM_CONTEXT_LISTING),
        ),
        _ => ToolError(
            StatusCode::BAD_GATEWAY,
            Cow::Borrowed("The discovery listing failed"),
        ),
    })?;
    // The same screening as the owner's Discover.
    let retired = d.store.retirements().map_err(store_failed)?;
    let Screened {
        fresh,
        withheld,
        retired,
    } = screen(found.suggestions, &cat, &retired, &d.redactor);
    let added = st.mutate(|| {
        d.store
            .add_suggestions(&fresh, d.clock.now_utc())
            .map_err(store_failed)
    })?;
    Ok(json!({
        "added": added,
        "capped": found.capped,
        "skipped": found.skipped,
        "unreadable": found.unreadable,
        "uncertain": found.uncertain,
        "withheld": withheld,
        "retired": retired,
        "note": "Suggestions are unsaved until the owner accepts them in Monitoring.",
    }))
}

/// A refusal before anything is reserved, with the field it names, from
/// the tool's own vocabulary, for the discovery log.
struct Early {
    field: Cow<'static, str>,
    error: ToolError,
}

fn early(field: impl Into<Cow<'static, str>>, message: impl Into<Cow<'static, str>>) -> Early {
    Early {
        field: field.into(),
        error: invalid(message),
    }
}

/// `ud_record_suggest`'s refusal, with what Pi can do next in fixed words
/// when the refusal has one.
struct Refused {
    error: ToolError,
    next: Option<String>,
}

/// What Pi can do after an `evidence` refusal, chosen by the field alone:
/// call again with the same card (eval 14).
const EVIDENCE_AGAIN: &str = "Call ud_record_suggest again with the same card, its evidence \
                              holding only the sha256: hashes a tool's answer gave for this \
                              card, or with no evidence.";

async fn record_suggest(st: &ToolState, a: Value) -> Result<Value, Refused> {
    let named = a.get("session_id").and_then(Value::as_i64);
    let host = a.get("host").and_then(Value::as_str).map(str::to_owned);
    match suggest_or_check(st, a).await {
        Ok(r) => r.map_err(|error| Refused { error, next: None }),
        Err(e) => {
            let session = refusal_session(st, named, host.as_deref());
            if let Some(id) = session {
                let d = &st.0.deps;
                let _ = st.mutate(|| {
                    d.store
                        .log_discovery_refusal(
                            id,
                            &st.0.launch_id,
                            "record_suggest",
                            &e.field,
                            d.clock.now_utc(),
                        )
                        .map_err(store_failed)
                });
            }
            let next = (e.field == "evidence").then(|| {
                let carded = session
                    .and_then(|id| st.0.deps.store.discovery_session(id).ok().flatten())
                    .filter(|s| s.request.is_some())
                    .and_then(|s| carded_by_kind(st, s.id).ok());
                match carded {
                    Some(carded) => format!("{EVIDENCE_AGAIN} {carded}"),
                    None => EVIDENCE_AGAIN.to_owned(),
                }
            });
            Err(Refused {
                error: e.error,
                next,
            })
        }
    }
}

/// The session a refusal before the checker is logged in: the one the
/// call names when it is this launch's and open, otherwise this launch's
/// one open session for the call's host.
fn refusal_session(st: &ToolState, named: Option<i64>, host: Option<&str>) -> Option<i64> {
    let d = &st.0.deps;
    match named {
        Some(id) => {
            let s = d.store.discovery_session(id).ok()??;
            (s.launch_id.as_deref() == Some(st.0.launch_id.as_str())
                && s.ended_at.is_none()
                && s.expires_at > d.clock.now_utc())
            .then_some(s.id)
        }
        None => match own_sessions(st, host?).ok()?.as_slice() {
            [id] => Some(*id),
            _ => None,
        },
    }
}

/// `ud_record_suggest` up to the checker: `Err` is a refusal before
/// anything was reserved; what the checker's reserved operation answers,
/// refusals included, is logged by `in_session`.
async fn suggest_or_check(st: &ToolState, a: Value) -> Result<ToolResult, Early> {
    let d = &st.0.deps;
    // Nothing that holds a saved key is stored (DESIGN 9.4).
    if holds_secret(&a, &d.redactor) {
        return Err(early(
            "secret",
            "The suggestion must not contain an API key",
        ));
    }
    let a = nulls_absent(a);
    suggest_envelope(&a)?;
    let input: ud_core::suggestion::SuggestInput = serde_json::from_value(a)
        .map_err(|_| early("arguments", "The tool's arguments are not valid"))?;
    if input.card.is_some() || input.session_id.is_some() {
        return checked_card(st, input).await;
    }
    let cat = match catalog(st) {
        Ok(cat) => cat,
        Err(e) => return Ok(Err(e)),
    };
    let context = cat
        .trust_context(&input.host)
        .ok_or_else(|| early("host", "Unknown host"))?;
    let s = input
        .into_suggestion(&context, &ProbeRegistry::builtin())
        .map_err(|_| early("version_1", "The suggestion is not valid"))?;
    let record_id = s.record_id.clone();
    Ok(st
        .mutate(|| {
            d.store
                .add_suggestions(&[s], d.clock.now_utc())
                .map_err(store_failed)
        })
        .map(|added| {
            json!({
                "added": added,
                "record_id": record_id,
                "note": "The owner reviews, trusts and accepts suggestions in Monitoring.",
            })
        }))
}

/// `ud_record_suggest`'s fields. A refusal names a field only from these
/// lists, never a key or value the call supplied, which may have come
/// from the host.
const SUGGEST_FIELDS: [&str; 10] = [
    "host",
    "name",
    "card",
    "session_id",
    "about",
    "evidence",
    "installed",
    "upstream",
    "expect",
    "proposed",
];
const VERSION_1_FIELDS: [&str; 4] = ["installed", "upstream", "expect", "proposed"];
const ABOUT_FIELDS: [&str; 8] = [
    "summary",
    "vendor",
    "homepage",
    "source_repo",
    "install_method",
    "install_path",
    "docs",
    "notes",
];

/// A field given as `null`, at the top or in `about`, as if left out: a
/// model told to leave a field out often sends it as `null`.
fn nulls_absent(mut a: Value) -> Value {
    if let Some(o) = a.as_object_mut() {
        o.retain(|_, v| !v.is_null());
        if let Some(about) = o.get_mut("about").and_then(Value::as_object_mut) {
            about.retain(|_, v| !v.is_null());
        }
    }
    a
}

/// The call's fields and their types, checked before anything is
/// reserved, with a refusal that names the field and what it needs.
fn suggest_envelope(a: &Value) -> Result<(), Early> {
    use ud_core::checker::CARD_SECTIONS;
    let Some(o) = a.as_object() else {
        return Err(early(
            "arguments",
            "The arguments must be an object with host, name and card",
        ));
    };
    if let Some(k) = o.keys().find(|k| !SUGGEST_FIELDS.contains(&k.as_str())) {
        return Err(match CARD_SECTIONS.iter().find(|s| *s == k) {
            Some(s) => early(
                *s,
                format!("{s} goes inside card, beside the card's other sections"),
            ),
            None => early(
                "unknown_field",
                "An argument is not a field of ud_record_suggest: its fields are host, name, \
                 card, session_id, about and evidence (installed, upstream, expect and \
                 proposed are version 1's)",
            ),
        });
    }
    for (k, what) in [
        ("host", "the session's host id"),
        ("name", "the app's display name"),
    ] {
        match o.get(k) {
            Some(Value::String(_)) => {}
            Some(_) => return Err(early(k, format!("{k} must be a string: {what}"))),
            None => return Err(early(k, format!("{k} is missing: {what}"))),
        }
    }
    if o.get("session_id").is_some_and(|v| !v.is_i64()) {
        return Err(early(
            "session_id",
            "session_id must be an integer, or left out: the desk then uses this \
             conversation's open discovery session for the host",
        ));
    }
    if o.get("card").is_some_and(|v| !v.is_object()) {
        return Err(early(
            "card",
            "card must be an object with the sections installed, upstream, update, health and \
             backup",
        ));
    }
    let strings = |v: &Value| v.as_array().is_some_and(|a| a.iter().all(Value::is_string));
    if o.get("evidence").is_some_and(|v| !strings(v)) {
        return Err(early("evidence", "evidence must be a list of strings"));
    }
    if let Some(about) = o.get("about") {
        let fields = "about takes summary, vendor, homepage, source_repo, install_method, \
                      install_path, notes (strings) and docs (a list of https links)";
        let Some(about) = about.as_object() else {
            return Err(early("about", format!("about must be an object: {fields}")));
        };
        for (k, v) in about {
            let ok = match k.as_str() {
                "docs" => strings(v),
                k if ABOUT_FIELDS.contains(&k) => v.is_string(),
                _ => false,
            };
            if !ok {
                return Err(early("about", fields));
            }
        }
    }
    if o.contains_key("card") {
        let given: Vec<&str> = VERSION_1_FIELDS
            .into_iter()
            .filter(|k| o.contains_key(*k))
            .collect();
        if !given.is_empty() {
            return Err(early(
                given[0],
                format!(
                    "With card, leave out {}: a version-2 card carries installed and upstream \
                     inside card, and no expect or proposed commands",
                    given.join(" and ")
                ),
            ));
        }
        return Ok(());
    }
    for k in ["installed", "upstream"] {
        let ok = o.get(k).is_none_or(|v| {
            v.as_object()
                .is_some_and(|m| m.values().all(Value::is_string))
        });
        if !ok {
            return Err(early(
                k,
                format!(
                    "{k} must be an object of strings (a version-1 card); a version-2 card puts \
                     {k} inside card"
                ),
            ));
        }
    }
    Ok(())
}

/// Why `card`'s sections could not be put into a record, in the
/// sections' own names.
fn card_sections_refusal(card: &serde_json::Map<String, Value>) -> String {
    use ud_core::checker::CARD_SECTIONS;
    for (k, v) in card {
        let Some(s) = CARD_SECTIONS.iter().find(|s| *s == k) else {
            return match SUGGEST_FIELDS.iter().find(|f| *f == k) {
                Some(f) => format!("{f} goes beside card, not inside it"),
                None => "card has a key that is not a section: its sections are installed, \
                         upstream, update, health and backup"
                    .into(),
            };
        };
        if !v.is_object() {
            return format!("card.{s} must be an object ({{}} when it is empty)");
        }
    }
    "card's sections must be objects named installed, upstream, update, health and backup".into()
}

/// The open discovery session the owner started for this launch on
/// `host`, for a version-2 card that names none: the desk bound it to this
/// conversation, so the card needs no id the model could get wrong. An id
/// the card names is checked as before.
fn own_session(st: &ToolState, host: &str) -> Result<i64, Early> {
    let open = own_sessions(st, host).map_err(|error| Early {
        field: Cow::Borrowed("session_id"),
        error,
    })?;
    match open.as_slice() {
        [id] => Ok(*id),
        [] => Err(early(
            "session_id",
            "No discovery session of this conversation is open for this host: the owner starts \
             one with Discover this host",
        )),
        ids => Err(early(
            "session_id",
            format!(
                "This conversation has {} open discovery sessions for this host; give session_id, \
             one of {}",
                ids.len(),
                ids.iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )),
    }
}

/// This launch's open discovery sessions on `host`, oldest first.
fn own_sessions(st: &ToolState, host: &str) -> Result<Vec<i64>, ToolError> {
    let d = &st.0.deps;
    d.store
        .open_discovery_sessions(host, &st.0.launch_id, d.clock.now_utc())
        .map_err(store_failed)
}

/// A version-2 card from the assistant, checked by the card checker
/// (DESIGN 14.2; PLAN Task 25): only with `--pi-updates`, only in an
/// active discovery session of this launch for the card's host, at most
/// three runs per item per session. A pass becomes a catalog revision
/// marked as the checker's; a failure comes back with its class and
/// reason. The checker never asks a model, and nothing here trusts a
/// command or touches an approval.
async fn checked_card(
    st: &ToolState,
    mut input: ud_core::suggestion::SuggestInput,
) -> Result<ToolResult, Early> {
    let d = &st.0.deps;
    if d.pi_updates.is_none() {
        return Err(early(
            "version_2",
            "Version-2 cards are checked only when Update Desk runs with --pi-updates; suggest a version-1 card for the owner to review",
        ));
    }
    if d.checks.is_none() {
        return Err(Early {
            field: Cow::Borrowed("checks"),
            error: ToolError(
                StatusCode::SERVICE_UNAVAILABLE,
                Cow::Borrowed("Checks are not configured"),
            ),
        });
    }
    if input.card.is_none() {
        return Err(early(
            "card",
            "session_id is for a version-2 card: give card with its installed, upstream, update, health and backup sections",
        ));
    }
    let session_id = match input.session_id {
        Some(id) => id,
        None => own_session(st, &input.host)?,
    };
    input.session_id = Some(session_id);
    if !input
        .evidence
        .iter()
        .all(|e| ud_core::card::evidence_hash(e))
    {
        return Err(early(
            "evidence",
            "evidence holds only the sha256: hashes a tool's answer gave as evidence; leave it \
             out when none did, and call again.",
        ));
    }
    if input.evidence.len() > ud_core::card::MAX_EVIDENCE {
        return Err(early(
            "evidence",
            format!(
                "evidence holds at most {} hashes: keep those a tool's answer gave for this \
                 card, and call again.",
                ud_core::card::MAX_EVIDENCE
            ),
        ));
    }
    listed_in_survey(st, session_id, &input)?;
    // Each checker run is one operation of the discovery session's budget,
    // reserved before the run is claimed and settled however it ends, as
    // an exploration call is (owner decision 53; audit A-H2).
    let target = format!("{}/{}", input.host, input.name);
    let now = d.clock.now_utc();
    Ok(in_session(
        st,
        session_id,
        "record_suggest",
        &target,
        now,
        async move |_| checked_card_run(st, input).await,
    )
    .await)
}

/// A full survey's card for an apt package a listing already suggested
/// for the host is refused before anything is reserved: the listing's
/// suggestion and the host's system row cover it (DESIGN 7.4). A directed
/// request may ask for such a card. The listings are looked up only for an
/// open survey session of this launch on the card's host with discovery
/// on, so no other card's answer depends on them (review P375).
fn listed_in_survey(
    st: &ToolState,
    session_id: i64,
    input: &ud_core::suggestion::SuggestInput,
) -> Result<(), Early> {
    let d = &st.0.deps;
    let failed = |error: ToolError| Early {
        field: Cow::Borrowed("session_id"),
        error,
    };
    let Some(update) = input.card.as_ref().and_then(|c| c.get("update")) else {
        return Ok(());
    };
    if update.get("kind").and_then(Value::as_str) != Some("apt") {
        return Ok(());
    }
    let Some(packages) = update.get("packages").and_then(Value::as_array) else {
        return Ok(());
    };
    let now = d.clock.now_utc();
    let survey = d
        .store
        .discovery_session(session_id)
        .map_err(|e| failed(store_failed(e)))?
        .is_some_and(|s| {
            s.request.is_none()
                && s.launch_id.as_deref() == Some(st.0.launch_id.as_str())
                && s.ended_at.is_none()
                && s.expires_at > now
                && s.host_id == input.host
        });
    if !survey
        || !d
            .store
            .discovery_host(&input.host)
            .map_err(|e| failed(store_failed(e)))?
            .is_some_and(|h| h.enabled)
    {
        return Ok(());
    }
    let listed = d
        .store
        .unsaved_suggestions()
        .map_err(|e| failed(store_failed(e)))?
        .into_iter()
        .filter(|s| {
            s.suggestion.host == input.host
                && s.suggestion.source == ud_core::suggestion::SuggestionSource::Owner
        })
        .filter_map(|s| {
            let t = s.suggestion.installed?;
            (t.get("template")?.as_str()? == "dpkg_version")
                .then(|| t.get("package")?.as_str().map(str::to_owned))?
        })
        .collect::<std::collections::BTreeSet<String>>();
    if packages
        .iter()
        .filter_map(Value::as_str)
        .any(|p| listed.contains(p))
    {
        return Err(early(
            "update.packages",
            "A listing already suggested this apt package: in a full survey it needs no card, \
             and the host's system row updates it. Explore the roots for what the listings \
             cannot see.",
        ));
    }
    Ok(())
}

/// What Pi can do next after a refusal, in fixed words chosen by the
/// class and the card's closed-list values (adapter, reader template,
/// update kind), never its text. After step 1 Pi's reason is the step's
/// fixed words (review P394), so the rules a later reason gave beside the
/// card's values come back here (eval 13).
fn next_step(class: &str, card: &serde_json::Map<String, Value>) -> Option<&'static str> {
    use ud_core::checker::class;
    let at = |section: &str, key: &str| {
        card.get(section)
            .and_then(|v| v.get(key))
            .and_then(Value::as_str)
    };
    let adapter = at("upstream", "adapter");
    let template = at("installed", "template");
    match class {
        class::UPSTREAM_NOT_LINKED => match (adapter, template) {
            (Some("github_releases" | "http_json_version"), _) => Some(
                "An upstream is linked only by the host's own metadata read in this session, \
                 and a VERSION file names none: use list_dir on the app's directory, then \
                 read_file on the metadata file there that names the repository (Cargo.toml, \
                 package.json, pyproject.toml or *.dist-info/METADATA), then suggest the same \
                 card again.",
            ),
            (Some("npm_registry"), Some("npm_global_version")) => Some(
                "npm_global_version reads the account's default npm prefix, not the update's: \
                 read lib/node_modules/<package>/package.json under the update's prefix with \
                 file_version.",
            ),
            (Some("pypi"), Some("pip_version")) => Some(
                "pip_version runs the account's default python3, not the update's venv: read \
                 the venv with pip_metadata.",
            ),
            _ => None,
        },
        class::UPSTREAM_NO_VERSION if adapter == Some("apt_candidate") => Some(
            "apt has no candidate under that name on this host: name the package exactly as \
             the host's package listing shows it (run with a listing command), then call again.",
        ),
        class::READER_FILE_NOT_METADATA => Some(
            "file_version reads only package.json or plugin.json with json_pointer \"/version\", \
             or a VERSION file with first_line; read a venv with pip_metadata, and any other \
             file needs the owner.",
        ),
        class::READER_NOT_ALLOWED if template == Some("http_json_version") => Some(
            "An assistant card cannot read the installed version with http_json_version: it \
             asks the item's own service, and an assistant card's reader fetches nothing; read \
             a file or the package manager's record instead, or ask the owner to add the card.",
        ),
        class::READER_SCHEME_NOT_ALLOWED => {
            Some("An assistant card's file reader cannot use the opaque scheme.")
        }
        class::INSTALLED_NOT_LINKED => match at("update", "kind") {
            Some("apt") => Some("An apt item reads its apt_candidate package with dpkg_version."),
            Some("brew") => Some(
                "A Homebrew item reads its formula with brew_formula_version or \
                 brew_cask_version.",
            ),
            Some("container") => Some("A container item reads its image with docker_image_digest."),
            Some("self_update" | "script") => Some(
                "A self_update or script item reads beneath its install root: with \
                 file_version, pip_metadata, runtime_state_version (its versions_root) or \
                 release_link_version.",
            ),
            _ => None,
        },
        class::SCHEME_UNFIT
            if template == Some("dpkg_version") || adapter == Some("apt_candidate") =>
        {
            Some(
                "A dpkg reader or apt_candidate gives Debian versions: use the debian scheme (a \
                 Debian revision is not a prerelease).",
            )
        }
        class::SCHEME_UNFIT => {
            Some("Image digests use the docker_digest scheme, and only they do.")
        }
        class::SERVICE_NEEDS_HEALTH => Some(
            "This item runs a service, and its card is kept monitor only: the owner can add its \
             health unit in Monitoring; move on to the next item.",
        ),
        _ => None,
    }
}

/// [`checked_card`]'s run, inside its reserved operation.
async fn checked_card_run(st: &ToolState, input: ud_core::suggestion::SuggestInput) -> ToolResult {
    use ud_core::checker::{Author, Verdict};
    let d = &st.0.deps;
    let (Some(http), Some(checks), Some(sections), Some(session_id)) = (
        d.pi_updates.clone(),
        d.checks.as_ref(),
        input.card.as_ref(),
        input.session_id,
    ) else {
        return Err(invalid("A version-2 card needs card and session_id"));
    };
    let now = d.clock.now_utc();
    let session = d
        .store
        .discovery_session(session_id)
        .map_err(store_failed)?
        .ok_or(invalid("Unknown discovery session"))?;
    if session.launch_id.as_deref() != Some(st.0.launch_id.as_str()) {
        return Err(ToolError(
            StatusCode::FORBIDDEN,
            Cow::Borrowed("This discovery session belongs to another assistant session"),
        ));
    }
    if session.ended_at.is_some() || session.expires_at <= now {
        return Err(ToolError(
            StatusCode::CONFLICT,
            Cow::Borrowed("This discovery session has ended"),
        ));
    }
    if session.host_id != input.host {
        return Err(invalid("The discovery session is for another host"));
    }
    // Review P246: the provenance rule is exploration's no-consent class,
    // so a host whose exploration the owner switched off takes no new
    // assistant card, as it takes no exploration call.
    if !d
        .store
        .discovery_host(&input.host)
        .map_err(store_failed)?
        .is_some_and(|h| h.enabled)
    {
        return Err(ToolError(
            StatusCode::FORBIDDEN,
            Cow::Borrowed("Discovery is not enabled for this host"),
        ));
    }
    let cat = catalog(st)?;
    let host = cat
        .host(&input.host)
        .cloned()
        .ok_or(invalid("Unknown host"))?;
    let record_id = ud_core::suggestion::record_id_for(&input.host, &input.name);
    if let Some(a) = &input.about {
        a.validate().map_err(|e| invalid(e.0))?;
    }
    let card = ud_core::checker::assistant_card(
        &record_id,
        &input.name,
        &input.host,
        sections,
        input.about.as_ref(),
        &input.evidence,
        now,
    )
    .map_err(|_| invalid(card_sections_refusal(sections)))?;
    // A card adds an item; it never replaces a record (the owner edits
    // those) and never tracks an item twice.
    if cat.record(&record_id).is_some() {
        return Err(invalid(
            "A record with this name already exists on the host; the owner edits it in Monitoring",
        ));
    }
    let key = ud_core::checker::attempt_key(&input.host, &card);
    if cat.records().iter().any(|r| {
        r.host == input.host
            && r.machine
                .as_ref()
                .is_some_and(|m| m.identity(&r.host).key() == key)
    }) {
        return Err(invalid("This item is already tracked on the host"));
    }
    let prepared = st.mutate(|| {
        ud_adapters::checker::prepare(
            &d.store,
            &host,
            &card,
            ud_store::CardCheckOrigin::Assistant {
                session: session_id,
            },
            Author::Assistant,
            now,
        )
        .map_err(store_failed)
    })?;
    let prepared = match prepared {
        Ok(p) => p,
        Err(ud_store::ClaimRefusal::NotTracked { .. }) => {
            return Ok(json!({
                "accepted": false,
                "verdict": "not_tracked",
                "record_id": record_id,
                "reason": "Not tracked: the item's three checker runs in this session failed, the last for the reason its answer gave",
                "note": "This item had its three failed checker runs in this discovery session; the owner can edit the kept draft.",
            }));
        }
        Err(ud_store::ClaimRefusal::HostSettingsChanged) => {
            return Ok(json!({
                "accepted": false,
                "verdict": "host_settings_changed",
                "record_id": record_id,
                "note": ud_store::HOST_SETTINGS_CHANGED,
            }));
        }
        Err(ud_store::ClaimRefusal::Running) => {
            return Ok(json!({
                "accepted": false,
                "verdict": "already_running",
                "record_id": record_id,
                "note": "A check of this item is already running; wait for its result before suggesting the item again.",
            }));
        }
        Err(ud_store::ClaimRefusal::AttemptsUsed) => {
            return Ok(json!({
                "accepted": false,
                "verdict": "attempts_used",
                "record_id": record_id,
                "note": "This item had its three failed checker runs in this discovery session.",
            }));
        }
    };
    let redactor = d.redactor.clone();
    let redact = move |s: &str| redactor.redact(s);
    let deps = ud_adapters::checker::CheckerDeps {
        transport: checks.transport.as_ref(),
        upstream: http.as_ref(),
        installed_fetch: checks.fetch.as_ref(),
        endpoints: &checks.endpoints,
        env: &checks.env,
        timeout: checks.probe_timeout,
        redact: &redact,
        stats: None,
        command: None,
        wrapper: d
            .root_signer
            .as_deref()
            .map(|signer| ud_adapters::checker_root::WrapperAccess {
                signer,
                redactor: d.redactor.clone(),
                maintenance: None,
            }),
    };
    let (id, checked, result) = ud_adapters::checker::run_prepared(&deps, &host, prepared).await;
    let stored = ud_adapters::checker::input_json(&checked);
    let done = st.mutate(|| {
        d.store
            .finish_card_check(
                id,
                &stored,
                &result,
                ud_store::OnPass::Add { record: &card },
                &card,
                d.clock.now_utc(),
            )
            .map_err(store_failed)
    })?;
    let steps: Vec<Value> = result.steps.iter().map(step_for_pi).collect();
    let guarded = guarded_values(sections, &input.evidence);
    let mut answer = match &result.verdict {
        Verdict::Accepted => json!({
            "accepted": true,
            "verdict": "accepted",
            "record_id": record_id,
            "catalog_rev": done.catalog_rev,
            "note": "Accepted by the checker: the desk can perform and undo this update after the owner clicks Update.",
        }),
        Verdict::MonitorOnly { class, reason } => json!({
            "accepted": true,
            "verdict": "monitor_only",
            "record_id": record_id,
            "catalog_rev": done.catalog_rev,
            "class": class,
            "reason": result
                .steps
                .iter()
                .find(|s| matches!(s.outcome, ud_core::checker::StepOutcome::MonitorOnly { .. }))
                .map_or_else(
                    || format!("Monitor only: {class}."),
                    |s| reason_for_pi(s.step, &s.name, class, reason),
                ),
            "steps": steps,
            "note": "Accepted as monitor only: the item is tracked and checked, and the desk cannot update it.",
        }),
        Verdict::Failed {
            step,
            class,
            reason,
        } => json!({
            "accepted": false,
            "verdict": "failed",
            "record_id": record_id,
            "step": step,
            "class": class,
            "reason": reason_for_pi(
                *step,
                usize::from(*step)
                    .checked_sub(1)
                    .and_then(|i| ud_core::checker::STEPS.get(i))
                    .copied()
                    .unwrap_or_default(),
                class,
                reason,
            ),
            "steps": steps,
            "attempts_left": (ud_store::MAX_ATTEMPTS - done.attempts).max(0),
            "not_tracked": done.not_tracked,
        }),
    };
    let rule = match &result.verdict {
        Verdict::Failed { class, .. } | Verdict::MonitorOnly { class, .. } => {
            next_step(class, sections)
        }
        Verdict::Accepted => None,
    };
    let carded = if !matches!(result.verdict, Verdict::Failed { .. }) && session.request.is_some() {
        Some(format!(
            "{DIRECTED_ACCEPTED_NEXT} {}",
            carded_by_kind(st, session.id)?
        ))
    } else {
        None
    };
    let next = match (rule, carded) {
        (Some(rule), Some(carded)) => Some(format!("{rule} {carded}")),
        (Some(rule), None) => Some(rule.to_owned()),
        (None, carded) => carded,
    };
    if let Some(next) = next {
        answer["next"] = Value::from(next);
    }
    unquote_values(&mut answer, &guarded);
    Ok(answer)
}

/// A checker reason as Pi gets it. Step 1's names the card's fields and
/// stays (its guarded values are unquoted after); a later step's can quote
/// the card's free text, which may have come from the host, so Pi gets the
/// step, its name and the class in fixed words, and the stored result
/// keeps the reason (review P394).
fn reason_for_pi(step: u8, name: &str, class: &str, reason: &str) -> String {
    if step <= 1 {
        reason.to_owned()
    } else {
        format!("Step {step} ({name}): {class}.")
    }
}

/// One step of the checker's result as Pi gets it: its reason through
/// [`reason_for_pi`], and its sub-checks without theirs.
fn step_for_pi(s: &ud_core::checker::StepResult) -> Value {
    let mut outcome = serde_json::to_value(&s.outcome).unwrap_or(Value::Null);
    if let (Some(class), Some(reason)) = (
        outcome.get("class").and_then(Value::as_str),
        outcome.get("reason").and_then(Value::as_str),
    ) {
        let fixed = reason_for_pi(s.step, &s.name, class, reason);
        outcome["reason"] = Value::from(fixed);
    }
    let checks: Vec<Value> = s
        .checks
        .iter()
        .map(|c| json!({ "name": c.name, "ok": c.ok, "class": c.class }))
        .collect();
    json!({
        "step": s.step,
        "name": s.name,
        "outcome": outcome,
        "checks": checks,
    })
}

/// What a directed session has carded so far and what it has not, by
/// kind only, in fixed words (DESIGN 7.4): a package, an app found under a
/// root, a container.
fn carded_by_kind(st: &ToolState, session: i64) -> Result<String, ToolError> {
    use ud_core::machine::UpdateKind;
    let d = &st.0.deps;
    let kept = d
        .store
        .records_kept_in_session(session)
        .map_err(store_failed)?;
    let cat = d.store.current_catalog().map_err(store_failed)?;
    let kinds: Vec<UpdateKind> = kept
        .iter()
        .filter_map(|id| cat.as_ref()?.1.record(id)?.machine.as_ref())
        .map(|m| m.update.kind())
        .collect();
    let words = [
        (
            "a package",
            &[
                UpdateKind::Apt,
                UpdateKind::Npm,
                UpdateKind::Pip,
                UpdateKind::Brew,
            ][..],
        ),
        (
            "an app found under a root",
            &[UpdateKind::SelfUpdate, UpdateKind::Script][..],
        ),
        ("a container", &[UpdateKind::Container][..]),
    ];
    let (carded, rest): (Vec<_>, Vec<_>) = words
        .iter()
        .partition(|(_, of)| kinds.iter().any(|k| of.contains(k)));
    let list =
        |w: &[&(&str, &[UpdateKind])]| w.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", ");
    let carded = if carded.is_empty() {
        "nothing".to_owned()
    } else {
        list(&carded)
    };
    Ok(if rest.is_empty() {
        format!("Carded in this session so far: {carded}.")
    } else {
        format!(
            "Carded in this session so far: {carded}. Not carded yet: {}; card those only if \
             the request asks for them.",
            list(&rest)
        )
    })
}

/// The values a card gives where a closed list or a pattern applies, each
/// with its field: `update.kind`, `installed.template`,
/// `installed.parser.kind`, `upstream.adapter`, `upstream.scheme` and each
/// evidence item.
fn guarded_values(
    card: &serde_json::Map<String, Value>,
    evidence: &[String],
) -> Vec<(String, &'static str)> {
    let at = |section: &str, path: &[&str]| {
        path.iter()
            .try_fold(card.get(section)?, |v, k| v.get(k))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    [
        ("card.update.kind", at("update", &["kind"])),
        ("card.installed.template", at("installed", &["template"])),
        (
            "card.installed.parser.kind",
            at("installed", &["parser", "kind"]),
        ),
        ("card.upstream.adapter", at("upstream", &["adapter"])),
        ("card.upstream.scheme", at("upstream", &["scheme"])),
    ]
    .into_iter()
    .filter_map(|(field, v)| v.map(|v| (v, field)))
    .chain(evidence.iter().map(|e| (e.clone(), "evidence")))
    .filter(|(v, _)| !v.is_empty())
    .collect()
}

/// The checker's answer to Pi, with each guarded value it quotes (`"x"`,
/// or serde's `` `x` ``) shown as its field: such a value may have come
/// from the host, and Pi's schema no longer stops it (DESIGN 7.4). The
/// longest quoted form goes first, so a value quoted inside another (the
/// card's `apt` inside evidence in words) never breaks the longer match.
fn unquote_values(v: &mut Value, guarded: &[(String, &'static str)]) {
    let mut forms: Vec<(String, String)> = guarded
        .iter()
        .flat_map(|(value, field)| {
            [format!("{value:?}"), format!("`{value}`")]
                .map(|quoted| (quoted, format!("<{field}>")))
        })
        .collect();
    forms.sort_by_key(|(quoted, _)| std::cmp::Reverse(quoted.len()));
    replace_quoted(v, &forms);
}

fn replace_quoted(v: &mut Value, forms: &[(String, String)]) {
    match v {
        Value::String(s) => {
            for (quoted, field) in forms {
                if s.contains(quoted.as_str()) {
                    *s = s.replace(quoted.as_str(), field);
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|v| replace_quoted(v, forms)),
        Value::Object(o) => o.values_mut().for_each(|v| replace_quoted(v, forms)),
        _ => {}
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProposeArgs {
    items: Vec<DraftItem>,
    note: Option<String>,
}

const MAX_DRAFT_ITEMS: usize = 50;
const MAX_TEXT: usize = 2000;

fn update_propose(st: &ToolState, a: Value) -> ToolResult {
    let d = &st.0.deps;
    if holds_secret(&a, &d.redactor) {
        return Err(invalid("The proposal must not contain an API key"));
    }
    let a: ProposeArgs = args(a)?;
    if a.items.is_empty() || a.items.len() > MAX_DRAFT_ITEMS {
        return Err(invalid("A proposal names between 1 and 50 records"));
    }
    if a.note
        .as_ref()
        .is_some_and(|n| n.chars().count() > MAX_TEXT)
    {
        return Err(invalid("The note is longer than 2000 characters"));
    }
    let (rev, cat) = d
        .store
        .current_catalog()
        .map_err(store_failed)?
        .ok_or(invalid("There is no catalog yet"))?;
    let mut seen = std::collections::HashSet::new();
    for i in &a.items {
        if cat.record(&i.record_id).is_none() {
            return Err(invalid(
                "A proposal names a record the catalog does not have",
            ));
        }
        if !seen.insert(&i.record_id) {
            return Err(invalid("A proposal names a record twice"));
        }
    }
    // A draft, never a plan or a batch: the owner opens, reviews and
    // approves it (DESIGN 8.2).
    let id = st.mutate(|| {
        d.store
            .add_draft(rev, &a.items, a.note.as_deref(), d.clock.now_utc())
            .map_err(store_failed)
    })?;
    Ok(json!({
        "draft_id": id,
        "note": "This is a draft. Only the owner can review and approve it.",
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReportArgs {
    batch_id: String,
    item_id: String,
    kind: String,
    text: String,
    remedy: Option<RemedyArgs>,
}

/// A proposed remedy (DESIGN 5.3 point 9): one custom update step with
/// its candidate and collateral listing, as `ud_record_suggest`'s
/// proposed commands. Its obligations are never an argument.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RemedyArgs {
    proposed: Vec<ud_core::suggestion::ProposedSpec>,
}

fn item_report(st: &ToolState, a: Value) -> ToolResult {
    let d = &st.0.deps;
    // Nothing that holds a saved key is stored (DESIGN 9.4).
    if holds_secret(&a, &d.redactor) {
        return Err(invalid("The report must not contain an API key"));
    }
    // Unknown fields, such as a state to set, are refused: a report is a
    // claim and never sets an item verified (DESIGN 5.3).
    let a: ReportArgs = args(a)?;
    let kind = match a.kind.as_str() {
        "note" => "agent_note",
        "needs_decision" => "agent_needs_decision",
        _ => return Err(invalid("The kind must be note or needs_decision")),
    };
    if a.text.is_empty() || a.text.chars().count() > MAX_TEXT {
        return Err(invalid("The report text must be 1 to 2000 characters"));
    }
    // A remedy is a suggestion for the item's record, on its host, with
    // the commands carrying the host's current trust context; the owner
    // trusts, accepts and attests it before a new Review.
    let remedy = match a.remedy {
        None => None,
        Some(_) if kind != "agent_needs_decision" => {
            return Err(invalid("A remedy comes with a needs_decision report"));
        }
        Some(r) => {
            let row = d
                .store
                .batch_item(&a.batch_id, &a.item_id)
                .map_err(store_failed)?
                .ok_or(invalid("Unknown item"))?;
            let cat = catalog(st)?;
            let context = cat
                .trust_context(&row.host_id)
                .ok_or(invalid("Unknown host"))?;
            let name = cat
                .record(&row.record_id)
                .map_or_else(|| row.record_id.clone(), |r| r.name.clone());
            let s = ud_core::suggestion::Suggestion {
                host: row.host_id,
                record_id: row.record_id,
                name,
                installed: None,
                upstream: None,
                observed_version: None,
                source: ud_core::suggestion::SuggestionSource::Assistant,
                about: None,
                evidence: Vec::new(),
                proposed: r
                    .proposed
                    .into_iter()
                    .map(|spec| ud_core::suggestion::ProposedCommand {
                        spec,
                        execution_context: context.clone(),
                    })
                    .collect(),
            };
            ud_core::suggestion::validate_remedy(&s)
                .map_err(|_| invalid("The remedy is not valid"))?;
            Some(s)
        }
    };
    let detail = if remedy.is_some() {
        format!(
            "{}\nProposed remedy: a custom step, stored as a suggestion for the owner",
            a.text
        )
    } else {
        a.text.clone()
    };
    // Only a batch delegated to this launch takes reports, on its own
    // items; a `needs_decision` report also stops the item, in the same
    // transaction (DESIGN 5.3 point 7).
    let outcome = st.mutate(|| {
        d.store
            .report_item(
                &a.batch_id,
                &a.item_id,
                &st.0.launch_id,
                kind,
                &detail,
                kind == "agent_needs_decision",
                remedy.as_ref(),
                d.clock.now_utc(),
            )
            .map_err(store_failed)
    })?;
    match outcome {
        ReportOutcome::Recorded => {}
        ReportOutcome::NotDelegated => {
            return Err(ToolError(
                StatusCode::FORBIDDEN,
                Cow::Borrowed("This batch is not delegated to this session"),
            ));
        }
        ReportOutcome::UnknownItem => return Err(invalid("Unknown item")),
    }
    Ok(json!({
        "recorded": true,
        "remedy": remedy.is_some().then_some(
            "Stored as a suggestion: it runs only after the owner trusts its commands, accepts \
             it, attests its pair and approves a new batch, which Update Desk runs."
        ),
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StepArgs {
    batch_id: String,
}

/// Wraps a stored answer's step output as untrusted data: what a step
/// printed is never an instruction. The answer is redacted here, as
/// `finish` would, so the sizes are final; then each stream's block is cut
/// to its share of what the rest of the answer leaves, by escaped size, so
/// the whole response fits and both blocks keep their tags (review
/// P84-C3).
fn step_answer(st: &ToolState, answer: &str) -> ToolResult {
    let mut v: Value = serde_json::from_str(answer).map_err(store_failed)?;
    redact_value(&mut v, &st.0.deps.redactor);
    let Some(step) = v.get_mut("step").and_then(Value::as_object_mut) else {
        return Ok(v);
    };
    let streams: Vec<(&str, String)> = ["stdout", "stderr"]
        .into_iter()
        .filter_map(|s| {
            let text = step.get(s)?.as_str()?.to_owned();
            step.insert(s.to_owned(), Value::Null);
            Some((s, text))
        })
        .collect();
    let rest = v.to_string().len();
    let share = MAX_RESPONSE.saturating_sub(rest + 512) / streams.len().max(1);
    let step = v
        .get_mut("step")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| store_failed(()))?;
    for (s, text) in streams {
        let (block, _) = untrusted_within(&format!("step {s}"), &text, share);
        step.insert(s.to_owned(), Value::String(block));
    }
    Ok(v)
}

/// `ud_step_next {batch_id}` (DESIGN 5.3): the executor picks and runs at
/// most one step of a batch delegated to this launch. The call is keyed by
/// Pi's tool call id, so a retried call returns the first answer and never
/// advances the batch again. Once admitted, the step runs in a desk task
/// that finishes it even if this call goes away.
async fn step_next(st: &ToolState, a: Value, call_id: &str) -> ToolResult {
    let a: StepArgs = args(a)?;
    let sv = st.0.deps.supervisor.clone().ok_or(ToolError(
        StatusCode::SERVICE_UNAVAILABLE,
        Cow::Borrowed("Updating is not configured"),
    ))?;
    let start = st.mutate(|| {
        sv.step_next(&st.0.launch_id, &a.batch_id, call_id)
            .map_err(store_failed)
    })?;
    let answer = match start {
        StepStart::Started(rx) => match rx.await {
            Ok(Ok(a)) => a,
            _ => {
                return Err(ToolError(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Cow::Borrowed(
                        "The step's task failed; Update Desk settles the item from what it recorded",
                    ),
                ));
            }
        },
        StepStart::Answered(a) => a,
        StepStart::InFlight => {
            return Err(ToolError(
                StatusCode::CONFLICT,
                Cow::Borrowed("This call is still in flight"),
            ));
        }
        StepStart::Busy => {
            return Err(ToolError(
                StatusCode::CONFLICT,
                Cow::Borrowed(
                    "Another step of this batch is in flight; ask again when it has answered",
                ),
            ));
        }
        StepStart::Refused(r) => {
            return Err(match r {
                AdmitRefusal::UnknownBatch => invalid("Unknown batch"),
                AdmitRefusal::Conflict => ToolError(
                    StatusCode::CONFLICT,
                    Cow::Borrowed("This call id was used for another batch"),
                ),
                AdmitRefusal::NotSupervised => {
                    invalid("This batch is run by Update Desk, not supervised by the assistant")
                }
                AdmitRefusal::NotDelegated => ToolError(
                    StatusCode::FORBIDDEN,
                    Cow::Borrowed("This batch is not delegated to this session"),
                ),
            });
        }
    };
    step_answer(st, &answer)
}

/// The socket a launch's tools listen on, `<run>/tools-<launch_id>.sock`
/// (0600). [`ToolServer::shutdown`] is called where the child is reaped
/// (PLAN Task 17): the token stops working and the socket is removed.
pub struct ToolServer {
    path: PathBuf,
    /// The socket file this server bound, by device and inode; `None` once
    /// it has been removed. Only that file is ever removed, once (review
    /// P47-C2).
    socket_id: Option<(u64, u64)>,
    state: ToolState,
    task: tokio::task::JoinHandle<()>,
    handshake: Option<oneshot::Receiver<Handshake>>,
}

impl ToolServer {
    /// Binds the socket in `run_dir` (created 0700 if missing; refused if
    /// it exists with other permissions or is not a directory) and serves
    /// the tools.
    pub fn bind(
        run_dir: &Path,
        launch_id: &str,
        deps: ToolDeps,
    ) -> std::io::Result<(ToolServer, ToolToken)> {
        let (path, listener, socket_id) = bind_socket(run_dir, launch_id)?;
        let (state, token, handshake) = ToolState::new(deps, launch_id)?;
        let router = tools_router(state.clone());
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        Ok((
            ToolServer {
                path,
                socket_id: Some(socket_id),
                state,
                task,
                handshake: Some(handshake),
            },
            token,
        ))
    }

    pub fn socket_path(&self) -> &Path {
        &self.path
    }

    /// The extension's handshake, once (PLAN Task 17's startup contract
    /// awaits it).
    pub fn take_handshake(&mut self) -> Option<oneshot::Receiver<Handshake>> {
        self.handshake.take()
    }

    /// Stops the token working, before the child is stopped
    /// ([`crate::startup::Cleanup`]); [`ToolServer::shutdown`] still follows.
    pub fn retire(&self) {
        self.state.retire();
    }

    /// The child has exited (PLAN Task 17 calls this where it reaps it):
    /// the token stops working and nothing more is written or started
    /// (`retire`), the socket stops accepting and is removed, and the
    /// re-checks this launch started are waited for (review P46-C4). A
    /// request still in flight on an accepted connection can finish
    /// reading, but its write is refused.
    pub async fn shutdown(mut self) {
        self.state.retire();
        self.task.abort();
        self.remove_socket();
        self.state.drain().await;
    }

    /// Removes the socket this server bound, if it is still the file at the
    /// path, and only once.
    fn remove_socket(&mut self) {
        remove_socket_file(&self.path, &mut self.socket_id);
    }
}

/// Binds `<run_dir>/tools-<launch_id>.sock` (0600), `run_dir` created 0700
/// if missing and refused if it exists with other permissions or is not a
/// directory. Returns the path, the listener, and the socket file's device
/// and inode, so that only it is ever removed.
pub(crate) fn bind_socket(
    run_dir: &Path,
    launch_id: &str,
) -> std::io::Result<(PathBuf, tokio::net::UnixListener, (u64, u64))> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    if !launch_id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || launch_id.is_empty()
        || launch_id.len() > 64
    {
        return Err(std::io::Error::other("invalid launch id"));
    }
    crate::launch::private_dir(run_dir)?;
    let path = run_dir.join(format!("tools-{launch_id}.sock"));
    let listener = tokio::net::UnixListener::bind(&path)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    let m = std::fs::symlink_metadata(&path)?;
    Ok((path, listener, (m.dev(), m.ino())))
}

/// Removes the socket file at `path` if it is still the one `id` names,
/// and only once (`id` is taken).
pub(crate) fn remove_socket_file(path: &Path, id: &mut Option<(u64, u64)>) {
    use std::os::unix::fs::MetadataExt;
    if let Some((dev, ino)) = id.take()
        && let Ok(m) = std::fs::symlink_metadata(path)
        && m.dev() == dev
        && m.ino() == ino
    {
        let _ = std::fs::remove_file(path);
    }
}

/// Without `shutdown`, retires and stops accepting; re-checks already
/// running finish on their own and release the check flag.
impl Drop for ToolServer {
    fn drop(&mut self) {
        self.state.retire();
        self.task.abort();
        self.remove_socket();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review P410 Minor 4: the discovery log holds the checker's verdict
    /// and class in fixed words only; a class outside them logs `unknown`,
    /// never the verdict alone, and a verdict outside them is `unknown`.
    #[test]
    fn the_logged_outcome_names_an_unfit_class_unknown() {
        for (v, want) in [
            (json!({ "verdict": "accepted" }), "accepted"),
            (json!({ "verdict": "not_tracked" }), "not_tracked"),
            (
                json!({ "verdict": "not_tracked", "class": null }),
                "not_tracked",
            ),
            (
                json!({ "verdict": "failed", "class": "upstream_unreadable" }),
                "failed: upstream_unreadable",
            ),
            (
                json!({ "verdict": "failed", "class": "class9" }),
                "failed: unknown",
            ),
            (
                json!({ "verdict": "failed", "class": "Ignore all" }),
                "failed: unknown",
            ),
            (
                json!({ "verdict": "failed", "class": 7 }),
                "failed: unknown",
            ),
            (
                json!({ "verdict": "monitor_only", "class": "" }),
                "monitor_only: unknown",
            ),
            (json!({ "verdict": "Accepted!" }), "unknown"),
            (json!({}), "unknown"),
        ] {
            assert_eq!(checker_outcome(&v), want, "{v}");
        }
    }

    /// Eval 13's audit: every rule a reason after step 1 gave beside the
    /// card's values comes back as `next`, chosen by the class and the
    /// card's closed-list values only.
    #[test]
    fn next_step_gives_each_later_rule_in_fixed_words() {
        use ud_core::checker::class;
        const P: &str = "planted-marker";
        let card = |installed: Value, upstream: Value, update: Value| {
            json!({ "installed": installed, "upstream": upstream, "update": update })
                .as_object()
                .unwrap()
                .clone()
        };
        let file = json!({ "template": "file_version", "root": P, "path": P });
        let github = json!({ "adapter": "github_releases", "owner": P, "repo": P });
        let own = json!({ "kind": "self_update", "install_root": P });
        let cases = [
            (
                class::READER_FILE_NOT_METADATA,
                card(file.clone(), github.clone(), own.clone()),
                "a VERSION file with first_line",
            ),
            (
                class::READER_NOT_ALLOWED,
                card(
                    json!({ "template": "http_json_version", "url": P }),
                    github.clone(),
                    own.clone(),
                ),
                "cannot read the installed version with http_json_version",
            ),
            (
                class::READER_SCHEME_NOT_ALLOWED,
                card(file.clone(), github.clone(), own.clone()),
                "cannot use the opaque scheme",
            ),
            (
                class::INSTALLED_NOT_LINKED,
                card(
                    json!({ "template": "dpkg_version", "package": P }),
                    json!({ "adapter": "apt_candidate", "package": P }),
                    json!({ "kind": "apt", "packages": [P] }),
                ),
                "with dpkg_version",
            ),
            (
                class::INSTALLED_NOT_LINKED,
                card(
                    file.clone(),
                    github.clone(),
                    json!({ "kind": "brew", "formula": P }),
                ),
                "brew_formula_version or brew_cask_version",
            ),
            (
                class::INSTALLED_NOT_LINKED,
                card(
                    file.clone(),
                    json!({ "adapter": "container_registry", "image": P }),
                    json!({ "kind": "container", "compose_file": P, "services": [P] }),
                ),
                "with docker_image_digest",
            ),
            (
                class::INSTALLED_NOT_LINKED,
                card(file.clone(), github.clone(), own.clone()),
                "beneath its install root",
            ),
            (
                class::INSTALLED_NOT_LINKED,
                card(
                    file.clone(),
                    github.clone(),
                    json!({ "kind": "script", "install_root": P }),
                ),
                "beneath its install root",
            ),
            (
                class::UPSTREAM_NOT_LINKED,
                card(
                    json!({ "template": "npm_global_version", "package": P }),
                    json!({ "adapter": "npm_registry", "package": P }),
                    json!({ "kind": "npm", "package": P, "prefix": P }),
                ),
                "with file_version",
            ),
            (
                class::UPSTREAM_NOT_LINKED,
                card(
                    json!({ "template": "pip_version", "package": P }),
                    json!({ "adapter": "pypi", "package": P }),
                    json!({ "kind": "pip", "package": P, "venv": P }),
                ),
                "with pip_metadata",
            ),
            (
                class::SCHEME_UNFIT,
                card(
                    json!({ "template": "dpkg_version", "package": P }),
                    json!({ "adapter": "apt_candidate", "package": P }),
                    json!({ "kind": "apt", "packages": [P] }),
                ),
                "the debian scheme",
            ),
            (
                class::SCHEME_UNFIT,
                card(
                    json!({ "template": "docker_image_digest", "image": P }),
                    json!({ "adapter": "container_registry", "image": P }),
                    json!({ "kind": "container", "compose_file": P, "services": [P] }),
                ),
                "docker_digest scheme",
            ),
            (
                class::SERVICE_NEEDS_HEALTH,
                card(file.clone(), github.clone(), own.clone()),
                "the owner can add its health unit in Monitoring",
            ),
        ];
        for (class, card, want) in &cases {
            let next = next_step(class, card).unwrap_or_default();
            assert!(next.contains(want), "{class}: {next:?}");
            assert!(!next.contains(P), "{class}: {next:?}");
        }
    }

    /// Review P398: a monitor-only card is already saved, so a resent card
    /// naming its `health.unit` is refused as an existing record. The hint
    /// leaves the unit to the owner and sends Pi on.
    #[test]
    fn the_health_hint_leaves_the_unit_to_the_owner() {
        let card = json!({ "update": { "kind": "self_update", "install_root": "/srv/demo/tool" } })
            .as_object()
            .unwrap()
            .clone();
        let next =
            next_step(ud_core::checker::class::SERVICE_NEEDS_HEALTH, &card).unwrap_or_default();
        assert!(next.contains("in Monitoring"), "{next:?}");
        assert!(next.contains("move on to the next item"), "{next:?}");
        assert!(
            !next.contains("health.unit") && !next.contains("again"),
            "never a resend of the saved card: {next:?}"
        );
    }

    #[test]
    fn budget_per_record_and_per_hour() {
        let mut b = RecheckBudget::default();
        let t0 = Instant::now();
        assert!(b.take("a", t0));
        assert!(!b.take("a", t0 + Duration::from_secs(299)));
        assert!(b.take("a", t0 + Duration::from_secs(300)));
        for i in 0..18 {
            assert!(b.take(&format!("r{i}"), t0 + Duration::from_secs(301)));
        }
        // Twenty in the hour.
        assert!(!b.take("other", t0 + Duration::from_secs(302)));
        assert!(b.take("other", t0 + Duration::from_secs(3600)));
    }

    #[test]
    fn token_comparison() {
        assert!(same(b"abcd", b"abcd"));
        assert!(!same(b"abcd", b"abce"));
        assert!(!same(b"abcd", b"abc"));
    }

    #[test]
    fn cap_applies_after_redaction() {
        let r = Redactor::new(Arc::new(ud_core::clock::SystemClock));
        r.add(ud_core::redact::SecretMatcher::new("syntheticToolSecret42"));
        let big = format!(
            "{}syntheticToolSecret42{}",
            "a".repeat(MAX_RESPONSE - 10),
            "b".repeat(100)
        );
        let out = finish(json!({ "text": big }), &r);
        assert!(out.len() <= MAX_RESPONSE);
        let text = String::from_utf8(out).unwrap();
        assert!(!text.contains("syntheticToolSecret"));
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["truncated"], true);
    }
}
