//! Catalog revisions and per-record probe revisions.

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use ud_core::catalog::{Catalog, CatalogSources};
use ud_core::evidence::Axis;
use ud_core::templates::ProbeRegistry;

use crate::{Actor, Store, StoreError, ts};

const AXES: [Axis; 3] = [Axis::Installed, Axis::Upstream, Axis::Notes];

pub(crate) fn current_rev(tx: &rusqlite::Connection) -> Result<i64, StoreError> {
    Ok(
        tx.query_row("SELECT COALESCE(MAX(rev), 0) FROM catalog_revs", [], |r| {
            r.get(0)
        })?,
    )
}

/// The hash stored as a record's probe fingerprint.
pub fn spec_hash(spec: &str) -> String {
    crate::sha256_hex(spec.as_bytes())
}

pub(crate) fn load_sources(
    conn: &rusqlite::Connection,
    rev: i64,
) -> Result<Option<(String, Catalog)>, StoreError> {
    let src: Option<String> = conn
        .query_row(
            "SELECT sources FROM catalog_revs WHERE rev = ?1",
            [rev],
            |r| r.get(0),
        )
        .optional()?;
    src.map(|s| {
        let sources: CatalogSources = serde_json::from_str(&s)
            .map_err(|e| StoreError::Corrupt(format!("catalog rev {rev}: {e}")))?;
        let cat = Catalog::from_sources(&sources, &ProbeRegistry::builtin())
            .map_err(|e| StoreError::Corrupt(format!("catalog rev {rev}: {e}")))?;
        Ok((s, cat))
    })
    .transpose()
}

/// Recomputes the current catalog's probe fingerprints with this build's
/// probe registry. If any differs from the stored ones (for example a new
/// binary changed a registry entry), saves a new catalog revision with the
/// same sources so earlier evidence stops being published. Returns whether
/// a revision was added.
pub(crate) fn reconcile(tx: &Transaction<'_>) -> Result<bool, StoreError> {
    let rev = current_rev(tx)?;
    if rev == 0 {
        return Ok(false);
    }
    let Some((sources, cat)) = load_sources(tx, rev)? else {
        return Ok(false);
    };
    let reg = ProbeRegistry::builtin();
    let mut expected = std::collections::BTreeMap::new();
    for r in cat.records() {
        for axis in AXES {
            if let Some(spec) = cat.probe_spec(r, axis, &reg) {
                expected.insert((r.id.clone(), axis.as_str().to_owned()), spec_hash(&spec));
            }
        }
    }
    let mut stmt =
        tx.prepare("SELECT record_id, axis, probe_hash FROM record_probes WHERE catalog_rev = ?1")?;
    let stored: std::collections::BTreeMap<(String, String), String> = stmt
        .query_map([rev], |row| Ok(((row.get(0)?, row.get(1)?), row.get(2)?)))?
        .collect::<Result<_, _>>()?;
    drop(stmt);
    if stored == expected {
        return Ok(false);
    }
    tx.execute(
        "INSERT INTO catalog_revs(rev, created_at, actor, sources) VALUES (?1, ?2, ?3, ?4)",
        params![rev + 1, ts(Utc::now()), Actor::System.as_str(), sources],
    )?;
    insert_probe_revs(tx, rev + 1, &cat, &reg)?;
    Ok(true)
}

fn insert_probe_revs(
    tx: &Transaction<'_>,
    rev: i64,
    cat: &Catalog,
    reg: &ProbeRegistry,
) -> Result<(), StoreError> {
    for r in cat.records() {
        for axis in AXES {
            let Some(spec) = cat.probe_spec(r, axis, reg) else {
                continue;
            };
            let hash = spec_hash(&spec);
            let prev: Option<(i64, String)> = tx
                .query_row(
                    "SELECT probe_rev, probe_hash FROM record_probes
                     WHERE record_id = ?1 AND axis = ?2
                     ORDER BY catalog_rev DESC LIMIT 1",
                    params![r.id, axis.as_str()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let probe_rev = match prev {
                Some((p, h)) if h == hash => p,
                _ => {
                    let max: i64 = tx.query_row(
                        "SELECT COALESCE(MAX(probe_rev), 0) FROM record_probes
                         WHERE record_id = ?1 AND axis = ?2",
                        params![r.id, axis.as_str()],
                        |row| row.get(0),
                    )?;
                    max + 1
                }
            };
            tx.execute(
                "INSERT INTO record_probes(catalog_rev, record_id, axis, probe_rev, probe_hash)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![rev, r.id, axis.as_str(), probe_rev, hash],
            )?;
        }
    }
    Ok(())
}

/// Saves a catalog revision inside `tx` if `expected_rev` is still current.
pub(crate) fn save_catalog_tx(
    tx: &Transaction<'_>,
    cat: &Catalog,
    actor: Actor,
    expected_rev: i64,
) -> Result<i64, StoreError> {
    let reg = ProbeRegistry::builtin();
    let sources =
        serde_json::to_string(&cat.to_sources()).map_err(|e| StoreError::Invalid(e.to_string()))?;
    let current = current_rev(tx)?;
    if current != expected_rev {
        return Err(StoreError::Conflict {
            expected: expected_rev,
            current,
        });
    }
    let rev = current + 1;
    // Enrollment (confirmed key, observed identity) belongs to a host's
    // execution context, as do its request key, its open discovery
    // sessions, its network-storage setting (review P409) and its
    // discovery permission (DESIGN 2.1 item 12). Whatever path saves the
    // catalog — editor, import, suggestion — a host whose transport,
    // account, destination or identity changed, or that disappeared, loses
    // them in the same transaction; recreating them needs fresh enrollment
    // and the owner again.
    let previous = load_sources(tx, current)?.map(|(_, c)| c);
    let mut stale: Vec<String> = Vec::new();
    {
        let mut stmt = tx.prepare(
            "SELECT host_id FROM host_keys UNION SELECT host_id FROM host_identity
             UNION SELECT host_id FROM host_enrolments UNION SELECT host_id FROM host_request_keys
             UNION SELECT host_id FROM discovery_sessions WHERE ended_at IS NULL
             UNION SELECT host_id FROM host_user_storage
             UNION SELECT host_id FROM discovery_hosts WHERE enabled OR roots != '[]'
             UNION SELECT host_id FROM read_helpers",
        )?;
        let enrolled: Vec<String> = stmt
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        for id in enrolled {
            let now_spec = cat.host(&id).map(|h| &h.transport);
            let before = previous
                .as_ref()
                .and_then(|p| p.host(&id))
                .map(|h| &h.transport);
            if now_spec.is_none() || now_spec != before {
                stale.push(id);
            }
        }
    }
    for id in &stale {
        // Review P320-C2: a host whose machine is unresolved keeps its
        // identity: its destination is not changed, nor the host removed.
        if let Some(why) = crate::host_lock::unresolved_in(tx, id)? {
            return Err(StoreError::Invalid(format!(
                "host {id:?} cannot be moved or removed now: {why}; resolve that first"
            )));
        }
        tx.execute("DELETE FROM host_keys WHERE host_id = ?1", [id])?;
        tx.execute("DELETE FROM host_identity WHERE host_id = ?1", [id])?;
        // PLAN Task 33 Batch 2: a host removed or moved elsewhere no longer
        // names its old machine, nor the read helper staged on it.
        tx.execute("DELETE FROM host_machines WHERE host_id = ?1", [id])?;
        tx.execute("DELETE FROM host_machine_current WHERE host_id = ?1", [id])?;
        tx.execute("DELETE FROM read_helpers WHERE host_id = ?1", [id])?;
        tx.execute("DELETE FROM host_reset_notices WHERE host_id = ?1", [id])?;
        // DESIGN 2.1 item 13: its enrolment is withdrawn with it.
        tx.execute(
            "INSERT OR IGNORE INTO host_enrolment_withdrawals(host_id, rev, withdrawn_at) SELECT * FROM (SELECT 1, 2, 3) WHERE 0 UNION ALL
             SELECT host_id, rev, ?2 FROM host_enrolments WHERE host_id = ?1",
            params![id, ts(Utc::now())],
        )?;
        retire_bindings_in(tx, id, Utc::now())?;
    }
    crate::host_lock::settle_conflicts_in(tx)?;
    crate::approvals::lapse_changed_cards_in(tx, cat, Utc::now())?;
    tx.execute(
        "INSERT INTO catalog_revs(rev, created_at, actor, sources) VALUES (?1, ?2, ?3, ?4)",
        params![rev, ts(Utc::now()), actor.as_str(), sources],
    )?;
    insert_probe_revs(tx, rev, cat, &reg)?;
    Ok(rev)
}

/// Retires `host`'s request key binding (kept in
/// `host_request_key_retirements`), ends its open discovery sessions, so
/// no consent given in them can be taken, resets its network-storage
/// setting, and turns its discovery off with no roots, keeping the owner's
/// denylist (DESIGN 2.1 item 12).
pub(crate) fn retire_bindings_in(
    tx: &Connection,
    host: &str,
    now: DateTime<Utc>,
) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO host_request_key_retirements
             (host_id, slot, backend, store_id, created_at, retired_at)
         SELECT host_id, slot, backend, store_id, created_at, ?2
         FROM host_request_keys WHERE host_id = ?1",
        params![host, ts(now)],
    )?;
    tx.execute("DELETE FROM host_request_keys WHERE host_id = ?1", [host])?;
    tx.execute(
        "UPDATE discovery_sessions SET ended_at = ?2 WHERE host_id = ?1 AND ended_at IS NULL",
        params![host, ts(now)],
    )?;
    tx.execute("DELETE FROM host_user_storage WHERE host_id = ?1", [host])?;
    tx.execute(
        "UPDATE discovery_hosts SET enabled = 0, roots = '[]' WHERE host_id = ?1",
        [host],
    )?;
    if has_table(tx, "host_binding_epochs")? {
        tx.execute(
            "INSERT INTO host_binding_epochs (host_id, epoch) VALUES (?1, 1)
             ON CONFLICT (host_id) DO UPDATE SET epoch = epoch + 1",
            [host],
        )?;
    }
    Ok(())
}

/// The cleanup of another machine met at `host`'s destination, answering
/// with `key` when known: [`retire_bindings_in`], and the host's latest
/// enrolment recorded again with none of the old machine's facts
/// ([`crate::enrolments::unobserved_machine_in`]), in the same write that
/// records the new identity, so no stop after it leaves the old machine's
/// roots or capability in effect.
pub(crate) fn retire_replaced_machine_in(
    tx: &Connection,
    host: &str,
    now: DateTime<Utc>,
    key: Option<&str>,
) -> Result<(), StoreError> {
    retire_bindings_in(tx, host, now)?;
    crate::enrolments::unobserved_machine_in(tx, host, key)
}

/// [`retire_replaced_machine_in`] for another machine met at runtime, which
/// also forgets the read helper staged on the old machine (P421 item 4c)
/// and keeps `why` as the host's reset notice (review P422 finding 1d).
/// Migration 63 runs [`retire_replaced_machine_in`] as it was applied.
pub(crate) fn replace_machine_in(
    tx: &Connection,
    host: &str,
    now: DateTime<Utc>,
    key: Option<&str>,
    why: crate::Continuity,
) -> Result<(), StoreError> {
    retire_replaced_machine_in(tx, host, now, key)?;
    forget_staged_helpers_in(tx, host)?;
    crate::host_lock::note_reset_in(tx, host, why, now)
}

/// Forgets the read helpers staged on `host`'s machine: the control
/// login's and each account's.
pub(crate) fn forget_staged_helpers_in(tx: &Connection, host: &str) -> Result<(), StoreError> {
    tx.execute("DELETE FROM read_helpers WHERE host_id = ?1", [host])?;
    tx.execute(
        "DELETE FROM account_read_helpers WHERE host_id = ?1",
        [host],
    )?;
    Ok(())
}

pub(crate) fn has_table(conn: &Connection, name: &str) -> Result<bool, StoreError> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [name],
        |r| r.get(0),
    )?)
}

/// Whether `host_id`'s card in the current catalog has the settings
/// digest `shown`, the one an owner's page showed (reviews P410, P412):
/// read inside the write it binds, so a move committed before it refuses
/// the write.
pub(crate) fn shows_destination(
    conn: &Connection,
    host_id: &str,
    shown: &str,
) -> Result<bool, StoreError> {
    Ok(destination_token_in(conn, host_id)?.is_some_and(|t| t == shown))
}

/// The token an owner's page names `host_id`'s destination by (reviews
/// P410, P412, P416): the host card's settings digest and the host's
/// binding epoch, which every cleanup of its bindings raises, so a page
/// shown before a move or a machine replacement names another token.
/// `None` for a host the current catalog does not have.
pub(crate) fn destination_token_in(
    conn: &Connection,
    host_id: &str,
) -> Result<Option<String>, StoreError> {
    let rev = current_rev(conn)?;
    let Some(settings) = load_sources(conn, rev)?
        .and_then(|(_, c)| c.host(host_id).map(ud_core::enrolment::settings_sha256))
    else {
        return Ok(None);
    };
    let epoch: i64 = if has_table(conn, "host_binding_epochs")? {
        conn.query_row(
            "SELECT epoch FROM host_binding_epochs WHERE host_id = ?1",
            [host_id],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0)
    } else {
        0
    };
    Ok(Some(crate::sha256_hex(
        format!("destination1\n{settings}\n{epoch}").as_bytes(),
    )))
}

/// What [`Store::install_snapshot`] read.
#[derive(Debug, Clone)]
pub struct InstallSnapshot {
    pub host: ud_core::hosts::HostSpec,
    pub token: String,
    pub user_files_on_network: bool,
    pub key_slot: Option<ud_secrets::ops::SlotRef>,
    /// The latest enrolment revision, if not withdrawn.
    pub enrolment: Option<crate::enrolments::StoredEnrolment>,
    /// Whether the host was enrolled and has no enrolment its card's
    /// destination may use now.
    pub enrolment_withdrawn: bool,
    /// Whether its latest enrolment revision is one this build cannot read
    /// (review P421 finding 2).
    pub enrolment_unreadable: bool,
}

/// A host's bindings before migration 62 or 63, and what its history
/// proves (reviews P410, P411, P416): the migration keeps them only for
/// [`CardHistory::Unchanged`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindingPlan {
    pub host_id: String,
    pub history: crate::enrolments::CardHistory,
    pub request_key: bool,
    pub open_sessions: i64,
    pub network_storage: bool,
    pub discovery: bool,
}

impl BindingPlan {
    /// Whether migration 62 keeps the host's bindings.
    pub fn kept(&self) -> bool {
        self.history == crate::enrolments::CardHistory::Unchanged
    }
}

/// Migration 62's decision for every host with a binding (review P410
/// Major 1): no binding names the catalog revision it was made under, and
/// the desk's clock gives no sound order, so a host keeps its bindings
/// only when its card's transport is the same in every catalog revision
/// since the card first appeared (the rule of migration 60); any move, a
/// removal, or a revision this build cannot read retires them all. Reads
/// only, so the preview runs it on a database opened read-only.
pub(crate) fn binding_plan_in(conn: &Connection) -> Result<Vec<BindingPlan>, StoreError> {
    let catalogs = crate::enrolments::host_catalogs(conn)?;
    let mut plans = bindings_in(conn)?;
    for p in &mut plans {
        p.history = crate::enrolments::card_history(&catalogs, &p.host_id);
    }
    Ok(plans)
}

/// Every host with a binding, and its bindings, its history not yet read.
fn bindings_in(conn: &Connection) -> Result<Vec<BindingPlan>, StoreError> {
    let hosts: Vec<String> = {
        let mut st = conn.prepare(
            "SELECT host_id FROM host_request_keys
             UNION SELECT host_id FROM discovery_sessions WHERE ended_at IS NULL
             UNION SELECT host_id FROM host_user_storage
             UNION SELECT host_id FROM discovery_hosts WHERE enabled OR roots != '[]'
             ORDER BY 1",
        )?;
        st.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?
    };
    let mut out = Vec::new();
    for host_id in hosts {
        let (request_key, open_sessions, network_storage, discovery) = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM host_request_keys WHERE host_id = ?1),
                    (SELECT count(*) FROM discovery_sessions
                     WHERE host_id = ?1 AND ended_at IS NULL),
                    EXISTS (SELECT 1 FROM host_user_storage WHERE host_id = ?1),
                    EXISTS (SELECT 1 FROM discovery_hosts
                            WHERE host_id = ?1 AND (enabled OR roots != '[]'))",
            [&host_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        out.push(BindingPlan {
            history: crate::enrolments::CardHistory::Unchanged,
            host_id,
            request_key,
            open_sessions,
            network_storage,
            discovery,
        });
    }
    Ok(out)
}

/// Migration 63's decision for every host with a binding (review P416):
/// the catalog rule already ran at 62, and every move since retires at
/// the move, so only the enrolment history is read here. A host keeps its
/// bindings unless its enrolment revisions at its current destination,
/// with its trusted and recorded host keys, name more than one host key
/// (a machine replaced at the same address), a revision this build cannot
/// read, or a host the current catalog does not have. No binding names
/// the enrolment it was made under, so a host keyed after its replacement
/// retires too. A machine id replaced under the same host key left no
/// history and is not seen.
pub(crate) fn replacement_plan_in(conn: &Connection) -> Result<Vec<BindingPlan>, StoreError> {
    let mut plans = bindings_in(conn)?;
    let current = load_sources(conn, current_rev(conn)?)?.map(|(_, c)| c);
    for p in &mut plans {
        p.history = crate::enrolments::machine_history(conn, current.as_ref(), &p.host_id)?;
    }
    Ok(plans)
}

/// Migration 63: retires the bindings of every host
/// [`replacement_plan_in`] does not keep.
pub(crate) fn retire_replaced_machines_in(
    tx: &Connection,
    now: DateTime<Utc>,
) -> Result<(), StoreError> {
    for plan in replacement_plan_in(tx)? {
        if !plan.kept() {
            retire_replaced_machine_in(tx, &plan.host_id, now, None)?;
        }
    }
    Ok(())
}

/// Migration 62: retires the bindings of every host [`binding_plan_in`]
/// does not keep.
pub(crate) fn retire_unproven_bindings_in(
    tx: &Connection,
    now: DateTime<Utc>,
) -> Result<(), StoreError> {
    for plan in binding_plan_in(tx)? {
        if !plan.kept() {
            retire_bindings_in(tx, &plan.host_id, now)?;
        }
    }
    Ok(())
}

/// The first schema with every binding table (`host_user_storage`).
const PREVIEW_FROM: i64 = 41;

/// Migration 62's preview (review P411): the database `db`, a desk's
/// `desk.db` or a copy of it (a symbolic link is followed first, review
/// P412), opened read-only as immutable, so SQLite
/// makes no `-wal` or `-shm` file, and never migrated. A WAL beside it (a
/// running desk, or one that did not close cleanly) would be ignored that
/// way, so it is refused instead. Its schema version, and
/// [`binding_plan_in`]'s plan while that is below 62. At 62 or later the
/// migration has run, and the plan is empty; below 41 it is refused.
pub fn preview_binding_retirements(
    db: &std::path::Path,
) -> Result<(i64, Vec<BindingPlan>), StoreError> {
    let (conn, version) = open_for_preview(db)?;
    if version >= crate::HOST_BINDINGS as i64 {
        return Ok((version, Vec::new()));
    }
    if version < PREVIEW_FROM {
        return Err(StoreError::Refused(format!(
            "database schema {version} is older than {PREVIEW_FROM}, the first with every binding"
        )));
    }
    Ok((version, binding_plan_in(&conn)?))
}

/// Migration 63's preview (review P416), as [`preview_binding_retirements`]
/// is 62's: a database at schema 62, opened the same way, and
/// [`replacement_plan_in`]'s plan. At 63 or later the migration has run,
/// and the plan is empty; below 62, where one open runs both steps, it is
/// refused: preview 62 first.
pub fn preview_machine_replacements(
    db: &std::path::Path,
) -> Result<(i64, Vec<BindingPlan>), StoreError> {
    let (conn, version) = open_for_preview(db)?;
    if version >= crate::MACHINE_REPLACEMENTS as i64 {
        return Ok((version, Vec::new()));
    }
    if version < crate::HOST_BINDINGS as i64 {
        return Err(StoreError::Refused(format!(
            "database schema {version} is older than 62: migration 62 runs first; preview it \
             with `state migration-62-preview`"
        )));
    }
    Ok((version, replacement_plan_in(&conn)?))
}

/// `db` (a symbolic link followed first) opened read-only as immutable,
/// so SQLite makes no `-wal` or `-shm` file, and its schema version. A WAL
/// beside it would be ignored that way, so it is refused instead.
fn open_for_preview(db: &std::path::Path) -> Result<(Connection, i64), StoreError> {
    let db = &std::fs::canonicalize(db)?;
    let mut wal = db.as_os_str().to_owned();
    wal.push("-wal");
    if std::path::Path::new(&wal).exists() {
        return Err(StoreError::Refused(format!(
            "{} exists: the desk may be running or did not close cleanly; stop it, or \
             preview a copy made with `update-desk state backup`",
            std::path::Path::new(&wal).display()
        )));
    }
    let mut uri = String::from("file:");
    for b in db.as_os_str().as_encoded_bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(b) {
            uri.push(char::from(*b));
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
    }
    uri.push_str("?mode=ro&immutable=1");
    let conn = Connection::open_with_flags(
        uri,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
            | rusqlite::OpenFlags::SQLITE_OPEN_URI
            | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.pragma_update(None, "query_only", true)?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    Ok((conn, version))
}

impl Store {
    /// The token an owner's page names `host_id`'s destination by
    /// (reviews P410, P412, P416): its card's settings digest and its
    /// binding epoch. `None` for a host the current catalog does not have.
    pub fn destination_token(&self, host_id: &str) -> Result<Option<String>, StoreError> {
        destination_token_in(&self.conn(), host_id)
    }

    /// Everything `host_id`'s install page and its download show, read in
    /// one transaction (reviews P416, P417), so the network-storage setting,
    /// the bundle's accounts and key and the destination token are of one
    /// moment. `None` for a host the current catalog does not have.
    pub fn install_snapshot(&self, host_id: &str) -> Result<Option<InstallSnapshot>, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Deferred)?;
        let Some(host) =
            load_sources(&tx, current_rev(&tx)?)?.and_then(|(_, c)| c.host(host_id).cloned())
        else {
            return Ok(None);
        };
        let Some(token) = destination_token_in(&tx, host_id)? else {
            return Ok(None);
        };
        let enrolled: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM host_enrolments WHERE host_id = ?1)",
            [host_id],
            |r| r.get(0),
        )?;
        let read = crate::enrolments::latest_in(&tx, host_id).and_then(|e| {
            Ok((
                e,
                enrolled && crate::enrolments::current_in(&tx, &host)?.is_none(),
            ))
        });
        let (enrolment, enrolment_withdrawn, enrolment_unreadable) = match read {
            Ok((e, withdrawn)) => (e, withdrawn, false),
            Err(StoreError::Corrupt(_)) => (None, false, true),
            Err(e) => return Err(e),
        };
        let snapshot = InstallSnapshot {
            user_files_on_network: crate::clicks::on_network_in(&tx, host_id)?,
            key_slot: crate::config::request_key_in(&tx, host_id)?,
            host,
            token,
            enrolment,
            enrolment_withdrawn,
            enrolment_unreadable,
        };
        tx.commit()?;
        Ok(Some(snapshot))
    }
}

impl Store {
    /// Saves an immutable catalog revision if `expected_rev` is still the
    /// current one (0 when no catalog exists yet).
    pub fn save_catalog(
        &self,
        cat: &Catalog,
        actor: Actor,
        expected_rev: i64,
    ) -> Result<i64, StoreError> {
        self.run_catalog_write_hook();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let rev = save_catalog_tx(&tx, cat, actor, expected_rev)?;
        tx.commit()?;
        Ok(rev)
    }

    fn load_catalog(&self, rev: i64) -> Result<Option<Catalog>, StoreError> {
        Ok(load_sources(&self.conn(), rev)?.map(|(_, c)| c))
    }

    /// The probe fingerprint a catalog revision recorded for a record.
    pub fn probe_hash(
        &self,
        catalog_rev: i64,
        record_id: &str,
        axis: Axis,
    ) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn()
            .query_row(
                "SELECT probe_hash FROM record_probes
                 WHERE catalog_rev = ?1 AND record_id = ?2 AND axis = ?3",
                params![catalog_rev, record_id, axis.as_str()],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// The current catalog revision and catalog.
    pub fn current_catalog(&self) -> Result<Option<(i64, Catalog)>, StoreError> {
        let rev = current_rev(&self.conn())?;
        if rev == 0 {
            return Ok(None);
        }
        Ok(self.load_catalog(rev)?.map(|c| (rev, c)))
    }

    pub fn catalog_at(&self, rev: i64) -> Result<Catalog, StoreError> {
        self.load_catalog(rev)?
            .ok_or_else(|| StoreError::Invalid(format!("no catalog revision {rev}")))
    }

    /// The record's probe revision for `axis` in the current catalog.
    pub fn probe_rev(&self, record_id: &str, axis: Axis) -> Result<Option<i64>, StoreError> {
        probe_rev_in(&self.conn(), record_id, axis)
    }
}

/// [`Store::probe_rev`] on a given connection or transaction.
pub(crate) fn probe_rev_in(
    conn: &rusqlite::Connection,
    record_id: &str,
    axis: Axis,
) -> Result<Option<i64>, StoreError> {
    let rev = current_rev(conn)?;
    Ok(conn
        .query_row(
            "SELECT probe_rev FROM record_probes
             WHERE catalog_rev = ?1 AND record_id = ?2 AND axis = ?3",
            params![rev, record_id, axis.as_str()],
            |r| r.get(0),
        )
        .optional()?)
}
