//! Checker runs, attempts and *Not tracked* items (DESIGN 14.2; PLAN Task
//! 25).
//!
//! A run is claimed before acquisition ([`Store::claim_card_check`]): for
//! the assistant that is where the item's attempts in its discovery
//! session are counted, in one immediate transaction, so concurrent calls
//! cannot both take the last one. It is finished once, with its stored
//! input and result. A pass saves a catalog revision by the checker in the
//! same transaction; the assistant's third failed run for an item in a
//! session marks it *Not tracked* and keeps its draft.

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, Transaction, params};
use ud_core::catalog::{Catalog, CatalogSources};
use ud_core::checker::{Author, CheckResult, Verdict};
use ud_core::templates::ProbeRegistry;

use crate::revisions::{current_rev, load_sources, save_catalog_tx};
use crate::{Actor, Store, StoreError, parse_ts, ts};

/// Checker runs per item per discovery session (DESIGN 14.2, a designer's
/// call).
pub const MAX_ATTEMPTS: i64 = 3;

/// Scheduled re-checks kept per record (**designer's call**).
pub const SCHEDULED_KEPT: i64 = 5;

/// A claimed run blocks another claim of its item in its session for this
/// long. One older and never finished (the desk stopped mid-run) is marked
/// abandoned when the item's next run is claimed: it can no longer be
/// finished, and it counts as an attempt (**designer's call**; reviews
/// P132-C5, P133-C4).
pub const RUNNING_WINDOW_MINUTES: i64 = 30;

/// What a run is claimed for.
#[derive(Debug, Clone, Copy)]
pub struct Claim<'a> {
    pub host_id: &'a str,
    pub record_id: &'a str,
    pub item_key: &'a str,
    /// [`ud_core::checker::card_sha256`] of the card checked.
    pub card_sha256: &'a str,
    /// The card checked, kept as the draft if the run is abandoned.
    pub card: &'a str,
    /// The host's enrolment revision the run checks under (review
    /// P133-C5); `None` for a host without one.
    pub enrolment_rev: Option<i64>,
    /// [`ud_core::enrolment::settings_sha256`] of the host card the run
    /// checks under (review P134-C4).
    pub settings_sha256: &'a str,
    pub origin: CardCheckOrigin,
    pub authored_by: Author,
}

/// Why a run is happening.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardCheckOrigin {
    /// `ud_record_suggest`, in this discovery session.
    Assistant { session: i64 },
    /// A card the owner added or edited by hand: no attempt limit.
    Owner,
    /// The scheduled re-check of an accepted card.
    Scheduled,
}

impl CardCheckOrigin {
    fn as_str(self) -> &'static str {
        match self {
            CardCheckOrigin::Assistant { .. } => "assistant",
            CardCheckOrigin::Owner => "owner",
            CardCheckOrigin::Scheduled => "scheduled",
        }
    }

    fn session(self) -> Option<i64> {
        match self {
            CardCheckOrigin::Assistant { session } => Some(session),
            _ => None,
        }
    }
}

/// Why a run was not claimed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimRefusal {
    /// The item is *Not tracked* in this session.
    NotTracked { reason: String },
    /// The item has had its attempts in this session (failed or abandoned
    /// runs).
    AttemptsUsed,
    /// A run of this item in this session is still running.
    Running,
    /// The host's transport or trust settings changed since it was
    /// enrolled (review P134-C4): enrol it again.
    HostSettingsChanged,
}

/// What a host whose settings changed since enrolment is told.
pub const HOST_SETTINGS_CHANGED: &str =
    "Enrol this host again; its settings changed since enrolment.";

/// What finishing a run did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinishOutcome {
    /// The catalog revision a passing card became.
    pub catalog_rev: Option<i64>,
    /// The item is now *Not tracked* in its session.
    pub not_tracked: bool,
    /// The item's attempts in its session so far: failed and abandoned runs
    /// (assistant runs only).
    pub attempts: i64,
}

/// One stored run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredCardCheck {
    pub id: i64,
    pub host_id: String,
    pub record_id: String,
    pub item_key: String,
    pub origin: String,
    pub session_id: Option<i64>,
    pub authored_by: String,
    pub state: String,
    pub step: Option<i64>,
    pub class: Option<String>,
    pub reason: Option<String>,
    pub checker_version: String,
    pub input_json: Option<String>,
    pub result_json: Option<String>,
    pub catalog_rev: Option<i64>,
    pub created_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub card_sha256: Option<String>,
    pub enrolment_rev: Option<i64>,
    pub abandoned: bool,
    pub settings_sha256: Option<String>,
    /// The installed and upstream observations the run recorded (PLAN Task
    /// 27b): a run that saved its card, or a scheduled re-check.
    pub installed_obs: Option<i64>,
    pub upstream_obs: Option<i64>,
}

impl StoredCardCheck {
    /// The stored result.
    pub fn result(&self) -> Option<CheckResult> {
        serde_json::from_str(self.result_json.as_deref()?).ok()
    }
}

/// An item whose attempts in a session ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotTracked {
    pub session_id: i64,
    pub item_key: String,
    pub host_id: String,
    pub record_id: String,
    pub check_id: i64,
    pub reason: String,
    pub draft: String,
    pub at: DateTime<Utc>,
}

const COLS: &str = "id, host_id, record_id, item_key, origin, session_id, authored_by, state, \
                    step, class, reason, checker_version, input_json, result_json, catalog_rev, \
                    created_at, finished_at, card_sha256, enrolment_rev, abandoned_at, \
                    settings_sha256, installed_obs, upstream_obs";

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<(StoredCardCheck, String, Option<String>)> {
    Ok((
        StoredCardCheck {
            id: r.get(0)?,
            host_id: r.get(1)?,
            record_id: r.get(2)?,
            item_key: r.get(3)?,
            origin: r.get(4)?,
            session_id: r.get(5)?,
            authored_by: r.get(6)?,
            state: r.get(7)?,
            step: r.get(8)?,
            class: r.get(9)?,
            reason: r.get(10)?,
            checker_version: r.get(11)?,
            input_json: r.get(12)?,
            result_json: r.get(13)?,
            catalog_rev: r.get(14)?,
            created_at: DateTime::UNIX_EPOCH,
            finished_at: None,
            card_sha256: r.get(17)?,
            enrolment_rev: r.get(18)?,
            abandoned: r.get::<_, Option<String>>(19)?.is_some(),
            settings_sha256: r.get(20)?,
            installed_obs: r.get(21)?,
            upstream_obs: r.get(22)?,
        },
        r.get(15)?,
        r.get(16)?,
    ))
}

fn stored(
    (mut c, created, finished): (StoredCardCheck, String, Option<String>),
) -> Result<StoredCardCheck, StoreError> {
    c.created_at = parse_ts(&created)?;
    c.finished_at = finished.as_deref().map(parse_ts).transpose()?;
    Ok(c)
}

/// The item's attempts in the session: completed failed runs and
/// abandoned ones.
/// The failed or abandoned runs of an item in a session: those with its
/// identity key, and those with its record id, so a card that changes its
/// identity (an `install_root`, say) under the same name keeps the item's
/// count (owner decision 53; audit A-H2).
fn failures(
    tx: &Transaction<'_>,
    session: i64,
    item_key: &str,
    record_id: &str,
) -> Result<i64, StoreError> {
    Ok(tx.query_row(
        "SELECT COUNT(*) FROM card_checks
         WHERE session_id = ?1 AND (item_key = ?2 OR record_id = ?3)
           AND (state = 'failed' OR abandoned_at IS NOT NULL)",
        params![session, item_key, record_id],
        |r| r.get(0),
    )?)
}

fn passed(
    tx: &Transaction<'_>,
    session: i64,
    item_key: &str,
    record_id: &str,
) -> Result<bool, StoreError> {
    Ok(tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM card_checks
                        WHERE session_id = ?1 AND (item_key = ?2 OR record_id = ?3)
                          AND state IN ('accepted', 'monitor_only'))",
        params![session, item_key, record_id],
        |r| r.get(0),
    )?)
}

/// Marks the item *Not tracked* in the session from run `check_id`, unless
/// it is already; returns whether it is now.
fn mark_not_tracked(
    tx: &Transaction<'_>,
    session: i64,
    claim: &StoredCardCheck,
    check_id: i64,
    reason: &str,
    draft: &str,
    at: DateTime<Utc>,
) -> Result<bool, StoreError> {
    tx.execute(
        "INSERT OR IGNORE INTO card_not_tracked(session_id, item_key, host_id, record_id,
                                                check_id, reason, draft, at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            session,
            claim.item_key,
            claim.host_id,
            claim.record_id,
            check_id,
            reason,
            draft,
            ts(at)
        ],
    )?;
    Ok(tx
        .query_row(
            "SELECT 1 FROM card_not_tracked WHERE session_id = ?1 AND item_key = ?2",
            params![session, claim.item_key],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// What to do with the catalog when a run passes.
pub enum OnPass<'a> {
    /// Nothing (a scheduled re-check, or a run that only reports).
    Nothing,
    /// Add `record` (a record document) to the current catalog. It may not
    /// replace a record, nor describe an item the host already has.
    Add { record: &'a str },
    /// Save `catalog` if `expected_rev` is still current (the owner's
    /// edit, whose catalog the caller built and checked).
    Save {
        catalog: &'a Catalog,
        expected_rev: i64,
    },
}

impl Store {
    /// Claims a checker run and returns its id. For an assistant run, in
    /// one immediate transaction: runs of the item in the session claimed
    /// more than [`RUNNING_WINDOW_MINUTES`] ago and never finished are
    /// marked abandoned (durably, whatever the answer); the claim is refused
    /// while another run is running, when the item is *Not tracked*, or when
    /// it has had [`MAX_ATTEMPTS`] attempts (failed or abandoned runs). An
    /// item whose last attempt is an abandoned run, with no pass, is marked
    /// *Not tracked* with that run's card.
    pub fn claim_card_check(
        &self,
        c: &Claim<'_>,
        at: DateTime<Utc>,
    ) -> Result<Result<i64, ClaimRefusal>, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if let Some(session) = c.origin.session() {
            let cutoff = ts(at - chrono::Duration::minutes(RUNNING_WINDOW_MINUTES));
            tx.execute(
                "UPDATE card_checks SET abandoned_at = ?4
                 WHERE session_id = ?1 AND (item_key = ?2 OR record_id = ?5)
                   AND state = 'running'
                   AND abandoned_at IS NULL AND created_at <= ?3",
                params![session, c.item_key, cutoff, ts(at), c.record_id],
            )?;
            let refusal = claim_refusal(&tx, session, c, at)?;
            if let Some(r) = refusal {
                tx.commit()?;
                return Ok(Err(r));
            }
        }
        tx.execute(
            "INSERT INTO card_checks(host_id, record_id, item_key, origin, session_id, authored_by,
                                     state, checker_version, created_at, card_sha256, card,
                                     enrolment_rev, settings_sha256)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'running', ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                c.host_id,
                c.record_id,
                c.item_key,
                c.origin.as_str(),
                c.origin.session(),
                c.authored_by.as_str(),
                ud_core::checker::CHECKER_VERSION,
                ts(at),
                c.card_sha256,
                c.card,
                c.enrolment_rev,
                c.settings_sha256
            ],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(Ok(id))
    }

    /// Finishes run `id` with its stored input and result, in one
    /// transaction: on a pass (accepted or monitor only) `on_pass` saves a
    /// catalog revision by the checker; on the assistant's last failed
    /// attempt with no pass in the session, the item is marked *Not
    /// tracked* with `draft`. If the catalog cannot be saved (it changed,
    /// or the record would replace one), nothing is written and the run
    /// stays claimed.
    pub fn finish_card_check(
        &self,
        id: i64,
        input_json: &str,
        result: &CheckResult,
        on_pass: OnPass<'_>,
        draft: &str,
        at: DateTime<Utc>,
    ) -> Result<FinishOutcome, StoreError> {
        self.run_catalog_write_hook();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let out = finish_in(&tx, id, input_json, result, on_pass, draft, at)?;
        tx.commit()?;
        Ok(out)
    }

    /// Review P325-C5: a scheduled re-check that ran as read `read_id`
    /// under its host's lock ends the read and, in the same transaction,
    /// is finished only if the read is published (its epoch unchanged,
    /// no exclusive holder), and abandoned otherwise, so nothing that took
    /// the lock meanwhile is overwritten by older evidence.
    #[allow(clippy::too_many_arguments)]
    pub fn finish_card_check_read(
        &self,
        read_id: &str,
        id: i64,
        input_json: &str,
        result: &CheckResult,
        on_pass: OnPass<'_>,
        draft: &str,
        at: DateTime<Utc>,
    ) -> Result<(crate::ReadEnd, Option<FinishOutcome>), StoreError> {
        self.run_catalog_write_hook();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let end = crate::host_lock::end_read_in(&tx, read_id)?;
        let out = match end {
            crate::ReadEnd::Published => {
                Some(finish_in(&tx, id, input_json, result, on_pass, draft, at)?)
            }
            crate::ReadEnd::Overlapped => {
                abandon_in(&tx, id, at)?;
                None
            }
        };
        tx.commit()?;
        Ok((end, out))
    }

    /// Whether the installed value of observation `seq` may be shown, on a
    /// page or to Pi (review P246-C2): not when an assistant card's run
    /// recorded it under a checker before the provenance rule
    /// ([`ud_core::checker::installed_shown`]). An observation no checker
    /// run recorded is shown as before.
    ///
    /// Review P250-C1: decided from the provenance kept with the
    /// observation, never from the run's row, which retention may remove.
    /// A checker run's observation without it (its run was removed before
    /// it was kept) is not shown; the version-1 engine's are, as before.
    pub fn installed_shown(&self, seq: i64) -> Result<bool, StoreError> {
        let conn = self.conn();
        let kept: Option<(String, String)> = conn
            .query_row(
                "SELECT authored_by, checker_version FROM observation_provenance WHERE seq = ?1",
                [seq],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((a, v)) = kept {
            return Ok(ud_core::checker::installed_shown(&a, &v));
        }
        let origin: Option<String> = conn
            .query_row(
                "SELECT origin FROM observations WHERE seq = ?1",
                [seq],
                |r| r.get(0),
            )
            .optional()?;
        Ok(origin.as_deref() != Some(ud_core::evidence::CheckOrigin::CardCheck.as_str()))
    }

    /// Whether what check `id` stored (its reason, its *Not tracked*
    /// reason) may be shown, on a page or to Pi (review P248-C2).
    pub fn check_shown(&self, id: i64) -> Result<bool, StoreError> {
        check_shown_in(&self.conn(), id)
    }

    /// A scheduled re-check that an exclusive host operation overlapped
    /// (PLAN Task 33 Batch 2; DESIGN 15.2.5): marked abandoned while still
    /// running, so it saves nothing and the row keeps its answer.
    pub fn abandon_card_check(&self, id: i64, at: DateTime<Utc>) -> Result<(), StoreError> {
        abandon_in(&self.conn(), id, at)
    }

    /// One run.
    pub fn card_check(&self, id: i64) -> Result<Option<StoredCardCheck>, StoreError> {
        let r = self
            .conn()
            .query_row(
                &format!("SELECT {COLS} FROM card_checks WHERE id = ?1"),
                [id],
                row,
            )
            .optional()?;
        r.map(stored).transpose()
    }

    /// The newest finished run of a record, of any origin: what its row
    /// shows (DESIGN 14.2 *Re-checking*).
    pub fn latest_card_check(
        &self,
        record_id: &str,
    ) -> Result<Option<StoredCardCheck>, StoreError> {
        let r = self
            .conn()
            .query_row(
                &format!(
                    "SELECT {COLS} FROM card_checks WHERE record_id = ?1 AND state <> 'running'
                     ORDER BY id DESC LIMIT 1"
                ),
                [record_id],
                row,
            )
            .optional()?;
        r.map(stored).transpose()
    }

    /// The records a discovery session's assistant cards were accepted as,
    /// updatable or monitor only, in the order first accepted.
    pub fn records_kept_in_session(&self, session: i64) -> Result<Vec<String>, StoreError> {
        let conn = self.conn();
        let mut q = conn.prepare(
            "SELECT record_id FROM card_checks
             WHERE session_id = ?1 AND state IN ('accepted', 'monitor_only')
             GROUP BY record_id ORDER BY min(id)",
        )?;
        let rows = q.query_map([session], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// What a record's row shows (reviews P132-C6, P133-C5): the newest
    /// finished run that checked exactly this card (`card_sha256`, its
    /// canonical form) under the host's current enrolment revision and
    /// settings (review P134-C4), and
    /// either saved it to the catalog or is a scheduled re-check of it. A
    /// rejected or unsaved edit, or a run under other host settings, is
    /// never the answer.
    pub fn card_answer(
        &self,
        record_id: &str,
        card_sha256: &str,
        enrolment_rev: Option<i64>,
        settings_sha256: &str,
    ) -> Result<Option<StoredCardCheck>, StoreError> {
        card_answer_in(
            &self.conn(),
            record_id,
            card_sha256,
            enrolment_rev,
            settings_sha256,
        )
    }

    /// [`Store::card_answer`], with the observations the run recorded that
    /// are still current (made after any adoption of the state directory):
    /// what a version-2 card's row shows and its Update form names (PLAN
    /// Task 27b).
    pub fn card_answer_with_observations(
        &self,
        record_id: &str,
        card_sha256: &str,
        enrolment_rev: Option<i64>,
        settings_sha256: &str,
    ) -> Result<Option<AnswerWithObservations>, StoreError> {
        let conn = self.conn();
        let Some(run) = card_answer_in(
            &conn,
            record_id,
            card_sha256,
            enrolment_rev,
            settings_sha256,
        )?
        else {
            return Ok(None);
        };
        Ok(Some(with_observations(&conn, run)?))
    }

    /// Whether this card was answered under some enrolment revision, for a
    /// row that says it was not checked under the current one.
    pub fn card_answered_elsewhere(
        &self,
        record_id: &str,
        card_sha256: &str,
    ) -> Result<bool, StoreError> {
        Ok(self.conn().query_row(
            "SELECT EXISTS (SELECT 1 FROM card_checks
                            WHERE record_id = ?1 AND card_sha256 = ?2 AND state <> 'running'
                              AND (catalog_rev IS NOT NULL OR origin = 'scheduled'))",
            params![record_id, card_sha256],
            |r| r.get(0),
        )?)
    }

    /// The items marked *Not tracked*, newest first, on `host` or on every
    /// host.
    pub fn not_tracked(&self, host: Option<&str>) -> Result<Vec<NotTracked>, StoreError> {
        let conn = self.conn();
        let mut q = conn.prepare(
            "SELECT session_id, item_key, host_id, record_id, check_id, reason, draft, at
             FROM card_not_tracked WHERE ?1 IS NULL OR host_id = ?1 ORDER BY at DESC, check_id DESC",
        )?;
        let rows = q.query_map([host], |r| {
            Ok((
                NotTracked {
                    session_id: r.get(0)?,
                    item_key: r.get(1)?,
                    host_id: r.get(2)?,
                    record_id: r.get(3)?,
                    check_id: r.get(4)?,
                    reason: r.get(5)?,
                    draft: r.get(6)?,
                    at: DateTime::UNIX_EPOCH,
                },
                r.get::<_, String>(7)?,
            ))
        })?;
        let mut out = Vec::new();
        for r in rows {
            let (mut n, at) = r?;
            n.at = parse_ts(&at)?;
            out.push(n);
        }
        Ok(out)
    }

    /// Who saved catalog revision `rev`: `owner`, `system` or `checker`.
    pub fn catalog_actor(&self, rev: i64) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn()
            .query_row(
                "SELECT actor FROM catalog_revs WHERE rev = ?1",
                [rev],
                |r| r.get(0),
            )
            .optional()?)
    }
}

/// Why an assistant claim is refused, if it is; marks *Not tracked* when
/// the attempts ran out on an abandoned run.
fn claim_refusal(
    tx: &Transaction<'_>,
    session: i64,
    c: &Claim<'_>,
    at: DateTime<Utc>,
) -> Result<Option<ClaimRefusal>, StoreError> {
    let marked: Option<(String, i64)> = tx
        .query_row(
            "SELECT reason, check_id FROM card_not_tracked
             WHERE session_id = ?1 AND (item_key = ?2 OR record_id = ?3)
             ORDER BY at, check_id LIMIT 1",
            params![session, c.item_key, c.record_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((reason, check)) = marked {
        // Review P248-C2: as its originating check allows it shown.
        let shown = check_shown_in(tx, check)?;
        return Ok(Some(ClaimRefusal::NotTracked {
            reason: ud_core::checker::shown_or_masked(shown, reason),
        }));
    }
    let running: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM card_checks
                        WHERE session_id = ?1 AND (item_key = ?2 OR record_id = ?3)
                          AND state = 'running' AND abandoned_at IS NULL)",
        params![session, c.item_key, c.record_id],
        |r| r.get(0),
    )?;
    if running {
        return Ok(Some(ClaimRefusal::Running));
    }
    if failures(tx, session, c.item_key, c.record_id)? < MAX_ATTEMPTS {
        return Ok(None);
    }
    if passed(tx, session, c.item_key, c.record_id)? {
        return Ok(Some(ClaimRefusal::AttemptsUsed));
    }
    // The attempts ran out: mark it from the newest attempt, keeping its
    // card as the draft.
    let last = tx
        .query_row(
            &format!(
                "SELECT {COLS} FROM card_checks
                 WHERE session_id = ?1 AND (item_key = ?2 OR record_id = ?3)
                   AND (state = 'failed' OR abandoned_at IS NOT NULL)
                 ORDER BY id DESC LIMIT 1"
            ),
            params![session, c.item_key, c.record_id],
            row,
        )
        .optional()?;
    let Some((last, _, _)) = last else {
        return Ok(Some(ClaimRefusal::AttemptsUsed));
    };
    let card: Option<String> = tx.query_row(
        "SELECT card FROM card_checks WHERE id = ?1",
        [last.id],
        |r| r.get(0),
    )?;
    let reason = if last.abandoned {
        "the checker run was interrupted and never finished".to_owned()
    } else {
        last.reason.clone().unwrap_or_default()
    };
    mark_not_tracked(
        tx,
        session,
        &last,
        last.id,
        &reason,
        card.as_deref().unwrap_or_default(),
        at,
    )?;
    let shown = ud_core::checker::installed_shown(&last.authored_by, &last.checker_version);
    Ok(Some(ClaimRefusal::NotTracked {
        reason: ud_core::checker::shown_or_masked(shown, reason),
    }))
}

/// Whether what check `id` stored may be shown (review P248-C2): by its
/// author and checker version; a check that is not there, shown.
pub(crate) fn check_shown_in(conn: &rusqlite::Connection, id: i64) -> Result<bool, StoreError> {
    let run: Option<(String, String)> = conn
        .query_row(
            "SELECT authored_by, checker_version FROM card_checks WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    // A check that is not there is not shown (review P250-C1's
    // conservative side).
    Ok(run.is_some_and(|(a, v)| ud_core::checker::installed_shown(&a, &v)))
}

/// Adds the assistant's accepted card to the current catalog in `tx`. A
/// card never replaces a record, and an item the host already has (the
/// same host and `update` identity) is not added twice.
fn add_record(
    tx: &Transaction<'_>,
    claim: &StoredCardCheck,
    record: &str,
) -> Result<i64, StoreError> {
    let reg = ProbeRegistry::builtin();
    let current = current_rev(tx)?;
    let mut sources = match load_sources(tx, current)? {
        Some((_, cat)) => cat.to_sources(),
        None => {
            return Err(StoreError::NoCatalog);
        }
    };
    let new =
        Catalog::parse_record(record, &reg).map_err(|e| StoreError::Invalid(e.to_string()))?;
    let cat =
        Catalog::from_sources(&sources, &reg).map_err(|e| StoreError::Corrupt(e.to_string()))?;
    if cat.record(&new.id).is_some() {
        return Err(StoreError::Invalid(format!(
            "a record {:?} already exists; the owner edits it",
            new.id
        )));
    }
    if let Some(m) = &new.machine {
        let key = m.identity(&new.host).key();
        if let Some(other) = cat.records().iter().find(|r| {
            r.host == new.host
                && r.machine
                    .as_ref()
                    .is_some_and(|om| om.identity(&r.host).key() == key)
        }) {
            return Err(StoreError::Invalid(format!(
                "this item is already tracked as record {:?}",
                other.id
            )));
        }
        if key != claim.item_key {
            return Err(StoreError::Invalid(
                "the card names another item than the one claimed".into(),
            ));
        }
    }
    sources.records.push(record.to_owned());
    let next = Catalog::from_sources(
        &CatalogSources {
            hosts: sources.hosts.clone(),
            records: sources.records,
        },
        &reg,
    )
    .map_err(|e| StoreError::Invalid(e.to_string()))?;
    save_catalog_tx(tx, &next, Actor::Checker, current)
}

/// A run and the observations it recorded that are still current.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnswerWithObservations {
    pub run: StoredCardCheck,
    pub installed: Option<ud_core::evidence::Observation>,
    pub upstream: Option<ud_core::evidence::Observation>,
}

pub(crate) fn with_observations(
    conn: &rusqlite::Connection,
    run: StoredCardCheck,
) -> Result<AnswerWithObservations, StoreError> {
    let get = |seq: Option<i64>| -> Result<_, StoreError> {
        match seq {
            Some(s) => crate::observations::current_by_seq(conn, s),
            None => Ok(None),
        }
    };
    Ok(AnswerWithObservations {
        installed: get(run.installed_obs)?,
        upstream: get(run.upstream_obs)?,
        run,
    })
}

/// [`Store::card_answer`] on a given connection or transaction.
pub(crate) fn card_answer_in(
    conn: &rusqlite::Connection,
    record_id: &str,
    card_sha256: &str,
    enrolment_rev: Option<i64>,
    settings_sha256: &str,
) -> Result<Option<StoredCardCheck>, StoreError> {
    let r = conn
        .query_row(
            &format!(
                "SELECT {COLS} FROM card_checks
                 WHERE record_id = ?1 AND card_sha256 = ?2 AND state <> 'running'
                   AND enrolment_rev IS ?3 AND settings_sha256 = ?4
                   AND (catalog_rev IS NOT NULL OR origin = 'scheduled')
                 ORDER BY id DESC LIMIT 1"
            ),
            params![record_id, card_sha256, enrolment_rev, settings_sha256],
            row,
        )
        .optional()?;
    let Some(r) = r else {
        return Ok(None);
    };
    // Review P244-C5: the answer holds only under the host's denylist as
    // it is now. The run's stored input carries the owner's patterns it
    // was checked under (an input that does not parse, none); a run under
    // other patterns is no answer until the card is checked again.
    let then =
        r.0.input_json
            .as_deref()
            .and_then(|j| serde_json::from_str::<serde_json::Value>(j).ok())
            .and_then(|v| v.get("denylist").cloned())
            .and_then(|d| serde_json::from_value::<Vec<String>>(d).ok())
            .unwrap_or_default();
    let now = crate::discovery::owner_denylist_in(conn, &r.0.host_id)?;
    if ud_core::denylist::effective_sha256(&then) != ud_core::denylist::effective_sha256(&now) {
        return Ok(None);
    }
    stored(r).map(Some)
}

/// `input_json` without any reading (installed or upstream) that lacks its
/// acquisition source (reviews P304, P305), and whether it held one.
/// Anything that is not a JSON object with such a reading is kept as it
/// is.
fn drop_sourceless_readings(input_json: &str) -> (String, bool) {
    let Ok(mut v) = serde_json::from_str::<serde_json::Value>(input_json) else {
        return (input_json.to_owned(), false);
    };
    let mut dropped = false;
    if let Some(ev) = v
        .pointer_mut("/evidence")
        .and_then(serde_json::Value::as_object_mut)
    {
        for axis in ["installed", "upstream"] {
            let sourceless = ev.get(axis).is_some_and(|r| {
                r.is_object() && r.get("source").is_none_or(serde_json::Value::is_null)
            });
            if sourceless {
                ev.remove(axis);
                dropped = true;
            }
        }
    }
    if dropped {
        (v.to_string(), true)
    } else {
        (input_json.to_owned(), false)
    }
}

/// Records a finishing run's installed and upstream reads as observations
/// (PLAN Task 27b). Nothing is recorded when the stored input does not
/// parse, its card is not the claimed record's version-2 card, or no scope
/// is saved.
fn record_observations(
    tx: &Transaction<'_>,
    claim: &StoredCardCheck,
    input_json: &str,
    claimed_at: DateTime<Utc>,
    at: DateTime<Utc>,
) -> Result<(Option<i64>, Option<i64>), StoreError> {
    use ud_core::evidence::Axis;
    let Ok(input) = serde_json::from_str::<ud_core::checker::CheckInput>(input_json) else {
        return Ok((None, None));
    };
    let Ok(card) = Catalog::parse_record(&input.card, &ProbeRegistry::builtin()) else {
        return Ok((None, None));
    };
    let Some(m) = card.machine.as_ref().filter(|_| card.id == claim.record_id) else {
        return Ok((None, None));
    };
    let obs = ud_core::update_row::observations_of(&claim.record_id, m, &input.evidence, at);
    // Reviews P304 and P305-C1: every observation is stored with the source
    // of the reader that performed it, carried by the reading itself, for
    // every axis.
    let mut sourced = Vec::new();
    for o in &obs {
        let source = match o.axis {
            Axis::Installed => input.evidence.installed.as_ref().map(|r| r.source),
            Axis::Upstream => input.evidence.upstream.as_ref().map(|r| r.source),
            Axis::Notes => None,
        };
        // `observations_of` makes an observation only from a reading, so
        // each has one; a reading never stands without its source.
        let Some(source) = source else {
            return Err(StoreError::Invalid(
                "an observation without the reading it came from".into(),
            ));
        };
        sourced.push((o.clone(), source));
    }
    let Some(seqs) =
        crate::observations::append_card_check(tx, &claim.record_id, claimed_at, at, &sourced)?
    else {
        return Ok((None, None));
    };
    // Review P250-C1: who wrote the card and the run's checker version,
    // kept with each observation, which outlives the run's row.
    for seq in &seqs {
        tx.execute(
            "INSERT INTO observation_provenance(seq, authored_by, checker_version)
             VALUES (?1, ?2, ?3)",
            params![seq, claim.authored_by, claim.checker_version],
        )?;
    }
    let pick = |axis: Axis| {
        obs.iter()
            .zip(&seqs)
            .find(|(o, _)| o.axis == axis)
            .map(|(_, s)| *s)
    };
    Ok((pick(Axis::Installed), pick(Axis::Upstream)))
}

#[allow(clippy::too_many_arguments)]
fn finish_in(
    tx: &rusqlite::Transaction<'_>,
    id: i64,
    input_json: &str,
    result: &CheckResult,
    on_pass: OnPass<'_>,
    draft: &str,
    at: DateTime<Utc>,
) -> Result<FinishOutcome, StoreError> {
    let (claim, claimed_at, _) = tx
        .query_row(
            &format!("SELECT {COLS} FROM card_checks WHERE id = ?1"),
            [id],
            row,
        )
        .optional()?
        .ok_or_else(|| StoreError::Invalid(format!("no checker run {id}")))?;
    if claim.state != "running" {
        return Err(StoreError::Invalid(format!(
            "checker run {id} is already finished"
        )));
    }
    // An abandoned run was superseded: it saves nothing and changes no
    // answer (review P133-C4).
    if claim.abandoned {
        return Err(StoreError::Invalid(format!(
            "checker run {id} was abandoned and superseded; its result is not recorded"
        )));
    }
    // Reviews P304 and P305: a reading (installed or upstream) without
    // its acquisition source (an input from outside the desk's
    // acquisition) is dropped, and the check is recorded as refused with
    // the reason: the owner's check result is always saved.
    let (input_json, sourceless) = drop_sourceless_readings(input_json);
    let refused;
    let result = if sourceless {
        refused = CheckResult {
            checker_version: result.checker_version.clone(),
            verdict: Verdict::Failed {
                step: 5,
                class: ud_core::checker::class::READING_SOURCE_UNKNOWN.into(),
                reason: "a reading does not say where it was acquired, so it was dropped; \
                         check the card again"
                    .into(),
            },
            steps: result.steps.clone(),
        };
        &refused
    } else {
        result
    };
    let input_json = input_json.as_str();
    let result_json =
        serde_json::to_string(result).map_err(|e| StoreError::Invalid(e.to_string()))?;
    let (step, class, reason) = match &result.verdict {
        Verdict::Accepted => (None, None, None),
        // Step 7's, or (PLAN Task 33 Batch 3) step 8's.
        Verdict::MonitorOnly { class, reason } => (
            Some(
                result
                    .steps
                    .iter()
                    .find(|s| {
                        matches!(s.outcome, ud_core::checker::StepOutcome::MonitorOnly { .. })
                    })
                    .map_or(7, |s| i64::from(s.step)),
            ),
            Some(class.clone()),
            Some(reason.clone()),
        ),
        Verdict::Failed {
            step,
            class,
            reason,
        } => (
            Some(i64::from(*step)),
            Some(class.clone()),
            Some(reason.clone()),
        ),
    };
    let catalog_rev = if result.verdict.passed() {
        match on_pass {
            OnPass::Nothing => None,
            OnPass::Save {
                catalog,
                expected_rev,
            } => Some(save_catalog_tx(tx, catalog, Actor::Checker, expected_rev)?),
            OnPass::Add { record } => Some(add_record(tx, &claim, record)?),
        }
    } else {
        None
    };
    // Version-2 cards produce observations (PLAN Task 27b): a run that
    // saved its card, and every scheduled re-check, whatever its verdict.
    let (installed_obs, upstream_obs) = if catalog_rev.is_some() || claim.origin == "scheduled" {
        record_observations(tx, &claim, input_json, parse_ts(&claimed_at)?, at)?
    } else {
        (None, None)
    };
    tx.execute(
        "UPDATE card_checks SET state = ?2, step = ?3, class = ?4, reason = ?5,
                input_json = ?6, result_json = ?7, catalog_rev = ?8, finished_at = ?9,
                installed_obs = ?10, upstream_obs = ?11
         WHERE id = ?1",
        params![
            id,
            result.verdict.state(),
            step,
            class,
            reason,
            input_json,
            result_json,
            catalog_rev,
            ts(at),
            installed_obs,
            upstream_obs
        ],
    )?;
    let mut out = FinishOutcome {
        catalog_rev,
        not_tracked: false,
        attempts: 0,
    };
    if let Some(session) = claim.session_id {
        // Decided from completed runs only, so runs that finish in any
        // order count once each (review P132-C5).
        out.attempts = failures(tx, session, &claim.item_key, &claim.record_id)?;
        if !result.verdict.passed()
            && out.attempts >= MAX_ATTEMPTS
            && !passed(tx, session, &claim.item_key, &claim.record_id)?
        {
            out.not_tracked = mark_not_tracked(
                tx,
                session,
                &claim,
                id,
                reason.as_deref().unwrap_or_default(),
                draft,
                at,
            )?;
        }
    }
    if claim.origin == "scheduled" {
        tx.execute(
            "DELETE FROM card_checks WHERE origin = 'scheduled' AND record_id = ?1
               AND state <> 'running'
               AND id NOT IN (SELECT id FROM card_checks
                              WHERE origin = 'scheduled' AND record_id = ?1
                                AND state <> 'running'
                              ORDER BY id DESC LIMIT ?2)",
            params![claim.record_id, SCHEDULED_KEPT],
        )?;
    }
    Ok(out)
}

fn abandon_in(conn: &rusqlite::Connection, id: i64, at: DateTime<Utc>) -> Result<(), StoreError> {
    let n = conn.execute(
        "UPDATE card_checks SET abandoned_at = ?2
         WHERE id = ?1 AND state = 'running' AND abandoned_at IS NULL",
        params![id, ts(at)],
    )?;
    if n != 1 {
        return Err(StoreError::Invalid(format!(
            "checker run {id} is not running"
        )));
    }
    Ok(())
}
