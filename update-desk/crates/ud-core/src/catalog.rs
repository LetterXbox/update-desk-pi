//! Catalog files: `hosts.toml` plus `records/*.toml` (DESIGN 3.1).
//!
//! Every table is parsed with unknown fields denied. Templates are parsed in
//! two stages (the `template` key, then that template's own parameters), so a
//! stray `argv` next to a built-in template is an error, not ignored.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::Deserialize;

use crate::card::{self, About, CardError, Expect, Provenance};
use crate::evidence::Axis;
use crate::hosts::{self, HostError, HostSpec, Transport};
use crate::machine::{self, MachineSections, SectionTables};
use crate::pair::{CustomStep, PairError};
use crate::templates::{Guarantee, ProbeRegistry, Rendered, Role, Template, TemplateError, render};
use crate::version::{Channel, Constraint, Scheme, VersionError};

#[derive(Debug, thiserror::Error)]
pub enum CatalogError {
    #[error("{path}: {message}")]
    Io { path: PathBuf, message: String },
    #[error("{path}: {message}")]
    Parse { path: PathBuf, message: String },
    #[error("{path}: {source}")]
    Host {
        path: PathBuf,
        #[source]
        source: HostError,
    },
    #[error("{path}: [{section}] {source}")]
    Template {
        path: PathBuf,
        section: &'static str,
        #[source]
        source: TemplateError,
    },
    #[error("{path}: {source}")]
    Version {
        path: PathBuf,
        #[source]
        source: VersionError,
    },
    #[error("{path}: {message}")]
    Invalid { path: PathBuf, message: String },
    #[error("{path}: {source}")]
    Card {
        path: PathBuf,
        #[source]
        source: CardError,
    },
    #[error("duplicate {what} id {id:?}")]
    Duplicate { what: &'static str, id: String },
    #[error("record {record:?} refers to unknown host {host:?}")]
    UnknownHost { record: String, host: String },
    #[error("record {record:?}: {message}")]
    Reference { record: String, message: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    App,
    Component,
    OsPackages,
    SelfManaged,
    ExcludedEntry,
    Device,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::App => "app",
            Kind::Component => "component",
            Kind::OsPackages => "os_packages",
            Kind::SelfManaged => "self_managed",
            Kind::ExcludedEntry => "excluded_entry",
            Kind::Device => "device",
        }
    }
}

impl UpstreamAdapter {
    /// Parses and validates an adapter table (as frozen in a snapshot's
    /// revalidation spec), without a catalog.
    pub fn from_table(t: toml::Table) -> Result<UpstreamAdapter, CatalogError> {
        adapter_from_table(Path::new("<snapshot>"), "revalidation", t)
    }

    pub fn name(&self) -> &'static str {
        match self {
            UpstreamAdapter::NpmRegistry { .. } => "npm_registry",
            UpstreamAdapter::Pypi { .. } => "pypi",
            UpstreamAdapter::GithubReleases { .. } => "github_releases",
            UpstreamAdapter::HttpJson { .. } => "http_json",
        }
    }

    /// Where the release text this adapter brings comes from, if it brings
    /// any: the cache of notes is kept per source, so notes from a source
    /// a record no longer uses are never served for it (review P61-C2).
    pub fn notes_source(&self) -> Option<String> {
        match self {
            UpstreamAdapter::GithubReleases { repo } => Some(format!("github:{repo}")),
            _ => None,
        }
    }

    /// The adapter and its parameters, as in the catalog.
    pub fn to_table(&self) -> toml::Table {
        let mut t = toml::Table::new();
        t.insert("adapter".into(), self.name().into());
        match self {
            UpstreamAdapter::NpmRegistry { package } | UpstreamAdapter::Pypi { package } => {
                t.insert("package".into(), package.as_str().into());
            }
            UpstreamAdapter::GithubReleases { repo } => {
                t.insert("repo".into(), repo.as_str().into());
            }
            UpstreamAdapter::HttpJson { url, pointer } => {
                t.insert("url".into(), url.as_str().into());
                t.insert("pointer".into(), pointer.as_str().into());
            }
        }
        t
    }
}

fn scheme_str(s: Scheme) -> String {
    match toml::Value::try_from(s) {
        Ok(toml::Value::String(v)) => v,
        _ => unreachable!("Scheme serializes as a string"),
    }
}

impl Record {
    /// The canonical TOML document for this record.
    pub fn to_toml(&self) -> String {
        let mut t = toml::Table::new();
        t.insert("id".into(), self.id.as_str().into());
        t.insert("name".into(), self.name.as_str().into());
        t.insert("kind".into(), self.kind.as_str().into());
        t.insert("host".into(), self.host.as_str().into());
        if let Some(p) = &self.parent {
            t.insert("parent".into(), p.as_str().into());
        }
        if let Some(g) = &self.coordination_group {
            t.insert("coordination_group".into(), g.as_str().into());
        }
        if let Some(a) = &self.account {
            t.insert("account".into(), a.as_str().into());
        }
        if let Some(i) = &self.installed {
            t.insert("installed".into(), i.to_table().into());
        }
        if let Some(u) = &self.upstream {
            let mut ut = u.adapter.to_table();
            ut.insert("scheme".into(), scheme_str(u.scheme).into());
            ut.insert("channel".into(), u.channel.to_string().into());
            if let Some(c) = &u.constraint {
                ut.insert("constraint".into(), c.as_str().into());
            }
            if let Some(e) = &u.expect {
                ut.insert("expect".into(), e.to_table().into());
            }
            if let Some(p) = u.installed_part {
                ut.insert("installed_part".into(), p.as_str().into());
            }
            t.insert("upstream".into(), ut.into());
        }
        if let Some(a) = &self.about {
            t.insert("about".into(), a.to_table().into());
        }
        if let Some(n) = &self.notes {
            t.insert("notes".into(), n.to_table().into());
        }
        if let Some(p) = &self.update_plan {
            let mut pt = toml::Table::new();
            if !p.steps.is_empty() {
                pt.insert(
                    "steps".into(),
                    toml::Value::Array(p.steps.iter().map(|s| s.to_table().into()).collect()),
                );
            }
            if !p.custom_steps.is_empty() {
                pt.insert(
                    "custom_steps".into(),
                    toml::Value::Array(
                        p.custom_steps.iter().map(|s| s.to_table().into()).collect(),
                    ),
                );
            }
            pt.insert(
                "restart".into(),
                toml::Value::Array(p.restart.iter().map(|r| r.as_str().into()).collect()),
            );
            t.insert("update_plan".into(), pt.into());
        }
        if let Some(m) = &self.machine {
            t.insert("card_version".into(), machine::CARD_VERSION.into());
            for (k, v) in m.to_tables() {
                t.insert(k.into(), v.into());
            }
        }
        if let Some(r) = &self.remedy {
            let mut rt = toml::Table::new();
            rt.insert("id".into(), r.id.as_str().into());
            rt.insert("batch".into(), r.batch.as_str().into());
            rt.insert("item".into(), r.item.as_str().into());
            rt.insert(
                "custom_steps".into(),
                toml::Value::Array(r.custom_steps.iter().map(|s| s.to_table().into()).collect()),
            );
            t.insert("remedy".into(), rt.into());
        }
        if !self.provenance.is_empty() {
            t.insert(
                "provenance".into(),
                card::provenance_to_table(&self.provenance).into(),
            );
        }
        toml::to_string(&t).expect("a TOML table serializes")
    }
}

fn host_to_table(h: &HostSpec) -> toml::Table {
    let mut t = toml::Table::new();
    t.insert("id".into(), h.id.as_str().into());
    t.insert("name".into(), h.name.as_str().into());
    match &h.transport {
        Transport::Local => {
            t.insert("transport".into(), "local".into());
        }
        Transport::Ssh {
            user,
            host,
            port,
            identity,
        } => {
            t.insert("transport".into(), "ssh".into());
            t.insert("user".into(), user.as_str().into());
            t.insert("host".into(), host.argv_form().into());
            t.insert("port".into(), i64::from(*port).into());
            if let Some(i) = identity {
                t.insert("identity".into(), i.to_string_lossy().as_ref().into());
            }
            if !h.accounts.is_empty() {
                let accounts = h
                    .accounts
                    .iter()
                    .map(|a| {
                        let mut at = toml::Table::new();
                        at.insert("user".into(), a.user.as_str().into());
                        if let Some(i) = &a.identity {
                            at.insert("identity".into(), i.to_string_lossy().as_ref().into());
                        }
                        toml::Value::Table(at)
                    })
                    .collect();
                t.insert("account".into(), toml::Value::Array(accounts));
            }
        }
    }
    t
}

/// Where upstream versions (or release notes) come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpstreamAdapter {
    NpmRegistry { package: String },
    Pypi { package: String },
    GithubReleases { repo: String },
    HttpJson { url: String, pointer: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upstream {
    pub adapter: UpstreamAdapter,
    pub scheme: Scheme,
    pub channel: Channel,
    pub constraint: Option<Constraint>,
    /// Descriptive: what data the check expects. Not an adapter parameter
    /// and not part of `probe_rev`.
    pub expect: Option<Expect>,
    /// Which part of the installed version is compared (DESIGN 3.7.5).
    /// Interpretation only, so not part of `probe_rev`.
    pub installed_part: Option<InstalledPart>,
}

/// A mapping from the installed reader's version to the record's scheme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstalledPart {
    /// A Debian version's upstream part: no epoch, no revision.
    DebianUpstream,
}

impl InstalledPart {
    pub fn as_str(self) -> &'static str {
        match self {
            InstalledPart::DebianUpstream => "debian_upstream",
        }
    }

    /// The part of `installed` that is compared, if it has one.
    pub fn apply(self, installed: &str) -> Option<String> {
        match self {
            InstalledPart::DebianUpstream => {
                let no_epoch = match installed.split_once(':') {
                    Some((e, rest)) if !e.is_empty() && e.bytes().all(|b| b.is_ascii_digit()) => {
                        rest
                    }
                    Some(_) => return None,
                    None => installed,
                };
                let upstream = no_epoch.rsplit_once('-').map_or(no_epoch, |(u, _)| u);
                (!upstream.is_empty()).then(|| upstream.to_owned())
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdatePlan {
    /// Built-in update templates. A plan has these or `custom_steps`, not
    /// both.
    pub steps: Vec<Template>,
    /// Owner-trusted custom update steps with their pairs (DESIGN 4.2).
    pub custom_steps: Vec<CustomStep>,
    /// systemd-style unit names to restart after the steps.
    pub restart: Vec<String>,
}

impl UpdatePlan {
    /// What the plan's install enforces: the first built-in step's
    /// guarantee, or `Unpinned` for custom steps.
    pub fn guarantee(&self) -> Option<Guarantee> {
        if !self.custom_steps.is_empty() {
            return Some(Guarantee::Unpinned);
        }
        self.steps.first().and_then(Template::guarantee)
    }
}

/// A remedy the owner accepted for this record (DESIGN 5.3 point 9):
/// owner-trusted custom steps with their pairs, used instead of the update
/// plan only while the remedy's obligations are open
/// ([`Catalog::with_open_remedies`]). The update plan is never changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remedy {
    pub id: String,
    /// The supervised batch and item it remedies.
    pub batch: String,
    pub item: String,
    pub custom_steps: Vec<CustomStep>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub host: String,
    pub parent: Option<String>,
    pub coordination_group: Option<String>,
    pub installed: Option<Template>,
    pub upstream: Option<Upstream>,
    pub notes: Option<UpstreamAdapter>,
    pub update_plan: Option<UpdatePlan>,
    pub remedy: Option<Remedy>,
    /// Descriptive (DESIGN 3.6): never read by the check.
    pub about: Option<About>,
    /// Who supplied each section. Carries no authority.
    pub provenance: Provenance,
    /// A version-2 card's machine sections (DESIGN 14.2): `Some` exactly
    /// when the record has `card_version = 2`. Such a record has no
    /// `installed`, `upstream`, `update_plan` or `remedy` of version 1;
    /// its readers and adapters are the checker's (Task 25), so until then
    /// nothing probes or updates it.
    pub machine: Option<MachineSections>,
    /// The enrolled account an owner's inventory record is read as (owner
    /// decision 76, review P298-C7): `Some` binds it explicitly to that
    /// per-user account of its host card, or to its SSH transport login
    /// (review P302 §3, shape (c)), an [`ExecutionContext::Account`],
    /// never inferred from a path or a prefix. Only an inventory record (no
    /// update plan, remedy or machine sections) may carry it. Nothing reads
    /// as it until Part 2's routes move (PLAN Task 28b Part 2 Batch 4):
    /// until then such a record is not read at all.
    pub account: Option<String>,
}

impl Record {
    /// The card version (PLAN M8, *Cards are versioned*): 1 for an
    /// `[update_plan]` card or one without update sections, 2 for the
    /// machine sections of DESIGN 14.2.
    pub fn card_version(&self) -> i64 {
        if self.machine.is_some() {
            machine::CARD_VERSION
        } else {
            1
        }
    }

    /// The sources of release text this record uses: its upstream and
    /// notes adapters' (see [`UpstreamAdapter::notes_source`]).
    pub fn notes_sources(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .upstream
            .iter()
            .map(|u| &u.adapter)
            .chain(self.notes.as_ref())
            .filter_map(UpstreamAdapter::notes_source)
            .collect();
        v.sort();
        v.dedup();
        v
    }

    /// The sections this record has, as named in `[provenance]`.
    pub fn present_sections(&self) -> Vec<&'static str> {
        let mut v = Vec::new();
        if self.about.is_some() {
            v.push("about");
        }
        if self.installed.is_some() || self.machine.is_some() {
            v.push("installed");
        }
        if self.upstream.is_some() || self.machine.is_some() {
            v.push("upstream");
        }
        if self.notes.is_some() {
            v.push("notes");
        }
        if self.update_plan.is_some() {
            v.push("update_plan");
        }
        if self.machine.is_some() {
            v.extend(["update", "health", "backup"]);
        }
        v
    }
}

/// How every command runs, as enforced by the transports: from `/`, with the
/// fixed environment (`PATH`, `LANG`, `HOME`) and nothing else. It is part
/// of every installed probe's fingerprint and of the context custom-command
/// trust is bound to, so changing it (as `v2` did, moving the working
/// directory from the account's home to `/`) makes earlier evidence stale
/// and earlier trust void. Bump the version with any such change.
pub const EXECUTION_CONTRACT: &str = "exec-v2 cwd=/ env=PATH,LANG,HOME";

/// Where a reader, a discovery session or a custom command runs (owner
/// decision 76's reader and discovery binding, review P297 §3 and §5; PLAN
/// Task 28b Part 2 Batch 1). A model: nothing runs in an account context
/// through it until Part 2's routes move (Batch 4).
/// - `Control`: the host card's own login, as every reader, listing and
///   custom command runs today.
/// - `Account`: an enrolled account's own login, named explicitly by the
///   owner. It is never inferred from a path's owner or a record's prefix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecutionContext {
    Control,
    Account(String),
}

/// Who gave a custom command its trust, or asked for its re-check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustSource {
    Owner,
    Assistant,
}

/// Whether a custom reader's trust holds where it would run (review P297
/// §3): given by the owner, for exactly the trust context `expected` of
/// its execution context ([`Catalog::trust_context_in`]). Trust given for
/// the control login is never transferred to an account, nor the reverse;
/// assistant-granted trust and an assistant-requested re-check stay
/// refused.
pub fn custom_trust_holds(
    trusted_for: Option<&str>,
    expected: Option<&str>,
    granted_by: TrustSource,
    asked_by: TrustSource,
) -> Result<(), &'static str> {
    if granted_by == TrustSource::Assistant {
        return Err("the assistant cannot trust a custom command");
    }
    if asked_by == TrustSource::Assistant {
        return Err("custom commands are never run by assistant re-checks");
    }
    match (trusted_for, expected) {
        (Some(t), Some(e)) if t == e => Ok(()),
        _ => Err("the custom command was not trusted for this execution context"),
    }
}

/// The canonical text form of a catalog: one `hosts.toml` and one TOML
/// document per record, sorted by ID. Catalog revisions store this.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
pub struct CatalogSources {
    pub hosts: String,
    pub records: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Catalog {
    hosts: Vec<HostSpec>,
    records: Vec<Record>,
}

// --- raw file shapes --------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawHosts {
    #[serde(default)]
    host: Vec<RawHost>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawHost {
    id: String,
    name: String,
    transport: String,
    user: Option<String>,
    host: Option<String>,
    port: Option<i64>,
    identity: Option<String>,
    /// Per-user account logins (`[[host.account]]`, PLAN Task 27).
    #[serde(default)]
    account: Vec<RawAccount>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAccount {
    user: String,
    identity: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRecord {
    id: String,
    name: String,
    kind: Kind,
    host: String,
    parent: Option<String>,
    coordination_group: Option<String>,
    installed: Option<toml::Table>,
    upstream: Option<toml::Table>,
    notes: Option<toml::Table>,
    update_plan: Option<RawPlan>,
    remedy: Option<RawRemedy>,
    about: Option<About>,
    provenance: Option<toml::Table>,
    /// Absent or 1: version 1. 2: the machine sections below.
    card_version: Option<i64>,
    update: Option<toml::Table>,
    health: Option<toml::Table>,
    backup: Option<toml::Table>,
    account: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRemedy {
    id: String,
    batch: String,
    item: String,
    custom_steps: Vec<toml::Table>,
}

/// A batch or item id as the store writes them.
fn valid_ref(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.' || b == b'_')
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPlan {
    #[serde(default)]
    steps: Vec<toml::Table>,
    #[serde(default)]
    custom_steps: Vec<toml::Table>,
    #[serde(default)]
    restart: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawUpstreamCommon {
    scheme: Scheme,
    channel: String,
    constraint: Option<String>,
    installed_part: Option<InstalledPart>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct APackage {
    package: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ARepo {
    repo: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AHttpJson {
    url: String,
    pointer: String,
}

fn read(path: &Path) -> Result<String, CatalogError> {
    fs::read_to_string(path).map_err(|e| CatalogError::Io {
        path: path.to_owned(),
        message: e.to_string(),
    })
}

fn parse<T: serde::de::DeserializeOwned>(path: &Path, src: &str) -> Result<T, CatalogError> {
    toml::from_str(src).map_err(|e| CatalogError::Parse {
        path: path.to_owned(),
        message: e.message().to_owned(),
    })
}

fn table_into<T: serde::de::DeserializeOwned>(
    path: &Path,
    t: toml::Table,
) -> Result<T, CatalogError> {
    T::deserialize(toml::Value::Table(t)).map_err(|e| CatalogError::Parse {
        path: path.to_owned(),
        message: e.message().to_owned(),
    })
}

fn invalid(path: &Path, message: impl Into<String>) -> CatalogError {
    CatalogError::Invalid {
        path: path.to_owned(),
        message: message.into(),
    }
}

fn host_from_raw(path: &Path, h: RawHost) -> Result<HostSpec, CatalogError> {
    let host_err = |source| CatalogError::Host {
        path: path.to_owned(),
        source,
    };
    match h.transport.as_str() {
        "local" => {
            if h.user.is_some()
                || h.host.is_some()
                || h.port.is_some()
                || h.identity.is_some()
                || !h.account.is_empty()
            {
                return Err(invalid(
                    path,
                    format!("local host {:?} has SSH fields", h.id),
                ));
            }
            HostSpec::local(&h.id, &h.name).map_err(host_err)
        }
        "ssh" => {
            let user = h
                .user
                .ok_or_else(|| invalid(path, format!("ssh host {:?} needs user", h.id)))?;
            let host = h
                .host
                .ok_or_else(|| invalid(path, format!("ssh host {:?} needs host", h.id)))?;
            let port = h
                .port
                .map(|p| u32::try_from(p).map_err(|_| host_err(HostError::Port(0))))
                .transpose()?;
            let logins: Vec<(&str, Option<&str>)> = h
                .account
                .iter()
                .map(|a| (a.user.as_str(), a.identity.as_deref()))
                .collect();
            HostSpec::ssh(&h.id, &h.name, &user, &host, port, h.identity.as_deref())
                .and_then(|s| s.with_accounts(&logins))
                .map_err(host_err)
        }
        other => Err(invalid(path, format!("unknown transport {other:?}"))),
    }
}

/// `owner/repo` on GitHub.
pub(crate) fn github_repo(v: &str) -> bool {
    let part = |p: &str| {
        !p.is_empty()
            && p.len() <= 100
            && !p.starts_with(['-', '.'])
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    };
    v.split_once('/').is_some_and(|(o, r)| part(o) && part(r))
}

fn adapter_from_table(
    path: &Path,
    section: &'static str,
    mut t: toml::Table,
) -> Result<UpstreamAdapter, CatalogError> {
    let name = match t.remove("adapter") {
        Some(toml::Value::String(s)) => s,
        _ => {
            return Err(invalid(
                path,
                format!("[{section}] needs an `adapter` string"),
            ));
        }
    };
    // Reuse template parameter validation for names and URLs.
    let check = |tmpl: &str, extra: &[(&str, toml::Value)]| -> Result<Template, CatalogError> {
        let mut tt = toml::Table::new();
        tt.insert("template".into(), toml::Value::String(tmpl.into()));
        for (k, v) in extra {
            tt.insert((*k).into(), v.clone());
        }
        Template::from_table(tt, &ProbeRegistry::builtin()).map_err(|source| {
            CatalogError::Template {
                path: path.to_owned(),
                section,
                source,
            }
        })
    };
    Ok(match name.as_str() {
        "npm_registry" => {
            let a: APackage = table_into(path, t)?;
            check(
                "npm_global_version",
                &[("package", a.package.clone().into())],
            )?;
            UpstreamAdapter::NpmRegistry { package: a.package }
        }
        "pypi" => {
            let a: APackage = table_into(path, t)?;
            check("pip_version", &[("package", a.package.clone().into())])?;
            UpstreamAdapter::Pypi { package: a.package }
        }
        "github_releases" => {
            let a: ARepo = table_into(path, t)?;
            if !github_repo(&a.repo) {
                return Err(invalid(
                    path,
                    format!("[{section}] repo must be owner/name"),
                ));
            }
            UpstreamAdapter::GithubReleases { repo: a.repo }
        }
        "http_json" => {
            let a: AHttpJson = table_into(path, t)?;
            match check(
                "http_json_version",
                &[("url", a.url.into()), ("pointer", a.pointer.into())],
            )? {
                Template::HttpJsonVersion { url, pointer } => {
                    UpstreamAdapter::HttpJson { url, pointer }
                }
                _ => unreachable!("http_json_version template"),
            }
        }
        other => {
            return Err(invalid(
                path,
                format!("[{section}] unknown adapter {other:?}"),
            ));
        }
    })
}

fn card_err(path: &Path) -> impl Fn(CardError) -> CatalogError + '_ {
    move |source| CatalogError::Card {
        path: path.to_owned(),
        source,
    }
}

fn upstream_from_table(path: &Path, mut t: toml::Table) -> Result<Upstream, CatalogError> {
    // Descriptive, so it is removed before the adapter parameters are read.
    let expect = match t.remove("expect") {
        None => None,
        Some(toml::Value::Table(e)) => {
            let e: Expect = table_into(path, e)?;
            e.validate().map_err(card_err(path))?;
            Some(e)
        }
        Some(_) => return Err(invalid(path, "[upstream.expect] must be a table")),
    };
    let mut common = toml::Table::new();
    for k in ["scheme", "channel", "constraint", "installed_part"] {
        if let Some(v) = t.remove(k) {
            common.insert(k.into(), v);
        }
    }
    let c: RawUpstreamCommon = table_into(path, common)?;
    let verr = |source| CatalogError::Version {
        path: path.to_owned(),
        source,
    };
    let adapter = adapter_from_table(path, "upstream", t)?;
    Ok(Upstream {
        adapter,
        scheme: c.scheme,
        channel: c.channel.parse().map_err(verr)?,
        constraint: c
            .constraint
            .map(|s| Constraint::parse(c.scheme, &s))
            .transpose()
            .map_err(verr)?,
        expect,
        installed_part: c.installed_part,
    })
}

/// DESIGN 3.7.5: the installed reader and the upstream must fit the
/// record's one version scheme. A `dpkg_version` reader gives Debian
/// versions, so it needs the `debian` scheme or the `debian_upstream`
/// mapping; the mapping fits nothing else.
fn check_scheme_fit(
    path: &Path,
    installed: Option<&Template>,
    up: &Upstream,
) -> Result<(), CatalogError> {
    let dpkg = matches!(installed, Some(Template::DpkgVersion { .. }));
    match (dpkg, up.installed_part, up.scheme) {
        (true, None, Scheme::Debian) | (false, None, _) => Ok(()),
        (true, None, s) => Err(invalid(
            path,
            format!(
                "a dpkg_version reader gives Debian versions: use scheme \"debian\", or \
                 installed_part = \"debian_upstream\" to compare its upstream part under {}",
                scheme_str(s)
            ),
        )),
        (true, Some(InstalledPart::DebianUpstream), Scheme::Debian) => Err(invalid(
            path,
            "installed_part is not needed with scheme \"debian\"",
        )),
        (true, Some(InstalledPart::DebianUpstream), _) => Ok(()),
        (false, Some(_), _) => Err(invalid(
            path,
            "installed_part = \"debian_upstream\" needs a dpkg_version reader",
        )),
    }
}

fn template_for(
    path: &Path,
    section: &'static str,
    t: toml::Table,
    reg: &ProbeRegistry,
    role: Role,
) -> Result<Template, CatalogError> {
    let tmpl = Template::from_table(t, reg).map_err(|source| CatalogError::Template {
        path: path.to_owned(),
        section,
        source,
    })?;
    if tmpl.role() != role {
        return Err(invalid(
            path,
            format!(
                "[{section}] template {} is not a {role:?} template",
                tmpl.name()
            ),
        ));
    }
    Ok(tmpl)
}

pub(crate) fn valid_unit(u: &str) -> bool {
    !u.is_empty()
        && u.len() <= 256
        && !u.starts_with('-')
        && u.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"@._:-".contains(&b))
}

/// A version-2 card (DESIGN 14.2, PLAN M8 *Cards are versioned*): the five
/// machine sections and none of version 1's update sections. Mixing the
/// two is refused, so a card is always read in exactly one version.
fn machine_from_raw(
    path: &Path,
    r: &mut RawRecord,
    reg: &ProbeRegistry,
) -> Result<MachineSections, CatalogError> {
    if r.update_plan.is_some() || r.remedy.is_some() {
        return Err(invalid(
            path,
            "[update_plan] and [remedy] belong to version-1 cards; a version-2 card uses \
             [update], [health] and [backup]",
        ));
    }
    if r.kind == Kind::OsPackages {
        return Err(invalid(
            path,
            "an os_packages record is a version-1 card: its evidence is apt_updates",
        ));
    }
    MachineSections::from_tables(
        SectionTables {
            installed: r.installed.take(),
            upstream: r.upstream.take(),
            update: r.update.take(),
            health: r.health.take(),
            backup: r.backup.take(),
        },
        reg,
    )
    .map_err(card_err(path))
}

fn record_from_raw(
    path: &Path,
    mut r: RawRecord,
    reg: &ProbeRegistry,
) -> Result<Record, CatalogError> {
    let machine = match r.card_version {
        None | Some(1) => {
            if r.update.is_some() || r.health.is_some() || r.backup.is_some() {
                return Err(invalid(
                    path,
                    "[update], [health] and [backup] belong to version-2 cards: set \
                     card_version = 2, and use them instead of [update_plan]",
                ));
            }
            None
        }
        Some(machine::CARD_VERSION) => Some(machine_from_raw(path, &mut r, reg)?),
        Some(v) => {
            return Err(invalid(
                path,
                format!("card_version {v} is not supported: use 1 or 2"),
            ));
        }
    };
    if !hosts::validate_id(&r.id) {
        return Err(invalid(path, format!("invalid record id {:?}", r.id)));
    }
    if !hosts::validate_display_name(&r.name) {
        return Err(invalid(path, "name must be 1-80 printable characters"));
    }
    for g in r.parent.iter().chain(r.coordination_group.iter()) {
        if !hosts::validate_id(g) {
            return Err(invalid(path, format!("invalid reference {g:?}")));
        }
    }
    let installed = r
        .installed
        .map(|t| template_for(path, "installed", t, reg, Role::Probe))
        .transpose()?;
    // OS package evidence belongs to the host's OS packages row, and only
    // there (DESIGN 3.7.3).
    if matches!(installed, Some(Template::AptUpdates { .. })) != (r.kind == Kind::OsPackages)
        && installed.is_some()
    {
        return Err(invalid(
            path,
            "apt_updates is the installed reader of an os_packages record, and only of one",
        ));
    }
    let upstream = r
        .upstream
        .map(|t| upstream_from_table(path, t))
        .transpose()?;
    if let Some(u) = &upstream {
        check_scheme_fit(path, installed.as_ref(), u)?;
    }
    let notes = r
        .notes
        .map(|t| adapter_from_table(path, "notes", t))
        .transpose()?;
    let update_plan = r
        .update_plan
        .map(|p| -> Result<UpdatePlan, CatalogError> {
            match (p.steps.is_empty(), p.custom_steps.is_empty()) {
                (true, true) => {
                    return Err(invalid(path, "[update_plan] needs at least one step"));
                }
                (false, false) => {
                    return Err(invalid(
                        path,
                        "[update_plan] has built-in steps or custom steps, not both",
                    ));
                }
                _ => {}
            }
            let steps = p
                .steps
                .into_iter()
                .map(|s| template_for(path, "update_plan", s, reg, Role::Update))
                .collect::<Result<_, _>>()?;
            let pair_err = |e: PairError| invalid(path, format!("[update_plan] {e}"));
            let custom_steps: Vec<CustomStep> = p
                .custom_steps
                .into_iter()
                .map(|s| CustomStep::from_table(s, &r.id).map_err(pair_err))
                .collect::<Result<_, _>>()?;
            let mut ids = BTreeSet::new();
            if let Some(d) = custom_steps.iter().find(|s| !ids.insert(s.id.as_str())) {
                return Err(invalid(
                    path,
                    format!("[update_plan] step id {:?} is used twice", d.id),
                ));
            }
            if let Some(bad) = p.restart.iter().find(|u| !valid_unit(u)) {
                return Err(invalid(path, format!("invalid restart unit {bad:?}")));
            }
            Ok(UpdatePlan {
                steps,
                custom_steps,
                restart: p.restart,
            })
        })
        .transpose()?;
    let remedy = r
        .remedy
        .map(|m| -> Result<Remedy, CatalogError> {
            if !hosts::validate_id(&m.id) || !valid_ref(&m.batch) || !valid_ref(&m.item) {
                return Err(invalid(path, "[remedy] has an invalid id, batch or item"));
            }
            if m.custom_steps.is_empty() {
                return Err(invalid(path, "[remedy] needs a custom step"));
            }
            let pair_err = |e: PairError| invalid(path, format!("[remedy] {e}"));
            let custom_steps: Vec<CustomStep> = m
                .custom_steps
                .into_iter()
                .map(|s| CustomStep::from_table(s, &r.id).map_err(pair_err))
                .collect::<Result<_, _>>()?;
            // Step ids are unique across the record, so attesting one
            // names exactly one pair (review P85-C3).
            let mut ids: BTreeSet<&str> = update_plan
                .iter()
                .flat_map(|p| &p.custom_steps)
                .map(|s| s.id.as_str())
                .collect();
            if let Some(d) = custom_steps.iter().find(|s| !ids.insert(s.id.as_str())) {
                return Err(invalid(
                    path,
                    format!("[remedy] step id {:?} is used twice in the record", d.id),
                ));
            }
            Ok(Remedy {
                id: m.id,
                batch: m.batch,
                item: m.item,
                custom_steps,
            })
        })
        .transpose()?;
    if let Some(a) = &r.about {
        a.validate().map_err(card_err(path))?;
    }
    let mut rec = Record {
        id: r.id,
        name: r.name,
        kind: r.kind,
        host: r.host,
        parent: r.parent,
        coordination_group: r.coordination_group,
        installed,
        upstream,
        notes,
        update_plan,
        remedy,
        about: r.about,
        provenance: Provenance::new(),
        machine,
        account: r.account,
    };
    if let Some(p) = r.provenance {
        rec.provenance =
            card::provenance_from_table(p, &rec.present_sections()).map_err(card_err(path))?;
    }
    Ok(rec)
}

impl Catalog {
    /// Loads `dir/hosts.toml` and `dir/records/*.toml`, validating programs
    /// against the built-in probe registry.
    pub fn load(dir: &Path) -> Result<Catalog, CatalogError> {
        Self::load_with(dir, &ProbeRegistry::builtin())
    }

    /// As [`Catalog::load`], against a given probe registry.
    pub fn load_with(dir: &Path, reg: &ProbeRegistry) -> Result<Catalog, CatalogError> {
        let hosts_path = dir.join("hosts.toml");
        let hosts_src = read(&hosts_path)?;
        let rec_dir = dir.join("records");
        let mut files: Vec<PathBuf> = match fs::read_dir(&rec_dir) {
            Ok(entries) => entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "toml"))
                .collect(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => {
                return Err(CatalogError::Io {
                    path: rec_dir,
                    message: e.to_string(),
                });
            }
        };
        files.sort();
        let records = files
            .into_iter()
            .map(|p| read(&p).map(|src| (p, src)))
            .collect::<Result<Vec<_>, _>>()?;
        Self::build(&hosts_path, &hosts_src, records, reg)
    }

    /// Parses catalog sources as stored in a catalog revision.
    pub fn from_sources(
        src: &CatalogSources,
        reg: &ProbeRegistry,
    ) -> Result<Catalog, CatalogError> {
        let records = src
            .records
            .iter()
            .enumerate()
            .map(|(i, r)| (PathBuf::from(format!("<record {i}>")), r.clone()))
            .collect();
        Self::build(Path::new("<hosts>"), &src.hosts, records, reg)
    }

    /// Parses one record document on its own, as a catalog would: the card
    /// checker's format step (DESIGN 14.2 step 1). What needs the rest of
    /// the catalog (its host, parent and effect-set references) is checked
    /// when the catalog is saved.
    pub fn parse_record(src: &str, reg: &ProbeRegistry) -> Result<Record, CatalogError> {
        let path = Path::new("<card>");
        let raw: RawRecord = parse(path, src)?;
        record_from_raw(path, raw, reg)
    }

    fn build(
        hosts_path: &Path,
        hosts_src: &str,
        record_srcs: Vec<(PathBuf, String)>,
        reg: &ProbeRegistry,
    ) -> Result<Catalog, CatalogError> {
        let raw_hosts: RawHosts = parse(hosts_path, hosts_src)?;
        let mut hosts = Vec::new();
        let mut host_ids = BTreeSet::new();
        for h in raw_hosts.host {
            let spec = host_from_raw(hosts_path, h)?;
            if !host_ids.insert(spec.id.clone()) {
                return Err(CatalogError::Duplicate {
                    what: "host",
                    id: spec.id,
                });
            }
            hosts.push(spec);
        }
        hosts.sort_by(|a, b| a.id.cmp(&b.id));

        let mut records = Vec::new();
        let mut by_id: BTreeMap<String, Kind> = BTreeMap::new();
        for (path, src) in record_srcs {
            let raw: RawRecord = parse(&path, &src)?;
            let rec = record_from_raw(&path, raw, reg)?;
            if by_id.insert(rec.id.clone(), rec.kind).is_some() {
                return Err(CatalogError::Duplicate {
                    what: "record",
                    id: rec.id,
                });
            }
            records.push(rec);
        }
        records.sort_by(|a, b| a.id.cmp(&b.id));

        for r in &records {
            if !host_ids.contains(&r.host) {
                return Err(CatalogError::UnknownHost {
                    record: r.id.clone(),
                    host: r.host.clone(),
                });
            }
            let reference = |m: &str| CatalogError::Reference {
                record: r.id.clone(),
                message: m.to_owned(),
            };
            match (r.kind, &r.parent) {
                (Kind::Component, None) => return Err(reference("a component needs a parent")),
                (Kind::Component, Some(p)) => match by_id.get(p) {
                    Some(Kind::App) => {}
                    Some(_) => return Err(reference("parent must be an app")),
                    None => return Err(reference("unknown parent")),
                },
                (_, Some(_)) => return Err(reference("only components have a parent")),
                (_, None) => {}
            }
            // Review P298-C7: an explicit account binding names one of the
            // host card's per-user accounts, or (P302 §3, shape (c)) its SSH
            // transport login itself, which needs no duplicate per-user
            // enrolment; on an inventory record only.
            if let Some(a) = &r.account {
                let host = hosts.iter().find(|h| h.id == r.host);
                let bound = host.is_some_and(|h| {
                    h.accounts.iter().any(|x| &x.user == a)
                        || matches!(&h.transport, Transport::Ssh { user, .. } if user == a)
                });
                if !bound {
                    return Err(reference(&format!(
                        "account {a:?} is neither the transport login nor a per-user account \
                         of host {:?}",
                        r.host
                    )));
                }
                if r.update_plan.is_some() || r.remedy.is_some() || r.machine.is_some() {
                    return Err(reference(
                        "only an inventory record (no update plan, remedy or machine sections) \
                         may be bound to an account",
                    ));
                }
            }
            // A custom step's effect set names records of this catalog.
            for s in r.update_plan.iter().flat_map(|p| &p.custom_steps) {
                for m in s.effect.iter().flat_map(|e| &e.records) {
                    if !by_id.contains_key(m) {
                        return Err(reference(&format!(
                            "custom step {:?} names unknown record {m:?} in its effect set",
                            s.id
                        )));
                    }
                }
            }
        }
        Ok(Catalog { hosts, records })
    }

    /// The canonical text form; `from_sources` parses it back to an equal
    /// catalog.
    /// The catalog as plans are rendered from it (DESIGN 5.3 point 9): a
    /// record whose own remedy has open obligations, `(record id, remedy
    /// id)` in `open`, updates by the remedy's custom steps instead of its
    /// update plan, keeping the plan's restarts. Another record's
    /// obligations never activate it, whatever its remedy is called
    /// (review P86-C1). Never saved: the catalog itself is unchanged.
    pub fn with_open_remedies(&self, open: &BTreeSet<(String, String)>) -> Catalog {
        let mut cat = self.clone();
        for r in &mut cat.records {
            let id = r.id.clone();
            let Some(m) = r
                .remedy
                .as_ref()
                .filter(|m| open.contains(&(id.clone(), m.id.clone())))
            else {
                continue;
            };
            let restart = r
                .update_plan
                .as_ref()
                .map(|p| p.restart.clone())
                .unwrap_or_default();
            r.update_plan = Some(UpdatePlan {
                steps: Vec::new(),
                custom_steps: m.custom_steps.clone(),
                restart,
            });
        }
        cat
    }

    pub fn to_sources(&self) -> CatalogSources {
        let mut ht = toml::Table::new();
        ht.insert(
            "host".into(),
            toml::Value::Array(self.hosts.iter().map(|h| host_to_table(h).into()).collect()),
        );
        CatalogSources {
            hosts: toml::to_string(&ht).expect("a TOML table serializes"),
            records: self.records.iter().map(Record::to_toml).collect(),
        }
    }

    /// The canonical description of what a record's probe for `axis` does,
    /// including the transport [`EXECUTION_CONTRACT`],
    /// or `None` if the record has no probe on that axis. Store hashes it
    /// into the record's `probe_rev`: any change that alters what is probed
    /// (template, parameters, rendered argv, registry entry, destination)
    /// changes it; a pin or channel change does not.
    pub fn probe_spec(&self, r: &Record, axis: Axis, reg: &ProbeRegistry) -> Option<String> {
        let mut t = toml::Table::new();
        match axis {
            Axis::Installed => {
                let tmpl = r.installed.as_ref()?;
                // The whole execution context except the display name:
                // transport, user, host, port and SSH identity.
                let dest = match self.host(&r.host) {
                    Some(h) => {
                        let mut ht = host_to_table(h);
                        ht.remove("name");
                        toml::Value::Table(ht)
                    }
                    None => format!("{} <unknown>", r.host).into(),
                };
                t.insert("destination".into(), dest);
                t.insert("execution".into(), EXECUTION_CONTRACT.into());
                t.insert("template".into(), tmpl.to_table().into());
                match render(tmpl, reg) {
                    Ok(Rendered::Argv {
                        argv,
                        parser,
                        stream,
                    }) => {
                        t.insert(
                            "argv".into(),
                            toml::Value::Array(argv.into_iter().map(Into::into).collect()),
                        );
                        t.insert("parser".into(), format!("{parser:?} {stream:?}").into());
                    }
                    Ok(Rendered::HttpGet { url, pointer }) => {
                        t.insert("get".into(), format!("{url} {pointer}").into());
                    }
                    Ok(Rendered::AptEvidence {
                        roots,
                        link_roots,
                        stamps,
                        config,
                        simulate,
                        partial,
                    }) => {
                        let list = |v: Vec<String>| {
                            toml::Value::Array(v.into_iter().map(Into::into).collect())
                        };
                        t.insert("apt_roots".into(), list(roots));
                        t.insert("apt_link_roots".into(), list(link_roots));
                        t.insert("apt_stamps".into(), list(stamps));
                        t.insert("apt_config".into(), list(config));
                        t.insert("apt_simulate".into(), list(simulate));
                        t.insert("apt_partial".into(), list(partial));
                        t.insert("read".into(), crate::templates::READ_CONTRACT.into());
                    }
                    Ok(Rendered::FileRead {
                        reader,
                        root,
                        target,
                    }) => {
                        t.insert(
                            "read".into(),
                            format!(
                                "{reader} root={root} target={target} {}",
                                crate::templates::READ_CONTRACT
                            )
                            .into(),
                        );
                    }
                    Err(e) => {
                        t.insert("render_error".into(), e.to_string().into());
                    }
                }
            }
            Axis::Upstream => {
                let u = r.upstream.as_ref()?;
                t.insert("adapter".into(), u.adapter.to_table().into());
                t.insert("scheme".into(), scheme_str(u.scheme).into());
            }
            Axis::Notes => {
                t.insert("adapter".into(), r.notes.as_ref()?.to_table().into());
            }
        }
        Some(toml::to_string(&t).expect("a TOML table serializes"))
    }

    /// The execution context of `host_id` that custom-command trust is
    /// bound to: transport, account, destination and identity. Changing
    /// any of these voids the trust until the owner confirms it again.
    pub fn execution_context(&self, host_id: &str) -> Option<String> {
        let h = self.host(host_id)?;
        Some(match &h.transport {
            Transport::Local => format!("{} local {EXECUTION_CONTRACT}", h.id),
            Transport::Ssh { identity, .. } => format!(
                "{} ssh {} identity={} {EXECUTION_CONTRACT}",
                h.id,
                h.destination_display(),
                identity.as_ref().map_or_else(
                    || "default".to_owned(),
                    |i| i.to_string_lossy().into_owned()
                )
            ),
        })
    }

    /// The value custom-command trust is bound to: a fixed-length digest of
    /// [`Catalog::execution_context`], so renewing trust never outgrows the
    /// stored field, however long the identity path is (review P3-C4).
    pub fn trust_context(&self, host_id: &str) -> Option<String> {
        use sha2::{Digest, Sha256};
        let ctx = self.execution_context(host_id)?;
        let digest = Sha256::digest(ctx.as_bytes());
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        Some(format!("ctx1-sha256:{hex}"))
    }

    /// The execution context of `host_id` in `ctx` (owner decision 76,
    /// review P297 §3; PLAN Task 28b Part 2 Batch 1): for
    /// [`ExecutionContext::Control`], [`Catalog::execution_context`] as
    /// before; for [`ExecutionContext::Account`], that enrolled account's
    /// own login on the host (its user, the host's destination and its
    /// identity), which is another context. `None` for an unknown host, or
    /// an account the host card does not enrol.
    pub fn execution_context_in(&self, host_id: &str, ctx: &ExecutionContext) -> Option<String> {
        match ctx {
            ExecutionContext::Control => self.execution_context(host_id),
            ExecutionContext::Account(user) => {
                let h = self.host(host_id)?;
                // A per-user login, or (review P302 §3) the SSH transport
                // login itself: its own context, apart from the control
                // context, so trust never transfers between them.
                let identity = match h.accounts.iter().find(|a| &a.user == user) {
                    Some(a) => a.identity.clone(),
                    None => match &h.transport {
                        Transport::Ssh {
                            user: login,
                            identity,
                            ..
                        } if login == user => identity.clone(),
                        _ => return None,
                    },
                };
                Some(format!(
                    "{} account {} {} identity={} {EXECUTION_CONTRACT}",
                    h.id,
                    user,
                    h.destination_display(),
                    identity.as_ref().map_or_else(
                        || "default".to_owned(),
                        |i| i.to_string_lossy().into_owned()
                    )
                ))
            }
        }
    }

    /// The value custom-command trust is bound to in `ctx`: for the control
    /// context, [`Catalog::trust_context`] unchanged (`ctx1-`); for an
    /// account, a digest of its own context with another prefix (`ctx2-`),
    /// so trust given for one context never holds in the other.
    pub fn trust_context_in(&self, host_id: &str, ctx: &ExecutionContext) -> Option<String> {
        use sha2::{Digest, Sha256};
        match ctx {
            ExecutionContext::Control => self.trust_context(host_id),
            ExecutionContext::Account(_) => {
                let c = self.execution_context_in(host_id, ctx)?;
                let hex: String = Sha256::digest(c.as_bytes())
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect();
                Some(format!("ctx2-sha256:{hex}"))
            }
        }
    }

    /// The execution context a record's readers are bound to (review
    /// P298-C7): its explicit account binding, or the control context.
    pub fn record_context(r: &Record) -> ExecutionContext {
        r.account
            .clone()
            .map_or(ExecutionContext::Control, ExecutionContext::Account)
    }

    /// Records `source` at `at` as the provenance of every section that has
    /// none, for example `import` for sections an imported file did not
    /// attribute.
    pub fn stamp_missing_provenance(&mut self, source: card::Source, at: DateTime<Utc>) {
        for r in &mut self.records {
            for sec in r.present_sections() {
                r.provenance
                    .entry(sec.to_owned())
                    .or_insert_with(|| card::SectionProvenance::new(source, at));
            }
        }
    }

    /// Keeps the provenance `previous` recorded for each section a record
    /// carries unchanged and unattributed, so importing the same file again
    /// changes nothing.
    pub fn carry_provenance(&mut self, previous: &Catalog) {
        for r in &mut self.records {
            let Some(old) = previous.record(&r.id) else {
                continue;
            };
            let now: toml::Table = r.to_toml().parse().unwrap_or_default();
            let was: toml::Table = old.to_toml().parse().unwrap_or_default();
            for sec in r.present_sections() {
                if !r.provenance.contains_key(sec)
                    && now.get(sec) == was.get(sec)
                    && let Some(p) = old.provenance.get(sec)
                {
                    r.provenance.insert(sec.to_owned(), p.clone());
                }
            }
        }
    }

    /// The other records in `r`'s coordination group, as Review lists them.
    pub fn coordination_members(&self, r: &Record) -> Vec<String> {
        r.coordination_group
            .as_ref()
            .map(|g| {
                self.records
                    .iter()
                    .filter(|o| o.id != r.id && o.coordination_group.as_ref() == Some(g))
                    .map(|o| o.id.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Whether any record's installed probe is a custom command.
    pub fn has_custom_commands(&self) -> bool {
        self.records.iter().any(|r| {
            r.installed.as_ref().is_some_and(Template::is_custom)
                || r.machine.as_ref().is_some_and(|m| {
                    matches!(&m.installed, machine::InstalledReader::Template(t) if t.is_custom())
                })
                || r.update_plan
                    .as_ref()
                    .is_some_and(|p| !p.custom_steps.is_empty())
        })
    }

    pub fn hosts(&self) -> &[HostSpec] {
        &self.hosts
    }

    pub fn records(&self) -> &[Record] {
        &self.records
    }

    pub fn host(&self, id: &str) -> Option<&HostSpec> {
        self.hosts.iter().find(|h| h.id == id)
    }

    pub fn record(&self, id: &str) -> Option<&Record> {
        self.records.iter().find(|r| r.id == id)
    }
}
