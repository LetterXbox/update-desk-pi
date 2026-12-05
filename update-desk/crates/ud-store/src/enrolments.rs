//! Host enrolment revisions and capability records (DESIGN 14.1 item 3,
//! 14.4; PLAN Task 24b).
//!
//! [`Store::record_host_enrolment_for`] is what host enrolment and every
//! re-check call with what they observed (PLAN Task 27, with `serve
//! --pi-updates`): the capability probe of `ud_adapters::capability`, under
//! the host card's settings.

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};
use ud_core::enrolment::{HostEnrolment, WrapperInstall};

use crate::{Store, StoreError, parse_ts, ts};

/// One stored enrolment revision with its latest observation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredEnrolment {
    pub rev: i64,
    /// Accounts and roots in canonical (sorted) order; the clock offset
    /// and `observed_at` are the revision's latest observation.
    pub enrolment: HostEnrolment,
    /// When this revision's content was first observed.
    pub first_observed_at: DateTime<Utc>,
    /// [`ud_core::enrolment::settings_sha256`] of the host card it was
    /// enrolled under; `None` for a revision recorded without one.
    pub settings_sha256: Option<String>,
}

/// `rev, content_json, clock_offset_ms, first_observed_at, last_observed_at,
/// settings_sha256`.
type Row = (i64, String, i64, String, String, Option<String>);

/// The latest revision as a write weighs it: `rev, content_sha256,
/// settings_sha256`, whether it may not be reused (withdrawn or not read in
/// full), and its last observation when that reads.
type Latest = (i64, String, Option<String>, bool, Option<DateTime<Utc>>);

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
    ))
}

fn stored(
    (rev, content, offset, first, last, settings): Row,
) -> Result<StoredEnrolment, StoreError> {
    let enrolment = HostEnrolment::from_revision_content(&content, offset, parse_ts(&last)?)
        .map_err(|e| StoreError::Corrupt(e.0))?;
    Ok(StoredEnrolment {
        rev,
        enrolment,
        first_observed_at: parse_ts(&first)?,
        settings_sha256: settings,
    })
}

/// The root wrapper release the desk trusts (review P194-C1), or, the
/// same shape, its trusted account helper release (PLAN Task 28 Part B2b,
/// [`Store::trusted_xfer`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedWrapper {
    pub release: WrapperInstall,
    /// When this release became the trusted one.
    pub trusted_at: DateTime<Utc>,
    /// The release it replaced, if any.
    pub previous: Option<WrapperInstall>,
}

/// What [`Store::trust_wrapper_release`] changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustChange {
    /// The release was already the trusted one.
    Unchanged,
    /// The desk trusted no release before.
    First,
    /// Another release was trusted. `withdrawn` names each host whose
    /// trusted wrapper was that release, now recorded as not trusted.
    Replaced {
        previous: WrapperInstall,
        withdrawn: Vec<String>,
    },
}

pub(crate) fn trusted_in(
    conn: &rusqlite::Connection,
) -> Result<Option<TrustedWrapper>, StoreError> {
    trusted_release_in(conn, Release::Wrapper)
}

/// Which trusted release a row is (each its own one-row table).
#[derive(Debug, Clone, Copy)]
enum Release {
    /// `trusted_wrapper` (migration 0035).
    Wrapper,
    /// `trusted_xfer` (migration 0038).
    Xfer,
}

impl Release {
    fn table(self) -> &'static str {
        match self {
            Release::Wrapper => "trusted_wrapper",
            Release::Xfer => "trusted_xfer",
        }
    }
}

fn trusted_release_in(
    conn: &rusqlite::Connection,
    which: Release,
) -> Result<Option<TrustedWrapper>, StoreError> {
    type Raw = (String, String, String, Option<String>, Option<String>);
    let r: Option<Raw> = conn
        .query_row(
            &format!(
                "SELECT version, sha256, trusted_at, previous_version, previous_sha256
                 FROM {} WHERE id = 1",
                which.table()
            ),
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    let Some((version, sha256, at, pv, ps)) = r else {
        return Ok(None);
    };
    let release = WrapperInstall { version, sha256 };
    let previous = match (pv, ps) {
        (Some(version), Some(sha256)) => Some(WrapperInstall { version, sha256 }),
        _ => None,
    };
    for w in std::iter::once(&release).chain(previous.as_ref()) {
        w.validate().map_err(|e| StoreError::Corrupt(e.0))?;
    }
    Ok(Some(TrustedWrapper {
        release,
        trusted_at: parse_ts(&at)?,
        previous,
    }))
}

const COLUMNS: &str = "rev, content_json, clock_offset_ms, first_observed_at, last_observed_at, \
                       settings_sha256 FROM host_enrolments";

impl Store {
    /// Records what enrolment or a re-check observed on a host, and returns
    /// the enrolment revision it is part of. Unchanged revision content
    /// keeps the revision and records the new observation (clock offset
    /// and time); changed content of any kind (destination, host key,
    /// accounts, exploration roots, capability) is the next revision. An
    /// observation older than the latest one recorded is refused.
    pub fn record_host_enrolment(&self, e: &HostEnrolment) -> Result<i64, StoreError> {
        self.record_enrolment(e, None, true)
    }

    /// As [`Store::record_host_enrolment`], under the host card `host`: its
    /// settings hash is kept with the revision, and a change of settings is
    /// a new revision (review P134-C4).
    pub fn record_host_enrolment_for(
        &self,
        e: &HostEnrolment,
        host: &ud_core::hosts::HostSpec,
    ) -> Result<i64, StoreError> {
        if host.id != e.host_id {
            return Err(StoreError::Invalid(
                "the host card is another host's".into(),
            ));
        }
        self.record_enrolment(e, Some(&ud_core::enrolment::settings_sha256(host)), true)
    }

    /// As [`Store::record_host_enrolment_for`], for a record that observed
    /// nothing of the host (review P421 finding 7): its clock offset and
    /// observation time are not the host's, and the revision is recorded
    /// as not observed until a probe observes it.
    pub fn record_unobserved_enrolment_for(
        &self,
        e: &HostEnrolment,
        host: &ud_core::hosts::HostSpec,
    ) -> Result<i64, StoreError> {
        if host.id != e.host_id {
            return Err(StoreError::Invalid(
                "the host card is another host's".into(),
            ));
        }
        self.record_enrolment(e, Some(&ud_core::enrolment::settings_sha256(host)), false)
    }

    /// Whether revision `rev` of `host_id`'s enrolment observed the host:
    /// not one the replacement cleanup or a repair recorded (review P421
    /// finding 7) until a probe observes it.
    pub fn enrolment_observed(&self, host_id: &str, rev: i64) -> Result<bool, StoreError> {
        Ok(!self.conn().query_row(
            "SELECT EXISTS (SELECT 1 FROM host_enrolment_unobserved
                            WHERE host_id = ?1 AND rev = ?2)",
            params![host_id, rev],
            |r| r.get::<_, bool>(0),
        )?)
    }

    fn record_enrolment(
        &self,
        e: &HostEnrolment,
        settings: Option<&str>,
        observed: bool,
    ) -> Result<i64, StoreError> {
        // PLAN Task 28b Part 2 Batch 1: a separation result is kept only in
        // the configuration and under the host card it was bound to.
        // Without a host card, under another, or in another configuration
        // (any change of revision but its own), it is withdrawn: the
        // revision records none.
        let withdrawn;
        let e = match e.capability.separation_result.as_ref() {
            Some(r)
                if Some(r.binding.settings_sha256.as_str()) != settings
                    || r.binding.configuration_sha256 != e.configuration_sha256() =>
            {
                let mut w = e.clone();
                w.capability.separation_result = None;
                withdrawn = w;
                &withdrawn
            }
            _ => e,
        };
        // Review P298-C1: Batch 1's gate at the persistence boundary. While
        // Part 2's routes are not built, no passed result, and no result
        // with account or system facts, is ever recorded.
        if let Some(r) = e.capability.separation_result.as_ref()
            && !ud_core::separation::PART2_ROUTES_BUILT
            && (r.outcome == ud_core::enrolment::ResultOutcome::Passed
                || r.facts.is_some()
                || r.system.is_some())
        {
            return Err(StoreError::Invalid(format!(
                "a separation result that passed or carries facts is not recorded: {}",
                ud_core::separation::ROUTES_NOT_BUILT
            )));
        }
        e.validate().map_err(|x| StoreError::Invalid(x.0))?;
        let content = e.revision_content();
        let sha = e.content_sha256();
        let at = ts(e.capability.observed_at);
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        // Only the trusted release is recorded as trusted, checked in the
        // same transaction as the write (review P194-C1).
        if let Some(w) = e.capability.actionable_wrapper()
            && trusted_in(&tx)?.is_none_or(|t| t.release.sha256 != w.sha256)
        {
            return Err(StoreError::Invalid(
                "the record trusts a wrapper that is not the desk's trusted release".into(),
            ));
        }
        // Review P422 finding 2: a latest revision is reused only when it
        // reads in full, its times included, and observation order is held
        // only to a time that reads.
        let latest: Option<Latest> = tx
            .query_row(
                "SELECT rev, content_json, clock_offset_ms, first_observed_at,
                        last_observed_at, settings_sha256, content_sha256,
                        EXISTS(SELECT 1 FROM host_enrolment_withdrawals w
                               WHERE w.host_id = e.host_id AND w.rev = e.rev)
                 FROM host_enrolments e
                 WHERE host_id = ?1 ORDER BY rev DESC LIMIT 1",
                [&e.host_id],
                |r| {
                    let stored_row = row(r)?;
                    let last = parse_ts(&stored_row.4).ok();
                    let (rev, settings) = (stored_row.0, stored_row.5.clone());
                    let readable = stored(stored_row).is_ok();
                    Ok((
                        rev,
                        r.get(6)?,
                        settings,
                        r.get::<_, bool>(7)? || !readable,
                        last,
                    ))
                },
            )
            .optional()?;
        if let Some((.., Some(last))) = &latest
            && e.capability.observed_at < *last
        {
            return Err(StoreError::Invalid(format!(
                "an observation at {at} is older than the latest recorded, {}",
                ts(*last)
            )));
        }
        let rev = match latest {
            Some((rev, latest_sha, latest_settings, false, _))
                if latest_sha == sha && latest_settings.as_deref() == settings =>
            {
                if observed {
                    tx.execute(
                        "UPDATE host_enrolments SET clock_offset_ms = ?3, last_observed_at = ?4
                         WHERE host_id = ?1 AND rev = ?2",
                        params![e.host_id, rev, e.capability.clock_offset_ms, at],
                    )?;
                    tx.execute(
                        "DELETE FROM host_enrolment_unobserved WHERE host_id = ?1 AND rev = ?2",
                        params![e.host_id, rev],
                    )?;
                }
                rev
            }
            other => {
                let rev = other.map_or(1, |(r, ..)| r + 1);
                tx.execute(
                    "INSERT INTO host_enrolments(host_id, rev, content_json, content_sha256,
                         clock_offset_ms, first_observed_at, last_observed_at, settings_sha256)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?7)",
                    params![
                        e.host_id,
                        rev,
                        content,
                        sha,
                        e.capability.clock_offset_ms,
                        at,
                        settings
                    ],
                )?;
                if !observed {
                    unobserved_in(&tx, &e.host_id, rev)?;
                }
                rev
            }
        };
        tx.commit()?;
        Ok(rev)
    }

    /// The root wrapper release the desk trusts, if any (review P194-C1).
    pub fn trusted_wrapper(&self) -> Result<Option<TrustedWrapper>, StoreError> {
        trusted_in(&self.conn())
    }

    /// The account helper release the desk trusts, if any (PLAN Task 28
    /// Part B2b): what a user-level item's installed helper must be.
    pub fn trusted_xfer(&self) -> Result<Option<TrustedWrapper>, StoreError> {
        trusted_release_in(&self.conn(), Release::Xfer)
    }

    /// Makes `release` the desk's trusted account helper release (PLAN
    /// Task 28 Part B2b), from the release helper read at start; a start
    /// without one does not call this, so the trusted release is kept.
    /// Another release replaces it, the earlier one kept as `previous`.
    /// No host record changes: the installed helper is checked against
    /// this release before each user-level item's first helper request, so
    /// a host with the earlier one ends such an item *not started* until
    /// the install command is run again. `TrustChange::Replaced` names no
    /// host (`withdrawn` is empty).
    pub fn trust_xfer_release(
        &self,
        release: &WrapperInstall,
        now: DateTime<Utc>,
    ) -> Result<TrustChange, StoreError> {
        release.validate().map_err(|e| StoreError::Invalid(e.0))?;
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let old = trusted_release_in(&tx, Release::Xfer)?;
        if old
            .as_ref()
            .is_some_and(|o| o.release.sha256 == release.sha256)
        {
            return Ok(TrustChange::Unchanged);
        }
        tx.execute(
            "INSERT INTO trusted_xfer(id, version, sha256, trusted_at, previous_version,
                 previous_sha256)
             VALUES (1, ?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET version = excluded.version,
                 sha256 = excluded.sha256, trusted_at = excluded.trusted_at,
                 previous_version = excluded.previous_version,
                 previous_sha256 = excluded.previous_sha256",
            params![
                release.version,
                release.sha256,
                ts(now),
                old.as_ref().map(|o| o.release.version.as_str()),
                old.as_ref().map(|o| o.release.sha256.as_str()),
            ],
        )?;
        tx.commit()?;
        Ok(match old {
            None => TrustChange::First,
            Some(o) => TrustChange::Replaced {
                previous: o.release,
                withdrawn: Vec::new(),
            },
        })
    }

    /// Makes `release` the desk's trusted root wrapper release (review
    /// P194-C1), from the release wrapper read at start; a start without
    /// one does not call this, so the trusted release is kept.
    ///
    /// When it replaces another release, every host whose current
    /// revision trusts a wrapper with another SHA-256 gets a new revision
    /// in the same transaction: the same content and observation (its
    /// clock offset and time, its settings hash) with the wrapper no
    /// longer trusted. That revision observes nothing new; it records
    /// that the desk withdrew its trust, so the host is not actionable
    /// for root-needing items until it is re-checked, and every checker
    /// answer and click under the earlier revision stops being current.
    /// Earlier revisions are never changed.
    pub fn trust_wrapper_release(
        &self,
        release: &WrapperInstall,
        now: DateTime<Utc>,
    ) -> Result<TrustChange, StoreError> {
        release.validate().map_err(|e| StoreError::Invalid(e.0))?;
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let old = trusted_in(&tx)?;
        if old
            .as_ref()
            .is_some_and(|o| o.release.sha256 == release.sha256)
        {
            return Ok(TrustChange::Unchanged);
        }
        tx.execute(
            "INSERT INTO trusted_wrapper(id, version, sha256, trusted_at, previous_version,
                 previous_sha256)
             VALUES (1, ?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET version = excluded.version,
                 sha256 = excluded.sha256, trusted_at = excluded.trusted_at,
                 previous_version = excluded.previous_version,
                 previous_sha256 = excluded.previous_sha256",
            params![
                release.version,
                release.sha256,
                ts(now),
                old.as_ref().map(|o| o.release.version.as_str()),
                old.as_ref().map(|o| o.release.sha256.as_str()),
            ],
        )?;
        let hosts: Vec<String> = {
            let mut stmt =
                tx.prepare("SELECT DISTINCT host_id FROM host_enrolments ORDER BY host_id")?;
            stmt.query_map([], |r| r.get(0))?
                .collect::<Result<_, _>>()?
        };
        let mut withdrawn = Vec::new();
        for host in hosts {
            let r = tx
                .query_row(
                    &format!("SELECT {COLUMNS} WHERE host_id = ?1 ORDER BY rev DESC LIMIT 1"),
                    [&host],
                    row,
                )
                .optional()?;
            let Some(r) = r else { continue };
            let moved: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM host_enrolment_withdrawals
                               WHERE host_id = ?1 AND rev = ?2)",
                params![host, r.0],
                |q| q.get(0),
            )?;
            if moved {
                continue;
            }
            let last = r.4.clone();
            // The diagnostic names the host (review P196); the whole
            // transaction, hosts done before it included, rolls back.
            let corrupt = |e: String| {
                StoreError::Corrupt(format!("host {host}'s latest enrolment record: {e}"))
            };
            let latest = stored(r).map_err(|e| {
                corrupt(match e {
                    StoreError::Corrupt(m) => m,
                    other => other.to_string(),
                })
            })?;
            let mut e = latest.enrolment;
            match e.capability.actionable_wrapper() {
                Some(w) if w.sha256 != release.sha256 => {}
                _ => continue,
            }
            e.capability.wrapper_trusted = false;
            // The separation was confirmed by that wrapper (PLAN Task 28b
            // Part 1): it is withdrawn with it, until the host is
            // re-checked, and its Part 2 result with it (Batch 1).
            e.capability.separation = None;
            e.capability.separation_result = None;
            e.validate().map_err(|x| corrupt(x.0))?;
            tx.execute(
                "INSERT INTO host_enrolments(host_id, rev, content_json, content_sha256,
                     clock_offset_ms, first_observed_at, last_observed_at, settings_sha256)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?7)",
                params![
                    host,
                    latest.rev + 1,
                    e.revision_content(),
                    e.content_sha256(),
                    e.capability.clock_offset_ms,
                    last,
                    latest.settings_sha256
                ],
            )?;
            withdrawn.push(host);
        }
        tx.commit()?;
        Ok(match old {
            None => TrustChange::First,
            Some(o) => TrustChange::Replaced {
                previous: o.release,
                withdrawn,
            },
        })
    }

    /// Runs `f` with the host's latest enrolment revision and the desk's
    /// trusted wrapper release, read inside a `BEGIN IMMEDIATE`
    /// transaction that `f` also runs within and that writes nothing: the
    /// application signer's gate (review P196-C1).
    ///
    /// **Ordering.** Every capability write ([`Store::record_host_enrolment`],
    /// [`Store::record_host_enrolment_for`], [`Store::trust_wrapper_release`])
    /// is itself a `BEGIN IMMEDIATE` transaction, and SQLite lets one
    /// connection at a time hold that write lock, across every connection
    /// to the database ([`Store::connection`] included). So for a
    /// capability write W and this call G, either W committed before G's
    /// `BEGIN` returned, and G reads it, or W's `BEGIN` waits until G has
    /// ended, so whatever `f` produced (a signature) existed before W
    /// committed. A read of the latest revision cannot be overtaken by a
    /// write between the read and `f`. Waiting longer than the busy timeout
    /// is an error, never a skipped check.
    ///
    /// `f` must not use this store: its connection is held while it runs.
    pub fn with_latest_enrolment<R>(
        &self,
        host_id: &str,
        f: impl FnOnce(Option<&StoredEnrolment>, Option<&TrustedWrapper>) -> R,
    ) -> Result<R, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let latest = latest_in(&tx, host_id)?;
        let trusted = trusted_in(&tx)?;
        let r = f(latest.as_ref(), trusted.as_ref());
        tx.rollback()?;
        Ok(r)
    }

    /// The host's current enrolment revision, if it has one: its latest,
    /// unless a destination change withdrew it (DESIGN 2.1 item 13).
    pub fn host_enrolment(&self, host_id: &str) -> Result<Option<StoredEnrolment>, StoreError> {
        latest_in(&self.conn(), host_id)
    }

    /// Whether `host` was enrolled and has no enrolment a live operation may
    /// use now: withdrawn by a destination change, or naming another
    /// destination. Such work waits for a fresh enrolment.
    pub fn enrolment_withdrawn(&self, host: &ud_core::hosts::HostSpec) -> Result<bool, StoreError> {
        let conn = self.conn();
        let any: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM host_enrolments WHERE host_id = ?1)",
            [&host.id],
            |r| r.get(0),
        )?;
        Ok(any && current_in(&conn, host)?.is_none())
    }

    /// The enrolment a live operation on `host` may use: the host's current
    /// one, and only while its destination is the host card's (DESIGN 2.1
    /// item 13). Historical evidence names its revision instead
    /// ([`Store::host_enrolment_rev`]).
    pub fn current_enrolment(
        &self,
        host: &ud_core::hosts::HostSpec,
    ) -> Result<Option<StoredEnrolment>, StoreError> {
        current_in(&self.conn(), host)
    }

    /// One enrolment revision of a host, as a snapshot names it.
    pub fn host_enrolment_rev(
        &self,
        host_id: &str,
        rev: i64,
    ) -> Result<Option<StoredEnrolment>, StoreError> {
        let r = self
            .conn()
            .query_row(
                &format!("SELECT {COLUMNS} WHERE host_id = ?1 AND rev = ?2"),
                params![host_id, rev],
                row,
            )
            .optional()?;
        r.map(stored).transpose()
    }
}

/// [`Store::host_enrolment_rev`] on a given connection or transaction.
pub(crate) fn rev_in(
    conn: &rusqlite::Connection,
    host_id: &str,
    rev: i64,
) -> Result<Option<StoredEnrolment>, StoreError> {
    let r = conn
        .query_row(
            &format!("SELECT {COLUMNS} WHERE host_id = ?1 AND rev = ?2"),
            params![host_id, rev],
            row,
        )
        .optional()?;
    r.map(stored).transpose()
}

/// [`Store::host_enrolment`] on a given connection or transaction.
pub(crate) fn latest_in(
    conn: &rusqlite::Connection,
    host_id: &str,
) -> Result<Option<StoredEnrolment>, StoreError> {
    let r = conn
        .query_row(
            &format!(
                "SELECT {COLUMNS} WHERE host_id = ?1
                   AND rev = (SELECT max(rev) FROM host_enrolments WHERE host_id = ?1)
                   AND NOT EXISTS (SELECT 1 FROM host_enrolment_withdrawals w
                                   WHERE w.host_id = ?1 AND w.rev = host_enrolments.rev)"
            ),
            [host_id],
            row,
        )
        .optional()?;
    r.map(stored).transpose()
}

/// [`Store::current_enrolment`] on a given connection or transaction.
pub(crate) fn current_in(
    conn: &rusqlite::Connection,
    host: &ud_core::hosts::HostSpec,
) -> Result<Option<StoredEnrolment>, StoreError> {
    let dest = ud_core::enrolment::Destination::of(host);
    Ok(latest_in(conn, &host.id)?.filter(|e| e.enrolment.destination == dest))
}

/// Migration 0060 (DESIGN 2.1 item 13): withdraws every revision of each
/// enrolled host whose enrolment is not provably current. Nothing links an
/// enrolment revision to the catalog revision it was made under, and the
/// desk's clock gives no sound order, so a host's enrolment is kept only
/// when its card's transport is the same in every catalog revision since
/// the card first appeared, or when the revision after the host's latest
/// withdrawal was first observed after that withdrawn revision's last
/// observation (every withdrawal since 0057 withdraws all of a host's
/// revisions at once, after any change made before it; a copy that a
/// replaced wrapper release made of a withdrawn revision keeps its last
/// observation and proves nothing). A catalog revision this build cannot
/// read proves nothing.
pub(crate) fn withdraw_unproven_in(
    tx: &rusqlite::Connection,
    at: DateTime<Utc>,
) -> Result<(), StoreError> {
    let hosts: Vec<(String, bool)> = {
        let mut st = tx.prepare(
            "SELECT h.host_id,
                    COALESCE((SELECT n.first_observed_at > w.last_observed_at
                              FROM host_enrolments w JOIN host_enrolments n
                                ON n.host_id = w.host_id AND n.rev = w.rev + 1
                              WHERE w.host_id = h.host_id
                                AND w.rev = (SELECT max(x.rev) FROM host_enrolment_withdrawals x
                                             WHERE x.host_id = h.host_id)), 0)
             FROM (SELECT DISTINCT host_id FROM host_enrolments) h ORDER BY h.host_id",
        )?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?
    };
    if hosts.is_empty() {
        return Ok(());
    }
    let catalogs = host_catalogs(tx)?;
    for (host, fresh) in hosts {
        if fresh || transport_unchanged(&catalogs, &host) {
            continue;
        }
        tx.execute(
            "INSERT OR IGNORE INTO host_enrolment_withdrawals(host_id, rev, withdrawn_at)
             SELECT host_id, rev, ?2 FROM host_enrolments WHERE host_id = ?1",
            params![host, ts(at)],
        )?;
    }
    Ok(())
}

/// Records `host_id`'s latest enrolment again as a machine the desk has
/// not observed, if it has one: another machine was met at its
/// destination. The revision keeps the destination, the accounts the desk
/// enrols (without what a probe answered for them) and the host key the
/// destination answers with now (the first fingerprint of `key`, the
/// trusted one and the recorded one). It keeps none of the facts the old machine's probe
/// established: no exploration roots, account homes, wrapper, Pi's account
/// or separation result, which was bound to the old configuration. Its
/// observation is the latest one's, so the new machine's probe, made
/// before this write, is still recorded after it. A latest revision this
/// build cannot read gives nothing to anything, and is left as it is.
pub(crate) fn unobserved_machine_in(
    tx: &rusqlite::Connection,
    host_id: &str,
    key: Option<&str>,
) -> Result<(), StoreError> {
    use ud_core::enrolment::{Destination, EnrolledAccount, HostCapability};
    let latest = match latest_in(tx, host_id) {
        Ok(Some(latest)) => latest,
        Ok(None) | Err(StoreError::Corrupt(_)) => return Ok(()),
        Err(e) => return Err(e),
    };
    let old = latest.enrolment;
    let trusted: Option<String> = tx
        .query_row(
            "SELECT fingerprint FROM host_keys WHERE host_id = ?1",
            [host_id],
            |r| r.get(0),
        )
        .optional()?;
    let host_key = match old.destination {
        Destination::Local => None,
        Destination::Ssh { .. } => [key.map(str::to_owned), trusted, old.host_key.clone()]
            .into_iter()
            .flatten()
            .find(|k| ud_core::enrolment::fingerprint_ok(k)),
    };
    let e = HostEnrolment {
        host_id: old.host_id.clone(),
        destination: old.destination.clone(),
        host_key,
        accounts: old
            .accounts
            .iter()
            .map(|a| EnrolledAccount {
                user_manager: false,
                ..a.clone()
            })
            .collect(),
        exploration_roots: Vec::new(),
        account_homes: None,
        capability: HostCapability {
            systemd: false,
            wrapper: None,
            wrapper_trusted: false,
            dpkg_repack: false,
            clock_offset_ms: old.capability.clock_offset_ms,
            observed_at: old.capability.observed_at,
            separation: None,
            separation_result: None,
        },
    };
    let marked = crate::revisions::has_table(tx, "host_enrolment_unobserved")?;
    // Review P422 finding 7: a cleared revision equal to the latest still
    // records one not observed, unless the latest already is.
    if e.revision_content() == old.revision_content()
        && (!marked
            || tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM host_enrolment_unobserved
                                WHERE host_id = ?1 AND rev = ?2)",
                params![host_id, latest.rev],
                |r| r.get::<_, bool>(0),
            )?)
    {
        return Ok(());
    }
    e.validate().map_err(|e| StoreError::Invalid(e.0))?;
    let at = ts(e.capability.observed_at);
    tx.execute(
        "INSERT INTO host_enrolments(host_id, rev, content_json, content_sha256,
             clock_offset_ms, first_observed_at, last_observed_at, settings_sha256)
         SELECT ?1, max(rev) + 1, ?2, ?3, ?4, ?5, ?5, ?6 FROM host_enrolments
         WHERE host_id = ?1",
        params![
            host_id,
            e.revision_content(),
            e.content_sha256(),
            e.capability.clock_offset_ms,
            at,
            latest.settings_sha256
        ],
    )?;
    if marked {
        let rev: i64 = tx.query_row(
            "SELECT max(rev) FROM host_enrolments WHERE host_id = ?1",
            [host_id],
            |r| r.get(0),
        )?;
        unobserved_in(tx, host_id, rev)?;
    }
    Ok(())
}

/// Records that revision `rev` of `host_id`'s enrolment observed nothing
/// of the host (review P421 finding 7).
fn unobserved_in(tx: &rusqlite::Connection, host_id: &str, rev: i64) -> Result<(), StoreError> {
    tx.execute(
        "INSERT OR IGNORE INTO host_enrolment_unobserved (host_id, rev) VALUES (?1, ?2)",
        params![host_id, rev],
    )?;
    Ok(())
}

/// Every catalog revision's hosts, in revision order; `None` for one this
/// build cannot read.
pub(crate) fn host_catalogs(
    tx: &rusqlite::Connection,
) -> Result<Vec<Option<ud_core::catalog::Catalog>>, StoreError> {
    let mut st = tx.prepare("SELECT sources FROM catalog_revs ORDER BY rev")?;
    let sources: Vec<String> = st.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
    let reg = ud_core::templates::ProbeRegistry::builtin();
    Ok(sources
        .iter()
        .map(|s| {
            let src: ud_core::catalog::CatalogSources = serde_json::from_str(s).ok()?;
            let hosts = ud_core::catalog::CatalogSources {
                hosts: src.hosts,
                records: Vec::new(),
            };
            ud_core::catalog::Catalog::from_sources(&hosts, &reg).ok()
        })
        .collect())
}

/// What a host's card history proves (DESIGN 2.1 item 13), read in
/// revision order from the card's first revision, without timestamps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardHistory {
    /// The same transport in every revision since the card first appeared.
    Unchanged,
    /// Another transport in some revision.
    Moved,
    /// The card left the catalog and came back.
    Reappeared,
    /// No card for the host in the current catalog.
    Removed,
    /// A revision this build cannot read; it proves nothing.
    Unreadable,
    /// Another machine's host key at the same destination (migration 63,
    /// review P416).
    Replaced,
}

impl CardHistory {
    /// The history's fixed word.
    pub fn as_str(self) -> &'static str {
        match self {
            CardHistory::Unchanged => "unchanged",
            CardHistory::Moved => "moved",
            CardHistory::Reappeared => "reappeared",
            CardHistory::Removed => "removed",
            CardHistory::Unreadable => "unreadable",
            CardHistory::Replaced => "replaced",
        }
    }
}

/// `host`'s card history in `catalogs`; the first fault found in revision
/// order names it.
pub(crate) fn card_history(
    catalogs: &[Option<ud_core::catalog::Catalog>],
    host: &str,
) -> CardHistory {
    let current = match catalogs.last() {
        None => return CardHistory::Removed,
        Some(None) => return CardHistory::Unreadable,
        Some(Some(c)) => c,
    };
    let Some(now) = current.host(host).map(|h| &h.transport) else {
        return CardHistory::Removed;
    };
    let mut seen = false;
    for c in catalogs {
        let Some(c) = c else {
            return CardHistory::Unreadable;
        };
        match c.host(host) {
            Some(h) if &h.transport == now => seen = true,
            Some(_) => return CardHistory::Moved,
            None if seen => return CardHistory::Reappeared,
            None => {}
        }
    }
    CardHistory::Unchanged
}

/// What `host_id`'s enrolment history proves about its machine (migration
/// 63, review P416): [`CardHistory::Replaced`] when its revisions at the
/// destination its card in `current` has, with its trusted and recorded
/// host keys, name more than one host key; [`CardHistory::Unreadable`]
/// when a revision of it cannot be read with this build's parser;
/// [`CardHistory::Removed`] when `current` has no card for it.
pub(crate) fn machine_history(
    conn: &rusqlite::Connection,
    current: Option<&ud_core::catalog::Catalog>,
    host_id: &str,
) -> Result<CardHistory, StoreError> {
    let Some(card) = current.and_then(|c| c.host(host_id)) else {
        return Ok(CardHistory::Removed);
    };
    let here = ud_core::enrolment::Destination::of(card);
    let rows: Vec<Row> = conn
        .prepare(&format!("SELECT {COLUMNS} WHERE host_id = ?1 ORDER BY rev"))?
        .query_map([host_id], row)?
        .collect::<Result<_, _>>()?;
    let mut keys = std::collections::BTreeSet::new();
    for r in rows {
        let Ok(e) = stored(r) else {
            return Ok(CardHistory::Unreadable);
        };
        if e.enrolment.destination == here {
            keys.extend(e.enrolment.host_key);
        }
    }
    let trusted: Option<String> = conn
        .query_row(
            "SELECT fingerprint FROM host_keys WHERE host_id = ?1",
            [host_id],
            |r| r.get(0),
        )
        .optional()?;
    let recorded: Option<String> = conn
        .query_row(
            "SELECT host_key FROM host_machines WHERE host_id = ?1",
            [host_id],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    keys.extend(trusted);
    keys.extend(recorded);
    Ok(if keys.len() > 1 {
        CardHistory::Replaced
    } else {
        CardHistory::Unchanged
    })
}

/// Whether `host`'s card has the same transport in every catalog revision
/// from its first, read in revision order.
pub(crate) fn transport_unchanged(
    catalogs: &[Option<ud_core::catalog::Catalog>],
    host: &str,
) -> bool {
    card_history(catalogs, host) == CardHistory::Unchanged
}
