//! Executor persistence (DESIGN 5.2): item compare-and-set transitions,
//! durable resource holds with quarantine generations, and dispatch records
//! committed before a process starts. Each function is one transaction.

use chrono::{DateTime, Duration, Utc};
use rusqlite::{OptionalExtension, Transaction, params};

use crate::{Store, StoreError, parse_ts, ts};

/// A clock earlier than the high-water mark by more than this is
/// `clock_moved_backwards` (DESIGN 5.2).
pub const CLOCK_TOLERANCE_MINUTES: i64 = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemRow {
    pub batch_id: String,
    pub item_id: String,
    pub host_id: String,
    pub record_id: String,
    pub state: String,
    pub claim_id: Option<String>,
    pub lease_until: Option<DateTime<Utc>>,
    pub step_index: i64,
    pub detail: Option<String>,
    /// The desk task working on a supervised item (DESIGN 5.3 point 8).
    pub task_owner: Option<String>,
    /// The assistant reported that the item needs a decision.
    pub stop_requested: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hold {
    pub hold_id: i64,
    pub resource: String,
    pub batch_id: String,
    pub item_id: String,
    pub dispatch_id: Option<i64>,
    pub state: String,
    pub quarantine_gen: Option<i64>,
    pub since: DateTime<Utc>,
}

/// The result of trying to claim an item together with its resources.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimOutcome {
    Claimed,
    /// A resource is held or quarantined by another item; nothing changed.
    Waiting {
        resource: String,
        quarantined: bool,
    },
    /// The item was no longer `pending`.
    Lost {
        state: String,
    },
}

/// Why the pre-dispatch transaction refused (DESIGN 5.2, 4.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DispatchRefusal {
    Stopped,
    Expired,
    ClockMovedBackwards,
    HashMismatch,
    AlreadyDispatched,
    NotReady {
        state: String,
    },
    /// Another claim owns the item.
    LostClaim,
    /// The caller's claim lease ran out before the dispatch.
    LeaseExpired,
    /// A resource the step needs is not held by this item.
    MissingHold {
        resource: String,
    },
    /// The assistant reported that the item needs a decision.
    ItemStopped,
    /// A supervised dispatch whose batch is not delegated to its launch.
    NotDelegated,
}

impl DispatchRefusal {
    /// The stop condition shown to the owner (DESIGN 4.4).
    pub fn text(&self) -> String {
        match self {
            DispatchRefusal::Stopped | DispatchRefusal::Expired => {
                "approval expired, stopped or revoked before the step starts".into()
            }
            DispatchRefusal::ClockMovedBackwards => "clock moved backwards".into(),
            DispatchRefusal::HashMismatch => {
                "the stored snapshot no longer matches its hash".into()
            }
            DispatchRefusal::AlreadyDispatched => "this step was already dispatched once".into(),
            DispatchRefusal::NotReady { state } => format!("the item is {state}, not ready"),
            DispatchRefusal::LostClaim => "this executor no longer owns the item".into(),
            DispatchRefusal::LeaseExpired => {
                "the claim's lease ran out before the step started".into()
            }
            DispatchRefusal::MissingHold { resource } => {
                format!("{resource} is not held by this item")
            }
            DispatchRefusal::ItemStopped => crate::REPORTED.into(),
            DispatchRefusal::NotDelegated => {
                "the batch is not delegated to this assistant session".into()
            }
        }
    }
}

/// What a dispatch is for (see [`Store::begin_dispatch`]).
#[derive(Debug, Clone, Copy)]
pub struct DispatchRequest<'a> {
    pub batch_id: &'a str,
    pub item_id: &'a str,
    pub claim_id: &'a str,
    pub step_id: &'a str,
    pub step_index: i64,
    /// Every resource the item's steps declare.
    pub resources: &'a [String],
    pub expected_sha: &'a str,
}

/// `(item_id, at, kind, detail)` of an item event.
pub type ItemEvent = (String, DateTime<Utc>, String, String);

/// What recovery found for an interrupted item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResumeState {
    /// Dispatched with no recorded exit: the process may still run.
    Uncertain { dispatch_id: i64 },
    /// Already `uncertain`; the follow-up decision was not recorded.
    UncertainUndecided,
    /// Claimed or ready: this item's next step was not dispatched.
    InterruptedBeforeDispatch,
    /// A step exited 0; the next step, the collateral check (unpinned) or
    /// verification did not run or did not finish (review P20-C1).
    InterruptedAfterStep,
    /// Every step finished; verification did not complete.
    InterruptedVerifying,
    /// An unpinned step failed and the collateral check after it did not
    /// complete; its baseline listing is gone with the executor.
    InterruptedCollateralCheck,
}

type RawItem = (
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    i64,
    Option<String>,
    Option<String>,
    bool,
);

fn item_from(r: RawItem) -> Result<ItemRow, StoreError> {
    Ok(ItemRow {
        batch_id: r.0,
        item_id: r.1,
        host_id: r.2,
        record_id: r.3,
        state: r.4,
        claim_id: r.5,
        lease_until: r.6.as_deref().map(parse_ts).transpose()?,
        step_index: r.7,
        detail: r.8,
        task_owner: r.9,
        stop_requested: r.10,
    })
}

const ITEM_COLS: &str = "batch_id, item_id, host_id, record_id, state, claim_id, lease_until, \
                         step_index, detail, task_owner, stop_requested_at IS NOT NULL";

fn read_item(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawItem> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
        r.get(7)?,
        r.get(8)?,
        r.get(9)?,
        r.get(10)?,
    ))
}

pub(crate) fn event(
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

fn active_holder(
    tx: &Transaction<'_>,
    resource: &str,
) -> Result<Option<(String, String, String)>, StoreError> {
    Ok(tx
        .query_row(
            "SELECT batch_id, item_id, state FROM resource_holds
             WHERE resource = ?1 AND state IN ('held', 'quarantined')",
            [resource],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?)
}

impl Store {
    pub fn batch_items(&self, batch_id: &str) -> Result<Vec<ItemRow>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {ITEM_COLS} FROM batch_items WHERE batch_id = ?1 ORDER BY item_id"
        ))?;
        let rows = stmt.query_map([batch_id], read_item)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(item_from(r?)?);
        }
        Ok(out)
    }

    pub fn batch_item(&self, batch_id: &str, item_id: &str) -> Result<Option<ItemRow>, StoreError> {
        let row = self
            .conn()
            .query_row(
                &format!(
                    "SELECT {ITEM_COLS} FROM batch_items WHERE batch_id = ?1 AND item_id = ?2"
                ),
                params![batch_id, item_id],
                read_item,
            )
            .optional()?;
        row.map(item_from).transpose()
    }

    /// Moves the batch from one of `from` to `to`; `false` if it was in
    /// none of them.
    pub fn set_batch_state(
        &self,
        batch_id: &str,
        from: &[&str],
        to: &str,
    ) -> Result<bool, StoreError> {
        let conn = self.conn();
        let current: Option<String> = conn
            .query_row(
                "SELECT state FROM batches WHERE batch_id = ?1",
                [batch_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(current) = current else {
            return Ok(false);
        };
        if !from.contains(&current.as_str()) {
            return Ok(false);
        }
        Ok(conn.execute(
            "UPDATE batches SET state = ?2 WHERE batch_id = ?1 AND state = ?3",
            params![batch_id, to, current],
        )? == 1)
    }

    /// Owner Stop (DESIGN 5.2): prevents every later claim and dispatch.
    /// A batch that has not started (`approved`, no executor) ends at once
    /// in the same transaction: `stopped`, its items `not_started`, so it
    /// no longer holds its records (review P18-C5). A running batch ends
    /// when its executor does. A supervised batch's delegation is revoked
    /// in the same transaction (DESIGN 5.3 point 7).
    pub fn request_stop(&self, batch_id: &str, at: DateTime<Utc>) -> Result<bool, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if crate::supervised::revoke_batch(&tx, batch_id, at)? {
            tx.commit()?;
            return Ok(true);
        }
        let n = tx.execute(
            "UPDATE batches SET stop_requested_at = ?2
             WHERE batch_id = ?1 AND stop_requested_at IS NULL",
            params![batch_id, ts(at)],
        )?;
        if n == 1
            && tx.execute(
                "UPDATE batches SET state = 'stopped' WHERE batch_id = ?1 AND state = 'approved'",
                [batch_id],
            )? == 1
        {
            let detail = "stopped before the batch started";
            let pending: Vec<String> = {
                let mut stmt = tx.prepare(
                    "SELECT item_id FROM batch_items WHERE batch_id = ?1 AND state = 'pending'",
                )?;
                stmt.query_map([batch_id], |r| r.get(0))?
                    .collect::<Result<_, _>>()?
            };
            for item in pending {
                tx.execute(
                    "UPDATE batch_items SET state = 'not_started', detail = ?3, updated_at = ?4
                     WHERE batch_id = ?1 AND item_id = ?2 AND state = 'pending'",
                    params![batch_id, item, detail, ts(at)],
                )?;
                event(&tx, batch_id, &item, "not_started", detail, at)?;
            }
        }
        tx.commit()?;
        Ok(n == 1)
    }

    pub fn stop_requested(&self, batch_id: &str) -> Result<bool, StoreError> {
        Ok(self
            .conn()
            .query_row(
                "SELECT stop_requested_at IS NOT NULL FROM batches WHERE batch_id = ?1",
                [batch_id],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    /// Compare-and-set of one item's state, with an event.
    pub fn transition(
        &self,
        batch_id: &str,
        item_id: &str,
        from: &str,
        to: &str,
        detail: Option<&str>,
        at: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        // An item that leaves the active states has no owner.
        let n = tx.execute(
            "UPDATE batch_items SET state = ?4, detail = COALESCE(?5, detail), updated_at = ?6,
                 task_owner = CASE WHEN ?4 IN ('claimed', 'ready', 'dispatched', 'step_done',
                                               'verifying', 'checking_collateral', 'uncertain')
                                   THEN task_owner END
             WHERE batch_id = ?1 AND item_id = ?2 AND state = ?3",
            params![batch_id, item_id, from, to, detail, ts(at)],
        )?;
        if n == 1 {
            event(&tx, batch_id, item_id, to, detail.unwrap_or(""), at)?;
        }
        tx.commit()?;
        Ok(n == 1)
    }

    /// Claims a `pending` item and acquires every resource in `resources`
    /// (sorted) in one transaction (DESIGN 5.2). If any is held or
    /// quarantined by another item, nothing changes.
    pub fn claim_with_resources(
        &self,
        batch_id: &str,
        item_id: &str,
        claim_id: &str,
        lease_until: DateTime<Utc>,
        resources: &[String],
        at: DateTime<Utc>,
    ) -> Result<ClaimOutcome, StoreError> {
        let mut sorted: Vec<&String> = resources.iter().collect();
        sorted.sort();
        sorted.dedup();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let state: Option<String> = tx
            .query_row(
                "SELECT state FROM batch_items WHERE batch_id = ?1 AND item_id = ?2",
                params![batch_id, item_id],
                |r| r.get(0),
            )
            .optional()?;
        match state.as_deref() {
            Some("pending") => {}
            other => {
                return Ok(ClaimOutcome::Lost {
                    state: other.unwrap_or("missing").to_owned(),
                });
            }
        }
        for r in &sorted {
            if let Some((b, i, st)) = active_holder(&tx, r)?
                && !(b == batch_id && i == item_id)
            {
                return Ok(ClaimOutcome::Waiting {
                    resource: (*r).clone(),
                    quarantined: st == "quarantined",
                });
            }
        }
        for r in &sorted {
            tx.execute(
                "INSERT INTO resource_holds(resource, batch_id, item_id, state, since)
                 VALUES (?1, ?2, ?3, 'held', ?4)",
                params![r, batch_id, item_id, ts(at)],
            )?;
        }
        tx.execute(
            "UPDATE batch_items SET state = 'claimed', claim_id = ?3, lease_until = ?4, updated_at = ?5
             WHERE batch_id = ?1 AND item_id = ?2 AND state = 'pending'",
            params![batch_id, item_id, claim_id, ts(lease_until), ts(at)],
        )?;
        event(
            &tx,
            batch_id,
            item_id,
            "claimed",
            &sorted
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            at,
        )?;
        tx.commit()?;
        Ok(ClaimOutcome::Claimed)
    }

    /// Renews the item's lease while its owner runs, to `lease` from now.
    /// The clock is read inside the write transaction, so time spent
    /// waiting for SQLite counts (review P19-C2). A lease that has already
    /// run out, or another claim's, is not renewed: its owner may have been
    /// paused past it (review P17-C2).
    pub fn renew_lease(
        &self,
        batch_id: &str,
        item_id: &str,
        claim_id: &str,
        lease: Duration,
        clock: &dyn ud_core::clock::Clock,
    ) -> Result<bool, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let now = clock.now_utc();
        let n = tx.execute(
            "UPDATE batch_items SET lease_until = ?4
             WHERE batch_id = ?1 AND item_id = ?2 AND claim_id = ?3 AND lease_until > ?5",
            params![batch_id, item_id, claim_id, ts(now + lease), ts(now)],
        )?;
        tx.commit()?;
        Ok(n == 1)
    }

    /// Releases the item's `held` holds (quarantined ones stay).
    pub fn release_holds(
        &self,
        batch_id: &str,
        item_id: &str,
        at: DateTime<Utc>,
    ) -> Result<usize, StoreError> {
        Ok(self.conn().execute(
            "UPDATE resource_holds SET state = 'released', released_at = ?3
             WHERE batch_id = ?1 AND item_id = ?2 AND state = 'held'",
            params![batch_id, item_id, ts(at)],
        )?)
    }

    /// The pre-dispatch decision and the durable dispatch record, in one
    /// transaction (DESIGN 5.2). Inside it, after the write lock is held,
    /// the clock is read (review P17-C1) and all of these must hold:
    /// - the item is `ready` and owned by `claim_id` (P17-C2);
    /// - the batch is not stopped or expired;
    /// - the clock is not more than five minutes behind the high-water mark
    ///   (which it then advances), and not earlier than the batch's
    ///   approval at all (DESIGN 5.7);
    /// - the stored snapshot hash equals `expected_sha`;
    /// - the claim's lease has not run out (P17-C2);
    /// - every resource in `resources` is `held` by this item (P17-C2);
    /// - the step was never dispatched before.
    ///
    /// On success the row is committed before the caller starts the process,
    /// the item is `dispatched`, and the decision time is returned.
    pub fn begin_dispatch(
        &self,
        req: &DispatchRequest<'_>,
        clock: &dyn ud_core::clock::Clock,
    ) -> Result<Result<(i64, DateTime<Utc>), DispatchRefusal>, StoreError> {
        self.begin_dispatch_linked(req, None, clock)
    }

    /// [`Store::begin_dispatch`], and also, in the same transaction: the
    /// item has no stop of its own (a `needs_decision` report); and for a
    /// supervised dispatch (`link`), the batch is delegated, unrevoked, to
    /// the link's launch, and the dispatch is recorded on its request
    /// (DESIGN 5.3 points 3, 5).
    pub fn begin_dispatch_linked(
        &self,
        req: &DispatchRequest<'_>,
        link: Option<crate::SupervisedLink<'_>>,
        clock: &dyn ud_core::clock::Clock,
    ) -> Result<Result<(i64, DateTime<Utc>), DispatchRefusal>, StoreError> {
        let (batch_id, item_id, step_id) = (req.batch_id, req.item_id, req.step_id);
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let now = clock.now_utc();
        let row: Option<(String, Option<String>, Option<String>, bool)> = tx
            .query_row(
                "SELECT state, claim_id, lease_until, stop_requested_at IS NOT NULL
                 FROM batch_items WHERE batch_id = ?1 AND item_id = ?2",
                params![batch_id, item_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((state, claim, lease, item_stop)) = row else {
            return Ok(Err(DispatchRefusal::NotReady {
                state: "missing".into(),
            }));
        };
        if state != "ready" {
            return Ok(Err(DispatchRefusal::NotReady { state }));
        }
        if claim.as_deref() != Some(req.claim_id) {
            return Ok(Err(DispatchRefusal::LostClaim));
        }
        if item_stop {
            return Ok(Err(DispatchRefusal::ItemStopped));
        }
        if let Some(l) = link {
            let delegated: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM batch_delegations
                                WHERE batch_id = ?1 AND launch_id = ?2 AND revoked_at IS NULL)",
                params![batch_id, l.launch_id],
                |r| r.get(0),
            )?;
            if !delegated {
                return Ok(Err(DispatchRefusal::NotDelegated));
            }
        }
        let (sha, approved, expires, stop): (String, String, String, Option<String>) = tx
            .query_row(
                "SELECT snapshot_sha256, approved_at, expires_at, stop_requested_at
                 FROM batches WHERE batch_id = ?1",
                [batch_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?;
        if stop.is_some() {
            return Ok(Err(DispatchRefusal::Stopped));
        }
        if now >= parse_ts(&expires)? {
            return Ok(Err(DispatchRefusal::Expired));
        }
        let hw: Option<String> = tx
            .query_row(
                "SELECT value FROM meta WHERE key = 'clock_high_water'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(hw) = hw.as_deref().map(parse_ts).transpose()?
            && now < hw - Duration::minutes(CLOCK_TOLERANCE_MINUTES)
        {
            return Ok(Err(DispatchRefusal::ClockMovedBackwards));
        }
        // No tolerance here: a step never starts before its approval.
        if now < parse_ts(&approved)? {
            return Ok(Err(DispatchRefusal::ClockMovedBackwards));
        }
        if sha != req.expected_sha {
            return Ok(Err(DispatchRefusal::HashMismatch));
        }
        let lease_ok = lease
            .as_deref()
            .map(parse_ts)
            .transpose()?
            .is_some_and(|l| now < l);
        if !lease_ok {
            return Ok(Err(DispatchRefusal::LeaseExpired));
        }
        for r in req.resources {
            let held = tx
                .query_row(
                    "SELECT 1 FROM resource_holds
                     WHERE resource = ?1 AND batch_id = ?2 AND item_id = ?3 AND state = 'held'",
                    params![r, batch_id, item_id],
                    |_| Ok(()),
                )
                .optional()?
                .is_some();
            if !held {
                return Ok(Err(DispatchRefusal::MissingHold {
                    resource: r.clone(),
                }));
            }
        }
        let done = tx
            .query_row(
                "SELECT 1 FROM dispatches WHERE step_id = ?1",
                params![format!("{batch_id}/{step_id}")],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if done {
            return Ok(Err(DispatchRefusal::AlreadyDispatched));
        }
        tx.execute(
            "INSERT INTO meta(key, value) VALUES ('clock_high_water', ?1)
             ON CONFLICT(key) DO UPDATE SET value = MAX(value, excluded.value)",
            [ts(now)],
        )?;
        tx.execute(
            "INSERT INTO dispatches(batch_id, item_id, step_id, attempt, dispatched_at)
             VALUES (?1, ?2, ?3, 1, ?4)",
            params![batch_id, item_id, format!("{batch_id}/{step_id}"), ts(now)],
        )?;
        let dispatch_id = tx.last_insert_rowid();
        tx.execute(
            "UPDATE batch_items SET state = 'dispatched', step_index = ?3, updated_at = ?4
             WHERE batch_id = ?1 AND item_id = ?2",
            params![batch_id, item_id, req.step_index, ts(now)],
        )?;
        tx.execute(
            "UPDATE resource_holds SET dispatch_id = ?3
             WHERE batch_id = ?1 AND item_id = ?2 AND state = 'held'",
            params![batch_id, item_id, dispatch_id],
        )?;
        if let Some(l) = link
            && tx.execute(
                "UPDATE step_requests SET dispatch_id = ?2
                 WHERE request_id = ?1 AND state = 'in_flight' AND batch_id = ?3 AND item_id = ?4
                   AND dispatch_id IS NULL",
                params![l.request_id, dispatch_id, batch_id, item_id],
            )? != 1
        {
            return Err(StoreError::Invalid(
                "the step request is not open for this item".into(),
            ));
        }
        event(&tx, batch_id, item_id, "dispatched", step_id, now)?;
        tx.commit()?;
        Ok(Ok((dispatch_id, now)))
    }

    /// Moves an item from `from` to `to` and releases its `held` holds, in
    /// one transaction; nothing happens if the item is no longer in `from`
    /// (review P17-C3). Quarantined holds stay.
    pub fn settle_item(
        &self,
        batch_id: &str,
        item_id: &str,
        from: &str,
        to: &str,
        detail: Option<&str>,
        at: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        self.settle_item_clearing(batch_id, item_id, from, to, detail, &[], at)
    }

    /// [`Store::settle_item`]; and when the item settles
    /// `verified_installed`, the remedy obligations `clear` (the ids its
    /// snapshot froze) are cleared in the same transaction, superseding
    /// open plans if any was still open (DESIGN 5.3 point 9; review
    /// P85-C2).
    #[allow(clippy::too_many_arguments)]
    pub fn settle_item_clearing(
        &self,
        batch_id: &str,
        item_id: &str,
        from: &str,
        to: &str,
        detail: Option<&str>,
        clear: &[i64],
        at: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let n = tx.execute(
            "UPDATE batch_items SET state = ?4, detail = COALESCE(?5, detail), updated_at = ?6,
                                    task_owner = NULL
             WHERE batch_id = ?1 AND item_id = ?2 AND state = ?3",
            params![batch_id, item_id, from, to, detail, ts(at)],
        )?;
        if n == 1 {
            tx.execute(
                "UPDATE resource_holds SET state = 'released', released_at = ?3
                 WHERE batch_id = ?1 AND item_id = ?2 AND state = 'held'",
                params![batch_id, item_id, ts(at)],
            )?;
            event(&tx, batch_id, item_id, to, detail.unwrap_or(""), at)?;
            if to == "verified_installed" {
                crate::suggestions::clear_tx(&tx, clear, batch_id, item_id, at)?;
            }
        }
        tx.commit()?;
        Ok(n == 1)
    }

    /// Batches in `running` state.
    pub fn running_batches(&self) -> Result<Vec<String>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare("SELECT batch_id FROM batches WHERE state = 'running'")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Releases `held` holds whose item can no longer have anything running:
    /// it is terminal or pending (repairing an interrupted release, review
    /// P17-C4). Quarantined holds are never touched. Returns how many.
    pub fn release_settled_holds(&self, at: DateTime<Utc>) -> Result<usize, StoreError> {
        Ok(self.conn().execute(
            "UPDATE resource_holds SET state = 'released', released_at = ?1
             WHERE state = 'held' AND EXISTS (
                 SELECT 1 FROM batch_items i
                 WHERE i.batch_id = resource_holds.batch_id AND i.item_id = resource_holds.item_id
                   AND i.state NOT IN ('claimed', 'ready', 'dispatched', 'step_done', 'verifying',
                                       'checking_collateral'))",
            [ts(at)],
        )?)
    }

    /// Records a dispatched step's exit and moves the item on: exit 0 →
    /// `step_done`; otherwise `step_failed` and its holds are released
    /// (the process has exited, so nothing it started holds the resource
    /// through this item). A step that never started passes `None` with a
    /// `note`; a signal death is not an exit (descendants may survive) and
    /// goes through [`Store::mark_uncertain`] instead (review P17-C5).
    ///
    /// With `release_on_failure` false a failure leaves the item in
    /// `checking_collateral` with its holds, for a check the caller still
    /// has to make (it then settles the item); that state is returned.
    ///
    /// The dispatch's exit is recorded once. The item moves, and its holds
    /// are released, only if it is still `dispatched`; otherwise `None` is
    /// returned and nothing else changes (review P17-C3).
    #[allow(clippy::too_many_arguments)]
    pub fn finish_dispatch(
        &self,
        dispatch_id: i64,
        exit_code: Option<i32>,
        stdout_sha256: Option<&str>,
        stderr_sha256: Option<&str>,
        note: Option<&str>,
        release_on_failure: bool,
        at: DateTime<Utc>,
    ) -> Result<Option<String>, StoreError> {
        if exit_code.is_none() && note.is_none() {
            return Err(StoreError::Invalid(
                "a step without an exit code needs a note; a signal death is uncertain".into(),
            ));
        }
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let (batch_id, item_id): (String, String) = tx.query_row(
            "SELECT batch_id, item_id FROM dispatches WHERE dispatch_id = ?1",
            [dispatch_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let outcome = if exit_code == Some(0) {
            "step_done"
        } else {
            "step_failed"
        };
        // A failure whose holds stay waits in `checking_collateral` (not
        // final), so recovery finds it if the check never ends (review
        // P19-C1).
        let to = if outcome == "step_failed" && !release_on_failure {
            "checking_collateral"
        } else {
            outcome
        };
        tx.execute(
            "UPDATE dispatches SET exit_code = ?2, finished_at = ?3, outcome = ?4,
                 stdout_sha256 = ?5, stderr_sha256 = ?6
             WHERE dispatch_id = ?1 AND finished_at IS NULL",
            params![
                dispatch_id,
                exit_code,
                ts(at),
                outcome,
                stdout_sha256,
                stderr_sha256
            ],
        )?;
        let moved = tx.execute(
            "UPDATE batch_items SET state = ?3, updated_at = ?4,
                 task_owner = CASE WHEN ?3 = 'step_failed' THEN NULL ELSE task_owner END
             WHERE batch_id = ?1 AND item_id = ?2 AND state = 'dispatched'",
            params![batch_id, item_id, to, ts(at)],
        )? == 1;
        let detail = match (note, exit_code) {
            (Some(n), _) => n.to_owned(),
            (None, Some(c)) => format!("exit {c}"),
            (None, None) => String::new(),
        };
        if !moved {
            event(
                &tx,
                &batch_id,
                &item_id,
                "late_exit",
                &format!("{detail} (the item had already moved on)"),
                at,
            )?;
            tx.commit()?;
            return Ok(None);
        }
        if outcome == "step_failed" && release_on_failure {
            tx.execute(
                "UPDATE resource_holds SET state = 'released', released_at = ?3
                 WHERE batch_id = ?1 AND item_id = ?2 AND state = 'held'",
                params![batch_id, item_id, ts(at)],
            )?;
        }
        event(&tx, &batch_id, &item_id, outcome, &detail, at)?;
        tx.commit()?;
        Ok(Some(to.to_owned()))
    }

    /// A dispatched step whose outcome is unknown (DESIGN 5.2): the item
    /// becomes `uncertain`, its holds are quarantined with a new generation
    /// per resource, and the dispatch keeps no exit. Never re-dispatched.
    pub fn mark_uncertain(
        &self,
        batch_id: &str,
        item_id: &str,
        reason: &str,
        at: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let n = tx.execute(
            "UPDATE batch_items SET state = 'uncertain', detail = ?3, updated_at = ?4
             WHERE batch_id = ?1 AND item_id = ?2 AND state = 'dispatched'",
            params![batch_id, item_id, reason, ts(at)],
        )?;
        if n == 1 {
            let mut stmt = tx.prepare(
                "SELECT hold_id, resource FROM resource_holds
                 WHERE batch_id = ?1 AND item_id = ?2 AND state = 'held'",
            )?;
            let holds: Vec<(i64, String)> = stmt
                .query_map(params![batch_id, item_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?;
            drop(stmt);
            for (hold_id, resource) in holds {
                // Update first: inserts that collide are refused (0012).
                if tx.execute(
                    "UPDATE resource_gens SET gen = gen + 1 WHERE resource = ?1",
                    [&resource],
                )? == 0
                {
                    tx.execute(
                        "INSERT INTO resource_gens(resource, gen) VALUES (?1, 1)",
                        [&resource],
                    )?;
                }
                let generation: i64 = tx.query_row(
                    "SELECT gen FROM resource_gens WHERE resource = ?1",
                    [&resource],
                    |r| r.get(0),
                )?;
                tx.execute(
                    "UPDATE resource_holds SET state = 'quarantined', quarantine_gen = ?2
                     WHERE hold_id = ?1",
                    params![hold_id, generation],
                )?;
            }
            event(&tx, batch_id, item_id, "uncertain", reason, at)?;
        }
        tx.commit()?;
        Ok(n == 1)
    }

    /// Active holds (held or quarantined), oldest first.
    pub fn active_holds(&self) -> Result<Vec<Hold>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT hold_id, resource, batch_id, item_id, dispatch_id, state, quarantine_gen, since
             FROM resource_holds WHERE state IN ('held', 'quarantined') ORDER BY hold_id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<i64>>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<i64>>(6)?,
                r.get::<_, String>(7)?,
            ))
        })?;
        let mut out = Vec::new();
        for r in rows {
            let (hold_id, resource, batch_id, item_id, dispatch_id, state, quarantine_gen, since) =
                r?;
            out.push(Hold {
                hold_id,
                resource,
                batch_id,
                item_id,
                dispatch_id,
                state,
                quarantine_gen,
                since: parse_ts(&since)?,
            });
        }
        Ok(out)
    }

    /// Number of dispatch records for a step (0 or 1).
    pub fn dispatch_count(&self, batch_id: &str, step_id: &str) -> Result<i64, StoreError> {
        Ok(self.conn().query_row(
            "SELECT COUNT(*) FROM dispatches WHERE step_id = ?1",
            [format!("{batch_id}/{step_id}")],
            |r| r.get(0),
        )?)
    }

    /// Items a crashed or restarted executor left mid-way (DESIGN 5.2), with
    /// what recovery must do. Leases are not evidence that a process died.
    pub fn interrupted_items(&self) -> Result<Vec<(ItemRow, ResumeState)>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {ITEM_COLS} FROM batch_items
             WHERE state IN ('claimed', 'ready', 'dispatched', 'step_done', 'verifying',
                             'checking_collateral', 'uncertain')
             ORDER BY batch_id, item_id"
        ))?;
        let rows = stmt.query_map([], read_item)?;
        let mut items = Vec::new();
        for r in rows {
            items.push(item_from(r?)?);
        }
        drop(stmt);
        let mut out = Vec::new();
        for it in items {
            let resume = match it.state.as_str() {
                "dispatched" => {
                    let id: i64 = conn.query_row(
                        "SELECT dispatch_id FROM dispatches
                         WHERE batch_id = ?1 AND item_id = ?2 AND finished_at IS NULL
                         ORDER BY dispatch_id DESC LIMIT 1",
                        params![it.batch_id, it.item_id],
                        |r| r.get(0),
                    )?;
                    ResumeState::Uncertain { dispatch_id: id }
                }
                "uncertain" => ResumeState::UncertainUndecided,
                "verifying" => ResumeState::InterruptedVerifying,
                "checking_collateral" => ResumeState::InterruptedCollateralCheck,
                "step_done" => ResumeState::InterruptedAfterStep,
                _ => ResumeState::InterruptedBeforeDispatch,
            };
            out.push((it, resume));
        }
        Ok(out)
    }

    /// The events of a batch, oldest first: `(item_id, at, kind, detail)`.
    pub fn item_events(&self, batch_id: &str) -> Result<Vec<ItemEvent>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT item_id, at, kind, detail FROM item_events WHERE batch_id = ?1 ORDER BY seq",
        )?;
        let rows = stmt.query_map([batch_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get(2)?,
                r.get(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for r in rows {
            let (i, at, k, d) = r?;
            out.push((i, parse_ts(&at)?, k, d));
        }
        Ok(out)
    }

    /// Records an event without a state change.
    pub fn add_item_event(
        &self,
        batch_id: &str,
        item_id: &str,
        kind: &str,
        detail: &str,
        at: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        event(&tx, batch_id, item_id, kind, detail, at)?;
        tx.commit()?;
        Ok(())
    }
}

/// What an advisory quiescence probe found (DESIGN 5.2). None of these
/// lifts a quarantine, and none is ever called *quiescent* or *verified*.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Advisory {
    Busy,
    NoHolderSeen,
    Inconclusive,
}

impl Advisory {
    pub fn as_str(self) -> &'static str {
        match self {
            Advisory::Busy => "busy",
            Advisory::NoHolderSeen => "no_holder_seen",
            Advisory::Inconclusive => "inconclusive",
        }
    }
}

/// The owner's statement a lift records. Fixed: the request only says that
/// the owner made it.
pub const LIFT_ATTESTATION: &str = "I have checked that the earlier installer has finished";

#[derive(Debug, thiserror::Error)]
pub enum LiftError {
    #[error("this resource is not quarantined (any more)")]
    NotQuarantined,
    #[error(
        "the quarantine changed since this page was shown (generation {current}, not {requested})"
    )]
    StaleGeneration { requested: i64, current: i64 },
    #[error("the latest check found the resource busy; check again before lifting")]
    LatestAdvisoryBusy,
    /// Reviews P228-C1, P229: a signed root request of the item's run
    /// may still start or run; the desk keeps the quarantine until a
    /// sealed answer shows each terminal. There is no expiry fallback: a
    /// host that never answers keeps it.
    #[error(
        "{} signed root request(s) of the run may still start or run on the host ({}): the \
         desk could not show them ended or closed; the quarantine stays until the host \
         answers for each",
        .ids.len(), .ids.join(", ")
    )]
    OutstandingRequests { ids: Vec<String> },
    /// PLAN Task 33 Batch 2: the owner's recovery decision cannot be
    /// taken on this hold (why).
    #[error("{0}")]
    NotRecoverable(String),
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl From<rusqlite::Error> for LiftError {
    fn from(e: rusqlite::Error) -> Self {
        LiftError::Store(e.into())
    }
}

/// The quarantine generation of a hold, checked: the hold exists, is
/// quarantined, and has `generation`.
pub(crate) fn quarantined_gen(
    tx: &Transaction<'_>,
    hold_id: i64,
    generation: i64,
) -> Result<(String, String), LiftError> {
    let row: Option<(String, Option<i64>, String, String)> = tx
        .query_row(
            "SELECT state, quarantine_gen, batch_id, item_id FROM resource_holds WHERE hold_id = ?1",
            [hold_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((state, current, batch_id, item_id)) = row else {
        return Err(LiftError::NotQuarantined);
    };
    if state != "quarantined" {
        return Err(LiftError::NotQuarantined);
    }
    let current = current.unwrap_or(0);
    if current != generation {
        return Err(LiftError::StaleGeneration {
            requested: generation,
            current,
        });
    }
    Ok((batch_id, item_id))
}

impl Store {
    pub fn hold(&self, hold_id: i64) -> Result<Option<Hold>, StoreError> {
        Ok(self
            .active_holds()?
            .into_iter()
            .find(|h| h.hold_id == hold_id))
    }

    /// Records an advisory against `(hold_id, generation)`; refused unless the hold
    /// is still quarantined with that generation.
    pub fn record_quiescence(
        &self,
        hold_id: i64,
        generation: i64,
        outcome: Advisory,
        detail: &str,
        at: DateTime<Utc>,
    ) -> Result<i64, LiftError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let (batch_id, item_id) = quarantined_gen(&tx, hold_id, generation)?;
        tx.execute(
            "INSERT INTO quiescence_checks(hold_id, quarantine_gen, outcome, detail, at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![hold_id, generation, outcome.as_str(), detail, ts(at)],
        )?;
        let seq = tx.last_insert_rowid();
        event(
            &tx,
            &batch_id,
            &item_id,
            "quiescence",
            &format!(
                "advisory check (generation {generation}): {}: {detail}",
                outcome.as_str()
            ),
            at,
        )?;
        tx.commit()?;
        Ok(seq)
    }

    /// The owner lifts one quarantined hold (DESIGN 5.2), in one
    /// transaction: the hold is still quarantined with `generation`; the latest
    /// advisory for that generation, if any, is not `busy`; the owner's
    /// attestation is recorded as a claim with that advisory; the hold is
    /// released. The item stays as it is (resolving it is the owner's
    /// separate decision).
    pub fn lift_quarantine(
        &self,
        hold_id: i64,
        generation: i64,
        at: DateTime<Utc>,
    ) -> Result<(), LiftError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let (batch_id, item_id) = quarantined_gen(&tx, hold_id, generation)?;
        // Reviews P228-C1, P229: no lift while a signed `go` (or a
        // single-phase `act`) of the item's run may still start or run on
        // the host, whatever its expiry.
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
        tx.execute(
            "INSERT INTO lift_claims(hold_id, quarantine_gen, advisory_seq, attestation, at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                hold_id,
                generation,
                latest.as_ref().map(|(s, _)| *s),
                LIFT_ATTESTATION,
                ts(at)
            ],
        )?;
        tx.execute(
            "UPDATE resource_holds SET state = 'released', released_at = ?2
             WHERE hold_id = ?1 AND state = 'quarantined'",
            params![hold_id, ts(at)],
        )?;
        event(
            &tx,
            &batch_id,
            &item_id,
            "lift",
            &format!(
                "owner claim: {LIFT_ATTESTATION} (hold {hold_id}, generation {generation}, latest advisory: {})",
                latest.as_ref().map_or("none", |(_, o)| o.as_str())
            ),
            at,
        )?;
        // Staged files (M6) become eligible for removal only once all of
        // the item's holds are released; there are none in v1.
        tx.commit()?;
        Ok(())
    }

    /// Lift claims for a hold: `(advisory outcome or none, attestation)`.
    pub fn lift_claims(&self, hold_id: i64) -> Result<Vec<(Option<String>, String)>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT q.outcome, l.attestation FROM lift_claims l
             LEFT JOIN quiescence_checks q ON q.seq = l.advisory_seq
             WHERE l.hold_id = ?1 ORDER BY l.seq",
        )?;
        let rows = stmt.query_map([hold_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}
