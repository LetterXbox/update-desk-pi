//! Record cards (DESIGN 3.6): the descriptive sections of a record.
//!
//! `[about]`, `[upstream.expect]` and `[provenance]` say what an app is,
//! where it comes from, what data its upstream check expects and who
//! supplied each section. The check never reads them: they are excluded from
//! adapter parameters and from every probe fingerprint, and they carry no
//! authority. In particular provenance cannot trust a command; trust lives
//! only on the command itself.

use std::collections::BTreeMap;

use chrono::{DateTime, SecondsFormat, Utc};
use serde::Deserialize;

/// The record sections provenance can describe. `update_plan` is a
/// version-1 card's; `update`, `health` and `backup` a version-2 card's
/// (DESIGN 14.2).
pub const SECTIONS: [&str; 8] = [
    "about",
    "installed",
    "upstream",
    "notes",
    "update_plan",
    "update",
    "health",
    "backup",
];

const MAX_DOCS: usize = 16;
/// The evidence hashes one section's provenance holds.
pub const MAX_EVIDENCE: usize = 32;
const MAX_URL: usize = 2048;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct CardError(pub String);

fn err(m: impl Into<String>) -> CardError {
    CardError(m.into())
}

/// One line of text: 1 to `max` characters, no control characters, no
/// leading or trailing whitespace.
pub(crate) fn line(field: &str, v: &str, max: usize) -> Result<(), CardError> {
    let n = v.chars().count();
    if n == 0 || n > max || v.chars().any(char::is_control) || v.trim() != v {
        return Err(err(format!(
            "{field} must be 1-{max} characters on one line, without control characters"
        )));
    }
    Ok(())
}

/// Free text: as [`line`], but newlines are allowed.
fn text(field: &str, v: &str, max: usize) -> Result<(), CardError> {
    let n = v.chars().count();
    if n == 0 || n > max || v.chars().any(|c| c.is_control() && c != '\n') || v.trim() != v {
        return Err(err(format!(
            "{field} must be 1-{max} characters without control characters"
        )));
    }
    Ok(())
}

/// `https` only, with a host, no credentials and no fragment.
pub(crate) fn https(field: &str, v: &str) -> Result<(), CardError> {
    let ok = v.len() <= MAX_URL
        && !v.chars().any(|c| c.is_control() || c.is_whitespace())
        && url::Url::parse(v).is_ok_and(|u| {
            u.scheme() == "https"
                && u.host_str().is_some()
                && u.username().is_empty()
                && u.password().is_none()
                && u.fragment().is_none()
        });
    if ok {
        Ok(())
    } else {
        Err(err(format!(
            "{field} must be an https URL with a host, no credentials and no fragment"
        )))
    }
}

/// `[about]`: what the app is and where it comes from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct About {
    pub summary: Option<String>,
    pub vendor: Option<String>,
    pub homepage: Option<String>,
    pub source_repo: Option<String>,
    pub install_method: Option<String>,
    pub install_path: Option<String>,
    #[serde(default)]
    pub docs: Vec<String>,
    pub notes: Option<String>,
}

impl About {
    pub fn validate(&self) -> Result<(), CardError> {
        let opt =
            |f: &str, v: &Option<String>, max| v.as_deref().map_or(Ok(()), |v| line(f, v, max));
        opt("about.summary", &self.summary, 500)?;
        opt("about.vendor", &self.vendor, 120)?;
        opt("about.install_method", &self.install_method, 120)?;
        opt("about.install_path", &self.install_path, 1024)?;
        if let Some(n) = &self.notes {
            text("about.notes", n, 4000)?;
        }
        for (f, v) in [
            ("about.homepage", &self.homepage),
            ("about.source_repo", &self.source_repo),
        ] {
            if let Some(v) = v {
                https(f, v)?;
            }
        }
        if self.docs.len() > MAX_DOCS {
            return Err(err(format!("about.docs has more than {MAX_DOCS} links")));
        }
        for d in &self.docs {
            https("about.docs", d)?;
        }
        if *self == About::default() {
            return Err(err("[about] is empty"));
        }
        Ok(())
    }

    pub fn to_table(&self) -> toml::Table {
        let mut t = toml::Table::new();
        let mut put = |k: &str, v: &Option<String>| {
            if let Some(v) = v {
                t.insert(k.into(), v.as_str().into());
            }
        };
        put("summary", &self.summary);
        put("vendor", &self.vendor);
        put("homepage", &self.homepage);
        put("source_repo", &self.source_repo);
        put("install_method", &self.install_method);
        put("install_path", &self.install_path);
        put("notes", &self.notes);
        if !self.docs.is_empty() {
            t.insert(
                "docs".into(),
                toml::Value::Array(self.docs.iter().map(|d| d.as_str().into()).collect()),
            );
        }
        t
    }
}

/// `[upstream.expect]`: what data the upstream check expects. Shown beside
/// the latest observation; never trusted by the check.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Expect {
    pub data: Option<String>,
    pub example_version: Option<String>,
}

impl Expect {
    pub fn validate(&self) -> Result<(), CardError> {
        if let Some(d) = &self.data {
            line("upstream.expect.data", d, 500)?;
        }
        if let Some(v) = &self.example_version {
            line("upstream.expect.example_version", v, 128)?;
            if v.chars().any(char::is_whitespace) {
                return Err(err("upstream.expect.example_version has whitespace"));
            }
        }
        if *self == Expect::default() {
            return Err(err("[upstream.expect] is empty"));
        }
        Ok(())
    }

    pub fn to_table(&self) -> toml::Table {
        let mut t = toml::Table::new();
        if let Some(d) = &self.data {
            t.insert("data".into(), d.as_str().into());
        }
        if let Some(v) = &self.example_version {
            t.insert("example_version".into(), v.as_str().into());
        }
        t
    }
}

/// Who supplied a section.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Owner,
    Assistant,
    Import,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Owner => "owner",
            Source::Assistant => "assistant",
            Source::Import => "import",
        }
    }
}

/// The provenance of one section: who, when, and for assistant sections
/// the hashes of the exploration evidence the draft was based on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionProvenance {
    pub source: Source,
    pub at: DateTime<Utc>,
    pub evidence: Vec<String>,
}

impl SectionProvenance {
    pub fn new(source: Source, at: DateTime<Utc>) -> Self {
        SectionProvenance {
            source,
            at,
            evidence: Vec::new(),
        }
    }

    pub fn to_table(&self) -> toml::Table {
        let mut t = toml::Table::new();
        t.insert("source".into(), self.source.as_str().into());
        t.insert(
            "at".into(),
            self.at.to_rfc3339_opts(SecondsFormat::AutoSi, true).into(),
        );
        if !self.evidence.is_empty() {
            t.insert(
                "evidence".into(),
                toml::Value::Array(self.evidence.iter().map(|e| e.as_str().into()).collect()),
            );
        }
        t
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSectionProvenance {
    source: Source,
    at: String,
    #[serde(default)]
    evidence: Vec<String>,
}

/// `sha256:` and 64 lower-case hex digits.
pub fn evidence_hash(v: &str) -> bool {
    v.strip_prefix("sha256:").is_some_and(|h| {
        h.len() == 64
            && h.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

/// `[provenance]`: one entry per section, keyed by section name.
pub type Provenance = BTreeMap<String, SectionProvenance>;

/// Parses `[provenance]`. Each key must name a section the record has
/// (`present`); evidence hashes are `sha256:<hex>`.
pub fn provenance_from_table(t: toml::Table, present: &[&str]) -> Result<Provenance, CardError> {
    let mut out = Provenance::new();
    for (k, v) in t {
        if !SECTIONS.contains(&k.as_str()) {
            return Err(err(format!("[provenance] has unknown section {k:?}")));
        }
        if !present.contains(&k.as_str()) {
            return Err(err(format!(
                "[provenance] describes {k:?}, which the record does not have"
            )));
        }
        let raw = RawSectionProvenance::deserialize(v)
            .map_err(|e| err(format!("[provenance.{k}] {}", e.message())))?;
        let at = DateTime::parse_from_rfc3339(&raw.at)
            .map_err(|_| err(format!("[provenance.{k}] at must be RFC 3339")))?
            .with_timezone(&Utc);
        if raw.evidence.len() > MAX_EVIDENCE {
            return Err(err(format!(
                "[provenance.{k}] has more than {MAX_EVIDENCE} evidence hashes"
            )));
        }
        if let Some(bad) = raw.evidence.iter().find(|e| !evidence_hash(e)) {
            return Err(err(format!(
                "[provenance.{k}] evidence {bad:?} is not sha256:<64 hex digits>"
            )));
        }
        out.insert(
            k,
            SectionProvenance {
                source: raw.source,
                at,
                evidence: raw.evidence,
            },
        );
    }
    Ok(out)
}

pub fn provenance_to_table(p: &Provenance) -> toml::Table {
    p.iter()
        .map(|(k, v)| (k.clone(), toml::Value::Table(v.to_table())))
        .collect()
}
