//! Retired records (DESIGN 3.7.6).

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};
use ud_core::catalog::{Catalog, CatalogSources};
use ud_core::retirement::{Retirement, references};
use ud_core::templates::ProbeRegistry;

use crate::batches::NON_TERMINAL;
use crate::revisions::{current_rev, load_sources, save_catalog_tx};
use crate::{Actor, Store, StoreError, scope, ts};

fn parse_ts(s: &str) -> Result<DateTime<Utc>, StoreError> {
    DateTime::parse_from_rfc3339(s)
        .map(|t| t.with_timezone(&Utc))
        .map_err(|e| StoreError::Corrupt(format!("retired_on: {e}")))
}

impl Store {
    /// Retires a record: in one transaction it checks that nothing refers
    /// to it and no unfinished batch holds it, saves a catalog revision
    /// without it, drops its decision from the saved scope and records
    /// why. Returns the new catalog revision.
    pub fn retire_record(
        &self,
        record_id: &str,
        reason: &str,
        actor: Actor,
        expected_rev: i64,
        at: DateTime<Utc>,
    ) -> Result<i64, StoreError> {
        self.run_catalog_write_hook();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let current = current_rev(&tx)?;
        if current != expected_rev {
            return Err(StoreError::Conflict {
                expected: expected_rev,
                current,
            });
        }
        let (_, cat) =
            load_sources(&tx, current)?.ok_or_else(|| StoreError::Invalid("no catalog".into()))?;
        let record = cat
            .record(record_id)
            .ok_or_else(|| StoreError::Invalid(format!("unknown record {record_id}")))?;
        let retirement = Retirement::of(record, reason, at).map_err(StoreError::Invalid)?;
        let refs = references(&cat, record_id);
        if !refs.is_empty() {
            return Err(StoreError::Invalid(format!(
                "{record_id} cannot be retired while other records refer to it: {}",
                refs.join("; ")
            )));
        }
        let held: Option<String> = tx
            .query_row(
                &format!(
                    "SELECT b.batch_id FROM batch_items i JOIN batches b ON b.batch_id = i.batch_id
                     WHERE i.host_id = ?1 AND i.record_id = ?2 AND b.state IN ({})
                     LIMIT 1",
                    NON_TERMINAL.map(|s| format!("'{s}'")).join(", ")
                ),
                params![record.host, record_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(b) = held {
            return Err(StoreError::Invalid(format!(
                "{record_id} cannot be retired while batch {b} holds it"
            )));
        }
        let src = CatalogSources {
            hosts: cat.to_sources().hosts,
            records: cat
                .records()
                .iter()
                .filter(|r| r.id != record_id)
                .map(|r| r.to_toml())
                .collect(),
        };
        let next = Catalog::from_sources(&src, &ProbeRegistry::builtin())
            .map_err(|e| StoreError::Invalid(e.to_string()))?;
        let rev = save_catalog_tx(&tx, &next, actor, expected_rev)?;
        if let Some((scope_rev, mut set)) = scope::saved(&tx)?
            && set.get(record_id).is_some()
        {
            set.remove(record_id);
            scope::insert_rev(&tx, scope_rev + 1, actor, &set)?;
        }
        let installed = retirement.installed.as_ref().map(|t| t.to_string());
        tx.execute(
            "INSERT OR REPLACE INTO retirements
                 (record_id, host_id, retired_on, reason, installed, catalog_rev)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                retirement.record_id,
                retirement.host,
                ts(at),
                retirement.reason,
                installed,
                rev
            ],
        )?;
        tx.commit()?;
        Ok(rev)
    }

    /// Every retirement, oldest first.
    pub fn retirements(&self) -> Result<Vec<Retirement>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT record_id, host_id, retired_on, reason, installed
             FROM retirements ORDER BY retired_on, record_id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|(record_id, host, at, reason, installed)| {
                Ok(Retirement {
                    record_id,
                    host,
                    retired_on: parse_ts(&at)?,
                    reason,
                    installed: installed
                        .map(|s| {
                            s.parse::<toml::Table>()
                                .map_err(|e| StoreError::Corrupt(format!("retirement: {e}")))
                        })
                        .transpose()?,
                })
            })
            .collect()
    }
}
