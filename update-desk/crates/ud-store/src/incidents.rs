//! Incident records (PLAN Task 33 Batch 1; DESIGN 15.2.8 step 5): what a
//! failed verification saves before anything restores, `ud-incident/1`.
//!
//! The record is the desk's data ([`ud_core::incident::IncidentRecord`]);
//! the store keeps it as JSON, one per run. It is saved before any
//! restore, updated once more with the restore's results, and then final.
//! A record that cannot be saved stops the run: the desk makes it
//! uncertain and quarantines its lock ([`Store::run_uncertain`]), and
//! nothing restores.

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};

use crate::runs::{RUN_RUNNING, quarantine, run_in};
use crate::{Store, StoreError, parse_ts, ts};

/// A stored incident record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredIncident {
    pub incident_id: String,
    pub run_id: String,
    pub record_json: String,
    pub saved_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

impl Store {
    /// Saves a run's incident record, before anything restores. Refused for
    /// a run that already has one.
    pub fn save_incident(
        &self,
        incident_id: &str,
        run_id: &str,
        record_json: &str,
        at: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        crate::faults::incident_save()?;
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO incident_records(incident_id, run_id, schema, record_json, saved_at)
             VALUES (?1, ?2, 'ud-incident/1', ?3, ?4)",
            params![incident_id, run_id, record_json, ts(at)],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Replaces the record of a run's incident with `record_json` and makes
    /// it final (the restore's results added). `false` if it was final
    /// already, or there is none.
    pub fn finish_incident(
        &self,
        run_id: &str,
        record_json: &str,
        at: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        let n = self.conn().execute(
            "UPDATE incident_records SET record_json = ?2, finished_at = ?3
             WHERE run_id = ?1 AND finished_at IS NULL",
            params![run_id, record_json, ts(at)],
        )?;
        Ok(n == 1)
    }

    /// The run's incident record, if it has one.
    pub fn incident_of_run(&self, run_id: &str) -> Result<Option<StoredIncident>, StoreError> {
        let row: Option<(String, String, String, String, Option<String>)> = self
            .conn()
            .query_row(
                "SELECT incident_id, run_id, record_json, saved_at, finished_at
                 FROM incident_records WHERE run_id = ?1",
                [run_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        row.map(|(incident_id, run_id, record_json, saved, finished)| {
            Ok(StoredIncident {
                incident_id,
                run_id,
                record_json,
                saved_at: parse_ts(&saved)?,
                finished_at: finished.as_deref().map(parse_ts).transpose()?,
            })
        })
        .transpose()
    }

    /// A running run the desk cannot record safely (DESIGN 15.2.8 step 5:
    /// its incident record could not be saved) becomes *uncertain*, its
    /// holds quarantined, as a command's uncertainty does
    /// ([`Store::command_uncertain`]). `false` if it was not running.
    pub fn run_uncertain(
        &self,
        run_id: &str,
        reason: &str,
        at: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let Some(run) = run_in(&tx, run_id)? else {
            return Ok(false);
        };
        if run.state != RUN_RUNNING {
            return Ok(false);
        }
        let reason = crate::run_record::labelled_in(&tx, run_id, reason)?;
        tx.execute(
            "UPDATE item_runs SET state = 'uncertain', detail = ?2 WHERE run_id = ?1",
            params![run_id, reason],
        )?;
        quarantine(&tx, &run.batch_id, &run.item_id, &reason)?;
        crate::exec::event(&tx, &run.batch_id, &run.item_id, "uncertain", &reason, at)?;
        tx.commit()?;
        Ok(true)
    }
}
