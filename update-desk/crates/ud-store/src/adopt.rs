//! The state directory's identity, and adopting a moved or restored one
//! (DESIGN 5.7, reviews P89-C6, P90-C2 and P91-C2).
//!
//! Adoption never resumes anything. In one transaction it ends what the
//! copy held and makes the owner check the hosts again, using mechanisms
//! every execution path already obeys: stopped batches, revoked
//! delegations, quarantined holds and superseded plans. Earlier evidence
//! is no longer published (`evidence_floor_seq`).

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, Transaction, params};
use ud_core::snapshot::Snapshot;

use crate::{Store, StoreError, batches::NON_TERMINAL, ts};

/// The reason recorded on an adoption quarantine.
pub const ADOPTION_REASON: &str = "adopted state may be stale";

/// The schema version that records the root identity.
pub(crate) const IDENTITY_VERSION: usize = 24;

fn meta(conn: &rusqlite::Connection, key: &str) -> Result<Option<String>, StoreError> {
    Ok(conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .optional()?)
}

fn set_meta(conn: &rusqlite::Connection, key: &str, value: &str) -> Result<(), StoreError> {
    conn.execute(
        "INSERT INTO meta(key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

/// Records the identity when the identity migration runs: with an
/// *identity enrolled* event for a database from before it, silently for
/// a new one.
pub(crate) fn enroll(
    tx: &Transaction<'_>,
    from_version: usize,
    identity: &str,
    at: DateTime<Utc>,
) -> Result<(), StoreError> {
    if from_version >= IDENTITY_VERSION {
        return Ok(());
    }
    set_meta(tx, "root_identity", identity)?;
    if from_version > 0 {
        tx.execute(
            "INSERT INTO state_events(kind, at, recorded, current) VALUES ('enrolled', ?1, NULL, ?2)",
            params![ts(at), identity],
        )?;
    }
    Ok(())
}

/// The startup checks of a database at the identity version or later:
/// no pending adoption, and the recorded identity is the open root's.
pub(crate) fn check_identity(conn: &rusqlite::Connection, current: &str) -> Result<(), StoreError> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if usize::try_from(version).unwrap_or(0) < IDENTITY_VERSION {
        return Ok(());
    }
    if meta(conn, "needs_adoption")?.as_deref() == Some("1") {
        return Err(StoreError::Refused(
            "this database is a product backup; before it can start, run \
             `update-desk state adopt --restored` (DESIGN 5.7)"
                .into(),
        ));
    }
    match meta(conn, "root_identity")? {
        None => Err(StoreError::Refused(
            "the database records no state directory identity, which every database \
             at this schema has"
                .into(),
        )),
        Some(r) if r != current => Err(StoreError::Refused(format!(
            "the state directory changed: the database belongs to {r}, but this \
             directory is {current}. If it was moved or restored on purpose, run \
             `update-desk state adopt` (add `--restored` for a backup)"
        ))),
        Some(_) => Ok(()),
    }
}

/// A state change recorded about the directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateEvent {
    pub kind: String,
    pub at: DateTime<Utc>,
    pub recorded: Option<String>,
    pub current: String,
}

/// What adoption will end and quarantine, shown before it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdoptionPlan {
    pub recorded: Option<String>,
    pub current: String,
    /// A product backup waiting for `adopt --restored`.
    pub needs_adoption: bool,
    /// Non-terminal batches and their state.
    pub batches: Vec<(String, String)>,
    /// Resources that will be quarantined, and the batch item each is
    /// recorded against.
    pub resources: Vec<String>,
    /// Clicked items not yet taken up, as `(batch, item)`: each will end
    /// *not started* and its host-and-account lock be quarantined (review
    /// P216-C1).
    pub click_items: Vec<(String, String)>,
}

/// Items that never reached a dispatch.
const UNDISPATCHED: [&str; 3] = ["pending", "claimed", "ready"];

fn plan_in(
    tx: &rusqlite::Connection,
    current: &str,
) -> Result<(AdoptionPlan, Targets), StoreError> {
    let recorded = meta(tx, "root_identity")?;
    let needs_adoption = meta(tx, "needs_adoption")?.as_deref() == Some("1");
    let mut batches = Vec::new();
    let mut targets: Targets = BTreeMap::new();
    {
        let mut stmt = tx.prepare(&format!(
            "SELECT batch_id, state, snapshot_json FROM batches WHERE state IN ({})
             ORDER BY batch_id",
            NON_TERMINAL.map(|s| format!("'{s}'")).join(", ")
        ))?;
        let rows: Vec<(String, String, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<_, _>>()?;
        for (batch, state, json) in rows {
            let snap: Snapshot = serde_json::from_str(&json)
                .map_err(|e| StoreError::Corrupt(format!("snapshot of {batch}: {e}")))?;
            for it in &snap.items {
                for r in it.resources() {
                    targets
                        .entry(r)
                        .or_insert_with(|| (batch.clone(), it.item_id.clone()));
                }
            }
            batches.push((batch, state));
        }
    }
    // Every clicked item not yet taken up (review P216-C1): its
    // host-and-account lock, the one resource a clicked item's claim waits
    // on (14.5 *Locks*), recorded against the item unless a hold already
    // names it.
    let pending = crate::run_record::pending_clicks_in(tx, None)?;
    for p in &pending {
        targets
            .entry(p.lock_key())
            .or_insert_with(|| (p.batch_id.clone(), p.item_id.clone()));
    }
    // Every resource already held, by any item.
    {
        let mut stmt = tx.prepare(
            "SELECT resource, batch_id, item_id FROM resource_holds WHERE state = 'held'",
        )?;
        let held: Vec<(String, String, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<_, _>>()?;
        for (r, b, i) in held {
            targets.insert(r, (b, i));
        }
    }
    let plan = AdoptionPlan {
        recorded,
        current: current.to_owned(),
        needs_adoption,
        batches,
        resources: targets.keys().cloned().collect(),
        click_items: pending
            .into_iter()
            .map(|p| (p.batch_id, p.item_id))
            .collect(),
    };
    Ok((plan, targets))
}

/// Resource → the batch item its adoption quarantine is recorded against.
type Targets = BTreeMap<String, (String, String)>;

fn next_gen(tx: &Transaction<'_>, resource: &str) -> Result<i64, StoreError> {
    if tx.execute(
        "UPDATE resource_gens SET gen = gen + 1 WHERE resource = ?1",
        [resource],
    )? == 0
    {
        tx.execute(
            "INSERT INTO resource_gens(resource, gen) VALUES (?1, 1)",
            [resource],
        )?;
    }
    Ok(tx.query_row(
        "SELECT gen FROM resource_gens WHERE resource = ?1",
        [resource],
        |r| r.get(0),
    )?)
}

fn item_event(
    tx: &Transaction<'_>,
    batch: &str,
    item: &str,
    state: &str,
    detail: &str,
    at: DateTime<Utc>,
) -> Result<(), StoreError> {
    crate::exec::event(tx, batch, item, state, detail, at)
}

impl Store {
    /// What adopting would do, without doing it.
    pub fn adoption_plan(&self) -> Result<AdoptionPlan, StoreError> {
        let current = self.shared.identity.clone();
        Ok(plan_in(&self.conn(), &current)?.0)
    }

    /// Adopts this state directory (DESIGN 5.7), in one transaction:
    /// - records the open root's identity, and an adoption event with both;
    /// - ends every non-terminal batch as `stopped` (*adopted*), revoking
    ///   its delegations: undispatched items become `not_started`, an item
    ///   with an open dispatch `uncertain`; dispatch records, uncertainty
    ///   and existing quarantines stay;
    /// - quarantines every resource those batches' items declare, and
    ///   every resource already held (*adopted state may be stale*);
    /// - supersedes every unapproved plan, and stops publishing any
    ///   observation made before now, so approval needs a new check;
    /// - clears `needs_adoption`;
    /// - a clicked item's run (PLAN Task 28 Part B): *claimed*, it ends *not
    ///   started* and its held lock is quarantined with the rest; *running*,
    ///   it and its running commands become *uncertain*, its lock quarantined;
    /// - a clicked item not yet taken up ends *not started* (*the desk was
    ///   restored from a backup*), its host-and-account lock quarantined, so
    ///   a stale click is never dispatched (review P216-C1); every command
    ///   still running, an uncertain run's too, becomes uncertain, so no
    ///   follower restarts from adopted state (review P216-C2). Nothing
    ///   replays: the owner checks the host, lifts the quarantine and clicks
    ///   again on fresh evidence.
    ///
    /// `restored` records a restore, even when the identity is unchanged.
    pub fn adopt(&self, restored: bool, at: DateTime<Utc>) -> Result<AdoptionPlan, StoreError> {
        let current = self.shared.identity.clone();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let (plan, targets) = plan_in(&tx, &current)?;
        // A product backup is a restore, whether or not `--restored` was
        // given (stage A finding).
        let restored = restored || plan.needs_adoption;
        for (batch, _) in &plan.batches {
            tx.execute(
                "UPDATE batch_delegations SET revoked_at = ?2
                 WHERE batch_id = ?1 AND revoked_at IS NULL",
                params![batch, ts(at)],
            )?;
            tx.execute(
                "UPDATE batches SET stop_requested_at = COALESCE(stop_requested_at, ?2),
                     state = 'stopped'
                 WHERE batch_id = ?1",
                params![batch, ts(at)],
            )?;
            let items: Vec<(String, String)> = {
                let mut stmt =
                    tx.prepare("SELECT item_id, state FROM batch_items WHERE batch_id = ?1")?;
                stmt.query_map([batch], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<Result<_, _>>()?
            };
            for (item, state) in items {
                let to = if UNDISPATCHED.contains(&state.as_str()) {
                    "not_started"
                } else if state == "dispatched" {
                    "uncertain"
                } else {
                    continue;
                };
                let detail = if to == "uncertain" {
                    "outcome unknown: the state directory was adopted while the step was open"
                } else {
                    "the state directory was adopted before this item ran"
                };
                tx.execute(
                    "UPDATE batch_items SET state = ?3, detail = ?4, updated_at = ?5,
                         claim_id = NULL, lease_until = NULL
                     WHERE batch_id = ?1 AND item_id = ?2",
                    params![batch, item, to, detail, ts(at)],
                )?;
                item_event(&tx, batch, &item, to, detail, at)?;
            }
        }
        // Clicked items' runs (PLAN Task 28 Part B), clicked items not yet
        // taken up and commands still running (review P216): none replays.
        crate::run_record::adopt_runs(&tx, at, restored)?;
        for (resource, (batch, item)) in &targets {
            let active: Option<(i64, String)> = tx
                .query_row(
                    "SELECT hold_id, state FROM resource_holds
                     WHERE resource = ?1 AND state IN ('held', 'quarantined')",
                    [resource],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            match active {
                // An existing quarantine is kept as it is.
                Some((_, s)) if s == "quarantined" => {}
                Some((hold, _)) => {
                    let generation = next_gen(&tx, resource)?;
                    tx.execute(
                        "UPDATE resource_holds SET state = 'quarantined', quarantine_gen = ?2,
                             reason = ?3
                         WHERE hold_id = ?1",
                        params![hold, generation, ADOPTION_REASON],
                    )?;
                }
                None => {
                    let generation = next_gen(&tx, resource)?;
                    tx.execute(
                        "INSERT INTO resource_holds(resource, batch_id, item_id, state,
                             quarantine_gen, since, reason)
                         VALUES (?1, ?2, ?3, 'quarantined', ?4, ?5, ?6)",
                        params![resource, batch, item, generation, ts(at), ADOPTION_REASON],
                    )?;
                }
            }
        }
        tx.execute(
            "UPDATE plans SET superseded_at = ?1 WHERE superseded_at IS NULL",
            [ts(at)],
        )?;
        let floor: i64 =
            tx.query_row("SELECT COALESCE(MAX(seq), 0) FROM observations", [], |r| {
                r.get(0)
            })?;
        set_meta(&tx, "evidence_floor_seq", &floor.to_string())?;
        set_meta(&tx, "root_identity", &current)?;
        tx.execute("DELETE FROM meta WHERE key = 'needs_adoption'", [])?;
        tx.execute(
            "INSERT INTO state_events(kind, at, recorded, current) VALUES (?1, ?2, ?3, ?4)",
            params![
                if restored { "restored" } else { "adopted" },
                ts(at),
                plan.recorded,
                current
            ],
        )?;
        tx.commit()?;
        Ok(plan)
    }

    /// The identity, adoption and restore events, oldest first.
    pub fn state_events(&self) -> Result<Vec<StateEvent>, StoreError> {
        let conn = self.conn();
        let mut stmt =
            conn.prepare("SELECT kind, at, recorded, current FROM state_events ORDER BY seq")?;
        let rows: Vec<(String, String, Option<String>, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<Result<_, _>>()?;
        rows.into_iter()
            .map(|(kind, at, recorded, current)| {
                Ok(StateEvent {
                    kind,
                    at: crate::parse_ts(&at)?,
                    recorded,
                    current,
                })
            })
            .collect()
    }

    /// The open state directory's identity.
    pub fn state_identity(&self) -> &str {
        &self.shared.identity
    }
}

/// The evidence floor: observations at or below it are not published.
pub(crate) fn evidence_floor(conn: &rusqlite::Connection) -> Result<i64, StoreError> {
    Ok(meta(conn, "evidence_floor_seq")?
        .and_then(|v| v.parse().ok())
        .unwrap_or(0))
}
