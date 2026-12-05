//! Assistant-led discovery's records (DESIGN 7.8; PLAN Task 20b): which
//! hosts may be explored and where, the sessions the owner starts with
//! their budgets, the log of every operation, and the owner's consents.

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};

use crate::{Store, StoreError, parse_ts, ts};

/// What [`Store::open_discovery_shown`] did.
#[derive(Debug, PartialEq, Eq)]
pub enum DiscoveryOpened<T> {
    /// The session's id, and what the check gave.
    Opened(i64, T),
    /// Discovery is off for the host.
    Off,
    /// The host's destination token is no longer the one shown.
    Moved,
    /// The host's machine is unconfirmed (review P422 finding 1b).
    Suspended,
}

/// Why no discovery session reads a host whose machine is unconfirmed
/// (review P422 finding 1b, [`Store::machine_suspended`]).
pub const SUSPENDED: &str = "This host's machine could not be confirmed, so its discovery is \
                             suspended. Re-check the host or enrol it again in Monitoring.";

/// What the owner allows on one host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryHost {
    pub host_id: String,
    pub enabled: bool,
    pub roots: Vec<String>,
    /// The owner's patterns, beyond the built-in ones.
    pub denylist: Vec<String>,
}

/// A session's budget (DESIGN 7.8: 200 operations, 8 MiB, 15 minutes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    pub ops: i64,
    pub bytes: i64,
    pub minutes: i64,
}

impl Default for Budget {
    fn default() -> Budget {
        Budget {
            ops: 200,
            bytes: 8 * 1024 * 1024,
            minutes: 15,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoverySession {
    pub id: i64,
    pub host_id: String,
    /// A directed request (*find how this harness updates its plugins*).
    pub request: Option<String>,
    pub launch_id: Option<String>,
    pub ops_left: i64,
    pub bytes_left: i64,
    pub expires_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
}

/// The most documentation resources one session lists.
pub const RESOURCES_MAX: i64 = 200;

/// A documentation resource the assistant may fetch by id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryResource {
    pub id: i64,
    pub session: i64,
    /// Canonical (`ud_adapters::docs::canonical`).
    pub url: String,
    /// `extracted`, `upstream` or `owner`.
    pub source: String,
    pub added_at: DateTime<Utc>,
}

/// The most refusals before a reservation one session logs: as many as a
/// default budget has operations, so a session's log stays as bounded as
/// its operations keep it.
pub const REFUSALS_LOGGED_MAX: i64 = 200;

/// The outcome of a logged refusal before a reservation.
pub const REFUSED_BEFORE_CHECKER: &str = "refused_before_checker";

/// What a reservation came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reservation {
    Granted,
    /// Refused, and this call ended the session: its budget is used up or
    /// its time is over. The refusal is logged.
    Ended,
    /// Refused: the session had ended already, or there is none.
    Inactive,
}

/// One logged operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryEntry {
    pub op: String,
    pub target: String,
    pub bytes: i64,
    pub outcome: String,
    pub at: DateTime<Utc>,
}

fn json_list(v: &[String]) -> Result<String, StoreError> {
    serde_json::to_string(v).map_err(|e| StoreError::Invalid(e.to_string()))
}

/// The owner's own denylist patterns for `host_id` (none without a row),
/// on a given connection or transaction.
pub(crate) fn owner_denylist_in(
    conn: &rusqlite::Connection,
    host_id: &str,
) -> Result<Vec<String>, StoreError> {
    use rusqlite::OptionalExtension;
    let raw: Option<String> = conn
        .query_row(
            "SELECT denylist FROM discovery_hosts WHERE host_id = ?1",
            [host_id],
            |r| r.get(0),
        )
        .optional()?;
    raw.map(|s| parse_list(&s))
        .transpose()
        .map(Option::unwrap_or_default)
}

fn parse_list(s: &str) -> Result<Vec<String>, StoreError> {
    serde_json::from_str(s).map_err(|_| StoreError::Corrupt("discovery list".into()))
}

fn refund(conn: &rusqlite::Connection, id: i64, bytes: i64) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE discovery_sessions SET bytes_left = bytes_left + ?2 WHERE id = ?1",
        params![id, bytes.max(0)],
    )?;
    Ok(())
}

fn log(
    conn: &rusqlite::Connection,
    id: i64,
    op: &str,
    target: &str,
    bytes: i64,
    outcome: &str,
    now: DateTime<Utc>,
) -> Result<(), StoreError> {
    conn.execute(
        "INSERT INTO discovery_log (session, op, target, bytes, outcome, at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![id, op, target, bytes, outcome, ts(now)],
    )?;
    Ok(())
}

impl Store {
    /// The owner's settings for exploring `host_id`.
    pub fn set_discovery_host(&self, h: &DiscoveryHost) -> Result<(), StoreError> {
        self.run_destination_write_hook();
        self.conn().execute(
            "INSERT INTO discovery_hosts (host_id, enabled, roots, denylist) VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT (host_id) DO UPDATE SET enabled = ?2, roots = ?3, denylist = ?4",
            params![
                h.host_id,
                h.enabled,
                json_list(&h.roots)?,
                json_list(&h.denylist)?
            ],
        )?;
        Ok(())
    }

    /// As [`Store::set_discovery_host`], only while the host's card in the
    /// current catalog has the settings digest `shown`, the one the owner's
    /// page showed (review P412): checked and written in one transaction,
    /// so a move committed in between writes nothing. `false` when nothing
    /// was written.
    pub fn set_discovery_host_shown(
        &self,
        h: &DiscoveryHost,
        shown: &str,
    ) -> Result<bool, StoreError> {
        self.run_destination_write_hook();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if !crate::revisions::shows_destination(&tx, &h.host_id, shown)? {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO discovery_hosts (host_id, enabled, roots, denylist) VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT (host_id) DO UPDATE SET enabled = ?2, roots = ?3, denylist = ?4",
            params![
                h.host_id,
                h.enabled,
                json_list(&h.roots)?,
                json_list(&h.denylist)?
            ],
        )?;
        tx.commit()?;
        Ok(true)
    }

    pub fn discovery_host(&self, host_id: &str) -> Result<Option<DiscoveryHost>, StoreError> {
        let row = self
            .conn()
            .query_row(
                "SELECT enabled, roots, denylist FROM discovery_hosts WHERE host_id = ?1",
                [host_id],
                |r| {
                    Ok((
                        r.get::<_, bool>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?;
        row.map(|(enabled, roots, denylist)| {
            Ok(DiscoveryHost {
                host_id: host_id.to_owned(),
                enabled,
                roots: parse_list(&roots)?,
                denylist: parse_list(&denylist)?,
            })
        })
        .transpose()
    }

    /// A new session for `host_id`, belonging to the assistant launch
    /// `launch_id` the owner started it for (review P63-C5); returns its
    /// id.
    pub fn start_discovery(
        &self,
        host_id: &str,
        request: Option<&str>,
        launch_id: &str,
        budget: Budget,
        now: DateTime<Utc>,
    ) -> Result<i64, StoreError> {
        let conn = self.conn();
        if crate::host_lock::suspended_in(&conn, host_id)? {
            return Err(StoreError::Invalid(SUSPENDED.into()));
        }
        conn.execute(
            "INSERT INTO discovery_sessions \
             (host_id, request, launch_id, ops_left, bytes_left, expires_at, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                host_id,
                request,
                launch_id,
                budget.ops,
                budget.bytes,
                ts(now + chrono::Duration::minutes(budget.minutes)),
                ts(now)
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// A session for `host_id` that no launch may use yet, opened only
    /// while discovery is enabled for the host, in one transaction with
    /// `check`, which is given its id: an error from `check` leaves no
    /// row. `None` when the host's discovery is off.
    pub fn open_discovery<T, E: From<StoreError>>(
        &self,
        host_id: &str,
        request: Option<&str>,
        budget: Budget,
        now: DateTime<Utc>,
        check: impl FnOnce(i64) -> Result<T, E>,
    ) -> Result<Option<(i64, T)>, E> {
        let mut conn = self.conn();
        let tx = conn.transaction().map_err(StoreError::from)?;
        if crate::host_lock::suspended_in(&tx, host_id)? {
            return Err(StoreError::Invalid(SUSPENDED.into()).into());
        }
        let opened = tx
            .execute(
                "INSERT INTO discovery_sessions \
                 (host_id, request, launch_id, ops_left, bytes_left, expires_at, created_at) \
                 SELECT ?1, ?2, NULL, ?3, ?4, ?5, ?6 WHERE EXISTS \
                 (SELECT 1 FROM discovery_hosts WHERE host_id = ?1 AND enabled)",
                params![
                    host_id,
                    request,
                    budget.ops,
                    budget.bytes,
                    ts(now + chrono::Duration::minutes(budget.minutes)),
                    ts(now)
                ],
            )
            .map_err(StoreError::from)?;
        if opened == 0 {
            return Ok(None);
        }
        let id = tx.last_insert_rowid();
        let checked = check(id)?;
        tx.commit().map_err(StoreError::from)?;
        Ok(Some((id, checked)))
    }

    /// As [`Store::open_discovery`], for a Discover from an owner's page
    /// (review P416): the session is opened only while `host_id`'s
    /// destination token is still `shown`, the one the page showed,
    /// checked in the same transaction as discovery's being on.
    pub fn open_discovery_shown<T, E: From<StoreError>>(
        &self,
        host_id: &str,
        shown: &str,
        request: Option<&str>,
        budget: Budget,
        now: DateTime<Utc>,
        check: impl FnOnce(i64) -> Result<T, E>,
    ) -> Result<DiscoveryOpened<T>, E> {
        self.run_destination_write_hook();
        let mut conn = self.conn();
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(StoreError::from)?;
        if !crate::revisions::shows_destination(&tx, host_id, shown)? {
            return Ok(DiscoveryOpened::Moved);
        }
        if crate::host_lock::suspended_in(&tx, host_id)? {
            return Ok(DiscoveryOpened::Suspended);
        }
        let opened = tx
            .execute(
                "INSERT INTO discovery_sessions \
                 (host_id, request, launch_id, ops_left, bytes_left, expires_at, created_at) \
                 SELECT ?1, ?2, NULL, ?3, ?4, ?5, ?6 WHERE EXISTS \
                 (SELECT 1 FROM discovery_hosts WHERE host_id = ?1 AND enabled)",
                params![
                    host_id,
                    request,
                    budget.ops,
                    budget.bytes,
                    ts(now + chrono::Duration::minutes(budget.minutes)),
                    ts(now)
                ],
            )
            .map_err(StoreError::from)?;
        if opened == 0 {
            return Ok(DiscoveryOpened::Off);
        }
        let id = tx.last_insert_rowid();
        let checked = check(id)?;
        tx.commit().map_err(StoreError::from)?;
        Ok(DiscoveryOpened::Opened(id, checked))
    }

    /// Gives an open session no launch has used to `launch_id`.
    pub fn bind_discovery(&self, id: i64, launch_id: &str) -> Result<bool, StoreError> {
        Ok(self.conn().execute(
            "UPDATE discovery_sessions SET launch_id = ?2 \
             WHERE id = ?1 AND launch_id IS NULL AND ended_at IS NULL",
            params![id, launch_id],
        )? == 1)
    }

    pub fn discovery_session(&self, id: i64) -> Result<Option<DiscoverySession>, StoreError> {
        let row = self
            .conn()
            .query_row(
                "SELECT host_id, request, launch_id, ops_left, bytes_left, expires_at, \
                 created_at, ended_at FROM discovery_sessions WHERE id = ?1",
                [id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, Option<String>>(7)?,
                    ))
                },
            )
            .optional()?;
        row.map(
            |(host_id, request, launch_id, ops_left, bytes_left, expires, created, ended)| {
                Ok(DiscoverySession {
                    id,
                    host_id,
                    request,
                    launch_id,
                    ops_left,
                    bytes_left,
                    expires_at: parse_ts(&expires)?,
                    created_at: parse_ts(&created)?,
                    ended_at: ended.as_deref().map(parse_ts).transpose()?,
                })
            },
        )
        .transpose()
    }

    /// Host `host_id`'s newest `limit` sessions, newest first.
    pub fn discovery_sessions(
        &self,
        host_id: &str,
        limit: usize,
    ) -> Result<Vec<DiscoverySession>, StoreError> {
        let ids: Vec<i64> = {
            let conn = self.conn();
            let mut q = conn.prepare(
                "SELECT id FROM discovery_sessions WHERE host_id = ?1 ORDER BY id DESC LIMIT ?2",
            )?;
            let rows = q.query_map(
                params![host_id, i64::try_from(limit).unwrap_or(i64::MAX)],
                |r| r.get(0),
            )?;
            rows.collect::<Result<_, _>>()?
        };
        ids.into_iter()
            .filter_map(|id| self.discovery_session(id).transpose())
            .collect()
    }

    /// The ids of `host_id`'s sessions that belong to `launch_id` and are
    /// open at `now` (not ended, not expired), oldest first.
    pub fn open_discovery_sessions(
        &self,
        host_id: &str,
        launch_id: &str,
        now: DateTime<Utc>,
    ) -> Result<Vec<i64>, StoreError> {
        let conn = self.conn();
        let mut q = conn.prepare(
            "SELECT id FROM discovery_sessions WHERE host_id = ?1 AND launch_id = ?2 \
             AND ended_at IS NULL AND expires_at > ?3 ORDER BY id",
        )?;
        let rows = q.query_map(params![host_id, launch_id, ts(now)], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Reserves one operation and `bytes` of session `id`'s budget, in one
    /// statement, so parallel calls cannot overspend it (DESIGN 7.8). A
    /// refusal for a session still open ends it, and that one refusal is
    /// logged as `op` on `target`, in the same transaction: however many
    /// calls race the exhaustion, one entry records it (review P64-C4).
    /// The transaction takes the write lock first, so racing calls on
    /// other connections wait for it (review P66-C2).
    pub fn reserve_discovery(
        &self,
        id: i64,
        bytes: i64,
        op: &str,
        target: &str,
        now: DateTime<Utc>,
    ) -> Result<Reservation, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let granted = tx.execute(
            "UPDATE discovery_sessions SET ops_left = ops_left - 1, bytes_left = bytes_left - ?2 \
             WHERE id = ?1 AND ended_at IS NULL AND ops_left >= 1 AND bytes_left >= ?2 \
             AND expires_at > ?3",
            params![id, bytes, ts(now)],
        )? == 1;
        let r = if granted {
            Reservation::Granted
        } else if tx.execute(
            "UPDATE discovery_sessions SET ended_at = ?2 WHERE id = ?1 AND ended_at IS NULL",
            params![id, ts(now)],
        )? == 1
        {
            log(&tx, id, op, target, 0, "budget_exhausted", now)?;
            Reservation::Ended
        } else {
            Reservation::Inactive
        };
        tx.commit()?;
        Ok(r)
    }

    /// Gives back what a reservation did not use.
    pub fn refund_discovery(&self, id: i64, bytes: i64) -> Result<(), StoreError> {
        refund(&self.conn(), id, bytes)
    }

    /// Settles a reserved operation: gives back `left_over` and logs
    /// it, both or neither.
    #[allow(clippy::too_many_arguments)]
    pub fn settle_discovery(
        &self,
        id: i64,
        left_over: i64,
        op: &str,
        target: &str,
        bytes: i64,
        outcome: &str,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        refund(&tx, id, left_over)?;
        log(&tx, id, op, target, bytes, outcome, now)?;
        tx.commit()?;
        Ok(())
    }

    /// Logs a call refused before anything was reserved, as `op` on
    /// `field` with no bytes and no operation spent: only in session `id`
    /// while it is open and belongs to `launch_id`, and at most
    /// [`REFUSALS_LOGGED_MAX`] times per session. True when logged.
    pub fn log_discovery_refusal(
        &self,
        id: i64,
        launch_id: &str,
        op: &str,
        field: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        Ok(self.conn().execute(
            "INSERT INTO discovery_log (session, op, target, bytes, outcome, at) \
             SELECT id, ?3, ?4, 0, ?5, ?6 FROM discovery_sessions \
             WHERE id = ?1 AND launch_id = ?2 AND ended_at IS NULL AND expires_at > ?6 \
             AND (SELECT COUNT(*) FROM discovery_log WHERE session = ?1 AND outcome = ?5) < ?7",
            params![
                id,
                launch_id,
                op,
                field,
                REFUSED_BEFORE_CHECKER,
                ts(now),
                REFUSALS_LOGGED_MAX
            ],
        )? == 1)
    }

    pub fn end_discovery(&self, id: i64, now: DateTime<Utc>) -> Result<bool, StoreError> {
        Ok(self.conn().execute(
            "UPDATE discovery_sessions SET ended_at = ?2 WHERE id = ?1 AND ended_at IS NULL",
            params![id, ts(now)],
        )? == 1)
    }

    pub fn discovery_log(&self, id: i64) -> Result<Vec<DiscoveryEntry>, StoreError> {
        let conn = self.conn();
        let mut q = conn.prepare(
            "SELECT op, target, bytes, outcome, at FROM discovery_log WHERE session = ?1 ORDER BY id",
        )?;
        let rows = q.query_map([id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (op, target, bytes, outcome, at) = row?;
            out.push(DiscoveryEntry {
                op,
                target,
                bytes,
                outcome,
                at: parse_ts(&at)?,
            });
        }
        Ok(out)
    }

    /// The assistant asked to read `path`: recorded for the owner, unless
    /// the owner has an answer waiting; a used grant becomes a new request.
    /// Each new request gets its own id (review P421 finding 4).
    pub fn request_consent(
        &self,
        id: i64,
        path: &str,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let asked = tx.execute(
            "INSERT INTO discovery_consents (session, path, state, at) VALUES (?1, ?2, 'requested', ?3) \
             ON CONFLICT (session, path) DO UPDATE SET state = 'requested', at = ?3 \
             WHERE state = 'used'",
            params![id, path, ts(now)],
        )?;
        if asked == 1 {
            tx.execute(
                "INSERT INTO discovery_consent_requests (session, path, at) VALUES (?1, ?2, ?3)",
                params![id, path, ts(now)],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The id of the request to read `path` in session `id` that waits for
    /// the owner's answer, if one does.
    pub fn pending_consent(&self, id: i64, path: &str) -> Result<Option<i64>, StoreError> {
        Ok(self
            .conn()
            .query_row(
                "SELECT (SELECT max(r.id) FROM discovery_consent_requests r \
                         WHERE r.session = c.session AND r.path = c.path) \
                 FROM discovery_consents c \
                 WHERE c.session = ?1 AND c.path = ?2 AND c.state = 'requested'",
                params![id, path],
                |r| r.get(0),
            )
            .optional()?
            .flatten())
    }

    /// Each consent of session `id`: its path, state and, for a request
    /// waiting for the owner's answer, the request's id, read in one
    /// statement (review P422 finding 4).
    pub fn consents_shown(
        &self,
        id: i64,
    ) -> Result<Vec<(String, String, Option<i64>)>, StoreError> {
        let conn = self.conn();
        let mut q = conn.prepare(
            "SELECT c.path, c.state, CASE WHEN c.state = 'requested' THEN \
                 (SELECT max(r.id) FROM discovery_consent_requests r \
                  WHERE r.session = c.session AND r.path = c.path) END \
             FROM discovery_consents c WHERE c.session = ?1 ORDER BY c.at, c.path",
        )?;
        let rows = q.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The owner's answer to request `request` for `path` in session `id`:
    /// recorded only while that request is the one pending, unanswered and
    /// not used (review P421 finding 4), and the session is active,
    /// checked and written in one statement, so it cannot race the
    /// session's end (review P63-C7) or a newer request. Returns whether it
    /// was recorded; nothing is written otherwise.
    pub fn answer_consent(
        &self,
        id: i64,
        path: &str,
        request: i64,
        allow: bool,
        now: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        let state = if allow { "allowed" } else { "refused" };
        Ok(self.conn().execute(
            "UPDATE discovery_consents SET state = ?3, at = ?4 \
             WHERE session = ?1 AND path = ?2 AND state = 'requested' \
             AND (SELECT max(r.id) FROM discovery_consent_requests r \
                  WHERE r.session = ?1 AND r.path = ?2) = ?5 \
             AND session IN \
             (SELECT id FROM discovery_sessions WHERE id = ?1 AND ended_at IS NULL AND expires_at > ?4)",
            params![id, path, state, ts(now), request],
        )? == 1)
    }

    /// Takes the owner's one-read grant for `path`, if there is one and the
    /// session is active: `allowed` becomes `used` in one statement, so two
    /// reads cannot both take it (review P63-C6). A read that fails after
    /// this has used the grant.
    pub fn take_consent(
        &self,
        id: i64,
        path: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        Ok(self.conn().execute(
            "UPDATE discovery_consents SET state = 'used', at = ?3 \
             WHERE session = ?1 AND path = ?2 AND state = 'allowed' AND session IN \
             (SELECT id FROM discovery_sessions WHERE id = ?1 AND ended_at IS NULL AND expires_at > ?3)",
            params![id, path, ts(now)],
        )? == 1)
    }

    /// Lists `url` (already canonical) for session `id`, if the session is
    /// active and has fewer than `RESOURCES_MAX`, checked and written in one
    /// statement. Returns its id, the existing one if listed already;
    /// `None` if not listed. A URL listed already takes a source that links
    /// an upstream (`extracted`, `owner`) over one that does not (`record`,
    /// `upstream`), even in a full session, and never the reverse (DESIGN
    /// 7.8).
    pub fn add_discovery_resource(
        &self,
        id: i64,
        url: &str,
        source: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<i64>, StoreError> {
        let conn = self.conn();
        conn.execute(
            "INSERT INTO discovery_resources (session, url, source, added_at) \
             SELECT ?1, ?2, ?3, ?4 WHERE EXISTS \
             (SELECT 1 FROM discovery_sessions WHERE id = ?1 AND ended_at IS NULL AND expires_at > ?4) \
             AND ((SELECT count(*) FROM discovery_resources WHERE session = ?1) < ?5 \
                  OR EXISTS (SELECT 1 FROM discovery_resources WHERE session = ?1 AND url = ?2)) \
             ON CONFLICT (session, url) DO UPDATE SET source = excluded.source \
             WHERE excluded.source IN ('extracted', 'owner') \
               AND discovery_resources.source IN ('record', 'upstream')",
            params![id, url, source, ts(now), RESOURCES_MAX],
        )?;
        Ok(conn
            .query_row(
                "SELECT id FROM discovery_resources WHERE session = ?1 AND url = ?2",
                params![id, url],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn discovery_resource(&self, rid: i64) -> Result<Option<DiscoveryResource>, StoreError> {
        let row = self
            .conn()
            .query_row(
                "SELECT session, url, source, added_at FROM discovery_resources WHERE id = ?1",
                [rid],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                },
            )
            .optional()?;
        row.map(|(session, url, source, at)| {
            Ok(DiscoveryResource {
                id: rid,
                session,
                url,
                source,
                added_at: parse_ts(&at)?,
            })
        })
        .transpose()
    }

    /// Session `id`'s resources, in the order they were listed.
    pub fn discovery_resources(&self, id: i64) -> Result<Vec<DiscoveryResource>, StoreError> {
        let conn = self.conn();
        let mut q = conn.prepare(
            "SELECT id, url, source, added_at FROM discovery_resources WHERE session = ?1 ORDER BY id",
        )?;
        let rows = q.query_map([id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (rid, url, source, at) = row?;
            out.push(DiscoveryResource {
                id: rid,
                session: id,
                url,
                source,
                added_at: parse_ts(&at)?,
            });
        }
        Ok(out)
    }

    /// `requested`, `allowed`, `refused`, `used`, or `None`.
    pub fn consent(&self, id: i64, path: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn()
            .query_row(
                "SELECT state FROM discovery_consents WHERE session = ?1 AND path = ?2",
                params![id, path],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Every path the assistant asked for or the owner answered.
    pub fn consents(&self, id: i64) -> Result<Vec<(String, String)>, StoreError> {
        let conn = self.conn();
        let mut q = conn.prepare(
            "SELECT path, state FROM discovery_consents WHERE session = ?1 ORDER BY at, path",
        )?;
        let rows = q.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

/// Migration 0061's step (DESIGN 7.8): every `owner` resource whose URL a
/// record's `about` names, in any catalog revision, becomes a `record`
/// resource, which links nothing. A revision this build cannot read could
/// name any URL, so then every `owner` resource does; so does one whose
/// record's `about`, or a URL field in it, has the wrong type.
pub(crate) fn owner_rows_a_record_names_in(tx: &rusqlite::Connection) -> Result<(), StoreError> {
    use ud_core::resource_url::{canonical, repository};
    let sources: Vec<String> = {
        let mut st = tx.prepare("SELECT sources FROM catalog_revs ORDER BY rev")?;
        st.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?
    };
    let mut named = std::collections::BTreeSet::new();
    let mut unreadable = false;
    for s in &sources {
        let Ok(src) = serde_json::from_str::<ud_core::catalog::CatalogSources>(s) else {
            unreadable = true;
            continue;
        };
        for record in &src.records {
            let Ok(t) = toml::from_str::<toml::Table>(record) else {
                unreadable = true;
                continue;
            };
            let Some(about) = t.get("about") else {
                continue;
            };
            let Some((pages, repo)) = about_urls(about) else {
                unreadable = true;
                continue;
            };
            named.extend(pages.into_iter().filter_map(|u| canonical(u).ok()));
            named.extend(repo.and_then(|u| repository(u).ok()));
        }
    }
    let rows: Vec<(i64, String)> = {
        let mut st =
            tx.prepare("SELECT id, url FROM discovery_resources WHERE source = 'owner'")?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?
    };
    for (id, url) in rows {
        if unreadable || named.contains(&url) {
            tx.execute(
                "UPDATE discovery_resources SET source = 'record' WHERE id = ?1",
                [id],
            )?;
        }
    }
    Ok(())
}

/// A record's `about` pages (`homepage`, then `docs`) and its
/// `source_repo`, or `None` when `about` is not a table or any of those
/// fields has the wrong type.
fn about_urls(about: &toml::Value) -> Option<(Vec<&str>, Option<&str>)> {
    let about = about.as_table()?;
    let mut pages = Vec::new();
    if let Some(h) = about.get("homepage") {
        pages.push(h.as_str()?);
    }
    if let Some(d) = about.get("docs") {
        for u in d.as_array()? {
            pages.push(u.as_str()?);
        }
    }
    let repo = match about.get("source_repo") {
        Some(r) => Some(r.as_str()?),
        None => None,
    };
    Some((pages, repo))
}
