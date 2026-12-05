//! The owner's side of assistant-led discovery (DESIGN 7.8; PLAN Task 20b
//! Part 1): which hosts may be explored and under which roots, the
//! sessions the owner starts, their log, and the owner's answer for each
//! file the assistant asked to read. The assistant itself reaches none of
//! these routes.

use axum::Json;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};
use ud_adapters::explore::{Denylist, Roots};
use ud_store::DiscoveryHost;

use super::monitoring::{ApiError, ApiResult, invalid};
use crate::assistant::{Outgoing, PanelError, send};
use crate::body::{SafePath, SecretJson};
use crate::errors::WebError;
use crate::{AppState, OwnerSession, RecentAuth};

/// What is proposed before the owner sets roots (DESIGN 7.8).
const DEFAULT_ROOTS: [&str; 2] = ["/usr/local", "/opt"];
/// The longest directed request.
const REQUEST_MAX: usize = 2000;

fn host_known(state: &AppState, host_id: &str) -> Result<ud_core::hosts::HostSpec, ApiError> {
    let (_, cat) = state
        .0
        .store
        .current_catalog()?
        .ok_or_else(|| invalid("There is no catalog yet"))?;
    cat.host(host_id)
        .cloned()
        .ok_or_else(|| invalid("Unknown host"))
}

/// Refuses with the host's way out while `host`'s latest enrolment revision
/// is one this build cannot read (review P421 finding 2).
fn readable(state: &AppState, host: &ud_core::hosts::HostSpec) -> Result<(), ApiError> {
    match state.0.store.host_enrolment(&host.id) {
        Err(ud_store::StoreError::Corrupt(_)) => Err(ApiError::Changed(
            crate::view::unreadable(host, state.pi_updates()).into(),
        )),
        Ok(_) => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// Review P412: a save names the host card's settings digest its page was
/// shown for, and one shown for another destination saves nothing.
const MOVED: &str = "This host's destination changed after its settings were shown; nothing \
                     was saved. Reload them.";

/// `GET /api/discovery/hosts/{id}`: the host's settings, or the proposal,
/// with the host card's settings digest (`destination`) a save sends back.
pub(crate) async fn get_host(
    State(state): State<AppState>,
    _s: OwnerSession,
    SafePath(host_id): SafePath<String>,
) -> ApiResult {
    let host = host_known(&state, &host_id)?;
    readable(&state, &host)?;
    let destination = state.0.store.destination_token(&host_id)?;
    let h = state.0.store.discovery_host(&host_id)?;
    // Without `--pi-updates`, an SSH host is explored under its current
    // enrolment's roots only (DESIGN 15.3), and nothing here can change
    // them: these are the roots shown.
    if !state.pi_updates() && host.transport != ud_core::hosts::Transport::Local {
        let roots = state
            .0
            .store
            .current_enrolment(&host)?
            .map(|e| e.enrolment.exploration_roots)
            .unwrap_or_default();
        return Ok(Json(json!({
            "enabled": h.as_ref().is_some_and(|h| h.enabled),
            "roots": roots,
            "roots_from": "enrolment",
            "denylist": h.as_ref().map(|h| h.denylist.clone()).unwrap_or_default(),
            "saved": h.is_some(),
            "destination": destination,
        })));
    }
    // With `--pi-updates` the roots live in the host's enrolment record
    // only (PLAN Task 27): they are read from it, and a host without one
    // shows the proposal.
    if state.pi_updates() {
        let record = state.0.store.host_enrolment(&host_id)?;
        let (roots, from) = match &record {
            Some(e) => (e.enrolment.exploration_roots.clone(), "enrolment"),
            None => (DEFAULT_ROOTS.map(str::to_owned).to_vec(), "proposal"),
        };
        return Ok(Json(json!({
            "enabled": h.as_ref().is_some_and(|h| h.enabled),
            "roots": roots,
            "roots_from": from,
            "enrolment_rev": record.map(|e| e.rev),
            "denylist": h.as_ref().map(|h| h.denylist.clone()).unwrap_or_default(),
            "saved": h.is_some(),
            "destination": destination,
        })));
    }
    Ok(Json(match h {
        Some(h) => json!({
            "enabled": h.enabled, "roots": h.roots, "denylist": h.denylist, "saved": true,
            "destination": destination,
        }),
        None => json!({
            "enabled": false, "roots": DEFAULT_ROOTS, "denylist": [], "saved": false,
            "destination": destination,
        }),
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HostBody {
    enabled: bool,
    roots: Vec<String>,
    #[serde(default)]
    denylist: Vec<String>,
    /// The host card's settings digest the page was shown for.
    destination: String,
}

/// `PUT /api/discovery/hosts/{id}`: whether the assistant may explore the
/// host, and where. Recent authentication: this widens what it can read.
/// A local root is stored resolved, so a symbolic link in it cannot later
/// point elsewhere. The save names the destination its page showed, and is
/// refused, writing nothing, unless the host card still has it: checked
/// first, again by the re-probe, and in the settings' own write under the
/// host-edit guard (review P412).
pub(crate) async fn put_host(
    State(state): State<AppState>,
    _s: RecentAuth,
    SafePath(host_id): SafePath<String>,
    SecretJson(b): SecretJson<HostBody>,
) -> ApiResult {
    let host = host_known(&state, &host_id)?;
    readable(&state, &host)?;
    if state.0.store.destination_token(&host_id)?.as_deref() != Some(b.destination.as_str()) {
        return Err(ApiError::Changed(MOVED.into()));
    }
    if b.roots.len() > 50 || b.denylist.len() > 200 {
        return Err(invalid("Too many roots or patterns"));
    }
    Roots::new(&b.roots).map_err(|_| invalid("Each root must be an absolute plain path"))?;
    Denylist::new(&b.denylist).map_err(|_| invalid("A denylist pattern is not valid"))?;
    let roots = if host.transport == ud_core::hosts::Transport::Local {
        b.roots
            .iter()
            .map(|r| {
                std::fs::canonicalize(r)
                    .ok()
                    .and_then(|p| p.to_str().map(str::to_owned))
                    .ok_or_else(|| invalid("A root does not exist on this host"))
            })
            .collect::<Result<Vec<_>, _>>()?
    } else {
        b.roots
    };
    if state.pi_updates() {
        // The roots live in the enrolment record (PLAN Task 27): a change
        // re-probes the host and records a revision with them, before
        // anything else is saved; the settings keep only whether the
        // assistant may explore and the denylist.
        let current = state
            .0
            .store
            .host_enrolment(&host_id)?
            .map(|e| e.enrolment.exploration_roots);
        let mut wanted = roots.clone();
        wanted.sort();
        wanted.dedup();
        if wanted.len() > ud_core::enrolment::MAX_ROOTS
            || !wanted.iter().all(|r| ud_core::templates::read_root_ok(r))
        {
            return Err(invalid(
                "Each root must be an absolute normalised path of at most 512 bytes, with no \
                 trailing /",
            ));
        }
        let mut rev = None;
        if current.as_ref() != Some(&wanted) {
            let (r, _, _) = super::monitoring::recheck_host(
                &state,
                &host_id,
                Some(wanted.clone()),
                Some(&b.destination),
            )
            .await?;
            rev = Some(r);
        }
        {
            // Under the host-edit guard, moving the capability generation
            // (review P142-C1), so a re-check that started before this save
            // cannot publish afterwards.
            let _ops = state.0.host_ops.lock().unwrap_or_else(|p| p.into_inner());
            let kept = state
                .0
                .store
                .discovery_host(&host_id)?
                .map(|h| h.roots)
                .unwrap_or_default();
            if !state.0.store.set_discovery_host_shown(
                &DiscoveryHost {
                    host_id: host_id.clone(),
                    enabled: b.enabled,
                    roots: kept,
                    denylist: b.denylist,
                },
                &b.destination,
            )? {
                return Err(ApiError::Changed(MOVED.into()));
            }
            super::monitoring::bump_capability(&state);
        }
        let record = state.0.store.host_enrolment(&host_id)?;
        return Ok(Json(json!({
            "enabled": b.enabled,
            "roots": record.as_ref().map(|e| e.enrolment.exploration_roots.clone()),
            "enrolment_rev": rev.or(record.map(|e| e.rev)),
        })));
    }
    if host.transport != ud_core::hosts::Transport::Local {
        let enrolled = state
            .0
            .store
            .current_enrolment(&host)?
            .map(|e| e.enrolment.exploration_roots)
            .unwrap_or_default();
        let mut wanted = roots.clone();
        wanted.sort();
        wanted.dedup();
        let mut have = enrolled.clone();
        have.sort();
        if wanted != have {
            return Err(invalid(
                "This host is explored under the roots its enrolment record holds; changing them \
                 needs serve --pi-updates. Nothing was saved.",
            ));
        }
        let _ops = state.0.host_ops.lock().unwrap_or_else(|p| p.into_inner());
        let kept = state
            .0
            .store
            .discovery_host(&host_id)?
            .map(|h| h.roots)
            .unwrap_or_default();
        if !state.0.store.set_discovery_host_shown(
            &DiscoveryHost {
                host_id,
                enabled: b.enabled,
                roots: kept,
                denylist: b.denylist,
            },
            &b.destination,
        )? {
            return Err(ApiError::Changed(MOVED.into()));
        }
        super::monitoring::bump_capability(&state);
        return Ok(Json(json!({ "enabled": b.enabled, "roots": enrolled })));
    }
    {
        let _ops = state.0.host_ops.lock().unwrap_or_else(|p| p.into_inner());
        if !state.0.store.set_discovery_host_shown(
            &DiscoveryHost {
                host_id,
                enabled: b.enabled,
                roots: roots.clone(),
                denylist: b.denylist,
            },
            &b.destination,
        )? {
            return Err(ApiError::Changed(MOVED.into()));
        }
        super::monitoring::bump_capability(&state);
    }
    Ok(Json(json!({ "enabled": b.enabled, "roots": roots })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StartBody {
    host_id: String,
    /// A directed request; none for a full survey.
    request: Option<String>,
    /// The owner confirmed sending a request that looks like a key.
    #[serde(default)]
    confirm_key_shaped: bool,
    /// The destination token the page showed (review P416).
    destination: String,
}

/// Review P416: a Discover from a page shown for another destination.
pub(crate) const MOVED_START: &str = "This host's destination changed after its settings were \
                                      shown; nothing was started. Reload them.";

/// Why Discover was refused: by the desk, or by the assistant's panel.
pub(crate) enum StartError {
    Api(ApiError),
    Panel(PanelError),
}

impl From<ApiError> for StartError {
    fn from(e: ApiError) -> Self {
        StartError::Api(e)
    }
}

impl From<PanelError> for StartError {
    fn from(e: PanelError) -> Self {
        StartError::Panel(e)
    }
}

impl IntoResponse for StartError {
    fn into_response(self) -> Response {
        match self {
            StartError::Api(e) => e.into_response(),
            StartError::Panel(e) => e.into_response(),
        }
    }
}

/// `POST /api/discovery/sessions`: Discover on one enabled host. The
/// request goes to the assistant as the owner's message, which starts the
/// assistant if it is not running; the session, with DESIGN's budget, is
/// opened in the launch that receives it, and the message names it. Runs
/// in a task of its own, as a message does.
pub(crate) async fn start(
    State(state): State<AppState>,
    _s: OwnerSession,
    SecretJson(b): SecretJson<StartBody>,
) -> Result<Json<Value>, StartError> {
    host_known(&state, &b.host_id)?;
    if state
        .0
        .store
        .destination_token(&b.host_id)
        .map_err(ApiError::from)?
        .as_deref()
        != Some(b.destination.as_str())
    {
        return Err(ApiError::Changed(MOVED_START.into()).into());
    }
    let enabled = state
        .0
        .store
        .discovery_host(&b.host_id)
        .map_err(ApiError::from)?
        .is_some_and(|h| h.enabled);
    if !enabled {
        return Err(invalid("Enable discovery for this host first").into());
    }
    let request = b
        .request
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .map(str::to_owned);
    if request
        .as_deref()
        .is_some_and(|r| r.chars().count() > REQUEST_MAX)
    {
        return Err(invalid("The request is longer than 2000 characters").into());
    }
    let out = Outgoing::Discover {
        host_id: b.host_id,
        request,
        destination: b.destination,
    };
    let st = state.clone();
    let delivered = tokio::spawn(async move { send(&st, out, b.confirm_key_shaped).await })
        .await
        .map_err(|_| PanelError::Web(WebError::Internal("discovery start".into())))??;
    Ok(Json(json!({
        "session_id": delivered.discovery,
        "conversation": delivered.conversation,
    })))
}

/// `GET /api/discovery/sessions/{id}`: the session, its log and the paths
/// waiting for the owner's answer.
pub(crate) async fn get_session(
    State(state): State<AppState>,
    _s: OwnerSession,
    SafePath(id): SafePath<i64>,
) -> ApiResult {
    let store = &state.0.store;
    let s = store
        .discovery_session(id)?
        .ok_or_else(|| invalid("Unknown discovery session"))?;
    let log: Vec<Value> = store
        .discovery_log(id)?
        .into_iter()
        .map(|e| {
            json!({ "op": e.op, "target": e.target, "bytes": e.bytes, "outcome": e.outcome,
                "at": e.at.to_rfc3339() })
        })
        .collect();
    store.run_read_hook("consents");
    let consents: Vec<Value> = store
        .consents_shown(id)?
        .into_iter()
        .map(|(path, state, request)| match request {
            Some(request) => json!({ "path": path, "state": state, "request": request }),
            None => json!({ "path": path, "state": state }),
        })
        .collect();
    let resources: Vec<Value> = store
        .discovery_resources(id)?
        .into_iter()
        .map(|r| json!({ "resource_id": r.id, "url": r.url, "source": r.source }))
        .collect();
    Ok(Json(json!({
        "session_id": s.id,
        "host_id": s.host_id,
        "request": s.request,
        "ended": s.ended_at.is_some() || s.expires_at <= state.0.clock.now_utc(),
        "operations_left": s.ops_left,
        "bytes_left": s.bytes_left,
        "expires_at": s.expires_at.to_rfc3339(),
        "log": log,
        "consents": consents,
        "resources": resources,
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ResourceBody {
    url: String,
}

/// `GET /api/discovery/hosts/{id}/sessions`: the host's 20 newest
/// sessions, newest first, for the Discovery panel.
pub(crate) async fn host_sessions(
    State(state): State<AppState>,
    _s: OwnerSession,
    SafePath(id): SafePath<String>,
) -> ApiResult {
    host_known(&state, &id)?;
    let now = state.0.clock.now_utc();
    let sessions: Vec<Value> = state
        .0
        .store
        .discovery_sessions(&id, 20)?
        .into_iter()
        .map(|s| {
            json!({
                "session_id": s.id,
                "request": s.request,
                "created_at": s.created_at.to_rfc3339(),
                "ended": s.ended_at.is_some() || s.expires_at <= now,
                "operations_left": s.ops_left,
                "bytes_left": s.bytes_left,
                "expires_at": s.expires_at.to_rfc3339(),
            })
        })
        .collect();
    Ok(Json(json!({ "sessions": sessions })))
}

/// `POST /api/discovery/sessions/{id}/resources`: the owner lists a
/// documentation URL the assistant may fetch in this session, such as the
/// target of a reported redirect (DESIGN 7.8). Recent authentication. It
/// is stored in canonical form, under the same rules as every resource.
pub(crate) async fn add_resource(
    State(state): State<AppState>,
    _s: RecentAuth,
    SafePath(id): SafePath<i64>,
    SecretJson(b): SecretJson<ResourceBody>,
) -> ApiResult {
    let url = ud_adapters::docs::canonical(&b.url).map_err(|e| match e {
        ud_adapters::docs::DocsError::NotAUrl => invalid("Not a URL"),
        ud_adapters::docs::DocsError::NotHttps => invalid("Only https pages are fetched"),
        ud_adapters::docs::DocsError::Credentials => {
            invalid("A URL with a user name or password is not fetched")
        }
        ud_adapters::docs::DocsError::Query => invalid("A URL with a query is not fetched"),
        ud_adapters::docs::DocsError::Port => invalid("Only the standard https port is fetched"),
        ud_adapters::docs::DocsError::Host => {
            invalid("The host must be a public domain name, not an address or a local name")
        }
        ud_adapters::docs::DocsError::TooLong => invalid("The URL is too long"),
    })?;
    let rid = state
        .0
        .store
        .add_discovery_resource(id, &url, "owner", state.0.clock.now_utc())?
        .ok_or_else(|| invalid("The session has ended, or it lists as many resources as it may"))?;
    Ok(Json(json!({ "resource_id": rid, "url": url })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ConsentBody {
    path: String,
    request: i64,
    allow: bool,
}

/// `POST /api/discovery/sessions/{id}/consents`: the owner allows or
/// refuses one read of one path in this session, answering the pending
/// request `request` names (review P421 finding 4). Recent authentication.
pub(crate) async fn consent(
    State(state): State<AppState>,
    _s: RecentAuth,
    SafePath(id): SafePath<i64>,
    SecretJson(b): SecretJson<ConsentBody>,
) -> ApiResult {
    // Only a path the assistant asked for, exactly, in an active session:
    // checked and written together (review P63-C7).
    if !state
        .0
        .store
        .answer_consent(id, &b.path, b.request, b.allow, state.0.clock.now_utc())?
    {
        return Err(invalid(
            "This read is not waiting for an answer: it was answered or used, or the session \
             has ended. Nothing was changed.",
        ));
    }
    Ok(Json(json!({ "path": b.path, "allowed": b.allow })))
}

/// `POST /api/discovery/sessions/{id}/end`.
pub(crate) async fn end(
    State(state): State<AppState>,
    _s: OwnerSession,
    SafePath(id): SafePath<i64>,
) -> ApiResult {
    Ok(Json(json!({
        "ended": state.0.store.end_discovery(id, state.0.clock.now_utc())?
    })))
}
