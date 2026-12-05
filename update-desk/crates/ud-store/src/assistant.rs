//! What the assistant's tool socket reads and writes (DESIGN 7.4): drafts
//! it proposes, cached release notes, and the launch a batch is delegated
//! to.

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::{Store, StoreError, parse_ts, ts};

/// One record of a proposed basket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DraftItem {
    pub record_id: String,
    /// The version the proposal is about, if it names one.
    pub target_version: Option<String>,
}

/// A basket the assistant proposed: not a plan, not a review, not an
/// approval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    pub id: i64,
    pub source: String,
    pub catalog_rev: i64,
    pub items: Vec<DraftItem>,
    pub note: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// Official notes for one version, as fetched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseNote {
    pub record_id: String,
    /// Where it came from (`UpstreamAdapter::notes_source`).
    pub source: String,
    pub version: String,
    pub url: String,
    pub body: String,
    pub fetched_at: DateTime<Utc>,
}

impl Store {
    /// Records a draft the assistant proposed; returns its id.
    pub fn add_draft(
        &self,
        catalog_rev: i64,
        items: &[DraftItem],
        note: Option<&str>,
        at: DateTime<Utc>,
    ) -> Result<i64, StoreError> {
        let items = serde_json::to_string(items).map_err(|e| StoreError::Invalid(e.to_string()))?;
        let conn = self.conn();
        conn.execute(
            "INSERT INTO drafts (source, catalog_rev, items, note, created_at) \
             VALUES ('assistant', ?1, ?2, ?3, ?4)",
            params![catalog_rev, items, note, ts(at)],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Every draft, oldest first.
    pub fn drafts(&self) -> Result<Vec<Draft>, StoreError> {
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT id, source, catalog_rev, items, note, created_at FROM drafts ORDER BY id",
        )?;
        let rows = st.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, String>(5)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, source, catalog_rev, items, note, created) = row?;
            out.push(Draft {
                id,
                source,
                catalog_rev,
                items: serde_json::from_str(&items)
                    .map_err(|_| StoreError::Corrupt("draft items".into()))?,
                note,
                created_at: parse_ts(&created)?,
            });
        }
        Ok(out)
    }

    /// One draft.
    pub fn draft(&self, id: i64) -> Result<Option<Draft>, StoreError> {
        let row = self
            .conn()
            .query_row(
                "SELECT id, source, catalog_rev, items, note, created_at FROM drafts WHERE id = ?1",
                [id],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, String>(5)?,
                    ))
                },
            )
            .optional()?;
        row.map(|(id, source, catalog_rev, items, note, created)| {
            Ok(Draft {
                id,
                source,
                catalog_rev,
                items: serde_json::from_str(&items)
                    .map_err(|_| StoreError::Corrupt("draft items".into()))?,
                note,
                created_at: parse_ts(&created)?,
            })
        })
        .transpose()
    }

    /// The owner dismissed a draft; returns whether it existed.
    pub fn dismiss_draft(&self, id: i64) -> Result<bool, StoreError> {
        Ok(self
            .conn()
            .execute("DELETE FROM drafts WHERE id = ?1", [id])?
            == 1)
    }

    /// What a successful fetch from `source` brought for `record_id`
    /// replaces everything cached from it before, so text a release no
    /// longer has goes too (review P61-C2). A failed fetch calls nothing.
    pub fn replace_release_notes(
        &self,
        record_id: &str,
        source: &str,
        notes: &[ReleaseNote],
    ) -> Result<(), StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM release_notes WHERE record_id = ?1 AND source = ?2",
            params![record_id, source],
        )?;
        for n in notes {
            tx.execute(
                "INSERT OR REPLACE INTO release_notes \
                 (record_id, source, version, url, body, fetched_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![record_id, source, n.version, n.url, n.body, ts(n.fetched_at)],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Removes notes for `record_id` from any source not in `sources`: the
    /// record no longer uses it (review P61-C2).
    pub fn retain_release_note_sources(
        &self,
        record_id: &str,
        sources: &[String],
    ) -> Result<usize, StoreError> {
        let conn = self.conn();
        let mut n = 0;
        let held: Vec<String> = {
            let mut q =
                conn.prepare("SELECT DISTINCT source FROM release_notes WHERE record_id = ?1")?;
            q.query_map([record_id], |r| r.get(0))?
                .collect::<Result<_, _>>()?
        };
        for s in held.iter().filter(|s| !sources.contains(s)) {
            n += conn.execute(
                "DELETE FROM release_notes WHERE record_id = ?1 AND source = ?2",
                params![record_id, s],
            )?;
        }
        Ok(n)
    }

    /// Every cached note for a record, oldest fetch first.
    pub fn release_notes(&self, record_id: &str) -> Result<Vec<ReleaseNote>, StoreError> {
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT record_id, source, version, url, body, fetched_at FROM release_notes \
             WHERE record_id = ?1 ORDER BY fetched_at, version",
        )?;
        let rows = st.query_map([record_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (record_id, source, version, url, body, fetched) = row?;
            out.push(ReleaseNote {
                record_id,
                source,
                version,
                url,
                body,
                fetched_at: parse_ts(&fetched)?,
            });
        }
        Ok(out)
    }
}
