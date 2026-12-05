//! The assistant panel's conversations and transcript (DESIGN 7.6, 9.4;
//! PLAN Task 19). Texts arrive redacted; nothing here sees a key.
//!
//! Ending a session or stopping its run revokes the delegation of every
//! batch bound to its launch, in the transaction that records it (DESIGN
//! 5.3, 7.6).

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, Transaction, params};

use crate::{Store, StoreError, parse_ts, ts};

/// Who a transcript row is from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
    /// A tool the assistant called, with its arguments summarized.
    Tool,
    /// What Update Desk said: the disclosure, a stop, an error.
    Notice,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::Tool => "tool",
            Role::Notice => "notice",
        }
    }

    fn parse(s: &str) -> Result<Role, StoreError> {
        Ok(match s {
            "user" => Role::User,
            "assistant" => Role::Assistant,
            "tool" => Role::Tool,
            "notice" => Role::Notice,
            _ => return Err(StoreError::Corrupt(format!("transcript role {s:?}"))),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversation {
    pub id: i64,
    pub launch_id: String,
    pub config_rev: i64,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub end_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptRow {
    pub id: i64,
    pub role: Role,
    pub text: String,
    pub created_at: DateTime<Utc>,
}

fn append(
    tx: &Transaction<'_>,
    conversation: i64,
    role: Role,
    text: &str,
    at: DateTime<Utc>,
) -> Result<i64, StoreError> {
    tx.execute(
        "INSERT INTO transcript (conversation, role, text, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![conversation, role.as_str(), text, ts(at)],
    )?;
    Ok(tx.last_insert_rowid())
}

/// Revokes every unrevoked delegation to the conversation's launch: each
/// batch's stop flag is set and its unowned items settle (DESIGN 5.3).
fn revoke(tx: &Transaction<'_>, conversation: i64, at: DateTime<Utc>) -> Result<usize, StoreError> {
    crate::supervised::revoke_conversation(tx, conversation, at)
}

impl Store {
    /// A new conversation, for a session that started in `launch_id`.
    pub fn start_conversation(
        &self,
        launch_id: &str,
        config_rev: i64,
        at: DateTime<Utc>,
    ) -> Result<i64, StoreError> {
        let conn = self.conn();
        conn.execute(
            "INSERT INTO conversations (launch_id, config_rev, started_at) VALUES (?1, ?2, ?3)",
            params![launch_id, config_rev, ts(at)],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Adds a row; `text` must already be redacted. Returns its id.
    pub fn append_transcript(
        &self,
        conversation: i64,
        role: Role,
        text: &str,
        at: DateTime<Utc>,
    ) -> Result<i64, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let id = append(&tx, conversation, role, text, at)?;
        tx.commit()?;
        Ok(id)
    }

    /// The owner stopped the run: `notice` is recorded, the conversation's
    /// stop generation goes up, and every batch bound to the launch loses
    /// its delegation, together. Returns the notice's id and how many
    /// delegations were revoked.
    pub fn record_run_stop(
        &self,
        conversation: i64,
        notice: &str,
        at: DateTime<Utc>,
    ) -> Result<(i64, usize), StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let id = append(&tx, conversation, Role::Notice, notice, at)?;
        tx.execute(
            "UPDATE conversations SET stop_gen = stop_gen + 1 WHERE id = ?1",
            [conversation],
        )?;
        let revoked = revoke(&tx, conversation, at)?;
        tx.commit()?;
        Ok((id, revoked))
    }

    /// The session ended (`reason` is a class): the conversation is
    /// closed, `notice` recorded and every batch bound to the launch loses
    /// its delegation, together. Ending an ended conversation changes
    /// nothing and returns `None`.
    pub fn end_conversation(
        &self,
        conversation: i64,
        reason: &str,
        notice: &str,
        at: DateTime<Utc>,
    ) -> Result<Option<(i64, usize)>, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let closed = tx.execute(
            "UPDATE conversations SET ended_at = ?2, end_reason = ?3 \
             WHERE id = ?1 AND ended_at IS NULL",
            params![conversation, ts(at), reason],
        )?;
        if closed == 0 {
            return Ok(None);
        }
        let id = append(&tx, conversation, Role::Notice, notice, at)?;
        let revoked = revoke(&tx, conversation, at)?;
        tx.commit()?;
        Ok(Some((id, revoked)))
    }

    /// Ends the conversations a previous run left open (its process is
    /// gone), as [`Store::end_conversation`] does. Returns how many.
    pub fn end_open_conversations(
        &self,
        reason: &str,
        notice: &str,
        at: DateTime<Utc>,
    ) -> Result<usize, StoreError> {
        let open: Vec<i64> = {
            let conn = self.conn();
            let mut q = conn.prepare("SELECT id FROM conversations WHERE ended_at IS NULL")?;
            q.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?
        };
        let mut n = 0;
        for id in open {
            if self.end_conversation(id, reason, notice, at)?.is_some() {
                n += 1;
            }
        }
        Ok(n)
    }

    /// The most recent conversation, ended or not.
    pub fn latest_conversation(&self) -> Result<Option<Conversation>, StoreError> {
        let row = self
            .conn()
            .query_row(
                "SELECT id, launch_id, config_rev, started_at, ended_at, end_reason \
                 FROM conversations ORDER BY id DESC LIMIT 1",
                [],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, Option<String>>(5)?,
                    ))
                },
            )
            .optional()?;
        row.map(|(id, launch_id, config_rev, started, ended, end_reason)| {
            Ok(Conversation {
                id,
                launch_id,
                config_rev,
                started_at: parse_ts(&started)?,
                ended_at: ended.as_deref().map(parse_ts).transpose()?,
                end_reason,
            })
        })
        .transpose()
    }

    /// A conversation's rows, oldest first.
    pub fn transcript(&self, conversation: i64) -> Result<Vec<TranscriptRow>, StoreError> {
        let conn = self.conn();
        let mut q = conn.prepare(
            "SELECT id, role, text, created_at FROM transcript \
             WHERE conversation = ?1 ORDER BY id",
        )?;
        let rows = q.query_map([conversation], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, role, text, at) = row?;
            out.push(TranscriptRow {
                id,
                role: Role::parse(&role)?,
                text,
                created_at: parse_ts(&at)?,
            });
        }
        Ok(out)
    }

    /// Removes conversations that ended before `before`, with their rows,
    /// except the newest. Returns how many.
    ///
    /// Keeping the newest keeps conversation ids from being reused: SQLite
    /// numbers a new row one past the largest it has, so ids only grow
    /// while the largest stays. Something still holding an old id (a
    /// session's late output, a browser) can then never reach a newer
    /// conversation (review P59-C2).
    pub fn prune_transcript(&self, before: DateTime<Utc>) -> Result<usize, StoreError> {
        Ok(self.conn().execute(
            "DELETE FROM conversations WHERE ended_at IS NOT NULL AND ended_at < ?1 \
             AND id < (SELECT max(id) FROM conversations)",
            [ts(before)],
        )?)
    }
}
