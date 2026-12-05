//! The owner's one-time approvals on a card (PLAN Task 33 Batch 6; DESIGN
//! 15.2.3; 2.1, *Command approval*): written and withdrawn by one shared
//! operation each, read by the row, the click, the executor and the
//! scheduler.

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};
use ud_core::approval::{self, Approval, Binding, Inputs, Kind};
use ud_core::machine::Update;

use crate::{Store, StoreError, ts};

fn refused(why: &str) -> StoreError {
    StoreError::Invalid(format!("{why}; nothing was saved"))
}

/// A stored approval's binding, inputs, digest and id.
type Stored = (Binding, String, String, i64);

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Stored> {
    Ok((
        Binding {
            record_id: r.get(0)?,
            card_sha256: r.get(1)?,
            host_id: r.get(2)?,
            enrolment_rev: r.get(3)?,
            account: r.get(4)?,
        },
        r.get(5)?,
        r.get(6)?,
        r.get(7)?,
    ))
}

const COLUMNS: &str =
    "record_id, card_sha256, host_id, enrolment_rev, account, inputs_json, digest, approval_id";

fn approval_of(
    (binding, inputs, digest, approval_id): (Binding, String, String, i64),
) -> Result<Approval, StoreError> {
    let inputs: Inputs = serde_json::from_str(&inputs)
        .map_err(|e| StoreError::Invalid(format!("a stored approval does not parse: {e}")))?;
    Ok(Approval {
        approval_id,
        binding,
        inputs,
        digest,
    })
}

/// The record `record_id` as the desk sees it now, bound to `account`: its
/// current card digest and its host's current enrolment revision, or `None`
/// when the record or the enrolment is gone.
pub(crate) fn binding_now_in(
    conn: &rusqlite::Connection,
    record_id: &str,
    account: &str,
) -> Result<Option<Binding>, StoreError> {
    let rev = crate::revisions::current_rev(conn)?;
    if rev == 0 {
        return Ok(None);
    }
    let Some((_, cat)) = crate::revisions::load_sources(conn, rev)? else {
        return Ok(None);
    };
    let Some(record) = cat.record(record_id) else {
        return Ok(None);
    };
    let Some(e) = crate::enrolments::latest_in(conn, &record.host)? else {
        return Ok(None);
    };
    Ok(Some(Binding {
        record_id: record_id.to_owned(),
        card_sha256: ud_core::click::card_sha256(record),
        host_id: record.host.clone(),
        enrolment_rev: e.rev,
        account: account.to_owned(),
    }))
}

pub(crate) fn live_in(
    conn: &rusqlite::Connection,
    record_id: &str,
) -> Result<Vec<Approval>, StoreError> {
    let mut st = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM card_approvals WHERE record_id = ?1 AND withdrawn_at IS NULL
         ORDER BY approval_id"
    ))?;
    let rows: Vec<_> = st.query_map([record_id], row)?.collect::<Result<_, _>>()?;
    rows.into_iter().map(approval_of).collect()
}

/// The approvals the row of `record` offers now (DESIGN 15.2.3), decided
/// from the current card, enrolment and checker answer as the page decides
/// them, so an approval stands only on what the desk currently observes.
fn offers_in(
    conn: &rusqlite::Connection,
    cat: &ud_core::catalog::Catalog,
    record: &ud_core::catalog::Record,
    now: DateTime<Utc>,
) -> Result<Vec<approval::Offer>, StoreError> {
    let Some(host) = cat.host(&record.host) else {
        return Ok(Vec::new());
    };
    let Some(e) = crate::enrolments::current_in(conn, host)? else {
        return Ok(Vec::new());
    };
    let Some(answer) = crate::card_checks::card_answer_in(
        conn,
        &record.id,
        &ud_core::checker::card_sha256(&record.to_toml()),
        Some(e.rev),
        &ud_core::enrolment::settings_sha256(host),
    )?
    else {
        return Ok(Vec::new());
    };
    let answer = crate::card_checks::with_observations(conn, answer)?;
    let result = answer.run.result();
    let input: Option<ud_core::checker::CheckInput> = answer
        .run
        .input_json
        .as_deref()
        .and_then(|j| serde_json::from_str(j).ok());
    let desk_machine = crate::host_lock::desk_machine_in(
        conn,
        &record.host,
        e.enrolment.destination == ud_core::enrolment::Destination::Local,
    )?;
    let approvals = live_in(conn, &record.id)?;
    Ok(ud_core::update_row::approval_offers(
        &ud_core::update_row::RowInputs {
            record,
            in_scope: true,
            enrolment: Some((e.rev, &e.enrolment)),
            desk_machine,
            run: Some(ud_core::update_row::RunFacts {
                state: &answer.run.state,
                result: result.as_ref(),
                input: input.as_ref(),
                installed: answer.installed.as_ref(),
                upstream: answer.upstream.as_ref(),
            }),
            approvals: &approvals,
            now,
            fresh: ud_core::status::Freshness::product_default(),
        },
    ))
}

/// Withdraws, for good, every live approval whose record `cat` changes or
/// removes: its card digest is not the record's
/// there. Called in the transaction that saves `cat`, so restoring the same
/// card later brings none back. An unrelated record's change leaves it.
pub(crate) fn lapse_changed_cards_in(
    tx: &rusqlite::Transaction<'_>,
    cat: &ud_core::catalog::Catalog,
    at: DateTime<Utc>,
) -> Result<(), StoreError> {
    let live: Vec<(i64, String, String)> = {
        let mut st = tx.prepare(
            "SELECT approval_id, record_id, card_sha256 FROM card_approvals
             WHERE withdrawn_at IS NULL",
        )?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<_, _>>()?
    };
    for (id, record_id, sha) in live {
        let why = match cat.record(&record_id) {
            None => "the record was removed",
            Some(r) if ud_core::click::card_sha256(r) != sha => "the card has a new revision",
            Some(_) => continue,
        };
        tx.execute(
            "UPDATE card_approvals SET withdrawn_at = ?2, lapsed = ?3 WHERE approval_id = ?1",
            params![id, ts(at), why],
        )?;
    }
    Ok(())
}

/// Why the approval `approval_id`, frozen with `digest`, no longer covers
/// its record as the desk sees it now, or `None` when it does.
pub(crate) fn lapse_in(
    conn: &rusqlite::Connection,
    approval_id: i64,
    digest: &str,
) -> Result<Option<String>, StoreError> {
    let found: Option<(Stored, Option<String>, Option<String>)> = conn
        .query_row(
            &format!(
                "SELECT {COLUMNS}, withdrawn_at, lapsed FROM card_approvals WHERE approval_id = ?1"
            ),
            [approval_id],
            |r| Ok((row(r)?, r.get(8)?, r.get(9)?)),
        )
        .optional()?;
    let Some((stored, withdrawn, lapsed)) = found else {
        return Ok(Some("the approval is not recorded".into()));
    };
    if let Some(why) = lapsed {
        return Ok(Some(format!("the approval lapsed: {why}")));
    }
    if withdrawn.is_some() {
        return Ok(Some("the owner withdrew the approval".into()));
    }
    let a = approval_of(stored)?;
    if a.digest != digest {
        return Ok(Some("the approval is not the one the click froze".into()));
    }
    let Some(now) = binding_now_in(conn, &a.binding.record_id, &a.binding.account)? else {
        return Ok(Some("the card or the host's enrolment is gone".into()));
    };
    Ok(a.lapsed(&now).map(|w| format!("the approval lapsed: {w}")))
}

impl Store {
    /// The owner's approval of `inputs` on the record as the page showed it
    /// (`shown`; DESIGN 15.2.3). In one transaction the shown card digest,
    /// enrolment revision and account are compared with the current ones,
    /// and the inputs with the card's; any difference refuses it with
    /// nothing written. A live approval of the same kind on the record is
    /// withdrawn by it.
    pub fn approve_on_card(
        &self,
        shown: &Binding,
        inputs: &Inputs,
        at: DateTime<Utc>,
    ) -> Result<Approval, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let Some(now) = binding_now_in(&tx, &shown.record_id, &shown.account)? else {
            return Err(refused("the record or its host's enrolment is gone"));
        };
        if now.card_sha256 != shown.card_sha256 || now.host_id != shown.host_id {
            return Err(refused(
                "the card changed since the page showed it: reload it and approve again",
            ));
        }
        if now.enrolment_rev != shown.enrolment_rev {
            return Err(refused(
                "the host's enrolment changed since the page showed it: reload it and approve \
                 again",
            ));
        }
        let rev = crate::revisions::current_rev(&tx)?;
        let (_, cat) = crate::revisions::load_sources(&tx, rev)?
            .ok_or_else(|| refused("the catalog is gone"))?;
        let record = cat
            .record(&shown.record_id)
            .ok_or_else(|| refused("the record is gone"))?;
        let m = record
            .machine
            .as_ref()
            .ok_or_else(|| refused("the record is not a version-2 card"))?;
        let enrolment = crate::enrolments::latest_in(&tx, &now.host_id)?
            .ok_or_else(|| refused("the host is not enrolled"))?;
        if !enrolment
            .enrolment
            .accounts
            .iter()
            .any(|a| a.name == shown.account && !a.dedicated)
        {
            return Err(refused(&format!(
                "{} is not an enrolled account of the host other than its control account",
                shown.account
            )));
        }
        match (inputs, &m.update) {
            (
                Inputs::Origin {
                    package,
                    prefix,
                    registry,
                },
                Update::Npm {
                    package: p,
                    prefix: x,
                },
            ) if package == p && prefix == x => {
                if ud_core::npm_origin::registry_of(registry).as_deref() != Some(registry) {
                    return Err(refused("the registry is not an HTTP or HTTPS registry URL"));
                }
            }
            (Inputs::Origin { .. }, _) => {
                return Err(refused(
                    "the card's update is not that npm package in that prefix",
                ));
            }
            (Inputs::Command { argv }, _) => {
                if m.health.command.as_ref().map(|c| &c.argv) != Some(argv) {
                    return Err(refused("the card's command check is not that argv"));
                }
            }
        }
        if !offers_in(&tx, &cat, record, at)?
            .iter()
            .any(|o| &o.binding == shown && &o.inputs == inputs)
        {
            return Err(refused(
                "the desk does not offer that approval for the card as it observes it now: \
                 reload the page and approve again",
            ));
        }
        let kind = inputs.kind();
        tx.execute(
            "UPDATE card_approvals SET withdrawn_at = ?3
             WHERE record_id = ?1 AND kind = ?2 AND withdrawn_at IS NULL",
            params![shown.record_id, kind.as_str(), ts(at)],
        )?;
        let digest = approval::digest(shown, inputs);
        let text = serde_json::to_string(inputs).expect("the inputs serialize");
        tx.execute(
            "INSERT INTO card_approvals(record_id, card_sha256, host_id, enrolment_rev, account,
                 kind, inputs_json, digest, approved_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                shown.record_id,
                shown.card_sha256,
                shown.host_id,
                shown.enrolment_rev,
                shown.account,
                kind.as_str(),
                text,
                digest,
                ts(at)
            ],
        )?;
        let approval_id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(Approval {
            approval_id,
            binding: shown.clone(),
            inputs: inputs.clone(),
            digest,
        })
    }

    /// The owner's withdrawal of the live approval of `kind` on
    /// `record_id`; whether there was one.
    pub fn withdraw_approval(
        &self,
        record_id: &str,
        kind: Kind,
        at: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        Ok(self.conn().execute(
            "UPDATE card_approvals SET withdrawn_at = ?3
             WHERE record_id = ?1 AND kind = ?2 AND withdrawn_at IS NULL",
            params![record_id, kind.as_str(), ts(at)],
        )? > 0)
    }

    /// The live (not withdrawn) approvals on `record_id`; each still has to
    /// bind the record as the desk sees it ([`Approval::binds`]).
    pub fn approvals(&self, record_id: &str) -> Result<Vec<Approval>, StoreError> {
        live_in(&self.conn(), record_id)
    }

    /// Why the approval a click froze (`approval_id`, `digest`) no longer
    /// covers its record, or `None` when it does: withdrawn, or a new card
    /// revision, enrolment or account (DESIGN 15.2.3).
    pub fn approval_lapse(
        &self,
        approval_id: i64,
        digest: &str,
    ) -> Result<Option<String>, StoreError> {
        lapse_in(&self.conn(), approval_id, digest)
    }

    /// The live approval of exactly `argv` as the card's `command` check,
    /// for the record as `seen` binds it (DESIGN 15.2.3): `seen` must also
    /// be the record as the store holds it now (the current card's digest,
    /// the host's latest enrolment revision), in one read. `Err(why)` when
    /// there is none: *approval lapsed*. The one test the check runner and
    /// the executor share with the row.
    pub fn live_command_approval(
        &self,
        seen: &Binding,
        argv: &[String],
    ) -> Result<Result<Approval, String>, StoreError> {
        let conn = self.conn();
        let Some(now) = binding_now_in(&conn, &seen.record_id, &seen.account)? else {
            return Ok(Err(
                "approval lapsed: the card or the host's enrolment is gone".into(),
            ));
        };
        if seen.card_sha256 != now.card_sha256 {
            return Ok(Err(
                "approval lapsed: the card has a new revision since it was checked".into(),
            ));
        }
        if seen.host_id != now.host_id || seen.enrolment_rev != now.enrolment_rev {
            return Ok(Err(
                "approval lapsed: the host's enrolment changed since it was checked".into(),
            ));
        }
        let live = live_in(&conn, &seen.record_id)?;
        Ok(ud_core::update_row::command_approval(&live, &now, argv)
            .cloned()
            .ok_or_else(|| {
                "approval lapsed: no live approval covers the card's command check".to_owned()
            }))
    }
}
