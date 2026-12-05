//! Starting checks. Each check takes its `started_seq` from one SQLite
//! sequence when it starts, with the catalog and scope revisions it runs
//! under (DESIGN 3.5).

use chrono::{DateTime, Utc};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use ud_core::evidence::CheckOrigin;

use crate::revisions::current_rev;
use crate::{Store, StoreError, scope, ts};

/// Which records a check covers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckScope {
    All,
    Records(Vec<String>),
    Host(String),
}

/// A started check. Observations appended through it carry its revisions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckHandle {
    pub check_id: i64,
    pub started_seq: i64,
    pub started_at: DateTime<Utc>,
    pub origin: CheckOrigin,
    pub scope: CheckScope,
    pub catalog_rev: i64,
    pub scope_rev: i64,
}

impl Store {
    /// Starts a check under the current catalog and saved scope.
    pub fn begin_check(
        &self,
        scope: CheckScope,
        origin: CheckOrigin,
        started_at: DateTime<Utc>,
    ) -> Result<CheckHandle, StoreError> {
        let scope_json =
            serde_json::to_string(&scope).map_err(|e| StoreError::Invalid(e.to_string()))?;
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        crate::revisions::reconcile(&tx)?;
        let catalog_rev = current_rev(&tx)?;
        if catalog_rev == 0 {
            return Err(StoreError::NoCatalog);
        }
        let scope_rev = scope::saved(&tx)?
            .map(|(rev, _)| rev)
            .ok_or(StoreError::ScopeNotSaved)?;
        tx.execute(
            "INSERT INTO checks(started_at, origin, scope, catalog_rev, scope_rev)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                ts(started_at),
                origin.as_str(),
                scope_json,
                catalog_rev,
                scope_rev
            ],
        )?;
        let check_id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(CheckHandle {
            check_id,
            started_seq: check_id,
            started_at,
            origin,
            scope,
            catalog_rev,
            scope_rev,
        })
    }

    /// Records that a check finished. Observations are complete on their
    /// own; this only marks the check row for display.
    pub fn finish_check(&self, h: &CheckHandle, at: DateTime<Utc>) -> Result<(), StoreError> {
        self.conn().execute(
            "UPDATE checks SET finished_at = ?2 WHERE check_id = ?1 AND finished_at IS NULL",
            params![h.check_id, ts(at)],
        )?;
        Ok(())
    }
}
