use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};
use ud_core::system::Vector;

use crate::{Store, StoreError, parse_ts, ts};

/// One stored observation of a host's vector. An unusable one (the host
/// could not be represented as a vector) has a `reason` and an empty
/// vector, and backs no click.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredVector {
    pub seq: i64,
    pub host_id: String,
    pub enrolment_rev: i64,
    pub observed_at: DateTime<Utc>,
    pub vector: Vector,
    pub unusable: Option<String>,
}

const COLS: &str = "seq, host_id, enrolment_rev, observed_at, vector_json, reason";

type VectorRow = (i64, String, i64, String, Option<String>, Option<String>);

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<VectorRow> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
    ))
}

fn stored(raw: VectorRow) -> Result<StoredVector, StoreError> {
    let (seq, host_id, enrolment_rev, at, json, reason) = raw;
    let vector = match (&json, &reason) {
        (Some(j), None) => {
            let v: Vector =
                serde_json::from_str(j).map_err(|_| StoreError::Corrupt("system vector".into()))?;
            if !v.valid() {
                return Err(StoreError::Corrupt("system vector".into()));
            }
            v
        }
        (None, Some(_)) => Vector::default(),
        _ => return Err(StoreError::Corrupt("system vector".into())),
    };
    Ok(StoredVector {
        seq,
        host_id,
        enrolment_rev,
        observed_at: parse_ts(&at)?,
        vector,
        unusable: reason,
    })
}

pub(crate) fn vector_in(
    conn: &rusqlite::Connection,
    seq: i64,
) -> Result<Option<StoredVector>, StoreError> {
    conn.query_row(
        &format!("SELECT {COLS} FROM system_vectors WHERE seq = ?1"),
        [seq],
        row,
    )
    .optional()?
    .map(stored)
    .transpose()
}

impl Store {
    /// Records `host_id`'s vector as read under enrolment revision
    /// `enrolment_rev` at `at`: its sequence number.
    pub fn record_system_vector(
        &self,
        host_id: &str,
        enrolment_rev: i64,
        vector: &Vector,
        at: DateTime<Utc>,
    ) -> Result<i64, StoreError> {
        if !vector.valid() {
            return Err(StoreError::Invalid(
                "a system vector out of its rules".into(),
            ));
        }
        let json = serde_json::to_string(vector)
            .map_err(|e| StoreError::Invalid(format!("system vector: {e}")))?;
        let conn = self.conn();
        conn.execute(
            "INSERT INTO system_vectors(host_id, enrolment_rev, observed_at, vector_json)
             VALUES (?1, ?2, ?3, ?4)",
            params![host_id, enrolment_rev, ts(at), json],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Records that `host_id`'s packages were read at `at` but form no
    /// usable vector, and why: the host's earlier vector backs no click.
    pub fn record_unusable_system_vector(
        &self,
        host_id: &str,
        enrolment_rev: i64,
        reason: &str,
        at: DateTime<Utc>,
    ) -> Result<i64, StoreError> {
        if reason.is_empty() || reason.len() > 400 {
            return Err(StoreError::Invalid("an unusable vector's reason".into()));
        }
        let conn = self.conn();
        conn.execute(
            "INSERT INTO system_vectors(host_id, enrolment_rev, observed_at, reason)
             VALUES (?1, ?2, ?3, ?4)",
            params![host_id, enrolment_rev, ts(at), reason],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// The host's latest vector, if one was read.
    pub fn latest_system_vector(&self, host_id: &str) -> Result<Option<StoredVector>, StoreError> {
        self.conn()
            .query_row(
                &format!(
                    "SELECT {COLS} FROM system_vectors WHERE host_id = ?1 ORDER BY seq DESC LIMIT 1"
                ),
                [host_id],
                row,
            )
            .optional()?
            .map(stored)
            .transpose()
    }

    /// Vector `seq`.
    pub fn system_vector(&self, seq: i64) -> Result<Option<StoredVector>, StoreError> {
        vector_in(&self.conn(), seq)
    }
}

/// The host's latest system packages run, as its row shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemRunFacts {
    pub run_id: String,
    pub batch_id: String,
    pub state: String,
    pub outcome: Option<String>,
    pub detail: Option<String>,
    /// When it ended *needs decision*: what its plan would remove and hold
    /// back, from its report.
    pub blocked: Option<ud_core::system::Blocked>,
}

type RunFactsRow = (String, String, String, Option<String>, Option<String>);

impl Store {
    /// The latest run of `host_id`'s system packages row, if any.
    pub fn latest_system_run(&self, host_id: &str) -> Result<Option<SystemRunFacts>, StoreError> {
        let row: Option<RunFactsRow> = self
            .conn()
            .query_row(
                "SELECT r.run_id, r.batch_id, r.state, r.outcome, r.detail
                 FROM item_runs r JOIN click_items i
                   ON i.batch_id = r.batch_id AND i.item_id = r.item_id
                 WHERE i.kind = 'system' AND i.host_id = ?1
                 ORDER BY r.claimed_at DESC, r.run_id DESC LIMIT 1",
                [host_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        let Some((run_id, batch_id, state, outcome, detail)) = row else {
            return Ok(None);
        };
        let blocked = self
            .run_steps(&run_id)?
            .iter()
            .rev()
            .find(|s| s.kind == crate::STEP_REPORT)
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s.detail_json).ok())
            .and_then(|v| serde_json::from_value(v["steps"]["blocked"].clone()).ok())
            .filter(ud_core::system::Blocked::valid);
        Ok(Some(SystemRunFacts {
            run_id,
            batch_id,
            state,
            outcome,
            detail,
            blocked,
        }))
    }
}

pub(crate) fn tracked_in(
    conn: &rusqlite::Connection,
    cat: &ud_core::catalog::Catalog,
    host_id: &str,
) -> Result<Vec<ud_core::system::Tracked>, StoreError> {
    let Some((_, scope)) = crate::scope::saved(conn)? else {
        return Ok(Vec::new());
    };
    let latest = crate::enrolments::latest_in(conn, host_id)?;
    let enrolment_rev = latest.as_ref().map(|e| e.rev);
    let settings = cat
        .host(host_id)
        .map(ud_core::enrolment::settings_sha256)
        .unwrap_or_default();
    let mut accepted = std::collections::BTreeMap::new();
    for r in cat
        .records()
        .iter()
        .filter(|r| r.host == host_id && r.machine.is_some() && scope.in_scope(&r.id))
    {
        let sha = ud_core::checker::card_sha256(&r.to_toml());
        let answer =
            crate::card_checks::card_answer_in(conn, &r.id, &sha, enrolment_rev, &settings)?;
        let Some(a) = answer.filter(|a| a.state == "accepted") else {
            continue;
        };
        let class = match (r.machine.as_ref(), latest.as_ref()) {
            (Some(m), _) if ud_core::checker::install_root(m).is_none() => {
                ud_core::system::TrackedClass::System
            }
            (Some(m), Some(e)) => a
                .input_json
                .as_deref()
                .and_then(|j| serde_json::from_str::<ud_core::checker::CheckInput>(j).ok())
                .and_then(|i| i.evidence.host)
                .and_then(|h| ud_core::checker::item_account(m, &h, &e.enrolment).ok())
                .map_or(ud_core::system::TrackedClass::Unknown, |c| match c {
                    ud_core::checker::ItemAccount::Root(_) => ud_core::system::TrackedClass::System,
                    ud_core::checker::ItemAccount::User(n) => {
                        ud_core::system::TrackedClass::User(n)
                    }
                }),
            _ => ud_core::system::TrackedClass::Unknown,
        };
        accepted.insert(r.id.clone(), class);
    }
    Ok(ud_core::system::tracked(cat, host_id, |r| {
        accepted.get(&r.id).cloned()
    }))
}

impl Store {
    /// The host's tracked apt items a system click freezes: the records of
    /// `cat` on `host_id` in the saved scope whose current card the checker
    /// accepted under the host's current enrolment.
    pub fn system_tracked(
        &self,
        cat: &ud_core::catalog::Catalog,
        host_id: &str,
    ) -> Result<Vec<ud_core::system::Tracked>, StoreError> {
        tracked_in(&self.conn(), cat, host_id)
    }
}
