//! Assistant configuration revisions, credential versions and the
//! credential journal (DESIGN 6.4, 6.5; PLAN Task 14).
//!
//! The current configuration is the highest revision. Every save is one
//! `IMMEDIATE` transaction that compares `expected_rev` with it first, so
//! two saves can never pair one's provider with the other's key. A save
//! that commits a credential op moves the op's state in the same
//! transaction.

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use ud_secrets::ops::{CredentialRef, Journal, JournalError, Op, OpKind, OpState, SlotRef};
use ud_secrets::{SecretBackend, SlotId, StoreId};

use crate::{Actor, Store, StoreError, parse_ts, ts};

fn backend_str(b: SecretBackend) -> &'static str {
    match b {
        SecretBackend::Keyring => "keyring",
        SecretBackend::PrivateFile => "private_file",
        SecretBackend::Memory => "memory",
    }
}

fn backend_of(s: &str) -> Result<SecretBackend, StoreError> {
    match s {
        "keyring" => Ok(SecretBackend::Keyring),
        "private_file" => Ok(SecretBackend::PrivateFile),
        "memory" => Ok(SecretBackend::Memory),
        _ => Err(StoreError::Corrupt(format!("secret backend {s:?}"))),
    }
}

fn state_str(s: OpState) -> &'static str {
    match s {
        OpState::Writing => "writing",
        OpState::Committed => "committed",
        OpState::Deleting => "deleting",
        OpState::Done => "done",
        OpState::Abandoned => "abandoned",
    }
}

fn state_of(s: &str) -> Result<OpState, StoreError> {
    match s {
        "writing" => Ok(OpState::Writing),
        "committed" => Ok(OpState::Committed),
        "deleting" => Ok(OpState::Deleting),
        "done" => Ok(OpState::Done),
        "abandoned" => Ok(OpState::Abandoned),
        _ => Err(StoreError::Corrupt(format!("credential op state {s:?}"))),
    }
}

fn slot_ref(slot: &str, backend: &str, store: &str) -> Result<SlotRef, StoreError> {
    Ok(SlotRef {
        slot: SlotId::parse(slot).ok_or_else(|| StoreError::Corrupt(format!("slot {slot:?}")))?,
        backend: backend_of(backend)?,
        store: StoreId::parse(store)
            .ok_or_else(|| StoreError::Corrupt(format!("store id {store:?}")))?,
    })
}

/// A saved key as a revision names it: never the key itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredCredential {
    pub credential_id: String,
    pub version: i64,
    pub slot: SlotRef,
    /// The masked hint (`…7Q2f`), for keys of 20 or more characters.
    pub hint: Option<String>,
    pub saved_at: DateTime<Utc>,
    pub bound_provider: String,
    pub bound_origin: String,
}

/// One immutable configuration revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigRevision {
    pub rev: i64,
    pub provider_id: String,
    /// The canonical base URL, for providers that have one configured.
    pub base_url: Option<String>,
    /// The origin a key is bound to.
    pub origin: String,
    pub model: String,
    pub credential: Option<StoredCredential>,
    pub created_at: DateTime<Utc>,
}

impl ConfigRevision {
    /// The credential as `ud-secrets` sees it, bound here only if its
    /// destination is this revision's.
    pub fn credential_ref(&self) -> Option<CredentialRef> {
        self.credential.as_ref().map(|c| CredentialRef {
            slot: c.slot.slot.clone(),
            backend: c.slot.backend,
            store: c.slot.store.clone(),
            hint: c.hint.clone(),
            bound_here: c.bound_provider == self.provider_id && c.bound_origin == self.origin,
        })
    }
}

/// The settings of a new revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigFields {
    pub provider_id: String,
    pub base_url: Option<String>,
    pub origin: String,
    pub model: String,
}

/// What a new revision does with the credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyChange {
    /// The current credential version, bound wherever it was.
    Keep,
    /// The current key, bound to the new revision's provider and origin
    /// (a new credential version naming the same slot).
    Rebind,
    /// A newly saved key, bound to the new revision's destination.
    New { slot: SlotRef, hint: Option<String> },
    /// No credential.
    Remove,
}

/// A credential op moved in the same transaction as the revision.
#[derive(Debug, Clone, Copy)]
pub struct OpMove<'a> {
    pub op_id: &'a str,
    pub from: OpState,
    pub to: OpState,
}

pub(crate) fn current_rev(conn: &rusqlite::Connection) -> Result<i64, StoreError> {
    Ok(conn.query_row(
        "SELECT COALESCE(MAX(rev), 0) FROM config_revisions",
        [],
        |r| r.get(0),
    )?)
}

fn load_credential(
    conn: &rusqlite::Connection,
    id: &str,
    version: i64,
) -> Result<StoredCredential, StoreError> {
    let row = conn
        .query_row(
            "SELECT slot, backend, store_id, hint, saved_at, bound_provider, bound_origin
             FROM credentials WHERE credential_id = ?1 AND version = ?2",
            params![id, version],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                ))
            },
        )
        .optional()?
        .ok_or_else(|| StoreError::Corrupt(format!("credential {id} v{version}")))?;
    Ok(StoredCredential {
        credential_id: id.to_owned(),
        version,
        slot: slot_ref(&row.0, &row.1, &row.2)?,
        hint: row.3,
        saved_at: parse_ts(&row.4)?,
        bound_provider: row.5,
        bound_origin: row.6,
    })
}

fn load_revision(conn: &rusqlite::Connection, rev: i64) -> Result<ConfigRevision, StoreError> {
    let row = conn.query_row(
        "SELECT provider_id, canonical_base_url, origin, model, credential_id,
                credential_version, created_at
         FROM config_revisions WHERE rev = ?1",
        [rev],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<i64>>(5)?,
                r.get::<_, String>(6)?,
            ))
        },
    )?;
    let credential = match (row.4, row.5) {
        (Some(id), Some(v)) => Some(load_credential(conn, &id, v)?),
        _ => None,
    };
    Ok(ConfigRevision {
        rev,
        provider_id: row.0,
        base_url: row.1,
        origin: row.2,
        model: row.3,
        credential,
        created_at: parse_ts(&row.6)?,
    })
}

fn new_credential_id() -> Result<String, StoreError> {
    let mut b = [0u8; 12];
    getrandom::fill(&mut b).map_err(|e| StoreError::Invalid(e.to_string()))?;
    Ok(format!(
        "c-{}",
        b.iter().map(|x| format!("{x:02x}")).collect::<String>()
    ))
}

fn insert_credential(tx: &Transaction<'_>, c: &StoredCredential) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO credentials (credential_id, version, slot, backend, store_id, hint,
                                  saved_at, bound_provider, bound_origin)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            c.credential_id,
            c.version,
            c.slot.slot.as_str(),
            backend_str(c.slot.backend),
            c.slot.store.as_str(),
            c.hint,
            ts(c.saved_at),
            c.bound_provider,
            c.bound_origin,
        ],
    )?;
    Ok(())
}

fn move_op(tx: &Transaction<'_>, m: OpMove<'_>, now: DateTime<Utc>) -> Result<(), StoreError> {
    let n = tx.execute(
        "UPDATE credential_ops SET state = ?3, updated_at = ?4
         WHERE op_id = ?1 AND state = ?2",
        params![m.op_id, state_str(m.from), state_str(m.to), ts(now)],
    )?;
    if n != 1 {
        return Err(StoreError::Invalid(
            "the credential op changed while it ran".into(),
        ));
    }
    Ok(())
}

impl Store {
    /// The current configuration revision; `None` before the first save.
    pub fn current_config(&self) -> Result<Option<ConfigRevision>, StoreError> {
        let conn = self.conn();
        match current_rev(&conn)? {
            0 => Ok(None),
            rev => load_revision(&conn, rev).map(Some),
        }
    }

    /// A configuration revision by number.
    pub fn config_revision(&self, rev: i64) -> Result<Option<ConfigRevision>, StoreError> {
        let conn = self.conn();
        let exists: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM config_revisions WHERE rev = ?1)",
            [rev],
            |r| r.get(0),
        )?;
        exists.then(|| load_revision(&conn, rev)).transpose()
    }

    /// Saves a new configuration revision if `expected_rev` is still
    /// current (0 before the first). `op`, if given, moves in the same
    /// transaction; if it cannot, nothing is saved.
    pub fn save_config(
        &self,
        expected_rev: i64,
        fields: &ConfigFields,
        key: KeyChange,
        op: Option<OpMove<'_>>,
        actor: Actor,
        now: DateTime<Utc>,
    ) -> Result<i64, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = current_rev(&tx)?;
        if current != expected_rev {
            return Err(StoreError::Conflict {
                expected: expected_rev,
                current,
            });
        }
        let previous = match current {
            0 => None,
            rev => load_revision(&tx, rev)?.credential,
        };
        let credential = match key {
            KeyChange::Keep => previous,
            KeyChange::Remove => None,
            KeyChange::Rebind => {
                let p = previous.ok_or_else(|| StoreError::Invalid("no key is saved".into()))?;
                let next: i64 = tx.query_row(
                    "SELECT MAX(version) + 1 FROM credentials WHERE credential_id = ?1",
                    [&p.credential_id],
                    |r| r.get(0),
                )?;
                let c = StoredCredential {
                    version: next,
                    bound_provider: fields.provider_id.clone(),
                    bound_origin: fields.origin.clone(),
                    ..p
                };
                insert_credential(&tx, &c)?;
                Some(c)
            }
            KeyChange::New { slot, hint } => {
                let c = StoredCredential {
                    credential_id: new_credential_id()?,
                    version: 1,
                    slot,
                    hint,
                    saved_at: now,
                    bound_provider: fields.provider_id.clone(),
                    bound_origin: fields.origin.clone(),
                };
                insert_credential(&tx, &c)?;
                Some(c)
            }
        };
        let rev = current + 1;
        tx.execute(
            "INSERT INTO config_revisions (rev, provider_id, canonical_base_url, origin, model,
                                           credential_id, credential_version, created_at,
                                           created_by)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                rev,
                fields.provider_id,
                fields.base_url,
                fields.origin,
                fields.model,
                credential.as_ref().map(|c| c.credential_id.clone()),
                credential.as_ref().map(|c| c.version),
                ts(now),
                actor.as_str(),
            ],
        )?;
        if let Some(m) = op {
            move_op(&tx, m, now)?;
        }
        // Every bound launch runs an earlier revision now: its batches lose
        // their delegation in this transaction (DESIGN 5.3 point 7).
        crate::supervised::revoke_all(&tx, now)?;
        tx.commit()?;
        Ok(rev)
    }

    /// The identity of the store this desk made for `backend`, if any.
    pub fn secret_store_id(&self, backend: SecretBackend) -> Result<Option<StoreId>, StoreError> {
        let id: Option<String> = self
            .conn()
            .query_row(
                "SELECT store_id FROM secret_stores WHERE backend = ?1",
                [backend_str(backend)],
                |r| r.get(0),
            )
            .optional()?;
        id.map(|s| StoreId::parse(&s).ok_or_else(|| StoreError::Corrupt(format!("store id {s:?}"))))
            .transpose()
    }

    /// Records the store this desk just made for `backend`. A backend has
    /// one store; recording a second is refused.
    pub fn record_secret_store(
        &self,
        backend: SecretBackend,
        id: &StoreId,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        self.conn().execute(
            "INSERT INTO secret_stores (backend, store_id, created_at) VALUES (?1, ?2, ?3)",
            params![backend_str(backend), id.as_str(), ts(now)],
        )?;
        Ok(())
    }

    /// Every slot a store may still hold a key in: the current revision's
    /// credential and the slots of unfinished credential ops. These are the
    /// keys the redactor must know at start.
    pub fn credential_slots_in_use(&self) -> Result<Vec<SlotRef>, StoreError> {
        let mut out: Vec<SlotRef> = self
            .current_config()?
            .and_then(|c| c.credential)
            .map(|c| c.slot)
            .into_iter()
            .collect();
        for op in SqlJournal(self)
            .unfinished()
            .map_err(|e| StoreError::Invalid(e.0))?
        {
            out.extend(op.new_slot);
            out.extend(op.old_slot);
        }
        // Hosts' request keys (DESIGN 14.4 §2) are redacted like the
        // provider key.
        out.extend(self.host_request_keys()?.into_iter().map(|(_, r)| r));
        out.dedup();
        Ok(out)
    }

    /// The slot of `host_id`'s root wrapper request key, if it has one.
    pub fn host_request_key(&self, host_id: &str) -> Result<Option<SlotRef>, StoreError> {
        Ok(self
            .host_request_keys()?
            .into_iter()
            .find(|(h, _)| h == host_id)
            .map(|(_, r)| r))
    }

    /// The slots of hosts' retired request keys (review P410): an older
    /// installer may still hold one, so the redactor keeps each it can
    /// read for as long as the secret store holds it.
    pub fn retired_request_key_slots(&self) -> Result<Vec<SlotRef>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT slot, backend, store_id FROM host_request_key_retirements ORDER BY slot",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (slot, backend, store) = row?;
            let bad = || StoreError::Corrupt(format!("retired request key slot {slot:?}"));
            out.push(SlotRef {
                slot: SlotId::parse(&slot).ok_or_else(bad)?,
                backend: backend_of(&backend)?,
                store: StoreId::parse(&store).ok_or_else(bad)?,
            });
        }
        Ok(out)
    }

    /// Every host's request key slot, by host id.
    pub fn host_request_keys(&self) -> Result<Vec<(String, SlotRef)>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT host_id, slot, backend, store_id FROM host_request_keys ORDER BY host_id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (host, slot, backend, store) = row?;
            let bad = || StoreError::Corrupt(format!("request key of host {host:?}"));
            out.push((
                host.clone(),
                SlotRef {
                    slot: SlotId::parse(&slot).ok_or_else(bad)?,
                    backend: backend_of(&backend)?,
                    store: StoreId::parse(&store).ok_or_else(bad)?,
                },
            ));
        }
        Ok(out)
    }

    /// Records the slot holding `host_id`'s new request key. A host has one
    /// key; recording a second is refused.
    pub fn record_host_request_key(
        &self,
        host_id: &str,
        slot: &SlotRef,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        self.run_destination_write_hook();
        self.conn().execute(
            "INSERT INTO host_request_keys (host_id, slot, backend, store_id, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                host_id,
                slot.slot.as_str(),
                backend_str(slot.backend),
                slot.store.as_str(),
                ts(now)
            ],
        )?;
        Ok(())
    }

    /// As [`Store::record_host_request_key`], only while `host_id`'s card
    /// in the current catalog has the settings digest `shown`, the one the
    /// install page showed (review P412): checked and written in one
    /// transaction, so a move committed in between writes nothing. `false`
    /// when nothing was written.
    pub fn record_host_request_key_shown(
        &self,
        host_id: &str,
        shown: &str,
        slot: &SlotRef,
        now: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        self.run_destination_write_hook();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if !crate::revisions::shows_destination(&tx, host_id, shown)? {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO host_request_keys (host_id, slot, backend, store_id, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                host_id,
                slot.slot.as_str(),
                backend_str(slot.backend),
                slot.store.as_str(),
                ts(now)
            ],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// The credential journal in this database.
    pub fn credential_journal(&self) -> SqlJournal<'_> {
        SqlJournal(self)
    }
}

/// `ud-secrets`' journal over `credential_ops`.
pub struct SqlJournal<'a>(&'a Store);

fn journal_err(e: impl std::fmt::Display) -> JournalError {
    JournalError(e.to_string())
}

fn op_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<[Option<String>; 9]> {
    Ok([
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
        r.get(7)?,
        r.get(8)?,
    ])
}

fn op_of(row: [Option<String>; 9]) -> Result<Op, StoreError> {
    let [op_id, kind, ns, nb, nst, os, ob, ost, state] = row;
    let pair = |s: Option<String>, b: Option<String>, st: Option<String>| match (s, b, st) {
        (Some(s), Some(b), Some(st)) => slot_ref(&s, &b, &st).map(Some),
        (None, None, None) => Ok(None),
        _ => Err(StoreError::Corrupt("credential op slot".into())),
    };
    Ok(Op {
        op_id: op_id.unwrap_or_default(),
        kind: match kind.as_deref() {
            Some("replace") => OpKind::Replace,
            Some("delete") => OpKind::Delete,
            k => return Err(StoreError::Corrupt(format!("credential op kind {k:?}"))),
        },
        new_slot: pair(ns, nb, nst)?,
        old_slot: pair(os, ob, ost)?,
        state: state_of(state.as_deref().unwrap_or_default())?,
    })
}

impl Journal for SqlJournal<'_> {
    fn begin(&self, op: &Op) -> Result<(), JournalError> {
        let now = ts(Utc::now());
        let part = |r: &Option<SlotRef>| {
            r.as_ref().map(|r| {
                (
                    r.slot.as_str().to_owned(),
                    backend_str(r.backend),
                    r.store.as_str().to_owned(),
                )
            })
        };
        let (n, o) = (part(&op.new_slot), part(&op.old_slot));
        self.0
            .conn()
            .execute(
                "INSERT INTO credential_ops (op_id, kind, new_slot, new_backend, new_store,
                                             old_slot, old_backend, old_store, state,
                                             created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
                params![
                    op.op_id,
                    match op.kind {
                        OpKind::Replace => "replace",
                        OpKind::Delete => "delete",
                    },
                    n.as_ref().map(|x| x.0.clone()),
                    n.as_ref().map(|x| x.1),
                    n.as_ref().map(|x| x.2.clone()),
                    o.as_ref().map(|x| x.0.clone()),
                    o.as_ref().map(|x| x.1),
                    o.as_ref().map(|x| x.2.clone()),
                    state_str(op.state),
                    now,
                ],
            )
            .map_err(journal_err)?;
        Ok(())
    }

    fn set_state(&self, op_id: &str, from: OpState, to: OpState) -> Result<bool, JournalError> {
        let n = self
            .0
            .conn()
            .execute(
                "UPDATE credential_ops SET state = ?3, updated_at = ?4
                 WHERE op_id = ?1 AND state = ?2",
                params![op_id, state_str(from), state_str(to), ts(Utc::now())],
            )
            .map_err(journal_err)?;
        Ok(n == 1)
    }

    fn state(&self, op_id: &str) -> Result<Option<OpState>, JournalError> {
        let s: Option<String> = self
            .0
            .conn()
            .query_row(
                "SELECT state FROM credential_ops WHERE op_id = ?1",
                [op_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(journal_err)?;
        s.map(|s| state_of(&s).map_err(journal_err)).transpose()
    }

    fn unfinished(&self) -> Result<Vec<Op>, JournalError> {
        let conn = self.0.conn();
        let mut stmt = conn
            .prepare(
                "SELECT op_id, kind, new_slot, new_backend, new_store, old_slot, old_backend,
                        old_store, state
                 FROM credential_ops WHERE state NOT IN ('done', 'abandoned')
                 ORDER BY created_at, op_id",
            )
            .map_err(journal_err)?;
        let rows: Vec<[Option<String>; 9]> = stmt
            .query_map([], op_row)
            .map_err(journal_err)?
            .collect::<Result<_, _>>()
            .map_err(journal_err)?;
        rows.into_iter()
            .map(|r| op_of(r).map_err(journal_err))
            .collect()
    }
}

/// `host_id`'s request key slot, read on `conn`.
pub(crate) fn request_key_in(
    conn: &rusqlite::Connection,
    host_id: &str,
) -> Result<Option<SlotRef>, StoreError> {
    let row: Option<(String, String, String)> = conn
        .query_row(
            "SELECT slot, backend, store_id FROM host_request_keys WHERE host_id = ?1",
            [host_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    row.map(|(slot, backend, store)| {
        let bad = || StoreError::Corrupt(format!("request key of host {host_id:?}"));
        Ok(SlotRef {
            slot: SlotId::parse(&slot).ok_or_else(bad)?,
            backend: backend_of(&backend)?,
            store: StoreId::parse(&store).ok_or_else(bad)?,
        })
    })
    .transpose()
}
