//! Scope: which records are monitored (DESIGN 3.4). A fresh store has a
//! draft scope proposed from the catalog; nothing is in scope until the
//! owner saves it.

use std::collections::BTreeMap;

use chrono::Utc;
use rusqlite::{OptionalExtension, params};
use ud_core::catalog::{Catalog, Kind};

use crate::{Actor, Store, StoreError, ts};

/// One switch per record.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScopeSet {
    records: BTreeMap<String, bool>,
}

impl ScopeSet {
    /// The proposed scope for a catalog: apps, components and OS entries
    /// on; self-managed, excluded and device entries off.
    pub fn draft_from(cat: &Catalog) -> Self {
        ScopeSet {
            records: cat
                .records()
                .iter()
                .map(|r| {
                    let on = matches!(r.kind, Kind::App | Kind::Component | Kind::OsPackages);
                    (r.id.clone(), on)
                })
                .collect(),
        }
    }

    pub fn get(&self, id: &str) -> Option<bool> {
        self.records.get(id).copied()
    }

    pub fn set(&mut self, id: &str, on: bool) {
        self.records.insert(id.to_owned(), on);
    }

    pub fn in_scope(&self, id: &str) -> bool {
        self.get(id) == Some(true)
    }

    pub(crate) fn remove(&mut self, id: &str) {
        self.records.remove(id);
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, bool)> {
        self.records.iter().map(|(k, v)| (k.as_str(), *v))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    /// 0 while the scope is a draft.
    pub rev: i64,
    pub draft: bool,
    pub set: ScopeSet,
}

impl Scope {
    /// Whether the record is in a saved scope. A draft scope covers nothing.
    pub fn in_scope(&self, id: &str) -> bool {
        !self.draft && self.set.in_scope(id)
    }
}

pub(crate) fn saved(conn: &rusqlite::Connection) -> Result<Option<(i64, ScopeSet)>, StoreError> {
    let row: Option<(i64, String)> = conn
        .query_row(
            "SELECT rev, records FROM scope_revs ORDER BY rev DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    row.map(|(rev, json)| {
        let records: BTreeMap<String, bool> = serde_json::from_str(&json)
            .map_err(|e| StoreError::Corrupt(format!("scope rev {rev}: {e}")))?;
        Ok((rev, ScopeSet { records }))
    })
    .transpose()
}

impl Store {
    /// The saved scope, or a draft proposed from the current catalog.
    pub fn scope(&self) -> Result<Scope, StoreError> {
        if let Some((rev, set)) = saved(&self.conn())? {
            return Ok(Scope {
                rev,
                draft: false,
                set,
            });
        }
        let set = match self.current_catalog()? {
            Some((_, cat)) => ScopeSet::draft_from(&cat),
            None => ScopeSet::default(),
        };
        Ok(Scope {
            rev: 0,
            draft: true,
            set,
        })
    }

    /// The scope as saved in revision `rev` (for example the one a check
    /// started under).
    pub fn scope_at(&self, rev: i64) -> Result<ScopeSet, StoreError> {
        let json: Option<String> = self
            .conn()
            .query_row(
                "SELECT records FROM scope_revs WHERE rev = ?1",
                [rev],
                |r| r.get(0),
            )
            .optional()?;
        let json = json.ok_or_else(|| StoreError::Invalid(format!("no scope revision {rev}")))?;
        let records: BTreeMap<String, bool> = serde_json::from_str(&json)
            .map_err(|e| StoreError::Corrupt(format!("scope rev {rev}: {e}")))?;
        Ok(ScopeSet { records })
    }

    /// Saves an immutable scope revision if `expected_rev` is current.
    pub fn save_scope(
        &self,
        set: &ScopeSet,
        actor: Actor,
        expected_rev: i64,
    ) -> Result<i64, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let current: i64 =
            tx.query_row("SELECT COALESCE(MAX(rev), 0) FROM scope_revs", [], |r| {
                r.get(0)
            })?;
        if current != expected_rev {
            return Err(StoreError::Conflict {
                expected: expected_rev,
                current,
            });
        }
        let cat = match crate::revisions::current_rev(&tx)? {
            0 => None,
            rev => crate::revisions::load_sources(&tx, rev)?.map(|(_, c)| c),
        };
        if let Some(id) = set
            .records
            .keys()
            .find(|id| cat.as_ref().is_none_or(|c| c.record(id).is_none()))
        {
            return Err(StoreError::Invalid(format!(
                "Unknown record {id:?}: the catalog no longer has it; nothing was saved"
            )));
        }
        insert_rev(&tx, current + 1, actor, set)?;
        tx.commit()?;
        Ok(current + 1)
    }
}

/// Inserts scope revision `rev` inside the caller's transaction.
pub(crate) fn insert_rev(
    conn: &rusqlite::Connection,
    rev: i64,
    actor: Actor,
    set: &ScopeSet,
) -> Result<(), StoreError> {
    let json =
        serde_json::to_string(&set.records).map_err(|e| StoreError::Invalid(e.to_string()))?;
    conn.execute(
        "INSERT INTO scope_revs(rev, created_at, actor, records) VALUES (?1, ?2, ?3, ?4)",
        params![rev, ts(Utc::now()), actor.as_str(), json],
    )?;
    Ok(())
}
