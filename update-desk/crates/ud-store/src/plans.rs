//! Rendered plans (DESIGN 4.1). Each render is stored whole, and saving a
//! new one supersedes every earlier plan in the same transaction, so at most
//! one plan is current and a superseded `plan_id` can never be approved.

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};
use ud_core::evidence::Axis;
use ud_core::plan::RenderedPlan;

use crate::{Store, StoreError, parse_ts, ts};

/// A stored plan and whether a later render superseded it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredPlan {
    pub plan: RenderedPlan,
    pub superseded_at: Option<DateTime<Utc>>,
}

/// What a render read: the catalog and scope revisions, and per record and
/// axis the published observation and probe revision. Saving the plan
/// re-reads them in the same transaction and refuses if any changed while
/// the render waited on downloads (review P15-C1).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlanInputs {
    pub catalog_rev: i64,
    pub scope_rev: i64,
    /// `(record, axis, published observation seq, probe_rev)`.
    pub reads: Vec<(String, Axis, Option<i64>, Option<i64>)>,
    /// Each rendered record's open remedy obligation ids, which also
    /// decide whether it renders from its remedy (review P85-C1).
    pub obligations: Vec<(String, Vec<i64>)>,
}

#[derive(Debug, thiserror::Error)]
pub enum SavePlanError {
    #[error("the catalog, scope or evidence changed while rendering; review again")]
    InputsChanged,
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// A fresh random plan id: `plan-` and 32 hex digits.
pub fn new_plan_id() -> Result<String, StoreError> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| StoreError::Invalid(e.to_string()))?;
    Ok(format!(
        "plan-{}",
        b.iter().map(|x| format!("{x:02x}")).collect::<String>()
    ))
}

impl Store {
    /// Saves `plan` as the current plan, superseding every earlier one.
    pub fn save_plan(&self, plan: &RenderedPlan) -> Result<(), StoreError> {
        let json = serde_json::to_string(plan).map_err(|e| StoreError::Invalid(e.to_string()))?;
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE plans SET superseded_at = ?1 WHERE superseded_at IS NULL",
            [ts(plan.rendered_at)],
        )?;
        tx.execute(
            "INSERT INTO plans(plan_id, catalog_rev, created_at, plan_json) VALUES (?1, ?2, ?3, ?4)",
            params![plan.plan_id, plan.catalog_rev, ts(plan.rendered_at), json],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// As [`Store::save_plan`], but only if `inputs` still hold, checked in
    /// the same transaction.
    pub fn save_plan_checked(
        &self,
        plan: &RenderedPlan,
        inputs: &PlanInputs,
    ) -> Result<(), SavePlanError> {
        let json = serde_json::to_string(plan).map_err(|e| StoreError::Invalid(e.to_string()))?;
        let mut conn = self.conn();
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(StoreError::from)?;
        let scope_rev = crate::scope::saved(&tx)?.map_or(0, |(r, _)| r);
        let same = crate::revisions::current_rev(&tx)? == inputs.catalog_rev
            && scope_rev == inputs.scope_rev
            && inputs
                .reads
                .iter()
                .try_fold(true, |ok, (record, axis, seq, rev)| {
                    Ok::<_, StoreError>(
                        ok && crate::observations::published_in(&tx, record, *axis)?.map(|o| o.seq)
                            == *seq
                            && crate::revisions::probe_rev_in(&tx, record, *axis)? == *rev,
                    )
                })?
            && inputs
                .obligations
                .iter()
                .try_fold(true, |ok, (record, ids)| {
                    let mut q = tx.prepare(
                        "SELECT id FROM remedy_obligations
                         WHERE record_id = ?1 AND cleared_by IS NULL ORDER BY id",
                    )?;
                    let now: Vec<i64> = q
                        .query_map([record], |r| r.get(0))?
                        .collect::<Result<_, _>>()?;
                    Ok::<_, StoreError>(ok && now == *ids)
                })?;
        if !same {
            return Err(SavePlanError::InputsChanged);
        }
        tx.execute(
            "UPDATE plans SET superseded_at = ?1 WHERE superseded_at IS NULL",
            [ts(plan.rendered_at)],
        )
        .map_err(StoreError::from)?;
        tx.execute(
            "INSERT INTO plans(plan_id, catalog_rev, created_at, plan_json) VALUES (?1, ?2, ?3, ?4)",
            params![plan.plan_id, plan.catalog_rev, ts(plan.rendered_at), json],
        )
        .map_err(StoreError::from)?;
        tx.commit().map_err(StoreError::from)?;
        Ok(())
    }

    pub fn plan(&self, plan_id: &str) -> Result<Option<StoredPlan>, StoreError> {
        let row: Option<(String, Option<String>)> = self
            .conn()
            .query_row(
                "SELECT plan_json, superseded_at FROM plans WHERE plan_id = ?1",
                [plan_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        row.map(|(json, sup)| {
            Ok(StoredPlan {
                plan: serde_json::from_str(&json)
                    .map_err(|_| StoreError::Corrupt("plan".into()))?,
                superseded_at: sup.as_deref().map(parse_ts).transpose()?,
            })
        })
        .transpose()
    }

    /// Whether `plan_id` is the current, unsuperseded plan.
    pub fn plan_is_current(&self, plan_id: &str) -> Result<bool, StoreError> {
        Ok(self
            .conn()
            .query_row(
                "SELECT 1 FROM plans WHERE plan_id = ?1 AND superseded_at IS NULL",
                [plan_id],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }
}
