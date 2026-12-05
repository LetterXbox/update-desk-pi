//! The owner's recovery decision on a quarantined run (PLAN Task 33 Batch
//! 2; DESIGN 15.2.5 *Recovery takes over the lock*, 15.2.8 step 7, and the
//! coordinator's ruling on Batch 2's design gap).
//!
//! One immediate transaction takes the lock over from the quarantined
//! operation ([`Store::take_over`]): the hold is still quarantined at the
//! generation the page showed, no signed request of the run may still start
//! or run, and the latest advisory is not *busy* (the lift's own
//! preconditions). Then:
//! - **Restore**: the quarantined hold is released and a held one on the
//!   same resource inserted in the same transaction, so the host is never
//!   free; the lock's epoch rises; and the run itself is reopened (ended or
//!   uncertain, back to *running*) for recovery `n`, so its restore reads
//!   the backup it took under its own id (the wrapper's binding stays) and
//!   its calls go into its own ledger, their ids carrying `n`. The run then
//!   ends as any run does: restored and confirmed releases the lock; a
//!   failed restore quarantines it again; Stop and uncertainty as ever.
//! - **Accept the host as it is**: the hold is released with the owner's
//!   attestation (a lift claim), and an uncertain run ends *accepted as it
//!   is*. An ended run keeps its outcome.

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};

use crate::exec::{LiftError, event};
use crate::{Store, StoreError, ts};

/// What the owner decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryKind {
    Restore,
    Accept,
}

impl RecoveryKind {
    fn as_str(self) -> &'static str {
        match self {
            RecoveryKind::Restore => "restore",
            RecoveryKind::Accept => "accept",
        }
    }
}

/// The attestation an Accept records (the owner confirms it on the page).
pub const ACCEPT_ATTESTATION: &str =
    "I accept the host as it is: nothing this run started is still running, and I keep its state";

/// The attestation a Restore records: the lift's own precondition.
pub const RESTORE_ATTESTATION: &str =
    "I have checked that the earlier installer has finished; restore the run's backup";

/// The outcome of an uncertain run the owner accepted.
pub const ACCEPTED_AS_IS: &str = "accepted_as_is";

/// A reopened run's command budget (**designer's call**; the restore
/// extends it as each of its steps needs).
const RECOVERY_BUDGET_MINUTES: i64 = 30;

/// What a takeover did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TakenOver {
    /// The run `run_id` is reopened for recovery `recovery`: the caller
    /// drives its restore.
    Restore { run_id: String, recovery: i64 },
    /// The lock is released.
    Accepted { run_id: String },
}

/// One recovery of a run, as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recovery {
    pub run_id: String,
    pub recovery: i64,
    pub kind: String,
    pub prior_outcome: Option<String>,
    pub outcome: Option<String>,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
}

impl Store {
    /// Why the Restore of run `run_id` is not offered, or `None` when it is
    /// (DESIGN 2.1 item 1): the one decision the hold's control, its
    /// acceptance and the row's offer read. A run with terminal evidence,
    /// or no recorded backup, has none; an account item's needs a kind
    /// whose restore is built and its paths kept on the desk.
    pub fn restore_refusal(&self, run_id: &str) -> Result<Option<String>, StoreError> {
        let conn = self.conn();
        if let Some(why) = terminal_evidence_in(&conn, run_id)? {
            return Ok(Some(format!(
                "Restore is not offered: {why}; only Accept the host as it is"
            )));
        }
        let covered: Option<String> = conn
            .query_row(
                "SELECT detail_json FROM run_steps WHERE run_id = ?1 AND kind = ?2
                 ORDER BY seq DESC LIMIT 1",
                params![run_id, crate::STEP_COVERED],
                |r| r.get(0),
            )
            .optional()?;
        if covered.is_none_or(|c| c.trim() == "null") {
            return Ok(Some("the run recorded no backup to restore".into()));
        }
        backup_restore_refusal_in(&conn, run_id)
    }

    /// [`archives_unrecorded`] of run `run_id` of the item `item_key`, if
    /// its backup records no architecture.
    pub fn archives_refusal(
        &self,
        run_id: &str,
        item_key: &str,
    ) -> Result<Option<String>, StoreError> {
        let covered = covered_json_in(&self.conn(), run_id)?;
        Ok(archives_refusal(covered.as_ref(), item_key, run_id))
    }

    /// The owner's recovery decision on quarantined hold `hold_id`, as
    /// the page showed it at `generation` (see the module's comment).
    pub fn take_over(
        &self,
        hold_id: i64,
        generation: i64,
        kind: RecoveryKind,
        at: DateTime<Utc>,
    ) -> Result<TakenOver, LiftError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let (batch_id, item_id) = crate::exec::quarantined_gen(&tx, hold_id, generation)?;
        let resource: String = tx.query_row(
            "SELECT resource FROM resource_holds WHERE hold_id = ?1",
            [hold_id],
            |r| r.get(0),
        )?;
        let run_id: Option<String> = tx
            .query_row(
                "SELECT run_id FROM item_runs WHERE batch_id = ?1 AND item_id = ?2",
                params![batch_id, item_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(run_id) = run_id else {
            return Err(LiftError::NotRecoverable(
                "the quarantined item has no run of the desk's own".into(),
            ));
        };
        let run = crate::runs::run_in(&tx, &run_id)?
            .ok_or_else(|| StoreError::Corrupt(format!("run {run_id} vanished")))?;
        if !matches!(run.state.as_str(), crate::RUN_ENDED | crate::RUN_UNCERTAIN) {
            return Err(LiftError::NotRecoverable(format!(
                "the run is {}; only an ended or uncertain run is recovered",
                run.state
            )));
        }
        let outstanding = crate::runs::item_outstanding_in(&tx, &batch_id, &item_id)?;
        if !outstanding.is_empty() {
            return Err(LiftError::OutstandingRequests {
                ids: outstanding.into_iter().map(|o| o.command_id).collect(),
            });
        }
        let latest: Option<(i64, String)> = tx
            .query_row(
                "SELECT seq, outcome FROM quiescence_checks
                 WHERE hold_id = ?1 AND quarantine_gen = ?2 ORDER BY seq DESC LIMIT 1",
                params![hold_id, generation],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if latest.as_ref().is_some_and(|(_, o)| o == "busy") {
            return Err(LiftError::LatestAdvisoryBusy);
        }
        if kind == RecoveryKind::Restore {
            // Review P330-1: terminal mismatch evidence bars Restore at
            // admission; Accept only.
            if let Some(why) = terminal_evidence_in(&tx, &run_id)? {
                return Err(LiftError::NotRecoverable(format!(
                    "Restore is not offered: {why}; only Accept the host as it is"
                )));
            }
            let covered: Option<String> = tx
                .query_row(
                    "SELECT detail_json FROM run_steps WHERE run_id = ?1 AND kind = ?2
                     ORDER BY seq DESC LIMIT 1",
                    params![run_id, crate::STEP_COVERED],
                    |r| r.get(0),
                )
                .optional()?;
            if covered.is_none_or(|c| c.trim() == "null") {
                return Err(LiftError::NotRecoverable(
                    "the run recorded no backup to restore".into(),
                ));
            }
            if let Some(why) = backup_restore_refusal_in(&tx, &run_id)? {
                return Err(LiftError::NotRecoverable(why));
            }
        }
        let recovery: i64 = tx.query_row(
            "SELECT coalesce(max(recovery), 0) + 1 FROM run_recoveries WHERE run_id = ?1",
            [&run_id],
            |r| r.get(0),
        )?;
        let attestation = match kind {
            RecoveryKind::Restore => RESTORE_ATTESTATION,
            RecoveryKind::Accept => ACCEPT_ATTESTATION,
        };
        tx.execute(
            "INSERT INTO lift_claims(hold_id, quarantine_gen, advisory_seq, attestation, at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                hold_id,
                generation,
                latest.as_ref().map(|(s, _)| *s),
                attestation,
                ts(at)
            ],
        )?;
        tx.execute(
            "INSERT INTO run_recoveries(run_id, recovery, kind, hold_id, quarantine_gen,
                 prior_state, prior_outcome, prior_detail, prior_ended_at, prior_stop_at,
                 started_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                run_id,
                recovery,
                kind.as_str(),
                hold_id,
                generation,
                run.state,
                run.outcome,
                run.detail,
                run.ended_at.map(ts),
                run.stop_requested_at.map(ts),
                ts(at)
            ],
        )?;
        // The takeover: the quarantined hold released, in the same
        // transaction as what follows it.
        tx.execute(
            "UPDATE resource_holds SET state = 'released', released_at = ?2
             WHERE hold_id = ?1 AND state = 'quarantined'",
            params![hold_id, ts(at)],
        )?;
        let host_id: String = tx.query_row(
            "SELECT host_id FROM click_items WHERE batch_id = ?1 AND item_id = ?2",
            params![batch_id, item_id],
            |r| r.get(0),
        )?;
        let lock = ud_core::machine::machine_lock_key(&host_id);
        let taken = match kind {
            RecoveryKind::Restore => {
                tx.execute(
                    "INSERT INTO resource_holds(resource, batch_id, item_id, state, since)
                     VALUES (?1, ?2, ?3, 'held', ?4)",
                    params![resource, batch_id, item_id, ts(at)],
                )?;
                crate::host_lock::raise_epoch(&tx, &lock)?;
                let budget = at + chrono::Duration::minutes(RECOVERY_BUDGET_MINUTES);
                tx.execute(
                    "UPDATE item_runs SET state = 'running', outcome = NULL, detail = NULL,
                         ended_at = NULL, stop_requested_at = NULL, budget_until = ?2
                     WHERE run_id = ?1",
                    params![run_id, ts(budget)],
                )?;
                event(
                    &tx,
                    &batch_id,
                    &item_id,
                    "recovery",
                    &format!(
                        "the owner's Restore (recovery {recovery}): hold {hold_id}, generation \
                         {generation}, taken over; the run is reopened to restore its backup"
                    ),
                    at,
                )?;
                TakenOver::Restore {
                    run_id: run_id.clone(),
                    recovery,
                }
            }
            RecoveryKind::Accept => {
                if run.state == crate::RUN_UNCERTAIN {
                    tx.execute(
                        "UPDATE item_runs SET state = 'ended', outcome = ?2, detail = ?3,
                             ended_at = ?4
                         WHERE run_id = ?1 AND state = 'uncertain'",
                        params![
                            run_id,
                            ACCEPTED_AS_IS,
                            "the owner accepted the host as it is",
                            ts(at)
                        ],
                    )?;
                }
                tx.execute(
                    "UPDATE run_recoveries SET outcome = ?3, detail = ?4, ended_at = ?5
                     WHERE run_id = ?1 AND recovery = ?2 AND ended_at IS NULL",
                    params![
                        run_id,
                        recovery,
                        ACCEPTED_AS_IS,
                        "the owner accepted the host as it is",
                        ts(at)
                    ],
                )?;
                event(
                    &tx,
                    &batch_id,
                    &item_id,
                    "recovery",
                    &format!(
                        "the owner accepted the host as it is (recovery {recovery}): hold \
                         {hold_id}, generation {generation}, released; owner claim: \
                         {ACCEPT_ATTESTATION}"
                    ),
                    at,
                )?;
                TakenOver::Accepted {
                    run_id: run_id.clone(),
                }
            }
        };
        tx.commit()?;
        Ok(taken)
    }

    /// The run's recoveries, oldest first.
    pub fn run_recoveries(&self, run_id: &str) -> Result<Vec<Recovery>, StoreError> {
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT run_id, recovery, kind, prior_outcome, outcome, started_at, ended_at
             FROM run_recoveries WHERE run_id = ?1 ORDER BY recovery",
        )?;
        type Raw = (Recovery, String, Option<String>);
        let rows: Vec<Raw> = st
            .query_map([run_id], |r| {
                Ok((
                    Recovery {
                        run_id: r.get(0)?,
                        recovery: r.get(1)?,
                        kind: r.get(2)?,
                        prior_outcome: r.get(3)?,
                        outcome: r.get(4)?,
                        started_at: DateTime::<Utc>::MIN_UTC,
                        ended_at: None,
                    },
                    r.get(5)?,
                    r.get(6)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        rows.into_iter()
            .map(|(mut rec, s, e)| {
                rec.started_at = crate::parse_ts(&s)?;
                rec.ended_at = e.as_deref().map(crate::parse_ts).transpose()?;
                Ok(rec)
            })
            .collect()
    }

    /// The run's open restore recovery, if it is reopened for one.
    pub fn open_recovery(&self, run_id: &str) -> Result<Option<i64>, StoreError> {
        Ok(self
            .conn()
            .query_row(
                "SELECT recovery FROM run_recoveries
                 WHERE run_id = ?1 AND kind = 'restore' AND ended_at IS NULL",
                [run_id],
                |r| r.get(0),
            )
            .optional()?)
    }
}

/// The attestation a Restore from a *Not working* row records (PLAN Task 33
/// Batch 3; the owner confirms it on the page).
pub const ROW_RESTORE_ATTESTATION: &str = "I want the item put back as it was before its last \
     successful update: restore the backup that update kept";

/// The outcome a Restore from the row needs of the item's last run.
const UPDATED: &str = "updated";

/// The backup marks of item `item_key`'s runs (PLAN Task 33 Batch 3;
/// review P324-C4): each `backup` step of phase `kept`, by the run it
/// marked (its own, or the one its `run` names), whether it was made, and
/// whether the wrapper no longer has that backup (`gone`).
const MARKS: &str = "WITH runs AS (
        SELECT r.run_id, r.state, r.outcome, r.ended_at FROM item_runs r JOIN click_items i
          ON i.batch_id = r.batch_id AND i.item_id = r.item_id WHERE i.item_key = ?1),
    marks AS (
        SELECT coalesce(json_extract(s.detail_json, '$.run'), s.run_id) AS target,
               coalesce(json_extract(s.detail_json, '$.ok'), 0) AS ok,
               coalesce(json_extract(s.detail_json, '$.gone'), 0) AS gone
        FROM run_steps s WHERE s.run_id IN (SELECT run_id FROM runs) AND s.kind = 'backup'
          AND json_extract(s.detail_json, '$.phase') = 'kept')";

/// Whether run `run_id` of item `item_key` has its backup marked kept, by
/// itself or by a later run of the item.
fn kept_in(conn: &rusqlite::Connection, item_key: &str, run_id: &str) -> Result<bool, StoreError> {
    Ok(conn.query_row(
        &format!("{MARKS} SELECT EXISTS (SELECT 1 FROM marks WHERE target = ?2 AND ok = 1)"),
        params![item_key, run_id],
        |q| q.get(0),
    )?)
}

/// PLAN Task 33 Batch 3 (DESIGN 15.2.7, 15.2.8 *Backups kept*): the
/// Restore a *Not working* row offers: the item's last run, which updated
/// it and kept its backup, reopened to restore that backup. `refused` says
/// why it is not offered now; `None` there means it is. Review P324-C2:
/// the offer names exactly what it would act on, and the request must
/// name the same ([`RowOffer`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowRestore {
    /// What a Restore would act on, when the item has an ended run.
    pub offer: Option<RowOffer>,
    /// The version that run installed.
    pub target_version: Option<String>,
    pub refused: Option<String>,
}

/// Review P324-C2: the exact run, backup, machine and item a Restore from
/// the row acts on, as the page showed them; the request names them back.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RowOffer {
    pub run_id: String,
    pub host_id: String,
    pub item_key: String,
    /// The run's backup: its covered set's manifest.
    pub manifest_sha256: String,
}

/// The item's last run, as a Restore from the row needs it.
struct LastRun {
    offer: RowOffer,
    batch_id: String,
    item_id: String,
    target: String,
    enrolment_rev: i64,
}

/// The current card of record `record_id`, on `conn`: its host and its
/// item's key, in the current catalog. `None`: no such card with machine
/// sections.
fn current_item(
    conn: &rusqlite::Connection,
    record_id: &str,
) -> Result<Option<(String, String)>, StoreError> {
    let rev = crate::revisions::current_rev(conn)?;
    Ok(
        crate::revisions::load_sources(conn, rev)?.and_then(|(_, c)| {
            let r = c.record(record_id)?;
            let m = r.machine.as_ref()?;
            Some((r.host.clone(), m.identity(&r.host).key()))
        }),
    )
}

/// Review P330-1: the refusal codes by which the wrapper reported that the
/// host was changed outside the desk, or that what a step did cannot be
/// established. Each leaves the run with no admissible state, whatever
/// verb reported it: the next Restore of the run is refused, Accept only.
/// (`apt_locked`, lock contention, and an exhausted `unit_view_stale` are
/// not among them.)
pub const TERMINAL_REFUSALS: [&str; 4] = [
    "host_changed",
    "lock_not_held",
    "service_job_unsettled",
    "acceptance_unknown",
];

/// Review P330-1: the run's terminal mismatch evidence, if any, as one
/// reason: a root command of any verb refused with one of
/// [`TERMINAL_REFUSALS`] (in the run or any of its recoveries); a baseline
/// the desk read after the verified update found different, or a restore's
/// fresh read after an incomplete operation finding a covered package at
/// neither admissible state; or a ledger row
/// that cannot be read (unavailable evidence is never taken as absent). The
/// one answer the recovery admission, the row's offer, the hold's Restore
/// control and the run's own expectation all read.
pub(crate) fn backup_restore_refusal_in(
    conn: &rusqlite::Connection,
    run_id: &str,
) -> Result<Option<String>, StoreError> {
    use ud_core::machine::UpdateKind;
    let at: Option<(String, String)> = conn
        .query_row(
            "SELECT batch_id, item_id FROM item_runs WHERE run_id = ?1",
            [run_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((batch_id, item_id)) = at else {
        return Ok(Some(
            "Restore is offered only for a clicked item's run".into(),
        ));
    };
    let Some(item) = crate::clicks::read_items(conn, &batch_id)?
        .into_iter()
        .find(|i| i.item_id == item_id)
    else {
        return Ok(Some(
            "Restore is offered only for a clicked item's run".into(),
        ));
    };
    let covered_json = covered_json_in(conn, run_id)?;
    if let Some(why) = archives_refusal(covered_json.as_ref(), &item.item_key, run_id) {
        return Ok(Some(why));
    }
    if item.system.is_some() {
        return Ok(None);
    }
    let dedicated = crate::enrolments::rev_in(conn, &item.host_id, item.enrolment_rev)?
        .is_some_and(|e| {
            e.enrolment
                .accounts
                .iter()
                .any(|a| a.dedicated && a.name == item.account)
        });
    if dedicated {
        return Ok(None);
    }
    let kind = crate::revisions::load_sources(conn, item.catalog_rev)?.and_then(|(_, c)| {
        c.record(&item.record_id)
            .and_then(|r| r.machine.as_ref())
            .map(|m| m.update.kind())
    });
    match kind {
        Some(UpdateKind::Npm | UpdateKind::Pip | UpdateKind::SelfUpdate | UpdateKind::Script) => {}
        Some(k) => {
            return Ok(Some(format!(
                "Restore of an account's {} item is not built",
                k.as_str()
            )));
        }
        None => return Ok(Some("the run's card is not in its catalog revision".into())),
    }
    let desk_side = covered_json.as_ref().is_some_and(|c| {
        c["manifest_sha256"].as_str().is_some_and(|m| !m.is_empty())
            && c["packages"].as_object().is_some_and(|p| p.is_empty())
            && c["paths"].as_array().is_some_and(|p| !p.is_empty())
            && c["compose"].is_null()
    });
    if !desk_side {
        return Ok(Some(
            "the run kept no backup of the account's paths on the desk".into(),
        ));
    }
    let source = covered_json
        .as_ref()
        .and_then(|c| c["source_machine"].as_str().map(str::to_owned));
    let Some(source) = source else {
        return Ok(Some(BACKUP_NO_SOURCE.into()));
    };
    if crate::host_lock::current_machine_in(conn, &item.host_id)?.as_deref() != Some(&source) {
        return Ok(Some(BACKUP_OTHER_SOURCE.into()));
    }
    Ok(None)
}

fn covered_json_in(
    conn: &rusqlite::Connection,
    run_id: &str,
) -> Result<Option<serde_json::Value>, StoreError> {
    let covered: Option<String> = conn
        .query_row(
            "SELECT detail_json FROM run_steps WHERE run_id = ?1 AND kind = ?2
             ORDER BY seq DESC LIMIT 1",
            params![run_id, crate::STEP_COVERED],
            |r| r.get(0),
        )
        .optional()?;
    Ok(covered.and_then(|c| serde_json::from_str(&c).ok()))
}

fn archives_refusal(
    covered: Option<&serde_json::Value>,
    item_key: &str,
    run_id: &str,
) -> Option<String> {
    let covered = covered?;
    let (package, _) = covered["packages"]
        .as_object()?
        .iter()
        .find(|(p, v)| v.is_string() && !covered["architectures"][p.as_str()].is_string())?;
    Some(archives_unrecorded(package, item_key, run_id))
}

/// Why a run's package backup is not restored, and how to go back by hand:
/// its record names no architecture for `package`, as one kept by a build
/// before it was recorded.
pub fn archives_unrecorded(package: &str, item_key: &str, run_id: &str) -> String {
    let key = item_key.rsplit(':').next().unwrap_or(item_key);
    format!(
        "the backup was taken by an earlier build, which did not record the architecture of \
         {package}, so it is not restored. Its archives stay on the host in \
         /var/lib/update-desk/backup/{key}/{run_id}. To go back by hand, read each one with \
         dpkg-deb --field, and install with apt-get install --allow-downgrades the ones you know \
         to be the builds that were installed, reading what apt proposes first. These steps do \
         not confirm that the host is as it was, and they do not undo packages the update added \
         or files it changed"
    )
}

/// Why a per-user account's backup kept on the desk is not restored: its
/// record names no machine it was taken from, as one kept by a build before
/// backups were bound to their machine.
pub const BACKUP_NO_SOURCE: &str = "the backup does not record the machine it was taken from, \
     so it is not restored";

/// Why a per-user account's backup kept on the desk is not restored: the
/// machine it was taken from is not the host's current one (another, or
/// none is current).
pub const BACKUP_OTHER_SOURCE: &str = "the backup was taken from a machine that is not the \
     host's current one, so it is not restored";

pub(crate) fn terminal_evidence_in(
    conn: &rusqlite::Connection,
    run_id: &str,
) -> Result<Option<String>, StoreError> {
    let codes = TERMINAL_REFUSALS
        .iter()
        .map(|c| format!("'{c}'"))
        .collect::<Vec<_>>()
        .join(", ");
    let refused: Option<(String, String)> = conn
        .query_row(
            &format!(
                "SELECT tool_call_id, json_extract(result_json, '$.outcome.refused.code')
                 FROM run_commands
                 WHERE run_id = ?1 AND kind = 'root' AND result_json IS NOT NULL
                   AND json_valid(result_json)
                   AND json_extract(result_json, '$.outcome.refused.code') IN ({codes})
                 ORDER BY seq LIMIT 1"
            ),
            [run_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((call, code)) = refused {
        return Ok(Some(format!(
            "{call} was refused {code}: the host was changed outside the desk, or what the step \
             did is not established"
        )));
    }
    let unreadable: Option<String> = conn
        .query_row(
            "SELECT tool_call_id FROM run_commands
             WHERE run_id = ?1 AND kind = 'root'
               AND ((result_json IS NOT NULL AND NOT json_valid(result_json))
                    OR NOT json_valid(request_json))
             ORDER BY seq LIMIT 1",
            [run_id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(call) = unreadable {
        return Ok(Some(format!("{call}'s ledger row cannot be read")));
    }
    // A difference the desk itself read: the baseline after the verified
    // update, or a restore's fresh read after an incomplete operation.
    let different: Option<String> = conn
        .query_row(
            "SELECT json_extract(detail_json, '$.different') FROM run_steps
             WHERE run_id = ?1
               AND ((kind = ?2 AND json_extract(detail_json, '$.phase') = 'baseline')
                    OR (kind = ?3 AND json_extract(detail_json, '$.phase') = 'restore-read'))
               AND json_type(detail_json, '$.different') = 'text'
             ORDER BY seq LIMIT 1",
            params![run_id, crate::STEP_BACKUP, crate::STEP_RESTORE],
            |r| r.get(0),
        )
        .optional()?;
    Ok(different.map(|d| format!("the desk found the host changed: {d}")))
}

/// The item's last run and what a Restore from the row needs of it, on
/// `conn`, chosen by the item the record's current card names (its host
/// and item key, review P324-C2), never by the record id alone; or why
/// not, with what is known of it.
#[allow(clippy::type_complexity)]
fn row_restore_in(
    conn: &rusqlite::Connection,
    record_id: &str,
) -> Result<Result<LastRun, (Option<(RowOffer, String)>, String)>, StoreError> {
    let Some((host_id, item_key)) = current_item(conn, record_id)? else {
        return Ok(Err((
            None,
            "the record has no card the desk updates".into(),
        )));
    };
    let last: Option<(String, String, String, String, Option<String>, String, i64)> = conn
        .query_row(
            "SELECT r.run_id, r.batch_id, r.item_id, r.state, r.outcome, i.target_version,
                    i.enrolment_rev
             FROM item_runs r JOIN click_items i
               ON i.batch_id = r.batch_id AND i.item_id = r.item_id
             WHERE i.item_key = ?1 AND i.host_id = ?2 ORDER BY r.claimed_at DESC LIMIT 1",
            params![item_key, host_id],
            |q| {
                Ok((
                    q.get(0)?,
                    q.get(1)?,
                    q.get(2)?,
                    q.get(3)?,
                    q.get(4)?,
                    q.get(5)?,
                    q.get(6)?,
                ))
            },
        )
        .optional()?;
    let Some((run_id, batch_id, item_id, state, outcome, target, rev)) = last else {
        return Ok(Err((None, "the desk has not updated this item".into())));
    };
    let manifest: Option<String> = conn
        .query_row(
            "SELECT json_extract(detail_json, '$.manifest_sha256') FROM run_steps
             WHERE run_id = ?1 AND kind = ?2 ORDER BY seq DESC LIMIT 1",
            params![run_id, crate::STEP_COVERED],
            |q| q.get(0),
        )
        .optional()?
        .flatten();
    let offer = RowOffer {
        run_id: run_id.clone(),
        host_id,
        item_key: item_key.clone(),
        manifest_sha256: manifest.clone().unwrap_or_default(),
    };
    let known = Some((offer.clone(), target.clone()));
    // Review P330-1: a run with terminal mismatch evidence offers no
    // Restore.
    if let Some(why) = terminal_evidence_in(conn, &run_id)? {
        return Ok(Err((known, format!("Accept only: {why}"))));
    }
    if state != crate::RUN_ENDED || outcome.as_deref() != Some(UPDATED) {
        return Ok(Err((
            known,
            "the item's last run did not end updated, so there is no backup of a last \
             successful update to restore"
                .into(),
        )));
    }
    if manifest.is_none() {
        return Ok(Err((
            known,
            "the item's last update recorded no backup".into(),
        )));
    }
    if !kept_in(conn, &item_key, &run_id)? {
        return Ok(Err((
            known,
            "the backup of the item's last update was not kept on the host".into(),
        )));
    }
    let sample: Option<String> = conn
        .query_row(
            "SELECT detail_json FROM run_steps WHERE run_id = ?1 AND kind = ?2
               AND json_extract(detail_json, '$.phase') = 'checks'
             ORDER BY seq DESC LIMIT 1",
            params![run_id, crate::STEP_BACKUP],
            |q| q.get(0),
        )
        .optional()?;
    let sample: Option<serde_json::Value> = sample.and_then(|j| serde_json::from_str(&j).ok());
    let listed = |k: &str| {
        sample
            .as_ref()
            .and_then(|v| v[k].as_array())
            .is_some_and(|a| !a.is_empty())
    };
    let why = match &sample {
        None => Some(
            "the item's checks were not sampled when that backup was taken, so it is not known \
             to bring back a working item",
        ),
        Some(_) if listed("failures") => Some(
            "the item's checks did not pass when that backup was taken, so restoring it would \
             not bring back a working item",
        ),
        Some(v) if listed("unavailable") || v["passed"] != serde_json::json!(true) => Some(
            "the item's checks could not be read when that backup was taken, so it is not known \
             to bring back a working item",
        ),
        Some(_) => None,
    };
    if let Some(why) = why {
        return Ok(Err((known, why.into())));
    }
    Ok(Ok(LastRun {
        offer,
        batch_id,
        item_id,
        target,
        enrolment_rev: rev,
    }))
}

impl Store {
    /// Review P324-C4: the item's last successful run whose backup mark
    /// failed and was not made since, nor found gone: the run its next run
    /// marks first. A run that never tried a mark (before Batch 3) is none.
    pub fn unkept_update(&self, item_key: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn()
            .query_row(
                &format!(
                    "{MARKS}, last AS (SELECT run_id FROM runs WHERE state = 'ended'
                         AND outcome = '{UPDATED}' ORDER BY ended_at DESC LIMIT 1)
                     SELECT run_id FROM last
                     WHERE EXISTS (SELECT 1 FROM marks WHERE target = last.run_id)
                       AND NOT EXISTS (SELECT 1 FROM marks WHERE target = last.run_id
                                       AND (ok = 1 OR gone = 1))"
                ),
                [item_key],
                |q| q.get(0),
            )
            .optional()?)
    }

    /// Whether a Restore from record `record_id`'s row is offered now
    /// (PLAN Task 33 Batch 3): the row reads *Not working*, the current
    /// card's item's last run updated it, kept its backup, and the item's
    /// checks passed when that backup was taken; and nothing holds the
    /// host's machine. The offer names the run, backup, machine and item.
    pub fn row_restore(&self, record_id: &str) -> Result<RowRestore, StoreError> {
        let conn = self.conn();
        let (offer, target, refused) = match row_restore_in(&conn, record_id)? {
            Err((known, why)) => {
                let (o, t) = known.unzip();
                (o, t, Some(why))
            }
            Ok(last) => {
                let why = match backup_restore_refusal_in(&conn, &last.offer.run_id)? {
                    Some(w) => Some(w),
                    None => crate::host_lock::unresolved_in(&conn, &last.offer.host_id)?
                        .map(|w| format!("the host is busy: {w}")),
                };
                (Some(last.offer), Some(last.target), why)
            }
        };
        drop(conn);
        let refused = match refused {
            Some(w) => Some(w),
            None if self.not_working_since(record_id)?.is_none() => {
                Some("the row is not *Not working*".into())
            }
            None => None,
        };
        Ok(RowRestore {
            offer,
            target_version: target,
            refused,
        })
    }

    /// The owner's Restore from record `record_id`'s *Not working* row
    /// (PLAN Task 33 Batch 3; DESIGN 15.2.8 *Backups kept*), in one
    /// immediate transaction: what [`Store::row_restore`] needs holds, for
    /// exactly the run, backup, machine and item the page showed
    /// (`expected`; review P324-C2: a card edited to another item, or a
    /// newer run, is refused as changed), and the host's current enrolment
    /// revision is the one the run was signed under. Then the host's lock
    /// is taken (a held hold on its machine, after the caller's bounded
    /// drain; the epoch rises, so a read still in flight is overlapped),
    /// and the run is reopened for recovery `n`, as the owner's Restore of
    /// a quarantined run is ([`Store::take_over`]), its quarantine
    /// generation 0. The run reads the installed state again, under the
    /// lock, before it changes anything (review P324-C1).
    pub fn restore_from_row(
        &self,
        record_id: &str,
        expected: &RowOffer,
        at: DateTime<Utc>,
    ) -> Result<TakenOver, LiftError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let last =
            row_restore_in(&tx, record_id)?.map_err(|(_, why)| LiftError::NotRecoverable(why))?;
        if last.offer != *expected {
            return Err(LiftError::NotRecoverable(
                "the item, its last run or its backup changed since the page was shown; reload \
                 it"
                .into(),
            ));
        }
        let LastRun {
            offer,
            batch_id,
            item_id,
            target,
            enrolment_rev: rev,
        } = last;
        let (run_id, host_id) = (offer.run_id, offer.host_id);
        if let Some(why) = backup_restore_refusal_in(&tx, &run_id)? {
            return Err(LiftError::NotRecoverable(why));
        }
        let latest = crate::enrolments::latest_in(&tx, &host_id)?.map(|e| e.rev);
        if latest != Some(rev) {
            return Err(LiftError::NotRecoverable(
                "the host was enrolled again since that update, so the backup cannot be \
                 restored under the enrolment it was taken with"
                    .into(),
            ));
        }
        if let Some(why) = crate::host_lock::unresolved_in(&tx, &host_id)? {
            return Err(LiftError::NotRecoverable(format!(
                "the host is busy: {why}"
            )));
        }
        if crate::host_lock::conflict_in(&tx, &host_id)? {
            return Err(LiftError::NotRecoverable(
                "the host's machine identity is shared with another host's".into(),
            ));
        }
        let failing: Option<i64> = tx
            .query_row(
                "SELECT ok FROM health_results WHERE record_id = ?1 ORDER BY seq DESC LIMIT 1",
                [record_id],
                |q| q.get(0),
            )
            .optional()?;
        if failing != Some(0) {
            return Err(LiftError::NotRecoverable(
                "Restore from the row is offered only while it reads Not working".into(),
            ));
        }
        let run = crate::runs::run_in(&tx, &run_id)?
            .ok_or_else(|| StoreError::Corrupt(format!("run {run_id} vanished")))?;
        let lock = ud_core::machine::machine_lock_key(&host_id);
        tx.execute(
            "INSERT INTO resource_holds(resource, batch_id, item_id, state, since)
             VALUES (?1, ?2, ?3, 'held', ?4)",
            params![lock, batch_id, item_id, ts(at)],
        )?;
        let hold_id = tx.last_insert_rowid();
        crate::host_lock::raise_epoch(&tx, &lock)?;
        let recovery: i64 = tx.query_row(
            "SELECT coalesce(max(recovery), 0) + 1 FROM run_recoveries WHERE run_id = ?1",
            [&run_id],
            |r| r.get(0),
        )?;
        tx.execute(
            "INSERT INTO run_recoveries(run_id, recovery, kind, hold_id, quarantine_gen,
                 prior_state, prior_outcome, prior_detail, prior_ended_at, prior_stop_at,
                 started_at)
             VALUES (?1, ?2, 'restore', ?3, 0, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                run_id,
                recovery,
                hold_id,
                run.state,
                run.outcome,
                run.detail,
                run.ended_at.map(ts),
                run.stop_requested_at.map(ts),
                ts(at)
            ],
        )?;
        let budget = at + chrono::Duration::minutes(RECOVERY_BUDGET_MINUTES);
        tx.execute(
            "UPDATE item_runs SET state = 'running', outcome = NULL, detail = NULL,
                 ended_at = NULL, stop_requested_at = NULL, budget_until = ?2
             WHERE run_id = ?1",
            params![run_id, ts(budget)],
        )?;
        event(
            &tx,
            &batch_id,
            &item_id,
            "recovery",
            &format!(
                "the owner's Restore from the Not working row (recovery {recovery}): the host's \
                 lock taken; the item's last update, to {target}, is reopened to restore the \
                 backup it kept; owner claim: {ROW_RESTORE_ATTESTATION}"
            ),
            at,
        )?;
        tx.commit()?;
        Ok(TakenOver::Restore { run_id, recovery })
    }

    /// Review P330-1: the run's terminal mismatch evidence
    /// ([`terminal_evidence_in`]), if any.
    pub fn run_terminal_evidence(&self, run_id: &str) -> Result<Option<String>, StoreError> {
        terminal_evidence_in(&self.conn(), run_id)
    }

    /// Whether recovery `recovery` of run `run_id` is a Restore from a
    /// *Not working* row (quarantine generation 0), whose run left the host
    /// as it updated it, not unresolved.
    pub fn row_recovery(&self, run_id: &str, recovery: i64) -> Result<bool, StoreError> {
        Ok(self
            .conn()
            .query_row(
                "SELECT quarantine_gen = 0 AND kind = 'restore' FROM run_recoveries
                 WHERE run_id = ?1 AND recovery = ?2",
                params![run_id, recovery],
                |q| q.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }
}

impl Store {
    /// Review P324-C1 and P325-C6: a Restore from the row (recovery
    /// `recovery` of run `run_id`) that ended with nothing changed, refused
    /// or stopped (`label`, and why): in one transaction, the recovery is
    /// closed with it; the run goes back to the end its update gave it
    /// (state, outcome, detail and time), so it keeps its Restore
    /// eligibility; its held hold is released. Refused while a signed
    /// request of the run may still start or run.
    pub fn end_row_recovery_unchanged(
        &self,
        run_id: &str,
        recovery: i64,
        label: &str,
        why: &str,
        at: DateTime<Utc>,
    ) -> Result<crate::RunRow, StoreError> {
        self.end_row_recovery(run_id, recovery, label, why, false, at)
    }

    /// Review P328 (DESIGN 15.2.8 *On a mismatch*): a Restore from the row
    /// that the wrapper refused before anything changed because the host is
    /// not in the state the desk expects (another package manager changed
    /// it): as [`Store::end_row_recovery_unchanged`], the recovery records
    /// `label` and why and the run keeps its own end, but the lock is
    /// quarantined, not released, for the owner's decision.
    pub fn end_row_recovery_mismatch(
        &self,
        run_id: &str,
        recovery: i64,
        label: &str,
        why: &str,
        at: DateTime<Utc>,
    ) -> Result<crate::RunRow, StoreError> {
        self.end_row_recovery(run_id, recovery, label, why, true, at)
    }

    fn end_row_recovery(
        &self,
        run_id: &str,
        recovery: i64,
        label: &str,
        why: &str,
        quarantined: bool,
        at: DateTime<Utc>,
    ) -> Result<crate::RunRow, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        type Prior = (String, Option<String>, Option<String>, Option<String>);
        let prior: Option<Prior> = tx
            .query_row(
                "SELECT prior_state, prior_outcome, prior_detail, prior_ended_at
                 FROM run_recoveries WHERE run_id = ?1 AND recovery = ?2 AND kind = 'restore'
                   AND quarantine_gen = 0 AND ended_at IS NULL",
                params![run_id, recovery],
                |q| Ok((q.get(0)?, q.get(1)?, q.get(2)?, q.get(3)?)),
            )
            .optional()?;
        let Some((state, outcome, detail, ended_at)) = prior else {
            return Err(StoreError::Invalid(format!(
                "run {run_id} has no open Restore from the row (recovery {recovery})"
            )));
        };
        if !crate::runs::outstanding_in(&tx, run_id)?.is_empty() {
            return Err(StoreError::Invalid(
                "a signed request of the run may still start or run".into(),
            ));
        }
        tx.execute(
            "UPDATE run_recoveries SET outcome = ?3, detail = ?4, ended_at = ?5
             WHERE run_id = ?1 AND recovery = ?2 AND ended_at IS NULL",
            params![run_id, recovery, label, why, ts(at)],
        )?;
        let n = tx.execute(
            "UPDATE item_runs SET state = ?2, outcome = ?3, detail = ?4, ended_at = ?5
             WHERE run_id = ?1 AND state = 'running'",
            params![run_id, state, outcome, detail, ended_at],
        )?;
        if n != 1 {
            return Err(StoreError::Invalid(format!("run {run_id} is not running")));
        }
        let run = crate::runs::run_in(&tx, run_id)?
            .ok_or_else(|| StoreError::Corrupt(format!("run {run_id} vanished")))?;
        let lock = if quarantined {
            crate::runs::quarantine(&tx, &run.batch_id, &run.item_id, why)?;
            "the host is quarantined for the owner's decision"
        } else {
            tx.execute(
                "UPDATE resource_holds SET state = 'released', released_at = ?3
                 WHERE batch_id = ?1 AND item_id = ?2 AND state = 'held'",
                params![run.batch_id, run.item_id, ts(at)],
            )?;
            "the lock is released"
        };
        event(
            &tx,
            &run.batch_id,
            &run.item_id,
            "recovery",
            &format!(
                "the owner's Restore from the row (recovery {recovery}) {label} before anything \
                 changed: {why}; the run keeps its end, and {lock}"
            ),
            at,
        )?;
        tx.commit()?;
        Ok(run)
    }
}
