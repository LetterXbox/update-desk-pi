//! Review and approval (DESIGN 4.3, 4.4; PLAN Task 12).

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::State;
use axum::response::Html;
use serde::Deserialize;
use serde_json::json;
use ud_adapters::render::{RenderContext, RenderError, render_plan};
use ud_core::snapshot::{
    CoordinationChoice, Executor, GateError, Gates, MAX_EXPIRY_HOURS, MIN_EXPIRY_HOURS,
    build_snapshot,
};
use ud_store::{ApproveError, new_batch_id};

use super::monitoring::{ApiError, ApiResult, invalid};
use crate::body::{SafePath, SecretJson};
use crate::errors::WebError;
use crate::view::chrome;
use crate::view_batches::review_page;
use crate::{AppState, OwnerSession, RecentAuth};

#[derive(Deserialize)]
pub(crate) struct ReviewBody {
    records: Vec<String>,
    expected_rev: i64,
}

/// Renders a plan for the selected records (downloading and checking
/// artifacts) and returns its id.
pub(crate) async fn render(
    State(state): State<AppState>,
    _s: OwnerSession,
    SecretJson(b): SecretJson<ReviewBody>,
) -> ApiResult {
    render_records(&state, &b.records, b.expected_rev).await
}

/// Opens an assistant draft in Review (PLAN Task 20): a plan rendered for
/// its records from the published evidence under the current catalog,
/// exactly as for a basket the owner selected. The draft's proposed
/// versions and note decide nothing; gates come from the evidence.
pub(crate) async fn open_draft(
    State(state): State<AppState>,
    _s: OwnerSession,
    SafePath(id): SafePath<i64>,
) -> ApiResult {
    let draft = state
        .0
        .store
        .draft(id)?
        .ok_or_else(|| invalid("This draft does not exist"))?;
    let records: Vec<String> = draft.items.into_iter().map(|i| i.record_id).collect();
    let rev = state.0.store.current_catalog()?.map_or(0, |(r, _)| r);
    render_records(&state, &records, rev).await
}

/// The owner dismisses an assistant draft.
pub(crate) async fn dismiss_draft(
    State(state): State<AppState>,
    _s: OwnerSession,
    SafePath(id): SafePath<i64>,
) -> ApiResult {
    Ok(Json(
        json!({ "dismissed": state.0.store.dismiss_draft(id)? }),
    ))
}

async fn render_records(state: &AppState, records: &[String], expected_rev: i64) -> ApiResult {
    let checks = state
        .0
        .checks
        .as_ref()
        .ok_or(ApiError::Unavailable("Updating is not configured"))?;
    if records.is_empty() || records.len() > 200 {
        return Err(invalid("Select 1 to 200 records"));
    }
    let ctx = RenderContext {
        store: &state.0.store,
        fetch: &*checks.fetch,
        endpoints: &checks.endpoints,
        clock: &*state.0.clock,
        env: &checks.env,
        transport: &*checks.transport,
    };
    let plan = render_plan(&ctx, records, expected_rev)
        .await
        .map_err(|e| match e {
            RenderError::Stale { .. } | RenderError::InputsChanged => {
                ApiError::Changed(e.to_string())
            }
            RenderError::EmptyBasket | RenderError::UnknownRecord(_) => invalid(e),
            RenderError::Store(s) => s.into(),
        })?;
    Ok(Json(json!({ "plan_id": plan.plan_id })))
}

pub(crate) async fn page(
    State(state): State<AppState>,
    s: OwnerSession,
    SafePath(plan_id): SafePath<String>,
) -> Result<Html<String>, WebError> {
    let c = chrome(
        &state,
        &s.csrf_token,
        "inventory",
        state
            .0
            .check_running
            .load(std::sync::atomic::Ordering::SeqCst),
        state.0.clock.now_utc(),
    )?;
    let Some(stored) = state.0.store.plan(&plan_id)? else {
        return Ok(Html(crate::view::placeholder(
            c,
            "Review",
            "This plan does not exist. Select updates in the inventory and review them.",
        )?));
    };
    Ok(Html(review_page(
        &state.0.store,
        c,
        &stored.plan,
        stored.superseded_at.is_none(),
    )?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ApproveBody {
    selected: Vec<String>,
    #[serde(default)]
    acknowledged: Vec<String>,
    #[serde(default)]
    coordination: BTreeMap<String, String>,
    /// `desk` (the default) or `assistant` (DESIGN 5.3).
    #[serde(default)]
    executor: Option<String>,
    expiry_hours: i64,
}

/// Approves the shown plan (DESIGN 4.4): owner session, CSRF and Origin
/// (the router's guard) and a password entered within ten minutes. The
/// gates run now; the snapshot and its hash, with who runs it, are stored
/// in one transaction. A batch run by Update Desk starts in the
/// background; a supervised one waits for *Start supervised run* (DESIGN
/// 5.3), and covers pinned steps only.
pub(crate) async fn approve(
    State(state): State<AppState>,
    _auth: RecentAuth,
    SafePath(plan_id): SafePath<String>,
    SecretJson(b): SecretJson<ApproveBody>,
) -> ApiResult {
    if state.0.checks.is_none() {
        return Err(ApiError::Unavailable("Updating is not configured"));
    }
    if !(MIN_EXPIRY_HOURS..=MAX_EXPIRY_HOURS).contains(&b.expiry_hours) {
        return Err(invalid(format!(
            "Expiry must be {MIN_EXPIRY_HOURS} to {MAX_EXPIRY_HOURS} hours"
        )));
    }
    let stored = state
        .0
        .store
        .plan(&plan_id)?
        .ok_or_else(|| invalid("Unknown plan"))?;
    if stored.superseded_at.is_some() {
        return Err(ApiError::Changed(
            "This plan was re-rendered since. Review it again.".into(),
        ));
    }
    let mut coordination = BTreeMap::new();
    for (member, choice) in b.coordination {
        let c = match choice.as_str() {
            "add" => CoordinationChoice::Add,
            "keep" => CoordinationChoice::Keep,
            _ => return Err(invalid("Unknown coordination choice")),
        };
        coordination.insert(member, c);
    }
    let executor = match b.executor.as_deref() {
        None | Some("desk") => Executor::Desk,
        Some("assistant") => Executor::Assistant,
        Some(_) => return Err(invalid("Unknown executor")),
    };
    if executor == Executor::Assistant
        && stored
            .plan
            .items
            .iter()
            .any(|i| b.selected.contains(&i.record_id) && i.unpinned.is_some())
    {
        return Err(invalid(
            "Unpinned steps cannot be supervised by the assistant; approve them to run by Update Desk",
        ));
    }
    if let Some(why) = stored
        .plan
        .items
        .iter()
        .filter(|i| b.selected.contains(&i.record_id))
        .find_map(|i| {
            ud_core::readiness::v1_refusal(
                i.unpinned.is_some(),
                i.steps.iter().map(|s| s.template.as_str()),
            )
        })
    {
        return Err(invalid(format!("Not approved: {why}")));
    }
    let gates = Gates {
        major_accepted: state.0.store.major_acceptances()?,
        coordination,
        unpinned_acknowledged: b.acknowledged.into_iter().collect(),
    };
    let now = state.0.clock.now_utc();
    let batch_id = new_batch_id(now)?;
    let snap = build_snapshot(
        &stored.plan,
        &b.selected,
        &gates,
        &batch_id,
        now,
        chrono::Duration::hours(b.expiry_hours),
        executor,
    )
    .map_err(|e: GateError| invalid(e))?;
    let id = state
        .0
        .store
        .approve(&plan_id, &snap)
        .map_err(|e| match e {
            ApproveError::Superseded(_)
            | ApproveError::Conflict
            | ApproveError::ItemBusy { .. } => ApiError::Changed(e.to_string()),
            ApproveError::Store(s) => s.into(),
            other => invalid(other),
        })?;
    if executor == Executor::Desk {
        state.spawn_batch(id.clone());
    }
    Ok(Json(json!({ "batch_id": id })))
}

#[derive(Deserialize)]
pub(crate) struct MajorBody {
    target: String,
}

/// Records the owner's *Accept major target* decision for one version.
pub(crate) async fn accept_major(
    State(state): State<AppState>,
    _s: OwnerSession,
    SafePath(record): SafePath<String>,
    SecretJson(b): SecretJson<MajorBody>,
) -> ApiResult {
    if !ud_core::hosts::validate_id(&record) || b.target.is_empty() || b.target.len() > 128 {
        return Err(invalid("Invalid record or version"));
    }
    state
        .0
        .store
        .accept_major(&record, &b.target, state.0.clock.now_utc())?;
    Ok(Json(json!({ "ok": true })))
}
