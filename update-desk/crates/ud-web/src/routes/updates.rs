//! The owner's click on **Update** (DESIGN 14.1; PLAN Task 27b), with
//! `serve --pi-updates` only.
//!
//! The click is the only authorization (DESIGN 13, item 31): an owner
//! session, the session's CSRF token and a matching `Origin`, which
//! [`crate::csrf::guard`] checks before this handler runs, and no password
//! confirmation. The store compares what the page showed with the current
//! state and writes the snapshot in one transaction, idempotent on the
//! click id ([`ud_store::Store::click_update`]). The dispatch then takes
//! the batch up (PLAN Task 28 Part C2: `crate::pi_runs`).
//!
//! A click is a row's own Update form, or the Inventory's selection of
//! several ticked rows under one click id (DESIGN 14.1 item 1; PLAN Task
//! 27b part 2): the store compares every item, and any stale one refuses
//! the whole click.

use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde::Deserialize;
use ud_core::status::Freshness;
use ud_store::{ClickOutcome, ClickRequest, ClickRequestItem, StoreError};

use crate::body::SafePath;
use crate::errors::WebError;
use crate::view::chrome;
use crate::{AppState, OwnerSession};

/// A row's Update form (DESIGN 14.1 item 3): one item. The CSRF field is
/// the guard's.
#[derive(Deserialize)]
struct UpdateForm {
    click_id: String,
    record: String,
    catalog_rev: i64,
    card_sha256: String,
    enrolment_rev: i64,
    installed_obs: i64,
    upstream_obs: i64,
}

/// The selection's marker field: the Inventory's selection form (DESIGN
/// 14.1 item 1; PLAN Task 27b part 2) sends it with its click id, the
/// page's catalog revision and one `item` per ticked row.
const SELECTION: &str = "selection";

/// Why a submitted form is not a click request, as the owner reads it.
enum FormError {
    Incomplete,
    NothingTicked,
    TooMany,
}

/// One ticked row: [`crate::view_updates::UpdateForm::item`]'s
/// `<enrolment_rev>.<installed_obs>.<upstream_obs>.<card_sha256>.<record_id>`.
/// The record id is last, so the encoding would tolerate dots in it
/// (catalog ids hold none: [`ud_core::hosts::validate_id`]).
fn selected_item(v: &str, catalog_rev: i64) -> Option<ClickRequestItem> {
    let mut p = v.splitn(5, '.');
    let enrolment_rev = p.next()?.parse().ok()?;
    let installed_obs = p.next()?.parse().ok()?;
    let upstream_obs = p.next()?.parse().ok()?;
    let card_sha256 = p.next()?.to_owned();
    let record_id = p.next()?.to_owned();
    if card_sha256.is_empty() || record_id.is_empty() {
        return None;
    }
    Some(ClickRequestItem {
        record_id,
        catalog_rev,
        card_sha256,
        enrolment_rev,
        installed_obs,
        upstream_obs,
    })
}

/// The click a form names: a row's Update form (one item), or the
/// selection form (each ticked row, in the page's order, at most
/// [`ud_core::click::MAX_SELECTED`]).
fn request_of(body: &[u8]) -> Result<ClickRequest, FormError> {
    let pairs: Vec<(String, String)> =
        serde_urlencoded::from_bytes(body).map_err(|_| FormError::Incomplete)?;
    if !pairs.iter().any(|(k, _)| k == SELECTION) {
        let f =
            serde_urlencoded::from_bytes::<UpdateForm>(body).map_err(|_| FormError::Incomplete)?;
        return Ok(ClickRequest {
            click_id: f.click_id,
            items: vec![ClickRequestItem {
                record_id: f.record,
                catalog_rev: f.catalog_rev,
                card_sha256: f.card_sha256,
                enrolment_rev: f.enrolment_rev,
                installed_obs: f.installed_obs,
                upstream_obs: f.upstream_obs,
            }],
        });
    }
    // Exactly one of each of the form's own fields, and no row form's.
    let one = |name: &str| -> Result<&str, FormError> {
        let mut v = pairs.iter().filter(|(k, _)| k == name);
        match (v.next(), v.next()) {
            (Some((_, v)), None) => Ok(v.as_str()),
            _ => Err(FormError::Incomplete),
        }
    };
    one(SELECTION)?;
    let click_id = one("click_id")?.to_owned();
    let catalog_rev: i64 = one("catalog_rev")?
        .parse()
        .map_err(|_| FormError::Incomplete)?;
    if pairs.iter().any(|(k, _)| {
        !matches!(
            k.as_str(),
            "csrf" | SELECTION | "click_id" | "catalog_rev" | "item"
        )
    }) {
        return Err(FormError::Incomplete);
    }
    let ticked: Vec<&str> = pairs
        .iter()
        .filter(|(k, _)| k == "item")
        .map(|(_, v)| v.as_str())
        .collect();
    if ticked.is_empty() {
        return Err(FormError::NothingTicked);
    }
    if ticked.len() > ud_core::click::MAX_SELECTED {
        return Err(FormError::TooMany);
    }
    let items = ticked
        .into_iter()
        .map(|v| selected_item(v, catalog_rev).ok_or(FormError::Incomplete))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(ClickRequest { click_id, items })
}

fn page(
    state: &AppState,
    s: &OwnerSession,
    status: StatusCode,
    title: &str,
    text: &str,
) -> Result<Response, WebError> {
    let c = chrome(
        state,
        &s.csrf_token,
        "inventory",
        state
            .0
            .check_running
            .load(std::sync::atomic::Ordering::SeqCst),
        state.0.clock.now_utc(),
    )?;
    Ok((status, Html(crate::view::placeholder(c, title, text)?)).into_response())
}

/// `POST /updates`: the click. Success, or the same click again, goes to
/// its batch (303); the click id with another request is refused (409);
/// anything the page showed that is no longer current refuses the whole
/// click with *This page is out of date*, and nothing is written.
pub(crate) async fn click(
    State(state): State<AppState>,
    s: OwnerSession,
    body: Bytes,
) -> Result<Response, WebError> {
    // Without the switch the route does not exist (PLAN M8).
    if !state.pi_updates() {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    let req = match request_of(&body) {
        Ok(req) => req,
        Err(e) => {
            let text = match e {
                FormError::Incomplete => {
                    "The Update form is incomplete. Reload the page and click again.".to_owned()
                }
                FormError::NothingTicked => {
                    "No row is ticked. Tick the rows that offer Update, then click Update \
                     selected."
                        .to_owned()
                }
                FormError::TooMany => format!(
                    "One click can update at most {} items. Nothing was started. Untick some \
                     rows and click again.",
                    ud_core::click::MAX_SELECTED
                ),
            };
            return page(
                &state,
                &s,
                StatusCode::UNPROCESSABLE_ENTITY,
                "Update",
                &text,
            );
        }
    };
    // The store reads the clock itself, after its lock waits and reads
    // (review P195-C2).
    match state
        .0
        .store
        .click_update(&req, Freshness::product_default(), state.0.clock.as_ref())
    {
        Ok(ClickOutcome::Created { batch_id }) => {
            tracing::info!(batch_id = %batch_id, items = req.items.len(), "update clicked");
            // The dispatch takes the batch up (PLAN Task 28 Part C2); it
            // reads what is pending from the store, so a wake is only a
            // hint.
            crate::pi_runs::wake_dispatch(&state);
            Ok(Redirect::to(&format!("/batches/{batch_id}")).into_response())
        }
        Ok(ClickOutcome::AlreadyClicked { batch_id }) => {
            Ok(Redirect::to(&format!("/batches/{batch_id}")).into_response())
        }
        // Review P195-C1: a click id is bound to what it requested.
        Ok(ClickOutcome::ClickIdReused) => page(
            &state,
            &s,
            StatusCode::CONFLICT,
            "Update",
            "This click id was already used for a different request. Nothing was started. \
             Reload the page and click again.",
        ),
        Ok(ClickOutcome::OutOfDate { record_id, why }) => page(
            &state,
            &s,
            StatusCode::CONFLICT,
            "This page is out of date",
            &format!(
                "This page is out of date. {record_id}: {why} Nothing was started. Reload the \
                 page to see the current state, then click again."
            ),
        ),
        Err(StoreError::Invalid(_) | StoreError::NoCatalog) => page(
            &state,
            &s,
            StatusCode::UNPROCESSABLE_ENTITY,
            "Update",
            "The Update form does not name a current item. Reload the page and click again.",
        ),
        Err(e) => Err(e.into()),
    }
}

struct SystemForm {
    click_id: String,
    host: String,
    enrolment_rev: i64,
    vector_seq: i64,
    catalog_rev: i64,
    tracked: String,
    packages: Vec<String>,
}

fn system_request_of(body: &[u8]) -> Option<SystemForm> {
    let pairs: Vec<(String, String)> = serde_urlencoded::from_bytes(body).ok()?;
    let one = |name: &str| -> Option<String> {
        let mut v = pairs.iter().filter(|(k, _)| k == name);
        match (v.next(), v.next()) {
            (Some((_, v)), None) => Some(v.clone()),
            _ => None,
        }
    };
    if pairs.iter().any(|(k, _)| {
        !matches!(
            k.as_str(),
            "csrf"
                | "click_id"
                | "host"
                | "enrolment_rev"
                | "vector_seq"
                | "catalog_rev"
                | "tracked"
                | "package"
        )
    }) {
        return None;
    }
    Some(SystemForm {
        click_id: one("click_id")?,
        host: one("host")?,
        enrolment_rev: one("enrolment_rev")?.parse().ok()?,
        vector_seq: one("vector_seq")?.parse().ok()?,
        catalog_rev: one("catalog_rev")?.parse().ok()?,
        tracked: one("tracked")?,
        packages: pairs
            .iter()
            .filter(|(k, _)| k == "package")
            .map(|(_, v)| v.clone())
            .collect(),
    })
}

pub(crate) async fn click_system(
    State(state): State<AppState>,
    s: OwnerSession,
    body: Bytes,
) -> Result<Response, WebError> {
    if !state.pi_updates() {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    let incomplete = |state: &AppState, s: &OwnerSession| {
        page(
            state,
            s,
            StatusCode::UNPROCESSABLE_ENTITY,
            "Update",
            "The system packages form is incomplete. Reload the page and click again.",
        )
    };
    let Some(f) = system_request_of(&body) else {
        return incomplete(&state, &s);
    };
    if f.packages.is_empty() {
        return page(
            &state,
            &s,
            StatusCode::UNPROCESSABLE_ENTITY,
            "Update",
            "No system package is ticked. Tick the packages to update, then click again.",
        );
    }
    let store = &state.0.store;
    let out_of_date = |state: &AppState, s: &OwnerSession, why: &str| {
        page(
            state,
            s,
            StatusCode::CONFLICT,
            "This page is out of date",
            &format!(
                "This page is out of date. System packages: {why} Nothing was started. Reload \
                 the page to see the current state, then click again."
            ),
        )
    };
    let Some(v) = store
        .system_vector(f.vector_seq)?
        .filter(|v| v.host_id == f.host)
    else {
        return out_of_date(
            &state,
            &s,
            "the host's packages on the page are not stored.",
        );
    };
    let Ok(cat) = store.catalog_at(f.catalog_rev) else {
        return out_of_date(
            &state,
            &s,
            "the catalog the page was rendered from is not stored.",
        );
    };
    if f.packages.iter().any(|p| v.vector.get(p).is_none()) {
        return incomplete(&state, &s);
    }
    let excluded: Vec<String> = v
        .vector
        .pending
        .iter()
        .filter(|p| !f.packages.contains(&p.package))
        .map(|p| p.package.clone())
        .collect();
    let Ok(sel) = ud_core::system::Selection::of(v.seq, &v.vector, &excluded) else {
        return incomplete(&state, &s);
    };
    let restart = ud_core::system::restartable_of(&sel, &store.system_tracked(&cat, &f.host)?);
    let req = ud_store::SystemClickRequest {
        click_id: f.click_id,
        host_id: f.host,
        enrolment_rev: f.enrolment_rev,
        vector_seq: f.vector_seq,
        excluded,
        restart,
        tracked_sha256: f.tracked,
    };
    match store.click_system(&req, Freshness::product_default(), state.0.clock.as_ref()) {
        Ok(ClickOutcome::Created { batch_id }) => {
            tracing::info!(batch_id = %batch_id, host = %req.host_id, "system packages update clicked");
            crate::pi_runs::wake_dispatch(&state);
            Ok(Redirect::to(&format!("/batches/{batch_id}")).into_response())
        }
        Ok(ClickOutcome::AlreadyClicked { batch_id }) => {
            Ok(Redirect::to(&format!("/batches/{batch_id}")).into_response())
        }
        Ok(ClickOutcome::ClickIdReused) => page(
            &state,
            &s,
            StatusCode::CONFLICT,
            "Update",
            "This click id was already used for a different request. Nothing was started. \
             Reload the page and click again.",
        ),
        Ok(ClickOutcome::OutOfDate { why, .. }) => out_of_date(&state, &s, &why),
        Err(StoreError::Invalid(_) | StoreError::NoCatalog) => incomplete(&state, &s),
        Err(e) => Err(e.into()),
    }
}

/// `POST /batches/{id}/items/{item}/stop`: the owner's **Stop** of a
/// running clicked item (DESIGN 14.5; PLAN Task 28 Part C2), behind the
/// owner's session and the CSRF, `Origin` and `Sec-Fetch-Site` guard
/// ([`crate::csrf::guard`]), as the click is. It stores the Stop on the
/// item's run with the followers' command grace
/// (`CommandDeps::unreachable_grace`, P206's note), which also moves a
/// running command's bound to that grace after the Stop; the state machine
/// meets it at its next boundary, and the desk's follower stops a running
/// command. Refused (409) for an item whose run is not *running* (pending,
/// starting, ended or needing a decision), or already stopped. Per item
/// (**designer's call**): the batch's other items go on, as after a
/// failure, except that a Stop once the host may have changed skips the
/// host's remaining items (Part B). The batch's own Stop is [`stop_batch`]
/// (owner decision 47).
pub(crate) async fn stop_item(
    State(state): State<AppState>,
    s: OwnerSession,
    SafePath((batch_id, item_id)): SafePath<(String, String)>,
) -> Result<Response, WebError> {
    if !state.pi_updates() {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    let run = state
        .0
        .store
        .item_run(&batch_id, &item_id)?
        .filter(|r| r.state == ud_store::RUN_RUNNING);
    let Some(run) = run else {
        return page(
            &state,
            &s,
            StatusCode::CONFLICT,
            "Stop",
            "This item is not running, so there is nothing to stop. Reload the batch page to \
             see its state.",
        );
    };
    let grace = stop_grace(&state);
    if !state
        .0
        .store
        .request_run_stop(&run.run_id, state.0.clock.now_utc(), grace)?
    {
        return page(
            &state,
            &s,
            StatusCode::CONFLICT,
            "Stop",
            "Stop was already requested for this item, or it is no longer running. Reload the \
             batch page to see its state.",
        );
    }
    tracing::info!(batch = %run.batch_id, item = %run.item_id, run = %run.run_id, "owner stopped a clicked item");
    Ok(Redirect::to(&format!("/batches/{}", run.batch_id)).into_response())
}

/// The followers' command grace, as the Stop routes store it (P206's note).
fn stop_grace(state: &AppState) -> chrono::Duration {
    let grace = state
        .0
        .pi_runs
        .as_ref()
        .map_or(ud_exec::dispatch::COMMAND_GRACE, |r| {
            r.timing.unreachable_grace
        });
    chrono::Duration::from_std(grace).unwrap_or(chrono::Duration::minutes(5))
}

/// `POST /batches/{id}/stop`: the owner's **Stop batch** (owner decision
/// 47), behind the owner's session and the CSRF, `Origin` and
/// `Sec-Fetch-Site` guard, as the item's Stop is. In one store transaction
/// (`Store::stop_click_batch`): the batch's running item (or one being
/// taken up, *claimed*) gets the owner's Stop with the command grace,
/// exactly as the item's Stop stores it, and every item not yet taken up
/// ends *not started: stopped by the owner*, never dispatched. The write
/// lock orders it with the dispatch's claim, so an item being claimed is
/// either cancelled before its claim or stopped as a run, never both and
/// never missed. Refused (409) when nothing is running or pending, 404 for
/// a batch that is not a click batch.
pub(crate) async fn stop_batch(
    State(state): State<AppState>,
    s: OwnerSession,
    SafePath(batch_id): SafePath<String>,
) -> Result<Response, WebError> {
    if !state.pi_updates() {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    let Some(done) =
        state
            .0
            .store
            .stop_click_batch(&batch_id, state.0.clock.as_ref(), stop_grace(&state))?
    else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    if !done.did_something() {
        return page(
            &state,
            &s,
            StatusCode::CONFLICT,
            "Stop batch",
            "Nothing in this batch is running or waiting to start, so there is nothing to stop. \
             Reload the batch page to see its state.",
        );
    }
    tracing::info!(batch = %batch_id, stopped = done.stopped.len(),
        cancelled = done.cancelled.len(), "owner stopped a clicked batch");
    Ok(Redirect::to(&format!("/batches/{batch_id}")).into_response())
}
