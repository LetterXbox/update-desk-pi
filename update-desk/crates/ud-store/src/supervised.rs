//! Supervised runs (DESIGN 5.3; PLAN Task 21): a batch bound to one
//! assistant launch, its step requests, item ownership between steps, the
//! two stops and the supervision sweep. Each function is one transaction.
//!
//! A stop blocks only forward motion: claiming an item, taking over an item
//! between steps, moving it from preflight to `ready`, and dispatching.
//! Recording an outcome, verification and settlement are never blocked. A
//! stop settles at once what no desk task owns; an owned item is left to
//! its owner, which settles it at its next transition.

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde_json::{Value, json};

use crate::{Store, StoreError, parse_ts, ts};

/// Item states in which something may still happen to the item.
pub const ACTIVE: [&str; 7] = [
    "pending",
    "claimed",
    "ready",
    "dispatched",
    "step_done",
    "verifying",
    "checking_collateral",
];

/// How long an item handed back between steps waits for the next call.
pub const SUPERVISION_DEADLINE_MINUTES: i64 = 20;

/// Why an item a stop ended, before its next step.
pub const REVOKED_BEFORE: &str =
    "approval expired, stopped or revoked before the step starts (the delegation was revoked)";
pub const STOPPED_BETWEEN: &str =
    "stopped after this step: the delegation was revoked, so nothing further was dispatched";
pub const REPORTED: &str = "the assistant reported that this item needs a decision";
pub const LAPSED: &str = "supervision lapsed between steps: the assistant did not ask for the \
                          next step within 20 minutes";
const EXPIRED_BEFORE: &str =
    "approval expired, stopped or revoked before the step starts (expired)";
const EXPIRED_BETWEEN: &str = "the approval expired between steps";

/// A dispatch made for a step request ([`Store::begin_dispatch_linked`]).
#[derive(Debug, Clone, Copy)]
pub struct SupervisedLink<'a> {
    pub request_id: &'a str,
    pub launch_id: &'a str,
}

/// Which stop is set on an item. The item's own stop (a report) comes
/// first: it asked for a decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopKind {
    Batch,
    Item,
}

impl StopKind {
    /// The state and reason an owner settles its item in when a stop
    /// blocks the item's next step; `after_a_step`: an earlier step of the
    /// item was dispatched.
    pub fn before_dispatch(self, after_a_step: bool) -> (&'static str, &'static str) {
        match self {
            StopKind::Item => ("needs_decision", REPORTED),
            StopKind::Batch if after_a_step => ("needs_decision", STOPPED_BETWEEN),
            StopKind::Batch => ("not_started", REVOKED_BEFORE),
        }
    }

    /// The reason an owner settles a successful non-final step's item with.
    pub fn after_step(self) -> &'static str {
        match self {
            StopKind::Item => REPORTED,
            StopKind::Batch => STOPPED_BETWEEN,
        }
    }
}

/// The move from preflight to `ready`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadyOutcome {
    Ready,
    Stopped(StopKind),
    /// The item is not this claim's in `claimed` any more.
    Lost,
}

/// Why a batch could not be bound.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BindRefusal {
    #[error("Unknown batch")]
    UnknownBatch,
    #[error("This batch is run by Update Desk, not supervised by the assistant")]
    NotSupervised,
    #[error("This batch was delegated before; approve it again to supervise it")]
    AlreadyBound,
    #[error("The batch is {0}, not approved")]
    NotApproved(String),
    #[error("Stop was requested for this batch")]
    Stopped,
    #[error("The approval has expired")]
    Expired,
    #[error("The assistant session ended; start a new one first")]
    SessionEnded,
    #[error("The assistant settings changed; start a new session first")]
    SettingsChanged,
    #[error("The assistant's run was stopped meanwhile; press Start supervised run again")]
    StopPressed,
}

/// The admission of a step request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admission {
    /// Stored `in_flight`: the caller runs the unit.
    Admitted,
    /// The request was seen before: its answer, or `None` while in flight.
    Seen(Option<String>),
    /// Another request of the batch is in flight.
    Busy,
    Refused(AdmitRefusal),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdmitRefusal {
    UnknownBatch,
    /// The request id was used for another batch.
    Conflict,
    /// The batch is run by Update Desk.
    NotSupervised,
    /// Not delegated to this launch, or the delegation was revoked.
    NotDelegated,
}

/// What the ownership transaction gave the request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ownership {
    /// A pending item, claimed with its resources and owned by the unit.
    Claimed { item_id: String },
    /// An item between steps, taken over: `step_index` is the step last
    /// dispatched.
    TakenOver { item_id: String, step_index: i64 },
    /// Nothing to dispatch: the request was answered here.
    Answered(String),
}

/// The handback after a successful non-final step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HandBack {
    /// Handed back, and the request answered.
    Done(String),
    /// A stop is set: the owner settles instead.
    Stopped(StopKind),
    Lost,
}

/// A `needs_decision` or note report's result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportOutcome {
    Recorded,
    NotDelegated,
    UnknownItem,
}

/// A request still `in_flight`, for recovery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRequest {
    pub request_id: String,
    pub batch_id: String,
    pub item_id: Option<String>,
    pub dispatch_id: Option<i64>,
}

/// The batch's final state from its items (DESIGN 5.5): `completed` only
/// when every item verified; any stop → `stopped`; nothing verified →
/// `failed`; otherwise `partial`.
pub fn batch_state(items: &[(String, String)], stopped: bool, expired: bool) -> &'static str {
    let verified = items
        .iter()
        .filter(|(_, s)| s == "verified_installed")
        .count();
    if verified == items.len() && !items.is_empty() {
        "completed"
    } else if stopped {
        "stopped"
    } else if expired && verified == 0 {
        "expired"
    } else if verified == 0 {
        "failed"
    } else {
        "partial"
    }
}

fn event(
    tx: &Transaction<'_>,
    batch_id: &str,
    item_id: &str,
    kind: &str,
    detail: &str,
    at: DateTime<Utc>,
) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO item_events(batch_id, item_id, at, kind, detail) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![batch_id, item_id, ts(at), kind, detail],
    )?;
    Ok(())
}

/// Moves a `running` batch to its final state from its items' persisted
/// states, if none can still advance. Returns the state when it moved.
pub(crate) fn finalize_tx(
    tx: &Transaction<'_>,
    batch_id: &str,
    expired: bool,
) -> Result<Option<String>, StoreError> {
    let items: Vec<(String, String)> = {
        let mut q = tx.prepare(
            "SELECT item_id, state FROM batch_items WHERE batch_id = ?1 AND state <> 'member'
             ORDER BY item_id",
        )?;
        q.query_map([batch_id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?
    };
    if items.iter().any(|(_, s)| ACTIVE.contains(&s.as_str())) {
        return Ok(None);
    }
    let stopped: bool = tx.query_row(
        "SELECT stop_requested_at IS NOT NULL FROM batches WHERE batch_id = ?1",
        [batch_id],
        |r| r.get(0),
    )?;
    let state = batch_state(&items, stopped, expired);
    let n = tx.execute(
        "UPDATE batches SET state = ?2 WHERE batch_id = ?1 AND state = 'running'",
        params![batch_id, state],
    )?;
    Ok((n == 1).then(|| state.to_owned()))
}

/// Whether the batch's approval has run out at `at`.
fn expired_at(tx: &Transaction<'_>, batch_id: &str, at: DateTime<Utc>) -> Result<bool, StoreError> {
    let e: String = tx.query_row(
        "SELECT expires_at FROM batches WHERE batch_id = ?1",
        [batch_id],
        |r| r.get(0),
    )?;
    Ok(at >= parse_ts(&e)?)
}

/// Settles an item no task owns, from `from`, releasing its held
/// resources. Compare-and-set on the state and the absent owner.
fn settle_unowned(
    tx: &Transaction<'_>,
    batch_id: &str,
    item_id: &str,
    from: &str,
    to: &str,
    detail: &str,
    at: DateTime<Utc>,
) -> Result<bool, StoreError> {
    let n = tx.execute(
        "UPDATE batch_items SET state = ?4, detail = ?5, updated_at = ?6, task_owner = NULL,
                                claim_id = NULL
         WHERE batch_id = ?1 AND item_id = ?2 AND state = ?3 AND task_owner IS NULL",
        params![batch_id, item_id, from, to, detail, ts(at)],
    )?;
    if n == 1 {
        tx.execute(
            "UPDATE resource_holds SET state = 'released', released_at = ?3
             WHERE batch_id = ?1 AND item_id = ?2 AND state = 'held'",
            params![batch_id, item_id, ts(at)],
        )?;
        event(tx, batch_id, item_id, to, detail, at)?;
    }
    Ok(n == 1)
}

/// Settles every unowned `pending` and `ready` item of the batch: what a
/// stop or an expiry does at once.
fn settle_unowned_all(
    tx: &Transaction<'_>,
    batch_id: &str,
    pending: (&str, &str),
    ready: (&str, &str),
    at: DateTime<Utc>,
) -> Result<(), StoreError> {
    let rows: Vec<(String, String)> = {
        let mut q = tx.prepare(
            "SELECT item_id, state FROM batch_items
             WHERE batch_id = ?1 AND state IN ('pending', 'ready') AND task_owner IS NULL
             ORDER BY item_id",
        )?;
        q.query_map([batch_id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?
    };
    for (item, state) in rows {
        let (to, why) = if state == "pending" { pending } else { ready };
        settle_unowned(tx, batch_id, &item, &state, to, why, at)?;
    }
    Ok(())
}

/// Revokes the batch's delegation, in the caller's transaction: the batch's
/// stop flag is set, its unowned items settle, and it is finalized if none
/// is active. Returns whether a delegation was revoked.
pub(crate) fn revoke_batch(
    tx: &Transaction<'_>,
    batch_id: &str,
    at: DateTime<Utc>,
) -> Result<bool, StoreError> {
    let n = tx.execute(
        "UPDATE batch_delegations SET revoked_at = ?2 WHERE batch_id = ?1 AND revoked_at IS NULL",
        params![batch_id, ts(at)],
    )?;
    if n == 0 {
        return Ok(false);
    }
    tx.execute(
        "UPDATE batches SET stop_requested_at = COALESCE(stop_requested_at, ?2)
         WHERE batch_id = ?1",
        params![batch_id, ts(at)],
    )?;
    settle_unowned_all(
        tx,
        batch_id,
        ("not_started", REVOKED_BEFORE),
        ("needs_decision", STOPPED_BETWEEN),
        at,
    )?;
    let expires: Option<String> = tx
        .query_row(
            "SELECT expires_at FROM batches WHERE batch_id = ?1",
            [batch_id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(e) = expires {
        finalize_tx(tx, batch_id, at >= parse_ts(&e)?)?;
    }
    Ok(true)
}

/// Revokes every unrevoked delegation to the conversation's launch.
/// Returns how many.
pub(crate) fn revoke_conversation(
    tx: &Transaction<'_>,
    conversation: i64,
    at: DateTime<Utc>,
) -> Result<usize, StoreError> {
    let batches: Vec<String> = {
        let mut q = tx.prepare(
            "SELECT batch_id FROM batch_delegations WHERE revoked_at IS NULL
               AND launch_id = (SELECT launch_id FROM conversations WHERE id = ?1)
             ORDER BY batch_id",
        )?;
        q.query_map([conversation], |r| r.get(0))?
            .collect::<Result<_, _>>()?
    };
    revoke_each(tx, batches, at)
}

/// Revokes every unrevoked delegation: a new configuration revision makes
/// every bound launch's revision an earlier one. Returns how many.
pub(crate) fn revoke_all(tx: &Transaction<'_>, at: DateTime<Utc>) -> Result<usize, StoreError> {
    let batches: Vec<String> = {
        let mut q = tx.prepare(
            "SELECT batch_id FROM batch_delegations WHERE revoked_at IS NULL ORDER BY batch_id",
        )?;
        q.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?
    };
    revoke_each(tx, batches, at)
}

fn revoke_each(
    tx: &Transaction<'_>,
    batches: Vec<String>,
    at: DateTime<Utc>,
) -> Result<usize, StoreError> {
    let mut n = 0;
    for b in batches {
        if revoke_batch(tx, &b, at)? {
            n += 1;
        }
    }
    Ok(n)
}

/// The stop set on an item, if any; the item's own first.
pub(crate) fn stop_of(
    tx: &Transaction<'_>,
    batch_id: &str,
    item_id: &str,
) -> Result<Option<StopKind>, StoreError> {
    let (item, batch): (bool, bool) = tx.query_row(
        "SELECT i.stop_requested_at IS NOT NULL, b.stop_requested_at IS NOT NULL
         FROM batch_items i JOIN batches b USING (batch_id)
         WHERE i.batch_id = ?1 AND i.item_id = ?2",
        params![batch_id, item_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok(if item {
        Some(StopKind::Item)
    } else if batch {
        Some(StopKind::Batch)
    } else {
        None
    })
}

fn executor_of(tx: &Transaction<'_>, batch_id: &str) -> Result<Option<String>, StoreError> {
    Ok(tx
        .query_row(
            "SELECT json_extract(snapshot_json, '$.executor') FROM batches WHERE batch_id = ?1",
            [batch_id],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten())
}

/// The most of each output stream an answer carries: its end.
pub const ANSWER_TAIL: usize = 4 * 1024;

fn tail(bytes: &[u8]) -> (String, bool) {
    let text = String::from_utf8_lossy(bytes);
    if text.len() <= ANSWER_TAIL {
        return (text.into_owned(), false);
    }
    let mut start = text.len() - ANSWER_TAIL;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    (text[start..].to_owned(), true)
}

impl Store {
    /// The answer to a step request, composed from what is persisted: the
    /// batch, the request's item and the step it dispatched, with the end
    /// of that step's stored (redacted) output. `result` says what the
    /// call did; `message` explains it.
    fn compose(
        &self,
        tx: &Transaction<'_>,
        request_id: &str,
        result: &str,
        message: &str,
    ) -> Result<String, StoreError> {
        let (batch_id, item_id, dispatch_id): (String, Option<String>, Option<i64>) = tx
            .query_row(
                "SELECT batch_id, item_id, dispatch_id FROM step_requests WHERE request_id = ?1",
                [request_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
        let batch_state: String = tx.query_row(
            "SELECT state FROM batches WHERE batch_id = ?1",
            [&batch_id],
            |r| r.get(0),
        )?;
        let item = match &item_id {
            None => Value::Null,
            Some(i) => {
                let (record, state, detail, index): (String, String, Option<String>, i64) = tx
                    .query_row(
                        "SELECT record_id, state, detail, step_index FROM batch_items
                         WHERE batch_id = ?1 AND item_id = ?2",
                        params![batch_id, i],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )?;
                let steps: Option<i64> = tx
                    .query_row(
                        "SELECT json_array_length(value, '$.steps')
                         FROM batches, json_each(batches.snapshot_json, '$.items')
                         WHERE batch_id = ?1 AND json_extract(value, '$.item_id') = ?2",
                        params![batch_id, i],
                        |r| r.get(0),
                    )
                    .optional()?;
                json!({
                    "item_id": i,
                    "record_id": record,
                    "state": state,
                    "detail": detail,
                    "steps_total": steps,
                    "last_step_index": index,
                })
            }
        };
        let step = match dispatch_id {
            None => Value::Null,
            Some(d) => {
                let (step_id, exit, outcome, out, err): (
                    String,
                    Option<i64>,
                    Option<String>,
                    Option<String>,
                    Option<String>,
                ) = tx.query_row(
                    "SELECT step_id, exit_code, outcome, stdout_sha256, stderr_sha256
                     FROM dispatches WHERE dispatch_id = ?1",
                    [d],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )?;
                let stream = |sha: &Option<String>| match sha {
                    Some(s) => self.evidence(s).map(|b| tail(&b)).map(Some),
                    None => Ok(None),
                };
                let (out, err) = (stream(&out)?, stream(&err)?);
                json!({
                    "step_id": step_id.strip_prefix(&format!("{batch_id}/")).unwrap_or(&step_id),
                    "exit_code": exit,
                    "outcome": outcome,
                    "stdout": out.as_ref().map(|(t, _)| t),
                    "stdout_cut": out.as_ref().is_some_and(|(_, c)| *c),
                    "stderr": err.as_ref().map(|(t, _)| t),
                    "stderr_cut": err.as_ref().is_some_and(|(_, c)| *c),
                })
            }
        };
        let next = if batch_state == "running" {
            "Call ud_step_next again for the next step, or report with ud_item_report."
        } else {
            "Nothing: the batch has ended."
        };
        Ok(json!({
            "batch_id": batch_id,
            "batch_state": batch_state,
            "result": result,
            "message": message,
            "item": item,
            "step": step,
            "next": next,
        })
        .to_string())
    }

    /// Writes a request's answer, once, in the caller's transaction.
    fn answer_tx(
        &self,
        tx: &Transaction<'_>,
        request_id: &str,
        state: &str,
        result: &str,
        message: &str,
        at: DateTime<Utc>,
    ) -> Result<Option<String>, StoreError> {
        let answer = self.compose(tx, request_id, result, message)?;
        let n = tx.execute(
            "UPDATE step_requests SET state = ?2, answer = ?3, answered_at = ?4
             WHERE request_id = ?1 AND state = 'in_flight'",
            params![request_id, state, answer, ts(at)],
        )?;
        Ok((n == 1).then_some(answer))
    }

    /// Answers an `in_flight` request from what is persisted; `None` if it
    /// was answered already.
    pub fn answer_request(
        &self,
        request_id: &str,
        result: &str,
        message: &str,
        at: DateTime<Utc>,
    ) -> Result<Option<String>, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let a = self.answer_tx(&tx, request_id, "done", result, message, at)?;
        tx.commit()?;
        Ok(a)
    }

    /// Recovery: an `in_flight` request whose unit did not finish becomes
    /// `interrupted`, answered from what is persisted.
    pub fn interrupt_request(
        &self,
        request_id: &str,
        message: &str,
        at: DateTime<Utc>,
    ) -> Result<Option<String>, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let a = self.answer_tx(&tx, request_id, "interrupted", "interrupted", message, at)?;
        tx.commit()?;
        Ok(a)
    }

    /// Every request still `in_flight`.
    pub fn open_requests(&self) -> Result<Vec<OpenRequest>, StoreError> {
        let conn = self.conn();
        let mut q = conn.prepare(
            "SELECT request_id, batch_id, item_id, dispatch_id FROM step_requests
             WHERE state = 'in_flight' ORDER BY created_at, request_id",
        )?;
        let rows = q.query_map([], |r| {
            Ok(OpenRequest {
                request_id: r.get(0)?,
                batch_id: r.get(1)?,
                item_id: r.get(2)?,
                dispatch_id: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// A request's state and answer, if it exists.
    pub fn step_request(
        &self,
        request_id: &str,
    ) -> Result<Option<(String, Option<String>)>, StoreError> {
        Ok(self
            .conn()
            .query_row(
                "SELECT state, answer FROM step_requests WHERE request_id = ?1",
                [request_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// A request seen before: its batch and its answer (`None` while in
    /// flight). Admission reads the same.
    pub fn seen_request(
        &self,
        request_id: &str,
    ) -> Result<Option<(String, Option<String>)>, StoreError> {
        Ok(self
            .conn()
            .query_row(
                "SELECT batch_id, answer FROM step_requests WHERE request_id = ?1",
                [request_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// The launch a batch is delegated to and whether it was revoked.
    pub fn delegation(&self, batch_id: &str) -> Result<Option<(String, bool)>, StoreError> {
        Ok(self
            .conn()
            .query_row(
                "SELECT launch_id, revoked_at IS NOT NULL FROM batch_delegations
                 WHERE batch_id = ?1",
                [batch_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// A conversation's stop generation.
    pub fn stop_generation(&self, conversation: i64) -> Result<Option<i64>, StoreError> {
        Ok(self
            .conn()
            .query_row(
                "SELECT stop_gen FROM conversations WHERE id = ?1",
                [conversation],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// *Start supervised run* (DESIGN 5.3 point 3): binds an approved,
    /// unexpired, unstopped `assistant` batch to `launch_id` and starts it,
    /// only if the launch's conversation is still open, on the current
    /// configuration revision, and its stop generation is still
    /// `stop_gen`. A batch is bound once.
    pub fn bind_delegation(
        &self,
        batch_id: &str,
        launch_id: &str,
        conversation: i64,
        stop_gen: i64,
        at: DateTime<Utc>,
    ) -> Result<Result<(), BindRefusal>, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row: Option<(String, String, Option<String>)> = tx
            .query_row(
                "SELECT state, expires_at, stop_requested_at FROM batches WHERE batch_id = ?1",
                [batch_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((state, expires, stop)) = row else {
            return Ok(Err(BindRefusal::UnknownBatch));
        };
        if executor_of(&tx, batch_id)?.as_deref() != Some("assistant") {
            return Ok(Err(BindRefusal::NotSupervised));
        }
        let bound: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM batch_delegations WHERE batch_id = ?1)",
            [batch_id],
            |r| r.get(0),
        )?;
        if bound {
            return Ok(Err(BindRefusal::AlreadyBound));
        }
        if state != "approved" {
            return Ok(Err(BindRefusal::NotApproved(state)));
        }
        if stop.is_some() {
            return Ok(Err(BindRefusal::Stopped));
        }
        if at >= parse_ts(&expires)? {
            return Ok(Err(BindRefusal::Expired));
        }
        let conv: Option<(String, Option<String>, i64, i64)> = tx
            .query_row(
                "SELECT launch_id, ended_at, config_rev, stop_gen FROM conversations WHERE id = ?1",
                [conversation],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((conv_launch, ended, rev, generation)) = conv else {
            return Ok(Err(BindRefusal::SessionEnded));
        };
        if conv_launch != launch_id || ended.is_some() {
            return Ok(Err(BindRefusal::SessionEnded));
        }
        if rev != crate::config::current_rev(&tx)? {
            return Ok(Err(BindRefusal::SettingsChanged));
        }
        if generation != stop_gen {
            return Ok(Err(BindRefusal::StopPressed));
        }
        tx.execute(
            "INSERT INTO batch_delegations(batch_id, launch_id, bound_at, conversation)
             VALUES (?1, ?2, ?3, ?4)",
            params![batch_id, launch_id, ts(at), conversation],
        )?;
        tx.execute(
            "UPDATE batches SET state = 'running' WHERE batch_id = ?1 AND state = 'approved'",
            [batch_id],
        )?;
        tx.commit()?;
        Ok(Ok(()))
    }

    /// Admission of `ud_step_next` (DESIGN 5.3 point 5), in one
    /// transaction. A request seen before only reads.
    pub fn admit_step_request(
        &self,
        request_id: &str,
        batch_id: &str,
        launch_id: &str,
        at: DateTime<Utc>,
    ) -> Result<Admission, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let seen: Option<(String, Option<String>)> = tx
            .query_row(
                "SELECT batch_id, answer FROM step_requests WHERE request_id = ?1",
                [request_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((b, answer)) = seen {
            return Ok(if b == batch_id {
                Admission::Seen(answer)
            } else {
                Admission::Refused(AdmitRefusal::Conflict)
            });
        }
        let Some(executor) = executor_of(&tx, batch_id)? else {
            return Ok(Admission::Refused(AdmitRefusal::UnknownBatch));
        };
        if executor != "assistant" {
            return Ok(Admission::Refused(AdmitRefusal::NotSupervised));
        }
        let delegated: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM batch_delegations
                            WHERE batch_id = ?1 AND launch_id = ?2 AND revoked_at IS NULL)",
            params![batch_id, launch_id],
            |r| r.get(0),
        )?;
        if !delegated {
            return Ok(Admission::Refused(AdmitRefusal::NotDelegated));
        }
        let busy: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM step_requests
                            WHERE batch_id = ?1 AND state = 'in_flight')",
            [batch_id],
            |r| r.get(0),
        )?;
        if busy {
            return Ok(Admission::Busy);
        }
        tx.execute(
            "INSERT INTO step_requests(request_id, batch_id, launch_id, state, created_at)
             VALUES (?1, ?2, ?3, 'in_flight', ?4)",
            params![request_id, batch_id, launch_id, ts(at)],
        )?;
        tx.commit()?;
        Ok(Admission::Admitted)
    }

    /// The ownership transaction (DESIGN 5.3 points 4, 8): an item between
    /// steps continues; otherwise the first pending item in `items` (the
    /// snapshot's order, with each item's resources) is claimed with its
    /// resources, without waiting. Ownership goes to `unit`, with an
    /// executor lease to `lease_until`, and the request is linked to the
    /// item. A call that dispatches nothing is answered here.
    pub fn take_step_item(
        &self,
        request_id: &str,
        batch_id: &str,
        unit: &str,
        items: &[(String, Vec<String>)],
        lease_until: DateTime<Utc>,
        at: DateTime<Utc>,
    ) -> Result<Ownership, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let answered = |tx: Transaction<'_>, result: &str, message: &str| {
            let a = self
                .answer_tx(&tx, request_id, "done", result, message, at)?
                .ok_or_else(|| StoreError::Invalid("the step request was answered".into()))?;
            tx.commit()?;
            Ok(Ownership::Answered(a))
        };
        let stopped: bool = tx.query_row(
            "SELECT stop_requested_at IS NOT NULL FROM batches WHERE batch_id = ?1",
            [batch_id],
            |r| r.get(0),
        )?;
        if stopped {
            finalize_tx(&tx, batch_id, expired_at(&tx, batch_id, at)?)?;
            return answered(
                tx,
                "stopped",
                "The batch was stopped; no step was dispatched.",
            );
        }
        if expired_at(&tx, batch_id, at)? {
            settle_unowned_all(
                &tx,
                batch_id,
                ("not_started", EXPIRED_BEFORE),
                ("needs_decision", EXPIRED_BETWEEN),
                at,
            )?;
            finalize_tx(&tx, batch_id, true)?;
            return answered(
                tx,
                "expired",
                "The approval expired; no step was dispatched.",
            );
        }
        let link = |tx: &Transaction<'_>, item: &str| -> Result<(), StoreError> {
            let n = tx.execute(
                "UPDATE step_requests SET item_id = ?2
                 WHERE request_id = ?1 AND state = 'in_flight' AND item_id IS NULL",
                params![request_id, item],
            )?;
            if n == 1 {
                Ok(())
            } else {
                Err(StoreError::Invalid("the step request is not open".into()))
            }
        };
        for (item, resources) in items {
            let row: Option<(String, Option<String>, Option<String>, i64)> = tx
                .query_row(
                    "SELECT state, task_owner, lease_until, step_index FROM batch_items
                     WHERE batch_id = ?1 AND item_id = ?2",
                    params![batch_id, item],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let Some((state, owner, deadline, step_index)) = row else {
                continue;
            };
            match (state.as_str(), owner) {
                ("ready", None) => {
                    let deadline = deadline.as_deref().map(parse_ts).transpose()?;
                    if deadline.is_some_and(|d| at < d) {
                        tx.execute(
                            "UPDATE batch_items SET task_owner = ?3, claim_id = ?3,
                                                    lease_until = ?4, updated_at = ?5
                             WHERE batch_id = ?1 AND item_id = ?2 AND state = 'ready'
                               AND task_owner IS NULL",
                            params![batch_id, item, unit, ts(lease_until), ts(at)],
                        )?;
                        link(&tx, item)?;
                        event(
                            &tx,
                            batch_id,
                            item,
                            "taken_over",
                            "the assistant asked for the next step",
                            at,
                        )?;
                        tx.commit()?;
                        return Ok(Ownership::TakenOver {
                            item_id: item.clone(),
                            step_index,
                        });
                    }
                    // The deadline passed: settled as the sweep would.
                    settle_unowned(&tx, batch_id, item, "ready", "needs_decision", LAPSED, at)?;
                    link(&tx, item)?;
                    finalize_tx(&tx, batch_id, false)?;
                    return answered(tx, "lapsed", LAPSED);
                }
                ("pending", _) => {
                    let mut sorted: Vec<&String> = resources.iter().collect();
                    sorted.sort();
                    sorted.dedup();
                    for r in &sorted {
                        let holder: Option<(String, String, String)> = tx
                            .query_row(
                                "SELECT batch_id, item_id, state FROM resource_holds
                                 WHERE resource = ?1 AND state IN ('held', 'quarantined')",
                                [r],
                                |x| Ok((x.get(0)?, x.get(1)?, x.get(2)?)),
                            )
                            .optional()?;
                        if let Some((b, i, st)) = holder
                            && !(b == batch_id && &i == item)
                        {
                            let text = if st == "quarantined" {
                                format!(
                                    "{r} is quarantined: an earlier installer may still be running"
                                )
                            } else {
                                format!("Waiting for {r}")
                            };
                            event(&tx, batch_id, item, "waiting", &text, at)?;
                            return answered(tx, "waiting", &text);
                        }
                    }
                    for r in &sorted {
                        tx.execute(
                            "INSERT INTO resource_holds(resource, batch_id, item_id, state, since)
                             VALUES (?1, ?2, ?3, 'held', ?4)",
                            params![r, batch_id, item, ts(at)],
                        )?;
                    }
                    tx.execute(
                        "UPDATE batch_items SET state = 'claimed', claim_id = ?3, task_owner = ?3,
                                                lease_until = ?4, updated_at = ?5
                         WHERE batch_id = ?1 AND item_id = ?2 AND state = 'pending'",
                        params![batch_id, item, unit, ts(lease_until), ts(at)],
                    )?;
                    event(
                        &tx,
                        batch_id,
                        item,
                        "claimed",
                        &sorted
                            .iter()
                            .map(|s| s.as_str())
                            .collect::<Vec<_>>()
                            .join(", "),
                        at,
                    )?;
                    link(&tx, item)?;
                    tx.commit()?;
                    return Ok(Ownership::Claimed {
                        item_id: item.clone(),
                    });
                }
                (s, _) if ACTIVE.contains(&s) => {
                    return answered(
                        tx,
                        "busy",
                        "Another step of this batch is still being settled; ask again shortly.",
                    );
                }
                _ => {}
            }
        }
        finalize_tx(&tx, batch_id, false)?;
        answered(
            tx,
            "batch_finished",
            "No item is left; the batch has ended.",
        )
    }

    /// Preflight passed: `claimed` → `ready`, unless a stop is set.
    pub fn ready_after_preflight(
        &self,
        batch_id: &str,
        item_id: &str,
        claim: &str,
        at: DateTime<Utc>,
    ) -> Result<ReadyOutcome, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mine: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM batch_items WHERE batch_id = ?1 AND item_id = ?2
                            AND state = 'claimed' AND claim_id = ?3)",
            params![batch_id, item_id, claim],
            |r| r.get(0),
        )?;
        if !mine {
            return Ok(ReadyOutcome::Lost);
        }
        if let Some(stop) = stop_of(&tx, batch_id, item_id)? {
            return Ok(ReadyOutcome::Stopped(stop));
        }
        tx.execute(
            "UPDATE batch_items SET state = 'ready', updated_at = ?3
             WHERE batch_id = ?1 AND item_id = ?2",
            params![batch_id, item_id, ts(at)],
        )?;
        event(&tx, batch_id, item_id, "ready", "", at)?;
        tx.commit()?;
        Ok(ReadyOutcome::Ready)
    }

    /// The stop set on an item, if any.
    pub fn item_stop(&self, batch_id: &str, item_id: &str) -> Result<Option<StopKind>, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        stop_of(&tx, batch_id, item_id)
    }

    /// The handback after a successful non-final step (DESIGN 5.3 point
    /// 8), in one transaction: unless a stop is set, the item becomes
    /// `ready` with no owner and a supervision deadline, and the request is
    /// answered.
    pub fn hand_back(
        &self,
        request_id: &str,
        batch_id: &str,
        item_id: &str,
        unit: &str,
        at: DateTime<Utc>,
    ) -> Result<HandBack, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mine: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM batch_items WHERE batch_id = ?1 AND item_id = ?2
                            AND state = 'step_done' AND task_owner = ?3)",
            params![batch_id, item_id, unit],
            |r| r.get(0),
        )?;
        if !mine {
            return Ok(HandBack::Lost);
        }
        if let Some(stop) = stop_of(&tx, batch_id, item_id)? {
            return Ok(HandBack::Stopped(stop));
        }
        let deadline = at + chrono::Duration::minutes(SUPERVISION_DEADLINE_MINUTES);
        tx.execute(
            "UPDATE batch_items SET state = 'ready', task_owner = NULL, claim_id = NULL,
                                    lease_until = ?3, updated_at = ?4
             WHERE batch_id = ?1 AND item_id = ?2",
            params![batch_id, item_id, ts(deadline), ts(at)],
        )?;
        event(
            &tx,
            batch_id,
            item_id,
            "handed_back",
            &format!(
                "waiting for the assistant to ask for the next step until {}",
                ts(deadline)
            ),
            at,
        )?;
        let answer = self
            .answer_tx(
                &tx,
                request_id,
                "done",
                "step_ran",
                "The step ran. The item waits for your next call (20 minutes at most).",
                at,
            )?
            .ok_or_else(|| StoreError::Invalid("the step request was answered".into()))?;
        tx.commit()?;
        Ok(HandBack::Done(answer))
    }

    /// The assistant's report on an item of a batch delegated to
    /// `launch_id` (DESIGN 5.3 point 7), in one transaction: the report is
    /// recorded; a `needs_decision` report also stops the item, settling
    /// it at once if no task owns it. A proposed remedy (point 9) is stored
    /// as an unsaved suggestion for the item's record, on its host, with
    /// the resource keys the item froze in the snapshot as its
    /// obligations; never with any the caller names.
    #[allow(clippy::too_many_arguments)]
    pub fn report_item(
        &self,
        batch_id: &str,
        item_id: &str,
        launch_id: &str,
        kind: &str,
        detail: &str,
        needs_decision: bool,
        remedy: Option<&ud_core::suggestion::Suggestion>,
        at: DateTime<Utc>,
    ) -> Result<ReportOutcome, StoreError> {
        if remedy.is_some() && !needs_decision {
            return Err(StoreError::Invalid(
                "a remedy comes with a needs_decision report".into(),
            ));
        }
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let delegated: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM batch_delegations
                            WHERE batch_id = ?1 AND launch_id = ?2 AND revoked_at IS NULL)",
            params![batch_id, launch_id],
            |r| r.get(0),
        )?;
        if !delegated {
            return Ok(ReportOutcome::NotDelegated);
        }
        let state: Option<String> = tx
            .query_row(
                "SELECT state FROM batch_items
                 WHERE batch_id = ?1 AND item_id = ?2 AND state <> 'member'",
                params![batch_id, item_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(state) = state else {
            return Ok(ReportOutcome::UnknownItem);
        };
        event(&tx, batch_id, item_id, kind, detail, at)?;
        if let Some(s) = remedy {
            let json: String = tx.query_row(
                "SELECT snapshot_json FROM batches WHERE batch_id = ?1",
                [batch_id],
                |r| r.get(0),
            )?;
            let snap: ud_core::snapshot::Snapshot =
                serde_json::from_str(&json).map_err(|_| StoreError::Corrupt("snapshot".into()))?;
            let it = snap
                .items
                .iter()
                .find(|x| x.item_id == item_id)
                .ok_or_else(|| StoreError::Corrupt("snapshot item".into()))?;
            let mut obligations: Vec<String> = it
                .steps
                .iter()
                .filter_map(|x| x.resource.clone())
                .chain(it.unpinned.iter().flat_map(|u| u.resources.iter().cloned()))
                .chain(it.inherited_resources.iter().map(|o| o.resource.clone()))
                .collect();
            obligations.sort();
            obligations.dedup();
            let mut s = s.clone();
            s.record_id.clone_from(&it.record_id);
            s.host.clone_from(&it.destination.host_id);
            crate::suggestions::insert_remedy(
                &tx,
                &s,
                &crate::RemedyFor {
                    batch: batch_id.to_owned(),
                    item: item_id.to_owned(),
                    obligations,
                },
                at,
            )?;
        }
        if needs_decision && ACTIVE.contains(&state.as_str()) {
            // An item no task owns settles here (compare-and-set on the
            // absent owner); an owned one is flagged for its owner.
            let settled = match state.as_str() {
                "pending" | "ready" => settle_unowned(
                    &tx,
                    batch_id,
                    item_id,
                    &state,
                    "needs_decision",
                    REPORTED,
                    at,
                )?,
                _ => false,
            };
            if settled {
                finalize_tx(&tx, batch_id, expired_at(&tx, batch_id, at)?)?;
            } else {
                tx.execute(
                    "UPDATE batch_items SET stop_requested_at = COALESCE(stop_requested_at, ?3)
                     WHERE batch_id = ?1 AND item_id = ?2",
                    params![batch_id, item_id, ts(at)],
                )?;
            }
        }
        tx.commit()?;
        Ok(ReportOutcome::Recorded)
    }

    /// The supervision sweep (DESIGN 5.3 point 8): every delegated batch's
    /// item `ready` with no owner whose deadline has passed settles
    /// `needs_decision`, one transaction per item, releasing only its
    /// held resources. A delegated batch whose approval has expired
    /// settles its unowned items as an expiry does. Returns what settled.
    pub fn sweep_supervised(&self, at: DateTime<Utc>) -> Result<Vec<(String, String)>, StoreError> {
        let lapsed: Vec<(String, String)> = {
            let conn = self.conn();
            let mut q = conn.prepare(
                "SELECT i.batch_id, i.item_id FROM batch_items i
                 JOIN batch_delegations d ON d.batch_id = i.batch_id
                 WHERE i.state = 'ready' AND i.task_owner IS NULL AND i.lease_until <= ?1
                 ORDER BY i.batch_id, i.item_id",
            )?;
            q.query_map([ts(at)], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?
        };
        let mut out = Vec::new();
        for (b, i) in lapsed {
            let mut conn = self.conn();
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            // Compare-and-set: still unowned and past the deadline.
            let due: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM batch_items WHERE batch_id = ?1 AND item_id = ?2
                                AND state = 'ready' AND task_owner IS NULL AND lease_until <= ?3)",
                params![b, i, ts(at)],
                |r| r.get(0),
            )?;
            if due && settle_unowned(&tx, &b, &i, "ready", "needs_decision", LAPSED, at)? {
                finalize_tx(&tx, &b, expired_at(&tx, &b, at)?)?;
                out.push((b.clone(), i.clone()));
            }
            tx.commit()?;
        }
        let expired: Vec<String> = {
            let conn = self.conn();
            let mut q = conn.prepare(
                "SELECT b.batch_id FROM batches b
                 JOIN batch_delegations d ON d.batch_id = b.batch_id
                 WHERE b.state = 'running' AND b.expires_at <= ?1 ORDER BY b.batch_id",
            )?;
            q.query_map([ts(at)], |r| r.get(0))?
                .collect::<Result<_, _>>()?
        };
        for b in expired {
            let mut conn = self.conn();
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            settle_unowned_all(
                &tx,
                &b,
                ("not_started", EXPIRED_BEFORE),
                ("needs_decision", EXPIRED_BETWEEN),
                at,
            )?;
            finalize_tx(&tx, &b, true)?;
            tx.commit()?;
        }
        Ok(out)
    }

    /// Moves a `running` batch to its final state if none of its items can
    /// still advance; returns the state when it moved.
    pub fn finalize_batch(
        &self,
        batch_id: &str,
        expired: bool,
    ) -> Result<Option<String>, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let s = finalize_tx(&tx, batch_id, expired)?;
        tx.commit()?;
        Ok(s)
    }
}
