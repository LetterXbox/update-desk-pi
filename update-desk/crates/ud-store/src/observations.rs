//! Append-only observations and publication (DESIGN 3.2, 3.5).
//!
//! The published observation for `(record, axis)` is the one with the
//! greatest `started_seq` whose `probe_rev` equals the record's probe
//! revision in the current catalog, provided the record is in the saved
//! scope and it was made after any adoption of the state directory
//! (DESIGN 5.7). Start order decides, never finish order or wall time.

use rusqlite::{OptionalExtension, Row, params};
use ud_core::evidence::{Axis, NewObservation, ObsState, Observation, ReadingSource};
use ud_core::version::Release;

use crate::checks::CheckHandle;
use crate::revisions::current_rev;
use crate::{Store, StoreError, parse_ts, scope, ts};

const COLUMNS: &str = "seq, check_id, record_id, axis, catalog_rev, probe_rev, scope_rev,
    started_seq, started_at, finished_at, origin, adapter, target, state, parsed_version,
    observed_path, extra_json, error_class, raw_sha256";

fn corrupt(what: &str) -> StoreError {
    StoreError::Corrupt(format!("observation {what}"))
}

fn from_row(r: &Row<'_>) -> Result<Result<Observation, StoreError>, rusqlite::Error> {
    let axis: String = r.get(3)?;
    let state: String = r.get(13)?;
    let origin: String = r.get(10)?;
    let extra: Option<String> = r.get(16)?;
    let started_at: String = r.get(8)?;
    let finished_at: String = r.get(9)?;
    let build = || -> Result<Observation, StoreError> {
        let axis: Axis = axis.parse().map_err(|_| corrupt("axis"))?;
        // The extra column holds an upstream observation's releases, or an
        // OS row's claim on the installed axis (DESIGN 3.7.3).
        let (releases, os): (Vec<Release>, Option<ud_core::evidence::OsClaim>) = match (extra, axis)
        {
            (None, _) => (Vec::new(), None),
            (Some(j), Axis::Installed) => (
                Vec::new(),
                Some(serde_json::from_str(&j).map_err(|_| corrupt("OS claim"))?),
            ),
            (Some(j), _) => (
                serde_json::from_str(&j).map_err(|_| corrupt("releases"))?,
                None,
            ),
        };
        Ok(Observation {
            seq: r.get(0)?,
            check_id: r.get(1)?,
            catalog_rev: r.get(4)?,
            probe_rev: r.get(5)?,
            scope_rev: r.get(6)?,
            started_seq: r.get(7)?,
            started_at: parse_ts(&started_at)?,
            origin: origin.parse().map_err(|_| corrupt("origin"))?,
            obs: NewObservation {
                record_id: r.get(2)?,
                axis,
                adapter: r.get(11)?,
                target: r.get(12)?,
                state: state.parse().map_err(|_| corrupt("state"))?,
                parsed_version: r.get(14)?,
                observed_path: r.get(15)?,
                releases,
                error_class: r.get(17)?,
                raw_sha256: r.get(18)?,
                finished_at: parse_ts(&finished_at)?,
                os,
            },
        })
    };
    Ok(build())
}

/// Checks an observation's shape and returns its extra column: an
/// upstream observation's releases, or an OS row's claim.
fn checked_extra(o: &NewObservation) -> Result<Option<String>, StoreError> {
    if !o.state.valid_for(o.axis) {
        return Err(StoreError::Invalid(format!(
            "state {} is not valid on the {} axis",
            o.state, o.axis
        )));
    }
    if o.axis != Axis::Upstream && !o.releases.is_empty() {
        return Err(StoreError::Invalid(
            "releases on a non-upstream axis".into(),
        ));
    }
    if o.state != ObsState::Fetched && !o.releases.is_empty() {
        return Err(StoreError::Invalid("releases without a fetch".into()));
    }
    if o.os.is_some() && o.axis != Axis::Installed {
        return Err(StoreError::Invalid(
            "an OS claim on a non-installed axis".into(),
        ));
    }
    Ok(if let Some(c) = &o.os {
        Some(serde_json::to_string(c).map_err(|e| StoreError::Invalid(e.to_string()))?)
    } else if o.releases.is_empty() {
        None
    } else {
        Some(serde_json::to_string(&o.releases).map_err(|e| StoreError::Invalid(e.to_string()))?)
    })
}

/// The probe revision a version-2 card's observations carry: none of a
/// record's probe revisions is 0, so DESIGN 3.5's publication never
/// returns them. They are read only by the checker run that names them
/// (PLAN Task 27b, **designer's call**).
pub(crate) const CARD_PROBE_REV: i64 = 0;

/// Appends a checker run's observations in `tx` (PLAN Task 27b): one
/// `checks` row of origin `card_check`, started when the run was claimed
/// and finished at `at`, and each observation in it. Returns their
/// sequence numbers in order. Nothing is written without a saved scope or
/// a catalog (a check row needs both revisions).
pub(crate) fn append_card_check(
    tx: &rusqlite::Transaction<'_>,
    record_id: &str,
    started_at: chrono::DateTime<chrono::Utc>,
    at: chrono::DateTime<chrono::Utc>,
    obs: &[(NewObservation, ReadingSource)],
) -> Result<Option<Vec<i64>>, StoreError> {
    let Some((scope_rev, _)) = scope::saved(tx)? else {
        return Ok(None);
    };
    let catalog_rev = current_rev(tx)?;
    if catalog_rev == 0 {
        return Ok(None);
    }
    let origin = ud_core::evidence::CheckOrigin::CardCheck;
    let scope_json = serde_json::to_string(&crate::CheckScope::Records(vec![record_id.to_owned()]))
        .map_err(|e| StoreError::Invalid(e.to_string()))?;
    tx.execute(
        "INSERT INTO checks(started_at, origin, scope, catalog_rev, scope_rev, finished_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            ts(started_at),
            origin.as_str(),
            scope_json,
            catalog_rev,
            scope_rev,
            ts(at)
        ],
    )?;
    let check_id = tx.last_insert_rowid();
    let mut out = Vec::new();
    for (o, source) in obs {
        if o.record_id != record_id {
            return Err(StoreError::Invalid(
                "an observation of another record".into(),
            ));
        }
        let extra = checked_extra(o)?;
        tx.execute(
            &format!(
                "INSERT INTO observations({COLUMNS}) VALUES
                 (NULL, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)"
            ),
            params![
                check_id,
                o.record_id,
                o.axis.as_str(),
                catalog_rev,
                CARD_PROBE_REV,
                scope_rev,
                check_id,
                ts(started_at),
                ts(o.finished_at),
                origin.as_str(),
                o.adapter,
                o.target,
                o.state.as_str(),
                o.parsed_version,
                o.observed_path,
                extra,
                o.error_class,
                o.raw_sha256,
            ],
        )?;
        let seq = tx.last_insert_rowid();
        classify_in(tx, seq, *source, at)?;
        out.push(seq);
    }
    Ok(Some(out))
}

/// The durable evidence class of a stored reading (reviews P302 §3 and
/// P304-C2 to C5), written in the observation's own transaction by every
/// path that stores one, from the [`ReadingSource`] the path must supply:
/// an observation can never be durable or visible without it, and its
/// class never depends on the policy at storage time. A reading of any axis
/// is classified exactly when its source says it came through the transport
/// login of a host then declared to run without a root wrapper, under the
/// revision in force when the acquisition started (review P305-C1).
fn classify_in(
    conn: &rusqlite::Connection,
    seq: i64,
    source: ReadingSource,
    at: chrono::DateTime<chrono::Utc>,
) -> Result<(), StoreError> {
    // Review P305-C1: every axis, by its own reading's source.
    if let Some(rev) = source.wrapperless_rev() {
        conn.execute(
            "INSERT INTO observation_evidence(seq, class, policy_rev, recorded_at)
             VALUES (?1, 'wrapperless_transport', ?2, ?3)",
            params![seq, rev, ts(at)],
        )?;
    }
    Ok(())
}

/// One observation by its sequence number, if it was made after any
/// adoption of the state directory (DESIGN 5.7).
pub(crate) fn current_by_seq(
    conn: &rusqlite::Connection,
    seq: i64,
) -> Result<Option<Observation>, StoreError> {
    let floor = crate::adopt::evidence_floor(conn)?;
    if seq <= floor {
        return Ok(None);
    }
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM observations WHERE seq = ?1"),
        [seq],
        from_row,
    )
    .optional()?
    .transpose()
}

/// An observation's evidence class (review P302 §3): read through the
/// transport login of a host declared to run without a root wrapper, under
/// this admission policy revision, classified at this time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportEvidence {
    pub policy_rev: i64,
    pub recorded_at: chrono::DateTime<chrono::Utc>,
}

impl Store {
    /// Observation `seq`'s evidence class, if it has one.
    pub fn transport_evidence(&self, seq: i64) -> Result<Option<TransportEvidence>, StoreError> {
        let row: Option<(i64, String)> = self
            .conn()
            .query_row(
                "SELECT policy_rev, recorded_at FROM observation_evidence WHERE seq = ?1",
                [seq],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        row.map(|(policy_rev, at)| {
            Ok(TransportEvidence {
                policy_rev,
                recorded_at: parse_ts(&at)?,
            })
        })
        .transpose()
    }

    /// Appends one observation for a started check. The record must have a
    /// probe on that axis in the check's catalog revision; the observation
    /// takes that probe revision.
    /// `source` is where the reading was acquired, fixed before it started
    /// (review P304): required, so no path stores an observation without
    /// it, and its durable class is written with it.
    pub fn append_observation(
        &self,
        h: &CheckHandle,
        o: NewObservation,
        source: ReadingSource,
    ) -> Result<i64, StoreError> {
        self.append_inner(h, o, None, source)?
            .ok_or_else(|| StoreError::Invalid("observation not appended".into()))
    }

    /// [`Store::append_observation`] for a result produced by a frozen
    /// probe (batch verification): appended only when the check's probe
    /// revision for the record is `probe_rev`, the revision the probe was
    /// frozen under; otherwise nothing is written and `None` is returned
    /// (review P17-C7). The probe revision covers the destination too.
    pub fn append_observation_for_probe(
        &self,
        h: &CheckHandle,
        o: NewObservation,
        probe_rev: i64,
        source: ReadingSource,
    ) -> Result<Option<i64>, StoreError> {
        self.append_inner(h, o, Some(probe_rev), source)
    }

    fn append_inner(
        &self,
        h: &CheckHandle,
        o: NewObservation,
        require_probe_rev: Option<i64>,
        source: ReadingSource,
    ) -> Result<Option<i64>, StoreError> {
        let extra = checked_extra(&o)?;
        let mut conn = self.conn();
        // Review P304-C2: the observation and its evidence class in one
        // transaction.
        let conn = conn.transaction()?;
        let probe_rev: i64 = conn
            .query_row(
                "SELECT probe_rev FROM record_probes
                 WHERE catalog_rev = ?1 AND record_id = ?2 AND axis = ?3",
                params![h.catalog_rev, o.record_id, o.axis.as_str()],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| {
                StoreError::Invalid(format!(
                    "record {:?} has no {} probe in catalog revision {}",
                    o.record_id, o.axis, h.catalog_rev
                ))
            })?;
        if require_probe_rev.is_some_and(|r| r != probe_rev) {
            return Ok(None);
        }
        conn.execute(
            &format!(
                "INSERT INTO observations({COLUMNS}) VALUES
                 (NULL, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)"
            ),
            params![
                h.check_id,
                o.record_id,
                o.axis.as_str(),
                h.catalog_rev,
                probe_rev,
                h.scope_rev,
                h.started_seq,
                ts(h.started_at),
                ts(o.finished_at),
                h.origin.as_str(),
                o.adapter,
                o.target,
                o.state.as_str(),
                o.parsed_version,
                o.observed_path,
                extra,
                o.error_class,
                o.raw_sha256,
            ],
        )?;
        let seq = conn.last_insert_rowid();
        classify_in(&conn, seq, source, o.finished_at)?;
        conn.commit()?;
        Ok(Some(seq))
    }

    /// The published observation for `(record, axis)`, if any.
    pub fn published(
        &self,
        record_id: &str,
        axis: Axis,
    ) -> Result<Option<Observation>, StoreError> {
        published_in(&self.conn(), record_id, axis)
    }

    /// Every observation for `(record, axis)`, newest started first.
    pub fn history(&self, record_id: &str, axis: Axis) -> Result<Vec<Observation>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {COLUMNS} FROM observations WHERE record_id = ?1 AND axis = ?2
             ORDER BY started_seq DESC, seq DESC"
        ))?;
        let rows = stmt.query_map(params![record_id, axis.as_str()], from_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r??);
        }
        Ok(out)
    }
}

/// [`Store::published`] on a given connection or transaction.
pub(crate) fn published_in(
    conn: &rusqlite::Connection,
    record_id: &str,
    axis: Axis,
) -> Result<Option<Observation>, StoreError> {
    match scope::saved(conn)? {
        Some((_, set)) if set.in_scope(record_id) => {}
        _ => return Ok(None),
    }
    let rev = current_rev(conn)?;
    // Observations from before an adoption are history (DESIGN 5.7).
    let floor = crate::adopt::evidence_floor(conn)?;
    let row = conn
        .query_row(
            &format!(
                "SELECT {COLUMNS} FROM observations
                 WHERE record_id = ?1 AND axis = ?2 AND seq > ?4 AND probe_rev = (
                     SELECT probe_rev FROM record_probes
                     WHERE catalog_rev = ?3 AND record_id = ?1 AND axis = ?2)
                 ORDER BY started_seq DESC, seq DESC LIMIT 1"
            ),
            params![record_id, axis.as_str(), rev, floor],
            from_row,
        )
        .optional()?;
    row.transpose()
}
