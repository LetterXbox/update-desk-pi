//! Approved batches (DESIGN 4.4): one immutable snapshot per approval, its
//! canonical hash computed here, never taken from the caller.

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};
use ud_core::canonical::hex;
use ud_core::snapshot::{Snapshot, snapshot_sha256};

use crate::{Store, StoreError, ts};

/// Batch states that still hold their items (DESIGN 4.3 gate 6).
pub const NON_TERMINAL: [&str; 2] = ["approved", "running"];

#[derive(Debug, thiserror::Error)]
pub enum ApproveError {
    #[error("the plan {0:?} was re-rendered since; review it again")]
    Superseded(String),
    #[error("unknown plan {0:?}")]
    UnknownPlan(String),
    #[error("the snapshot names plan {snapshot:?}, not {requested:?}")]
    PlanMismatch { requested: String, snapshot: String },
    #[error("this plan was already approved with a different snapshot")]
    Conflict,
    #[error("{record:?} on {host:?} is already in an unfinished batch")]
    ItemBusy { host: String, record: String },
    #[error("the snapshot cannot be hashed: {0}")]
    Unhashable(String),
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl From<rusqlite::Error> for ApproveError {
    fn from(e: rusqlite::Error) -> Self {
        ApproveError::Store(e.into())
    }
}

/// A fresh random batch id, `b-YYYYMMDD-XXXXXXXX`.
pub fn new_batch_id(at: DateTime<Utc>) -> Result<String, StoreError> {
    let mut b = [0u8; 5];
    getrandom::fill(&mut b).map_err(|e| StoreError::Invalid(e.to_string()))?;
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut n = u64::from_be_bytes([0, 0, 0, b[0], b[1], b[2], b[3], b[4]]);
    let mut suffix = String::new();
    for _ in 0..8 {
        suffix.push(ALPHABET[(n % 32) as usize] as char);
        n /= 32;
    }
    Ok(format!("b-{}-{suffix}", at.format("%Y%m%d")))
}

impl Store {
    /// Stores the approval of `plan_id` as `snap` in one transaction and
    /// returns the batch id. Idempotent per plan: approving the same plan
    /// with the same snapshot again returns the same batch.
    pub fn approve(&self, plan_id: &str, snap: &Snapshot) -> Result<String, ApproveError> {
        if snap.plan_id != plan_id {
            return Err(ApproveError::PlanMismatch {
                requested: plan_id.to_owned(),
                snapshot: snap.plan_id.clone(),
            });
        }
        let sha = hex(&snapshot_sha256(snap).map_err(|e| ApproveError::Unhashable(e.to_string()))?);
        let json =
            serde_json::to_string(snap).map_err(|e| ApproveError::Unhashable(e.to_string()))?;
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let plan: Option<Option<String>> = tx
            .query_row(
                "SELECT superseded_at FROM plans WHERE plan_id = ?1",
                [plan_id],
                |r| r.get(0),
            )
            .optional()?;
        match plan {
            None => return Err(ApproveError::UnknownPlan(plan_id.to_owned())),
            Some(Some(_)) => return Err(ApproveError::Superseded(plan_id.to_owned())),
            Some(None) => {}
        }
        let existing: Option<(String, String)> = tx
            .query_row(
                "SELECT batch_id, snapshot_sha256 FROM batches WHERE plan_id = ?1",
                [plan_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((batch_id, existing_sha)) = existing {
            return if existing_sha == sha {
                Ok(batch_id)
            } else {
                Err(ApproveError::Conflict)
            };
        }
        // Gate 6: no (host, record) in another unfinished batch, counting
        // every effect-set member of an unpinned step as held too.
        // A member that is also updated in this batch is held once, by its
        // own item (review P16-C5); two update items for one record are
        // refused.
        let mut rows: Vec<(String, String, String)> = Vec::new();
        let mut seen = BTreeSet::new();
        for it in &snap.items {
            let key = (it.destination.host_id.clone(), it.record_id.clone());
            if !seen.insert(key) {
                return Err(ApproveError::ItemBusy {
                    host: it.destination.host_id.clone(),
                    record: it.record_id.clone(),
                });
            }
            rows.push((
                it.item_id.clone(),
                it.destination.host_id.clone(),
                it.record_id.clone(),
            ));
        }
        for it in &snap.items {
            let members = it.unpinned.iter().flat_map(|u| &u.effect_members);
            for (n, m) in members.enumerate() {
                if seen.insert((it.destination.host_id.clone(), m.record_id.clone())) {
                    rows.push((
                        format!("{}.m{}", it.item_id, n + 1),
                        it.destination.host_id.clone(),
                        m.record_id.clone(),
                    ));
                }
            }
        }
        for (_, host, record) in &rows {
            let busy = tx
                    .query_row(
                        "SELECT 1 FROM batch_items i JOIN batches b ON b.batch_id = i.batch_id
                         WHERE i.host_id = ?1 AND i.record_id = ?2 AND b.state IN ('approved', 'running')",
                        params![host, record],
                        |_| Ok(()),
                    )
                    .optional()?
                    .is_some();
            if busy {
                return Err(ApproveError::ItemBusy {
                    host: host.clone(),
                    record: record.clone(),
                });
            }
        }
        tx.execute(
            "INSERT INTO batches(batch_id, plan_id, snapshot_json, snapshot_sha256, approved_at, expires_at, state)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'approved')",
            params![
                snap.batch_id,
                plan_id,
                json,
                sha,
                ts(snap.approved_at),
                ts(snap.expires_at)
            ],
        )?;
        for (item_id, host, record) in &rows {
            tx.execute(
                "INSERT INTO batch_items(batch_id, item_id, host_id, record_id, state)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    snap.batch_id,
                    item_id,
                    host,
                    record,
                    if item_id.contains(".m") {
                        "member"
                    } else {
                        "pending"
                    }
                ],
            )?;
        }
        tx.commit()?;
        Ok(snap.batch_id.clone())
    }

    /// The stored snapshot and its hash, recomputed and compared with the
    /// stored one; a mismatch is corruption.
    pub fn load_snapshot(
        &self,
        batch_id: &str,
    ) -> Result<Option<(Snapshot, [u8; 32])>, StoreError> {
        let row: Option<(String, String)> = self
            .conn()
            .query_row(
                "SELECT snapshot_json, snapshot_sha256 FROM batches WHERE batch_id = ?1",
                [batch_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((json, stored)) = row else {
            return Ok(None);
        };
        let snap: Snapshot =
            serde_json::from_str(&json).map_err(|_| StoreError::Corrupt("snapshot".into()))?;
        let sha = snapshot_sha256(&snap).map_err(|_| StoreError::Corrupt("snapshot".into()))?;
        if hex(&sha) != stored {
            return Err(StoreError::Corrupt("snapshot hash mismatch".into()));
        }
        Ok(Some((snap, sha)))
    }

    /// The state of a batch.
    pub fn batch_state(&self, batch_id: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn()
            .query_row(
                "SELECT state FROM batches WHERE batch_id = ?1",
                [batch_id],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Records the owner's *Accept major target* decision (gate 3).
    pub fn accept_major(
        &self,
        record_id: &str,
        target_version: &str,
        at: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        self.conn().execute(
            "INSERT OR IGNORE INTO major_acceptances(record_id, target_version, accepted_at)
             VALUES (?1, ?2, ?3)",
            params![record_id, target_version, ts(at)],
        )?;
        Ok(())
    }

    /// Every recorded major-target acceptance, for the gates.
    pub fn major_acceptances(&self) -> Result<BTreeSet<(String, String)>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare("SELECT record_id, target_version FROM major_acceptances")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let mut out = BTreeSet::new();
        for r in rows {
            out.insert(r?);
        }
        Ok(out)
    }
}

/// A batch as listed on the Batches page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchSummary {
    pub batch_id: String,
    pub plan_id: String,
    pub state: String,
    pub approved_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub stop_requested: bool,
}

impl Store {
    /// Every batch, newest first.
    pub fn batches(&self) -> Result<Vec<BatchSummary>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT batch_id, plan_id, state, approved_at, expires_at, stop_requested_at IS NOT NULL
             FROM batches ORDER BY approved_at DESC, batch_id DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, bool>(5)?,
            ))
        })?;
        let mut out = Vec::new();
        for r in rows {
            let (batch_id, plan_id, state, a, e, stop_requested) = r?;
            out.push(BatchSummary {
                batch_id,
                plan_id,
                state,
                approved_at: crate::parse_ts(&a)?,
                expires_at: crate::parse_ts(&e)?,
                stop_requested,
            });
        }
        Ok(out)
    }

    /// An approved batch whose approval ran out before it started becomes
    /// `expired`, its items `not_started`. Returns whether it changed.
    pub fn expire_unstarted(&self, batch_id: &str, now: DateTime<Utc>) -> Result<bool, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let n = tx.execute(
            "UPDATE batches SET state = 'expired'
             WHERE batch_id = ?1 AND state = 'approved' AND expires_at <= ?2",
            params![batch_id, ts(now)],
        )?;
        if n == 1 {
            tx.execute(
                "UPDATE batch_items SET state = 'not_started', updated_at = ?2
                 WHERE batch_id = ?1 AND state = 'pending'",
                params![batch_id, ts(now)],
            )?;
        }
        tx.commit()?;
        Ok(n == 1)
    }
}
