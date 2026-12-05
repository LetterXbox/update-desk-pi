//! Owner-trusted custom update steps and their pairs (DESIGN 4.2).
//!
//! A custom step is a raw argv the owner trusted as an update command. Its
//! **pair** is the step together with its candidate probe (what the step
//! would install now), its collateral listing (a complete listing of the
//! manager scope the step can change), its bounded effect set and its
//! declared source. Each command is trusted individually; the owner then
//! attests the pair as a separate act. The attestation is bound to a digest
//! of every member and of the execution context, so changing any of them
//! voids it. Nothing here makes a step approval-ready: custom steps are
//! unpinned (DESIGN 4.2), and approving them is M5's work.

use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::hosts;
use crate::templates::{CustomCommand, TemplateError};

const MAX_MEMBERS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct PairError(pub String);

fn err(m: impl Into<String>) -> PairError {
    PairError(m.into())
}

fn line(field: &str, v: &str, max: usize) -> Result<(), PairError> {
    let n = v.chars().count();
    if n == 0 || n > max || v.chars().any(char::is_control) || v.trim() != v {
        return Err(err(format!(
            "{field} must be 1-{max} characters on one line, without control characters"
        )));
    }
    Ok(())
}

/// The canonical text a digest is taken over, hashed as
/// `<prefix>-sha256:<hex>`. Shared by pair attestation and proposed-command
/// trust so both canonicalize the same way.
pub fn digest(prefix: &str, canonical: &toml::Table) -> String {
    let text = toml::to_string(canonical).expect("a TOML table serializes");
    let hex: String = Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("{prefix}-sha256:{hex}")
}

fn strs(v: &[String]) -> toml::Value {
    toml::Value::Array(v.iter().map(|s| s.as_str().into()).collect())
}

/// The trust fields of a custom command, as stored next to its argv.
fn trust_fields(t: &mut toml::Table, c: &CustomCommand) {
    t.insert("custom_command_trusted_by".into(), "owner".into());
    t.insert(
        "custom_command_trusted_at".into(),
        c.trusted_at()
            .to_rfc3339_opts(SecondsFormat::Secs, true)
            .into(),
    );
    if let Some(ctx) = c.trusted_for() {
        t.insert("custom_command_trusted_for".into(), ctx.into());
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTrusted {
    argv: Vec<String>,
    version_regex: Option<String>,
    custom_command_trusted_by: Option<String>,
    custom_command_trusted_at: Option<String>,
    custom_command_trusted_for: Option<String>,
}

fn trusted(raw: RawTrusted) -> Result<CustomCommand, PairError> {
    let te = |e: TemplateError| err(e.to_string());
    let mut c = CustomCommand::with_parser(
        raw.argv,
        raw.custom_command_trusted_by.as_deref(),
        raw.custom_command_trusted_at.as_deref(),
        raw.version_regex.as_deref(),
    )
    .map_err(te)?;
    if let Some(ctx) = raw.custom_command_trusted_for {
        c = c.for_context(&ctx);
    }
    Ok(c)
}

/// A complete listing's line format: a regex with named groups `name` (the
/// stable identity) and `version`, and an optional end marker for outputs
/// that could otherwise be truncated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListingParser {
    pub line_regex: String,
    pub end_marker: Option<String>,
}

impl ListingParser {
    pub fn new(line_regex: &str, end_marker: Option<&str>) -> Result<Self, PairError> {
        line("collateral.line_regex", line_regex, 512)?;
        let re = regex::Regex::new(line_regex)
            .map_err(|e| err(format!("collateral.line_regex: {e}")))?;
        let names: Vec<_> = re.capture_names().flatten().collect();
        if !names.contains(&"name") || !names.contains(&"version") {
            return Err(err(
                "collateral.line_regex needs named groups `name` and `version`",
            ));
        }
        if let Some(m) = end_marker {
            line("collateral.end_marker", m, 256)?;
        }
        Ok(ListingParser {
            line_regex: line_regex.to_owned(),
            end_marker: end_marker.map(str::to_owned),
        })
    }

    fn put(&self, t: &mut toml::Table) {
        t.insert("line_regex".into(), self.line_regex.as_str().into());
        if let Some(m) = &self.end_marker {
            t.insert("end_marker".into(), m.as_str().into());
        }
    }
}

/// The collateral listing: an owner-trusted command, its listing parser and
/// the manager scope it covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Collateral {
    pub command: CustomCommand,
    pub parser: ListingParser,
    pub scope: String,
}

/// The records and resource keys a step can change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Effect {
    pub records: Vec<String>,
    #[serde(default)]
    pub resources: Vec<String>,
    /// Each record's identity in the collateral listing, where its
    /// installed probe does not name a package (review P16-C2).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub listing_names: std::collections::BTreeMap<String, String>,
}

impl Effect {
    pub fn validate(&self, own_record: &str) -> Result<(), PairError> {
        if self.records.is_empty() || self.records.len() > MAX_MEMBERS {
            return Err(err(format!(
                "effect.records must list 1-{MAX_MEMBERS} records"
            )));
        }
        if !self.records.iter().any(|r| r == own_record) {
            return Err(err("effect.records must include the step's own record"));
        }
        for r in &self.records {
            if !hosts::validate_id(r) {
                return Err(err(format!("effect.records: invalid record id {r:?}")));
            }
        }
        if self.resources.len() > MAX_MEMBERS {
            return Err(err(format!(
                "effect.resources has more than {MAX_MEMBERS} keys"
            )));
        }
        for k in &self.resources {
            let ok = !k.is_empty()
                && k.len() <= 128
                && !k.starts_with('-')
                && k.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._:/@-".contains(&b));
            if !ok {
                return Err(err(format!("effect.resources: invalid key {k:?}")));
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        if let Some(d) = self.records.iter().find(|r| !seen.insert(*r)) {
            return Err(err(format!("effect.records lists {d:?} twice")));
        }
        for (r, name) in &self.listing_names {
            if !self.records.contains(r) {
                return Err(err(format!(
                    "effect.listing_names names {r:?}, which is not in effect.records"
                )));
            }
            line("effect.listing_names", name, 200)?;
        }
        Ok(())
    }

    pub fn to_table(&self) -> toml::Table {
        let mut t = toml::Table::new();
        t.insert("records".into(), strs(&self.records));
        t.insert("resources".into(), strs(&self.resources));
        if !self.listing_names.is_empty() {
            t.insert(
                "listing_names".into(),
                toml::Value::Table(
                    self.listing_names
                        .iter()
                        .map(|(k, v)| (k.clone(), v.as_str().into()))
                        .collect(),
                ),
            );
        }
        t
    }
}

/// The source, channel or repository and configuration both commands use.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepSource {
    pub channel: Option<String>,
    pub repository: Option<String>,
    #[serde(default)]
    pub config_files: Vec<String>,
}

impl StepSource {
    pub fn validate(&self) -> Result<(), PairError> {
        if let Some(c) = &self.channel {
            line("source.channel", c, 120)?;
        }
        if let Some(r) = &self.repository {
            line("source.repository", r, 512)?;
        }
        if self.config_files.len() > 16 {
            return Err(err("source.config_files has more than 16 entries"));
        }
        for f in &self.config_files {
            line("source.config_files", f, 1024)?;
        }
        if *self == StepSource::default() {
            return Err(err("[source] is empty"));
        }
        Ok(())
    }

    pub fn to_table(&self) -> toml::Table {
        let mut t = toml::Table::new();
        if let Some(c) = &self.channel {
            t.insert("channel".into(), c.as_str().into());
        }
        if let Some(r) = &self.repository {
            t.insert("repository".into(), r.as_str().into());
        }
        if !self.config_files.is_empty() {
            t.insert("config_files".into(), strs(&self.config_files));
        }
        t
    }
}

/// The owner's attestation that the candidate and collateral commands
/// model what the step installs and changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attestation {
    pub at: DateTime<Utc>,
    /// [`CustomStep::pair_digest`] when attested.
    pub digest: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAttestation {
    by: String,
    at: String,
    digest: String,
}

/// An owner-trusted custom update step and its pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomStep {
    pub id: String,
    pub command: CustomCommand,
    pub candidate: Option<CustomCommand>,
    pub collateral: Option<Collateral>,
    pub effect: Option<Effect>,
    pub source: Option<StepSource>,
    pub attestation: Option<Attestation>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawStep {
    id: String,
    argv: Vec<String>,
    custom_command_trusted_by: Option<String>,
    custom_command_trusted_at: Option<String>,
    custom_command_trusted_for: Option<String>,
    candidate: Option<RawTrusted>,
    collateral: Option<RawCollateral>,
    effect: Option<Effect>,
    source: Option<StepSource>,
    attestation: Option<RawAttestation>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCollateral {
    argv: Vec<String>,
    line_regex: String,
    end_marker: Option<String>,
    scope: String,
    custom_command_trusted_by: Option<String>,
    custom_command_trusted_at: Option<String>,
    custom_command_trusted_for: Option<String>,
}

/// Where a pair stands. Only [`PairStatus::Attested`] lets a later
/// milestone consider the step; even then it is unpinned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairStatus {
    /// Members are missing (`candidate`, `collateral`, `effect`).
    Incomplete(Vec<&'static str>),
    /// A member's trust does not apply to the current execution context.
    Untrusted(&'static str),
    Unattested,
    /// The attestation no longer matches the pair or its context.
    Void,
    Attested,
}

impl PairStatus {
    pub fn text(&self) -> String {
        match self {
            PairStatus::Incomplete(m) => format!(
                "pair incomplete: no {}; can't tell what this step would install",
                m.join(", no ")
            ),
            PairStatus::Untrusted(m) => {
                format!("the {m} command's trust needs renewal for this host or account")
            }
            PairStatus::Unattested => "pair not attested yet".into(),
            PairStatus::Void => {
                "pair attestation void: a command, parser or context changed since".into()
            }
            PairStatus::Attested => "pair owner-attested".into(),
        }
    }
}

impl CustomStep {
    pub fn from_table(t: toml::Table, own_record: &str) -> Result<Self, PairError> {
        let raw = RawStep::deserialize(toml::Value::Table(t))
            .map_err(|e| err(format!("custom step: {}", e.message())))?;
        if !hosts::validate_id(&raw.id) {
            return Err(err(format!("invalid custom step id {:?}", raw.id)));
        }
        let command = trusted(RawTrusted {
            argv: raw.argv,
            version_regex: None,
            custom_command_trusted_by: raw.custom_command_trusted_by,
            custom_command_trusted_at: raw.custom_command_trusted_at,
            custom_command_trusted_for: raw.custom_command_trusted_for,
        })?;
        let candidate = raw.candidate.map(trusted).transpose()?;
        if let Some(c) = &candidate
            && c.version_regex().is_none()
        {
            return Err(err("candidate needs a version_regex"));
        }
        let collateral = raw
            .collateral
            .map(|c| -> Result<Collateral, PairError> {
                line("collateral.scope", &c.scope, 200)?;
                Ok(Collateral {
                    parser: ListingParser::new(&c.line_regex, c.end_marker.as_deref())?,
                    scope: c.scope,
                    command: trusted(RawTrusted {
                        argv: c.argv,
                        version_regex: None,
                        custom_command_trusted_by: c.custom_command_trusted_by,
                        custom_command_trusted_at: c.custom_command_trusted_at,
                        custom_command_trusted_for: c.custom_command_trusted_for,
                    })?,
                })
            })
            .transpose()?;
        if let Some(e) = &raw.effect {
            e.validate(own_record)?;
        }
        if let Some(s) = &raw.source {
            s.validate()?;
        }
        let attestation = raw
            .attestation
            .map(|a| -> Result<Attestation, PairError> {
                if a.by != "owner" {
                    return Err(err("only the owner can attest a pair"));
                }
                let at = DateTime::parse_from_rfc3339(&a.at)
                    .map_err(|_| err("attestation.at must be RFC 3339"))?
                    .with_timezone(&Utc);
                let ok = a.digest.strip_prefix("pair1-sha256:").is_some_and(|h| {
                    h.len() == 64
                        && h.bytes()
                            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                });
                if !ok {
                    return Err(err(
                        "attestation.digest must be pair1-sha256:<64 hex digits>",
                    ));
                }
                Ok(Attestation {
                    at,
                    digest: a.digest,
                })
            })
            .transpose()?;
        Ok(CustomStep {
            id: raw.id,
            command,
            candidate,
            collateral,
            effect: raw.effect,
            source: raw.source,
            attestation,
        })
    }

    pub fn to_table(&self) -> toml::Table {
        let mut t = toml::Table::new();
        t.insert("id".into(), self.id.as_str().into());
        t.insert("argv".into(), strs(self.command.argv()));
        trust_fields(&mut t, &self.command);
        if let Some(c) = &self.candidate {
            let mut ct = toml::Table::new();
            ct.insert("argv".into(), strs(c.argv()));
            if let Some(r) = c.version_regex() {
                ct.insert("version_regex".into(), r.into());
            }
            trust_fields(&mut ct, c);
            t.insert("candidate".into(), ct.into());
        }
        if let Some(c) = &self.collateral {
            let mut ct = toml::Table::new();
            ct.insert("argv".into(), strs(c.command.argv()));
            c.parser.put(&mut ct);
            ct.insert("scope".into(), c.scope.as_str().into());
            trust_fields(&mut ct, &c.command);
            t.insert("collateral".into(), ct.into());
        }
        if let Some(e) = &self.effect {
            t.insert("effect".into(), e.to_table().into());
        }
        if let Some(s) = &self.source {
            t.insert("source".into(), s.to_table().into());
        }
        if let Some(a) = &self.attestation {
            let mut at = toml::Table::new();
            at.insert("by".into(), "owner".into());
            at.insert(
                "at".into(),
                a.at.to_rfc3339_opts(SecondsFormat::AutoSi, true).into(),
            );
            at.insert("digest".into(), a.digest.as_str().into());
            t.insert("attestation".into(), at.into());
        }
        t
    }

    /// The digest an attestation is bound to: every member's argv and
    /// parser, the effect set, the source and the execution context. Trust
    /// times are not part of it, so renewing a command's trust for the same
    /// context keeps the attestation.
    pub fn pair_digest(&self, context: &str) -> String {
        let mut t = toml::Table::new();
        t.insert("context".into(), context.into());
        t.insert("step".into(), strs(self.command.argv()));
        if let Some(c) = &self.candidate {
            let mut ct = toml::Table::new();
            ct.insert("argv".into(), strs(c.argv()));
            if let Some(r) = c.version_regex() {
                ct.insert("version_regex".into(), r.into());
            }
            t.insert("candidate".into(), ct.into());
        }
        if let Some(c) = &self.collateral {
            let mut ct = toml::Table::new();
            ct.insert("argv".into(), strs(c.command.argv()));
            c.parser.put(&mut ct);
            ct.insert("scope".into(), c.scope.as_str().into());
            t.insert("collateral".into(), ct.into());
        }
        if let Some(e) = &self.effect {
            t.insert("effect".into(), e.to_table().into());
        }
        if let Some(s) = &self.source {
            t.insert("source".into(), s.to_table().into());
        }
        digest("pair1", &t)
    }

    /// The members whose trust does not apply to `context`, by role.
    fn untrusted(&self, context: &str) -> Option<&'static str> {
        let stale = |c: &CustomCommand| c.trusted_for() != Some(context);
        if stale(&self.command) {
            return Some("update");
        }
        if self.candidate.as_ref().is_some_and(stale) {
            return Some("candidate");
        }
        if self.collateral.as_ref().is_some_and(|c| stale(&c.command)) {
            return Some("collateral listing");
        }
        None
    }

    /// The members an attestation needs that the step lacks.
    pub fn missing(&self) -> Vec<&'static str> {
        let mut m = Vec::new();
        if self.candidate.is_none() {
            m.push("candidate");
        }
        if self.collateral.is_none() {
            m.push("collateral listing");
        }
        if self.effect.is_none() {
            m.push("effect set");
        }
        if self.source.is_none() {
            m.push("source");
        }
        m
    }

    /// Where the pair stands for the record's current execution context.
    pub fn status(&self, context: &str) -> PairStatus {
        let missing = self.missing();
        if !missing.is_empty() {
            return PairStatus::Incomplete(missing);
        }
        if let Some(m) = self.untrusted(context) {
            return PairStatus::Untrusted(m);
        }
        match &self.attestation {
            None => PairStatus::Unattested,
            Some(a) if a.digest == self.pair_digest(context) => PairStatus::Attested,
            Some(_) => PairStatus::Void,
        }
    }

    /// Records the owner's attestation. Refused unless the pair is complete
    /// and every member is trusted for `context`.
    pub fn attest(&mut self, context: &str, at: DateTime<Utc>) -> Result<(), PairError> {
        match self.status(context) {
            PairStatus::Incomplete(_) | PairStatus::Untrusted(_) => {
                Err(err(self.status(context).text()))
            }
            _ => {
                self.attestation = Some(Attestation {
                    at,
                    digest: self.pair_digest(context),
                });
                Ok(())
            }
        }
    }
}
