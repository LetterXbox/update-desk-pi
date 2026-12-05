//! Batches: progress, Stop, Start after a restart, owner decisions and
//! quarantine recovery (DESIGN 5.2, 5.5; PLAN Task 12).

use axum::Json;
use axum::extract::State;
use axum::response::Html;
use serde::Deserialize;
use serde_json::json;
use ud_core::snapshot::Executor;
use ud_core::templates::ProbeRegistry;
use ud_store::{BindRefusal, LiftError};

use super::monitoring::{ApiError, ApiResult, invalid};
use crate::body::{SafePath, SecretJson};
use crate::errors::WebError;
use crate::view::chrome;
use crate::view_batches::{batch_page, batches_page};
use crate::{AppState, OwnerSession, RecentAuth, exec_context};

fn page_chrome(state: &AppState, s: &OwnerSession) -> Result<crate::view::Chrome, WebError> {
    chrome(
        state,
        &s.csrf_token,
        "batches",
        state
            .0
            .check_running
            .load(std::sync::atomic::Ordering::SeqCst),
        state.0.clock.now_utc(),
    )
}

/// Approved batches whose approval ran out before they started.
fn expire_unstarted(state: &AppState) -> Result<(), WebError> {
    let now = state.0.clock.now_utc();
    for b in state.0.store.batches()? {
        if b.state == "approved" && b.expires_at <= now {
            state.0.store.expire_unstarted(&b.batch_id, now)?;
        }
    }
    Ok(())
}

pub(crate) async fn list(
    State(state): State<AppState>,
    s: OwnerSession,
) -> Result<Html<String>, WebError> {
    expire_unstarted(&state)?;
    let c = page_chrome(&state, &s)?;
    let list = state.0.store.batches()?;
    Ok(Html(batches_page(
        &state.0.store,
        c,
        &list,
        state.pi_updates(),
    )?))
}

pub(crate) async fn page(
    State(state): State<AppState>,
    s: OwnerSession,
    SafePath(batch_id): SafePath<String>,
) -> Result<Html<String>, WebError> {
    expire_unstarted(&state)?;
    let c = page_chrome(&state, &s)?;
    let Some(summary) = state
        .0
        .store
        .batches()?
        .into_iter()
        .find(|b| b.batch_id == batch_id)
    else {
        // With `--pi-updates`, a click batch (PLAN Task 27b).
        if state.pi_updates()
            && let Some(snap) = state.0.store.click_snapshot(&batch_id)?
        {
            return Ok(Html(crate::view_updates::click_batch_page(
                &state, c, &snap,
            )?));
        }
        return Ok(Html(crate::view::placeholder(
            c,
            "Batch",
            "No such batch.",
        )?));
    };
    let Some((snap, _)) = state.0.store.load_snapshot(&batch_id)? else {
        return Ok(Html(crate::view::placeholder(
            c,
            "Batch",
            "No such batch.",
        )?));
    };
    let rows = state.0.store.batch_items(&batch_id)?;
    Ok(Html(batch_page(
        &state.0.store,
        c,
        &summary,
        &snap,
        &rows,
        state.0.clock.now_utc(),
    )?))
}

/// Owner Stop: no later claim or dispatch; a running step finishes. On a
/// supervised batch it also revokes the delegation (DESIGN 5.3).
pub(crate) async fn stop(
    State(state): State<AppState>,
    _s: OwnerSession,
    SafePath(batch_id): SafePath<String>,
) -> ApiResult {
    if !state
        .0
        .store
        .request_stop(&batch_id, state.0.clock.now_utc())?
    {
        return Err(invalid("Unknown batch, or Stop was already requested"));
    }
    Ok(Json(json!({ "ok": true })))
}

/// Starts an approved batch that has not run (after a restart nothing
/// starts by itself).
pub(crate) async fn start(
    State(state): State<AppState>,
    _s: OwnerSession,
    SafePath(batch_id): SafePath<String>,
) -> ApiResult {
    expire_unstarted(&state)?;
    let b = state
        .0
        .store
        .batches()?
        .into_iter()
        .find(|b| b.batch_id == batch_id)
        .ok_or_else(|| invalid("Unknown batch"))?;
    if b.state != "approved" || b.stop_requested {
        return Err(ApiError::Changed(format!("The batch is {}", b.state)));
    }
    if supervised(&state, &batch_id)? {
        return Err(invalid(
            "This batch is supervised by the assistant: use Start supervised run",
        ));
    }
    if !state.spawn_batch(batch_id) {
        return Err(ApiError::Unavailable("Updating is not configured"));
    }
    Ok(Json(json!({ "ok": true })))
}

fn supervised(state: &AppState, batch_id: &str) -> Result<bool, ApiError> {
    Ok(state
        .0
        .store
        .load_snapshot(batch_id)?
        .is_some_and(|(s, _)| s.executor == Executor::Assistant))
}

/// *Start supervised run* (DESIGN 5.3 point 3): recent authentication;
/// the approved supervised batch is bound to the running assistant session
/// and starts. It then advances only when the assistant asks for the next
/// step.
pub(crate) async fn supervise(
    State(state): State<AppState>,
    _auth: RecentAuth,
    SafePath(batch_id): SafePath<String>,
) -> ApiResult {
    expire_unstarted(&state)?;
    if state.supervisor().is_none() {
        return Err(ApiError::Unavailable("Updating is not configured"));
    }
    match crate::assistant::bind_supervised(&state, &batch_id)? {
        Some(Ok(())) => Ok(Json(json!({ "ok": true }))),
        Some(Err(refusal)) => Err(match refusal {
            BindRefusal::UnknownBatch | BindRefusal::NotSupervised => invalid(refusal),
            other => ApiError::Changed(other.to_string()),
        }),
        None => Err(ApiError::Changed(
            "No assistant session is running: send it a message first".into(),
        )),
    }
}

/// The owner accepts an item's observation as its outcome. It does not
/// lift a quarantine and does not change the batch's state.
pub(crate) async fn accept_item(
    State(state): State<AppState>,
    _s: OwnerSession,
    SafePath((batch_id, item_id)): SafePath<(String, String)>,
) -> ApiResult {
    if !state.0.store.transition(
        &batch_id,
        &item_id,
        "needs_decision",
        "resolved",
        Some("owner accepted the observation as the outcome"),
        state.0.clock.now_utc(),
    )? {
        return Err(ApiError::Changed(
            "The item does not need a decision".into(),
        ));
    }
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub(crate) struct HoldBody {
    generation: i64,
    #[serde(default)]
    attested: bool,
}

fn lift_error(e: LiftError) -> ApiError {
    match e {
        LiftError::NotQuarantined | LiftError::StaleGeneration { .. } => {
            ApiError::Changed(e.to_string())
        }
        LiftError::LatestAdvisoryBusy
        | LiftError::OutstandingRequests { .. }
        | LiftError::NotRecoverable(_) => invalid(e),
        LiftError::Store(s) => s.into(),
    }
}

/// Runs the advisory check for a quarantined hold.
pub(crate) async fn check(
    State(state): State<AppState>,
    _s: OwnerSession,
    SafePath(hold_id): SafePath<i64>,
    SecretJson(b): SecretJson<HoldBody>,
) -> ApiResult {
    let checks = state
        .0
        .checks
        .as_ref()
        .ok_or(ApiError::Unavailable("Updating is not configured"))?;
    let redactor = state.0.redactor.clone();
    let redact = move |s: &str| redactor.redact(s);
    let ctx = exec_context(
        &state.0.store,
        &*checks.transport,
        &*checks.fetch,
        &checks.endpoints,
        &*state.0.clock,
        &redact,
        checks.probe_timeout,
    );
    let (outcome, detail) =
        ud_exec::check_quiescence(&ctx, &ProbeRegistry::builtin(), hold_id, b.generation)
            .await
            .map_err(|e| match e {
                ud_exec::ExecError::Lift(l) => lift_error(l),
                other => ApiError::Web(WebError::Internal(other.to_string())),
            })?;
    Ok(Json(
        json!({ "outcome": outcome.as_str(), "detail": detail }),
    ))
}

/// The owner's lift of one quarantined hold: recent authentication and the
/// attestation; the stored claim is the fixed sentence.
///
/// Reviews P228-C1, P229: the processes running now cannot show that a
/// signed root request the desk could not follow will never start. So
/// first, with no store lock held, the desk asks the host about each
/// outstanding signed request of the hold's run (a `go` it sent, or a
/// single-phase `act` from before migration 0040) and closes the ones
/// that never started with a sealed `cancel`
/// (`ud_exec::dispatch::close_hold_requests`); then the store lifts only
/// if none is left outstanding, whatever its expiry, in the same
/// transaction as its generation and advisory checks. Without Pi-performed updates configured nothing is
/// asked, and the store's check alone decides.
pub(crate) async fn lift(
    State(state): State<AppState>,
    _auth: RecentAuth,
    SafePath(hold_id): SafePath<i64>,
    SecretJson(b): SecretJson<HoldBody>,
) -> ApiResult {
    if !b.attested {
        return Err(invalid(
            "Confirm that you checked that the earlier installer has finished",
        ));
    }
    let i = &state.0;
    let mut open: Vec<String> = Vec::new();
    if let (Some(runs), Some(checks)) = (&i.pi_runs, &i.checks)
        && !i
            .store
            .hold_outstanding(hold_id)
            .map_err(ApiError::from)?
            .is_empty()
    {
        let deps = ud_exec::dispatch::DispatchDeps {
            store: &i.store,
            hosts: runs.hosts.as_ref(),
            env: &checks.env,
            clock: i.clock.as_ref(),
            redactor: i.redactor.clone(),
            signer: &state,
            probe: &state,
            timing: runs.timing,
        };
        for c in ud_exec::dispatch::close_hold_requests(&deps, hold_id)
            .await
            .map_err(ApiError::from)?
        {
            if let Err(why) = c.closed {
                open.push(format!("{}: {why}", c.command_id));
            }
        }
    }
    i.store
        .lift_quarantine(hold_id, b.generation, i.clock.now_utc())
        .map_err(|e| match e {
            LiftError::OutstandingRequests { .. } if !open.is_empty() => {
                invalid(format!("{e} ({})", open.join("; ")))
            }
            other => lift_error(other),
        })?;
    Ok(Json(json!({ "ok": true })))
}

/// Closes what the desk can of hold `hold_id`'s outstanding signed requests
/// with a sealed `cancel` (as [`lift`] does first): the ones it could not
/// close, with why.
async fn close_outstanding(state: &AppState, hold_id: i64) -> Result<Vec<String>, ApiError> {
    let i = &state.0;
    let mut open: Vec<String> = Vec::new();
    if let (Some(runs), Some(checks)) = (&i.pi_runs, &i.checks)
        && !i
            .store
            .hold_outstanding(hold_id)
            .map_err(ApiError::from)?
            .is_empty()
    {
        let deps = ud_exec::dispatch::DispatchDeps {
            store: &i.store,
            hosts: runs.hosts.as_ref(),
            env: &checks.env,
            clock: i.clock.as_ref(),
            redactor: i.redactor.clone(),
            signer: state,
            probe: state,
            timing: runs.timing,
        };
        for c in ud_exec::dispatch::close_hold_requests(&deps, hold_id)
            .await
            .map_err(ApiError::from)?
        {
            if let Err(why) = c.closed {
                open.push(format!("{}: {why}", c.command_id));
            }
        }
    }
    Ok(open)
}

/// PLAN Task 33 Batch 2 (DESIGN 15.2.5, 15.2.8 step 7): the owner's
/// recovery decision on a quarantined hold of a clicked item's run, with
/// recent authentication and the attestation. The lock is taken over from
/// the quarantined run in one compare-and-set
/// ([`ud_store::Store::take_over`]), after the desk closed what it could
/// of the run's outstanding signed requests.
async fn recover(
    state: AppState,
    hold_id: i64,
    b: HoldBody,
    kind: ud_store::RecoveryKind,
) -> ApiResult {
    if !b.attested {
        return Err(invalid(match kind {
            ud_store::RecoveryKind::Restore => {
                "Confirm that you checked that the earlier installer has finished"
            }
            ud_store::RecoveryKind::Accept => "Confirm that you accept the host as it is",
        }));
    }
    let i = &state.0;
    if kind == ud_store::RecoveryKind::Restore {
        if i.pi_runs.is_none() {
            return Err(ApiError::Unavailable("Updating is not configured"));
        }
        let hold = i
            .store
            .hold(hold_id)?
            .ok_or_else(|| ApiError::Changed("This hold is gone".into()))?;
        let item = i
            .store
            .click_snapshot(&hold.batch_id)?
            .and_then(|s| s.items.into_iter().find(|x| x.item_id == hold.item_id))
            .ok_or_else(|| invalid("Restore is offered only for a clicked item's run"))?;
        if let Err(why) = ud_exec::dispatch::item_setup(&i.store, &item)? {
            return Err(invalid(format!("Restore cannot run: {why}")));
        }
    }
    let open = close_outstanding(&state, hold_id).await?;
    let taken = i
        .store
        .take_over(hold_id, b.generation, kind, i.clock.now_utc())
        .map_err(|e| match e {
            LiftError::OutstandingRequests { .. } if !open.is_empty() => {
                invalid(format!("{e} ({})", open.join("; ")))
            }
            other => lift_error(other),
        })?;
    match taken {
        ud_store::TakenOver::Accepted { run_id } => Ok(Json(
            json!({ "ok": true, "run_id": run_id, "accepted": true }),
        )),
        ud_store::TakenOver::Restore { run_id, recovery } => {
            spawn_restore(&state, &run_id, recovery);
            Ok(Json(
                json!({ "ok": true, "run_id": run_id, "recovery": recovery }),
            ))
        }
    }
}

/// Drives the restore of run `run_id`, reopened for recovery `recovery`,
/// in the background (the owner's Restore of a quarantined run, or from a
/// *Not working* row, whose run publishes the row's health itself while it
/// holds the lock: review P324-C7).
fn spawn_restore(state: &AppState, run_id: &str, recovery: i64) {
    let st = state.clone();
    let run = run_id.to_owned();
    tokio::spawn(async move {
        let i = &st.0;
        let ran = match (i.pi_runs.as_ref(), i.checks.as_ref(), i.store.run(&run)) {
            (Some(runs), Some(checks), Ok(Some(row))) => {
                let deps = ud_exec::dispatch::DispatchDeps {
                    store: &i.store,
                    hosts: runs.hosts.as_ref(),
                    env: &checks.env,
                    clock: i.clock.as_ref(),
                    redactor: i.redactor.clone(),
                    signer: &st,
                    probe: &st,
                    timing: runs.timing,
                };
                ud_exec::dispatch::run_recovery(&deps, &row.batch_id, &row.item_id, &run, recovery)
                    .await
                    .map_err(|e| e.to_string())
            }
            _ => Err("updating is not configured, or the run is not stored".into()),
        };
        match ran {
            Ok(r) => {
                tracing::info!(run = %run, recovery, outcome = ?r.outcome, "owner's Restore ended");
            }
            Err(e) => {
                // A reopened run is never left running: the host's
                // state is unknown, so it is uncertain, its lock
                // quarantined, for the owner.
                tracing::error!(run = %run, recovery, error = %e, "owner's Restore could not be run");
                let reason =
                    format!("the owner's Restore (recovery {recovery}) could not be run: {e}");
                if let Err(e) = i.store.run_uncertain(&run, &reason, i.clock.now_utc()) {
                    tracing::error!(run = %run, error = %e, "the reopened run could not be made uncertain");
                }
            }
        }
        crate::pi_runs::wake_dispatch(&st);
    });
}

/// The body of a Restore from a row: the owner's confirmation, and
/// (review P324-C2) exactly what the page offered to act on.
#[derive(Deserialize)]
pub(crate) struct RowRestoreBody {
    #[serde(default)]
    attested: bool,
    offer: Option<ud_store::RowOffer>,
}

/// `POST /api/records/{id}/restore`: the owner's **Restore** from a *Not
/// working* row (PLAN Task 33 Batch 3; DESIGN 15.2.8 *Backups kept*), with
/// recent authentication and the attestation: the item's last update,
/// which kept its backup, is reopened to restore it, under the host's lock
/// ([`ud_store::Store::restore_from_row`]), for exactly the run, backup,
/// machine and item the page showed. Review P324-C7: the lock is taken
/// after the bounded drain, as an update's is. The run reads the installed
/// state again before it changes anything (P324-C1).
pub(crate) async fn restore_row(
    State(state): State<AppState>,
    _auth: RecentAuth,
    SafePath(record_id): SafePath<String>,
    SecretJson(b): SecretJson<RowRestoreBody>,
) -> ApiResult {
    if !b.attested {
        return Err(invalid(
            "Confirm that you want the item put back as it was before its last update",
        ));
    }
    let Some(expected) = b.offer else {
        return Err(invalid("Restore names no run; reload the page"));
    };
    let i = &state.0;
    if i.pi_runs.is_none() {
        return Err(ApiError::Unavailable("Updating is not configured"));
    }
    let offer = i.store.row_restore(&record_id)?;
    if let Some(why) = offer.refused {
        return Err(invalid(format!("Restore is not offered: {why}")));
    }
    if offer.offer.as_ref() != Some(&expected) {
        return Err(ApiError::Changed(
            "The item, its last run or its backup changed since the page was shown; reload it"
                .into(),
        ));
    }
    let run = i
        .store
        .run(&expected.run_id)?
        .ok_or_else(|| ApiError::Changed("The run is gone".into()))?;
    let item = i
        .store
        .click_snapshot(&run.batch_id)?
        .and_then(|s| s.items.into_iter().find(|x| x.item_id == run.item_id))
        .ok_or_else(|| invalid("Restore is offered only for a clicked item's run"))?;
    if let Err(why) = ud_exec::dispatch::item_setup(&i.store, &item)? {
        return Err(invalid(format!("Restore cannot run: {why}")));
    }
    // The bounded drain: no read is admitted from here; those in flight get
    // up to the drain's time to end, and one still running is overlapped by
    // the epoch the Restore raises.
    let key = ud_core::machine::machine_lock_key(&expected.host_id);
    i.store.begin_drain(&key, i.clock.now_utc())?;
    let until = std::time::Instant::now()
        + std::time::Duration::from_secs(ud_store::DRAIN_SECS.unsigned_abs());
    while i.store.reads_in_flight(&key)? > 0 && std::time::Instant::now() < until {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    let taken = match i
        .store
        .restore_from_row(&record_id, &expected, i.clock.now_utc())
    {
        Ok(t) => t,
        Err(e) => {
            i.store.end_drain(&key)?;
            return Err(lift_error(e));
        }
    };
    match taken {
        ud_store::TakenOver::Restore { run_id, recovery } => {
            spawn_restore(&state, &run_id, recovery);
            Ok(Json(
                json!({ "ok": true, "run_id": run_id, "recovery": recovery }),
            ))
        }
        ud_store::TakenOver::Accepted { .. } => Err(invalid("not a restore")),
    }
}

/// `POST /api/holds/{hold}/restore`: the owner's **Restore** of the
/// quarantined run's backup (PLAN Task 33 Batch 2).
pub(crate) async fn restore(
    State(state): State<AppState>,
    _auth: RecentAuth,
    SafePath(hold_id): SafePath<i64>,
    SecretJson(b): SecretJson<HoldBody>,
) -> ApiResult {
    recover(state, hold_id, b, ud_store::RecoveryKind::Restore).await
}

/// `POST /api/holds/{hold}/accept`: the owner's **Accept the host as it
/// is** (PLAN Task 33 Batch 2): the lock released, with the attestation.
pub(crate) async fn accept(
    State(state): State<AppState>,
    _auth: RecentAuth,
    SafePath(hold_id): SafePath<i64>,
    SecretJson(b): SecretJson<HoldBody>,
) -> ApiResult {
    recover(state, hold_id, b, ud_store::RecoveryKind::Accept).await
}
