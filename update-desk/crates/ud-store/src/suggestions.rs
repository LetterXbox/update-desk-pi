//! Unsaved suggestions and the owner's trust in their proposed commands.
//! Template tables are stored as canonical TOML, proposed commands as JSON;
//! everything is re-validated on acceptance by the caller.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};
use ud_core::card::About;
use ud_core::suggestion::{CommandTrust, ProposedCommand, Suggestion, SuggestionSource};

use crate::{Store, StoreError, parse_ts, ts};

#[derive(Debug, Clone, PartialEq)]
pub struct StoredSuggestion {
    pub id: i64,
    pub suggestion: Suggestion,
    pub status: String,
    pub created_at: DateTime<Utc>,
    /// Set when the suggestion is a remedy (DESIGN 5.3 point 9).
    pub remedy: Option<RemedyFor>,
}

/// The supervised item a remedy is for, and the resource keys that item
/// froze: its obligations once accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemedyFor {
    pub batch: String,
    pub item: String,
    pub obligations: Vec<String>,
}

fn corrupt(what: &str) -> StoreError {
    StoreError::Corrupt(format!("suggestion {what}"))
}

fn json<T: serde::Serialize>(v: &T) -> Result<String, StoreError> {
    serde_json::to_string(v).map_err(|e| StoreError::Invalid(e.to_string()))
}

fn table(s: &str) -> Result<toml::Table, StoreError> {
    s.parse().map_err(|_| corrupt("table"))
}

struct Row {
    id: i64,
    host: String,
    record_id: String,
    name: String,
    installed: String,
    upstream: Option<String>,
    observed: Option<String>,
    source: String,
    status: String,
    created: String,
    about: Option<String>,
    evidence: String,
    proposed: String,
    remedy_batch: Option<String>,
    remedy_item: Option<String>,
    remedy_obligations: Option<String>,
}

fn from_row(r: Row) -> Result<StoredSuggestion, StoreError> {
    let about = r
        .about
        .as_deref()
        .map(|a| toml::from_str::<About>(a).map_err(|_| corrupt("about")))
        .transpose()?;
    Ok(StoredSuggestion {
        id: r.id,
        suggestion: Suggestion {
            host: r.host,
            record_id: r.record_id,
            name: r.name,
            installed: if r.installed.is_empty() {
                None
            } else {
                Some(table(&r.installed)?)
            },
            upstream: r.upstream.as_deref().map(table).transpose()?,
            observed_version: r.observed,
            source: if r.source == "assistant" {
                SuggestionSource::Assistant
            } else {
                SuggestionSource::Owner
            },
            about,
            evidence: serde_json::from_str(&r.evidence).map_err(|_| corrupt("evidence"))?,
            proposed: serde_json::from_str::<Vec<ProposedCommand>>(&r.proposed)
                .map_err(|_| corrupt("proposed commands"))?,
        },
        status: r.status,
        created_at: parse_ts(&r.created)?,
        remedy: match (r.remedy_batch, r.remedy_item, r.remedy_obligations) {
            (Some(batch), Some(item), Some(o)) => Some(RemedyFor {
                batch,
                item,
                obligations: serde_json::from_str(&o).map_err(|_| corrupt("obligations"))?,
            }),
            (None, None, None) => None,
            _ => return Err(corrupt("remedy")),
        },
    })
}

const COLS: &str = "id, host_id, record_id, name, installed, upstream, observed_version, source, status, created_at, about, evidence, proposed, remedy_batch, remedy_item, remedy_obligations";

fn read(r: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
    Ok(Row {
        id: r.get(0)?,
        host: r.get(1)?,
        record_id: r.get(2)?,
        name: r.get(3)?,
        installed: r.get(4)?,
        upstream: r.get(5)?,
        observed: r.get(6)?,
        source: r.get(7)?,
        status: r.get(8)?,
        created: r.get(9)?,
        about: r.get(10)?,
        evidence: r.get(11)?,
        proposed: r.get(12)?,
        remedy_batch: r.get(13)?,
        remedy_item: r.get(14)?,
        remedy_obligations: r.get(15)?,
    })
}

impl Store {
    /// Stores suggestions as unsaved, skipping any with the same host and
    /// record ID as one already unsaved. Returns how many were added.
    pub fn add_suggestions(
        &self,
        list: &[Suggestion],
        at: DateTime<Utc>,
    ) -> Result<usize, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut added = 0;
        for s in list {
            let exists = tx
                .query_row(
                    "SELECT 1 FROM suggestions WHERE status = 'unsaved' AND host_id = ?1 AND record_id = ?2",
                    params![s.host, s.record_id],
                    |_| Ok(()),
                )
                .optional()?
                .is_some();
            if exists {
                continue;
            }
            let ser = |t: &toml::Table| {
                toml::to_string(t).map_err(|e| StoreError::Invalid(e.to_string()))
            };
            tx.execute(
                &format!(
                    "INSERT INTO suggestions({COLS}) VALUES (NULL, ?1, ?2, ?3, ?4, ?5, ?6, ?7, 'unsaved', ?8, ?9, ?10, ?11, NULL, NULL, NULL)"
                ),
                params![
                    s.host,
                    s.record_id,
                    s.name,
                    s.installed.as_ref().map(ser).transpose()?.unwrap_or_default(),
                    s.upstream.as_ref().map(ser).transpose()?,
                    s.observed_version,
                    s.source.as_str(),
                    ts(at),
                    s.about.as_ref().map(|a| ser(&a.to_table())).transpose()?,
                    json(&s.evidence)?,
                    json(&s.proposed)?,
                ],
            )?;
            added += 1;
        }
        tx.commit()?;
        Ok(added)
    }

    pub fn unsaved_suggestions(&self) -> Result<Vec<StoredSuggestion>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {COLS} FROM suggestions WHERE status = 'unsaved' ORDER BY host_id, record_id"
        ))?;
        let rows = stmt.query_map([], read)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(from_row(r?)?);
        }
        Ok(out)
    }

    pub fn suggestion(&self, id: i64) -> Result<Option<StoredSuggestion>, StoreError> {
        let row = self
            .conn()
            .query_row(
                &format!("SELECT {COLS} FROM suggestions WHERE id = ?1"),
                [id],
                read,
            )
            .optional()?;
        row.map(from_row).transpose()
    }

    /// Moves an unsaved suggestion to `accepted` or `dismissed`. Returns
    /// `false` if it was not unsaved. Its proposed-command trust is removed
    /// either way: the trust either moved into the catalog or was declined.
    pub fn decide_suggestion(
        &self,
        id: i64,
        accepted: bool,
        at: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        let status = if accepted { "accepted" } else { "dismissed" };
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "UPDATE suggestions SET status = ?2, decided_at = ?3 WHERE id = ?1 AND status = 'unsaved'",
            params![id, status, ts(at)],
        )? == 1;
        if changed {
            tx.execute("DELETE FROM proposed_trust WHERE suggestion_id = ?1", [id])?;
        }
        tx.commit()?;
        Ok(changed)
    }

    /// Accepts an unsaved suggestion in one transaction: the suggestion must
    /// still be unsaved and its proposed-command trust must be exactly
    /// `trust` (what the caller validated). Then the catalog revision is
    /// saved, the suggestion marked accepted and its trust consumed. If
    /// anything changed meanwhile (a dismissal, renewed trust, another
    /// catalog save), nothing is written.
    pub fn accept_suggestion(
        &self,
        id: i64,
        trust: &BTreeMap<String, CommandTrust>,
        cat: &ud_core::catalog::Catalog,
        expected_rev: i64,
        at: DateTime<Utc>,
    ) -> Result<i64, StoreError> {
        self.run_catalog_write_hook();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let unsaved: Option<bool> = tx
            .query_row(
                "SELECT remedy_batch IS NOT NULL FROM suggestions WHERE id = ?1 AND status = 'unsaved'",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        match unsaved {
            None => {
                return Err(StoreError::Invalid(
                    "This suggestion was already accepted or dismissed".into(),
                ));
            }
            // A remedy amends its record: [`Store::accept_remedy`].
            Some(true) => return Err(StoreError::Invalid("This suggestion is a remedy".into())),
            Some(false) => {}
        }
        if read_trust(&tx, id)? != *trust {
            return Err(StoreError::Invalid(
                "The trust in this suggestion's commands changed meanwhile; review it again".into(),
            ));
        }
        let rev = crate::revisions::save_catalog_tx(&tx, cat, crate::Actor::Owner, expected_rev)?;
        tx.execute(
            "UPDATE suggestions SET status = 'accepted', decided_at = ?2 WHERE id = ?1",
            params![id, ts(at)],
        )?;
        tx.execute("DELETE FROM proposed_trust WHERE suggestion_id = ?1", [id])?;
        tx.commit()?;
        Ok(rev)
    }

    /// Accepts an unsaved remedy suggestion (DESIGN 5.3 point 9) in one
    /// transaction, as [`Store::accept_suggestion`] does a suggestion: the
    /// catalog revision `cat`, in which the record has the `[remedy]`
    /// section `remedy_id`, is saved. In the same transaction the
    /// remedy's obligations are installed under that id, and every open
    /// plan is superseded, since approval checks only that a plan is the
    /// current one.
    pub fn accept_remedy(
        &self,
        id: i64,
        trust: &BTreeMap<String, CommandTrust>,
        cat: &ud_core::catalog::Catalog,
        expected_rev: i64,
        remedy_id: &str,
        at: DateTime<Utc>,
    ) -> Result<i64, StoreError> {
        self.run_catalog_write_hook();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let row = tx
            .query_row(
                &format!("SELECT {COLS} FROM suggestions WHERE id = ?1 AND status = 'unsaved'"),
                [id],
                read,
            )
            .optional()?;
        let Some(stored) = row.map(from_row).transpose()? else {
            return Err(StoreError::Invalid(
                "This suggestion was already accepted or dismissed".into(),
            ));
        };
        let Some(remedy) = stored.remedy else {
            return Err(StoreError::Invalid(
                "This suggestion is not a remedy".into(),
            ));
        };
        if read_trust(&tx, id)? != *trust {
            return Err(StoreError::Invalid(
                "The trust in this suggestion's commands changed meanwhile; review it again".into(),
            ));
        }
        let record = &stored.suggestion.record_id;
        let has = cat
            .record(record)
            .and_then(|r| r.remedy.as_ref())
            .is_some_and(|m| m.id == remedy_id && m.batch == remedy.batch && m.item == remedy.item);
        if !has {
            return Err(StoreError::Invalid(
                "the catalog does not carry this remedy".into(),
            ));
        }
        let rev = crate::revisions::save_catalog_tx(&tx, cat, crate::Actor::Owner, expected_rev)?;
        for resource in &remedy.obligations {
            tx.execute(
                "INSERT INTO remedy_obligations(remedy_id, record_id, resource, source_batch,
                                                source_item, added_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    remedy_id,
                    record,
                    resource,
                    remedy.batch,
                    remedy.item,
                    ts(at)
                ],
            )?;
        }
        tx.execute(
            "UPDATE plans SET superseded_at = ?1 WHERE superseded_at IS NULL",
            [ts(at)],
        )?;
        tx.execute(
            "UPDATE suggestions SET status = 'accepted', decided_at = ?2 WHERE id = ?1",
            params![id, ts(at)],
        )?;
        tx.execute("DELETE FROM proposed_trust WHERE suggestion_id = ?1", [id])?;
        tx.commit()?;
        Ok(rev)
    }

    /// The record's open remedy obligations with their remedy ids, oldest
    /// first: what a render of the record reads, once (review P85-C1).
    pub fn open_remedy_obligations(
        &self,
        record_id: &str,
    ) -> Result<Vec<(String, ud_core::plan::Obligation)>, StoreError> {
        let conn = self.conn();
        let mut q = conn.prepare(
            "SELECT remedy_id, id, resource FROM remedy_obligations
             WHERE record_id = ?1 AND cleared_by IS NULL ORDER BY id",
        )?;
        let rows = q.query_map([record_id], |r| {
            Ok((
                r.get(0)?,
                ud_core::plan::Obligation {
                    id: r.get(1)?,
                    resource: r.get(2)?,
                },
            ))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The record's open remedy obligations, oldest first.
    pub fn open_obligations(
        &self,
        record_id: &str,
    ) -> Result<Vec<ud_core::plan::Obligation>, StoreError> {
        let conn = self.conn();
        let mut q = conn.prepare(
            "SELECT id, resource FROM remedy_obligations
             WHERE record_id = ?1 AND cleared_by IS NULL ORDER BY id",
        )?;
        let rows = q.query_map([record_id], |r| {
            Ok(ud_core::plan::Obligation {
                id: r.get(0)?,
                resource: r.get(1)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// `(record id, remedy id)` of every remedy with an open obligation of
    /// its own record: the records whose plans are rendered from their
    /// remedy ([`ud_core::catalog::Catalog::with_open_remedies`]).
    pub fn open_remedies(
        &self,
    ) -> Result<std::collections::BTreeSet<(String, String)>, StoreError> {
        let conn = self.conn();
        let mut q = conn.prepare(
            "SELECT DISTINCT record_id, remedy_id FROM remedy_obligations
             WHERE cleared_by IS NULL",
        )?;
        let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Clears the obligations `ids` that are still open, by a conditional
    /// update: an item that verified `verified_installed` clears exactly
    /// those its snapshot froze, never one added later. Returns how many.
    /// What renders changes with them, so open plans are superseded when
    /// any is cleared.
    pub fn clear_obligations(
        &self,
        ids: &[i64],
        batch_id: &str,
        item_id: &str,
        at: DateTime<Utc>,
    ) -> Result<usize, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let n = clear_tx(&tx, ids, batch_id, item_id, at)?;
        tx.commit()?;
        Ok(n)
    }

    /// Records the owner's trust in one proposed command of an unsaved
    /// suggestion, replacing earlier trust in it. Returns `false` if the
    /// suggestion is not unsaved.
    pub fn trust_proposed(
        &self,
        suggestion_id: i64,
        command_id: &str,
        trust: &CommandTrust,
    ) -> Result<bool, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let unsaved = tx
            .query_row(
                "SELECT 1 FROM suggestions WHERE id = ?1 AND status = 'unsaved'",
                [suggestion_id],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if unsaved {
            tx.execute(
                "INSERT INTO proposed_trust(suggestion_id, command_id, digest, trusted_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(suggestion_id, command_id)
                 DO UPDATE SET digest = excluded.digest, trusted_at = excluded.trusted_at",
                params![suggestion_id, command_id, trust.digest, ts(trust.at)],
            )?;
        }
        tx.commit()?;
        Ok(unsaved)
    }

    /// The owner's trust in a suggestion's proposed commands, by command id.
    pub fn proposed_trust(
        &self,
        suggestion_id: i64,
    ) -> Result<BTreeMap<String, CommandTrust>, StoreError> {
        read_trust(&self.conn(), suggestion_id)
    }
}

fn read_trust(
    conn: &rusqlite::Connection,
    suggestion_id: i64,
) -> Result<BTreeMap<String, CommandTrust>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT command_id, digest, trusted_at FROM proposed_trust WHERE suggestion_id = ?1",
    )?;
    let rows = stmt.query_map([suggestion_id], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    })?;
    let mut out = BTreeMap::new();
    for r in rows {
        let (id, digest, at) = r?;
        out.insert(
            id,
            CommandTrust {
                at: parse_ts(&at)?,
                digest,
            },
        );
    }
    Ok(out)
}

/// Stores a remedy as an unsaved suggestion in the caller's transaction
/// (the report's, DESIGN 5.3 point 9). Returns its id.
pub(crate) fn insert_remedy(
    tx: &rusqlite::Transaction<'_>,
    s: &Suggestion,
    remedy: &RemedyFor,
    at: DateTime<Utc>,
) -> Result<i64, StoreError> {
    tx.execute(
        &format!(
            "INSERT INTO suggestions({COLS}) VALUES (NULL, ?1, ?2, ?3, '', NULL, NULL, ?4, 'unsaved', ?5, NULL, ?6, ?7, ?8, ?9, ?10)"
        ),
        params![
            s.host,
            s.record_id,
            s.name,
            s.source.as_str(),
            ts(at),
            json(&s.evidence)?,
            json(&s.proposed)?,
            remedy.batch,
            remedy.item,
            json(&remedy.obligations)?,
        ],
    )?;
    Ok(tx.last_insert_rowid())
}

/// Clears the open obligations among `ids` in the caller's transaction;
/// what renders changes with them, so open plans are superseded when any
/// is cleared. Returns how many.
pub(crate) fn clear_tx(
    tx: &rusqlite::Transaction<'_>,
    ids: &[i64],
    batch_id: &str,
    item_id: &str,
    at: DateTime<Utc>,
) -> Result<usize, StoreError> {
    let mut n = 0;
    for id in ids {
        n += tx.execute(
            "UPDATE remedy_obligations SET cleared_by = ?2, cleared_at = ?3
             WHERE id = ?1 AND cleared_by IS NULL",
            params![id, format!("{batch_id}/{item_id}"), ts(at)],
        )?;
    }
    if n > 0 {
        tx.execute(
            "UPDATE plans SET superseded_at = ?1 WHERE superseded_at IS NULL",
            [ts(at)],
        )?;
    }
    Ok(n)
}
