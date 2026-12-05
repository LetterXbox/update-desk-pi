//! View models and template rendering. Everything shown about a row comes
//! from `ud_core::status`; the page adds wording and grouping only.

use askama::Template;
use chrono::{DateTime, Utc};
use ud_core::catalog::{Catalog, Kind, Record, UpstreamAdapter};
use ud_core::evidence::{Axis, ObsState, Observation};
use ud_core::hosts::{HostSpec, Transport};
use ud_core::status::{AxisState, CantVerify, Decision, DisplayStatus, Freshness, derive};
use ud_core::templates::Template as Tmpl;
use ud_store::{Schedule, Scope, Store};

use crate::errors::WebError;

pub(crate) fn fmt_time(t: DateTime<Utc>) -> String {
    t.format("%Y-%m-%d %H:%M UTC").to_string()
}

#[derive(Template)]
#[template(path = "login.html")]
struct LoginPage<'a> {
    error: Option<&'a str>,
}

pub(crate) fn login_page(error: Option<&str>) -> Result<String, WebError> {
    Ok(LoginPage { error }.render()?)
}

/// Shared page header data.
pub(crate) struct Chrome {
    pub csrf: String,
    pub tab: &'static str,
    pub last_check: String,
    pub schedule_html: String,
    pub check_running: bool,
    pub panel: Panel,
    /// Shown only with a password: a trusted proxy owns sign-out (DESIGN
    /// 9.5), and without a password there is nothing to sign out of.
    pub sign_out: bool,
    /// No password and no proxy sign-in: the desk is for viewing only
    /// (owner decision 52), which every page says.
    pub view_only: bool,
}

/// The assistant panel on every owner page (DESIGN 11; PLAN Task 19).
pub(crate) struct Panel {
    /// A provider and a key are saved.
    pub configured: bool,
    pub model: String,
    /// What a new session states first (DESIGN 7.7).
    pub disclosure: String,
}

pub(crate) fn chrome(
    state: &crate::AppState,
    csrf: &str,
    tab: &'static str,
    running: bool,
    now: DateTime<Utc>,
) -> Result<Chrome, WebError> {
    let store: &Store = &state.0.store;
    let last_check = match store.last_check()? {
        None => "No check has run yet".to_owned(),
        Some(c) => match c.finished_at {
            Some(f) => format!(
                "Last check {} ({})",
                fmt_time(f),
                c.origin.replace('_', "-")
            ),
            None => format!("Check started {} — running", fmt_time(c.started_at)),
        },
    };
    let schedule = store.schedule()?;
    let schedule_html = match &schedule {
        Schedule::Unset { .. } => "Schedule: <b>not set</b>".to_owned(),
        Schedule::Daily {
            time_of_day,
            tz,
            enabled,
            ..
        } => {
            // Built from a validated time and an IANA zone name only.
            let next = if *enabled {
                ud_sched::next_due(&schedule, now)
                    .map(|t| format!(" · next {}", fmt_time(t)))
                    .unwrap_or_default()
            } else {
                " (disabled)".to_owned()
            };
            format!(
                "Schedule: <b>daily {} {}</b>{next}",
                time_of_day.format("%H:%M"),
                tz.name()
            )
        }
    };
    let panel = match store.current_config()? {
        Some(rev) if rev.credential.is_some() => Panel {
            configured: true,
            model: rev.model.clone(),
            disclosure: crate::assistant::disclosure(&rev),
        },
        _ => Panel {
            configured: false,
            model: String::new(),
            disclosure: String::new(),
        },
    };
    let mode = crate::auth::mode(state)?;
    Ok(Chrome {
        csrf: csrf.to_owned(),
        tab,
        last_check,
        schedule_html,
        check_running: running,
        panel,
        sign_out: mode == crate::auth::Mode::Password,
        view_only: mode == crate::auth::Mode::Open,
    })
}

#[derive(Template)]
#[template(path = "placeholder.html")]
struct PlaceholderPage<'a> {
    c: Chrome,
    title: &'a str,
    text: &'a str,
}

pub(crate) fn placeholder(c: Chrome, title: &str, text: &str) -> Result<String, WebError> {
    Ok(PlaceholderPage { c, title, text }.render()?)
}

/// The assistant settings shown on the Settings page.
pub(crate) struct SettingsView {
    /// How the owner signs in: `open`, `password` or `proxy` (DESIGN
    /// 14.13).
    pub auth_mode: &'static str,
    pub rev: i64,
    pub provider: String,
    pub model: String,
    pub base_url: String,
    pub origin: String,
    pub key: crate::routes::settings::KeyView,
    /// The last connection test, as shown; empty if there is none.
    pub last_test: String,
    /// The state directory's identity, adoption and restore events
    /// (DESIGN 5.7), as shown.
    pub state_events: Vec<String>,
}

/// One provider in the select.
struct ProviderOption {
    id: String,
    label: String,
    enabled: bool,
    /// `fixed`, `optional_override` or `required`.
    policy: &'static str,
    default_url: String,
    selected: bool,
}

#[derive(Template)]
#[template(path = "settings_assistant.html")]
struct SettingsPage {
    c: Chrome,
    v: SettingsView,
    providers: Vec<ProviderOption>,
    pi_version: String,
    /// The provider the saved key is bound to, by name.
    bound_name: String,
    /// What the billable test acknowledges (DESIGN 6.7); empty when there
    /// is nothing to test.
    test_disclosure: String,
    min_password_chars: usize,
}

pub(crate) fn settings_assistant(c: Chrome, v: SettingsView) -> Result<String, WebError> {
    use ud_assistant::providers::{BaseUrlPolicy, catalog};
    let cat = catalog();
    let providers = cat
        .providers
        .iter()
        .map(|p| ProviderOption {
            id: p.id.clone(),
            label: match &p.disabled {
                None => p.name.clone(),
                Some(why) => format!("{} — {why}", p.name),
            },
            enabled: p.enabled(),
            policy: match p.base_url {
                BaseUrlPolicy::Fixed => "fixed",
                BaseUrlPolicy::OptionalOverride => "optional_override",
                BaseUrlPolicy::Required => "required",
            },
            default_url: p
                .default_base_url
                .as_ref()
                .map(|b| b.canonical.clone())
                .unwrap_or_default(),
            selected: p.id == v.provider,
        })
        .collect();
    let bound_name = v
        .key
        .bound_provider
        .as_deref()
        .map(|id| cat.get(id).map_or(id.to_owned(), |p| p.name.clone()))
        .unwrap_or_default();
    let test_disclosure = match cat.get(&v.provider) {
        Some(p) if v.rev > 0 && v.key.state == "configured" && p.enabled() => format!(
            "This sends one short request to {} using {}. Your provider may charge for it.",
            p.name, v.model
        ),
        _ => String::new(),
    };
    Ok(SettingsPage {
        c,
        v,
        providers,
        pi_version: cat.pi_version.clone(),
        bound_name,
        test_disclosure,
        min_password_chars: crate::auth::MIN_PASSWORD_CHARS,
    }
    .render()?)
}

pub(crate) struct RowView {
    pub id: String,
    pub name: String,
    pub custom: bool,
    pub indent: bool,
    pub detail: String,
    pub installed: String,
    pub installed_struck: bool,
    pub installed_cap: String,
    pub latest: String,
    pub latest_cap: String,
    pub status_class: &'static str,
    pub status_icon: &'static str,
    pub status_label: &'static str,
    pub status_cap: String,
    pub selectable: bool,
    pub not_ready: String,
    /// With `--pi-updates`, a version-2 card's facts and its Update form
    /// (PLAN Task 27b).
    pub update: Option<crate::view_updates::UpdateView>,
}

pub(crate) struct GroupView {
    pub title: String,
    pub rows: Vec<RowView>,
    pub system: Option<crate::view_updates::SystemRowView>,
}

#[derive(Template)]
#[template(path = "inventory.html")]
struct InventoryPage {
    c: Chrome,
    chips: Vec<(&'static str, usize)>,
    coverage: Vec<String>,
    draft_scope: bool,
    no_catalog: bool,
    groups: Vec<GroupView>,
    other: Vec<RowView>,
    catalog_rev: i64,
    drafts: Vec<DraftView>,
    /// Older drafts beyond those shown.
    drafts_more: usize,
    /// With `--pi-updates` and a row that offers Update: the selection
    /// form the ticked rows join (DESIGN 14.1 item 1).
    selection: Option<crate::view_updates::SelectionForm>,
}

/// How many drafts Inventory shows, newest first.
const DRAFTS_SHOWN: usize = 20;

/// A basket the assistant proposed (DESIGN 8; PLAN Task 20): shown as the
/// assistant's, never as evidence, until the owner opens it in Review.
pub(crate) struct DraftView {
    pub id: i64,
    pub created: String,
    /// `name → proposed version` per record.
    pub items: Vec<String>,
    /// The assistant's note, redacted.
    pub note: Option<String>,
    /// The catalog changed since it was proposed.
    pub stale: bool,
}

fn record_detail(r: &Record) -> String {
    let mut parts = Vec::new();
    match &r.installed {
        Some(Tmpl::RegistryVersion { program, .. }) => parts.push(format!("{program} --version")),
        Some(Tmpl::NpmGlobalVersion { .. }) => parts.push("npm global".into()),
        Some(Tmpl::PipVersion { .. }) => parts.push("pip".into()),
        Some(Tmpl::DpkgVersion { .. }) => parts.push("dpkg".into()),
        Some(Tmpl::BrewFormulaVersion { .. }) => parts.push("Homebrew formula (Cellar)".into()),
        Some(Tmpl::BrewCaskVersion { .. }) => parts.push("Homebrew cask (Caskroom)".into()),
        Some(Tmpl::RuntimeStateVersion { .. }) => parts.push("runtime state file".into()),
        Some(Tmpl::ReleaseLinkVersion { .. }) => parts.push("current release link".into()),
        Some(Tmpl::AptUpdates { .. }) => parts.push("APT pending updates".into()),
        Some(Tmpl::DockerImageDigest { .. }) => parts.push("docker image".into()),
        Some(Tmpl::HttpJsonVersion { .. }) => parts.push("HTTP version endpoint".into()),
        Some(Tmpl::Custom(_)) => parts.push("Custom command".into()),
        Some(_) => {}
        None => parts.push("no installed reader configured".into()),
    }
    if let Some(u) = &r.upstream {
        let src = match &u.adapter {
            UpstreamAdapter::NpmRegistry { .. } => "npm registry",
            UpstreamAdapter::Pypi { .. } => "PyPI",
            UpstreamAdapter::GithubReleases { .. } => "GitHub releases",
            UpstreamAdapter::HttpJson { .. } => "JSON endpoint",
        };
        parts.push(format!("{src} · channel {}", u.channel));
        if let Some(c) = &u.constraint {
            parts.push(format!("pin {}", c.as_str()));
        }
    }
    parts.join(" · ")
}

fn status_parts(d: &DisplayStatus) -> (&'static str, &'static str) {
    match d {
        DisplayStatus::UpdateAvailable { .. } | DisplayStatus::PackageUpdates { .. } => {
            ("upd", "▲")
        }
        DisplayStatus::MajorReview { .. } => ("major", "◆"),
        DisplayStatus::CantVerify(_) => ("cant", "×"),
        DisplayStatus::NoNewerInChannel => ("none", "●"),
        _ => ("nochk", "○"),
    }
}

fn cant_text(c: &CantVerify) -> String {
    let mut s = format!("{}: {}", c.axis, c.state.describe());
    if let Some(d) = &c.detail {
        s.push_str(&format!(" ({})", ud_core::templates::detail_text(d)));
    }
    s
}

fn row_view(
    store: &Store,
    cat: &Catalog,
    r: &Record,
    in_scope: bool,
    now: DateTime<Utc>,
) -> Result<RowView, WebError> {
    let published = |axis| -> Result<Option<Observation>, WebError> {
        Ok(if in_scope {
            store.published(&r.id, axis)?
        } else {
            None
        })
    };
    let inst = published(Axis::Installed)?;
    let up = published(Axis::Upstream)?;
    let row = derive(
        r,
        inst.as_ref(),
        up.as_ref(),
        &Decision {
            now,
            in_scope,
            fresh: Freshness::product_default(),
        },
    );
    let (status_class, status_icon) = status_parts(&row.display);
    let mut status_cap = match &row.display {
        DisplayStatus::CantVerify(c) => cant_text(c),
        // An OS row has no upstream: its lists' refresh is what it is as of.
        DisplayStatus::NoNewerInChannel if r.kind == ud_core::catalog::Kind::OsPackages => {
            match inst.as_ref().and_then(|o| o.obs.os.as_ref()) {
                Some(ud_core::evidence::OsClaim::NoNewer { refreshed }) => {
                    format!("lists refreshed {}", fmt_time(*refreshed))
                }
                _ => String::new(),
            }
        }
        DisplayStatus::NoNewerInChannel => row
            .upstream
            .finished_at
            .map(|t| format!("as of {}", fmt_time(t)))
            .unwrap_or_default(),
        DisplayStatus::PackageUpdates {
            count,
            held,
            refreshed,
        } => {
            let mut s = ud_core::status::package_updates(*count);
            if *held > 0 {
                s.push_str(&format!(" ({held} held back)"));
            }
            s.push_str(&match refreshed {
                Some(t) => format!(" · lists refreshed {}", fmt_time(*t)),
                None => " · list refresh not recorded".into(),
            });
            s
        }
        _ => String::new(),
    };
    // Not published, but checked before: the probe changed since.
    if row.installed.state == AxisState::NotChecked
        && in_scope
        && r.installed.is_some()
        && !store.history(&r.id, Axis::Installed)?.is_empty()
    {
        status_cap = "Not checked since the record changed".into();
    }
    // Review P246-C2: an assistant card's value recorded before the
    // provenance rule is not shown.
    let masked = match &inst {
        Some(o) => !store.installed_shown(o.seq)?,
        None => false,
    };
    let shown_version = row.installed.version.as_ref().map(|v| {
        if masked {
            ud_core::checker::MASKED_INSTALLED.to_owned()
        } else {
            v.clone()
        }
    });
    let (installed, installed_cap) = match (&shown_version, row.installed.observed) {
        (Some(v), Some(state)) => {
            let when = row.installed.finished_at.map(fmt_time).unwrap_or_default();
            let what = match state {
                ObsState::Verified => "verified",
                ObsState::MetadataOnly => "metadata only",
                _ => "observed",
            };
            let cap = if row.installed.historical {
                format!("historical · {what} {when}")
            } else {
                format!("{what} · {when}")
            };
            (v.clone(), cap)
        }
        _ if r.installed.is_none() => ("unknown".into(), String::new()),
        _ => ("—".into(), String::new()),
    };
    let latest = row
        .latest_eligible
        .as_ref()
        .map(|v| format!("→ {v}"))
        .unwrap_or_else(|| "—".into());
    let latest_cap = match (&row.latest_upstream, row.outside_pin) {
        (Some(u), true) => format!("upstream {u} outside pin"),
        _ => String::new(),
    };
    // The same decision Review uses (DESIGN 3.3, 4.2).
    let ready = ud_core::readiness::readiness(&row, r, cat);
    let (selectable, not_ready) = (ready.selectable(), ready.caption());
    Ok(RowView {
        id: r.id.clone(),
        name: r.name.clone(),
        custom: r.installed.as_ref().is_some_and(Tmpl::is_custom),
        indent: r.kind == Kind::Component,
        detail: record_detail(r),
        installed_struck: row.installed.historical,
        installed,
        installed_cap,
        latest,
        latest_cap,
        status_class,
        status_icon,
        status_label: row.display.label(),
        status_cap,
        selectable,
        not_ready,
        update: None,
    })
}

pub(crate) fn inventory_page(
    store: &Store,
    c: Chrome,
    now: DateTime<Utc>,
    redact: &dyn Fn(&str) -> String,
    pi_updates: bool,
) -> Result<String, WebError> {
    let scope: Scope = store.scope()?;
    let catalog_rev = store.current_catalog()?.map_or(0, |(r, _)| r);
    // Readiness as plans render it: a record with an open remedy updates
    // by the remedy's steps (DESIGN 5.3 point 9).
    let open = store.open_remedies()?;
    let Some(cat) = store
        .current_catalog()?
        .map(|(_, c)| c.with_open_remedies(&open))
    else {
        return Ok(InventoryPage {
            c,
            chips: Vec::new(),
            coverage: Vec::new(),
            draft_scope: scope.draft,
            no_catalog: true,
            groups: Vec::new(),
            other: Vec::new(),
            catalog_rev,
            drafts: Vec::new(),
            drafts_more: 0,
            selection: None,
        }
        .render()?);
    };
    let mut groups = Vec::new();
    let mut other = Vec::new();
    let mut chips: Vec<(&'static str, usize)> = Vec::new();
    let mut coverage = Vec::new();
    let mut selectable_rows = false;
    for host in cat.hosts() {
        if enrolment_unreadable(store, &host.id)? {
            coverage.push(format!("{}: {}", host.id, unreadable(host, pi_updates)));
        }
        let mut rows = Vec::new();
        // Apps first, each followed by its components.
        let records: Vec<&Record> = cat.records().iter().filter(|r| r.host == host.id).collect();
        let mut ordered: Vec<&Record> = Vec::new();
        for r in records.iter().filter(|r| r.kind != Kind::Component) {
            ordered.push(r);
            ordered.extend(
                records
                    .iter()
                    .filter(|c| c.kind == Kind::Component && c.parent.as_deref() == Some(&r.id)),
            );
        }
        let mut offline_since: Option<DateTime<Utc>> = None;
        for r in ordered {
            match r.kind {
                // Monitoring tab only.
                Kind::ExcludedEntry => continue,
                Kind::SelfManaged | Kind::Device => {
                    other.push(row_view(store, &cat, r, scope.in_scope(&r.id), now)?);
                    continue;
                }
                _ => {}
            }
            let in_scope = scope.in_scope(&r.id);
            if in_scope
                && let Some(o) = store.published(&r.id, Axis::Installed)?
                && o.obs.state == ObsState::Offline
            {
                offline_since =
                    Some(offline_since.map_or(o.obs.finished_at, |t| t.min(o.obs.finished_at)));
            }
            let mut v = row_view(store, &cat, r, in_scope, now)?;
            // With `--pi-updates`, a version-2 card's row is the click's
            // (DESIGN 14.1 item 2); without it, as before.
            if pi_updates && r.machine.is_some() {
                let (u, st) =
                    crate::view_updates::update_view(store, &cat, r, &scope, catalog_rev, now)?;
                v.status_class = st.class;
                v.status_icon = st.icon;
                v.status_label = st.label;
                v.status_cap = String::new();
                v.not_ready = String::new();
                v.installed = st.installed;
                v.installed_cap = st.installed_cap;
                v.installed_struck = false;
                v.latest = st.latest;
                v.latest_cap = st.latest_cap;
                v.detail = st.detail;
                // Not the version-1 basket's: a version-2 row is ticked
                // into the click's selection, and only when it offers
                // Update (PLAN Task 27b part 2).
                v.selectable = false;
                selectable_rows |= u.form.is_some();
                v.update = Some(u);
            }
            match chips.iter_mut().find(|(l, _)| *l == v.status_label) {
                Some((_, n)) => *n += 1,
                None => chips.push((v.status_label, 1)),
            }
            rows.push(v);
        }
        let mut title = inventory_title(host);
        if let Some(t) = offline_since {
            title.push_str(" · offline");
            coverage.push(format!(
                "{}: offline since {} (last observation kept)",
                host.id,
                fmt_time(t)
            ));
        }
        let system = if pi_updates {
            crate::view_updates::system_view(store, &cat, &host.id, catalog_rev, now)?
        } else {
            None
        };
        if !rows.is_empty() || system.is_some() {
            groups.push(GroupView {
                title,
                rows,
                system,
            });
        }
    }
    let all = store.drafts()?;
    let drafts_more = all.len().saturating_sub(DRAFTS_SHOWN);
    let drafts = all
        .into_iter()
        .rev()
        .take(DRAFTS_SHOWN)
        .map(|d| DraftView {
            id: d.id,
            created: fmt_time(d.created_at),
            items: d
                .items
                .iter()
                .map(|i| {
                    let name = cat
                        .record(&i.record_id)
                        .map_or(i.record_id.as_str(), |r| r.name.as_str());
                    match &i.target_version {
                        Some(v) => redact(&format!("{name} → {v}")),
                        None => redact(name),
                    }
                })
                .collect(),
            note: d.note.as_deref().map(redact),
            stale: d.catalog_rev != catalog_rev,
        })
        .collect();
    Ok(InventoryPage {
        c,
        chips,
        coverage,
        draft_scope: scope.draft,
        no_catalog: false,
        groups,
        other,
        catalog_rev,
        drafts,
        drafts_more,
        selection: if selectable_rows {
            Some(crate::view_updates::SelectionForm::new(catalog_rev)?)
        } else {
            None
        },
    }
    .render()?)
}

// --- Monitoring -------------------------------------------------------------

pub(crate) struct ScopeRow {
    pub id: String,
    pub name: String,
    pub on: bool,
    pub custom: bool,
}

pub(crate) struct HostRow {
    pub id: String,
    pub name: String,
    pub transport: String,
    pub ssh: bool,
    pub runs_as: String,
    pub host_key: String,
    /// Where file-based readers run (DESIGN 3.7.0).
    pub read_helper: String,
    /// The read helper can be staged there.
    pub stage_helper: bool,
    /// With `--pi-updates`: the host's per-user logins and its capability
    /// record (PLAN Task 27), one line each.
    pub logins: String,
    pub capability: String,
    /// With `--pi-updates`: the evidence labels of the host's readings
    /// (DESIGN 15.2.4), none without a capability record or a label.
    /// Rendered from [`SeparationCell`], escaped there.
    pub separation: Option<String>,
    /// The host's set-up reset the owner has not dismissed (review P422
    /// finding 1d), and its notice id, which its Dismiss names (review
    /// P423 A.2).
    pub reset: Option<String>,
    pub reset_notice: i64,
}

/// The host row's evidence labels cell.
#[derive(Template)]
#[template(path = "separation_cell.html")]
pub(crate) struct SeparationCell<'a> {
    pub sep: &'a SeparationRow,
}

impl SeparationRow {
    pub(crate) fn html(&self) -> Result<String, WebError> {
        Ok(SeparationCell { sep: self }.render()?)
    }
}

/// What a host's row shows of its state (DESIGN 15.6, A9): the evidence
/// labels of its readings, and no separation wording.
pub(crate) struct SeparationRow {
    pub labels: Vec<&'static str>,
}

impl SeparationRow {
    pub(crate) fn of(d: &ud_core::separation::Display) -> SeparationRow {
        SeparationRow {
            labels: d.shown().to_vec(),
        }
    }
}

/// What a host's state is shown in, besides its record (PLAN Task 28b
/// Part 2 Batch 1.2): whether the record was made under the host card as
/// it is now, and the desk's trusted wrapper now.
pub(crate) fn separation_display(
    store: &Store,
    h: &HostSpec,
    stored: &ud_store::StoredEnrolment,
    probed: Option<&ud_core::enrolment::SeparationResult>,
) -> Result<ud_core::separation::Display, WebError> {
    let trusted = store.trusted_wrapper()?.map(|t| t.release.sha256);
    let settings = ud_core::enrolment::settings_sha256(h);
    let ctx = ud_core::separation::Context {
        settings_current: stored.settings_sha256.as_deref() == Some(settings.as_str()),
        trusted_wrapper: trusted.as_deref(),
    };
    Ok(ud_core::separation::display_of(
        &stored.enrolment,
        probed,
        ctx,
    ))
}

pub(crate) struct SuggestionRow {
    pub id: i64,
    pub name: String,
    pub host: String,
    pub record_id: String,
    pub probe: String,
    pub upstream: String,
    pub version: String,
    pub source: &'static str,
    pub summary: String,
    pub proposed: Vec<ProposedRow>,
    /// The tier-2 warning naming the account and host.
    pub warning: String,
    /// The execution context trust is bound to (host, transport, account,
    /// destination, identity and the execution contract).
    pub context: String,
}

/// A proposed command, shown verbatim.
pub(crate) struct ProposedRow {
    pub id: String,
    pub purpose: &'static str,
    pub argv: String,
    pub detail: String,
    /// `None`: not trusted; `Some(true)`: trusted and current;
    /// `Some(false)`: trusted, but the command or host changed since.
    pub trusted: Option<bool>,
}

/// Every field of a step's declared source, for review before trust or
/// attestation.
fn source_text(src: &ud_core::pair::StepSource) -> String {
    let mut parts = Vec::new();
    if let Some(c) = &src.channel {
        parts.push(format!("channel {c}"));
    }
    if let Some(r) = &src.repository {
        parts.push(format!("repository {r}"));
    }
    if !src.config_files.is_empty() {
        parts.push(format!("configuration {}", src.config_files.join(", ")));
    }
    format!("source: {}", parts.join(", "))
}

fn proposed_rows(
    s: &ud_core::suggestion::Suggestion,
    trust: &std::collections::BTreeMap<String, ud_core::suggestion::CommandTrust>,
    ctx: Option<&str>,
) -> Vec<ProposedRow> {
    use ud_core::suggestion::ProposedParser;
    s.proposed
        .iter()
        .map(|p| {
            let spec = &p.spec;
            let mut detail = Vec::new();
            match &spec.parser {
                ProposedParser::FirstLine
                    if spec.purpose == ud_core::suggestion::Purpose::UpdateStep =>
                {
                    detail.push("parser first_line (output not read)".into());
                }
                ProposedParser::FirstLine => detail.push("parser first_line".into()),
                ProposedParser::VersionRegex { pattern } => {
                    detail.push(format!("version pattern {pattern}"));
                }
                ProposedParser::Listing {
                    line_regex,
                    end_marker,
                } => {
                    detail.push(format!("line pattern {line_regex}"));
                    if let Some(m) = end_marker {
                        detail.push(format!("ends with {m}"));
                    }
                }
            }
            if let Some(step) = &spec.step {
                detail.push(format!("for step {step}"));
            }
            if let Some(scope) = &spec.scope {
                detail.push(format!("covers {scope}"));
            }
            if let Some(e) = &spec.effect {
                detail.push(format!("can change {}", e.records.join(", ")));
                if !e.resources.is_empty() {
                    detail.push(format!("uses {}", e.resources.join(", ")));
                }
            }
            if let Some(src) = &spec.source {
                detail.push(source_text(src));
            }
            let trusted = trust.get(&spec.id).map(|t| {
                ctx.is_some_and(|c| p.execution_context == c && t.digest == spec.trust_digest(c))
            });
            ProposedRow {
                id: spec.id.clone(),
                purpose: spec.purpose.as_str(),
                argv: format!("{:?}", spec.argv),
                detail: detail.join(" · "),
                trusted,
            }
        })
        .collect()
}

pub(crate) struct RecordRow {
    pub id: String,
    pub name: String,
    pub custom: bool,
    pub probe: String,
    pub probe_cap: String,
    pub update: String,
    pub card: CardView,
    pub steps: Vec<StepView>,
    /// A version-2 card's latest checker answer (DESIGN 14.2), if it has
    /// been checked: the checker's verdict and, for an apt card, whether
    /// restore material can be prepared; with `--pi-updates`, also the
    /// *Can be updated reliably* verdict behind it (DESIGN 14.3 step 2).
    pub checker: Option<CheckerView>,
}

/// A record row's checker answer.
pub(crate) struct CheckerView {
    /// The answer in one line. Without `--pi-updates`, exactly as before
    /// PLAN Task 26; with it, from the validated verdict only (review
    /// P139-C2).
    pub text: String,
    /// With `--pi-updates` only (PLAN M8); `None` without the switch.
    pub verdict: Option<VerdictView>,
}

/// The *Can be updated reliably* verdict and its list of checks (DESIGN
/// 14.3 step 2, PLAN Task 26), from the stored checker result only.
pub(crate) struct VerdictView {
    pub yes: bool,
    /// What Yes means, or why a No row has no Update control (14.3
    /// *Selectable rows*).
    pub explanation: String,
    /// (step, name, outcome, reason, is a step 7 sub-check); empty for a
    /// stored result that cannot be read.
    pub checks: Vec<(u8, String, &'static str, String, bool)>,
}

/// What Yes means, and does not promise (DESIGN 14.3 step 2).
const YES_MEANS: &str = "Yes means the checker passed all 8 steps: the method fits the host, root \
                         actions are covered, restore material can be prepared, and the card's \
                         checks passed when it was checked. It does not \
                         promise that the update will succeed; the run's own verification \
                         decides that.";

/// The verdict of a stored run about a card of this kind. The run's
/// stored state must be its result's verdict, and the result must pass
/// validation (review P139-C1); anything else is No.
fn reliability_of(
    run: &ud_store::StoredCardCheck,
    result: Option<&ud_core::checker::CheckResult>,
    container: bool,
) -> ud_core::reliability::Reliability {
    ud_core::reliability::of_stored(&run.state, result, container)
}

/// The verdict as Monitoring shows it. A *No* is explained by the same
/// classification the Inventory row's control uses (review P197-C2): an
/// evidence failure says so and points to Re-check, a verified absence of
/// a release says so, and only a method or restore the desk does not have
/// keeps Task 26's *cannot perform* or *cannot undo*.
fn verdict_view(
    r: &ud_core::reliability::Reliability,
    m: &ud_core::machine::MachineSections,
    input: Option<&ud_core::checker::CheckInput>,
) -> VerdictView {
    VerdictView {
        yes: r.yes,
        explanation: match ud_core::update_row::no_kind(r, m, input) {
            None => YES_MEANS.to_owned(),
            Some(k) => k.text().to_owned(),
        },
        checks: r
            .checks
            .iter()
            .map(|c| {
                (
                    c.step,
                    c.name.clone(),
                    c.outcome,
                    c.reason.clone().unwrap_or_default(),
                    c.sub_check,
                )
            })
            .collect(),
    }
}

/// The latest checker answer of a version-2 card, as its row says it.
/// With `pi_updates` (`serve --pi-updates`), the whole answer comes from
/// the validated *Can be updated reliably* verdict, with its list of
/// checks (review P139-C2); without it, the row is exactly as before.
fn checker_text(
    store: &Store,
    cat: &Catalog,
    r: &ud_core::catalog::Record,
    pi_updates: bool,
) -> Result<Option<CheckerView>, WebError> {
    let Some(machine) = &r.machine else {
        return Ok(None);
    };
    // Only an answer about the card the record has now, saved or
    // re-checked (review P132-C6).
    let sha = ud_core::checker::card_sha256(&r.to_toml());
    // ... and under the host's current enrolment revision (review P133-C5).
    // ... and the host card's current settings (review P134-C4).
    let rev = shown_enrolment(store, &r.host)?.map(|e| e.rev);
    let settings = cat
        .host(&r.host)
        .map(ud_core::enrolment::settings_sha256)
        .unwrap_or_default();
    let Some(run) = store.card_answer(&r.id, &sha, rev, &settings)? else {
        return Ok(store
            .card_answered_elsewhere(&r.id, &sha)?
            .then(|| CheckerView {
                text: "Not checked for the current host settings.".to_owned(),
                verdict: None,
            }));
    };
    let when = run.finished_at.map(fmt_time).unwrap_or_default();
    // Review P248-C2: nothing an assistant card's check stored under a
    // checker before the provenance rule is shown, its reasons included.
    if !ud_core::checker::installed_shown(&run.authored_by, &run.checker_version) {
        return Ok(Some(CheckerView {
            text: format!(
                "{} ({} check, {when}).",
                ud_core::checker::MASKED_INSTALLED,
                run.origin
            ),
            verdict: None,
        }));
    }
    let result = run.result();
    let restore_text = |res: &ud_core::checker::CheckResult| {
        ud_core::checker::restore_answer(res)
            .cloned()
            .map(|c| {
                if c.ok {
                    " Restore material: can be prepared.".to_owned()
                } else {
                    format!(" Restore material: {}", c.reason.unwrap_or_default())
                }
            })
            .unwrap_or_default()
    };
    if pi_updates {
        let container = matches!(machine.update, ud_core::machine::Update::Container { .. });
        let v = reliability_of(&run, result.as_ref(), container);
        let input: Option<ud_core::checker::CheckInput> = run
            .input_json
            .as_deref()
            .and_then(|j| serde_json::from_str(j).ok());
        // Nothing of a result that cannot be read is shown.
        let restore = match (&result, v.well_formed) {
            (Some(res), true) => restore_text(res),
            _ => String::new(),
        };
        return Ok(Some(CheckerView {
            text: format!("{} ({} check, {when}).{restore}", v.summary(), run.origin),
            verdict: Some(verdict_view(&v, machine, input.as_ref())),
        }));
    }
    let verdict = match run.state.as_str() {
        "accepted" => "Can be updated reliably: yes".to_owned(),
        "monitor_only" => format!("Monitor only: {}", run.reason.clone().unwrap_or_default()),
        _ => format!(
            "Checker refused it at step {}: {}",
            run.step.unwrap_or_default(),
            run.reason.clone().unwrap_or_default()
        ),
    };
    let restore = result.as_ref().map(restore_text).unwrap_or_default();
    Ok(Some(CheckerView {
        text: format!("{verdict} ({} check, {when}).{restore}", run.origin),
        verdict: None,
    }))
}

/// An item whose checker attempts ended in a discovery session.
pub(crate) struct NotTrackedRow {
    pub record_id: String,
    pub host: String,
    pub reason: String,
    pub draft: String,
}

/// A custom update step on the record card, with its commands verbatim.
pub(crate) struct StepView {
    pub id: String,
    pub status: String,
    /// Whether the owner can attest the pair now.
    pub can_attest: bool,
    /// (role, argv, parser or scope)
    pub members: Vec<(&'static str, String, String)>,
    /// The execution context the members' trust and the attestation are
    /// bound to.
    pub context: String,
}

/// A record card (DESIGN 3.6) as shown in Monitoring: the descriptive
/// sections, who supplied each section, and the latest observations beside
/// them. Observations are evidence and are never written into the card.
pub(crate) struct CardView {
    /// (label, value, is a link)
    pub about: Vec<(&'static str, String, bool)>,
    pub docs: Vec<String>,
    pub expect: Option<String>,
    pub observed_installed: String,
    pub observed_upstream: String,
    /// (section, text, assistant-written)
    pub provenance: Vec<(String, String, bool)>,
    pub assistant_written: bool,
    /// The record's editable fields as JSON, for loading into the editor.
    pub edit_json: String,
}

fn card_view(
    store: &Store,
    r: &Record,
    in_scope: bool,
    now: DateTime<Utc>,
) -> Result<CardView, WebError> {
    let mut about = Vec::new();
    let mut docs = Vec::new();
    if let Some(a) = &r.about {
        for (label, v, link) in [
            ("What it is", &a.summary, false),
            ("Vendor", &a.vendor, false),
            ("Homepage", &a.homepage, true),
            ("Source", &a.source_repo, true),
            ("Installed with", &a.install_method, false),
            ("Installed at", &a.install_path, false),
            ("Notes", &a.notes, false),
        ] {
            if let Some(v) = v {
                about.push((label, v.clone(), link));
            }
        }
        docs.clone_from(&a.docs);
    }
    let expect = expect_text(r);
    let (inst, up) = if in_scope {
        (
            store.published(&r.id, Axis::Installed)?,
            store.published(&r.id, Axis::Upstream)?,
        )
    } else {
        (None, None)
    };
    let row = derive(
        r,
        inst.as_ref(),
        up.as_ref(),
        &Decision {
            now,
            in_scope,
            fresh: Freshness::product_default(),
        },
    );
    // Review P246-C2: an assistant card's value recorded before the
    // provenance rule is not shown.
    let shown = match &inst {
        Some(o) => store.installed_shown(o.seq)?,
        None => true,
    };
    let observed_installed = match (&row.installed.version, row.installed.finished_at) {
        (Some(_), Some(t)) if !shown => {
            format!("{} · {}", ud_core::checker::MASKED_INSTALLED, fmt_time(t))
        }
        (Some(v), Some(t)) => format!("{v} · {}", fmt_time(t)),
        _ if !in_scope => "not monitored".into(),
        _ => "no published observation".into(),
    };
    let observed_upstream = match (&row.latest_upstream, row.upstream.finished_at) {
        (Some(v), Some(t)) => format!("{v} · {}", fmt_time(t)),
        (None, Some(t)) => format!("no version · {}", fmt_time(t)),
        _ if !in_scope => "not monitored".into(),
        _ => "no published observation".into(),
    };
    let provenance = provenance_rows(r);
    let assistant_written = provenance.iter().any(|(_, _, a)| *a);
    Ok(CardView {
        about,
        docs,
        expect,
        observed_installed,
        observed_upstream,
        provenance,
        assistant_written,
        edit_json: edit_json(r),
    })
}

/// The fields the record editor can change, as JSON.
fn edit_json(r: &Record) -> String {
    const EDITABLE: [&str; 9] = [
        "id",
        "name",
        "kind",
        "host",
        "parent",
        "coordination_group",
        "about",
        "installed",
        "upstream",
    ];
    let t: toml::Table = r.to_toml().parse().unwrap_or_default();
    let kept: toml::Table = t
        .into_iter()
        .filter(|(k, _)| EDITABLE.contains(&k.as_str()))
        .collect();
    serde_json::to_string(&kept).unwrap_or_else(|_| "{}".into())
}

/// Monitoring's update-method cell.
fn update_text(r: &Record, ctx: &str) -> String {
    let custom_step = r.update_plan.as_ref().and_then(|p| p.custom_steps.first());
    match r.update_plan.as_ref().and_then(|p| p.steps.first()) {
        None if custom_step.is_some() => {
            let s = custom_step.expect("checked");
            format!("custom step {} · unpinned · {}", s.id, s.status(ctx).text())
        }
        Some(step) => match step.guarantee() {
            Some(ud_core::templates::Guarantee::EnforcedTopLevel) => {
                format!("{} · top-level artifact fixed", step.name())
            }
            Some(ud_core::templates::Guarantee::Enforced) => {
                format!("{} · artifact fixed", step.name())
            }
            Some(ud_core::templates::Guarantee::IndexChecked) => {
                format!("{} · package bytes can change after approval", step.name())
            }
            Some(ud_core::templates::Guarantee::VersionOnly) | None => {
                format!("{} · artifact can't be frozen", step.name())
            }
            Some(ud_core::templates::Guarantee::Unpinned) => {
                format!("{} · unpinned", step.name())
            }
        },
        None => "none (inventory only)".into(),
    }
}

/// A custom step's members: (role, argv, parser or scope).
fn step_members(s: &ud_core::pair::CustomStep) -> Vec<(&'static str, String, String)> {
    let mut members = vec![(
        "update",
        format!("{:?}", s.command.argv()),
        "parser first_line (output not read)".to_owned(),
    )];
    if let Some(c) = &s.candidate {
        members.push((
            "candidate",
            format!("{:?}", c.argv()),
            c.version_regex()
                .map(|r| format!("version pattern {r}"))
                .unwrap_or_default(),
        ));
    }
    if let Some(c) = &s.collateral {
        members.push((
            "collateral listing",
            format!("{:?}", c.command.argv()),
            format!(
                "line pattern {}{} · covers {}",
                c.parser.line_regex,
                c.parser
                    .end_marker
                    .as_ref()
                    .map(|m| format!(" · ends with {m}"))
                    .unwrap_or_default(),
                c.scope
            ),
        ));
    }
    if let Some(e) = &s.effect {
        members.push((
            "effect set",
            e.records.join(", "),
            if e.resources.is_empty() {
                String::new()
            } else {
                format!("resources {}", e.resources.join(", "))
            },
        ));
    }
    if let Some(src) = &s.source {
        members.push(("source", source_text(src), String::new()));
    }
    members
}

fn expect_text(r: &Record) -> Option<String> {
    r.upstream
        .as_ref()
        .and_then(|u| u.expect.as_ref())
        .map(|e| {
            let mut parts = Vec::new();
            if let Some(d) = &e.data {
                parts.push(d.clone());
            }
            if let Some(v) = &e.example_version {
                parts.push(format!("example version {v}"));
            }
            parts.join(" · ")
        })
}

/// (section, text, assistant-written) per provenance entry.
fn provenance_rows(r: &Record) -> Vec<(String, String, bool)> {
    use ud_core::card::Source;
    r.provenance
        .iter()
        .map(|(sec, p)| {
            let who = match p.source {
                Source::Owner => "owner",
                Source::Assistant => "assistant-written",
                Source::Import => "imported",
            };
            let mut text = format!("{who} · {}", fmt_time(p.at));
            if !p.evidence.is_empty() {
                text.push_str(&format!(
                    " · based on {} evidence item{}",
                    p.evidence.len(),
                    if p.evidence.len() == 1 { "" } else { "s" }
                ));
            }
            (sec.clone(), text, p.source == Source::Assistant)
        })
        .collect()
}

fn host_transport_text(h: &HostSpec) -> String {
    match &h.transport {
        Transport::Local => "local".into(),
        Transport::Ssh { .. } => format!("ssh {}", h.destination_display()),
    }
}

/// A host's per-user account logins (PLAN Task 27).
fn host_logins_text(h: &HostSpec) -> String {
    if h.accounts.is_empty() {
        return String::new();
    }
    let v: Vec<String> = h
        .accounts
        .iter()
        .map(|a| match &a.identity {
            Some(i) => format!("{} (identity {})", a.user, i.display()),
            None => format!("{} (default identity)", a.user),
        })
        .collect();
    format!("Per-user logins: {}", v.join(", "))
}

/// What a page says of host `h` whose latest enrolment revision this build
/// cannot read, and its way out: enrolling an SSH host again, re-checking
/// a local one, which a desk without `pi_updates` cannot do until it is
/// started with `--pi-updates` (review P421 finding 2).
pub(crate) fn unreadable(h: &HostSpec, pi_updates: bool) -> &'static str {
    match h.transport {
        ud_core::hosts::Transport::Local if pi_updates => {
            "Enrolment record unreadable. Re-check the host in Monitoring."
        }
        ud_core::hosts::Transport::Local => {
            "Enrolment record unreadable. Re-checking the host needs serve --pi-updates."
        }
        ud_core::hosts::Transport::Ssh { .. } => {
            "Enrolment record unreadable. Enrol the host again in Monitoring."
        }
    }
}

/// Whether `host_id`'s latest enrolment revision is one this build cannot
/// read. Pages show it and load; every operation that acts on the
/// enrolment still reads it, and refuses.
pub(crate) fn enrolment_unreadable(store: &Store, host_id: &str) -> Result<bool, WebError> {
    match store.host_enrolment(host_id) {
        Err(ud_store::StoreError::Corrupt(_)) => Ok(true),
        Err(e) => Err(e.into()),
        Ok(_) => Ok(false),
    }
}

/// `host_id`'s latest enrolment as a page shows it: none while it is
/// unreadable ([`enrolment_unreadable`]), which the page says.
pub(crate) fn shown_enrolment(
    store: &Store,
    host_id: &str,
) -> Result<Option<ud_store::StoredEnrolment>, WebError> {
    match store.host_enrolment(host_id) {
        Err(ud_store::StoreError::Corrupt(_)) => Ok(None),
        r => Ok(r?),
    }
}

/// A host's capability record in one line (DESIGN 14.4; PLAN Task 27):
/// its revision, accounts and what the host can do. Home directories are
/// counted, not listed.
fn capability_text(store: &Store, h: &HostSpec) -> Result<String, WebError> {
    if enrolment_unreadable(store, &h.id)? {
        return Ok(unreadable(h, true).into());
    }
    let Some(s) = store.host_enrolment(&h.id)? else {
        return Ok("Capability record: none yet; re-check the host to write one.".into());
    };
    let e = &s.enrolment;
    let c = &e.capability;
    let accounts: Vec<String> = e
        .accounts
        .iter()
        .map(|a| {
            format!(
                "{}{} (user manager {})",
                a.name,
                if a.dedicated { ", dedicated" } else { "" },
                if a.user_manager {
                    "answers, lingering"
                } else {
                    "not available"
                }
            )
        })
        .collect();
    let observed = store.enrolment_observed(&h.id, s.rev)?;
    let repack = if c.dpkg_repack {
        "present"
    } else if observed
        && (ud_adapters::helper::reads_in_process(h)
            || store
                .staged_read_helper(&h.id)?
                .is_some_and(|r| r.staged_at <= c.observed_at))
    {
        "absent"
    } else {
        "not read"
    };
    let stale =
        s.settings_sha256.as_deref() != Some(ud_core::enrolment::settings_sha256(h).as_str());
    Ok(format!(
        "Capability record rev {}: {}; systemd {}; wrapper {}; dpkg-repack {}; clock offset {}; \
         account homes {}; exploration roots {}; observed {}{}",
        s.rev,
        accounts.join(", "),
        if c.systemd { "yes" } else { "no" },
        match &c.wrapper {
            Some(w) if c.wrapper_trusted => format!("{} ({})", w.version, &w.sha256[..12]),
            // Review P194-C1: observed, not actionable.
            Some(w) => format!(
                "{} ({}), not the desk's current release: run the install command again",
                w.version,
                &w.sha256[..12]
            ),
            None => "not installed".into(),
        },
        repack,
        if observed {
            format!("{} ms", c.clock_offset_ms)
        } else {
            "not observed".into()
        },
        match &e.account_homes {
            Some(h) => h.len().to_string(),
            None => "not known".into(),
        },
        if e.exploration_roots.is_empty() {
            "none".to_owned()
        } else {
            e.exploration_roots.join(", ")
        },
        if observed {
            fmt_time(c.observed_at)
        } else {
            "not yet: re-check the host".into()
        },
        if stale {
            "; the host's settings changed since: re-check it"
        } else {
            ""
        }
    ))
}

/// Inventory's host heading, before any observed state is added.
fn inventory_title(h: &HostSpec) -> String {
    let transport = match &h.transport {
        Transport::Local => "local".to_owned(),
        Transport::Ssh { .. } => format!("ssh · {}", h.destination_display()),
    };
    format!("{} · {transport}", h.id)
}

fn name_id_text(name: &str, id: &str) -> String {
    format!("{name} ({id})")
}

/// The texts pages build from a host's catalog values.
fn host_texts(cat: &Catalog, h: &HostSpec) -> Vec<(&'static str, String)> {
    use crate::view_batches::review_host_text;
    let mut out = vec![
        ("transport", host_transport_text(h)),
        ("title", inventory_title(h)),
    ];
    match &h.transport {
        Transport::Local => {
            out.push(("review", review_host_text(&h.id, "local")));
            out.push(("warning", this_machine(&h.id)));
        }
        Transport::Ssh { user, host, .. } => {
            out.push(("review", review_host_text(&h.id, "ssh")));
            out.push(("warning", warning_text(user, &host.display_form())));
        }
    }
    if let Some(c) = cat.execution_context(&h.id) {
        out.push(("context", c));
    }
    if let Some(c) = cat.trust_context(&h.id) {
        out.push(("trust", c));
    }
    out
}

/// Every text a page builds from catalog values alone, keyed by where it is
/// shown (`host:<id>:…`, `record:<id>:…`, steps by their ID), using the same
/// functions the pages use (reviews P36-C2, C3). Text that joins catalog
/// values with observed or configured data (versions, resolved paths, the
/// fixed environment, the account a host reports) is out of scope: only its
/// catalog part is here. New page text built from catalog values must be
/// added here as well.
pub(crate) fn catalog_texts(cat: &Catalog) -> Vec<(String, String)> {
    use crate::view_batches::{
        argv_text, http_get_text, list_text, members_text, revalidation_text, source_json,
    };
    use ud_core::templates::Rendered;
    let reg = ud_core::templates::ProbeRegistry::builtin();
    let mut out = Vec::new();
    for h in cat.hosts() {
        for (f, t) in host_texts(cat, h) {
            out.push((format!("host:{}:{f}", h.id), t));
        }
    }
    for r in cat.records() {
        let mut put = |f: &str, t: String| out.push((format!("record:{}:{f}", r.id), t));
        // Pages repeat the host's texts for each record on it (the
        // custom-command warning, the execution context, the Review
        // destination), so they are checked at each record too (review
        // P37-C2).
        if let Some(h) = cat.host(&r.host) {
            for (f, t) in host_texts(cat, h) {
                put(&format!("host:{f}"), t);
            }
        }
        put("label", name_id_text(&r.name, &r.id));
        // Review lists the other members of the record's coordination group
        // (review P38-C2).
        put("coordination", cat.coordination_members(r).join("\n"));
        put("detail", record_detail(r));
        put("edit", edit_json(r));
        let ctx = cat.trust_context(&r.host).unwrap_or_default();
        put("update", update_text(r, &ctx));
        if let Some(e) = expect_text(r) {
            put("expect", e);
        }
        for (sec, text, _) in provenance_rows(r) {
            put(&format!("provenance:{sec}"), text);
        }
        if let Some(t) = &r.installed {
            let (probe, cap) = probe_text(t);
            put("probe", probe);
            put("probe_cap", cap);
            match ud_core::templates::render(t, &reg) {
                Ok(Rendered::HttpGet { url, pointer }) => {
                    put("probe_get", http_get_text(&t.rev(), &url, &pointer));
                }
                Ok(Rendered::Argv { argv, .. }) => put("probe_argv", argv_text(&argv)),
                Ok(Rendered::FileRead {
                    reader,
                    root,
                    target,
                }) => put(
                    "probe_read",
                    format!("{reader} reads {target} beneath {root}; no program runs"),
                ),
                Ok(Rendered::AptEvidence {
                    roots, simulate, ..
                }) => put(
                    "probe_read",
                    format!(
                        "reads {}; runs {} and apt-config dump; never apt update",
                        roots.join(", "),
                        argv_text(&simulate)
                    ),
                ),
                Err(_) => {}
            }
        }
        if let Some(u) = &r.upstream {
            put(
                "revalidation",
                revalidation_text(&ud_adapters::render::revalidation_of(u)),
            );
        }
        let Some(p) = &r.update_plan else { continue };
        put("restart", list_text(&p.restart));
        for (i, t) in p.steps.iter().enumerate() {
            if let Ok(Rendered::Argv { argv, .. }) = ud_core::templates::render(t, &reg) {
                put(&format!("plan_step:{i}:argv"), argv_text(&argv));
            }
        }
        for s in &p.custom_steps {
            let mut step = |f: &str, t: String| put(&format!("step:{}:{f}", s.id), t);
            step("status", s.status(&ctx).text());
            // Each step shows its host's execution context.
            if let Some(c) = cat.execution_context(&r.host) {
                step("context", c);
            }
            for (role, a, b) in step_members(s) {
                step(&format!("{role}:argv"), a);
                step(&format!("{role}:detail"), b);
            }
            step("update:json", argv_text(s.command.argv()));
            if let Some(c) = &s.candidate {
                step("candidate:json", argv_text(c.argv()));
            }
            if let Some(c) = &s.collateral {
                step("collateral:json", argv_text(c.command.argv()));
            }
            if let Some(e) = &s.effect {
                let names: Vec<Option<String>> = e
                    .records
                    .iter()
                    .map(|id| cat.record(id).and_then(ud_core::readiness::listing_name))
                    .collect();
                step(
                    "members",
                    members_text(
                        e.records
                            .iter()
                            .zip(&names)
                            .map(|(id, n)| (id.as_str(), n.as_deref())),
                    ),
                );
                step("resources", list_text(&e.resources));
            }
            if let Some(src) = &s.source {
                step("source:json", source_json(src));
            }
        }
    }
    out
}

#[derive(Template)]
#[template(path = "monitoring.html")]
struct MonitoringPage {
    c: Chrome,
    catalog_rev: i64,
    scope_rev: i64,
    draft: bool,
    scope: Vec<ScopeRow>,
    hosts: Vec<HostRow>,
    records: Vec<RecordRow>,
    host_ids: Vec<String>,
    ssh_available: bool,
    /// `serve --pi-updates` (PLAN M8): the enrolment form offers an
    /// expected host key fingerprint.
    pi_updates: bool,
    probe_templates: Vec<&'static str>,
    registry_programs: Vec<String>,
    suggestions: Vec<SuggestionRow>,
    not_tracked: Vec<NotTrackedRow>,
    custom_targets: Vec<(String, String, String)>,
    schedule_rev: i64,
    schedule_text: String,
    timezones: Vec<&'static str>,
}

fn probe_text(t: &Tmpl) -> (String, String) {
    match t {
        Tmpl::Custom(c) => (
            format!("{:?}", c.argv()),
            format!(
                "trusted by owner {} · never run by assistant re-checks",
                fmt_time(c.trusted_at())
            ),
        ),
        Tmpl::RegistryVersion { program, path } => (
            match path {
                Some(p) => format!("registry_version {program} at {}", p.display()),
                None => format!("registry_version {program}"),
            },
            "argv from the shipped probe registry".into(),
        ),
        other => {
            let params: Vec<String> = other
                .to_table()
                .iter()
                .filter(|(k, _)| *k != "template")
                .map(|(k, v)| {
                    format!(
                        "{k}={}",
                        v.as_str().map_or_else(|| v.to_string(), str::to_owned)
                    )
                })
                .collect();
            (
                format!("{} {}", other.name(), params.join(" ")),
                String::new(),
            )
        }
    }
}

/// The tier-2 warning for a command on `host_id` (DESIGN 3.1).
fn custom_warning(store: &Store, cat: &Catalog, host_id: &str) -> String {
    match cat.host(host_id).map(|h| &h.transport) {
        Some(Transport::Ssh { user, host, .. }) => warning_text(user, &host.display_form()),
        _ => warning_text(
            &store.host_identity(host_id).ok().flatten().map_or_else(
                || "the account running Update Desk".to_owned(),
                |i| i.user_name,
            ),
            &this_machine(host_id),
        ),
    }
}

fn warning_text(account: &str, host: &str) -> String {
    format!(
        "This command runs with the full rights of {account} on {host}. Update Desk cannot tell whether it is read-only."
    )
}

fn this_machine(host_id: &str) -> String {
    format!("{host_id} (this machine)")
}

pub(crate) fn monitoring_page(
    store: &Store,
    c: Chrome,
    ssh_available: bool,
    pi_updates: bool,
    now: DateTime<Utc>,
) -> Result<String, WebError> {
    let scope = store.scope()?;
    let (catalog_rev, cat) = match store.current_catalog()? {
        Some((r, cat)) => (r, Some(cat)),
        None => (0, None),
    };
    let mut scope_rows = Vec::new();
    let mut hosts = Vec::new();
    let mut records = Vec::new();
    let mut host_ids = Vec::new();
    if let Some(cat) = &cat {
        for r in cat.records() {
            scope_rows.push(ScopeRow {
                id: r.id.clone(),
                name: r.name.clone(),
                on: scope.set.in_scope(&r.id),
                custom: r.installed.as_ref().is_some_and(Tmpl::is_custom),
            });
            let (probe, mut probe_cap) = r
                .installed
                .as_ref()
                .map(probe_text)
                .unwrap_or_else(|| ("none".into(), "no installed reader configured".into()));
            if let Some(Tmpl::Custom(cc)) = &r.installed
                && cc.trusted_for() != cat.trust_context(&r.host).as_deref()
            {
                probe_cap = "trust needs renewal: the host or account changed since it was trusted; it is not run until you trust it again".into();
            }
            let ctx = cat.trust_context(&r.host).unwrap_or_default();
            let update = update_text(r, &ctx);
            records.push(RecordRow {
                checker: checker_text(store, cat, r, pi_updates)?,
                id: r.id.clone(),
                name: r.name.clone(),
                custom: r.installed.as_ref().is_some_and(Tmpl::is_custom),
                probe,
                probe_cap,
                update,
                card: card_view(store, r, scope.set.in_scope(&r.id), now)?,
                // An accepted remedy's steps are attested like the plan's.
                steps: r
                    .update_plan
                    .iter()
                    .flat_map(|p| &p.custom_steps)
                    .chain(r.remedy.iter().flat_map(|m| &m.custom_steps))
                    .map(|s| {
                        let st = s.status(&ctx);
                        let members = step_members(s);
                        StepView {
                            id: s.id.clone(),
                            status: st.text(),
                            can_attest: matches!(
                                st,
                                ud_core::pair::PairStatus::Unattested
                                    | ud_core::pair::PairStatus::Void
                            ),
                            members,
                            context: cat
                                .execution_context(&r.host)
                                .unwrap_or_else(|| format!("unknown host {}", r.host)),
                        }
                    })
                    .collect(),
            });
        }
        for h in cat.hosts() {
            host_ids.push(h.id.clone());
            let ssh = h.transport != Transport::Local;
            let runs_as = match store.host_identity(&h.id)? {
                Some(i) => format!(
                    "{} (uid {}) · observed {}",
                    i.user_name,
                    i.uid,
                    fmt_time(i.observed_at)
                ),
                None => "not observed yet".into(),
            };
            let host_key = if ssh {
                match store.host_key(&h.id)? {
                    Some(k) => format!(
                        "{} {} · enrolled {}",
                        k.key_type,
                        k.fingerprint,
                        fmt_time(k.enrolled_at)
                    ),
                    None => "not enrolled".into(),
                }
            } else {
                "—".into()
            };
            let in_process = ud_adapters::helper::reads_in_process(h);
            let read_helper = if in_process {
                "read by the desk itself".into()
            } else {
                match store.staged_read_helper(&h.id)? {
                    Some(r) => format!(
                        "{} {} · staged {}{}",
                        r.platform,
                        &r.sha256[..12],
                        fmt_time(r.staged_at),
                        if store.machine_suspended(&h.id)? {
                            " · suspended"
                        } else {
                            ""
                        }
                    ),
                    None => "not staged: file-based readers unavailable".into(),
                }
            };
            let (logins, capability) = if pi_updates {
                (host_logins_text(h), capability_text(store, h)?)
            } else {
                (String::new(), String::new())
            };
            let separation = match shown_enrolment(store, &h.id)? {
                Some(stored) if pi_updates => {
                    let row = SeparationRow::of(&separation_display(store, h, &stored, None)?);
                    (!row.labels.is_empty()).then(|| row.html()).transpose()?
                }
                _ => None,
            };
            let notice = store.reset_notice(&h.id)?;
            hosts.push(HostRow {
                id: h.id.clone(),
                name: h.name.clone(),
                transport: host_transport_text(h),
                ssh,
                runs_as,
                host_key,
                read_helper,
                stage_helper: !in_process,
                logins,
                capability,
                separation,
                reset_notice: notice.map_or(0, |(id, _, _)| id),
                reset: notice.map(|(_, why, at)| {
                    let why = match why {
                        ud_store::Continuity::Unconfirmed => "the machine could not be confirmed",
                        _ => "another machine answered",
                    };
                    format!(
                        "Set-up reset {}: {why}. Discovery, read helpers and the request key were \
                         cleared.",
                        fmt_time(at)
                    )
                }),
            });
        }
    }
    let reg = ud_core::templates::ProbeRegistry::builtin();
    let registry_programs = reg
        .entries()
        .into_iter()
        .filter(|(_, cap)| *cap == ud_core::templates::Capability::Version)
        .map(|(p, _)| p.to_owned())
        .collect();
    Ok(MonitoringPage {
        c,
        catalog_rev,
        scope_rev: scope.rev,
        draft: scope.draft,
        scope: scope_rows,
        hosts,
        records,
        host_ids,
        ssh_available,
        pi_updates,
        probe_templates: vec![
            "registry_version",
            "npm_global_version",
            "pip_version",
            "dpkg_version",
            "brew_formula_version",
            "brew_cask_version",
            "runtime_state_version",
            "release_link_version",
            "apt_updates",
            "docker_image_digest",
            "http_json_version",
        ],
        registry_programs,
        custom_targets: match &cat {
            Some(cat) => cat
                .records()
                .iter()
                .map(|r| {
                    (
                        r.id.clone(),
                        name_id_text(&r.name, &r.id),
                        custom_warning(store, cat, &r.host),
                    )
                })
                .collect(),
            None => Vec::new(),
        },
        schedule_rev: store.schedule()?.rev(),
        schedule_text: match store.schedule()? {
            Schedule::Unset { .. } => "Not set. Nothing runs on a schedule.".to_owned(),
            Schedule::Daily {
                time_of_day,
                tz,
                enabled,
                ..
            } => format!(
                "Daily at {} {}{}",
                time_of_day.format("%H:%M"),
                tz.name(),
                if enabled { "" } else { " (disabled)" }
            ),
        },
        timezones: chrono_tz::TZ_VARIANTS.iter().map(|t| t.name()).collect(),
        not_tracked: store
            .not_tracked(None)?
            .into_iter()
            .map(|n| -> Result<NotTrackedRow, WebError> {
                // Review P248-C2: as its originating check allows it shown.
                let shown = store.check_shown(n.check_id)?;
                Ok(NotTrackedRow {
                    record_id: n.record_id,
                    host: n.host_id,
                    reason: ud_core::checker::shown_or_masked(shown, n.reason),
                    draft: n.draft,
                })
            })
            .collect::<Result<_, _>>()?,
        suggestions: store
            .unsaved_suggestions()?
            .into_iter()
            .map(|st| -> Result<SuggestionRow, WebError> {
                let trust = store.proposed_trust(st.id)?;
                let s = st.suggestion;
                let show = |t: &toml::Table| {
                    t.iter()
                        .map(|(k, v)| {
                            format!(
                                "{k}={}",
                                v.as_str().map_or_else(|| v.to_string(), str::to_owned)
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(" ")
                };
                let ctx = cat.as_ref().and_then(|c| c.trust_context(&s.host));
                Ok(SuggestionRow {
                    id: st.id,
                    name: s.name.clone(),
                    host: s.host.clone(),
                    record_id: s.record_id.clone(),
                    probe: s.installed.as_ref().map_or_else(
                        || {
                            if s.proposed.iter().any(|p| {
                                p.spec.purpose == ud_core::suggestion::Purpose::InstalledVersion
                            }) {
                                "proposed command (below)".to_owned()
                            } else {
                                "none".to_owned()
                            }
                        },
                        show,
                    ),
                    upstream: s
                        .upstream
                        .as_ref()
                        .map(show)
                        .unwrap_or_else(|| "none".into()),
                    version: s.observed_version.clone().unwrap_or_default(),
                    source: s.source.as_str(),
                    summary: match &st.remedy {
                        // A remedy amends the existing record (DESIGN 5.3
                        // point 9).
                        Some(m) => format!(
                            "Remedy for item {} of batch {}. Accepting adds it to this existing \
                             record, which then updates by it, run by Update Desk, until an \
                             update verifies; until then every update of the record also holds {}.",
                            m.item,
                            m.batch,
                            if m.obligations.is_empty() {
                                "nothing more".to_owned()
                            } else {
                                m.obligations.join(", ")
                            }
                        ),
                        None => s
                            .about
                            .as_ref()
                            .and_then(|a| a.summary.clone())
                            .unwrap_or_default(),
                    },
                    proposed: proposed_rows(&s, &trust, ctx.as_deref()),
                    warning: cat
                        .as_ref()
                        .map(|c| custom_warning(store, c, &s.host))
                        .unwrap_or_default(),
                    context: cat
                        .as_ref()
                        .and_then(|c| c.execution_context(&s.host))
                        .unwrap_or_else(|| format!("unknown host {}", s.host)),
                })
            })
            .collect::<Result<_, _>>()?,
    }
    .render()?)
}

/// One host's install bundle, as its page shows it (PLAN Task 27 Part E).
pub(crate) struct BundleView {
    pub wrapper_sha256: String,
    /// The release account helper's (PLAN Task 28 Part B2b).
    pub xfer_sha256: String,
    pub script_name: String,
    pub command: String,
    /// Whether the capability record's wrapper is the desk's trusted
    /// release, which is the one offered.
    pub status: String,
    /// `(path, owner and mode, content)`; the content empty for none.
    pub files: Vec<(String, String, String)>,
    /// The accounts lingering is enabled for, joined.
    pub accounts: String,
    pub executables: Vec<(&'static str, &'static str)>,
    /// The script's text; it holds the request key.
    pub script: zeroize::Zeroizing<String>,
    /// The bundle's generation, which its download link names (review
    /// P416).
    pub generation: String,
}

/// The install page: a problem, a request to re-enter the password, or
/// the bundle.
pub(crate) struct InstallView {
    pub host_id: String,
    /// The host card's settings digest the page's forms were shown for
    /// (review P410 Major 2).
    pub destination: String,
    /// The owner's host setting *user files are on network storage*
    /// (owner decision 50).
    pub user_files_on_network: bool,
    pub problem: Option<String>,
    pub reauth: bool,
    /// The host has no request key yet: the page offers the form that
    /// makes it, never a `GET` (review P194-C3).
    pub create: bool,
    pub bundle: Option<BundleView>,
    /// That the desk's trusted wrapper release replaced another (review
    /// P194-C1), or that it is kept without a release file.
    pub trust_note: Option<String>,
}

#[derive(Template)]
#[template(path = "install.html")]
struct InstallPage<'a> {
    c: Chrome,
    v: &'a InstallView,
    limits: &'static [&'static str],
}

pub(crate) fn install_page(c: Chrome, v: &InstallView) -> Result<String, WebError> {
    Ok(InstallPage {
        c,
        v,
        limits: &ud_core::update_row::UPDATER_LIMITS,
    }
    .render()?)
}
