//! Click snapshots (DESIGN 14.1 item 5; PLAN Task 24b), in their own
//! tables: the version-1 batches keep theirs.
//!
//! A snapshot is written once, in one transaction, and never changed: the
//! store has no update or delete for it, and triggers refuse both, refuse
//! a colliding insert (`INSERT OR REPLACE` included) and refuse an item
//! added after the batch's last one. Each item's key must be its card's
//! item identity ([`ud_core::machine::ItemIdentity`]), so only a version-2
//! card has one.
//!
//! [`Store::click_update`] is the click itself (DESIGN 14.1 items 3 and 4;
//! PLAN Task 27b): one transaction that compares what the page showed with
//! the current state and writes the snapshot, idempotent on the click id
//! and what it requested.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, Transaction, params};
use ud_core::catalog::Catalog;
use ud_core::click::{self, ClickItem, ClickSnapshot, ObservedVersion};
use ud_core::clock::Clock;
use ud_core::enrolment::{Destination, WrapperInstall};
use ud_core::status::Freshness;
use ud_core::update_row::Control;

use crate::{Store, StoreError, parse_ts, ts};

/// The result of writing a click's snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClickWrite {
    Written,
    /// The click id already made this batch; nothing was written. A
    /// second submission of the same click returns that batch (14.1 item
    /// 4).
    AlreadyClicked {
        batch_id: String,
    },
}

fn invalid(m: impl Into<String>) -> StoreError {
    StoreError::Invalid(m.into())
}

/// Checks an item against what it names: the enrolment revision (the
/// destination, host key, account and wrapper must be as enrolled), the
/// card in its catalog revision, and the two observations.
fn check_item(
    tx: &Transaction<'_>,
    i: &ClickItem,
    catalogs: &mut BTreeMap<i64, Catalog>,
) -> Result<(), StoreError> {
    let what = |m: &str| invalid(format!("item {:?}: {m}", i.item_id));
    let content: Option<String> = tx
        .query_row(
            "SELECT content_json FROM host_enrolments WHERE host_id = ?1 AND rev = ?2",
            params![i.host_id, i.enrolment_rev],
            |r| r.get(0),
        )
        .optional()?;
    let Some(content) = content else {
        return Err(what("no such enrolment revision"));
    };
    // The observation fields are not compared, so any values do.
    let e = ud_core::enrolment::HostEnrolment::from_revision_content(&content, 0, Utc::now())
        .map_err(|e| StoreError::Corrupt(e.0))?;
    if e.destination != i.destination || e.host_key != i.host_key {
        return Err(what("destination or host key differs from its enrolment"));
    }
    if !e
        .account(&i.account)
        .is_some_and(|a| a.login_key_id == i.login_key_id)
    {
        return Err(what("account or login key is not enrolled"));
    }
    if e.capability.wrapper != i.wrapper {
        return Err(what("wrapper differs from its enrolment"));
    }
    if let Some(sys) = &i.system {
        let v = crate::system::vector_in(tx, sys.selection.vector)?
            .ok_or_else(|| what("no such vector"))?;
        if v.host_id != i.host_id || v.enrolment_rev != i.enrolment_rev {
            return Err(what("the vector is another host's, or another enrolment's"));
        }
        if !sys.selection.valid(&v.vector) {
            return Err(what("the selection is not the vector's whole"));
        }
        if i.record_id != ud_core::system::SYSTEM_RECORD
            || i.item_key != ud_core::system::item_key(&i.host_id)
        {
            return Err(what("not the host's system packages row"));
        }
        return Ok(());
    }
    let cat = match catalogs.entry(i.catalog_rev) {
        std::collections::btree_map::Entry::Occupied(o) => o.into_mut(),
        std::collections::btree_map::Entry::Vacant(v) => {
            let (_, cat) = crate::revisions::load_sources(tx, i.catalog_rev)?
                .ok_or_else(|| what("no such catalog revision"))?;
            v.insert(cat)
        }
    };
    let card = cat
        .record(&i.record_id)
        .ok_or_else(|| what("the record is not in that catalog revision"))?;
    if card.host != i.host_id {
        return Err(what("the record is on another host"));
    }
    if click::card_sha256(card) != i.card_sha256 {
        return Err(what("card_sha256 is not that record's card"));
    }
    // The key is computed from the card, never taken on trust (PLAN Task
    // 27b): a version-1 card has no item identity.
    match &card.machine {
        Some(m) if m.identity(&card.host).key() == i.item_key => {}
        Some(_) => return Err(what("item_key is not the card's item identity")),
        None => return Err(what("a version-1 card cannot be a click snapshot item")),
    }
    // Each observation is the record's on its axis, and carries the version
    // the item copies, read in the same transaction as the write (review
    // P126-C3).
    for (axis, o) in [("installed", &i.installed), ("upstream", &i.upstream)] {
        let row: Option<(String, String, Option<String>)> = tx
            .query_row(
                "SELECT record_id, axis, parsed_version FROM observations WHERE seq = ?1",
                [o.observation],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((record, obs_axis, parsed)) = row else {
            return Err(what(&format!(
                "observation {} is not the record's {axis} observation",
                o.observation
            )));
        };
        if record != i.record_id || obs_axis != axis {
            return Err(what(&format!(
                "observation {} is not the record's {axis} observation",
                o.observation
            )));
        }
        match parsed {
            None => {
                return Err(what(&format!(
                    "{axis} observation {} has no parsed version",
                    o.observation
                )));
            }
            Some(v) if v != o.version => {
                return Err(what(&format!(
                    "{axis} observation {} read {v:?}, not {:?}",
                    o.observation, o.version
                )));
            }
            Some(_) => {}
        }
    }
    Ok(())
}

/// The owner's host setting *user files are on network storage* (owner
/// decision 50); off when never set.
pub(crate) fn on_network_in(
    conn: &rusqlite::Connection,
    host_id: &str,
) -> Result<bool, StoreError> {
    let v: Option<i64> = conn
        .query_row(
            "SELECT on_network FROM host_user_storage WHERE host_id = ?1",
            [host_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(v == Some(1))
}

impl Store {
    /// The owner's host setting *user files are on network storage* (owner
    /// decision 50): off unless the owner turned it on.
    pub fn user_files_on_network(&self, host_id: &str) -> Result<bool, StoreError> {
        on_network_in(&self.conn(), host_id)
    }

    /// Sets it, as the owner's settings route does (behind the session and
    /// the CSRF guard). It changes no click already made: each snapshot
    /// keeps the value its click read.
    pub fn set_user_files_on_network(
        &self,
        host_id: &str,
        on: bool,
        at: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        if !ud_core::hosts::validate_id(host_id) {
            return Err(invalid("invalid host id"));
        }
        self.conn().execute(
            "INSERT INTO host_user_storage(host_id, on_network, changed_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(host_id) DO UPDATE SET on_network = ?2, changed_at = ?3",
            params![host_id, i64::from(on), ts(at)],
        )?;
        Ok(())
    }

    /// As [`Store::set_user_files_on_network`], only while `host_id`'s card
    /// in the current catalog has the settings digest `shown`, the one the
    /// owner's page showed (review P410 Major 2): checked and written in one
    /// transaction, so a page shown for an earlier destination writes
    /// nothing. `false` when nothing was written.
    pub fn set_user_files_on_network_shown(
        &self,
        host_id: &str,
        shown: &str,
        on: bool,
        at: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        if !ud_core::hosts::validate_id(host_id) {
            return Err(invalid("invalid host id"));
        }
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if !crate::revisions::shows_destination(&tx, host_id, shown)? {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO host_user_storage(host_id, on_network, changed_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(host_id) DO UPDATE SET on_network = ?2, changed_at = ?3",
            params![host_id, i64::from(on), ts(at)],
        )?;
        tx.commit()?;
        Ok(true)
    }
}

fn insert_item(
    tx: &Transaction<'_>,
    batch_id: &str,
    ordinal: usize,
    i: &ClickItem,
) -> Result<(), StoreError> {
    let (transport, address, port) = match &i.destination {
        Destination::Local => ("local", None, None),
        Destination::Ssh { address, port } => ("ssh", Some(address.as_str()), Some(*port)),
    };
    tx.execute(
        "INSERT INTO click_items(batch_id, item_id, ordinal, item_key, host_id, enrolment_rev,
             transport, address, port, host_key, account, login_key_id, record_id,
             catalog_rev, card_sha256, installed_obs, installed_version, upstream_obs,
             upstream_version, target_version, wrapper_version, wrapper_sha256, kind)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16,
             ?17, ?18, ?19, ?20, ?21, ?22, ?23)",
        params![
            batch_id,
            i.item_id,
            i64::try_from(ordinal).unwrap_or(i64::MAX),
            i.item_key,
            i.host_id,
            i.enrolment_rev,
            transport,
            address,
            port,
            i.host_key,
            i.account,
            i.login_key_id,
            i.record_id,
            i.catalog_rev,
            i.card_sha256,
            i.system.is_none().then_some(i.installed.observation),
            i.installed.version,
            i.system.is_none().then_some(i.upstream.observation),
            i.upstream.version,
            i.target_version,
            i.wrapper.as_ref().map(|w| w.version.as_str()),
            i.wrapper.as_ref().map(|w| w.sha256.as_str()),
            if i.system.is_some() {
                "system"
            } else {
                "record"
            },
        ],
    )?;
    if let Some(sys) = &i.system {
        let j = |v: &dyn erased::Json| v.json().map_err(|e| invalid(format!("system click: {e}")));
        tx.execute(
            "INSERT INTO click_item_system(batch_id, item_id, vector_seq, selected_json,
                 excluded_json, restart_json, tracked_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                batch_id,
                i.item_id,
                sys.selection.vector,
                j(&sys.selection.selected)?,
                j(&sys.selection.excluded)?,
                j(&sys.restart)?,
                j(&sys.tracked)?
            ],
        )?;
    }
    // Owner decision 50: the host setting, frozen with the item.
    tx.execute(
        "INSERT INTO click_item_storage(batch_id, item_id, on_network) VALUES (?1, ?2, ?3)",
        params![batch_id, i.item_id, i64::from(i.user_files_on_network)],
    )?;
    // PLAN Task 33 Batch 1 (DESIGN 15.2.2): the candidates' origins, frozen
    // with the item; none, no row.
    if !i.apt_origins.is_empty() {
        let j = serde_json::to_string(&i.apt_origins)
            .map_err(|e| invalid(format!("item origins: {e}")))?;
        tx.execute(
            "INSERT INTO click_item_origin(batch_id, item_id, origins_json) VALUES (?1, ?2, ?3)",
            params![batch_id, i.item_id, j],
        )?;
    }
    if let Some(o) = &i.npm_origin {
        let j = serde_json::to_string(o).map_err(|e| invalid(format!("item npm origin: {e}")))?;
        tx.execute(
            "INSERT INTO click_item_npm_origin(batch_id, item_id, origin_json) VALUES (?1, ?2, ?3)",
            params![batch_id, i.item_id, j],
        )?;
    }
    if let Some(a) = &i.command_approval {
        tx.execute(
            "INSERT INTO click_item_command_approval(batch_id, item_id, approval_id, digest)
             VALUES (?1, ?2, ?3, ?4)",
            params![batch_id, i.item_id, a.approval_id, a.digest],
        )?;
    }
    Ok(())
}

pub(crate) fn read_items(
    conn: &rusqlite::Connection,
    batch_id: &str,
) -> Result<Vec<ClickItem>, StoreError> {
    let mut st = conn.prepare(
        "SELECT item_id, item_key, host_id, enrolment_rev, transport, address, port, host_key,
             account, login_key_id, record_id, catalog_rev, card_sha256, installed_obs,
             installed_version, upstream_obs, upstream_version, target_version,
             wrapper_version, wrapper_sha256,
             (SELECT on_network FROM click_item_storage s
              WHERE s.batch_id = click_items.batch_id AND s.item_id = click_items.item_id),
             (SELECT origins_json FROM click_item_origin o
              WHERE o.batch_id = click_items.batch_id AND o.item_id = click_items.item_id),
             (SELECT json_array(vector_seq, selected_json, excluded_json, restart_json,
                     tracked_json)
              FROM click_item_system y
              WHERE y.batch_id = click_items.batch_id AND y.item_id = click_items.item_id),
             (SELECT origin_json FROM click_item_npm_origin n
              WHERE n.batch_id = click_items.batch_id AND n.item_id = click_items.item_id),
             (SELECT approval_id FROM click_item_command_approval a
              WHERE a.batch_id = click_items.batch_id AND a.item_id = click_items.item_id),
             (SELECT digest FROM click_item_command_approval a
              WHERE a.batch_id = click_items.batch_id AND a.item_id = click_items.item_id)
         FROM click_items WHERE batch_id = ?1 ORDER BY ordinal",
    )?;
    let rows = st.query_map([batch_id], |r| {
        let transport: String = r.get(4)?;
        let address: Option<String> = r.get(5)?;
        let port: Option<u16> = r.get(6)?;
        let wrapper_version: Option<String> = r.get(18)?;
        let wrapper_sha256: Option<String> = r.get(19)?;
        let origins: Option<String> = r.get(21)?;
        let system: Option<String> = r.get(22)?;
        Ok((
            transport,
            address,
            port,
            wrapper_version.zip(wrapper_sha256),
            origins,
            system,
            ClickItem {
                item_id: r.get(0)?,
                item_key: r.get(1)?,
                host_id: r.get(2)?,
                enrolment_rev: r.get(3)?,
                destination: Destination::Local,
                host_key: r.get(7)?,
                account: r.get(8)?,
                login_key_id: r.get(9)?,
                record_id: r.get(10)?,
                catalog_rev: r.get(11)?,
                card_sha256: r.get(12)?,
                installed: ObservedVersion {
                    observation: r.get::<_, Option<i64>>(13)?.unwrap_or(0),
                    version: r.get(14)?,
                },
                upstream: ObservedVersion {
                    observation: r.get::<_, Option<i64>>(15)?.unwrap_or(0),
                    version: r.get(16)?,
                },
                target_version: r.get(17)?,
                wrapper: None,
                user_files_on_network: r.get::<_, Option<i64>>(20)? == Some(1),
                apt_origins: Vec::new(),
                npm_origin: match r.get::<_, Option<String>>(23)? {
                    None => None,
                    Some(j) => Some(serde_json::from_str(&j).map_err(|e| {
                        rusqlite::Error::FromSqlConversionFailure(
                            23,
                            rusqlite::types::Type::Text,
                            Box::new(e),
                        )
                    })?),
                },
                command_approval: r
                    .get::<_, Option<i64>>(24)?
                    .zip(r.get::<_, Option<String>>(25)?)
                    .map(|(approval_id, digest)| ud_core::approval::Frozen {
                        approval_id,
                        digest,
                    }),
                system: None,
            },
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (transport, address, port, wrapper, origins, system, mut item) = row?;
        if let Some(j) = system {
            item.system = Some(
                system_of(&j)
                    .ok_or_else(|| StoreError::Corrupt("click item system selection".into()))?,
            );
        }
        // PLAN Task 33 Batch 1: no row, none frozen (a snapshot from before
        // them, or an item that is not apt's).
        if let Some(j) = origins {
            item.apt_origins = serde_json::from_str(&j)
                .ok()
                .filter(|o: &Vec<ud_core::click::AptOrigin>| {
                    ud_core::click::origins_ok(o) && o.iter().all(|x| x.established())
                })
                .ok_or_else(|| StoreError::Corrupt("click item origins".into()))?;
        }
        item.destination = match (transport.as_str(), address, port) {
            ("local", None, None) => Destination::Local,
            ("ssh", Some(address), Some(port)) => Destination::Ssh { address, port },
            _ => return Err(StoreError::Corrupt("click item destination".into())),
        };
        item.wrapper = wrapper.map(|(version, sha256)| WrapperInstall { version, sha256 });
        out.push(item);
    }
    Ok(out)
}

/// The batch a click id made, in `tx`.
fn clicked(tx: &Transaction<'_>, click_id: &str) -> Result<Option<String>, StoreError> {
    Ok(tx
        .query_row(
            "SELECT batch_id FROM click_batches WHERE click_id = ?1",
            [click_id],
            |r| r.get(0),
        )
        .optional()?)
}

/// Writes a validated snapshot in `tx`, each item checked against what it
/// names.
fn write_snapshot(tx: &Transaction<'_>, s: &ClickSnapshot) -> Result<(), StoreError> {
    s.validate().map_err(|e| invalid(e.0))?;
    let taken: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM click_batches WHERE batch_id = ?1)",
        [&s.batch_id],
        |r| r.get(0),
    )?;
    if taken {
        return Err(invalid(format!(
            "batch id {:?} is already used",
            s.batch_id
        )));
    }
    let mut catalogs = BTreeMap::new();
    for i in &s.items {
        check_item(tx, i, &mut catalogs)?;
    }
    tx.execute(
        "INSERT INTO click_batches(batch_id, click_id, item_count, created_at)
         VALUES (?1, ?2, ?3, ?4)",
        params![
            s.batch_id,
            s.click_id,
            i64::try_from(s.items.len()).unwrap_or(i64::MAX),
            ts(s.created_at)
        ],
    )?;
    for (n, i) in s.items.iter().enumerate() {
        insert_item(tx, &s.batch_id, n, i)?;
    }
    Ok(())
}

/// One item as the page showed it (DESIGN 14.1 item 3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClickRequestItem {
    pub record_id: String,
    /// The catalog revision the page was rendered from, and the card's
    /// SHA-256 ([`click::card_sha256`]): the card revision.
    pub catalog_rev: i64,
    pub card_sha256: String,
    /// The host's enrolment revision.
    pub enrolment_rev: i64,
    /// The installed and upstream observations on screen.
    pub installed_obs: i64,
    pub upstream_obs: i64,
}

/// A click: its id, generated when the page was rendered, and its items.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClickRequest {
    pub click_id: String,
    pub items: Vec<ClickRequestItem>,
}

/// What a click did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClickOutcome {
    /// The snapshot was written as this batch.
    Created { batch_id: String },
    /// The click id already made this batch, for exactly this request;
    /// nothing was written.
    AlreadyClicked { batch_id: String },
    /// The click id already made a batch for another request: other items,
    /// or another catalog revision, card, enrolment revision or
    /// observation for one of them (review P195-C1). Nothing was written.
    ClickIdReused,
    /// What the page showed differs from the current state, or the item no
    /// longer offers Update: *This page is out of date*. Nothing was
    /// written.
    OutOfDate { record_id: String, why: String },
}

/// Whether a click's stored snapshot was made by exactly this request: the
/// same items in the same order, each with the record, catalog revision,
/// card SHA-256, enrolment revision and observations the request names.
/// Only the snapshot is compared, never the current state, so the same
/// click submitted again matches after the state has moved on.
fn same_request(stored: &[ClickItem], req: &ClickRequest) -> bool {
    stored.len() == req.items.len()
        && stored.iter().zip(&req.items).all(|(s, r)| {
            s.record_id == r.record_id
                && s.catalog_rev == r.catalog_rev
                && s.card_sha256 == r.card_sha256
                && s.enrolment_rev == r.enrolment_rev
                && s.installed.observation == r.installed_obs
                && s.upstream.observation == r.upstream_obs
        })
}

/// Why a click is refused when the host's enrolment is for a destination
/// its host card no longer has (DESIGN 2.1 item 13): the enrolment is
/// withdrawn until the host is enrolled again.
pub const ANOTHER_DESTINATION: &str = "The host's enrolment is for another destination than its \
                                       host card now has: enrol the host again.";

/// What the click decides an item from, all read before the decision
/// time is (review P195-C2).
struct Facts<'c> {
    record: &'c ud_core::catalog::Record,
    enrolment: crate::StoredEnrolment,
    answer: crate::AnswerWithObservations,
    result: Option<ud_core::checker::CheckResult>,
    input: Option<ud_core::checker::CheckInput>,
    desk_machine: ud_core::identity::DeskMachine,
    approvals: Vec<ud_core::approval::Approval>,
}

/// What the page showed of an item, compared with the current state, and
/// every read its decision needs; otherwise why the page is out of date.
fn current_facts<'c>(
    tx: &Transaction<'_>,
    cat: &'c Catalog,
    want: &ClickRequestItem,
) -> Result<Result<Facts<'c>, String>, StoreError> {
    let Some(record) = cat.record(&want.record_id) else {
        return Ok(Err("The record no longer exists.".into()));
    };
    let Some(host) = cat.host(&record.host) else {
        return Ok(Err("The record's host no longer exists.".into()));
    };
    if record.machine.is_none() {
        return Ok(Err("The record is not a version-2 card.".into()));
    }
    if click::card_sha256(record) != want.card_sha256 {
        return Ok(Err("Its card changed.".into()));
    }
    let enrolment = crate::enrolments::latest_in(tx, &record.host)?;
    let Some(e) = enrolment.filter(|e| e.rev == want.enrolment_rev) else {
        return Ok(Err("The host's enrolment changed.".into()));
    };
    if e.enrolment.destination != ud_core::enrolment::Destination::of(host) {
        return Ok(Err(ANOTHER_DESTINATION.into()));
    }
    let answer = crate::card_checks::card_answer_in(
        tx,
        &record.id,
        &ud_core::checker::card_sha256(&record.to_toml()),
        Some(e.rev),
        &ud_core::enrolment::settings_sha256(host),
    )?;
    let Some(answer) = answer else {
        return Ok(Err("Its checker answer changed.".into()));
    };
    let answer = crate::card_checks::with_observations(tx, answer)?;
    let (Some(inst), Some(up)) = (&answer.installed, &answer.upstream) else {
        return Ok(Err("A newer check recorded other observations.".into()));
    };
    if inst.seq != want.installed_obs || up.seq != want.upstream_obs {
        return Ok(Err("A newer check recorded other observations.".into()));
    }
    let result = answer.run.result();
    let input = answer
        .run
        .input_json
        .as_deref()
        .and_then(|j| serde_json::from_str(j).ok());
    let desk_machine = crate::host_lock::desk_machine_in(
        tx,
        &record.host,
        e.enrolment.destination == ud_core::enrolment::Destination::Local,
    )?;
    let approvals = crate::approvals::live_in(tx, &record.id)?;
    Ok(Ok(Facts {
        record,
        enrolment: e,
        answer,
        result,
        input,
        desk_machine,
        approvals,
    }))
}

/// The snapshot item for an item's facts, its row decided at `now`, if
/// the row still offers Update; otherwise why not.
fn decide(
    f: &Facts<'_>,
    scope: Option<&crate::ScopeSet>,
    catalog_rev: i64,
    fresh: Freshness,
    now: DateTime<Utc>,
) -> Result<ClickItem, String> {
    let record = f.record;
    let row = ud_core::update_row::evaluate(&ud_core::update_row::RowInputs {
        record,
        in_scope: scope.is_some_and(|s| s.in_scope(&record.id)),
        enrolment: Some((f.enrolment.rev, &f.enrolment.enrolment)),
        desk_machine: f.desk_machine,
        run: Some(ud_core::update_row::RunFacts {
            state: &f.answer.run.state,
            result: f.result.as_ref(),
            input: f.input.as_ref(),
            installed: f.answer.installed.as_ref(),
            upstream: f.answer.upstream.as_ref(),
        }),
        approvals: &f.approvals,
        now,
        fresh,
    });
    match row.control {
        Control::Update(basis) => Ok(basis.item(&record.id, &record.host, &record.id, catalog_rev)),
        Control::Recheck(why) | Control::Nothing(why) => Err(why),
    }
}

impl Store {
    /// Writes a click's snapshot, every item or none. Each item must agree
    /// with what it names (its enrolment revision, card and observations).
    /// A click id already used returns its batch and writes nothing; a
    /// batch id already used is refused.
    pub fn insert_click_snapshot(&self, s: &ClickSnapshot) -> Result<ClickWrite, StoreError> {
        s.validate().map_err(|e| invalid(e.0))?;
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if let Some(batch_id) = clicked(&tx, &s.click_id)? {
            return Ok(ClickWrite::AlreadyClicked { batch_id });
        }
        write_snapshot(&tx, s)?;
        tx.commit()?;
        Ok(ClickWrite::Written)
    }

    /// The owner's click on **Update** (DESIGN 14.1 items 3 and 4), in one
    /// immediate transaction:
    /// 1. a click id that already made a batch returns that batch when its
    ///    snapshot is exactly this request (the items in order, and for
    ///    each its catalog revision, card SHA-256, enrolment revision and
    ///    observations), and is refused otherwise
    ///    ([`ClickOutcome::ClickIdReused`], review P195-C1). Either way
    ///    nothing is compared with the current state or written;
    /// 2. each item is compared with the current state: the record's card
    ///    (by its SHA-256), the host's enrolment revision, and the
    ///    observations of the checker run the row's answer comes from;
    /// 3. after every read, `clock` is read once: the decision time
    ///    (review P195-C2), so time spent waiting for the store or the
    ///    SQLite write lock counts. Each item's row is decided again at
    ///    that time ([`ud_core::update_row::evaluate`]) and must still
    ///    offer Update. Any difference refuses the whole click, and
    ///    nothing is written;
    /// 4. the snapshot is written, dated at the decision time, each item
    ///    checked against what it names.
    ///
    /// Items stay pending: nothing runs them until the executor (PLAN Task
    /// 28).
    pub fn click_update(
        &self,
        req: &ClickRequest,
        fresh: Freshness,
        clock: &dyn Clock,
    ) -> Result<ClickOutcome, StoreError> {
        if !click::id_ok(&req.click_id) {
            return Err(invalid("invalid click id"));
        }
        // The selection bound (PLAN Task 27b part 2), within the
        // snapshot's own `MAX_ITEMS`.
        if req.items.is_empty() || req.items.len() > click::MAX_SELECTED {
            return Err(invalid(format!(
                "a click names 1-{} items",
                click::MAX_SELECTED
            )));
        }
        let mut seen = std::collections::BTreeSet::new();
        if let Some(dup) = req.items.iter().find(|i| !seen.insert(&i.record_id)) {
            return Err(invalid(format!("record {:?} appears twice", dup.record_id)));
        }
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if let Some(batch_id) = clicked(&tx, &req.click_id)? {
            return Ok(if same_request(&read_items(&tx, &batch_id)?, req) {
                ClickOutcome::AlreadyClicked { batch_id }
            } else {
                ClickOutcome::ClickIdReused
            });
        }
        let rev = crate::revisions::current_rev(&tx)?;
        let Some((_, cat)) = crate::revisions::load_sources(&tx, rev)? else {
            return Err(StoreError::NoCatalog);
        };
        let scope = crate::scope::saved(&tx)?.map(|(_, set)| set);
        let mut facts = Vec::new();
        for want in &req.items {
            match current_facts(&tx, &cat, want)? {
                Ok(f) => facts.push(f),
                Err(why) => {
                    return Ok(ClickOutcome::OutOfDate {
                        record_id: want.record_id.clone(),
                        why,
                    });
                }
            }
        }
        // The decision time, read once after the lock waits and the reads;
        // the snapshot is dated by it too.
        let now = clock.now_utc();
        let mut items = Vec::new();
        for (want, f) in req.items.iter().zip(&facts) {
            match decide(f, scope.as_ref(), want.catalog_rev, fresh, now) {
                // Owner decision 50: the host's setting as the click saw
                // it, read in the click's transaction, frozen in the item.
                Ok(mut item) => {
                    item.user_files_on_network = on_network_in(&tx, &item.host_id)?;
                    items.push(item)
                }
                Err(why) => {
                    return Ok(ClickOutcome::OutOfDate {
                        record_id: want.record_id.clone(),
                        why,
                    });
                }
            }
        }
        let batch_id = format!("u-{}-{}", now.format("%Y%m%d"), crate::random_hex(5)?);
        let taken: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM batches WHERE batch_id = ?1)",
            [&batch_id],
            |r| r.get(0),
        )?;
        if taken {
            return Err(invalid(format!("batch id {batch_id:?} is already used")));
        }
        let s = ClickSnapshot {
            batch_id: batch_id.clone(),
            click_id: req.click_id.clone(),
            created_at: now,
            items,
        };
        write_snapshot(&tx, &s)?;
        tx.commit()?;
        Ok(ClickOutcome::Created { batch_id })
    }

    /// Every click batch, newest first: its id, click time and item count.
    pub fn click_batches(&self) -> Result<Vec<(String, DateTime<Utc>, i64)>, StoreError> {
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT batch_id, created_at, item_count FROM click_batches
             ORDER BY created_at DESC, batch_id DESC",
        )?;
        let rows = st.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, at, n) = row?;
            out.push((id, parse_ts(&at)?, n));
        }
        Ok(out)
    }

    /// The snapshot of a click batch.
    pub fn click_snapshot(&self, batch_id: &str) -> Result<Option<ClickSnapshot>, StoreError> {
        let conn = self.conn();
        let head: Option<(String, String)> = conn
            .query_row(
                "SELECT click_id, created_at FROM click_batches WHERE batch_id = ?1",
                [batch_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((click_id, created_at)) = head else {
            return Ok(None);
        };
        let created_at: DateTime<Utc> = parse_ts(&created_at)?;
        Ok(Some(ClickSnapshot {
            batch_id: batch_id.to_owned(),
            click_id,
            created_at,
            items: read_items(&conn, batch_id)?,
        }))
    }

    /// The batch a click id made, if it made one.
    pub fn click_batch(&self, click_id: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn()
            .query_row(
                "SELECT batch_id FROM click_batches WHERE click_id = ?1",
                [click_id],
                |r| r.get(0),
            )
            .optional()?)
    }
}

fn system_of(j: &str) -> Option<ud_core::click::SystemClick> {
    let v: serde_json::Value = serde_json::from_str(j).ok()?;
    let a = v.as_array()?;
    let parse =
        |k: usize| -> Option<serde_json::Value> { serde_json::from_str(a.get(k)?.as_str()?).ok() };
    Some(ud_core::click::SystemClick {
        selection: ud_core::system::Selection {
            vector: a.first()?.as_i64()?,
            selected: serde_json::from_value(parse(1)?).ok()?,
            excluded: serde_json::from_value(parse(2)?).ok()?,
        },
        restart: serde_json::from_value(parse(3)?).ok()?,
        tracked: serde_json::from_value(parse(4)?).ok()?,
    })
}

mod erased {
    pub(super) trait Json {
        fn json(&self) -> Result<String, serde_json::Error>;
    }
    impl<T: serde::Serialize> Json for T {
        fn json(&self) -> Result<String, serde_json::Error> {
            serde_json::to_string(self)
        }
    }
}

/// The owner's click on the system packages row, as the page showed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemClickRequest {
    pub click_id: String,
    pub host_id: String,
    pub enrolment_rev: i64,
    /// The vector on screen.
    pub vector_seq: i64,
    /// The packages the owner left out (X); empty for the full row.
    pub excluded: Vec<String>,
    /// The tracked items' health units the row said the run may restart.
    pub restart: Vec<String>,
    /// The digest of the tracked items the row showed
    /// ([`ud_core::system::tracked_sha256`]).
    pub tracked_sha256: String,
}

impl Store {
    /// The owner's click on the system packages row, in one immediate
    /// transaction: a click id already
    /// used returns its batch if it was this request, and is refused
    /// otherwise; the host's enrolment revision and vector must be the ones
    /// the page showed, the vector fresh at the click's decision time, and
    /// every selected package's origin established; the units the run may
    /// restart, worked out from the frozen selection now, must be the ones
    /// the page listed. Then the snapshot of one
    /// item, the two frozen sets with it, is written.
    pub fn click_system(
        &self,
        req: &SystemClickRequest,
        fresh: Freshness,
        clock: &dyn Clock,
    ) -> Result<ClickOutcome, StoreError> {
        if !click::id_ok(&req.click_id) {
            return Err(invalid("invalid click id"));
        }
        let out_of_date = |why: String| {
            Ok(ClickOutcome::OutOfDate {
                record_id: ud_core::system::SYSTEM_RECORD.into(),
                why,
            })
        };
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if let Some(batch_id) = clicked(&tx, &req.click_id)? {
            let items = read_items(&tx, &batch_id)?;
            let same = matches!(&items[..], [i] if i.host_id == req.host_id
            && i.system.as_ref().is_some_and(|s| {
                s.selection.vector == req.vector_seq
                    && s.selection.excluded.iter().map(|(p, _)| p).eq(req.excluded.iter())
                    && s.restart == req.restart
                    && ud_core::system::tracked_sha256(&s.tracked) == req.tracked_sha256
            }));
            return Ok(if same {
                ClickOutcome::AlreadyClicked { batch_id }
            } else {
                ClickOutcome::ClickIdReused
            });
        }
        let outstanding: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM click_items i
                 JOIN click_item_system s ON s.batch_id = i.batch_id AND s.item_id = i.item_id
                 LEFT JOIN item_runs r ON r.batch_id = i.batch_id AND r.item_id = i.item_id
                 WHERE i.host_id = ?1 AND (r.run_id IS NULL OR r.state <> 'ended'))",
            [&req.host_id],
            |r| r.get(0),
        )?;
        if outstanding {
            return out_of_date(
                "A run of this row has not ended: an earlier system update of the host is still \
                 waiting or running."
                    .into(),
            );
        }
        let Some(e) = crate::enrolments::latest_in(&tx, &req.host_id)? else {
            return out_of_date("The host has no enrolment record.".into());
        };
        if e.rev != req.enrolment_rev {
            return out_of_date("The host's enrolment changed.".into());
        }
        let Some(v) = crate::system::vector_in(&tx, req.vector_seq)? else {
            return out_of_date("No such vector.".into());
        };
        let latest: Option<i64> = tx.query_row(
            "SELECT max(seq) FROM system_vectors WHERE host_id = ?1",
            [&req.host_id],
            |r| r.get(0),
        )?;
        if let Some(why) = &v.unusable {
            return out_of_date(format!("The host's packages form no vector: {why}."));
        }
        if v.host_id != req.host_id || latest != Some(v.seq) || v.enrolment_rev != e.rev {
            if let Some(l) = latest
                && let Some(why) = crate::system::vector_in(&tx, l)?.and_then(|n| n.unusable)
            {
                return out_of_date(format!(
                    "A newer check found the host's packages form no vector: {why}."
                ));
            }
            return out_of_date("A newer check read the host's packages.".into());
        }
        let mut excluded = req.excluded.clone();
        excluded.sort();
        let sel = match ud_core::system::Selection::of(v.seq, &v.vector, &excluded) {
            Ok(s) => s,
            Err(why) => return out_of_date(format!("{why}.")),
        };
        let rev = crate::revisions::current_rev(&tx)?;
        let Some((_, cat)) = crate::revisions::load_sources(&tx, rev)? else {
            return Err(StoreError::NoCatalog);
        };
        if cat
            .host(&req.host_id)
            .is_none_or(|h| e.enrolment.destination != ud_core::enrolment::Destination::of(h))
        {
            return out_of_date(ANOTHER_DESTINATION.into());
        }
        let tracked = crate::system::tracked_in(&tx, &cat, &req.host_id)?;
        if ud_core::system::tracked_sha256(&tracked) != req.tracked_sha256 {
            return out_of_date(
                "The host's tracked items changed since the page was shown; check them again."
                    .into(),
            );
        }
        let restart = ud_core::system::restartable_of(&sel, &tracked);
        if restart != req.restart {
            return out_of_date(
                "The tracked units the update may restart changed; check them again.".into(),
            );
        }
        let now = clock.now_utc();
        if now - v.observed_at > fresh.approval {
            return out_of_date("The host's packages were read too long ago; Re-check.".into());
        }
        let origins: Vec<ud_core::click::AptOrigin> = sel
            .selected
            .iter()
            .filter_map(|(p, _)| v.vector.get(p).map(|x| x.origin.clone()))
            .collect();
        if let Some(o) = origins.iter().find(|o| !o.established()) {
            return out_of_date(format!(
                "The origin of {}'s candidate is not established.",
                o.package
            ));
        }
        let e = &e.enrolment;
        let Some(account) = e.accounts.iter().find(|a| a.dedicated) else {
            return out_of_date("The host has no dedicated account.".into());
        };
        if !e.capability.wrapper_trusted || e.capability.wrapper.is_none() {
            return out_of_date("The host has no trusted root wrapper.".into());
        }
        let n = sel.selected.len();
        let card = serde_json::to_vec(&sel).map_err(|e| invalid(e.to_string()))?;
        let item = ClickItem {
            item_id: "system".into(),
            item_key: ud_core::system::item_key(&req.host_id),
            host_id: req.host_id.clone(),
            enrolment_rev: req.enrolment_rev,
            destination: e.destination.clone(),
            host_key: e.host_key.clone(),
            account: account.name.clone(),
            login_key_id: account.login_key_id.clone(),
            record_id: ud_core::system::SYSTEM_RECORD.into(),
            catalog_rev: rev,
            card_sha256: crate::sha256_hex(&card),
            installed: ObservedVersion {
                observation: 0,
                version: format!("{}-pending", v.vector.pending.len()),
            },
            upstream: ObservedVersion {
                observation: 0,
                version: format!("vector-{}", v.seq),
            },
            target_version: format!("{n}-selected"),
            wrapper: e.capability.wrapper.clone(),
            user_files_on_network: false,
            apt_origins: origins,
            npm_origin: None,
            command_approval: None,
            system: Some(ud_core::click::SystemClick {
                selection: sel,
                restart,
                tracked,
            }),
        };
        let batch_id = format!("u-{}-{}", now.format("%Y%m%d"), crate::random_hex(5)?);
        let s = ClickSnapshot {
            batch_id: batch_id.clone(),
            click_id: req.click_id.clone(),
            created_at: now,
            items: vec![item],
        };
        write_snapshot(&tx, &s)?;
        tx.commit()?;
        Ok(ClickOutcome::Created { batch_id })
    }
}
