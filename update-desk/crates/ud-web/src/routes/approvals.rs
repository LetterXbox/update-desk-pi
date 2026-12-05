//! The owner's one-time approval on a card (PLAN Task 33 Batch 6; DESIGN
//! 15.2.3): its route and its withdrawal's, which pass what the page showed
//! to the store's shared operation. The core decides what may be approved;
//! the route adds the owner's session, CSRF and recent authentication.

use axum::Json;
use axum::extract::State;
use serde::Deserialize;
use serde_json::json;
use ud_core::approval::{Kind, Offer};

use super::monitoring::{ApiResult, invalid};
use crate::body::{SafePath, SecretJson};
use crate::{AppState, RecentAuth};

/// What the page showed and the owner approves: the row's offer as sent.
#[derive(Deserialize)]
pub(crate) struct ApproveBody {
    #[serde(default)]
    acknowledged: bool,
    offer: Option<Offer>,
}

/// `POST /api/records/{id}/approvals`: the owner approves the inputs the
/// row offered, bound to the record, card revision, enrolment and account
/// the page showed: an npm origin, or a `command` check's exact argv.
pub(crate) async fn approve(
    State(state): State<AppState>,
    _auth: RecentAuth,
    SafePath(record_id): SafePath<String>,
    SecretJson(b): SecretJson<ApproveBody>,
) -> ApiResult {
    if !b.acknowledged {
        return Err(invalid(
            "Confirm that you read what the approval covers before approving it",
        ));
    }
    let Some(offer) = b.offer else {
        return Err(invalid("The approval names nothing; reload the page"));
    };
    if offer.binding.record_id != record_id {
        return Err(invalid(
            "The approval is for another record; reload the page",
        ));
    }
    let at = state.0.clock.now_utc();
    let a = state
        .0
        .store
        .approve_on_card(&offer.binding, &offer.inputs, at)
        .map_err(|e| match e {
            ud_store::StoreError::Invalid(why) => invalid(why),
            other => other.into(),
        })?;
    Ok(Json(
        json!({ "approval_id": a.approval_id, "digest": a.digest }),
    ))
}

#[derive(Deserialize)]
pub(crate) struct WithdrawBody {
    kind: Kind,
}

/// `POST /api/records/{id}/approvals/withdraw`: the owner withdraws the
/// record's live approval of `kind`; the row returns to *Needs your
/// approval*, and a click that froze it ends *changed since the click*.
pub(crate) async fn withdraw(
    State(state): State<AppState>,
    _auth: RecentAuth,
    SafePath(record_id): SafePath<String>,
    SecretJson(b): SecretJson<WithdrawBody>,
) -> ApiResult {
    let at = state.0.clock.now_utc();
    let withdrawn = state.0.store.withdraw_approval(&record_id, b.kind, at)?;
    Ok(Json(json!({ "withdrawn": withdrawn })))
}
