//! Review and Batches pages (DESIGN 4.4, 5, 11; PLAN Task 12).
//!
//! Review shows every input the approval hashes before Approve is
//! possible. Batches keeps claims (step output, exit codes, owner
//! statements) apart from observations (verification and advisory checks).

use std::collections::BTreeSet;

use askama::Template;
use chrono::{DateTime, Utc};
use ud_core::plan::{
    Candidate, CollateralParser, GuaranteeName, PlanItem, ProbeSpec, RenderedPlan, StepEnv,
};
use ud_core::snapshot::{STOP_CONDITIONS, Snapshot};
use ud_core::version::is_major_bump;
use ud_store::{BatchSummary, Hold, ItemRow, Store};

use crate::errors::WebError;
use crate::view::{Chrome, fmt_time};

fn env_text(e: &StepEnv) -> String {
    format!(
        "PATH={} · LANG={} · HOME={} · runs from /",
        e.path,
        e.lang,
        e.home.as_deref().unwrap_or("(unset)")
    )
}

// Text built only from catalog values goes through these helpers, which
// the catalog-text check (`view::catalog_texts`) calls too.

pub(crate) fn argv_text(argv: &[String]) -> String {
    serde_json::to_string(argv).unwrap_or_default()
}

pub(crate) fn http_get_text(template: &str, url: &str, pointer: &str) -> String {
    format!("{template}: GET {url} · pointer {pointer}")
}

pub(crate) fn review_host_text(host_id: &str, transport: &str) -> String {
    format!("{host_id} ({transport})")
}

pub(crate) fn revalidation_text(r: &ud_core::plan::Revalidation) -> String {
    format!(
        "{} · scheme {} · channel {} · pin {}",
        serde_json::to_string(&r.adapter).unwrap_or_default(),
        r.scheme,
        r.channel,
        r.constraint.as_deref().unwrap_or("none")
    )
}

pub(crate) fn members_text<'a>(
    members: impl Iterator<Item = (&'a str, Option<&'a str>)>,
) -> String {
    members
        .map(|(id, name)| format!("{id} (listed as {})", name.unwrap_or("no name")))
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) fn list_text(items: &[String]) -> String {
    items.join(", ")
}

pub(crate) fn source_json(s: &ud_core::pair::StepSource) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

fn probe_text(p: &ProbeSpec) -> String {
    match p {
        ProbeSpec::Argv {
            template,
            argv,
            parser,
            stream,
            env,
        } => format!(
            "{template}: {} · reads {} · parser {} · {}",
            argv_text(argv),
            match stream {
                ud_core::templates::Stream::Stdout => "stdout",
                ud_core::templates::Stream::Stderr => "stderr",
            },
            serde_json::to_string(parser).unwrap_or_default(),
            env_text(env)
        ),
        ProbeSpec::HttpGet {
            template,
            url,
            pointer,
        } => http_get_text(template, url, pointer),
    }
}

fn guarantee_text(g: Option<GuaranteeName>) -> &'static str {
    match g {
        Some(GuaranteeName::Enforced) => "Artifact bytes fixed.",
        Some(GuaranteeName::EnforcedTopLevel) => {
            "Top-level artifact fixed; dependencies are resolved by the package manager at install time and are not frozen."
        }
        Some(GuaranteeName::IndexChecked) => {
            "Package bytes can change after approval with this method."
        }
        Some(GuaranteeName::VersionOnly) => "Artifact can't be frozen with this method.",
        Some(GuaranteeName::Unpinned) => "Unpinned: installs whatever is current at run time.",
        None => "No update method.",
    }
}

pub(crate) struct UnpinnedView {
    pub candidate: String,
    pub revalidation: String,
    pub collateral: String,
    pub members: String,
    pub resources: String,
    pub source: String,
    pub attestation: String,
}

pub(crate) struct ReviewItem {
    pub record_id: String,
    pub name: String,
    pub not_ready: String,
    /// `(label, value)` lines describing the destination.
    pub destination: Vec<(&'static str, String)>,
    pub installed: String,
    pub target: String,
    pub guarantee: &'static str,
    pub steps: Vec<(String, String, String, String)>,
    pub artifact: Vec<(&'static str, String)>,
    pub installed_probe: String,
    pub verify_probe: String,
    /// The frozen Node engine check (owner decision 16): `(requirement and
    /// Node, probe)`.
    pub engine: Option<(String, String)>,
    pub restarts: String,
    pub coordination: Vec<String>,
    /// The major target the owner still has to accept, or `None`.
    pub major_needed: Option<String>,
    pub major_accepted: bool,
    pub unpinned: Option<UnpinnedView>,
}

fn review_item(p: &PlanItem, accepted: &BTreeSet<(String, String)>) -> ReviewItem {
    let d = &p.destination;
    let mut destination = vec![("Host", review_host_text(&d.host_id, &d.transport))];
    if let Some(s) = &d.ssh_destination {
        destination.push(("SSH destination", s.clone()));
    }
    if let Some(k) = &d.host_key_fingerprint {
        destination.push(("Host key", k.clone()));
    }
    if let Some(i) = &d.identity_path {
        destination.push((
            "Identity",
            format!("{i} {}", d.identity_fingerprint.as_deref().unwrap_or("")),
        ));
    }
    destination.push((
        "Runs as",
        match (&d.effective_user, d.effective_uid) {
            (Some(u), Some(id)) => format!("{u} (uid {id})"),
            _ => "not observed".into(),
        },
    ));
    // Open remedy obligations (DESIGN 5.3 point 9): held with the item's
    // own resources, so a quarantine on any of them blocks it.
    if !p.inherited.is_empty() {
        destination.push((
            "Also holds",
            p.inherited
                .iter()
                .map(|o| o.resource.as_str())
                .collect::<Vec<_>>()
                .join(", "),
        ));
    }
    let mut artifact = Vec::new();
    if let Some(a) = &p.artifact {
        artifact.push(("SHA-512", a.sha512.clone()));
        artifact.push(("Size", format!("{} bytes", a.size)));
        artifact.push(("Registry integrity", a.integrity.clone()));
        artifact.push(("Stored at", a.path.clone()));
        artifact.push(("From", a.tarball_url.clone()));
    }
    let scheme = p
        .scheme
        .as_deref()
        .and_then(|s| serde_json::from_value(serde_json::Value::String(s.to_owned())).ok());
    let major = match (scheme, &p.installed_version, &p.target_version) {
        (Some(s), Some(i), Some(t)) if is_major_bump(s, i, t) => Some(t.clone()),
        _ => None,
    };
    let major_accepted = major
        .as_ref()
        .is_some_and(|t| accepted.contains(&(p.record_id.clone(), t.clone())));
    let unpinned = p.unpinned.as_ref().map(|u| UnpinnedView {
        candidate: match &u.candidate {
            Candidate::ByConstruction { version } => format!("by construction: {version}"),
            Candidate::Probe { probe } => probe_text(probe),
        },
        revalidation: revalidation_text(&u.revalidation),
        collateral: format!(
            "{}: {} · {} · covers {} · {}",
            u.collateral.template,
            argv_text(&u.collateral.argv),
            match &u.collateral.parser {
                CollateralParser::Listing {
                    line_regex,
                    end_marker,
                } => format!(
                    "line pattern {line_regex}{}",
                    end_marker
                        .as_deref()
                        .map(|m| format!(" · ends with {m}"))
                        .unwrap_or_default()
                ),
                CollateralParser::PipListEnvelope => "Python metadata envelope".into(),
            },
            u.collateral.scope,
            env_text(&u.collateral.env)
        ),
        members: members_text(
            u.effect_members
                .iter()
                .map(|m| (m.record_id.as_str(), m.listing_name.as_deref())),
        ),
        resources: list_text(&u.resources),
        source: u
            .source
            .as_ref()
            .map(source_json)
            .unwrap_or_else(|| "not declared".into()),
        attestation: u.pair_attestation.clone().unwrap_or_default(),
    });
    ReviewItem {
        record_id: p.record_id.clone(),
        name: p.name.clone(),
        not_ready: p.not_ready.clone().unwrap_or_default(),
        destination,
        installed: match (&p.installed_version, &p.installed_obs) {
            (Some(v), Some(o)) => format!(
                "{v} · observed {}{}",
                fmt_time(o.observed_at),
                o.observed_path
                    .as_deref()
                    .map(|p| format!(" at {p}"))
                    .unwrap_or_default()
            ),
            (Some(v), None) => v.clone(),
            _ => "unknown".into(),
        },
        target: p.target_version.clone().unwrap_or_else(|| "—".into()),
        guarantee: guarantee_text(p.guarantee),
        steps: p
            .steps
            .iter()
            .map(|s| {
                (
                    s.template.clone(),
                    argv_text(&s.argv),
                    env_text(&s.env),
                    s.resource.clone().unwrap_or_default(),
                )
            })
            .collect(),
        artifact,
        installed_probe: p
            .probes
            .installed
            .as_ref()
            .map(probe_text)
            .unwrap_or_default(),
        verify_probe: p.probes.verify.as_ref().map(probe_text).unwrap_or_default(),
        engine: p.engine.as_ref().map(|e| {
            (
                format!(
                    "requires {}; npm runs on Node {} at {}",
                    e.requirement, e.node_version, e.node_path
                ),
                probe_text(&e.probe),
            )
        }),
        restarts: if p.restart.is_empty() {
            "none".into()
        } else {
            list_text(&p.restart)
        },
        coordination: p.coordination_members.clone(),
        major_needed: major,
        major_accepted,
        unpinned,
    }
}

#[derive(Template)]
#[template(path = "review.html")]
struct ReviewPage {
    c: Chrome,
    plan_id: String,
    current: bool,
    rendered_at: String,
    catalog_rev: i64,
    items: Vec<ReviewItem>,
    any_ready: bool,
    /// A selectable item is unpinned: it cannot be supervised.
    any_unpinned: bool,
    stop_conditions: Vec<&'static str>,
}

pub(crate) fn review_page(
    store: &Store,
    c: Chrome,
    plan: &RenderedPlan,
    current: bool,
) -> Result<String, WebError> {
    let accepted = store.major_acceptances()?;
    let items: Vec<ReviewItem> = plan
        .items
        .iter()
        .map(|i| review_item(i, &accepted))
        .collect();
    Ok(ReviewPage {
        c,
        plan_id: plan.plan_id.clone(),
        current,
        rendered_at: fmt_time(plan.rendered_at),
        catalog_rev: plan.catalog_rev,
        any_ready: items.iter().any(|i| i.not_ready.is_empty()),
        any_unpinned: items
            .iter()
            .any(|i| i.not_ready.is_empty() && i.unpinned.is_some()),
        items,
        stop_conditions: STOP_CONDITIONS.to_vec(),
    }
    .render()?)
}

pub(crate) struct BatchRow {
    pub batch_id: String,
    pub state: String,
    pub approved_at: String,
    pub expires_at: String,
    pub stop_requested: bool,
}

pub(crate) struct HoldView {
    pub hold_id: i64,
    pub resource: String,
    pub batch_id: String,
    pub item_id: String,
    pub generation: i64,
    pub since: String,
}

fn hold_view(h: &Hold) -> HoldView {
    HoldView {
        hold_id: h.hold_id,
        resource: h.resource.clone(),
        batch_id: h.batch_id.clone(),
        item_id: h.item_id.clone(),
        generation: h.quarantine_gen.unwrap_or(0),
        since: fmt_time(h.since),
    }
}

#[derive(Template)]
#[template(path = "batches.html")]
struct BatchesPage {
    c: Chrome,
    batches: Vec<BatchRow>,
    quarantined: Vec<HoldView>,
    /// With `--pi-updates`, the click batches (PLAN Task 27b); `None`
    /// without the switch.
    clicks: Option<Vec<crate::view_updates::ClickBatchRow>>,
}

pub(crate) fn batches_page(
    store: &Store,
    c: Chrome,
    list: &[BatchSummary],
    pi_updates: bool,
) -> Result<String, WebError> {
    let clicks = if pi_updates {
        Some(crate::view_updates::click_batch_rows(store)?)
    } else {
        None
    };
    let quarantined = store
        .active_holds()?
        .iter()
        .filter(|h| h.state == "quarantined")
        .map(hold_view)
        .collect();
    Ok(BatchesPage {
        c,
        batches: list
            .iter()
            .map(|b| BatchRow {
                batch_id: b.batch_id.clone(),
                state: b.state.clone(),
                approved_at: fmt_time(b.approved_at),
                expires_at: fmt_time(b.expires_at),
                stop_requested: b.stop_requested,
            })
            .collect(),
        quarantined,
        clicks,
    }
    .render()?)
}

/// What an event is (DESIGN 5.5): claims are what a step or the owner
/// said; observations come from independent probes.
fn event_class(kind: &str) -> &'static str {
    match kind {
        "verified_installed" | "verify_mismatch" | "verify_unavailable" | "observation"
        | "quiescence" => "Observation",
        "lift" | "resolved" => "Owner claim",
        "agent_note" | "agent_needs_decision" => "Assistant report",
        "step_done" | "step_failed" | "dispatched" => "Step output",
        _ => "Status",
    }
}

pub(crate) struct ItemView {
    pub item_id: String,
    pub record_id: String,
    pub state: String,
    pub detail: String,
    pub needs_decision: bool,
    pub steps: Vec<String>,
    pub target: String,
}

pub(crate) struct EventView {
    pub item_id: String,
    pub at: String,
    pub class: &'static str,
    pub kind: String,
    pub detail: String,
}

#[derive(Template)]
#[template(path = "batch.html")]
struct BatchPage {
    c: Chrome,
    batch_id: String,
    state: String,
    approved_at: String,
    expires_at: String,
    stop_requested: bool,
    can_start: bool,
    can_stop: bool,
    /// Supervised by the assistant (DESIGN 5.3): what its binding is.
    supervision: Option<String>,
    can_supervise: bool,
    items: Vec<ItemView>,
    events: Vec<EventView>,
    holds: Vec<HoldView>,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn batch_page(
    store: &Store,
    c: Chrome,
    summary: &BatchSummary,
    snap: &Snapshot,
    rows: &[ItemRow],
    now: DateTime<Utc>,
) -> Result<String, WebError> {
    let items = rows
        .iter()
        .filter(|r| r.state != "member")
        .map(|r| {
            let it = snap.items.iter().find(|i| i.item_id == r.item_id);
            ItemView {
                item_id: r.item_id.clone(),
                record_id: r.record_id.clone(),
                state: r.state.clone(),
                detail: r.detail.clone().unwrap_or_default(),
                needs_decision: r.state == "needs_decision",
                steps: it
                    .map(|i| i.steps.iter().map(|s| argv_text(&s.argv)).collect())
                    .unwrap_or_default(),
                target: it.map(|i| i.target.version.clone()).unwrap_or_default(),
            }
        })
        .collect();
    let events = store
        .item_events(&summary.batch_id)?
        .into_iter()
        .map(|(item_id, at, kind, detail)| EventView {
            item_id,
            at: fmt_time(at),
            class: event_class(&kind),
            kind,
            detail,
        })
        .collect();
    let holds = store
        .active_holds()?
        .iter()
        .filter(|h| h.batch_id == summary.batch_id && h.state == "quarantined")
        .map(hold_view)
        .collect();
    let startable =
        summary.state == "approved" && now < summary.expires_at && !summary.stop_requested;
    let assisted = snap.executor == ud_core::snapshot::Executor::Assistant;
    let supervision = if assisted {
        Some(match store.delegation(&summary.batch_id)? {
            None => "Not started. Start supervised run gives it to the assistant session \
                     running now; it then advances one step each time the assistant asks."
                .to_owned(),
            Some((launch, false)) => format!(
                "Bound to assistant session {launch}: it advances one step each time the \
                 assistant asks. Stop revokes it."
            ),
            Some((launch, true)) => format!(
                "The delegation to assistant session {launch} was revoked: no later step is \
                 dispatched."
            ),
        })
    } else {
        None
    };
    Ok(BatchPage {
        c,
        batch_id: summary.batch_id.clone(),
        state: summary.state.clone(),
        approved_at: fmt_time(summary.approved_at),
        expires_at: fmt_time(summary.expires_at),
        stop_requested: summary.stop_requested,
        can_start: startable && !assisted,
        can_supervise: startable && assisted,
        supervision,
        can_stop: matches!(summary.state.as_str(), "approved" | "running")
            && !summary.stop_requested,
        items,
        events,
        holds,
    }
    .render()?)
}
