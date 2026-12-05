//! With `serve --pi-updates`: what a version-2 card's Inventory row shows
//! before the click, its Update form, and the click batches (DESIGN 14.1;
//! PLAN Task 27b; Task 28 Part C2: the items' runs on the batch page).
//! Every decision is [`ud_core::update_row::evaluate`]'s;
//! this module adds wording only. Without the switch nothing here is
//! rendered.

use askama::Template;
use chrono::{DateTime, Utc};
use ud_core::catalog::{Catalog, Record};
use ud_core::click::ClickSnapshot;
use ud_core::status::Freshness;
use ud_core::update_row::{Control, ObservedFact, RowInputs, RunFacts, age_text, evaluate};
use ud_store::{Scope, Store};

use crate::errors::WebError;
use crate::view::{Chrome, fmt_time};

/// The hidden fields of a row's Update form (DESIGN 14.1 item 3). Every
/// value is plain ASCII from `[A-Za-z0-9._-]`.
pub(crate) struct UpdateForm {
    /// Generated when the page was rendered, one per form.
    pub click_id: String,
    pub record_id: String,
    pub catalog_rev: i64,
    pub card_sha256: String,
    pub enrolment_rev: i64,
    pub installed_obs: i64,
    pub upstream_obs: i64,
    pub target: String,
    /// The same fields as one value, for the row's checkbox in the
    /// selection form (DESIGN 14.1 item 1; PLAN Task 27b part 2):
    /// `<enrolment_rev>.<installed_obs>.<upstream_obs>.<card_sha256>.<record_id>`,
    /// the record id last, so the encoding would tolerate dots in it
    /// (catalog ids hold none: `ud_core::hosts::validate_id`). The page's
    /// catalog revision is the selection form's own field.
    pub item: String,
}

/// The Inventory's selection form (DESIGN 14.1 item 1; PLAN Task 27b part
/// 2): each row that offers Update has a checkbox in it, and one Update
/// posts every ticked row under one click id. Rendered only with
/// `--pi-updates` and a row that offers Update.
pub(crate) struct SelectionForm {
    /// Generated when the page was rendered, one for the selection.
    pub click_id: String,
    /// The catalog revision every row on the page was rendered from.
    pub catalog_rev: i64,
    /// [`ud_core::click::MAX_SELECTED`].
    pub max: usize,
}

impl SelectionForm {
    pub(crate) fn new(catalog_rev: i64) -> Result<Self, WebError> {
        Ok(Self {
            click_id: crate::auth::random_hex(16)?,
            catalog_rev,
            max: ud_core::click::MAX_SELECTED,
        })
    }
}

/// A version-2 card's facts (14.1 item 2) and its control.
pub(crate) struct UpdateView {
    pub who: String,
    pub method: String,
    pub restore: String,
    pub ages: String,
    pub form: Option<UpdateForm>,
    /// Why the row offers Re-check instead.
    pub recheck: Option<String>,
    /// Why the row has no control.
    pub none: Option<String>,
    /// PLAN Task 33 Batch 2 (DESIGN 15.2.7): the daily health run's
    /// published failure, *Not working since …*, and what the owner can do.
    pub not_working: Option<String>,
    /// PLAN Task 33 Batch 3: on a *Not working* row, the Restore of the
    /// item's last successful update's kept backup, or why not.
    pub row_restore: Option<RowRestoreView>,
    /// PLAN Task 33 Batch 6 (DESIGN 15.2.3): the approval the row offers,
    /// or the live one it can withdraw.
    pub approvals: Vec<ApprovalView>,
}

/// An account npm row's approval of its registry (DESIGN 15.2.3), as the
/// core offers it, or the live approval the owner may withdraw.
pub(crate) struct ApprovalView {
    /// The approval's kind, as the withdrawal names it.
    pub kind: &'static str,
    pub record_id: String,
    /// The core's offer, sent back with the approval (JSON); empty when
    /// the row shows a live approval instead.
    pub offer: String,
    /// What the approval covers, in lines.
    pub lines: Vec<String>,
    /// The live approval's words, when there is one to withdraw.
    pub approved: Option<String>,
}

/// What the page shows of the row's approvals: each of the core's offers
/// with 15.2.3's display, and each live approval the owner may withdraw.
fn approval_views(
    inputs: &RowInputs<'_>,
    live: &[ud_core::approval::Approval],
) -> Vec<ApprovalView> {
    use ud_core::approval::{Inputs, Kind};
    let record_id = inputs.record.id.clone();
    let lapse = "The approval lapses when the card or the host's enrolment changes, or when you \
                 withdraw it. It does not start an update: Update stays a separate click.";
    let offers = ud_core::update_row::approval_offers(inputs);
    let mut views = Vec::new();
    for offer in &offers {
        let (host, account) = (&offer.binding.host_id, &offer.binding.account);
        let lines = match &offer.inputs {
            Inputs::Origin {
                package,
                prefix,
                registry,
            } => vec![
                format!("Approve the registry {registry} for {package}."),
                format!("On {host} as {account}, in the npm prefix (install root) {prefix}."),
                "The install runs the host's npm under a fixed environment (PATH=/usr/bin:/bin, \
                 LC_ALL=C, nothing else inherited) with empty npm configuration files and this \
                 registry pinned for the package's scope; the registry the account's \
                 configuration names is read again before every update."
                    .to_owned(),
                ud_core::update_row::AUTHORITY_NOT_CHECKED.to_owned(),
                lapse.to_owned(),
            ],
            Inputs::Command { argv } => {
                let root = inputs
                    .record
                    .machine
                    .as_ref()
                    .and_then(ud_core::checker::install_root)
                    .unwrap_or_else(|| "none".into());
                vec![
                    format!(
                        "Approve the command check {}.",
                        serde_json::to_string(argv).unwrap_or_default()
                    ),
                    format!("On {host} as {account}; the item's install root is {root}."),
                    format!(
                        "It runs through {account}'s own login under the desk's fixed environment \
                         (its PATH and LANG only, nothing else inherited), and must exit 0 within \
                         {} seconds.",
                        ud_core::checker::COMMAND_SECS
                    ),
                    ud_core::approval::command_warning(account, host),
                    lapse.to_owned(),
                ]
            }
        };
        if let Ok(text) = serde_json::to_string(offer) {
            views.push(ApprovalView {
                kind: offer.inputs.kind().as_str(),
                record_id: record_id.clone(),
                offer: text,
                lines,
                approved: None,
            });
        }
    }
    let card = ud_core::click::card_sha256(inputs.record);
    let rev = inputs.enrolment.map(|(r, _)| r);
    for kind in [Kind::Origin, Kind::Command] {
        if offers.iter().any(|o| o.inputs.kind() == kind) {
            continue;
        }
        let Some(a) = live.iter().find(|a| a.inputs.kind() == kind) else {
            continue;
        };
        let covers = if a.binding.card_sha256 == card && Some(a.binding.enrolment_rev) == rev {
            ""
        } else {
            " (it no longer covers the card as it is now)"
        };
        let words = match &a.inputs {
            Inputs::Origin { registry, .. } => {
                format!("You approved the registry {registry} for this card{covers}.")
            }
            Inputs::Command { argv } => format!(
                "You approved the command check {} for this card{covers}.",
                serde_json::to_string(argv).unwrap_or_default()
            ),
        };
        views.push(ApprovalView {
            kind: kind.as_str(),
            record_id: record_id.clone(),
            offer: String::new(),
            lines: Vec::new(),
            approved: Some(words),
        });
    }
    views
}

/// A *Not working* row's Restore (PLAN Task 33 Batch 3).
pub(crate) struct RowRestoreView {
    pub record_id: String,
    /// Review P324-C2: what the Restore acts on, sent back with it (the
    /// offer, as JSON).
    pub offer: String,
    /// What the Restore puts back, for the button.
    pub label: String,
    /// Why it is not offered; empty when it is.
    pub why_not: String,
}

/// What a *Not working* row says the owner can do (PLAN Task 33 Batches 2
/// and 3): Restore from this row puts back the backup the item's last
/// successful update kept; Start a firefight is Stage 2.
const NOT_WORKING_NEXT: &str = "Nothing runs by itself. Restore puts the item back as it was \
                                before its last successful update, from the backup that update \
                                kept; or check the host, and Re-check once it works again.";

/// What the row's status column says.
pub(crate) struct UpdateStatus {
    pub class: &'static str,
    pub icon: &'static str,
    pub label: &'static str,
    pub installed: String,
    pub installed_cap: String,
    pub latest: String,
    pub latest_cap: String,
    /// The card's readers, in place of a version-1 record's detail.
    pub detail: String,
}

fn observed(f: Option<&ObservedFact>, now: DateTime<Utc>, what: &str) -> String {
    match f {
        Some(f) if f.at > now => format!("{what} read in the future ({})", fmt_time(f.at)),
        Some(f) => format!("{what} read {} ago", age_text(now - f.at)),
        None => format!("{what} not read"),
    }
}

/// The row's update view and status for record `r` (a version-2 card),
/// read from the store.
pub(crate) fn update_view(
    store: &Store,
    cat: &Catalog,
    r: &Record,
    scope: &Scope,
    catalog_rev: i64,
    now: DateTime<Utc>,
) -> Result<(UpdateView, UpdateStatus), WebError> {
    let enrolment = crate::view::shown_enrolment(store, &r.host)?.filter(|e| {
        cat.host(&r.host)
            .is_some_and(|h| e.enrolment.destination == ud_core::enrolment::Destination::of(h))
    });
    let settings = cat
        .host(&r.host)
        .map(ud_core::enrolment::settings_sha256)
        .unwrap_or_default();
    let answer = store.card_answer_with_observations(
        &r.id,
        &ud_core::checker::card_sha256(&r.to_toml()),
        enrolment.as_ref().map(|e| e.rev),
        &settings,
    )?;
    let desk_machine = store.desk_machine(
        &r.host,
        enrolment
            .as_ref()
            .is_some_and(|e| e.enrolment.destination == ud_core::enrolment::Destination::Local),
    )?;
    let result = answer.as_ref().and_then(|a| a.run.result());
    let input: Option<ud_core::checker::CheckInput> = answer
        .as_ref()
        .and_then(|a| a.run.input_json.as_deref())
        .and_then(|j| serde_json::from_str(j).ok());
    let approvals = store.approvals(&r.id)?;
    let inputs = RowInputs {
        record: r,
        in_scope: scope.in_scope(&r.id),
        enrolment: enrolment.as_ref().map(|e| (e.rev, &e.enrolment)),
        desk_machine,
        approvals: &approvals,
        run: answer.as_ref().map(|a| RunFacts {
            state: &a.run.state,
            result: result.as_ref(),
            input: input.as_ref(),
            installed: a.installed.as_ref(),
            upstream: a.upstream.as_ref(),
        }),
        now,
        fresh: Freshness::product_default(),
    };
    let row = evaluate(&inputs);
    let approvals = approval_views(&inputs, &approvals);
    let who = match (&row.account, row.root_actions) {
        (Some(a), Some(true)) => format!(
            "On {} as {a}; root actions through the host's wrapper.",
            row.host
        ),
        (Some(a), _) => format!(
            "On {} as {a}; no root actions. {}",
            row.host,
            ud_core::update_row::AUTHORITY_NOT_CHECKED
        ),
        (None, _) => format!(
            "On {}; the account is not established by the latest check.",
            row.host
        ),
    };
    let ages = format!(
        "{}; {}.",
        observed(row.installed.as_ref(), now, "Installed version"),
        observed(row.upstream.as_ref(), now, "upstream version"),
    );
    let mut status = UpdateStatus {
        class: "nochk",
        icon: "○",
        label: "No Update control",
        installed: row
            .installed
            .as_ref()
            .and_then(|f| f.version.clone())
            .unwrap_or_else(|| "—".into()),
        installed_cap: row
            .installed
            .as_ref()
            .map(|f| {
                format!(
                    "{} · {}",
                    f.state.as_str().replace('_', " "),
                    fmt_time(f.at)
                )
            })
            .unwrap_or_default(),
        latest: row
            .upstream
            .as_ref()
            .and_then(|f| f.version.as_ref())
            .map_or_else(|| "—".into(), |v| format!("→ {v}")),
        latest_cap: row
            .upstream
            .as_ref()
            .map(|f| fmt_time(f.at))
            .unwrap_or_default(),
        detail: r
            .machine
            .as_ref()
            .map(|m| {
                format!(
                    "{} · {} · channel {}",
                    m.installed.name(),
                    m.upstream.source.name(),
                    m.upstream.channel
                )
            })
            .unwrap_or_default(),
    };
    let mut view = UpdateView {
        who,
        method: row.method.clone(),
        restore: row.restore.clone(),
        ages,
        form: None,
        recheck: None,
        none: None,
        not_working: store
            .not_working_since(&r.id)?
            .map(|since| format!("Not working since {}. {NOT_WORKING_NEXT}", fmt_time(since))),
        row_restore: None,
        approvals,
    };
    if view.not_working.is_some() {
        let offer = store.row_restore(&r.id)?;
        view.row_restore = Some(RowRestoreView {
            record_id: r.id.clone(),
            offer: offer
                .offer
                .as_ref()
                .and_then(|o| serde_json::to_string(o).ok())
                .unwrap_or_default(),
            label: match &offer.target_version {
                Some(t) => format!("Restore the backup kept before the update to {t}"),
                None => "Restore".into(),
            },
            why_not: offer
                .refused
                .map(|w| format!("Restore is not offered: {w}."))
                .unwrap_or_default(),
        });
    }
    match row.control {
        Control::Update(b) => {
            status.class = "upd";
            status.icon = "▲";
            status.label = "Update available";
            let item = format!(
                "{}.{}.{}.{}.{}",
                b.enrolment_rev,
                b.installed.observation,
                b.upstream.observation,
                b.card_sha256,
                r.id
            );
            view.form = Some(UpdateForm {
                click_id: crate::auth::random_hex(16)?,
                record_id: r.id.clone(),
                catalog_rev,
                card_sha256: b.card_sha256,
                enrolment_rev: b.enrolment_rev,
                installed_obs: b.installed.observation,
                upstream_obs: b.upstream.observation,
                target: b.target_version,
                item,
            });
        }
        Control::Recheck(why) => {
            status.class = "cant";
            status.icon = "×";
            status.label = "Can't verify";
            view.recheck = Some(why);
        }
        Control::Nothing(why) => {
            if !scope.in_scope(&r.id) {
                status.label = "Not monitored";
            } else if row.up_to_date {
                status.class = "none";
                status.icon = "●";
                status.label = "No newer in channel";
            }
            view.none = Some(why);
        }
    }
    Ok((view, status))
}

pub(crate) struct SystemPackageView {
    pub name: String,
    pub installed: String,
    pub candidate: String,
    pub units: String,
    pub origin_note: String,
}

pub(crate) struct SystemForm {
    pub click_id: String,
    pub host_id: String,
    pub enrolment_rev: i64,
    pub vector_seq: i64,
    pub catalog_rev: i64,
    pub tracked_sha256: String,
    pub selected: Vec<String>,
    pub restart_text: String,
}

pub(crate) struct SystemRowView {
    pub host_id: String,
    pub title: String,
    pub observed: String,
    pub packages: Vec<SystemPackageView>,
    pub form: Option<SystemForm>,
    pub why_not: Option<String>,
    pub last: Option<String>,
    pub last_batch: Option<String>,
    pub holdback: Option<SystemForm>,
}

fn restart_text(units: &[String]) -> String {
    if units.is_empty() {
        "The update restarts no tracked unit.".into()
    } else {
        format!(
            "The update restarts these tracked units afterwards: {}.",
            units.join(", ")
        )
    }
}

pub(crate) fn system_view(
    store: &Store,
    cat: &Catalog,
    host_id: &str,
    catalog_rev: i64,
    now: DateTime<Utc>,
) -> Result<Option<SystemRowView>, WebError> {
    let Some(v) = store.latest_system_vector(host_id)? else {
        return Ok(None);
    };
    let tracked = match store.system_tracked(cat, host_id) {
        Err(ud_store::StoreError::Corrupt(_)) => return Ok(None),
        t => t?,
    };
    let units_of = |p: &str| -> Vec<String> {
        let mut u: Vec<String> = tracked
            .iter()
            .filter(|t| t.packages.iter().any(|x| x == p))
            .filter_map(|t| t.unit.clone())
            .collect();
        u.sort();
        u.dedup();
        u
    };
    let packages: Vec<SystemPackageView> = v
        .vector
        .pending
        .iter()
        .map(|p| SystemPackageView {
            name: p.package.clone(),
            installed: p.installed.clone(),
            candidate: p.candidate.clone(),
            units: units_of(&p.package).join(", "),
            origin_note: if p.origin.established() {
                String::new()
            } else {
                "its candidate's origin is not established".into()
            },
        })
        .collect();
    let n = packages.len();
    let observed = format!(
        "Packages read {} ago (vector {}).",
        age_text(now - v.observed_at),
        v.seq
    );
    let last_run = store.latest_system_run(host_id)?;
    let mut view = SystemRowView {
        host_id: host_id.to_owned(),
        title: match &v.unusable {
            Some(_) => "System packages: no usable vector".into(),
            None if n == 0 => "System packages: none pending".into(),
            None => format!("System packages: {n} pending"),
        },
        observed,
        packages,
        form: None,
        why_not: None,
        last: last_run.as_ref().map(|r| match (&r.outcome, &r.detail) {
            (Some(o), Some(d)) => format!("Last run: {}: {d}", outcome_text(o)),
            (Some(o), None) => format!("Last run: {}", outcome_text(o)),
            _ => format!("Last run: {}", r.state),
        }),
        last_batch: last_run.as_ref().map(|r| r.batch_id.clone()),
        holdback: None,
    };
    let enrolment = crate::view::shown_enrolment(store, host_id)?;
    if enrolment
        .as_ref()
        .is_some_and(|e| !e.enrolment.capability.wrapper_trusted)
    {
        view.why_not = Some("The host has no trusted root wrapper.".into());
        return Ok(Some(view));
    }
    if let Some(why) = &v.unusable {
        view.why_not = Some(format!(
            "The host's packages give no usable vector: {why}. Nothing can be clicked until \
             a check reads a usable one."
        ));
        return Ok(Some(view));
    }
    if n == 0 {
        return Ok(Some(view));
    }
    let why_not = match &enrolment {
        None => Some("The host has no enrolment record.".to_owned()),
        Some(e) if e.rev != v.enrolment_rev => {
            Some("The host was enrolled again since its packages were read; run a check.".into())
        }
        Some(e) if !e.enrolment.accounts.iter().any(|a| a.dedicated) => {
            Some("The host has no dedicated account.".into())
        }
        Some(_) if now - v.observed_at > Freshness::product_default().approval => Some(format!(
            "The host's packages were read {} ago; run a check first.",
            age_text(now - v.observed_at)
        )),
        Some(_)
            if last_run
                .as_ref()
                .is_some_and(|r| r.state != ud_store::RUN_ENDED) =>
        {
            Some("A run of this row has not ended yet.".into())
        }
        Some(_) => None,
    };
    if let Some(w) = why_not {
        view.why_not = Some(w);
        return Ok(Some(view));
    }
    let rev = enrolment.map_or(0, |e| e.rev);
    let form =
        |selected: Vec<String>, excluded: &[String]| -> Result<Option<SystemForm>, WebError> {
            let Ok(sel) = ud_core::system::Selection::of(v.seq, &v.vector, excluded) else {
                return Ok(None);
            };
            let units = ud_core::system::restartable_of(&sel, &tracked);
            Ok(Some(SystemForm {
                click_id: crate::auth::random_hex(16)?,
                host_id: host_id.to_owned(),
                enrolment_rev: rev,
                vector_seq: v.seq,
                catalog_rev,
                tracked_sha256: ud_core::system::tracked_sha256(&tracked),
                selected,
                restart_text: restart_text(&units),
            }))
        };
    view.form = form(Vec::new(), &[])?;
    if let Some(b) = last_run
        .as_ref()
        .filter(|r| r.outcome.as_deref() == Some(ud_exec::driver::NEEDS_DECISION))
        .and_then(|r| r.blocked.as_ref())
        .filter(|b| !b.held_back.is_empty())
        && b.held_back.iter().all(|p| v.vector.get(p).is_some())
    {
        let selected: Vec<String> = v
            .vector
            .pending
            .iter()
            .filter(|p| !b.held_back.contains(&p.package))
            .map(|p| p.package.clone())
            .collect();
        view.holdback = form(selected, &b.held_back)?;
    }
    Ok(Some(view))
}

// --- Click batches ----------------------------------------------------------

pub(crate) struct ClickBatchRow {
    pub batch_id: String,
    pub created: String,
    pub items: i64,
}

/// The click batches, newest first, for the Batches page.
pub(crate) fn click_batch_rows(store: &Store) -> Result<Vec<ClickBatchRow>, WebError> {
    Ok(store
        .click_batches()?
        .into_iter()
        .map(|(batch_id, at, items)| ClickBatchRow {
            batch_id,
            created: fmt_time(at),
            items,
        })
        .collect())
}

/// One desk verification of an item (14.5 step 4): the desk's verdict.
struct VerifyView {
    /// What it checked against: the target, or the version a restore
    /// should have put back.
    what: String,
    passed: bool,
    failures: Vec<String>,
}

/// What Pi reported in one step (`ud_item_report`): a claim, never the
/// desk's verdict.
struct ClaimView {
    step: String,
    outcome: String,
    summary: String,
    /// The desk's own driver's report (PLAN Task 33 Batch 1): the desk's
    /// record, not a model's claim.
    desk: bool,
}

struct ClickItemView {
    item_id: String,
    name: String,
    host: String,
    account: String,
    installed: String,
    target: String,
    /// The item's state, as the owner reads it.
    state: String,
    /// More about it: the run's reason or outcome detail, redacted.
    detail: String,
    /// The item needs the owner's decision: its lock is quarantined (an
    /// uncertain run, an end that keeps the lock, or a signed root request
    /// that may still start).
    needs_decision: bool,
    /// Its quarantined holds, each with the owner's **Lift quarantine…**
    /// (DESIGN 5.2; audit A-M3). The rest of the item's decision is Task
    /// 29's panel.
    holds: Vec<HoldControl>,
    /// The run is running and not yet stopped: **Stop** is offered.
    stoppable: bool,
    verifications: Vec<VerifyView>,
    claims: Vec<ClaimView>,
    /// Some claim is a model's (Pi's), so the page says what a claim is.
    pi_claims: bool,
    /// The incident record a failed verification saved (PLAN Task 33
    /// Batch 1; DESIGN 15.2.8 step 5), in one line.
    incident: Option<String>,
    incomplete_packages: bool,
}

/// One quarantined hold of a clicked item, as the owner's recovery
/// decision names it (PLAN Task 33 Batch 2): **Restore** where the run
/// recorded a backup, and **Accept the host as it is**.
struct HoldControl {
    hold_id: i64,
    generation: i64,
    resource: String,
    since: String,
    restorable: bool,
    archives: String,
}

#[derive(Template)]
#[template(path = "click_batch.html")]
struct ClickBatchPage {
    c: Chrome,
    batch_id: String,
    created: String,
    expires: String,
    items: Vec<ClickItemView>,
    /// An item runs, is being taken up, or waits to start, and the desk
    /// performs updates: **Stop batch** is offered (owner decision 47).
    batch_stoppable: bool,
    /// An item runs, is being taken up, or waits to start: the page follows
    /// it until it ends or awaits the owner (review P409).
    refresh: bool,
}

/// An outcome as the owner reads it (DESIGN 14.5 *Outcomes*, 14.1 item 6).
fn outcome_text(outcome: &str) -> String {
    match outcome {
        ud_exec::run::UPDATED => "updated",
        ud_exec::run::FAILED_RESTORED => "failed, restored",
        ud_exec::run::FAILED_NOT_RESTORED => "failed, not restored",
        ud_exec::run::BACKUP_FAILED => "not started: backup failed",
        ud_exec::run::BACKUP_FAILED_SERVICE_NOT_RESTARTED => "backup failed, service not restarted",
        ud_exec::run::STOPPED => "stopped",
        ud_exec::run::STOPPED_AFTER_CHANGE => "stopped after change",
        ud_exec::run::SKIPPED_HOST => "skipped",
        ud_exec::prestart::NOT_STARTED => "not started",
        ud_exec::prestart::ALREADY_UP_TO_DATE => "already up to date",
        ud_exec::prestart::CHANGED_SINCE_CLICK => "not started: changed since the click",
        ud_exec::driver::ORIGIN_CHANGED => "not run: origin changed since the click",
        ud_exec::driver::NEEDS_DECISION => "needs your decision: nothing was changed",
        ud_exec::driver::EXCLUDED_NEEDED => "not run: excluded package needed",
        ud_store::EXPIRED_NOT_STARTED => "expired, not started",
        ud_store::STOPPED_NOT_STARTED => "not started: stopped by the owner",
        other => other,
    }
    .to_owned()
}

/// The step a running item is in, from its record's latest step row.
fn step_text(steps: &[ud_store::RunStep]) -> String {
    let Some((kind, v)) = steps
        .iter()
        .rev()
        .filter(|s| s.kind != ud_store::STEP_COVERED && s.kind != ud_store::STEP_TRANSPORT)
        .find_map(|s| {
            serde_json::from_str::<serde_json::Value>(&s.detail_json)
                .ok()
                .map(|v| (s.kind.as_str(), v))
        })
    else {
        return "running: pre-start checks done".into();
    };
    let ended = v["phase"] == "ended";
    // PLAN Task 33 Batch 1: the desk's own driver's step is the desk's.
    let desk = v["desk_driver"] == true;
    let what = match kind {
        ud_store::STEP_INVENTORY => "reading the package inventory",
        ud_store::STEP_BACKUP if ended => "backed up",
        ud_store::STEP_BACKUP => "backing up",
        ud_store::STEP_UPDATE if ended && desk => "the desk's update step ended; it verifies",
        ud_store::STEP_UPDATE if desk => "the desk is updating",
        ud_store::STEP_UPDATE if ended => "Pi's update step ended; the desk verifies",
        ud_store::STEP_UPDATE => "Pi is updating",
        ud_store::STEP_ORIGIN => "the candidates' origins read again",
        ud_store::STEP_CAPTURE => "the incident record saved; restoring next",
        ud_store::STEP_VERIFY => "the desk verified",
        ud_store::STEP_FIX if ended => "Pi's fix attempt ended; the desk verifies",
        ud_store::STEP_FIX => "Pi is trying a fix",
        ud_store::STEP_RESTORE => "restoring",
        ud_store::STEP_DISCARD => "restored; setting aside what the restore replaced",
        other => other,
    };
    format!("running: {what}")
}

/// An incident record in one line: its id, whether it is partial, and
/// each part not collected with why (PLAN Task 33 Batch 1).
fn incident_line(x: &ud_store::StoredIncident, shown: &dyn Fn(&str) -> String) -> String {
    let Ok(r) = serde_json::from_str::<ud_core::incident::IncidentRecord>(&x.record_json) else {
        return format!(
            "Incident record {} saved; it could not be read back.",
            x.incident_id
        );
    };
    let missing: Vec<String> = r
        .parts
        .iter()
        .filter(|p| p.state != ud_core::incident::PartState::Collected)
        .map(|p| {
            let how = match p.state {
                ud_core::incident::PartState::Failed => "failed",
                _ => "not attempted",
            };
            match &p.reason {
                Some(why) => format!("{} {how} ({})", p.name, shown(why)),
                None => format!("{} {how}", p.name),
            }
        })
        .collect();
    let mut s = format!("Incident record {} saved before the restore", r.incident_id);
    if missing.is_empty() {
        s.push_str(", complete.");
    } else {
        s.push_str(&format!(", partial: {}.", missing.join("; ")));
    }
    s
}

fn incomplete_packages(
    commands: &[ud_store::CommandRow],
    incident: Option<&ud_core::incident::IncidentRecord>,
) -> bool {
    use ud_exec::commands::CommandResult;
    use ud_root_proto::Refusal;
    let last = commands.iter().rev().find_map(|c| {
        let CommandResult::Root(r) = serde_json::from_str(c.result_json.as_deref()?).ok()? else {
            return None;
        };
        let o = r.outcome?;
        let restore = o.verb == "restore" && o.effect_set.is_some();
        let updates = matches!(
            o.verb.as_str(),
            "apt-upgrade" | "apt-install" | "apt-upgrade-system"
        );
        (o.changed && (restore || updates)).then_some((updates, o))
    });
    let Some((updates, o)) = last else {
        return false;
    };
    let Some(refused) = o.refused else {
        return false;
    };
    let audit = incident
        .and_then(|r| r.part("host"))
        .and_then(|p| p.data["dpkg_audit"].as_str());
    match audit {
        Some(text) if updates => !text.trim().is_empty(),
        _ => matches!(
            refused.code,
            Refusal::AptFailed
                | Refusal::AptLocked
                | Refusal::AptTransactionMismatch
                | Refusal::DpkgPendingWork
                | Refusal::HostChanged
                | Refusal::LockNotHeld
                | Refusal::AcceptanceUnknown
        ),
    }
}

/// The desk's verifications and Pi's claims, from the run's record.
fn record_views(
    steps: &[ud_store::RunStep],
    shown: &dyn Fn(&str) -> String,
) -> (Vec<VerifyView>, Vec<ClaimView>) {
    let mut verifications = Vec::new();
    let mut claims = Vec::new();
    for s in steps {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&s.detail_json) else {
            continue;
        };
        match s.kind.as_str() {
            ud_store::STEP_VERIFY => {
                let what = match (
                    v["expect"]["target"].as_str(),
                    v["expect"]["restored"].as_str(),
                ) {
                    (Some(t), _) => format!("the update, against the target {t}"),
                    // Not the version before: the click read it, and the
                    // page is shown in no-password viewing too (review
                    // P244-C2).
                    (_, Some(_)) => "the restore, against the version before the run".into(),
                    _ => "the item".into(),
                };
                verifications.push(VerifyView {
                    what: shown(&what),
                    passed: v["passed"] == true,
                    failures: v["failures"]
                        .as_array()
                        .map(|a| a.iter().filter_map(|f| f.as_str()).map(shown).collect())
                        .unwrap_or_default(),
                });
            }
            ud_store::STEP_UPDATE | ud_store::STEP_FIX if v["phase"] == "ended" => {
                claims.push(ClaimView {
                    step: if s.kind == ud_store::STEP_UPDATE {
                        "update step".into()
                    } else {
                        "fix attempt".into()
                    },
                    outcome: shown(v["report"]["outcome"].as_str().unwrap_or_default()),
                    summary: shown(v["report"]["summary"].as_str().unwrap_or_default()),
                    desk: v["desk_driver"] == true,
                });
            }
            _ => {}
        }
    }
    (verifications, claims)
}

/// A click batch (PLAN Task 27b; Task 28 Part C2): what the click fixed
/// for each item, and how its run stands: pending, running and its step,
/// its outcome, or *needs decision*; the desk's verifications, its
/// verdict; and Pi's reports, shown apart as claims. Every text from the
/// run's record passes the redactor again (DESIGN 9.4), so a key saved
/// after the record was written is not shown.
pub(crate) fn click_batch_page(
    state: &crate::AppState,
    c: Chrome,
    s: &ClickSnapshot,
) -> Result<String, WebError> {
    let store = state.store();
    let redactor = state.redactor().clone();
    let shown = move |t: &str| redactor.redact(t);
    let waiting = crate::pi_runs::waiting_reason(state);
    let expires = s.created_at + ud_core::update_row::expiry();
    // Past its 6 hours an item not taken up is expired, whatever the desk
    // has recorded yet (its next pass records it; review P216-C3).
    let expired = state.0.clock.now_utc() >= expires;
    // The batch's active holds; the quarantined ones are what the owner's
    // lift names (audit A-M3).
    let active: Vec<ud_store::Hold> = store
        .active_holds()?
        .into_iter()
        .filter(|h| h.batch_id == s.batch_id)
        .collect();
    let mut batch_stoppable = false;
    let mut refresh = false;
    let mut items = Vec::new();
    for i in &s.items {
        let name = if i.system.is_some() {
            format!("System packages on {}", i.host_id)
        } else {
            store
                .catalog_at(i.catalog_rev)
                .ok()
                .and_then(|cat| cat.record(&i.record_id).map(|r| r.name.clone()))
                .unwrap_or_else(|| i.record_id.clone())
        };
        let run = store.item_run(&s.batch_id, &i.item_id)?;
        // A claimed run a restart left resumes: shown as pending (owner
        // decision 46).
        let resumes = match &run {
            Some(r) => store.run_resumes(&r.run_id)?,
            None => false,
        };
        let steps = match &run {
            Some(r) => store.run_steps(&r.run_id)?,
            None => Vec::new(),
        };
        let (verifications, claims) = record_views(&steps, &shown);
        let pi_claims = claims.iter().any(|c| !c.desk);
        let saved = match &run {
            Some(r) => store.incident_of_run(&r.run_id)?,
            None => None,
        };
        let incident = saved.as_ref().map(|x| incident_line(x, &shown));
        let incomplete_packages = match &run {
            Some(r) if r.state == ud_store::RUN_ENDED || r.state == ud_store::RUN_UNCERTAIN => {
                let record = saved
                    .as_ref()
                    .and_then(|x| serde_json::from_str(&x.record_json).ok());
                incomplete_packages(&store.run_commands(&r.run_id)?, record.as_ref())
            }
            _ => false,
        };
        let detail = run
            .as_ref()
            .and_then(|r| r.detail.as_deref())
            .map(&shown)
            .unwrap_or_default();
        // Review P330-1: a run with terminal mismatch evidence offers no
        // Restore, only Accept.
        let (restorable, archives) = match &run {
            Some(r) => (
                store.restore_refusal(&r.run_id)?.is_none(),
                store.archives_refusal(&r.run_id, &i.item_key)?,
            ),
            None => (false, None),
        };
        let holds: Vec<HoldControl> = active
            .iter()
            .filter(|h| h.item_id == i.item_id && h.state == "quarantined")
            .map(|h| HoldControl {
                hold_id: h.hold_id,
                generation: h.quarantine_gen.unwrap_or(0),
                resource: h.resource.clone(),
                since: fmt_time(h.since),
                restorable,
                archives: archives.clone().unwrap_or_default(),
            })
            .collect();
        let shown_run = if resumes { None } else { run.as_ref() };
        let (state_text, detail, stoppable) = match shown_run {
            None if expired => (
                outcome_text(ud_store::EXPIRED_NOT_STARTED),
                ud_store::EXPIRED_DETAIL.to_owned(),
                false,
            ),
            None => {
                batch_stoppable = true;
                refresh = true;
                (
                    "pending".to_owned(),
                    match (&waiting, resumes) {
                        (Some(w), _) => format!("not started; waiting: {}", shown(w)),
                        (None, true) => {
                            "not started; the desk restarted before it began, so it is taken \
                             up again"
                                .to_owned()
                        }
                        (None, false) => "not started".to_owned(),
                    },
                    false,
                )
            }
            Some(r) if r.state == ud_store::RUN_CLAIMED => {
                let stopping = r.stop_requested_at.is_some();
                batch_stoppable |= !stopping;
                refresh = true;
                (
                    if stopping { "stopping" } else { "starting" }.to_owned(),
                    "the desk checks the host, the account and the installed version".to_owned(),
                    false,
                )
            }
            Some(r) if r.state == ud_store::RUN_RUNNING => {
                let stopping = r.stop_requested_at.is_some();
                batch_stoppable |= !stopping;
                refresh = true;
                (
                    if stopping {
                        "stopping".to_owned()
                    } else {
                        step_text(&steps)
                    },
                    String::new(),
                    !stopping,
                )
            }
            // Uncertain: the owner decides while the lock is quarantined
            // (every writer of the state quarantines it in the same
            // transaction). With no lock of the item active any more, its
            // record stays uncertain (Task 29's panel reports it).
            Some(r) if r.state == ud_store::RUN_UNCERTAIN && !holds.is_empty() => {
                ("needs decision".to_owned(), detail, false)
            }
            Some(r) if r.state == ud_store::RUN_UNCERTAIN => {
                let released = !active.iter().any(|h| h.item_id == i.item_id);
                let note = "its lock was released";
                let detail = match (released, detail.is_empty()) {
                    (false, _) => detail,
                    (true, true) => note.to_owned(),
                    (true, false) => format!("{detail}; {note}"),
                };
                ("uncertain".to_owned(), detail, false)
            }
            Some(r) => (
                outcome_text(r.outcome.as_deref().unwrap_or_default()),
                detail,
                false,
            ),
        };
        let needs_decision = !holds.is_empty();
        // Reviews P246-C2, P248-C2: a historical snapshot's value an
        // assistant card recorded before the provenance rule is not shown,
        // nor any text its run stored from reads (the run's detail, the
        // desk's verification failures).
        let shown = store.installed_shown(i.installed.observation)?;
        let mask = |t: String| {
            if t.is_empty() {
                t
            } else {
                ud_core::checker::shown_or_masked(shown, t)
            }
        };
        let verifications = verifications
            .into_iter()
            .map(|mut v| {
                v.failures = v.failures.into_iter().map(&mask).collect();
                v
            })
            .collect();
        items.push(ClickItemView {
            item_id: i.item_id.clone(),
            name,
            host: i.host_id.clone(),
            account: i.account.clone(),
            installed: ud_core::checker::shown_or_masked(shown, i.installed.version.clone()),
            target: i.target_version.clone(),
            state: state_text,
            detail: mask(detail),
            needs_decision,
            holds,
            stoppable,
            verifications,
            claims,
            pi_claims,
            incident,
            incomplete_packages,
        });
    }
    Ok(ClickBatchPage {
        c,
        batch_id: s.batch_id.clone(),
        created: fmt_time(s.created_at),
        expires: fmt_time(expires),
        items,
        batch_stoppable: batch_stoppable && state.pi_updates(),
        refresh,
    }
    .render()?)
}
