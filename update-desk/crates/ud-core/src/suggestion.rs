//! Suggestions (DESIGN 3.1, 3.6): candidate record cards from discovery or
//! the assistant. Template parameters may name only built-in probe
//! templates, and for `registry_version` only a registry program by bare
//! name; raw argv, paths and unknown programs there are refused. Raw argv
//! travels only as **proposed commands**, a separate type with no
//! capability: each must be trusted by the owner individually before the
//! suggestion can be accepted. Accepting one is an owner action that
//! re-validates it and saves a catalog revision.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::card::About;
use crate::hosts;
use crate::pair::{Effect, ListingParser, StepSource, digest};
use crate::templates::{ProbeRegistry, Role, Template, validate_argv, validate_version_regex};

/// What a proposed command is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    /// Reads the installed version (becomes the record's installed probe).
    InstalledVersion,
    /// Updates the app (becomes a custom update step).
    UpdateStep,
    /// Reports what its update step would install now.
    Candidate,
    /// Lists the manager scope its update step can change, completely.
    CollateralListing,
}

impl Purpose {
    pub fn as_str(self) -> &'static str {
        match self {
            Purpose::InstalledVersion => "installed version",
            Purpose::UpdateStep => "update step",
            Purpose::Candidate => "candidate",
            Purpose::CollateralListing => "collateral listing",
        }
    }
}

/// How a proposed command's output is read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProposedParser {
    /// The first line (installed version) or nothing (update step).
    FirstLine,
    /// The single capture group of a regex.
    VersionRegex { pattern: String },
    /// A complete listing: named groups `name` and `version` per line.
    Listing {
        line_regex: String,
        end_marker: Option<String>,
    },
}

/// A proposed command as the assistant (or another proposer) states it.
/// It carries no trust, provenance or execution context: those are set by
/// the server and the owner, never by the proposer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposedSpec {
    pub id: String,
    pub argv: Vec<String>,
    pub purpose: Purpose,
    pub parser: ProposedParser,
    /// For a candidate or collateral listing: the update step's `id`.
    pub step: Option<String>,
    /// For a collateral listing: the manager scope it covers.
    pub scope: Option<String>,
    /// For an update step: the records and resources it can change.
    pub effect: Option<Effect>,
    /// For an update step: the source both its commands use.
    pub source: Option<StepSource>,
}

/// A proposed command stored with a suggestion. `execution_context` is the
/// suggestion host's trust context when the server stored it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposedCommand {
    pub spec: ProposedSpec,
    pub execution_context: String,
}

impl ProposedSpec {
    /// The digest the owner's trust is bound to: the whole command (argv,
    /// purpose, parser, step, scope, effect set and source) and the
    /// execution context it was trusted for.
    pub fn trust_digest(&self, context: &str) -> String {
        let mut t = toml::Table::new();
        t.insert("context".into(), context.into());
        let spec = toml::Value::try_from(self).expect("a proposed command serializes");
        t.insert("command".into(), spec);
        digest("prop1", &t)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestionSource {
    Owner,
    Assistant,
}

impl SuggestionSource {
    pub fn as_str(self) -> &'static str {
        match self {
            SuggestionSource::Owner => "owner",
            SuggestionSource::Assistant => "assistant",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    pub host: String,
    /// The record ID the suggestion would create.
    pub record_id: String,
    pub name: String,
    /// The installed-probe template table (built-in templates only).
    pub installed: Option<toml::Table>,
    /// The upstream table (adapter, its parameters, scheme, channel and
    /// the descriptive `expect` table).
    pub upstream: Option<toml::Table>,
    pub observed_version: Option<String>,
    pub source: SuggestionSource,
    /// The card's `[about]` section.
    pub about: Option<About>,
    /// Hashes of the exploration evidence the card was based on.
    pub evidence: Vec<String>,
    /// Raw commands, each to be trusted by the owner before acceptance.
    pub proposed: Vec<ProposedCommand>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SuggestionError {
    #[error(
        "suggestions cannot contain commands; custom commands need the owner's trust confirmation"
    )]
    RawCommand,
    #[error("suggestions cannot name executable paths")]
    Path,
    #[error("{0}")]
    Invalid(String),
}

const UPSTREAM_KEYS: [&str; 9] = [
    "adapter",
    "package",
    "repo",
    "url",
    "pointer",
    "scheme",
    "channel",
    "constraint",
    "expect",
];

const MAX_PROPOSED: usize = 16;

fn raw_command_keys(t: &toml::Table) -> bool {
    t.get("template").and_then(toml::Value::as_str) == Some("custom_command")
        || t.keys()
            .any(|k| k == "argv" || k.starts_with("custom_command_"))
}

fn validate_proposed(s: &Suggestion, remedy: bool) -> Result<(), SuggestionError> {
    let inv = |m: String| SuggestionError::Invalid(m);
    if s.proposed.len() > MAX_PROPOSED {
        return Err(inv(format!("more than {MAX_PROPOSED} proposed commands")));
    }
    let specs: Vec<&ProposedSpec> = s.proposed.iter().map(|p| &p.spec).collect();
    let mut ids = BTreeSet::new();
    let steps: BTreeSet<&str> = specs
        .iter()
        .filter(|p| p.purpose == Purpose::UpdateStep)
        .map(|p| p.id.as_str())
        .collect();
    let mut per_step: BTreeMap<(&str, Purpose), usize> = BTreeMap::new();
    for p in &specs {
        if !hosts::validate_id(&p.id) {
            return Err(inv(format!("invalid proposed command id {:?}", p.id)));
        }
        if !ids.insert(p.id.as_str()) {
            return Err(inv(format!("proposed command id {:?} is used twice", p.id)));
        }
        validate_argv(&p.argv).map_err(|e| inv(format!("{}: {e}", p.id)))?;
        let bad = |m: &str| Err(inv(format!("{} ({}): {m}", p.id, p.purpose.as_str())));
        let step_only = p.effect.is_some() || p.source.is_some();
        match p.purpose {
            Purpose::InstalledVersion | Purpose::UpdateStep => {
                if p.step.is_some() || p.scope.is_some() {
                    return bad("only candidates and listings belong to a step");
                }
            }
            Purpose::Candidate | Purpose::CollateralListing => {
                let Some(step) = p.step.as_deref() else {
                    return bad("needs the id of its update step");
                };
                if !steps.contains(step) {
                    return bad("names no update step of this suggestion");
                }
                *per_step.entry((step, p.purpose)).or_default() += 1;
                if step_only {
                    return bad("only an update step declares an effect set and source");
                }
            }
        }
        match (p.purpose, &p.parser) {
            (Purpose::InstalledVersion, ProposedParser::FirstLine)
            | (Purpose::UpdateStep, ProposedParser::FirstLine) => {}
            (
                Purpose::InstalledVersion | Purpose::Candidate,
                ProposedParser::VersionRegex { pattern },
            ) => {
                validate_version_regex(pattern).map_err(|e| inv(format!("{}: {e}", p.id)))?;
            }
            (
                Purpose::CollateralListing,
                ProposedParser::Listing {
                    line_regex,
                    end_marker,
                },
            ) => {
                ListingParser::new(line_regex, end_marker.as_deref())
                    .map_err(|e| inv(format!("{}: {e}", p.id)))?;
                let scope = p.scope.as_deref().unwrap_or_default();
                let n = scope.chars().count();
                if n == 0 || n > 200 || scope.chars().any(char::is_control) {
                    return bad("needs the scope it covers (1-200 characters)");
                }
            }
            _ => return bad("this parser does not fit its purpose"),
        }
        if p.purpose != Purpose::CollateralListing && p.scope.is_some() {
            return bad("only a collateral listing has a scope");
        }
        if p.purpose == Purpose::UpdateStep {
            if let Some(e) = &p.effect {
                e.validate(&s.record_id)
                    .map_err(|e| inv(format!("{}: {e}", p.id)))?;
            }
            if let Some(src) = &p.source {
                src.validate().map_err(|e| inv(format!("{}: {e}", p.id)))?;
            }
        }
    }
    if let Some(((step, purpose), _)) = per_step.iter().find(|(_, n)| **n > 1) {
        return Err(inv(format!(
            "update step {step:?} has more than one {}",
            purpose.as_str()
        )));
    }
    let installed = specs
        .iter()
        .filter(|p| p.purpose == Purpose::InstalledVersion)
        .count();
    if installed > 1 || (installed == 1 && s.installed.is_some()) {
        return Err(inv(
            "a suggestion has one installed probe: a built-in template or one proposed command"
                .into(),
        ));
    }
    // A remedy's record exists and is checked already.
    if !remedy
        && !steps.is_empty()
        && s.upstream.is_none()
        && installed == 0
        && s.installed.is_none()
    {
        return Err(inv("an update step needs a record that is checked".into()));
    }
    Ok(())
}

pub fn validate(s: &Suggestion, reg: &ProbeRegistry) -> Result<(), SuggestionError> {
    let inv = |m: String| SuggestionError::Invalid(m);
    if let Some(installed) = &s.installed {
        if raw_command_keys(installed) {
            return Err(SuggestionError::RawCommand);
        }
        if installed.contains_key("path") {
            return Err(SuggestionError::Path);
        }
        let t = Template::from_table(installed.clone(), reg).map_err(|e| inv(e.to_string()))?;
        if t.role() != Role::Probe || t.is_custom() {
            return Err(inv(format!("{} is not a probe template", t.name())));
        }
    }
    if let Some(u) = &s.upstream
        && raw_command_keys(u)
    {
        return Err(SuggestionError::RawCommand);
    }
    if !hosts::validate_id(&s.host) || !hosts::validate_id(&s.record_id) {
        return Err(inv("invalid host or record id".into()));
    }
    let n = s.name.chars().count();
    if n == 0 || n > 80 || s.name.chars().any(char::is_control) {
        return Err(inv("invalid name".into()));
    }
    if let Some(u) = &s.upstream
        && let Some(k) = u.keys().find(|k| !UPSTREAM_KEYS.contains(&k.as_str()))
    {
        return Err(inv(format!("unexpected upstream field {k:?}")));
    }
    if let Some(a) = &s.about {
        a.validate().map_err(|e| inv(e.to_string()))?;
    }
    if s.evidence.len() > 32
        || s.evidence.iter().any(|e| {
            !e.strip_prefix("sha256:").is_some_and(|h| {
                h.len() == 64
                    && h.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
        })
    {
        return Err(inv("evidence must be up to 32 sha256:<hex> hashes".into()));
    }
    validate_proposed(s, false)
}

/// The owner's trust in one proposed command: when, and the digest it is
/// bound to ([`ProposedSpec::trust_digest`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandTrust {
    pub at: chrono::DateTime<chrono::Utc>,
    pub digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AcceptError {
    #[error("Trust the proposed command {0:?} first")]
    Untrusted(String),
    #[error("The proposed command {0:?} or its host changed since you trusted it; trust it again")]
    Changed(String),
}

fn custom_table(
    argv: &[String],
    regex: Option<&str>,
    trust: &CommandTrust,
    context: &str,
) -> toml::Table {
    let mut t = toml::Table::new();
    t.insert(
        "argv".into(),
        toml::Value::Array(argv.iter().map(|a| a.as_str().into()).collect()),
    );
    if let Some(r) = regex {
        t.insert("version_regex".into(), r.into());
    }
    t.insert("custom_command_trusted_by".into(), "owner".into());
    t.insert(
        "custom_command_trusted_at".into(),
        trust
            .at
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
            .into(),
    );
    t.insert("custom_command_trusted_for".into(), context.into());
    t
}

impl Suggestion {
    /// The record this suggestion would add (kind `app`) with no proposed
    /// commands. See [`Suggestion::accepted_record`].
    pub fn record_toml(&self) -> String {
        self.accepted_record(&BTreeMap::new(), "", None)
            .expect("no proposed commands to trust")
    }

    /// The record this suggestion adds when accepted. Every proposed
    /// command must have the owner's trust (`trust`, by command id) whose
    /// digest matches the command and the host's current `context`. The
    /// trust time written is the time the owner trusted the command.
    /// `assistant_at`, if given, labels the sections the suggestion
    /// supplied as assistant-written from that time, with its evidence.
    pub fn accepted_record(
        &self,
        trust: &BTreeMap<String, CommandTrust>,
        context: &str,
        assistant_at: Option<chrono::DateTime<chrono::Utc>>,
    ) -> Result<String, AcceptError> {
        for p in &self.proposed {
            let Some(tr) = trust.get(&p.spec.id) else {
                return Err(AcceptError::Untrusted(p.spec.id.clone()));
            };
            if p.execution_context != context || tr.digest != p.spec.trust_digest(context) {
                return Err(AcceptError::Changed(p.spec.id.clone()));
            }
        }
        let regex = |p: &ProposedParser| match p {
            ProposedParser::VersionRegex { pattern } => Some(pattern.clone()),
            _ => None,
        };
        let mut t = toml::Table::new();
        t.insert("id".into(), self.record_id.clone().into());
        t.insert("name".into(), self.name.clone().into());
        t.insert("kind".into(), "app".into());
        t.insert("host".into(), self.host.clone().into());
        let mut sections = Vec::new();
        if let Some(i) = &self.installed {
            t.insert("installed".into(), toml::Value::Table(i.clone()));
            sections.push("installed");
        }
        for p in self.proposed.iter().map(|p| &p.spec) {
            if p.purpose == Purpose::InstalledVersion {
                let mut it =
                    custom_table(&p.argv, regex(&p.parser).as_deref(), &trust[&p.id], context);
                it.insert("template".into(), "custom_command".into());
                t.insert("installed".into(), it.into());
                sections.push("installed");
            }
        }
        if let Some(u) = &self.upstream {
            t.insert("upstream".into(), toml::Value::Table(u.clone()));
            sections.push("upstream");
        }
        if let Some(a) = &self.about {
            t.insert("about".into(), a.to_table().into());
            sections.push("about");
        }
        let mut custom_steps = Vec::new();
        for step in self.proposed.iter().map(|p| &p.spec) {
            if step.purpose != Purpose::UpdateStep {
                continue;
            }
            let mut st = custom_table(&step.argv, None, &trust[&step.id], context);
            st.insert("id".into(), step.id.as_str().into());
            for m in self.proposed.iter().map(|p| &p.spec) {
                if m.step.as_deref() != Some(step.id.as_str()) {
                    continue;
                }
                match (&m.purpose, &m.parser) {
                    (Purpose::Candidate, p) => {
                        st.insert(
                            "candidate".into(),
                            custom_table(&m.argv, regex(p).as_deref(), &trust[&m.id], context)
                                .into(),
                        );
                    }
                    (
                        Purpose::CollateralListing,
                        ProposedParser::Listing {
                            line_regex,
                            end_marker,
                        },
                    ) => {
                        let mut ct = custom_table(&m.argv, None, &trust[&m.id], context);
                        ct.insert("line_regex".into(), line_regex.as_str().into());
                        if let Some(e) = end_marker {
                            ct.insert("end_marker".into(), e.as_str().into());
                        }
                        ct.insert("scope".into(), m.scope.clone().unwrap_or_default().into());
                        st.insert("collateral".into(), ct.into());
                    }
                    _ => {}
                }
            }
            if let Some(e) = &step.effect {
                st.insert("effect".into(), e.to_table().into());
            }
            if let Some(s) = &step.source {
                st.insert("source".into(), s.to_table().into());
            }
            custom_steps.push(toml::Value::Table(st));
        }
        if !custom_steps.is_empty() {
            let mut pt = toml::Table::new();
            pt.insert("custom_steps".into(), toml::Value::Array(custom_steps));
            pt.insert("restart".into(), toml::Value::Array(Vec::new()));
            t.insert("update_plan".into(), pt.into());
            sections.push("update_plan");
        }
        if let Some(at) = assistant_at {
            let mut prov = toml::Table::new();
            for sec in sections {
                let mut e = crate::card::SectionProvenance::new(crate::card::Source::Assistant, at);
                e.evidence.clone_from(&self.evidence);
                prov.insert(sec.into(), e.to_table().into());
            }
            if !prov.is_empty() {
                t.insert("provenance".into(), prov.into());
            }
        }
        Ok(toml::to_string(&t).expect("a TOML table serializes"))
    }
}

/// The input of the assistant's `ud_record_suggest` tool (DESIGN 7.4): the
/// schema source for the tool definition. Unknown fields are refused, so a
/// proposer cannot supply trust, provenance, attestation or an execution
/// context.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SuggestInput {
    pub host: String,
    pub name: String,
    /// Built-in probe template and its parameters (all strings).
    pub installed: Option<BTreeMap<String, String>>,
    /// Upstream adapter, its parameters, scheme, channel and constraint.
    pub upstream: Option<BTreeMap<String, String>>,
    /// The descriptive `[upstream.expect]` section.
    pub expect: Option<crate::card::Expect>,
    pub about: Option<About>,
    #[serde(default)]
    pub evidence: Vec<String>,
    #[serde(default)]
    pub proposed: Vec<ProposedSpec>,
    /// A version-2 card's machine sections (`installed`, `upstream`,
    /// `update`, `health` and `backup`, DESIGN 14.2). The card checker,
    /// not the owner, accepts such a card, and only when the desk runs
    /// with `--pi-updates` (PLAN Task 25). It carries no `installed`,
    /// `upstream`, `expect` or `proposed` of version 1.
    #[serde(default)]
    pub card: Option<serde_json::Map<String, serde_json::Value>>,
    /// The discovery session a version-2 card is checked in: its attempts
    /// are counted there.
    #[serde(default)]
    pub session_id: Option<i64>,
}

impl SuggestInput {
    /// The suggestion the server stores: an assistant suggestion whose
    /// proposed commands carry the host's current trust context.
    pub fn into_suggestion(
        self,
        context: &str,
        reg: &ProbeRegistry,
    ) -> Result<Suggestion, SuggestionError> {
        let table = |m: BTreeMap<String, String>| -> toml::Table {
            m.into_iter()
                .map(|(k, v)| (k, toml::Value::String(v)))
                .collect()
        };
        let mut upstream = self.upstream.map(table);
        if let Some(e) = self.expect {
            e.validate()
                .map_err(|e| SuggestionError::Invalid(e.to_string()))?;
            upstream
                .get_or_insert_with(toml::Table::new)
                .insert("expect".into(), e.to_table().into());
        }
        let s = Suggestion {
            record_id: record_id_for(&self.host, &self.name),
            host: self.host,
            name: self.name,
            installed: self.installed.map(table),
            upstream,
            observed_version: None,
            source: SuggestionSource::Assistant,
            about: self.about,
            evidence: self.evidence,
            proposed: self
                .proposed
                .into_iter()
                .map(|spec| ProposedCommand {
                    spec,
                    execution_context: context.to_owned(),
                })
                .collect(),
        };
        validate(&s, reg)?;
        Ok(s)
    }
}

/// A remedy for an existing record (DESIGN 5.3 point 9): one custom update
/// step with its pair (a candidate and a collateral listing), and nothing
/// else. The proposed commands are validated as any suggestion's.
pub fn validate_remedy(s: &Suggestion) -> Result<(), SuggestionError> {
    let inv = |m: &str| Err(SuggestionError::Invalid(m.into()));
    if s.installed.is_some() || s.upstream.is_some() || s.about.is_some() {
        return inv("a remedy has proposed commands only");
    }
    if !hosts::validate_id(&s.host) || !hosts::validate_id(&s.record_id) {
        return inv("invalid host or record id");
    }
    validate_proposed(s, true)?;
    let count = |p: Purpose| s.proposed.iter().filter(|c| c.spec.purpose == p).count();
    if count(Purpose::UpdateStep) != 1
        || count(Purpose::Candidate) != 1
        || count(Purpose::CollateralListing) != 1
        || count(Purpose::InstalledVersion) != 0
    {
        return inv("a remedy is one update step with its candidate and collateral listing");
    }
    Ok(())
}

/// `name` lower-case, with every run of other characters one `-`.
fn slug(name: &str) -> String {
    let mut slug = String::new();
    for c in name.chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.trim_matches('-').to_owned()
}

/// The record ID for a package a lister found (reviews P68-C3, P69-C2):
/// the readable start of `{host}-{family}-{name}`, then always a 48-bit
/// hash of the host, the family and the name exactly as listed. Another
/// name, family or host gives the same ID only by a 48-bit hash collision
/// (improbable, not impossible), whatever is cut or simplified, and no
/// readable ID equals a hashed one: there are none without the hash. Assistant suggestions keep `record_id_for`, which
/// the model can predict for its update steps' effects; matching a
/// lister's ID would take reproducing the hash.
pub fn record_id_exact(host: &str, family: &str, name: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(format!("{host}\0{family}\0{name}").as_bytes());
    let hash: String = digest[..6].iter().map(|b| format!("{b:02x}")).collect();
    let mut head = record_id_for(host, &format!("{family} {name}"));
    head.truncate(63 - 13);
    format!("{}-{hash}", head.trim_end_matches('-'))
}

/// A record ID for `name` on `host`: lower-case, other characters become
/// `-`, at most 63 characters.
pub fn record_id_for(host: &str, name: &str) -> String {
    let mut id = format!("{host}-{}", slug(name));
    id.truncate(63);
    id.trim_end_matches('-').to_owned()
}
