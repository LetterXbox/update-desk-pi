//! The host-operation lock (PLAN Task 33 Batch 2; DESIGN 15.2.5).
//!
//! Every mutating operation on a machine holds one durable lock, keyed by
//! the machine ([`ud_core::machine::machine_lock_key`]: fixed per host id,
//! a second enrolment of the same machine being refused), not by the
//! account. Operations fall into three classes:
//! - **mutations** (an item's run): exclusive, in the claim table, as
//!   [`Store::claim_run`] takes them;
//! - **apt maintenance** (the scheduled check's refresh and plan):
//!   exclusive, at the lowest priority ([`Store::begin_maintenance`]);
//! - **reads** (scheduled health checks): shared, admitted with the lock's
//!   epoch ([`Store::admit_read`]) and published only if the epoch is
//!   unchanged and no exclusive holder is present at their end
//!   ([`Store::end_read`]); otherwise *overlapped*.
//!
//! An exclusive taker first stops admitting reads ([`Store::begin_drain`]),
//! waits up to [`DRAIN_SECS`] for those in flight, then takes the lock,
//! which raises the epoch. The owning operation's own reads are its
//! evidence and are not admitted here.

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};

use crate::{Store, StoreError, ts};

/// How long an exclusive taker waits for the reads in flight (**designer's
/// call**, DESIGN 15.2.5).
pub const DRAIN_SECS: i64 = 60;

/// A drain older than this no longer stops reads (a taker that never came
/// back): the drain's own bound and the claim's, with room to spare.
const DRAIN_STALE_SECS: i64 = 15 * 60;

/// A maintenance request to record (review P320-C1, P321-C3).
#[derive(Debug, Clone)]
pub struct NewRequest<'a> {
    pub request_id: &'a str,
    pub host_id: &'a str,
    pub record_id: &'a str,
    pub check_id: &'a str,
    pub enrolment_rev: i64,
    pub verb: &'a str,
    /// The catalog revision whose host card it is sent to: the check's
    /// own (review P322-C2), not the current one.
    pub catalog_rev: i64,
    /// That revision's connection identity of the host
    /// (`Catalog::trust_context`).
    pub connection: &'a str,
    /// The request key's slot it was signed with.
    pub key_slot: &'a str,
}

/// A left maintenance request and what following it needs (review
/// P320-C1, P321-C3): the machine's host key then and now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftRequest {
    pub request_id: String,
    pub host_id: String,
    pub record_id: String,
    pub check_id: String,
    pub enrolment_rev: i64,
    pub catalog_rev: i64,
    pub host_key: Option<String>,
    pub key_slot: String,
    pub current_host_key: Option<String>,
}

/// How a read ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadEnd {
    /// Published: no exclusive operation overlapped it.
    Published,
    /// An exclusive operation took the lock while it ran, or holds it: its
    /// result is discarded, and it runs again after the lock is released.
    Overlapped,
}

/// The epoch raised for `key`, inside a writing transaction: a mutation or
/// apt maintenance takes the lock. The drain ends with it.
/// Ends read `read_id` on `conn` (a transaction the caller commits):
/// published when its epoch is unchanged and no exclusive holder is
/// present, else overlapped.
pub(crate) fn end_read_in(
    conn: &rusqlite::Connection,
    read_id: &str,
) -> Result<ReadEnd, StoreError> {
    let row: Option<(String, i64)> = conn
        .query_row(
            "SELECT lock_key, epoch FROM host_reads WHERE read_id = ?1",
            [read_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((key, epoch)) = row else {
        return Err(StoreError::Invalid(format!(
            "no read {read_id:?} in flight"
        )));
    };
    conn.execute("DELETE FROM host_reads WHERE read_id = ?1", [read_id])?;
    Ok(if epoch_in(conn, &key)? == epoch && !held_in(conn, &key)? {
        ReadEnd::Published
    } else {
        ReadEnd::Overlapped
    })
}

fn health_in(
    conn: &rusqlite::Connection,
    record_id: &str,
    host_id: &str,
    ok: bool,
    detail: &serde_json::Value,
    at: DateTime<Utc>,
    check_id: Option<i64>,
) -> Result<(), StoreError> {
    conn.execute(
        "INSERT INTO health_results(record_id, host_id, at, ok, detail_json)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            record_id,
            host_id,
            ts(at),
            i64::from(ok),
            detail.to_string()
        ],
    )?;
    if let Some(check_id) = check_id {
        conn.execute(
            "INSERT INTO health_result_checks(seq, check_id) VALUES (?1, ?2)",
            params![conn.last_insert_rowid(), check_id],
        )?;
    }
    Ok(())
}

pub(crate) fn raise_epoch(tx: &rusqlite::Transaction<'_>, key: &str) -> Result<i64, StoreError> {
    tx.execute(
        "INSERT INTO host_locks(lock_key, epoch, draining_since) VALUES (?1, 1, NULL)
         ON CONFLICT(lock_key) DO UPDATE SET epoch = epoch + 1, draining_since = NULL",
        [key],
    )?;
    Ok(tx.query_row(
        "SELECT epoch FROM host_locks WHERE lock_key = ?1",
        [key],
        |r| r.get(0),
    )?)
}

fn epoch_in(conn: &rusqlite::Connection, key: &str) -> Result<i64, StoreError> {
    Ok(conn
        .query_row(
            "SELECT epoch FROM host_locks WHERE lock_key = ?1",
            [key],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0))
}

/// The exclusive holder of `key`, if any: `(resource, quarantined)`. A
/// held or quarantined claim (a quarantined operation keeps the lock,
/// DESIGN 15.2.5); a hold of the host's lock from before PLAN Task 33
/// Batch 2 (`<host>/account:…`, [`ud_core::machine::account_lock_key`]),
/// which blocks until it is released; or apt maintenance.
pub(crate) fn exclusive_holder(
    conn: &rusqlite::Connection,
    key: &str,
) -> Result<Option<(String, bool)>, StoreError> {
    let claim: Option<String> = conn
        .query_row(
            "SELECT state FROM resource_holds
             WHERE resource = ?1 AND state IN ('held', 'quarantined')",
            [key],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(state) = claim {
        return Ok(Some((key.to_owned(), state == "quarantined")));
    }
    if let Some(host) = key.strip_suffix("/machine") {
        let legacy: Option<(String, String)> = conn
            .query_row(
                "SELECT resource, state FROM resource_holds
                 WHERE substr(resource, 1, length(?1) + 9) = ?1 || '/account:'
                   AND state IN ('held', 'quarantined')
                 ORDER BY quarantine_gen IS NULL, hold_id LIMIT 1",
                [host],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((resource, state)) = legacy {
            return Ok(Some((resource, state == "quarantined")));
        }
    }
    let maintenance: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM host_maintenance WHERE lock_key = ?1)",
        [key],
        |r| r.get(0),
    )?;
    if maintenance {
        return Ok(Some((key.to_owned(), false)));
    }
    // Review P321-C5: by machine, not only by enrolment: another host
    // recorded with the same machine identity holds this machine too.
    if let Some(host) = key.strip_suffix("/machine") {
        let mut st = conn.prepare(
            "SELECT o.host_id FROM host_machines o JOIN host_machines m ON m.host_id = ?1
             WHERE o.host_id <> ?1
               AND ((m.host_key IS NOT NULL AND o.host_key = m.host_key)
                    OR (m.machine_id_sha256 IS NOT NULL
                        AND o.machine_id_sha256 = m.machine_id_sha256))",
        )?;
        let siblings: Vec<String> = st
            .query_map([host], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        drop(st);
        for other in siblings {
            let okey = ud_core::machine::machine_lock_key(&other);
            let held: Option<String> = conn
                .query_row(
                    "SELECT state FROM resource_holds WHERE (resource = ?1
                         OR substr(resource, 1, length(?2) + 9) = ?2 || '/account:')
                       AND state IN ('held', 'quarantined') LIMIT 1",
                    params![okey, other],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(state) = held {
                return Ok(Some((okey, state == "quarantined")));
            }
        }
    }
    Ok(None)
}

/// Whether an exclusive operation holds `key` ([`exclusive_holder`]).
pub(crate) fn held_in(conn: &rusqlite::Connection, key: &str) -> Result<bool, StoreError> {
    Ok(exclusive_holder(conn, key)?.is_some())
}

/// Review P320-C2: whether `host_id`'s machine identity is shared with
/// another host's (two enrolments of one machine found by migration 0047),
/// so that it is neither claimed nor maintained until the owner resolves it.
pub(crate) fn conflict_in(conn: &rusqlite::Connection, host_id: &str) -> Result<bool, StoreError> {
    Ok(conn
        .query_row(
            "SELECT conflict FROM host_machines WHERE host_id = ?1",
            [host_id],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
        == Some(1))
}

/// Clears the conflict of identities no longer shared (after one of the
/// two hosts was removed or enrolled again).
pub(crate) fn settle_conflicts_in(conn: &rusqlite::Connection) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE host_machines SET conflict = 0 WHERE conflict = 1
         AND (host_key IS NULL OR (SELECT count(*) FROM host_machines o
                                   WHERE o.host_key = host_machines.host_key) < 2)",
        [],
    )?;
    Ok(())
}

/// Review P320-C2: why `host_id`'s machine identity may not change or go
/// now, if it may not: its lock (or one from before Batch 2) is held or
/// quarantined, a run of it is not ended, a signed request of a run may
/// still start or run, or apt maintenance is under way or not known to
/// have ended.
pub(crate) fn unresolved_in(
    conn: &rusqlite::Connection,
    host_id: &str,
) -> Result<Option<String>, StoreError> {
    let key = ud_core::machine::machine_lock_key(host_id);
    if let Some((resource, quarantined)) = exclusive_holder(conn, &key)? {
        return Ok(Some(if quarantined {
            format!("its lock {resource} is quarantined for your decision")
        } else {
            format!("its lock {resource} is held")
        }));
    }
    let open: i64 = conn.query_row(
        "SELECT count(*) FROM item_runs r JOIN click_items i
           ON i.batch_id = r.batch_id AND i.item_id = r.item_id
         WHERE i.host_id = ?1 AND r.state <> 'ended'",
        [host_id],
        |r| r.get(0),
    )?;
    if open > 0 {
        return Ok(Some("a run on it has not ended".into()));
    }
    let runs: Vec<String> = {
        let mut st = conn.prepare(
            "SELECT r.run_id FROM item_runs r JOIN click_items i
               ON i.batch_id = r.batch_id AND i.item_id = r.item_id WHERE i.host_id = ?1",
        )?;
        st.query_map([host_id], |r| r.get(0))?
            .collect::<Result<_, _>>()?
    };
    for run in runs {
        if !crate::runs::outstanding_in(conn, &run)?.is_empty() {
            return Ok(Some(
                "a signed request of a run on it may still start or run".into(),
            ));
        }
    }
    let maint: i64 = conn.query_row(
        "SELECT count(*) FROM maintenance_requests WHERE host_id = ?1 AND state = 'running'",
        [host_id],
        |r| r.get(0),
    )?;
    if maint > 0 {
        return Ok(Some(
            "apt maintenance on it is not known to have ended".into(),
        ));
    }
    Ok(None)
}

fn draining_in(
    conn: &rusqlite::Connection,
    key: &str,
    now: DateTime<Utc>,
) -> Result<bool, StoreError> {
    let since: Option<Option<String>> = conn
        .query_row(
            "SELECT draining_since FROM host_locks WHERE lock_key = ?1",
            [key],
            |r| r.get(0),
        )
        .optional()?;
    Ok(match since.flatten() {
        Some(s) => crate::parse_ts(&s)? > now - chrono::Duration::seconds(DRAIN_STALE_SECS),
        None => false,
    })
}

fn maintenance_blocked_in(conn: &rusqlite::Connection, key: &str) -> Result<bool, StoreError> {
    if held_in(conn, key)?
        || key
            .strip_suffix("/machine")
            .is_some_and(|h| conflict_in(conn, h).unwrap_or(true))
    {
        return Ok(true);
    }
    for p in crate::run_record::pending_clicks_in(conn, None)? {
        if p.lock_key() == key {
            return Ok(true);
        }
    }
    Ok(false)
}

/// What an enrolment met of a host's machine (review P421 finding 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Continuity {
    /// The machine the host's bindings were made for, or a host's first.
    Kept,
    /// Another machine: another key or machine id than the recorded one.
    Another,
    /// A machine the desk could not confirm: no machine id read now
    /// matches one recorded for the host.
    Unconfirmed,
}

/// Whether `host_id` has a trusted key or an enrolment, something an
/// earlier machine left.
fn traced_in(tx: &rusqlite::Connection, host_id: &str) -> Result<bool, StoreError> {
    Ok(tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM host_keys WHERE host_id = ?1)
             OR EXISTS (SELECT 1 FROM host_enrolments WHERE host_id = ?1)",
        [host_id],
        |r| r.get(0),
    )?)
}

impl Store {
    /// Records `host_id`'s machine identity, refusing a duplicate (DESIGN
    /// 15.2.5): another host recorded with the same host key or machine id
    /// is named in the refusal, and nothing is recorded. A fact given as
    /// `None` keeps the one recorded (the enrolment's confirmation knows the
    /// host key; the capability probe adds the machine id).
    pub fn record_host_machine(
        &self,
        host_id: &str,
        host_key: Option<&str>,
        machine_id_sha256: Option<&str>,
        at: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        self.record_machine(host_id, host_key, machine_id_sha256, false, None, at)
            .map(|c| c != Continuity::Kept)
    }

    /// [`Self::record_host_machine`] for a probe that tried to read the
    /// machine id (DESIGN 15.2.4): `None` is a read that failed, which
    /// keeps the recorded id for the duplicate rule but makes it not
    /// current, so [`Self::desk_machine`] is unknown until a probe reads it
    /// again. A new host key without a read does the same.
    pub fn record_probed_machine(
        &self,
        host_id: &str,
        host_key: Option<&str>,
        machine_id_sha256: Option<&str>,
        at: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        self.record_machine(host_id, host_key, machine_id_sha256, true, None, at)
            .map(|c| c != Continuity::Kept)
    }

    /// [`Self::record_probed_machine`] for an enrolment's confirmation
    /// (review P421 finding 1): a host that has a recorded machine, key or
    /// enrolment keeps its bindings only when `machine_id_sha256`, read
    /// now, is the id recorded for it. Otherwise, another id or key
    /// included, its machine is another or unknown, and it is cleaned up
    /// as a replaced machine is, in this write, with each of `siblings`
    /// (the hosts with a trusted key that share its destination) and any
    /// sibling whose trusted key is not `host_key` (review P422 finding
    /// 1b).
    pub fn record_enrolled_machine(
        &self,
        host_id: &str,
        host_key: Option<&str>,
        machine_id_sha256: Option<&str>,
        siblings: &[String],
        at: DateTime<Utc>,
    ) -> Result<Continuity, StoreError> {
        self.record_machine(
            host_id,
            host_key,
            machine_id_sha256,
            true,
            Some(siblings),
            at,
        )
    }

    fn record_machine(
        &self,
        host_id: &str,
        host_key: Option<&str>,
        machine_id_sha256: Option<&str>,
        probed: bool,
        confirm: Option<&[String]>,
        at: DateTime<Utc>,
    ) -> Result<Continuity, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let other: Option<String> = tx
            .query_row(
                "SELECT host_id FROM host_machines WHERE host_id <> ?1
                 AND ((?2 IS NOT NULL AND host_key = ?2)
                      OR (?3 IS NOT NULL AND machine_id_sha256 = ?3))
                 ORDER BY host_id LIMIT 1",
                params![host_id, host_key, machine_id_sha256],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(other) = other {
            return Err(StoreError::Invalid(format!(
                "this machine is already enrolled as host {other:?}: a duplicate enrolment is \
                 refused"
            )));
        }
        // Review P321-C4: an unresolved machine's established identity is
        // not replaced; the owner resolves it first (Restore or Accept).
        let established: Option<(Option<String>, Option<String>)> = tx
            .query_row(
                "SELECT host_key, machine_id_sha256 FROM host_machines WHERE host_id = ?1",
                [host_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let changes = |old: &Option<String>, new: Option<&str>| matches!((old.as_deref(), new), (Some(o), Some(n)) if o != n);
        let replaced = established
            .as_ref()
            .is_some_and(|(key, id)| changes(key, host_key) || changes(id, machine_id_sha256))
            || match host_key {
                Some(k) => crate::auth::trusts_another_key_in(&tx, host_id, k)?,
                None => false,
            };
        let continuity = if replaced {
            Continuity::Another
        } else if confirm.is_some()
            && !matches!((&established, machine_id_sha256), (Some((_, Some(old))), Some(new)) if old == new)
            && (established.is_some() || traced_in(&tx, host_id)?)
        {
            Continuity::Unconfirmed
        } else {
            Continuity::Kept
        };
        if continuity != Continuity::Kept {
            if let Some(why) = unresolved_in(&tx, host_id)? {
                return Err(StoreError::Invalid(format!(
                    "host {host_id:?} now answers as another machine, but its machine is \
                     unresolved ({why}): resolve it first (Restore or Accept the host as it is)"
                )));
            }
            crate::revisions::replace_machine_in(&tx, host_id, at, host_key, continuity)?;
        }
        for sibling in confirm.unwrap_or_default() {
            let why = match host_key {
                Some(k) if continuity == Continuity::Kept => {
                    if !crate::auth::trusts_another_key_in(&tx, sibling, k)? {
                        continue;
                    }
                    Continuity::Another
                }
                _ => continuity,
            };
            if why != Continuity::Kept {
                crate::revisions::replace_machine_in(&tx, sibling, at, host_key, why)?;
            }
        }
        // Review P320-C2: a host enrolled again with an identity no other
        // host has is no longer in conflict.
        let before: Option<(Option<String>, bool)> = tx
            .query_row(
                "SELECT m.host_key, coalesce(c.current, 0) = 1 FROM host_machines m
                 LEFT JOIN host_machine_current c ON c.host_id = m.host_id
                 WHERE m.host_id = ?1",
                [host_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let current = match (machine_id_sha256, &before) {
            (Some(_), _) => true,
            (None, _) if probed => false,
            (None, Some((old, _))) if host_key.is_some_and(|k| Some(k) != old.as_deref()) => false,
            (None, Some((_, was))) => *was,
            (None, None) => false,
        };
        tx.execute(
            "INSERT INTO host_machines(host_id, host_key, machine_id_sha256, recorded_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(host_id) DO UPDATE SET host_key = coalesce(?2, host_key),
                 machine_id_sha256 = coalesce(?3, machine_id_sha256), recorded_at = ?4",
            params![host_id, host_key, machine_id_sha256, ts(at)],
        )?;
        let read = machine_id_sha256.is_some();
        tx.execute(
            "INSERT INTO host_machine_current(host_id, current, host_key)
             VALUES (?1, ?2, CASE WHEN ?4 THEN coalesce(?3,
                 (SELECT fingerprint FROM host_keys WHERE host_id = ?1)) END)
             ON CONFLICT(host_id) DO UPDATE SET current = ?2,
                 host_key = CASE WHEN ?4 THEN excluded.host_key ELSE host_key END",
            params![host_id, current, host_key, read],
        )?;
        settle_conflicts_in(&tx)?;
        tx.commit()?;
        Ok(continuity)
    }

    /// Review P348 finding 2: `host_id`'s recorded machine id is no longer
    /// current, after a re-check that failed or was refused once its probe
    /// was sent. The id stays for the duplicate rule.
    pub fn machine_not_current(&self, host_id: &str) -> Result<(), StoreError> {
        self.conn().execute(
            "UPDATE host_machine_current SET current = 0 WHERE host_id = ?1",
            [host_id],
        )?;
        Ok(())
    }

    /// Review P348 finding 2 (DESIGN 15.2.5): `host_id` shares a
    /// destination whose trusted key an enrolment of another host just
    /// replaced with `key`. Its trusted key becomes `key` and its machine id
    /// is no longer current. Its machine identity takes the new key too, so
    /// the hosts that share it are in conflict, and none of them is claimed
    /// until the owner removes one or moves its destination: two cards for
    /// one machine never hold two locks.
    pub fn share_host_key(
        &self,
        host_id: &str,
        key: &crate::HostKey,
        at: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        self.share_key(host_id, key, true, at)
    }

    /// [`Self::share_host_key`] for a sibling given to the enrolment's
    /// [`Self::record_enrolled_machine`], whose write already cleaned it up
    /// as a replaced machine where its machine or key changed (review P422
    /// finding 1b).
    pub fn share_enrolled_host_key(
        &self,
        host_id: &str,
        key: &crate::HostKey,
        at: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        self.share_key(host_id, key, false, at)
    }

    fn share_key(
        &self,
        host_id: &str,
        key: &crate::HostKey,
        reset: bool,
        at: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if reset && crate::auth::trusts_another_key_in(&tx, host_id, &key.fingerprint)? {
            crate::revisions::replace_machine_in(
                &tx,
                host_id,
                at,
                Some(&key.fingerprint),
                Continuity::Another,
            )?;
        }
        tx.execute(
            "INSERT INTO host_keys(host_id, fingerprint, key_type, enrolled_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(host_id) DO UPDATE SET fingerprint = excluded.fingerprint,
                 key_type = excluded.key_type, enrolled_at = excluded.enrolled_at",
            params![host_id, key.fingerprint, key.key_type, ts(key.enrolled_at)],
        )?;
        tx.execute(
            "UPDATE host_machine_current SET current = 0 WHERE host_id = ?1",
            [host_id],
        )?;
        tx.execute(
            "INSERT INTO host_machines(host_id, host_key, machine_id_sha256, recorded_at)
             VALUES (?1, ?2, NULL, ?3)
             ON CONFLICT(host_id) DO UPDATE SET host_key = ?2, recorded_at = ?3",
            params![host_id, key.fingerprint, ts(at)],
        )?;
        tx.execute(
            "UPDATE host_machines SET conflict = 1 WHERE host_key = ?1
             AND (SELECT count(*) FROM host_machines o WHERE o.host_key = ?1) > 1",
            [&key.fingerprint],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The lock key of `host_id`'s machine
    /// ([`ud_core::machine::machine_lock_key`]).
    pub fn host_lock_key(&self, host_id: &str) -> Result<String, StoreError> {
        Ok(ud_core::machine::machine_lock_key(host_id))
    }

    /// Review P321-C1: whether `key` is kept by maintenance its holder left
    /// unresolved, which only the follower ends: not worth waiting for.
    pub fn maintenance_left(&self, key: &str) -> Result<bool, StoreError> {
        Ok(self.conn().query_row(
            "SELECT EXISTS (SELECT 1 FROM host_maintenance WHERE lock_key = ?1
                            AND left_at IS NOT NULL)",
            [key],
            |r| r.get(0),
        )?)
    }

    /// Whether `host_id`, reached locally when `local`, is the desk's own
    /// machine (DESIGN 15.2.4): its recorded machine id against the desk's
    /// `/etc/machine-id` read now. The recorded id counts only while it is
    /// current and was read through the key the desk trusts for the host
    /// now (review P348 finding 1); otherwise the machine is unknown.
    pub fn desk_machine(
        &self,
        host_id: &str,
        local: bool,
    ) -> Result<ud_core::identity::DeskMachine, StoreError> {
        desk_machine_in(&self.conn(), host_id, local)
    }

    /// `host_id`'s recorded machine id, while it is current and was read
    /// through the key the desk trusts for the host now.
    pub fn current_machine_id(&self, host_id: &str) -> Result<Option<String>, StoreError> {
        current_machine_in(&self.conn(), host_id)
    }

    /// Review P422 finding 1b: whether what was set up on `host_id` is
    /// suspended: a machine id is recorded for it, but is not current (a
    /// probe could not read it, or read it through a key the desk no
    /// longer trusts). Discovery, the roots, the staged helpers and the
    /// request key serve nothing until a probe reads the id again.
    pub fn machine_suspended(&self, host_id: &str) -> Result<bool, StoreError> {
        suspended_in(&self.conn(), host_id)
    }

    /// The machine id recorded for `host_id`, current or not.
    pub fn recorded_machine_id(&self, host_id: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn()
            .query_row(
                "SELECT machine_id_sha256 FROM host_machines WHERE host_id = ?1",
                [host_id],
                |r| r.get(0),
            )
            .optional()?
            .flatten())
    }

    /// Review P320-C2: whether `host_id`'s machine is enrolled twice.
    pub fn machine_conflict(&self, host_id: &str) -> Result<bool, StoreError> {
        conflict_in(&self.conn(), host_id)
    }

    /// Review P320-C2: why `host_id`'s identity may not change now, if so.
    pub fn host_unresolved(&self, host_id: &str) -> Result<Option<String>, StoreError> {
        unresolved_in(&self.conn(), host_id)
    }

    /// Review P320-C1: maintenance request `request_id` may run from now:
    /// recorded *running*, before its `go` is signed, with what following
    /// it needs (review P321-C3). Review P321-C1: refused while another
    /// request on the machine is not known to have ended, so no further
    /// maintenance is sent to it until that one ends or is barred.
    pub fn maintenance_request_started(
        &self,
        r: &NewRequest<'_>,
        at: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let key = ud_core::machine::machine_lock_key(r.host_id);
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let held: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM host_maintenance WHERE lock_key = ?1 AND left_at IS NULL)",
            [&key],
            |q| q.get(0),
        )?;
        if !held {
            return Err(StoreError::Invalid(
                "a maintenance request is sent only under the host's maintenance".into(),
            ));
        }
        let open: i64 = tx.query_row(
            "SELECT count(*) FROM maintenance_requests WHERE lock_key = ?1 AND state = 'running'",
            [&key],
            |q| q.get(0),
        )?;
        // Review P322-C2: the check's own snapshot of the host must still be
        // the host's: a host edited since the check began is not sent to.
        let current = crate::revisions::current_rev(&tx)?;
        let now_ctx = crate::revisions::load_sources(&tx, current)?
            .and_then(|(_, c)| c.trust_context(r.host_id));
        let then_ctx = crate::revisions::load_sources(&tx, r.catalog_rev)?
            .and_then(|(_, c)| c.trust_context(r.host_id));
        if then_ctx.as_deref() != Some(r.connection) || now_ctx != then_ctx {
            return Err(StoreError::Invalid(
                "the host's connection changed since this check began; nothing is sent on the \
                 older one"
                    .into(),
            ));
        }
        if open > 0 {
            return Err(StoreError::Invalid(
                "an earlier maintenance request on this machine is not known to have ended; \
                 nothing more is sent until it is"
                    .into(),
            ));
        }
        // The host key the check connected under (its enrolment revision's)
        // must still be the host's: its current enrolment's, which the app's
        // known_hosts pins, and the machine identity recorded for it.
        let host_key = crate::enrolments::rev_in(&tx, r.host_id, r.enrolment_rev)?
            .ok_or_else(|| {
                StoreError::Invalid("the check's enrolment revision is not stored".into())
            })?
            .enrolment
            .host_key;
        let now_key = crate::enrolments::latest_in(&tx, r.host_id)?.map(|e| e.enrolment.host_key);
        let machine_key: Option<String> = tx
            .query_row(
                "SELECT host_key FROM host_machines WHERE host_id = ?1",
                [r.host_id],
                |q| q.get(0),
            )
            .optional()?
            .flatten();
        if now_key.as_ref() != Some(&host_key)
            || machine_key
                .as_ref()
                .is_some_and(|k| Some(k) != host_key.as_ref())
        {
            return Err(StoreError::Invalid(
                "the host's identity changed since this check began; nothing is sent to it".into(),
            ));
        }
        tx.execute(
            "INSERT INTO maintenance_requests(request_id, lock_key, host_id, record_id, check_id,
                 enrolment_rev, verb, catalog_rev, connection, host_key, key_slot, state,
                 started_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'running', ?12)",
            params![
                r.request_id,
                key,
                r.host_id,
                r.record_id,
                r.check_id,
                r.enrolment_rev,
                r.verb,
                r.catalog_rev,
                r.connection,
                machine_key,
                r.key_slot,
                ts(at)
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Review P320-C1: maintenance request `request_id` is known to have
    /// ended, or never to start.
    pub fn maintenance_request_ended(
        &self,
        request_id: &str,
        at: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        self.conn().execute(
            "UPDATE maintenance_requests SET state = 'ended', ended_at = ?2
             WHERE request_id = ?1 AND state = 'running'",
            params![request_id, ts(at)],
        )?;
        Ok(())
    }

    /// The exclusive holder of `key`, if any: `(resource, quarantined)`.
    pub fn lock_holder(&self, key: &str) -> Result<Option<(String, bool)>, StoreError> {
        exclusive_holder(&self.conn(), key)
    }

    /// At the desk's start, before anything is scheduled (the state
    /// directory's lock shows no other desk runs): apt maintenance, reads
    /// in flight and drains a stopped desk left are ended. None of them
    /// can still be running, and each would otherwise hold or slow its
    /// host for good. Returns how many were ended.
    pub fn clear_host_lock_transients(&self) -> Result<usize, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        // Review P320-C1: maintenance whose requests are not known to have
        // ended keeps its lock; the desk follows them.
        let mut n = tx.execute(
            "DELETE FROM host_maintenance WHERE NOT EXISTS (
                 SELECT 1 FROM maintenance_requests m
                 WHERE m.lock_key = host_maintenance.lock_key AND m.state = 'running')",
            [],
        )?;
        // What is left is followed: no holder of it runs any more.
        tx.execute(
            "UPDATE host_maintenance SET left_at = coalesce(left_at, ?1)",
            [ts(Utc::now())],
        )?;
        n += tx.execute("DELETE FROM host_reads", [])?;
        n += tx.execute(
            "UPDATE host_locks SET draining_since = NULL WHERE draining_since IS NOT NULL",
            [],
        )?;
        tx.commit()?;
        Ok(n)
    }

    /// The lock's epoch now (0 before it was ever taken).
    pub fn lock_epoch(&self, key: &str) -> Result<i64, StoreError> {
        epoch_in(&self.conn(), key)
    }

    /// An exclusive taker stops admitting reads on `key` (the drain). The
    /// claim or maintenance that follows ends it.
    pub fn begin_drain(&self, key: &str, at: DateTime<Utc>) -> Result<(), StoreError> {
        self.conn().execute(
            "INSERT INTO host_locks(lock_key, epoch, draining_since) VALUES (?1, 0, ?2)
             ON CONFLICT(lock_key) DO UPDATE SET draining_since = ?2",
            params![key, ts(at)],
        )?;
        Ok(())
    }

    /// Ends a drain that took no lock (the taker waits on another holder).
    pub fn end_drain(&self, key: &str) -> Result<(), StoreError> {
        self.conn().execute(
            "UPDATE host_locks SET draining_since = NULL WHERE lock_key = ?1",
            [key],
        )?;
        Ok(())
    }

    /// How many reads of `key` are in flight.
    pub fn reads_in_flight(&self, key: &str) -> Result<i64, StoreError> {
        Ok(self.conn().query_row(
            "SELECT count(*) FROM host_reads WHERE lock_key = ?1",
            [key],
            |r| r.get(0),
        )?)
    }

    /// Admits a read of `key` under the lock's epoch: `None` while an
    /// exclusive operation holds it or a drain is under way (the read waits
    /// until the lock is released).
    pub fn admit_read(
        &self,
        read_id: &str,
        key: &str,
        at: DateTime<Utc>,
    ) -> Result<Option<i64>, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if held_in(&tx, key)? || draining_in(&tx, key, at)? {
            return Ok(None);
        }
        let epoch = epoch_in(&tx, key)?;
        tx.execute(
            "INSERT INTO host_reads(read_id, lock_key, epoch, admitted_at) VALUES (?1, ?2, ?3, ?4)",
            params![read_id, key, epoch, ts(at)],
        )?;
        tx.commit()?;
        Ok(Some(epoch))
    }

    /// Ends a read: [`ReadEnd::Published`] if the epoch is the one it was
    /// admitted under and no exclusive holder is present, else
    /// [`ReadEnd::Overlapped`].
    pub fn end_read(&self, read_id: &str) -> Result<ReadEnd, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let end = end_read_in(&tx, read_id)?;
        tx.commit()?;
        Ok(end)
    }

    /// Review P324-C7: ends health read `read_id` and, only if it is
    /// published (the lock's epoch unchanged since it was admitted, and no
    /// exclusive holder), records its result, in one transaction, so no
    /// operation that took the lock meanwhile, and published its own
    /// result, is overwritten by an older read. `check_id`: the full check
    /// it was read in, recorded with it (review P411-4); `None` for a row's
    /// Re-check.
    #[allow(clippy::too_many_arguments)]
    pub fn end_read_with_health(
        &self,
        read_id: &str,
        record_id: &str,
        host_id: &str,
        ok: bool,
        detail: &serde_json::Value,
        at: DateTime<Utc>,
        check_id: Option<i64>,
    ) -> Result<ReadEnd, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let row: Option<(String, i64)> = tx
            .query_row(
                "SELECT lock_key, epoch FROM host_reads WHERE read_id = ?1",
                [read_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((key, epoch)) = row else {
            return Err(StoreError::Invalid(format!(
                "no read {read_id:?} in flight"
            )));
        };
        tx.execute("DELETE FROM host_reads WHERE read_id = ?1", [read_id])?;
        let end = if epoch_in(&tx, &key)? == epoch && !held_in(&tx, &key)? {
            health_in(&tx, record_id, host_id, ok, detail, at, check_id)?;
            ReadEnd::Published
        } else {
            ReadEnd::Overlapped
        };
        tx.commit()?;
        Ok(end)
    }

    /// Review P324-C2 and C7: the passing health result a confirmed Restore
    /// from the row publishes, in one transaction with its checks: run
    /// `run_id` still holds the host's lock (its held hold), and record
    /// `record_id`'s card is still the one the run updated (its SHA-256 in
    /// the current catalog), so an edited card never gets the old card's
    /// verification. `false`: not published.
    pub fn publish_restore_health(
        &self,
        run_id: &str,
        record_id: &str,
        detail: &serde_json::Value,
        at: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let row: Option<(String, String, String)> = tx
            .query_row(
                "SELECT i.host_id, i.card_sha256, i.record_id FROM item_runs r JOIN click_items i
                   ON i.batch_id = r.batch_id AND i.item_id = r.item_id
                 WHERE r.run_id = ?1 AND r.state = 'running'
                   AND EXISTS (SELECT 1 FROM resource_holds h WHERE h.batch_id = r.batch_id
                               AND h.item_id = r.item_id AND h.state = 'held')",
                [run_id],
                |q| Ok((q.get(0)?, q.get(1)?, q.get(2)?)),
            )
            .optional()?;
        let Some((host_id, card_sha256, run_record)) = row else {
            return Ok(false);
        };
        if run_record != record_id {
            return Ok(false);
        }
        let current = crate::revisions::current_rev(&tx)?;
        let same_card = crate::revisions::load_sources(&tx, current)?
            .and_then(|(_, c)| c.record(record_id).map(|r| r.to_toml()))
            .is_some_and(|t| ud_core::checker::card_sha256(&t) == card_sha256);
        if !same_card {
            return Ok(false);
        }
        health_in(&tx, record_id, &host_id, true, detail, at, None)?;
        tx.commit()?;
        Ok(true)
    }

    /// Whether apt maintenance on `key` must wait (the lowest priority): an
    /// exclusive operation holds it, or a clicked item of the machine waits
    /// to be taken up.
    pub fn maintenance_blocked(&self, key: &str) -> Result<bool, StoreError> {
        maintenance_blocked_in(&self.conn(), key)
    }

    /// Takes `key` for apt maintenance, at the lowest priority
    /// ([`Store::maintenance_blocked`]), after the caller's own drain
    /// ([`Store::begin_drain`]); raises the epoch, which ends the drain.
    /// `false`: not taken; the caller ends its drain and tries again later.
    pub fn begin_maintenance(&self, key: &str, at: DateTime<Utc>) -> Result<bool, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if maintenance_blocked_in(&tx, key)? {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO host_maintenance(lock_key, started_at) VALUES (?1, ?2)",
            params![key, ts(at)],
        )?;
        raise_epoch(&tx, key)?;
        tx.commit()?;
        Ok(true)
    }

    /// Ends apt maintenance on `key`, unless one of its requests is not
    /// known to have ended (review P320-C1): then it keeps the lock, and
    /// `false` is returned; the desk follows the requests, and ends it once
    /// none is left running.
    pub fn end_maintenance(&self, key: &str) -> Result<bool, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let running: i64 = tx.query_row(
            "SELECT count(*) FROM maintenance_requests WHERE lock_key = ?1 AND state = 'running'",
            [key],
            |r| r.get(0),
        )?;
        if running > 0 {
            tx.execute(
                "UPDATE host_maintenance SET left_at = coalesce(left_at, ?2) WHERE lock_key = ?1",
                params![key, ts(Utc::now())],
            )?;
            tx.commit()?;
            return Ok(false);
        }
        tx.execute("DELETE FROM host_maintenance WHERE lock_key = ?1", [key])?;
        tx.commit()?;
        Ok(true)
    }

    /// Review P320-C1: the requests of maintenance its holder left (or a
    /// desk restart left) that are not known to have ended. Only these are
    /// followed, so the follower never ends a maintenance still under way.
    pub fn left_maintenance_requests(&self) -> Result<Vec<LeftRequest>, StoreError> {
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT r.request_id, r.host_id, r.record_id, r.check_id, r.enrolment_rev,
                    r.catalog_rev, r.host_key, r.key_slot,
                    (SELECT host_key FROM host_machines WHERE host_id = r.host_id)
             FROM maintenance_requests r JOIN host_maintenance m ON m.lock_key = r.lock_key
             WHERE r.state = 'running' AND m.left_at IS NOT NULL ORDER BY r.started_at",
        )?;
        Ok(st
            .query_map([], |q| {
                Ok(LeftRequest {
                    request_id: q.get(0)?,
                    host_id: q.get(1)?,
                    record_id: q.get(2)?,
                    check_id: q.get(3)?,
                    enrolment_rev: q.get(4)?,
                    catalog_rev: q.get(5)?,
                    host_key: q.get(6)?,
                    key_slot: q.get(7)?,
                    current_host_key: q.get(8)?,
                })
            })?
            .collect::<Result<_, _>>()?)
    }

    /// Review P320-C1: ends left maintenance whose requests have all ended.
    pub fn end_left_maintenance(&self) -> Result<usize, StoreError> {
        Ok(self.conn().execute(
            "DELETE FROM host_maintenance WHERE left_at IS NOT NULL AND NOT EXISTS (
                 SELECT 1 FROM maintenance_requests r
                 WHERE r.lock_key = host_maintenance.lock_key AND r.state = 'running')",
            [],
        )?)
    }

    /// Records a health result of a tracked item, as is (tests and
    /// fixtures; the desk publishes through [`Store::end_read_with_health`]
    /// and [`Store::publish_restore_health`]).
    pub fn record_health(
        &self,
        record_id: &str,
        host_id: &str,
        ok: bool,
        detail: &serde_json::Value,
        at: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        health_in(&self.conn(), record_id, host_id, ok, detail, at, None)
    }

    /// Since when record `record_id` has failed its published health runs
    /// without a passing one between, if its latest one failed.
    pub fn not_working_since(&self, record_id: &str) -> Result<Option<DateTime<Utc>>, StoreError> {
        let conn = self.conn();
        let latest_ok: Option<i64> = conn
            .query_row(
                "SELECT ok FROM health_results WHERE record_id = ?1 ORDER BY seq DESC LIMIT 1",
                [record_id],
                |r| r.get(0),
            )
            .optional()?;
        if latest_ok != Some(0) {
            return Ok(None);
        }
        let since: String = conn.query_row(
            "SELECT at FROM health_results WHERE record_id = ?1 AND ok = 0
             AND seq > coalesce((SELECT max(seq) FROM health_results
                                 WHERE record_id = ?1 AND ok = 1), 0)
             ORDER BY seq LIMIT 1",
            [record_id],
            |r| r.get(0),
        )?;
        Ok(Some(crate::parse_ts(&since)?))
    }
}

/// The SHA-256 of the desk's own `/etc/machine-id`, as the probe records a
/// host's, or `None` when it cannot be read.
pub fn desk_machine_id() -> Option<String> {
    ud_core::identity::machine_id_sha256(&std::fs::read_to_string("/etc/machine-id").ok()?)
}

pub(crate) fn desk_machine_in(
    conn: &rusqlite::Connection,
    host_id: &str,
    local: bool,
) -> Result<ud_core::identity::DeskMachine, StoreError> {
    Ok(ud_core::identity::DeskMachine::of(
        local,
        desk_machine_id().as_deref(),
        current_machine_in(conn, host_id)?.as_deref(),
    ))
}

pub(crate) fn suspended_in(conn: &rusqlite::Connection, host_id: &str) -> Result<bool, StoreError> {
    let recorded: Option<Option<String>> = conn
        .query_row(
            "SELECT machine_id_sha256 FROM host_machines WHERE host_id = ?1",
            [host_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(recorded.flatten().is_some() && current_machine_in(conn, host_id)?.is_none())
}

pub(crate) fn current_machine_in(
    conn: &rusqlite::Connection,
    host_id: &str,
) -> Result<Option<String>, StoreError> {
    let current: Option<Option<String>> = conn
        .query_row(
            "SELECT CASE WHEN c.current = 1
                 AND c.host_key IS (SELECT fingerprint FROM host_keys WHERE host_id = m.host_id)
                 THEN m.machine_id_sha256 END
             FROM host_machines m JOIN host_machine_current c ON c.host_id = m.host_id
             WHERE m.host_id = ?1",
            [host_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(current.flatten())
}

/// Keeps `why` as `host_id`'s reset notice (review P422 finding 1d),
/// replacing an earlier one with a new notice under an id never used
/// before (review P423 A.2).
pub(crate) fn note_reset_in(
    tx: &rusqlite::Connection,
    host_id: &str,
    why: Continuity,
    at: DateTime<Utc>,
) -> Result<(), StoreError> {
    let reason = match why {
        Continuity::Kept => return Ok(()),
        Continuity::Another => "another",
        Continuity::Unconfirmed => "unconfirmed",
    };
    tx.execute(
        "DELETE FROM host_reset_notices WHERE host_id = ?1",
        [host_id],
    )?;
    tx.execute(
        "INSERT INTO host_reset_notices(host_id, reason, at) VALUES (?1, ?2, ?3)",
        params![host_id, reason, ts(at)],
    )?;
    Ok(())
}

impl Store {
    /// The notice id, why and when `host_id`'s set-up was last reset
    /// because another or an unconfirmed machine answered, until the owner
    /// dismisses it (review P422 finding 1d).
    pub fn reset_notice(
        &self,
        host_id: &str,
    ) -> Result<Option<(i64, Continuity, DateTime<Utc>)>, StoreError> {
        let row: Option<(i64, String, String)> = self
            .conn()
            .query_row(
                "SELECT id, reason, at FROM host_reset_notices WHERE host_id = ?1",
                [host_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        row.map(|(id, reason, at)| {
            let why = match reason.as_str() {
                "another" => Continuity::Another,
                "unconfirmed" => Continuity::Unconfirmed,
                other => return Err(StoreError::Corrupt(format!("reset reason {other:?}"))),
            };
            Ok((id, why, crate::parse_ts(&at)?))
        })
        .transpose()
    }

    /// Dismisses `host_id`'s reset notice `notice`, the one the owner's
    /// page showed (review P423 A.2); `false` if the host has no such
    /// notice, as when a later reset replaced it.
    pub fn dismiss_reset_notice(&self, host_id: &str, notice: i64) -> Result<bool, StoreError> {
        Ok(self.conn().execute(
            "DELETE FROM host_reset_notices WHERE host_id = ?1 AND id = ?2",
            params![host_id, notice],
        )? > 0)
    }
}
