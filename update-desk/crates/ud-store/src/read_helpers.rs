//! Where the read helper is staged on each host (DESIGN 3.7.0).

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};

use crate::{Store, StoreError, parse_ts, ts};

/// One host's staged read helper.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadHelper {
    pub host: String,
    /// The build's platform, such as `linux-x86_64`.
    pub platform: String,
    pub sha256: String,
    /// The absolute path of the staged program on the host.
    pub path: String,
    /// The registry `hash` program that checks it.
    pub hash_program: String,
    pub staged_at: DateTime<Utc>,
}

/// An account's staged read helper and the login key it was staged under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundHelper {
    pub account: String,
    pub login_key_id: String,
    pub helper: ReadHelper,
}

/// What an account's login may be used with on a host, read in one
/// transaction (DESIGN 15.2.4): the host's current enrolment, its current
/// machine id, and each account's helper staged on that machine under the
/// login key that enrolment names for the account now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountBinding {
    /// The host was enrolled, and has no enrolment a live operation may
    /// use (see [`Store::enrolment_withdrawn`]).
    pub withdrawn: bool,
    pub enrolment: Option<crate::StoredEnrolment>,
    /// SHA-256 of the host's current machine id.
    pub machine: Option<String>,
    pub helpers: Vec<BoundHelper>,
}

impl AccountBinding {
    /// Each per-user account the enrolment names, with its login key.
    pub fn account_keys(&self) -> Vec<(String, String)> {
        self.enrolment
            .iter()
            .flat_map(|e| &e.enrolment.accounts)
            .filter(|a| !a.dedicated)
            .map(|a| (a.name.clone(), a.login_key_id.clone()))
            .collect()
    }
}

/// An account's staged helper as a run's identity finds it
/// ([`Store::account_read_helper_for`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunHelper {
    /// Staged under the run's machine id and login key, both current.
    Bound(ReadHelper),
    /// None is staged, and the run's machine id and login key are current.
    Unstaged,
    /// The host's machine id, the account's enrolled login key, or the
    /// staged helper's binding is not the run's.
    Unbound,
}

/// What one Stage publishes (DESIGN 3.7.0, 15.2.4): the control login's
/// helper, and each enrolled account's own (`None`: refused), under the
/// binding Stage read before staging.
pub struct StagePublication<'a> {
    pub control: &'a ReadHelper,
    pub accounts: &'a [(String, Option<ReadHelper>)],
    pub checked: &'a AccountBinding,
}

fn binding_in(
    conn: &rusqlite::Connection,
    host: &ud_core::hosts::HostSpec,
) -> Result<AccountBinding, StoreError> {
    let any: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM host_enrolments WHERE host_id = ?1)",
        [&host.id],
        |r| r.get(0),
    )?;
    let enrolment = crate::enrolments::current_in(conn, host)?;
    let machine = crate::host_lock::current_machine_in(conn, &host.id)?;
    let mut b = AccountBinding {
        withdrawn: any && enrolment.is_none(),
        enrolment,
        machine,
        helpers: Vec::new(),
    };
    let keys = b.account_keys();
    if let Some(machine) = b.machine.as_deref() {
        for (account, m, key, helper) in account_helpers_in(conn, &host.id)? {
            let enrolled = keys.iter().find(|(a, _)| *a == account).map(|(_, k)| k);
            if let (Some(m), Some(key), Some(enrolled)) = (m, key, enrolled)
                && m == machine
                && key == *enrolled
            {
                b.helpers.push(BoundHelper {
                    account,
                    login_key_id: key,
                    helper,
                });
            }
        }
    }
    Ok(b)
}

impl Store {
    /// The host's [`AccountBinding`], read in one transaction.
    pub fn account_binding(
        &self,
        host: &ud_core::hosts::HostSpec,
    ) -> Result<AccountBinding, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let b = binding_in(&tx, host)?;
        tx.commit()?;
        Ok(b)
    }

    /// Publishes one Stage in one transaction, only while the host's
    /// machine id and its accounts' enrolled login keys are still the ones
    /// Stage checked (`p.checked`): the control login's helper, each
    /// staged account's helper bound to that machine id and key, and the
    /// rows of every other account forgotten. `false`, with nothing
    /// written, when either changed: Stage is to run again.
    pub fn publish_staging(
        &self,
        host: &ud_core::hosts::HostSpec,
        p: &StagePublication<'_>,
    ) -> Result<bool, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let now = binding_in(&tx, host)?;
        if now.machine != p.checked.machine || now.account_keys() != p.checked.account_keys() {
            return Ok(false);
        }
        let keys = p.checked.account_keys();
        tx.execute(
            "INSERT INTO read_helpers(host_id, platform, sha256, path, hash_program, staged_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(host_id) DO UPDATE SET platform = ?2, sha256 = ?3, path = ?4,
                 hash_program = ?5, staged_at = ?6",
            params![
                host.id,
                p.control.platform,
                p.control.sha256,
                p.control.path,
                p.control.hash_program,
                ts(p.control.staged_at)
            ],
        )?;
        for (account, ..) in account_helpers_in(&tx, &host.id)? {
            if !p.accounts.iter().any(|(a, h)| *a == account && h.is_some()) {
                tx.execute(
                    "DELETE FROM account_read_helpers WHERE host_id = ?1 AND account = ?2",
                    params![host.id, account],
                )?;
            }
        }
        for (account, h) in p.accounts {
            let (Some(h), Some((_, key))) = (h, keys.iter().find(|(a, _)| a == account)) else {
                continue;
            };
            tx.execute(
                "INSERT INTO account_read_helpers(host_id, account, platform, sha256, path,
                     hash_program, staged_at, machine_sha256, login_key_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(host_id, account) DO UPDATE SET platform = ?3, sha256 = ?4,
                     path = ?5, hash_program = ?6, staged_at = ?7, machine_sha256 = ?8,
                     login_key_id = ?9",
                params![
                    host.id,
                    account,
                    h.platform,
                    h.sha256,
                    h.path,
                    h.hash_program,
                    ts(h.staged_at),
                    p.checked.machine,
                    key
                ],
            )?;
        }
        tx.commit()?;
        Ok(true)
    }

    /// Records a helper staged and checked on its host, replacing any
    /// earlier one.
    pub fn set_read_helper(&self, h: &ReadHelper) -> Result<(), StoreError> {
        self.conn().execute(
            "INSERT INTO read_helpers(host_id, platform, sha256, path, hash_program, staged_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(host_id) DO UPDATE SET platform = ?2, sha256 = ?3, path = ?4,
                 hash_program = ?5, staged_at = ?6",
            params![
                h.host,
                h.platform,
                h.sha256,
                h.path,
                h.hash_program,
                ts(h.staged_at)
            ],
        )?;
        Ok(())
    }

    /// The helper staged on `host` that a read may use: none while the
    /// host's machine is unconfirmed (review P422 finding 1b,
    /// [`Store::machine_suspended`]).
    pub fn read_helper(&self, host: &str) -> Result<Option<ReadHelper>, StoreError> {
        let conn = self.conn();
        if crate::host_lock::suspended_in(&conn, host)? {
            return Ok(None);
        }
        staged_in(&conn, host)
    }

    /// The helper staged on `host`, if any, used or not: what Monitoring
    /// shows.
    pub fn staged_read_helper(&self, host: &str) -> Result<Option<ReadHelper>, StoreError> {
        staged_in(&self.conn(), host)
    }
}

fn staged_in(conn: &rusqlite::Connection, host: &str) -> Result<Option<ReadHelper>, StoreError> {
    let row = conn
        .query_row(
            "SELECT platform, sha256, path, hash_program, staged_at
             FROM read_helpers WHERE host_id = ?1",
            [host],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            },
        )
        .optional()?;
    row.map(|(platform, sha256, path, hash_program, at)| {
        Ok(ReadHelper {
            host: host.to_owned(),
            platform,
            sha256,
            path,
            hash_program,
            staged_at: parse_ts(&at)?,
        })
    })
    .transpose()
}

impl Store {
    /// The helper staged in `account`'s own cache on `host`, if any.
    pub fn account_read_helper(
        &self,
        host: &str,
        account: &str,
    ) -> Result<Option<ReadHelper>, StoreError> {
        Ok(self
            .account_read_helpers(host)?
            .into_iter()
            .find(|(a, _)| a == account)
            .map(|(_, h)| h))
    }

    /// The helper staged in `account`'s own cache on `host`, for a run that
    /// accepted the machine id `machine` (SHA-256) and the login key
    /// `login_key_id` (DESIGN 15.2.4), read in one transaction: only while
    /// both are still the host's current machine id and the key its
    /// current enrolment names for `account`, and only a helper staged
    /// under both.
    pub fn account_read_helper_for(
        &self,
        host: &str,
        account: &str,
        machine: &str,
        login_key_id: &str,
    ) -> Result<RunHelper, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let current = crate::host_lock::current_machine_in(&tx, host)?;
        let key = enrolled_key(&tx, host, account)?;
        let row = account_helpers_in(&tx, host)?
            .into_iter()
            .find(|(a, ..)| a == account);
        tx.commit()?;
        if current.as_deref() != Some(machine) || key.as_deref() != Some(login_key_id) {
            return Ok(RunHelper::Unbound);
        }
        Ok(match row {
            None => RunHelper::Unstaged,
            Some((_, m, k, h))
                if m.as_deref() == Some(machine) && k.as_deref() == Some(login_key_id) =>
            {
                RunHelper::Bound(h)
            }
            Some(_) => RunHelper::Unbound,
        })
    }

    /// `host`'s current machine id (SHA-256) and the login key its current
    /// enrolment names for per-user `account`, read in one transaction: what
    /// a run's accepted identity is held to before each request through the
    /// account's login (DESIGN 15.2.4).
    pub fn account_binding_now(
        &self,
        host: &str,
        account: &str,
    ) -> Result<(Option<String>, Option<String>), StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let machine = crate::host_lock::current_machine_in(&tx, host)?;
        let key = enrolled_key(&tx, host, account)?;
        tx.commit()?;
        Ok((machine, key))
    }

    /// Every account's staged helper on `host` that may be used now, by
    /// account name: staged on the host's current machine, under the login
    /// key its current enrolment names for the account.
    pub fn account_read_helpers(
        &self,
        host: &str,
    ) -> Result<Vec<(String, ReadHelper)>, StoreError> {
        let conn = self.conn();
        let Some(machine) = crate::host_lock::current_machine_in(&conn, host)? else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for (a, m, key, h) in account_helpers_in(&conn, host)? {
            if m.as_deref() == Some(machine.as_str())
                && key.is_some()
                && key == enrolled_key(&conn, host, &a)?
            {
                out.push((a, h));
            }
        }
        Ok(out)
    }

    /// Forgets the staged helper of every account on `host` not in
    /// `enrolled`, returning the accounts forgotten.
    pub fn forget_account_read_helpers(
        &self,
        host: &str,
        enrolled: &[String],
    ) -> Result<Vec<String>, StoreError> {
        let gone: Vec<String> = account_helpers_in(&self.conn(), host)?
            .into_iter()
            .map(|(a, ..)| a)
            .filter(|a| !enrolled.contains(a))
            .collect();
        for a in &gone {
            self.conn().execute(
                "DELETE FROM account_read_helpers WHERE host_id = ?1 AND account = ?2",
                params![host, a],
            )?;
        }
        Ok(gone)
    }
}

/// The login key the host's current enrolment names for its per-user
/// account `account`, if it enrols it.
fn enrolled_key(
    conn: &rusqlite::Connection,
    host: &str,
    account: &str,
) -> Result<Option<String>, StoreError> {
    Ok(crate::enrolments::latest_in(conn, host)?.and_then(|e| {
        e.enrolment
            .accounts
            .iter()
            .find(|x| x.name == account && !x.dedicated)
            .map(|x| x.login_key_id.clone())
    }))
}

/// An account's staged helper: the account, the machine id and the login
/// key it was staged under, and the helper.
type StagedRow = (String, Option<String>, Option<String>, ReadHelper);

/// Every account's staged helper on `host`.
fn account_helpers_in(
    conn: &rusqlite::Connection,
    host: &str,
) -> Result<Vec<StagedRow>, StoreError> {
    let mut st = conn.prepare(
        "SELECT account, platform, sha256, path, hash_program, staged_at, machine_sha256,
                login_key_id
         FROM account_read_helpers WHERE host_id = ?1 ORDER BY account",
    )?;
    let rows = st
        .query_map([host], |r| {
            Ok((
                (
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                ),
                r.get::<_, Option<String>>(6)?,
                r.get::<_, Option<String>>(7)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    rows.into_iter()
        .map(
            |((account, platform, sha256, path, hash_program, at), machine, key)| {
                Ok((
                    account,
                    machine,
                    key,
                    ReadHelper {
                        host: host.to_owned(),
                        platform,
                        sha256,
                        path,
                        hash_program,
                        staged_at: parse_ts(&at)?,
                    },
                ))
            },
        )
        .collect()
}
