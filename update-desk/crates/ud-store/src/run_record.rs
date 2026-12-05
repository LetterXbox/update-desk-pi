//! The run state machine's record (DESIGN 14.5 *Steps*, 5.7; PLAN Task 28
//! Part B), beside Part A's run row and ledger ([`crate::runs`]).
//!
//! - **Steps** ([`Store::record_run_step`], `run_steps`, migration 0037):
//!   append-only, written only while the run is *running* or *uncertain*;
//!   the latest [`STEP_COVERED`] row is the run's covered set.
//! - **The budget** ([`Store::extend_run_budget`]): Part A starts a run with
//!   one hour for commands; the state machine moves it forward, never
//!   back, for the fix window and for the desk's own restore.
//! - **Ending with the lock quarantined** ([`Store::conclude_run`]):
//!   an item that ends having changed the host in a way the desk could not
//!   undo or confirm (*failed, not restored*; *backup failed, service not
//!   restarted*; a Stop after the change began) keeps its host-and-account
//!   lock, quarantined with a new generation, until the owner decides.
//! - **Concluding** ([`Store::conclude_run`]): the report row and the
//!   run's end in one transaction, which yields to a stored Stop (review
//!   P205-C3).
//! - **Skipping** ([`Store::skip_item`]): an item whose host's last restore
//!   failed is recorded as ended without claiming anything.
//! - **Interrupted runs** ([`Store::recover_interrupted_runs`], and
//!   [`Store::adopt`] in `adopt.rs`): nothing replays on its own (5.7).
//!   An adoption also ends every clicked item not yet taken up, and makes
//!   every command still running uncertain (review P216-C1, C2).
//! - **Expiry without a driver** ([`Store::expire_pending_clicks`]): a
//!   clicked item not taken up 6 hours after its click ends *expired, not
//!   started* whether or not anything could run it (review P216-C3).
//! - **The batch's Stop** ([`Store::stop_click_batch`], owner decision 47):
//!   the running item stopped as one item's Stop is, and the items not yet
//!   taken up ended *not started: stopped by the owner*, in one transaction.

use chrono::{DateTime, Duration, Utc};
use rusqlite::{OptionalExtension, Transaction, params};

use crate::exec::event;
use crate::runs::{
    CMD_RUNNING, EXPIRED_NOT_STARTED, RUN_CLAIMED, RUN_ENDED, RUN_RUNNING, RUN_UNCERTAIN,
    click_time, end_in, expired, quarantine, release, resumable_in, run_in, stop_in,
};
use crate::{Store, StoreError, parse_ts, ts};

/// `run_steps.kind`: the backup step (14.5 step 2), begun or ended.
pub const STEP_BACKUP: &str = "backup";
/// The run's covered set as it now stands (14.5 *Coverage*).
pub const STEP_COVERED: &str = "covered";
/// The account's package inventory, before or after (14.5 *Coverage*).
pub const STEP_INVENTORY: &str = "inventory";
/// The update step (14.5 step 3) and what Pi reported of it.
pub const STEP_UPDATE: &str = "update";
/// One verification (14.5 step 4) and its result.
pub const STEP_VERIFY: &str = "verify";
/// One fix attempt (14.5 step 5) and what Pi reported of it.
pub const STEP_FIX: &str = "fix";
/// The restore (14.5 step 6), begun or ended, and its confirmation.
pub const STEP_RESTORE: &str = "restore";
/// The removal of what a path restore set aside, when the item ends.
pub const STEP_DISCARD: &str = "discard";
/// What changed beyond the backup (14.5 *Coverage*, an honest limit).
pub const STEP_BEYOND_BACKUP: &str = "beyond_backup";
/// The report (14.5 step 7): what broke, what Pi tried, the outcome.
pub const STEP_REPORT: &str = "report";
/// The owner's Stop, as the state machine met it.
pub const STEP_STOPPED: &str = "stopped";
/// A run found interrupted by a desk crash or an adoption (5.7).
pub const STEP_INTERRUPTED: &str = "interrupted";
/// PLAN Task 33 Batch 1 (DESIGN 15.2.2): the candidates' origins read
/// again at pre-start, and a renewal of a Release file the update met.
pub const STEP_ORIGIN: &str = "origin";
/// PLAN Task 33 Batch 1 (DESIGN 15.2.8 step 5): the incident record a
/// failed verification saved, or why it could not be.
pub const STEP_CAPTURE: &str = "capture";
/// Review P329's ruling (a), the coordinator's follow-up: what the run's
/// transport noted about how it reached the host (`{"login", "what",
/// "transport_label"}`): its SSH commands could not share one connection,
/// so each logged in on its own, and a guarded unit action may be refused
/// more often. A fallback, never a refusal.
pub const STEP_TRANSPORT: &str = "transport";
/// The key of a [`STEP_TRANSPORT`] row's detail whose label every end of
/// the run shows, as [`EVIDENCE_LABEL_KEY`]'s is: [`TRANSPORT_LABEL`].
pub const TRANSPORT_LABEL_KEY: &str = "transport_label";
/// The label a run whose SSH commands could not share one connection
/// shows at every end.
pub const TRANSPORT_LABEL: &str = "its SSH commands could not share one connection, so each \
     logged in on its own: a guarded unit action may have been refused more often";
/// The key of a run step's detail that says a user-level item's result
/// rests on the account's own evidence (owner decisions 49 and 50):
/// `{"evidence_label": …}`, the label every end of the run shows, recorded
/// in the step where it first applies (the backup's or the restore's;
/// review P234-C4: so an end the desk writes after a restart shows it
/// too). A key, not a step kind of its own: `run_steps.kind` is a fixed
/// list.
pub const EVIDENCE_LABEL_KEY: &str = "evidence_label";

/// The key of a run step's detail that says the run's account entries went
/// through owner decision 76's wrapperless exception (review P297 §2):
/// `{"admission_label": …}`, [`ud_core::separation::WRAPPERLESS_LABEL`],
/// recorded in the step where it first applies and shown at every end of
/// the run, as [`EVIDENCE_LABEL_KEY`]'s label is. Later checks or
/// configuration changes never remove it. Nothing records it until Part
/// 2's routes move (PLAN Task 28b Part 2 Batch 4).
pub const ADMISSION_LABEL_KEY: &str = "admission_label";

/// The label of a result that rests on the account's own evidence (owner
/// decisions 49 and 50), as every end of such a run shows it, with why.
pub const ACCOUNT_EVIDENCE_LABEL: &str = "on the account's own evidence, not confirmed as root";

/// The run's evidence label, if it has one (review P234-C4): its latest
/// `evidence_label`; or, for a run a desk before review P234 left (review
/// P235-C2), its backup step's `root_read.unconfirmed`, when not empty,
/// read as that desk labelled it: [`ACCOUNT_EVIDENCE_LABEL`] and each
/// path's reason. No data is rewritten.
fn evidence_label_in(
    conn: &rusqlite::Connection,
    run_id: &str,
) -> Result<Option<String>, StoreError> {
    let current: Option<String> = conn
        .query_row(
            "SELECT json_extract(detail_json, '$.' || ?2) FROM run_steps
             WHERE run_id = ?1 AND json_type(detail_json, '$.' || ?2) = 'text'
             ORDER BY seq DESC LIMIT 1",
            params![run_id, EVIDENCE_LABEL_KEY],
            |r| r.get(0),
        )
        .optional()?;
    if current.is_some() {
        return Ok(current);
    }
    let legacy: Option<String> = conn
        .query_row(
            "SELECT json_extract(detail_json, '$.root_read.unconfirmed') FROM run_steps
             WHERE run_id = ?1 AND kind = ?2
               AND json_type(detail_json, '$.root_read.unconfirmed') = 'array'
               AND json_array_length(detail_json, '$.root_read.unconfirmed') > 0
             ORDER BY seq DESC LIMIT 1",
            params![run_id, STEP_BACKUP],
            |r| r.get(0),
        )
        .optional()?;
    let Some(legacy) = legacy else {
        return Ok(None);
    };
    let mut why: Vec<String> = serde_json::from_str::<Vec<serde_json::Value>>(&legacy)
        .unwrap_or_default()
        .iter()
        .filter_map(|u| u.get("why").and_then(|w| w.as_str()).map(str::to_owned))
        .collect();
    why.dedup();
    Ok(Some(if why.is_empty() {
        ACCOUNT_EVIDENCE_LABEL.to_owned()
    } else {
        format!("{ACCOUNT_EVIDENCE_LABEL}: {}", why.join("; "))
    }))
}

/// The run's admission label (owner decision 76), if a step recorded one:
/// the latest.
fn admission_label_in(
    conn: &rusqlite::Connection,
    run_id: &str,
) -> Result<Option<String>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT json_extract(detail_json, '$.' || ?2) FROM run_steps
             WHERE run_id = ?1 AND json_type(detail_json, '$.' || ?2) = 'text'
             ORDER BY seq DESC LIMIT 1",
            params![run_id, ADMISSION_LABEL_KEY],
            |r| r.get(0),
        )
        .optional()?)
}

/// `reason` with the run's labels, each it has that `reason` does not
/// already say: its admission label (owner decision 76, review P297 §2),
/// then its evidence label (reviews P234-C4, P235-C2), then its transport
/// label ([`STEP_TRANSPORT`]), then, once a Restore reopened it, its
/// coverage note. Decision 49's
/// evidence axis and decision 76's admission axis are separate, so a run
/// may carry both.
pub(crate) fn labelled_in(
    conn: &rusqlite::Connection,
    run_id: &str,
    reason: &str,
) -> Result<String, StoreError> {
    let mut out = reason.to_owned();
    let transport: Option<String> = conn
        .query_row(
            "SELECT json_extract(detail_json, '$.' || ?2) FROM run_steps
             WHERE run_id = ?1 AND kind = ?3 AND json_type(detail_json, '$.' || ?2) = 'text'
             ORDER BY seq DESC LIMIT 1",
            params![run_id, TRANSPORT_LABEL_KEY, STEP_TRANSPORT],
            |r| r.get(0),
        )
        .optional()?;
    let reopened: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM run_recoveries WHERE run_id = ?1 AND kind = 'restore')",
        [run_id],
        |r| r.get(0),
    )?;
    let coverage = if reopened {
        coverage_note_in(conn, run_id)?
    } else {
        None
    };
    for l in [
        admission_label_in(conn, run_id)?,
        evidence_label_in(conn, run_id)?,
        transport,
        coverage,
    ]
    .into_iter()
    .flatten()
    {
        if !out.contains(&l) {
            out = format!("{out} ({l})");
        }
    }
    Ok(out)
}

fn removals_in(
    conn: &rusqlite::Connection,
    run_id: &str,
) -> Result<(Vec<String>, Vec<String>), StoreError> {
    let covered: Option<String> = conn
        .query_row(
            "SELECT detail_json FROM run_steps WHERE run_id = ?1 AND kind = ?2
             ORDER BY seq DESC LIMIT 1",
            params![run_id, STEP_COVERED],
            |r| r.get(0),
        )
        .optional()?;
    let covered: Option<serde_json::Value> = covered.and_then(|j| serde_json::from_str(&j).ok());
    let mut steps =
        conn.prepare("SELECT detail_json FROM run_steps WHERE run_id = ?1 AND kind = ?2")?;
    let mut removed = std::collections::BTreeSet::new();
    for j in steps.query_map(params![run_id, STEP_INVENTORY], |r| r.get::<_, String>(0))? {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&j?) else {
            continue;
        };
        if v["when"] == "after" {
            removed.extend(
                v["removed"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|p| p.as_str().map(str::to_owned)),
            );
        }
    }
    let lost = removed
        .iter()
        .filter(|p| {
            !covered
                .as_ref()
                .is_some_and(|c| c["packages"].get(p.as_str()).is_some())
        })
        .cloned()
        .collect();
    Ok((removed.into_iter().collect(), lost))
}

fn coverage_note_in(
    conn: &rusqlite::Connection,
    run_id: &str,
) -> Result<Option<String>, StoreError> {
    let (_, lost) = removals_in(conn, run_id)?;
    Ok((!lost.is_empty()).then(|| {
        format!(
            "Restore could not bring back {}: removed during the run, outside what the backup \
             covers",
            lost.join(", ")
        )
    }))
}

/// The outcome of an item started no further because the desk stopped,
/// or its state directory was adopted, before it started.
pub const INTERRUPTED_NOT_STARTED: &str = "not_started";

/// Why an interrupted run is uncertain (5.7: the item needs a decision).
pub const INTERRUPTED_REASON: &str =
    "the desk stopped while the item ran: what it changed is unknown; nothing replays";

/// Why a run is uncertain after an adoption of the state directory.
pub const ADOPTED_REASON: &str =
    "the state directory was adopted while the item ran: what it changed is unknown";

/// Why a command still running is uncertain after an adoption (review
/// P216-C2): the desk that admitted it is another installation's, so
/// nothing follows it.
pub const ADOPTED_COMMAND_REASON: &str =
    "the state directory was adopted while the command ran: nothing follows it";

/// The detail of a clicked item not yet taken up when a backup was restored
/// (review P216-C1): the original installation may have run it since.
pub const RESTORED_NOT_STARTED_DETAIL: &str = "not started: the desk was restored from a backup, \
     so this click may be stale; check the host again and click again";

/// The same, when the state directory was moved rather than restored.
pub const ADOPTED_NOT_STARTED_DETAIL: &str = "not started: the state directory was adopted, \
     so this click may be stale; check the host again and click again";

/// The detail of an item expired before it was taken up, as
/// [`Store::claim_run`] records it.
pub const EXPIRED_DETAIL: &str = "not started within 6 hours of the click";

/// The outcome of a clicked item the owner's **Stop batch** cancelled
/// before it was taken up (owner decision 47).
pub const STOPPED_NOT_STARTED: &str = "stopped_not_started";

/// Its detail.
pub const STOPPED_NOT_STARTED_DETAIL: &str =
    "not started: the owner stopped the batch before this item started; nothing ran";

/// What [`Store::stop_click_batch`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClickBatchStop {
    /// Runs that got the owner's Stop (*claimed* or *running*, not yet
    /// stopped): the state machine meets it as it meets one item's Stop.
    pub stopped: Vec<String>,
    /// Items not yet taken up, ended [`STOPPED_NOT_STARTED`].
    pub cancelled: Vec<String>,
    /// Items not yet taken up whose 6 hours had already passed, ended
    /// *expired, not started* instead.
    pub expired: Vec<String>,
}

impl ClickBatchStop {
    /// Whether the Stop stopped or cancelled anything.
    pub fn did_something(&self) -> bool {
        !self.stopped.is_empty() || !self.cancelled.is_empty()
    }
}

/// The detail of a *claimed* run a desk restart left to resume (owner
/// decision 46): only the read-only pre-start checks had run.
pub const RESUMES_DETAIL: &str = "the desk restarted before this item began; nothing that \
     changes the host had run, so it is taken up again through the pre-start checks";

/// A clicked item not yet taken up: no run, or a *claimed* run a desk
/// restart left to resume (owner decision 46).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingClick {
    pub batch_id: String,
    pub item_id: String,
    pub host_id: String,
    pub account: String,
    /// The claimed run that resumes, if any.
    pub run_id: Option<String>,
}

impl PendingClick {
    /// The machine's lock its run would claim (PLAN Task 33 Batch 2;
    /// DESIGN 15.2.5).
    pub fn lock_key(&self) -> String {
        ud_core::machine::machine_lock_key(&self.host_id)
    }
}

/// The clicked items not yet taken up (no run, or a claimed run that
/// resumes: [`crate::runs::resumable_in`]'s rule), in `batch_id` or in
/// every batch, oldest click first, then in the snapshot's order.
pub(crate) fn pending_clicks_in(
    conn: &rusqlite::Connection,
    batch_id: Option<&str>,
) -> Result<Vec<PendingClick>, StoreError> {
    let mut st = conn.prepare(
        "SELECT i.batch_id, i.item_id, i.host_id, i.account, r.run_id FROM click_items i
         JOIN click_batches b ON b.batch_id = i.batch_id
         LEFT JOIN item_runs r ON r.batch_id = i.batch_id AND r.item_id = i.item_id
         WHERE (?1 IS NULL OR i.batch_id = ?1)
           AND (r.run_id IS NULL
                OR (r.state = 'claimed' AND NOT EXISTS (
                    SELECT 1 FROM resource_holds h
                    WHERE h.batch_id = i.batch_id AND h.item_id = i.item_id
                      AND h.state IN ('held', 'quarantined'))))
         ORDER BY b.created_at, b.batch_id, i.ordinal",
    )?;
    let rows = st
        .query_map([batch_id], |r| {
            Ok(PendingClick {
                batch_id: r.get(0)?,
                item_id: r.get(1)?,
                host_id: r.get(2)?,
                account: r.get(3)?,
                run_id: r.get(4)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Records `p` as ended with `outcome`, claiming nothing (no hold): its
/// claimed run that resumes is ended, or a run `run_id` is recorded. The
/// id of the run stored ended (review P218-C3).
fn end_unclaimed_in(
    tx: &Transaction<'_>,
    p: &PendingClick,
    run_id: &str,
    outcome: &str,
    detail: &str,
    at: DateTime<Utc>,
) -> Result<String, StoreError> {
    if let Some(existing) = &p.run_id {
        let n = tx.execute(
            "UPDATE item_runs SET state = 'ended', outcome = ?2, detail = ?3, ended_at = ?4
             WHERE run_id = ?1 AND state = 'claimed'",
            params![existing, outcome, detail, ts(at)],
        )?;
        if n != 1 {
            return Err(StoreError::Corrupt(format!(
                "the resuming run {existing} is not claimed"
            )));
        }
        event(tx, &p.batch_id, &p.item_id, outcome, detail, at)?;
        return Ok(existing.clone());
    }
    tx.execute(
        "INSERT INTO item_runs(run_id, batch_id, item_id, lock_key, resources_json, state,
             outcome, detail, claimed_at, ended_at)
         VALUES (?1, ?2, ?3, ?4, '[]', ?5, ?6, ?7, ?8, ?8)",
        params![
            run_id,
            p.batch_id,
            p.item_id,
            p.lock_key(),
            RUN_ENDED,
            outcome,
            detail,
            ts(at)
        ],
    )?;
    event(tx, &p.batch_id, &p.item_id, outcome, detail, at)?;
    Ok(run_id.to_owned())
}

/// Every pending item of `pending` whose click is 6 hours old at `now`
/// ends *expired, not started*; the others are returned.
fn expire_in(
    tx: &Transaction<'_>,
    pending: Vec<PendingClick>,
    now: DateTime<Utc>,
    expired_out: &mut Vec<PendingClick>,
) -> Result<Vec<PendingClick>, StoreError> {
    let mut left = Vec::new();
    for p in pending {
        if expired(click_time(tx, &p.batch_id)?, now) {
            end_unclaimed_in(
                tx,
                &p,
                &crate::random_hex(16)?,
                EXPIRED_NOT_STARTED,
                EXPIRED_DETAIL,
                now,
            )?;
            expired_out.push(p);
        } else {
            left.push(p);
        }
    }
    Ok(left)
}

/// One row of a run's record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunStep {
    pub run_id: String,
    pub seq: i64,
    pub kind: String,
    pub detail_json: String,
    pub at: DateTime<Utc>,
}

/// How [`Store::conclude_run`] left a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunConclusion {
    /// Ended with the outcome asked for, its report row written.
    Ended,
    /// Not ended: the owner's Stop is stored on the run (review P205-C3).
    /// Nothing was written; the caller takes the stopped path.
    Stopped,
    /// Not ended: the run is not *running*, or a command of it still runs.
    NotEnded,
}

/// A run [`Store::recover_interrupted_runs`] or an adoption found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterruptedRun {
    pub run_id: String,
    pub batch_id: String,
    pub item_id: String,
    /// The state it was found in: *claimed* (ended *not started*, nothing
    /// having run but the read-only pre-start checks) or *running* (now
    /// *uncertain*, its lock quarantined); for an adoption also *pending*,
    /// a clicked item with no run, now ended *not started* (its lock
    /// quarantined by the adoption; review P216-C1).
    pub was: String,
    /// A *claimed* run the recovery left to resume (owner decision 46):
    /// not ended, its lock released, taken up again by the dispatch.
    pub resumes: bool,
}

fn step_in(
    tx: &Transaction<'_>,
    run_id: &str,
    kind: &str,
    detail_json: &str,
    at: DateTime<Utc>,
) -> Result<i64, StoreError> {
    let seq: i64 = tx.query_row(
        "SELECT COALESCE(MAX(seq), 0) + 1 FROM run_steps WHERE run_id = ?1",
        [run_id],
        |r| r.get(0),
    )?;
    tx.execute(
        "INSERT INTO run_steps(run_id, seq, kind, detail_json, at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![run_id, seq, kind, detail_json, ts(at)],
    )?;
    Ok(seq)
}

/// Every running command of `run_id` and the run itself become
/// *uncertain*, its holds quarantined, with `reason` (5.7).
/// Makes `run` *uncertain*, its lock quarantined, with an `interrupted`
/// row. With `commands`, its running commands become uncertain too (an
/// adoption: the desk that admitted them is another installation's); without,
/// they stay *running* in the ledger for the followers the desk restarts
/// (PLAN Task 28 Part C2), each from its stored bound.
fn interrupt_in(
    tx: &Transaction<'_>,
    run: &crate::RunRow,
    reason: &str,
    at: DateTime<Utc>,
    commands: bool,
) -> Result<(), StoreError> {
    // Review P234-C4: an item resting on the account's evidence says so.
    let reason = &labelled_in(tx, &run.run_id, reason)?;
    if commands {
        let detail = serde_json::json!({ "uncertain": reason }).to_string();
        tx.execute(
            "UPDATE run_commands SET state = 'uncertain', finished_at = ?2, result_json = ?3
             WHERE run_id = ?1 AND state = ?4",
            params![run.run_id, ts(at), detail, CMD_RUNNING],
        )?;
    }
    step_in(
        tx,
        &run.run_id,
        STEP_INTERRUPTED,
        &serde_json::json!({ "reason": reason }).to_string(),
        at,
    )?;
    tx.execute(
        "UPDATE item_runs SET state = 'uncertain', detail = ?2 WHERE run_id = ?1",
        params![run.run_id, reason],
    )?;
    quarantine(tx, &run.batch_id, &run.item_id, reason)?;
    event(tx, &run.batch_id, &run.item_id, "uncertain", reason, at)
}

/// The runs in `states`.
fn runs_in_state(tx: &Transaction<'_>, states: &[&str]) -> Result<Vec<crate::RunRow>, StoreError> {
    let mut ids = Vec::new();
    {
        let mut st = tx
            .prepare("SELECT run_id FROM item_runs WHERE state = ?1 ORDER BY claimed_at, run_id")?;
        for s in states {
            let found: Vec<String> = st.query_map([s], |r| r.get(0))?.collect::<Result<_, _>>()?;
            ids.extend(found);
        }
    }
    let mut runs = Vec::new();
    for id in ids {
        if let Some(r) = run_in(tx, &id)? {
            runs.push(r);
        }
    }
    Ok(runs)
}

/// Inside an adoption's transaction (5.7, called by [`Store::adopt`]): a
/// *claimed* run ends *not started* (its hold stays held, and the adoption
/// then quarantines it as it does every held resource); a *running* run,
/// and each of its running commands, becomes *uncertain*, its holds
/// quarantined. A clicked item with no run ends *not started* with
/// [`RESTORED_NOT_STARTED_DETAIL`] (or [`ADOPTED_NOT_STARTED_DETAIL`]
/// unless `restored`), so the dispatch never takes it up from the adopted
/// state (review P216-C1); the adoption quarantines its lock
/// (`adopt.rs`'s targets). Every command still *running*, whatever its
/// run's state (an uncertain run's included), becomes uncertain, so no
/// follower is restarted from adopted state (review P216-C2). Nothing
/// replays.
pub(crate) fn adopt_runs(
    tx: &Transaction<'_>,
    at: DateTime<Utc>,
    restored: bool,
) -> Result<Vec<InterruptedRun>, StoreError> {
    let mut found = Vec::new();
    for run in runs_in_state(tx, &[RUN_CLAIMED, RUN_RUNNING])? {
        if run.state == RUN_CLAIMED {
            let detail = "the state directory was adopted before this item started";
            tx.execute(
                "UPDATE item_runs SET state = 'ended', outcome = ?2, detail = ?3, ended_at = ?4
                 WHERE run_id = ?1 AND state = 'claimed'",
                params![run.run_id, INTERRUPTED_NOT_STARTED, detail, ts(at)],
            )?;
            event(
                tx,
                &run.batch_id,
                &run.item_id,
                INTERRUPTED_NOT_STARTED,
                detail,
                at,
            )?;
        } else {
            interrupt_in(tx, &run, ADOPTED_REASON, at, true)?;
        }
        found.push(InterruptedRun {
            run_id: run.run_id,
            batch_id: run.batch_id,
            item_id: run.item_id,
            was: run.state,
            resumes: false,
        });
    }
    let detail = if restored {
        RESTORED_NOT_STARTED_DETAIL
    } else {
        ADOPTED_NOT_STARTED_DETAIL
    };
    for p in pending_clicks_in(tx, None)? {
        let run_id = crate::random_hex(16)?;
        end_unclaimed_in(tx, &p, &run_id, INTERRUPTED_NOT_STARTED, detail, at)?;
        found.push(InterruptedRun {
            run_id,
            batch_id: p.batch_id,
            item_id: p.item_id,
            was: "pending".into(),
            resumes: false,
        });
    }
    let reason = serde_json::json!({ "uncertain": ADOPTED_COMMAND_REASON }).to_string();
    tx.execute(
        "UPDATE run_commands SET state = 'uncertain', finished_at = ?1, result_json = ?2
         WHERE state = ?3",
        params![ts(at), reason, CMD_RUNNING],
    )?;
    Ok(found)
}

impl Store {
    /// Appends one row to a run's record, numbered after the last. Refused
    /// by the schema unless the run is *running* or *uncertain*.
    pub fn record_run_step(
        &self,
        run_id: &str,
        kind: &str,
        detail_json: &str,
        at: DateTime<Utc>,
    ) -> Result<i64, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let seq = step_in(&tx, run_id, kind, detail_json, at)?;
        tx.commit()?;
        Ok(seq)
    }

    /// A run's record, in order.
    pub fn run_steps(&self, run_id: &str) -> Result<Vec<RunStep>, StoreError> {
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT run_id, seq, kind, detail_json, at FROM run_steps WHERE run_id = ?1
             ORDER BY seq",
        )?;
        let rows: Vec<(String, i64, String, String, String)> = st
            .query_map([run_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect::<Result<_, _>>()?;
        rows.into_iter()
            .map(|(run_id, seq, kind, detail_json, at)| {
                Ok(RunStep {
                    run_id,
                    seq,
                    kind,
                    detail_json,
                    at: parse_ts(&at)?,
                })
            })
            .collect()
    }

    /// The run's covered set as last recorded (the detail of its latest
    /// [`STEP_COVERED`] row), if any.
    pub fn run_covered(&self, run_id: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn()
            .query_row(
                "SELECT detail_json FROM run_steps WHERE run_id = ?1 AND kind = ?2
                 ORDER BY seq DESC LIMIT 1",
                params![run_id, STEP_COVERED],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// The packages run `run_id` recorded removed (its *after* inventory
    /// steps' `removed`), sorted, and those of them its backup's last
    /// recorded coverage does not hold.
    pub fn run_removals(&self, run_id: &str) -> Result<(Vec<String>, Vec<String>), StoreError> {
        removals_in(&self.conn(), run_id)
    }

    /// What a Restore of run `run_id` cannot bring back
    /// ([`Store::run_removals`]), as every end of one says it.
    pub fn coverage_note(&self, run_id: &str) -> Result<Option<String>, StoreError> {
        coverage_note_in(&self.conn(), run_id)
    }

    /// Moves a *running* run's command budget to `minutes` from now (read
    /// inside the transaction), never back: the budget becomes the later of
    /// the two. The new budget, or `None` if the run is not running.
    pub fn extend_run_budget(
        &self,
        run_id: &str,
        minutes: i64,
        clock: &dyn ud_core::clock::Clock,
    ) -> Result<Option<DateTime<Utc>>, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let now = clock.now_utc();
        let Some(run) = run_in(&tx, run_id)? else {
            return Ok(None);
        };
        if run.state != RUN_RUNNING {
            return Ok(None);
        }
        let wanted = now + Duration::minutes(minutes);
        let until = run.budget_until.map_or(wanted, |b| b.max(wanted));
        tx.execute(
            "UPDATE item_runs SET budget_until = ?2 WHERE run_id = ?1 AND state = 'running'",
            params![run_id, ts(until)],
        )?;
        tx.commit()?;
        Ok(Some(until))
    }

    /// Ends a *running* run with `outcome` and its report (14.5 step 7),
    /// in one transaction with the stored Stop (review P205-C3): the
    /// report row (`report_json`, kind [`STEP_REPORT`]) is written, the
    /// run ended, and its holds released or, when `quarantine`, kept
    /// quarantined with a new generation each and `detail` as the reason.
    /// When `yield_to_stop` and the owner's Stop is stored on the run,
    /// nothing is written and the answer is [`RunConclusion::Stopped`], so
    /// a Stop accepted before this commit is never ended as anything but
    /// stopped. [`RunConclusion::NotEnded`] when the run is not *running*
    /// or a command of it still runs.
    #[allow(clippy::too_many_arguments)]
    pub fn conclude_run(
        &self,
        run_id: &str,
        outcome: &str,
        detail: &str,
        report_json: &str,
        quarantine_holds: bool,
        yield_to_stop: bool,
        at: DateTime<Utc>,
    ) -> Result<RunConclusion, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let Some(run) = run_in(&tx, run_id)? else {
            return Ok(RunConclusion::NotEnded);
        };
        let busy: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM run_commands WHERE run_id = ?1 AND state = 'running')",
            [run_id],
            |r| r.get(0),
        )?;
        if busy || run.state != RUN_RUNNING {
            return Ok(RunConclusion::NotEnded);
        }
        if yield_to_stop && run.stop_requested_at.is_some() {
            return Ok(RunConclusion::Stopped);
        }
        step_in(&tx, run_id, STEP_REPORT, report_json, at)?;
        if quarantine_holds {
            quarantine(&tx, &run.batch_id, &run.item_id, detail)?;
            tx.execute(
                "UPDATE item_runs SET state = 'ended', outcome = ?2, detail = ?3, ended_at = ?4
                 WHERE run_id = ?1 AND state = 'running'",
                params![run_id, outcome, detail, ts(at)],
            )?;
            event(&tx, &run.batch_id, &run.item_id, outcome, detail, at)?;
        } else {
            end_in(&tx, &run, outcome, detail, at)?;
        }
        tx.commit()?;
        Ok(RunConclusion::Ended)
    }

    /// Records a clicked item that will not be taken up as ended with
    /// `outcome`, claiming nothing (14.5 step 6: the host's remaining items
    /// after a failed restore). The id of the run stored ended: `run_id`,
    /// or the item's own *claimed* run that would have resumed (owner
    /// decision 46), which is ended instead (review P218-C3). `None` if the
    /// item already has a run.
    pub fn skip_item(
        &self,
        batch_id: &str,
        item_id: &str,
        run_id: &str,
        outcome: &str,
        detail: &str,
        at: DateTime<Utc>,
    ) -> Result<Option<String>, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let known: Option<(String, String)> = tx
            .query_row(
                "SELECT host_id, account FROM click_items WHERE batch_id = ?1 AND item_id = ?2",
                params![batch_id, item_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((host_id, account)) = known else {
            return Err(StoreError::Invalid(format!(
                "no clicked item {item_id:?} in batch {batch_id:?}"
            )));
        };
        let existing: Option<String> = tx
            .query_row(
                "SELECT run_id FROM item_runs WHERE batch_id = ?1 AND item_id = ?2",
                params![batch_id, item_id],
                |r| r.get(0),
            )
            .optional()?;
        // A claimed run that resumes (owner decision 46) is not yet taken
        // up: it ends here instead.
        if let Some(id) = &existing {
            let run = run_in(&tx, id)?
                .ok_or_else(|| StoreError::Corrupt(format!("run {id} vanished")))?;
            if !resumable_in(&tx, &run)? {
                return Ok(None);
            }
        }
        let p = PendingClick {
            batch_id: batch_id.to_owned(),
            item_id: item_id.to_owned(),
            host_id,
            account,
            run_id: existing,
        };
        let ended = end_unclaimed_in(&tx, &p, run_id, outcome, detail, at)?;
        tx.commit()?;
        Ok(Some(ended))
    }

    /// Every clicked item not yet taken up (no run) whose click is 6 hours
    /// old ends *expired, not started*, claiming nothing, in one
    /// transaction with the clock read inside it (review P216-C3): expiry
    /// does not wait for something to run the item, so it holds when Pi,
    /// its key or the checks are missing. The dispatch calls it on each
    /// pass, before it builds Pi or any transport, and the desk at start.
    /// The items it ended, as `(batch, item)`.
    pub fn expire_pending_clicks(
        &self,
        clock: &dyn ud_core::clock::Clock,
    ) -> Result<Vec<(String, String)>, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let now = clock.now_utc();
        let mut ended = Vec::new();
        expire_in(&tx, pending_clicks_in(&tx, None)?, now, &mut ended)?;
        tx.commit()?;
        Ok(ended.into_iter().map(|p| (p.batch_id, p.item_id)).collect())
    }

    /// The owner's **Stop batch** (owner decision 47), in one transaction
    /// with the clock read inside it: every run of the batch that is
    /// *claimed* or *running* and not yet stopped gets the owner's Stop
    /// exactly as [`Store::request_run_stop`] stores it (the same helper,
    /// with `grace`), and every item not yet taken up ends
    /// [`STOPPED_NOT_STARTED`], claiming nothing, so the dispatch never
    /// takes it up (one whose 6 hours have passed ends *expired, not
    /// started* instead). Serialized with [`Store::claim_run`] by the write
    /// lock: an item claimed first is stopped as a run (the state machine
    /// meets the Stop before anything changes the host, or the pre-start
    /// checks end it), and an item not claimed first is cancelled, its
    /// claim then finding a run; never both, never neither. `None` if the
    /// batch is not a click batch. Nothing to stop or cancel is not an
    /// error: [`ClickBatchStop::did_something`] says so.
    pub fn stop_click_batch(
        &self,
        batch_id: &str,
        clock: &dyn ud_core::clock::Clock,
        grace: Duration,
    ) -> Result<Option<ClickBatchStop>, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let known: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM click_batches WHERE batch_id = ?1)",
            [batch_id],
            |r| r.get(0),
        )?;
        if !known {
            return Ok(None);
        }
        let now = clock.now_utc();
        let mut out = ClickBatchStop::default();
        let live: Vec<String> = {
            // A claimed run that resumes is not taken up: it is cancelled
            // below with the items that have no run.
            let mut st = tx.prepare(
                "SELECT r.run_id FROM item_runs r WHERE r.batch_id = ?1
                     AND r.state IN ('claimed', 'running') AND r.stop_requested_at IS NULL
                     AND NOT (r.state = 'claimed' AND NOT EXISTS (
                         SELECT 1 FROM resource_holds h
                         WHERE h.batch_id = r.batch_id AND h.item_id = r.item_id
                           AND h.state IN ('held', 'quarantined')))
                 ORDER BY r.claimed_at, r.run_id",
            )?;
            st.query_map([batch_id], |r| r.get(0))?
                .collect::<Result<_, _>>()?
        };
        for run_id in live {
            if stop_in(&tx, &run_id, now, grace)? {
                out.stopped.push(run_id);
            }
        }
        let mut expired_items = Vec::new();
        let left = expire_in(
            &tx,
            pending_clicks_in(&tx, Some(batch_id))?,
            now,
            &mut expired_items,
        )?;
        out.expired = expired_items.into_iter().map(|p| p.item_id).collect();
        for p in left {
            end_unclaimed_in(
                &tx,
                &p,
                &crate::random_hex(16)?,
                STOPPED_NOT_STARTED,
                STOPPED_NOT_STARTED_DETAIL,
                now,
            )?;
            out.cancelled.push(p.item_id);
        }
        tx.commit()?;
        Ok(Some(out))
    }

    /// At the desk's start, before any run is taken up (5.7: an interrupted
    /// run needs a decision, and nothing replays on its own), in one
    /// transaction: a *claimed* run resumes (owner decision 46; a
    /// **designer's call (coordinator)**): only the read-only pre-start
    /// checks can have run, and the ledger holds no command of it, so its
    /// lock is released and it stays *claimed*, never moved back, for the
    /// dispatch to claim again under its own id ([`RunClaim::Resumed`],
    /// `crate::RunClaim`) through the pre-start checks, within its 6
    /// hours; one with a stored Stop, or (never, as admission refuses a
    /// claimed run) a ledger command, ends *not started* instead, its lock
    /// released. A *running* run
    /// becomes *uncertain*, its lock quarantined with a new generation.
    /// Its commands still *running* stay so in the ledger (PLAN Task 28
    /// Part C2): the desk then restarts a follower for each
    /// ([`Store::running_commands`]), from its stored bound, or makes it
    /// uncertain where it cannot, so no command is left unwatched and no
    /// bound is extended. Must not be called while this desk runs an item.
    pub fn recover_interrupted_runs(
        &self,
        at: DateTime<Utc>,
    ) -> Result<Vec<InterruptedRun>, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut found = Vec::new();
        for run in runs_in_state(&tx, &[RUN_CLAIMED, RUN_RUNNING])? {
            let mut resumes = false;
            if run.state == RUN_CLAIMED {
                if resumable_in(&tx, &run)? {
                    // An earlier start already left it to resume.
                    continue;
                }
                // Admission refuses a claimed run, so the ledger holds
                // none of its commands; checked all the same.
                let commands: bool = tx.query_row(
                    "SELECT EXISTS (SELECT 1 FROM run_commands WHERE run_id = ?1)",
                    [&run.run_id],
                    |r| r.get(0),
                )?;
                if commands || run.stop_requested_at.is_some() {
                    end_in(
                        &tx,
                        &run,
                        INTERRUPTED_NOT_STARTED,
                        "the desk stopped before this item started; nothing ran",
                        at,
                    )?;
                } else {
                    release(&tx, &run, at)?;
                    event(
                        &tx,
                        &run.batch_id,
                        &run.item_id,
                        "resumes",
                        RESUMES_DETAIL,
                        at,
                    )?;
                    resumes = true;
                }
            } else {
                interrupt_in(&tx, &run, INTERRUPTED_REASON, at, false)?;
            }
            found.push(InterruptedRun {
                run_id: run.run_id,
                batch_id: run.batch_id,
                item_id: run.item_id,
                was: run.state,
                resumes,
            });
        }
        tx.commit()?;
        Ok(found)
    }

    /// Every command the ledger holds *running*, in any run, oldest first:
    /// at the desk's start, after [`Store::recover_interrupted_runs`], those
    /// a desk that stopped left without a follower (PLAN Task 28 Part C2).
    /// Found by the command's state, not the run's, so a command whose run
    /// an earlier start already made uncertain is found again.
    pub fn running_commands(&self) -> Result<Vec<crate::CommandRow>, StoreError> {
        let ids: Vec<String> = {
            let conn = self.conn();
            let mut st = conn.prepare(
                "SELECT command_id FROM run_commands WHERE state = ?1 ORDER BY admitted_at, \
                 command_id",
            )?;
            st.query_map([CMD_RUNNING], |r| r.get(0))?
                .collect::<Result<_, _>>()?
        };
        let mut out = Vec::new();
        for id in ids {
            if let Some(c) = self.command(&id)? {
                out.push(c);
            }
        }
        Ok(out)
    }

    /// Click batches with an item not yet taken up (no run, or a claimed
    /// run that resumes), oldest first (PLAN Task 28 Part C2): what the
    /// desk's dispatch takes up.
    pub fn pending_click_batches(&self) -> Result<Vec<String>, StoreError> {
        let mut ids: Vec<String> = Vec::new();
        for p in pending_clicks_in(&self.conn(), None)? {
            if !ids.contains(&p.batch_id) {
                ids.push(p.batch_id);
            }
        }
        Ok(ids)
    }

    /// Whether `run_id` is a *claimed* run a desk restart left to resume
    /// (owner decision 46): the dispatch takes it up again, and the batch
    /// page shows it pending.
    pub fn run_resumes(&self, run_id: &str) -> Result<bool, StoreError> {
        let conn = self.conn();
        match run_in(&conn, run_id)? {
            Some(r) => resumable_in(&conn, &r),
            None => Ok(false),
        }
    }

    /// Whether `run_id` is *uncertain* (a convenience for the state
    /// machine, which reads the run's state, never a command's answer
    /// alone).
    pub fn run_is_uncertain(&self, run_id: &str) -> Result<bool, StoreError> {
        Ok(self.run(run_id)?.is_some_and(|r| r.state == RUN_UNCERTAIN))
    }

    /// Adds `note` to an *uncertain* run's detail, once (PLAN Task 28
    /// review P233's note: the label of a result resting on the account's
    /// own evidence, owner decision 49). Nothing else of the run changes;
    /// `false` if it is not uncertain or already says it.
    pub fn note_uncertain_run(&self, run_id: &str, note: &str) -> Result<bool, StoreError> {
        let n = self.conn().execute(
            "UPDATE item_runs SET detail = coalesce(detail, '') || ' (' || ?2 || ')'
             WHERE run_id = ?1 AND state = 'uncertain'
               AND instr(coalesce(detail, ''), ?2) = 0",
            rusqlite::params![run_id, note],
        )?;
        Ok(n == 1)
    }
}
