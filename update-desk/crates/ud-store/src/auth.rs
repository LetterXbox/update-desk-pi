//! Owner password and session storage (DESIGN 9.1, 14.13). Callers pass
//! hashes; raw session IDs, setup codes and passwords never reach the
//! database. The `setup_codes` table holds the one-time setup code that
//! setting the first password needs (owner decision 62; DESIGN 14.13
//! *As built (owner decisions 52 and 62)*): at most one row, its SHA-256
//! and expiry.

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};

use crate::{Store, StoreError, parse_ts, ts};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub csrf_token: String,
    pub created_at: DateTime<Utc>,
    pub last_seen: DateTime<Utc>,
    /// Last password entry, for recent-auth checks in password mode.
    pub auth_at: DateTime<Utc>,
}

/// An owner-confirmed SSH host key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostKey {
    pub fingerprint: String,
    pub key_type: String,
    pub enrolled_at: DateTime<Utc>,
}

/// What the fixed identity and quoting probes last observed on a host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostIdentity {
    pub user_name: String,
    pub uid: i64,
    pub quoting_ok: bool,
    pub observed_at: DateTime<Utc>,
}

/// The most recently started check, for the page header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckSummary {
    pub check_id: i64,
    pub origin: String,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

fn has_owner(tx: &rusqlite::Transaction<'_>) -> Result<bool, StoreError> {
    Ok(tx
        .query_row("SELECT 1 FROM owner WHERE id = 1", [], |_| Ok(()))
        .optional()?
        .is_some())
}

fn current_hash(tx: &rusqlite::Transaction<'_>) -> Result<Option<String>, StoreError> {
    Ok(tx
        .query_row("SELECT password_hash FROM owner WHERE id = 1", [], |r| {
            r.get(0)
        })
        .optional()?)
}

/// What `Store::create_open_session` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenSession {
    Created,
    /// A password exists: no automatic session.
    PasswordSet,
    /// The live-session limit is reached.
    Full,
}

/// What `Store::enable_password_with_setup_code` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirstPassword {
    /// The password is set, the code used up, and the new session made.
    Enabled,
    /// A password already exists; nothing changed.
    PasswordSet,
    /// No current setup code has that hash (wrong, used or expired);
    /// nothing changed.
    CodeRefused,
}

/// Whether a setup code with `code_hash` is current at `now`. Review
/// P257-C1: the stored digest is fetched and compared here in constant
/// time (`subtle`), not looked up by SQLite, whose index comparisons stop
/// at the first differing byte. The table holds at most one row; every row is
/// compared, with no early exit, and its expiry parsed whether it matches
/// or not. Only the lengths' difference is not hidden, and the desk's
/// digests are all 64 hexadecimal characters.
fn code_current(
    tx: &rusqlite::Transaction<'_>,
    code_hash: &str,
    now: DateTime<Utc>,
) -> Result<bool, StoreError> {
    use subtle::ConstantTimeEq as _;
    let mut st = tx.prepare("SELECT code_hash, expires_at FROM setup_codes")?;
    let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut current = subtle::Choice::from(0);
    for row in rows {
        let (stored, expires) = row?;
        let live = subtle::Choice::from(u8::from(now < parse_ts(&expires)?));
        current |= stored.as_bytes().ct_eq(code_hash.as_bytes()) & live;
    }
    Ok(bool::from(current))
}

/// Records how owners sign in (`Store::bind_session_realm`).
fn set_realm(tx: &rusqlite::Transaction<'_>, realm: &str) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO meta(key, value) VALUES ('session_realm', ?1)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [realm],
    )?;
    Ok(())
}

impl Store {
    /// Whether an owner password is set: the desk is in password mode
    /// unless a trusted proxy signs the owner in (DESIGN 14.13).
    pub fn owner_exists(&self) -> Result<bool, StoreError> {
        Ok(self
            .conn()
            .query_row("SELECT 1 FROM owner WHERE id = 1", [], |_| Ok(()))
            .optional()?
            .is_some())
    }

    /// A session for a browser in no-password mode (DESIGN 14.13), swept
    /// of sessions idle since before `idle_cutoff` first, since every
    /// cookieless page request makes one. Its `auth_at` is `now`. Nothing
    /// is inserted once an owner password exists (checked in the same
    /// transaction, so a session is never made after the password is
    /// turned on), or while `max_live` sessions are live; no session is
    /// evicted for a new one.
    pub fn create_open_session(
        &self,
        id_hash: &str,
        csrf_token: &str,
        now: DateTime<Utc>,
        idle_cutoff: DateTime<Utc>,
        max_live: usize,
    ) -> Result<OpenSession, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if has_owner(&tx)? {
            return Ok(OpenSession::PasswordSet);
        }
        tx.execute(
            "DELETE FROM sessions WHERE last_seen < ?1",
            [ts(idle_cutoff)],
        )?;
        let live: i64 = tx.query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0))?;
        if usize::try_from(live).unwrap_or(usize::MAX) >= max_live {
            tx.commit()?;
            return Ok(OpenSession::Full);
        }
        tx.execute(
            "INSERT INTO sessions(id_hash, csrf_token, created_at, last_seen, auth_at)
             VALUES (?1, ?2, ?3, ?3, ?3)",
            params![id_hash, csrf_token, ts(now)],
        )?;
        tx.commit()?;
        Ok(OpenSession::Created)
    }

    /// Turns the owner password on without a setup code: for tools and
    /// tests that hold the state directory. The web never calls it; it uses
    /// [`Store::enable_password_with_setup_code`] (owner decision 62).
    /// Otherwise as that: returns `false`, changing nothing, if a password
    /// already exists.
    pub fn enable_password(
        &self,
        password_hash: &str,
        new_id_hash: &str,
        new_csrf_token: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        Ok(
            self.enable_first_password(None, password_hash, new_id_hash, new_csrf_token, now)?
                == FirstPassword::Enabled,
        )
    }

    /// Turns the first owner password on (DESIGN 14.13; owner decision 62)
    /// if `code_hash` is the current setup code's, in one transaction:
    /// uses the code up, stores the password hash, ends every session, the
    /// enabling one included, and starts the new session `new_id_hash`
    /// with `new_csrf_token`, just authenticated: a session ID or token
    /// anyone could have planted before the password is never carried
    /// over. Binds sessions to the `password` realm. A wrong, used or
    /// expired code, or an existing password, changes nothing.
    pub fn enable_password_with_setup_code(
        &self,
        code_hash: &str,
        password_hash: &str,
        new_id_hash: &str,
        new_csrf_token: &str,
        now: DateTime<Utc>,
    ) -> Result<FirstPassword, StoreError> {
        self.enable_first_password(
            Some(code_hash),
            password_hash,
            new_id_hash,
            new_csrf_token,
            now,
        )
    }

    fn enable_first_password(
        &self,
        code_hash: Option<&str>,
        password_hash: &str,
        new_id_hash: &str,
        new_csrf_token: &str,
        now: DateTime<Utc>,
    ) -> Result<FirstPassword, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if has_owner(&tx)? {
            return Ok(FirstPassword::PasswordSet);
        }
        if let Some(code_hash) = code_hash
            && !code_current(&tx, code_hash, now)?
        {
            return Ok(FirstPassword::CodeRefused);
        }
        tx.execute("DELETE FROM setup_codes", [])?;
        tx.execute(
            "INSERT INTO owner(id, password_hash, created_at, updated_at) VALUES (1, ?1, ?2, ?2)",
            params![password_hash, ts(now)],
        )?;
        tx.execute("DELETE FROM sessions", [])?;
        tx.execute(
            "INSERT INTO sessions(id_hash, csrf_token, created_at, last_seen, auth_at)
             VALUES (?1, ?2, ?3, ?3, ?3)",
            params![new_id_hash, new_csrf_token, ts(now)],
        )?;
        set_realm(&tx, "password")?;
        tx.commit()?;
        Ok(FirstPassword::Enabled)
    }

    /// Issues the one-time setup code (owner decision 62): replaces any
    /// earlier one with `code_hash`, current until `expires_at`. Returns
    /// `false`, storing nothing, when a password exists.
    pub fn issue_setup_code(
        &self,
        code_hash: &str,
        expires_at: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute("DELETE FROM setup_codes", [])?;
        if has_owner(&tx)? {
            tx.commit()?;
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO setup_codes(code_hash, expires_at) VALUES (?1, ?2)",
            params![code_hash, ts(expires_at)],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Whether `code_hash` is the current setup code's at `now`; a read,
    /// before the password is hashed. Only
    /// [`Store::enable_password_with_setup_code`] uses it up.
    pub fn setup_code_current(
        &self,
        code_hash: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        code_current(&tx, code_hash, now)
    }

    /// A session after the owner entered the password, swept of idle
    /// sessions first. `verified_hash` is the stored hash the password was
    /// checked against: if the password changed meanwhile (turned off, or
    /// off and on again), nothing is inserted and `false` is returned.
    pub fn create_password_session(
        &self,
        id_hash: &str,
        csrf_token: &str,
        now: DateTime<Utc>,
        idle_cutoff: DateTime<Utc>,
        verified_hash: &str,
    ) -> Result<bool, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if current_hash(&tx)?.as_deref() != Some(verified_hash) {
            return Ok(false);
        }
        tx.execute(
            "DELETE FROM sessions WHERE last_seen < ?1",
            [ts(idle_cutoff)],
        )?;
        tx.execute(
            "INSERT INTO sessions(id_hash, csrf_token, created_at, last_seen, auth_at)
             VALUES (?1, ?2, ?3, ?3, ?3)",
            params![id_hash, csrf_token, ts(now)],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Refreshes `auth_at` after the owner re-entered the password, if the
    /// stored hash is still `verified_hash` and the session still exists.
    pub fn mark_session_auth_verified(
        &self,
        id_hash: &str,
        now: DateTime<Utc>,
        verified_hash: &str,
    ) -> Result<bool, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if current_hash(&tx)?.as_deref() != Some(verified_hash) {
            return Ok(false);
        }
        let n = tx.execute(
            "UPDATE sessions SET auth_at = ?2, last_seen = ?2 WHERE id_hash = ?1",
            params![id_hash, ts(now)],
        )?;
        tx.commit()?;
        Ok(n == 1)
    }

    /// Turns the owner password off: the desk returns to no-password mode,
    /// with no setup code until the next start issues one. Sessions are
    /// kept. Returns whether a password was removed.
    pub fn disable_password(&self) -> Result<bool, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let n = tx.execute("DELETE FROM owner WHERE id = 1", [])?;
        tx.execute("DELETE FROM setup_codes", [])?;
        set_realm(&tx, "open")?;
        tx.commit()?;
        Ok(n > 0)
    }

    /// Lockout recovery (`update-desk auth reset`): removes the password,
    /// any setup code, and every session. The next start issues a code.
    pub fn reset_password(&self) -> Result<(), StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute("DELETE FROM owner", [])?;
        tx.execute("DELETE FROM setup_codes", [])?;
        tx.execute("DELETE FROM sessions", [])?;
        set_realm(&tx, "open")?;
        tx.commit()?;
        Ok(())
    }

    pub fn owner_password_hash(&self) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn()
            .query_row("SELECT password_hash FROM owner WHERE id = 1", [], |r| {
                r.get(0)
            })
            .optional()?)
    }

    /// A session with no checks; the web makes sessions only through the
    /// checked constructors below. For tests and tools.
    pub fn create_session(
        &self,
        id_hash: &str,
        csrf_token: &str,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        self.conn().execute(
            "INSERT INTO sessions(id_hash, csrf_token, created_at, last_seen, auth_at)
             VALUES (?1, ?2, ?3, ?3, ?3)",
            params![id_hash, csrf_token, ts(now)],
        )?;
        Ok(())
    }

    /// A session made for a request a trusted proxy authenticated (DESIGN
    /// 9.5). Sessions idle since before `idle_cutoff` are swept first,
    /// since every cookieless request makes one. Its `auth_at` is the
    /// epoch: the proxy proves who the owner is, never a recent password.
    pub fn create_proxy_session(
        &self,
        id_hash: &str,
        csrf_token: &str,
        now: DateTime<Utc>,
        idle_cutoff: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM sessions WHERE last_seen < ?1",
            [ts(idle_cutoff)],
        )?;
        tx.execute(
            "INSERT INTO sessions(id_hash, csrf_token, created_at, last_seen, auth_at)
             VALUES (?1, ?2, ?3, ?3, ?4)",
            params![id_hash, csrf_token, ts(now), ts(DateTime::UNIX_EPOCH)],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Binds every stored session to `realm`: how owners sign in (`open`
    /// without a password, `password`), and for a trusted proxy which owner
    /// (DESIGN 9.5, 14.13). When the realm differs from
    /// the stored one, every session is deleted, so a session is only ever
    /// reused by the owner it was made for. Returns whether any was.
    pub fn bind_session_realm(&self, realm: &str) -> Result<bool, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let stored: Option<String> = tx
            .query_row(
                "SELECT value FROM meta WHERE key = 'session_realm'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        if stored.as_deref() == Some(realm) {
            return Ok(false);
        }
        let n = tx.execute("DELETE FROM sessions", [])?;
        set_realm(&tx, realm)?;
        tx.commit()?;
        Ok(n > 0)
    }

    pub fn session(&self, id_hash: &str) -> Result<Option<Session>, StoreError> {
        let row: Option<(String, String, String, String)> = self
            .conn()
            .query_row(
                "SELECT csrf_token, created_at, last_seen, auth_at FROM sessions WHERE id_hash = ?1",
                [id_hash],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        row.map(|(csrf_token, c, l, a)| {
            Ok(Session {
                csrf_token,
                created_at: parse_ts(&c)?,
                last_seen: parse_ts(&l)?,
                auth_at: parse_ts(&a)?,
            })
        })
        .transpose()
    }

    pub fn touch_session(&self, id_hash: &str, now: DateTime<Utc>) -> Result<(), StoreError> {
        self.conn().execute(
            "UPDATE sessions SET last_seen = ?2 WHERE id_hash = ?1",
            params![id_hash, ts(now)],
        )?;
        Ok(())
    }

    pub fn delete_session(&self, id_hash: &str) -> Result<(), StoreError> {
        self.conn()
            .execute("DELETE FROM sessions WHERE id_hash = ?1", [id_hash])?;
        Ok(())
    }

    pub fn last_check(&self) -> Result<Option<CheckSummary>, StoreError> {
        let row: Option<(i64, String, String, Option<String>)> = self
            .conn()
            .query_row(
                // A checker run's own check row (PLAN Task 27b) is not a
                // check of the inventory.
                "SELECT check_id, origin, started_at, finished_at FROM checks
                 WHERE origin <> 'card_check' ORDER BY check_id DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        row.map(|(check_id, origin, s, f)| {
            Ok(CheckSummary {
                check_id,
                origin,
                started_at: parse_ts(&s)?,
                finished_at: f.as_deref().map(parse_ts).transpose()?,
            })
        })
        .transpose()
    }

    /// Trusts `key` for `host_id`. Another key than the one trusted is
    /// another machine at the destination: the host's bindings are
    /// retired, as at a move (review P416), and the read helper staged on
    /// the old machine is forgotten (P421 item 4c).
    pub fn set_host_key(&self, host_id: &str, key: &HostKey) -> Result<(), StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if trusts_another_key_in(&tx, host_id, &key.fingerprint)? {
            crate::revisions::retire_bindings_in(&tx, host_id, key.enrolled_at)?;
            crate::revisions::forget_staged_helpers_in(&tx, host_id)?;
        }
        tx.execute(
            "INSERT INTO host_keys(host_id, fingerprint, key_type, enrolled_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(host_id) DO UPDATE SET fingerprint = excluded.fingerprint,
                 key_type = excluded.key_type, enrolled_at = excluded.enrolled_at",
            params![host_id, key.fingerprint, key.key_type, ts(key.enrolled_at)],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn host_key(&self, host_id: &str) -> Result<Option<HostKey>, StoreError> {
        let row: Option<(String, String, String)> = self
            .conn()
            .query_row(
                "SELECT fingerprint, key_type, enrolled_at FROM host_keys WHERE host_id = ?1",
                [host_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        row.map(|(fingerprint, key_type, at)| {
            Ok(HostKey {
                fingerprint,
                key_type,
                enrolled_at: parse_ts(&at)?,
            })
        })
        .transpose()
    }

    /// Clears what was established for `host_id`'s destination before a
    /// change of it: its key, identity and machine identity, the read
    /// helpers staged in its accounts' caches, and its
    /// discovery permission (DESIGN 2.1 item 12), which is off with no
    /// roots until the owner saves roots again against the new
    /// destination. Its denylist stays. Its enrolment is withdrawn (DESIGN
    /// 2.1 item 13): no revision recorded so far is current again.
    pub fn clear_host_state(&self, host_id: &str, at: DateTime<Utc>) -> Result<(), StoreError> {
        let conn = self.conn();
        // Review P320-C2: never while the host's machine is unresolved.
        if let Some(why) = crate::host_lock::unresolved_in(&conn, host_id)? {
            return Err(StoreError::Invalid(format!(
                "host {host_id:?} cannot be cleared now: {why}; resolve that first"
            )));
        }
        conn.execute("DELETE FROM host_keys WHERE host_id = ?1", [host_id])?;
        conn.execute("DELETE FROM host_identity WHERE host_id = ?1", [host_id])?;
        // PLAN Task 33 Batch 2: its machine identity goes with its key, so
        // the machine may be enrolled again.
        conn.execute("DELETE FROM host_machines WHERE host_id = ?1", [host_id])?;
        conn.execute(
            "DELETE FROM host_machine_current WHERE host_id = ?1",
            [host_id],
        )?;
        crate::host_lock::settle_conflicts_in(&conn)?;
        conn.execute(
            "DELETE FROM account_read_helpers WHERE host_id = ?1",
            [host_id],
        )?;
        conn.execute(
            "DELETE FROM host_reset_notices WHERE host_id = ?1",
            [host_id],
        )?;
        conn.execute(
            "UPDATE discovery_hosts SET enabled = 0, roots = '[]' WHERE host_id = ?1",
            [host_id],
        )?;
        conn.execute(
            "INSERT OR IGNORE INTO host_enrolment_withdrawals(host_id, rev, withdrawn_at)
             SELECT host_id, rev, ?2 FROM host_enrolments WHERE host_id = ?1",
            params![host_id, ts(at)],
        )?;
        Ok(())
    }

    pub fn set_host_identity(&self, host_id: &str, id: &HostIdentity) -> Result<(), StoreError> {
        self.conn().execute(
            "INSERT INTO host_identity(host_id, user_name, uid, quoting_ok, observed_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(host_id) DO UPDATE SET user_name = excluded.user_name,
                 uid = excluded.uid, quoting_ok = excluded.quoting_ok,
                 observed_at = excluded.observed_at",
            params![
                host_id,
                id.user_name,
                id.uid,
                id.quoting_ok,
                ts(id.observed_at)
            ],
        )?;
        Ok(())
    }

    pub fn host_identity(&self, host_id: &str) -> Result<Option<HostIdentity>, StoreError> {
        let row: Option<(String, i64, bool, String)> = self
            .conn()
            .query_row(
                "SELECT user_name, uid, quoting_ok, observed_at FROM host_identity WHERE host_id = ?1",
                [host_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        row.map(|(user_name, uid, quoting_ok, at)| {
            Ok(HostIdentity {
                user_name,
                uid,
                quoting_ok,
                observed_at: parse_ts(&at)?,
            })
        })
        .transpose()
    }
}

/// Whether `host_id` trusts another host key than `fingerprint`: another
/// machine at its destination (review P416).
pub(crate) fn trusts_another_key_in(
    tx: &rusqlite::Connection,
    host_id: &str,
    fingerprint: &str,
) -> Result<bool, StoreError> {
    let trusted: Option<String> = tx
        .query_row(
            "SELECT fingerprint FROM host_keys WHERE host_id = ?1",
            [host_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(trusted.is_some_and(|t| t != fingerprint))
}
