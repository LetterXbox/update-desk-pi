//! Check schedule revisions (DESIGN 3.4). Unset by default; the timezone is
//! always the owner's explicit IANA choice.

use chrono::{DateTime, NaiveTime, Utc};
use chrono_tz::Tz;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::{Actor, Store, StoreError, ts};

/// What the owner submits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleSpec {
    pub time_of_day: NaiveTime,
    /// An IANA zone name such as `Europe/Berlin`.
    pub tz: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Schedule {
    /// No schedule; `rev` is 0 on a fresh store.
    Unset { rev: i64 },
    Daily {
        time_of_day: NaiveTime,
        tz: Tz,
        enabled: bool,
        rev: i64,
    },
}

impl Schedule {
    pub fn rev(&self) -> i64 {
        match self {
            Schedule::Unset { rev } | Schedule::Daily { rev, .. } => *rev,
        }
    }
}

/// Accepts canonical IANA names only: `Area/Location` (or `UTC`), as
/// listed by chrono-tz. Abbreviations, offsets and paths are refused.
fn parse_tz(name: &str) -> Result<Tz, StoreError> {
    let bad = || StoreError::Invalid(format!("unknown IANA timezone {name:?}"));
    if name.is_empty() || name.contains("..") || name.starts_with('/') {
        return Err(bad());
    }
    let tz: Tz = name.parse().map_err(|_| bad())?;
    if tz.name() != name {
        return Err(bad());
    }
    Ok(tz)
}

fn from_row(rev: i64, spec: Option<String>) -> Result<Schedule, StoreError> {
    match spec {
        None => Ok(Schedule::Unset { rev }),
        Some(json) => {
            let s: ScheduleSpec = serde_json::from_str(&json)
                .map_err(|e| StoreError::Corrupt(format!("schedule rev {rev}: {e}")))?;
            let tz = parse_tz(&s.tz)
                .map_err(|_| StoreError::Corrupt(format!("schedule rev {rev}: tz")))?;
            Ok(Schedule::Daily {
                time_of_day: s.time_of_day,
                tz,
                enabled: s.enabled,
                rev,
            })
        }
    }
}

impl Store {
    pub fn schedule(&self) -> Result<Schedule, StoreError> {
        let row: Option<(i64, Option<String>)> = self
            .conn()
            .query_row(
                "SELECT rev, spec FROM schedule_revs ORDER BY rev DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match row {
            None => Ok(Schedule::Unset { rev: 0 }),
            Some((rev, spec)) => from_row(rev, spec),
        }
    }

    /// Sets (`Some`) or unsets (`None`) the schedule if `expected_rev` is
    /// current, recording `at` as the revision time. The scheduler ignores
    /// due instants at or before it.
    pub fn set_schedule_at(
        &self,
        spec: Option<ScheduleSpec>,
        actor: Actor,
        expected_rev: i64,
        at: DateTime<Utc>,
    ) -> Result<Schedule, StoreError> {
        if let Some(s) = &spec {
            parse_tz(&s.tz)?;
        }
        let json = spec
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| StoreError::Invalid(e.to_string()))?;
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let current: i64 =
            tx.query_row("SELECT COALESCE(MAX(rev), 0) FROM schedule_revs", [], |r| {
                r.get(0)
            })?;
        if current != expected_rev {
            return Err(StoreError::Conflict {
                expected: expected_rev,
                current,
            });
        }
        let rev = current + 1;
        tx.execute(
            "INSERT INTO schedule_revs(rev, created_at, actor, spec) VALUES (?1, ?2, ?3, ?4)",
            params![rev, ts(at), actor.as_str(), json],
        )?;
        tx.commit()?;
        from_row(rev, json)
    }
}

/// One scheduler decision about a due instant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleRun {
    pub due_at: DateTime<Utc>,
    pub schedule_rev: i64,
    /// `scheduled`, `catch_up` or `missed`.
    pub outcome: String,
    pub check_id: Option<i64>,
}

impl Store {
    /// When schedule revision `rev` was saved.
    pub fn schedule_set_at(&self, rev: i64) -> Result<Option<DateTime<Utc>>, StoreError> {
        let at: Option<String> = self
            .conn()
            .query_row(
                "SELECT created_at FROM schedule_revs WHERE rev = ?1",
                [rev],
                |r| r.get(0),
            )
            .optional()?;
        at.as_deref().map(crate::parse_ts).transpose()
    }

    /// Records what happened to a due instant. A due instant is handled at
    /// most once.
    pub fn record_schedule_run(
        &self,
        run: &ScheduleRun,
        at: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        Ok(self.conn().execute(
            "INSERT OR IGNORE INTO schedule_runs(due_at, schedule_rev, outcome, check_id, recorded_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![ts(run.due_at), run.schedule_rev, run.outcome, run.check_id, ts(at)],
        )? == 1)
    }

    /// The latest due instant the scheduler handled.
    pub fn last_handled_due(&self) -> Result<Option<DateTime<Utc>>, StoreError> {
        let at: Option<String> =
            self.conn()
                .query_row("SELECT MAX(due_at) FROM schedule_runs", [], |r| r.get(0))?;
        at.as_deref().map(crate::parse_ts).transpose()
    }

    pub fn schedule_runs(&self) -> Result<Vec<ScheduleRun>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT due_at, schedule_rev, outcome, check_id FROM schedule_runs ORDER BY due_at",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (due, schedule_rev, outcome, check_id) = row?;
            out.push(ScheduleRun {
                due_at: crate::parse_ts(&due)?,
                schedule_rev,
                outcome,
                check_id,
            });
        }
        Ok(out)
    }
}
