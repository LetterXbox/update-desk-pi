//! The inventory page, status and "Run check now".

use std::sync::atomic::Ordering;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};
use ud_adapters::runner::{CheckContext, run_check};
use ud_core::evidence::CheckOrigin;
use ud_store::{CheckScope, StoreError};

use crate::errors::WebError;
use crate::view::{chrome, fmt_time, inventory_page};
use crate::{AppState, OwnerSession};

pub(crate) async fn page(
    State(state): State<AppState>,
    s: OwnerSession,
) -> Result<Html<String>, WebError> {
    let running = state.0.check_running.load(Ordering::SeqCst);
    let c = chrome(
        &state,
        &s.csrf_token,
        "inventory",
        running,
        state.0.clock.now_utc(),
    )?;
    // Decision time is read after the store work, immediately before deriving.
    let now = state.0.clock.now_utc();
    let redact = |s: &str| state.0.redactor.redact(s);
    Ok(Html(inventory_page(
        &state.0.store,
        c,
        now,
        &redact,
        state.pi_updates(),
    )?))
}

pub(crate) async fn status(
    State(state): State<AppState>,
    _s: OwnerSession,
) -> Result<Json<serde_json::Value>, WebError> {
    let last = state.0.store.last_check()?;
    Ok(Json(serde_json::json!({
        "running": state.0.check_running.load(Ordering::SeqCst),
        "last_check": last.map(|c| serde_json::json!({
            "started_at": fmt_time(c.started_at),
            "finished_at": c.finished_at.map(fmt_time),
            "origin": c.origin,
        })),
    })))
}

/// The desk's own refusal of a check start without configured checks
/// (503). Its `reason` tells it from a gateway's 502, 503 or 504, whose
/// start may have reached the desk (review P423 B).
fn checks_not_configured() -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(serde_json::json!({
            "error": "Checks are not configured",
            "reason": "checks_not_configured",
        })),
    )
        .into_response()
}

/// Starts a check of everything in scope in the background.
pub(crate) async fn run_check_now(State(state): State<AppState>, _s: OwnerSession) -> Response {
    if state.0.checks.is_none() {
        return checks_not_configured();
    }
    if state
        .0
        .check_running
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return (StatusCode::CONFLICT, "A check is already running").into_response();
    }
    let st = state.clone();
    tokio::spawn(async move {
        let inner = &st.0;
        let checks = inner.checks.as_ref().expect("checked above");
        let redact = |s: &str| inner.redactor.redact(s);
        let ctx = CheckContext {
            store: &inner.store,
            transport: checks.transport.as_ref(),
            fetch: checks.fetch.as_ref(),
            endpoints: &checks.endpoints,
            redact: &redact,
            clock: inner.clock.as_ref(),
            env: checks.env.clone(),
            probe_timeout: checks.probe_timeout,
        };
        // With `--pi-updates`, the version-2 cards are re-checked after the
        // probes, as the scheduled check does (PLAN Task 27b; a row's
        // Re-check is `recheck_card`, below); without it, as before.
        let result = if st.pi_updates() {
            match inner.store.begin_check(
                CheckScope::All,
                CheckOrigin::Owner,
                inner.clock.now_utc(),
            ) {
                Ok(h) => crate::scheduled::run_whole_check(&st, &ctx, &h).await,
                Err(e) => Err(e.into()),
            }
        } else {
            run_check(&ctx, CheckScope::All, CheckOrigin::Owner).await
        };
        match result {
            Ok(s) => tracing::info!(
                check_id = s.check_id,
                observations = s.observations,
                "check finished"
            ),
            Err(ud_adapters::runner::RunError::Store(StoreError::ScopeNotSaved)) => {
                tracing::warn!("check refused: scope not saved");
            }
            Err(e) => tracing::error!(error = %e, "check failed"),
        }
        inner.check_running.store(false, Ordering::SeqCst);
    });
    (
        StatusCode::ACCEPTED,
        Json(serde_json::json!({ "started": true })),
    )
        .into_response()
}

/// A Re-check's `reason` when a check is already running (409).
const RECHECK_CHECK_RUNNING: &str = "check_running";
/// A Re-check's `reason` when the record is not in the saved scope (409).
const RECHECK_NOT_IN_SCOPE: &str = "not_in_scope";
/// A Re-check's `reason` while an update holds a lock on the record's host
/// (409; PLAN Task 33 Batch 1: the Re-check runs the wrapper's apt plan,
/// which changes apt's cache; since Batch 2 it does so as apt maintenance
/// under the host-operation lock, which an update holds meanwhile).
const RECHECK_HOST_BUSY: &str = "host_busy";

/// `POST /api/records/{id}/recheck`: with `--pi-updates`, a version-2 row's
/// **Re-check** (DESIGN 14.1 item 2; PLAN Task 27b part 2). It re-checks
/// that card alone, as the scheduled re-check does (stored as
/// `scheduled`), in the background under the same flag as **Run check
/// now**, so one check runs at a time and the page reloads when it ends.
/// It is on the owner's router only, behind the CSRF guard; Pi's tools
/// have no route to it.
pub(crate) async fn recheck_card(
    State(state): State<AppState>,
    _s: OwnerSession,
    Path(id): Path<String>,
) -> Result<Response, WebError> {
    // Without the switch the route does not exist (PLAN M8).
    if !state.pi_updates() {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    if state.0.checks.is_none() {
        return Ok(checks_not_configured());
    }
    let Some((catalog_rev, cat)) = state.0.store.current_catalog()? else {
        return Ok((StatusCode::NOT_FOUND, "No such version-2 card").into_response());
    };
    if !cat.record(&id).is_some_and(|r| r.machine.is_some()) {
        return Ok((StatusCode::NOT_FOUND, "No such version-2 card").into_response());
    }
    // Review P200-C2: the two refusals carry a stable `reason`, so the
    // page waits only for a running check and shows the other one.
    let refused = |reason: &str, error: &str| {
        (
            StatusCode::CONFLICT,
            Json(serde_json::json!({ "error": error, "reason": reason })),
        )
            .into_response()
    };
    if !state.0.store.scope()?.in_scope(&id) {
        return Ok(refused(
            RECHECK_NOT_IN_SCOPE,
            "The record is not in the saved scope, so it is not checked",
        ));
    }
    let host = cat.record(&id).map(|r| r.host.clone()).unwrap_or_default();
    let prefix = format!("{host}/");
    if state
        .0
        .store
        .active_holds()?
        .iter()
        .any(|h| h.resource.starts_with(&prefix))
    {
        return Ok(refused(
            RECHECK_HOST_BUSY,
            "An update holds a lock on this host; Re-check after it ends",
        ));
    }
    if state
        .0
        .check_running
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Ok(refused(RECHECK_CHECK_RUNNING, "A check is already running"));
    }
    let st = state.clone();
    tokio::spawn(async move {
        if let Some(r) = cat.record(&id) {
            crate::scheduled::recheck_card(&st, catalog_rev, &cat, r).await;
        }
        tracing::info!(record = %id, "card re-check finished");
        st.0.check_running.store(false, Ordering::SeqCst);
    });
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::json!({ "started": true })),
    )
        .into_response())
}
