//! Built-in command templates, the probe registry and owner-trusted custom
//! commands (DESIGN 3.1, 4.2).
//!
//! Templates render argv; no parameter is ever passed to a shell. Executables
//! come from the template itself or from the probe registry, never from a
//! parameter, except an owner-entered absolute path whose basename must equal
//! the registry program.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::hosts::plain_absolute_path;
use crate::version::{self, Scheme};

const BUILTIN_REGISTRY: &str = include_str!("../../../templates/probes.toml");

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TemplateError {
    #[error("missing `template` key")]
    MissingTemplate,
    #[error("unknown template {0:?}")]
    UnknownTemplate(String),
    #[error("{template}: {message}")]
    Shape { template: String, message: String },
    #[error("{template}.{field}: {reason}")]
    Param {
        template: &'static str,
        field: &'static str,
        reason: String,
    },
    #[error("program {program:?} is not in the probe registry")]
    NotInRegistry { program: String },
    #[error("program {program:?} is registered for {declared:?}, not this use")]
    WrongCapability {
        program: String,
        declared: Capability,
    },
    #[error("custom command: {0}")]
    Trust(String),
    #[error("template {0} cannot be rendered here")]
    NotRenderable(&'static str),
    #[error("probe registry: {0}")]
    Registry(String),
}

fn param(template: &'static str, field: &'static str, reason: impl Into<String>) -> TemplateError {
    TemplateError::Param {
        template,
        field,
        reason: reason.into(),
    }
}

// ---------------------------------------------------------------------------
// Output parsers

/// How a probe's output becomes a version string. Serialized into rendered
/// plans and snapshots (DESIGN 4.1).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Parser {
    /// The first line, trimmed; `None` if empty.
    FirstLine,
    /// The single capture group of a regex.
    Regex { pattern: String },
    /// `npm ls --json` output: `dependencies.<package>.version`.
    NpmLsJson { package: String },
    /// A JSON document's string or number at an RFC 6901 pointer.
    JsonPointer { pointer: String },
    /// `dpkg-query -W -f='${db:Status-Abbrev}\t${Version}\n'` for one
    /// package: the version only when the package is installed and
    /// healthy (DESIGN 3.7.2). [`dpkg_state`] classifies the rest.
    DpkgStatus,
}

/// What dpkg says about one package (DESIGN 3.7.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DpkgState {
    /// `ii` or `hi`, with no error flag.
    Installed { version: String },
    /// Status not-installed (`n`) or config-files (`c`).
    Absent { config_remains: bool },
    /// Files may be on the host without a healthy install.
    Unhealthy { abbrev: String },
}

/// Error classes for a dpkg package that is not healthily installed
/// (DESIGN 3.7.2). They read as such on the page; anything else that goes
/// wrong is a failed query, which never reads as absence.
/// The arguments every npm read carries so that it writes nothing into the
/// home of the login it runs as: no debug log, no update check, and a cache
/// where nothing can be written, since npm 9 writes its update check's stamp
/// beside the cache even with the check off.
pub const NPM_NO_WRITE: [&str; 3] = [
    "--logs-max=0",
    "--no-update-notifier",
    "--cache=/dev/null/npm-cache",
];

pub const DPKG_NOT_INSTALLED: &str = "not_installed";
pub const DPKG_CONFIG_REMAINS: &str = "not_installed_config_remains";
pub const DPKG_UNHEALTHY_PREFIX: &str = "unhealthy_";

/// How an observation's error class reads on the page.
pub fn detail_text(class: &str) -> String {
    match class {
        DPKG_NOT_INSTALLED => "not installed on this host".into(),
        DPKG_CONFIG_REMAINS => "not installed on this host; configuration files remain".into(),
        "reader_unavailable" => {
            "reader unavailable: stage the read helper on this host (Monitoring, Hosts)".into()
        }
        "read_failed" => "the read helper could not read this host's records".into(),
        "helper_hash_mismatch" => {
            "the staged read helper's hash could not be verified; stage it again (Monitoring, Hosts)"
                .into()
        }
        "helper_outdated" => {
            "the staged read helper is an older build; stage it again (Monitoring, Hosts)".into()
        }
        "helper_untrusted" => {
            "the read helper, or a folder containing it, could be replaced by another account"
                .into()
        }
        crate::checker::class::PROGRAM_SYSTEM_CONTEXT => SYSTEM_CONTEXT_REFUSAL.into(),
        crate::checker::class::IMAGE_DIGEST_SYSTEM_CONTEXT => IMAGE_DIGEST_REFUSAL.into(),
        crate::checker::class::CUSTOM_SYSTEM_CONTEXT => CUSTOM_REFUSAL.into(),
        "partial" => "the install records could not be read whole".into(),
        "uncertain" => "the install records do not show one installed version".into(),
        "opt_link_missing" => {
            "several versions are installed and the opt link names none of them".into()
        }
        "parse_failed" => "the install receipt is missing or invalid".into(),
        // A card's installed read whose value does not parse under the
        // card's scheme; the value is not shown (owner decision 53).
        "installed_unparsed" => {
            "the installed version read does not parse under the card's scheme".into()
        }
        c => match c.strip_prefix(DPKG_UNHEALTHY_PREFIX) {
            Some(abbrev) => format!("installed but unhealthy: dpkg state {abbrev}"),
            None => c.to_owned(),
        },
    }
}

/// The format `dpkg_version` asks `dpkg-query` for.
/// dpkg-query expands the `\t` and `\n` escapes itself.
pub const DPKG_STATUS_FORMAT: &str = r"--showformat=${db:Status-Abbrev}\t${Version}\n";

/// Classifies `dpkg-query` stdout from a run that exited 0: exactly one
/// line of exactly two tab-separated fields, the first a three-character
/// status abbreviation (selection, status, error flag). `None` is a
/// failed query, never absence.
pub fn dpkg_state(stdout: &str) -> Option<DpkgState> {
    let line = stdout.strip_suffix('\n')?;
    if line.contains('\n') {
        return None;
    }
    let (abbrev, version) = line.split_once('\t')?;
    if version.contains('\t') {
        return None;
    }
    let &[want, status, flag] = abbrev.as_bytes() else {
        return None;
    };
    if !b"uihrp".contains(&want) || !b"ncHUFWti".contains(&status) || !b" R".contains(&flag) {
        return None;
    }
    let unhealthy = || {
        Some(DpkgState::Unhealthy {
            abbrev: abbrev.trim_end().to_owned(),
        })
    };
    if flag == b'R' {
        return unhealthy();
    }
    match (want, status) {
        (_, b'n') => Some(DpkgState::Absent {
            config_remains: false,
        }),
        (_, b'c') => Some(DpkgState::Absent {
            config_remains: true,
        }),
        (b'i' | b'h', b'i') => {
            let v = version.trim();
            (!v.is_empty() && v == version).then(|| DpkgState::Installed {
                version: v.to_owned(),
            })
        }
        (b'r' | b'p', b'i') => unhealthy(),
        (_, b'H' | b'U' | b'F' | b'W' | b't') => unhealthy(),
        _ => None,
    }
}

impl Parser {
    pub(crate) fn regex(pattern: &str) -> Result<Self, String> {
        let re = regex::Regex::new(pattern).map_err(|e| e.to_string())?;
        if re.captures_len() != 2 {
            return Err(format!("{pattern:?} must have exactly one capture group"));
        }
        Ok(Parser::Regex {
            pattern: pattern.to_owned(),
        })
    }

    pub fn parse(&self, output: &str) -> Option<String> {
        let nonempty = |s: &str| Some(s.trim().to_owned()).filter(|s| !s.is_empty());
        match self {
            Parser::FirstLine => output.lines().next().and_then(nonempty),
            Parser::Regex { pattern } => regex::Regex::new(pattern)
                .ok()?
                .captures(output)?
                .get(1)
                .and_then(|m| nonempty(m.as_str())),
            Parser::NpmLsJson { package } => {
                let v: serde_json::Value = serde_json::from_str(output).ok()?;
                v.get("dependencies")?
                    .get(package)?
                    .get("version")?
                    .as_str()
                    .and_then(nonempty)
            }
            Parser::JsonPointer { pointer } => {
                let v: serde_json::Value = serde_json::from_str(output).ok()?;
                match v.pointer(pointer)? {
                    serde_json::Value::String(s) => nonempty(s),
                    serde_json::Value::Number(n) => Some(n.to_string()),
                    _ => None,
                }
            }
            Parser::DpkgStatus => match dpkg_state(output)? {
                DpkgState::Installed { version } => Some(version),
                _ => None,
            },
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawParser {
    Named(String),
    Regex { regex: String },
}

impl RawParser {
    fn build(self) -> Result<Parser, String> {
        match self {
            RawParser::Named(n) if n == "first_line" => Ok(Parser::FirstLine),
            RawParser::Named(n) => Err(format!("unknown parser {n:?}")),
            RawParser::Regex { regex } => Parser::regex(&regex),
        }
    }
}

// ---------------------------------------------------------------------------
// Probe registry

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Capability {
    Version,
    Hash,
    Quiescence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stream {
    #[default]
    Stdout,
    Stderr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HashAlgorithm {
    Sha256,
    Sha512,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionEntry {
    pub argv: Vec<String>,
    pub parser: Parser,
    pub stream: Stream,
    pub side_effects: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HashEntry {
    /// Contains `{file}` exactly once.
    pub argv: Vec<String>,
    pub algorithm: HashAlgorithm,
    pub parser: Parser,
    pub side_effects: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuiescenceEntry {
    pub program: String,
    pub argv: Vec<String>,
    /// What is appended to `argv`, if anything.
    pub argument: Option<QuiescenceArgument>,
    pub side_effects: String,
}

/// A value a quiescence probe takes from the quarantined hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuiescenceArgument {
    /// The frozen artifact path, regex-escaped (for `pgrep -f`).
    ArtifactPath,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRegistry {
    rev: u32,
    #[serde(default)]
    version: BTreeMap<String, RawVersion>,
    #[serde(default)]
    hash: BTreeMap<String, RawHash>,
    #[serde(default)]
    quiescence: BTreeMap<String, RawQuiescence>,
    #[serde(default)]
    explore: BTreeMap<String, RawExplore>,
    #[serde(default)]
    os: BTreeMap<String, RawOs>,
    #[serde(default)]
    apt: Option<RawApt>,
}

/// An `[os.<purpose>]` entry (DESIGN 3.7.3): a fixed argv with its
/// execution contract, every field required.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawOs {
    program: String,
    argv: Vec<String>,
    cwd: String,
    config_files: String,
    network: String,
    fs_effects: String,
    side_effects: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawApt {
    supported_stamps: Vec<String>,
}

/// A command behind OS package evidence (DESIGN 3.7.3), with its
/// reviewed execution contract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OsEntry {
    pub program: String,
    /// Without the program.
    pub argv: Vec<String>,
    pub cwd: String,
    pub config_files: String,
    pub network: String,
    pub fs_effects: String,
    pub side_effects: String,
}

/// An `[explore.<program>]` entry: every field is required, so an entry
/// without its execution contract is refused (DESIGN 7.8).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawExplore {
    argv: Vec<Vec<String>>,
    cwd: String,
    env: Vec<String>,
    config_files: String,
    network: String,
    fs_effects: String,
    side_effects: String,
}

/// A read-only listing the assistant may run while exploring a host
/// (DESIGN 7.8), with its reviewed execution contract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExploreEntry {
    /// The exact argv shapes allowed (without the program).
    pub argv: Vec<Vec<String>>,
    /// Always `/`; the transport enforces it for every command.
    pub cwd: String,
    pub config_files: String,
    pub network: String,
    pub fs_effects: String,
    pub side_effects: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawVersion {
    argv: Vec<String>,
    parser: RawParser,
    #[serde(default)]
    stream: Stream,
    side_effects: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawHash {
    argv: Vec<String>,
    algorithm: HashAlgorithm,
    parser: RawParser,
    side_effects: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawQuiescence {
    program: String,
    argv: Vec<String>,
    argument: Option<QuiescenceArgument>,
    side_effects: String,
}

/// The reviewed set of programs Update Desk may execute by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeRegistry {
    rev: u32,
    version: BTreeMap<String, VersionEntry>,
    hash: BTreeMap<String, HashEntry>,
    quiescence: BTreeMap<String, QuiescenceEntry>,
    explore: BTreeMap<String, ExploreEntry>,
    os: BTreeMap<String, OsEntry>,
    apt_stamps: Vec<String>,
}

fn valid_program_name(p: &str) -> bool {
    let b = p.as_bytes();
    !b.is_empty()
        && b.len() <= 64
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"._+-".contains(c))
}

/// Plain arguments, where the fixed Python reader (which has newlines) may
/// stand in for one.
fn plain_args_or_reader(argv: &[String]) -> bool {
    argv.iter().all(|a| {
        a == PY_METADATA_CODE
            || (!a.is_empty() && !a.chars().any(|c| c.is_control() && c != '\t' && c != '\n'))
    })
}

fn plain_args(argv: &[String]) -> bool {
    argv.iter()
        .all(|a| !a.is_empty() && !a.chars().any(char::is_control))
}

/// The revision of the probe registry compiled into this binary: the
/// SHA-256 of `templates/probes.toml`, recorded in snapshots.
pub fn probe_registry_rev() -> String {
    use sha2::{Digest, Sha256};
    let hex: String = Sha256::digest(BUILTIN_REGISTRY.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("sha256:{hex}")
}

impl ProbeRegistry {
    /// The registry compiled into this binary.
    pub fn builtin() -> Self {
        static BUILTIN: OnceLock<ProbeRegistry> = OnceLock::new();
        BUILTIN
            .get_or_init(|| {
                ProbeRegistry::from_toml(BUILTIN_REGISTRY)
                    .expect("templates/probes.toml is validated by tests")
            })
            .clone()
    }

    pub fn from_toml(src: &str) -> Result<Self, TemplateError> {
        let reg = |m: String| TemplateError::Registry(m);
        let raw: RawRegistry = toml::from_str(src).map_err(|e| reg(e.message().to_owned()))?;
        if raw.rev == 0 {
            return Err(reg("rev must be at least 1".into()));
        }
        let note = |key: &str, n: &str| -> Result<String, TemplateError> {
            if n.trim().len() < 20 {
                Err(reg(format!(
                    "{key}: side_effects note is missing or too short"
                )))
            } else {
                Ok(n.trim().to_owned())
            }
        };
        let mut seen: BTreeMap<String, Capability> = BTreeMap::new();
        let mut claim = |program: &str, cap: Capability| -> Result<(), TemplateError> {
            if !valid_program_name(program) {
                return Err(reg(format!("invalid program name {program:?}")));
            }
            if let Some(prev) = seen.insert(program.to_owned(), cap) {
                return Err(reg(format!(
                    "{program} is declared for both {prev:?} and {cap:?}"
                )));
            }
            Ok(())
        };
        let mut out = ProbeRegistry {
            rev: raw.rev,
            version: BTreeMap::new(),
            hash: BTreeMap::new(),
            quiescence: BTreeMap::new(),
            explore: BTreeMap::new(),
            os: BTreeMap::new(),
            apt_stamps: Vec::new(),
        };
        for (program, e) in raw.version {
            claim(&program, Capability::Version)?;
            if !plain_args(&e.argv) {
                return Err(reg(format!("version.{program}: invalid argv")));
            }
            out.version.insert(
                program.clone(),
                VersionEntry {
                    argv: e.argv,
                    parser: e
                        .parser
                        .build()
                        .map_err(|m| reg(format!("version.{program}: {m}")))?,
                    stream: e.stream,
                    side_effects: note(&program, &e.side_effects)?,
                },
            );
        }
        for (program, e) in raw.hash {
            claim(&program, Capability::Hash)?;
            if !plain_args(&e.argv) || e.argv.iter().filter(|a| *a == "{file}").count() != 1 {
                return Err(reg(format!(
                    "hash.{program}: argv must contain {{file}} exactly once"
                )));
            }
            out.hash.insert(
                program.clone(),
                HashEntry {
                    argv: e.argv,
                    algorithm: e.algorithm,
                    parser: e
                        .parser
                        .build()
                        .map_err(|m| reg(format!("hash.{program}: {m}")))?,
                    side_effects: note(&program, &e.side_effects)?,
                },
            );
        }
        for (kind, e) in raw.quiescence {
            if !valid_program_name(&kind) {
                return Err(reg(format!("invalid resource kind {kind:?}")));
            }
            claim(&e.program, Capability::Quiescence)?;
            if !plain_args(&e.argv) {
                return Err(reg(format!("quiescence.{kind}: invalid argv")));
            }
            let side_effects = note(&kind, &e.side_effects)?;
            out.quiescence.insert(
                kind,
                QuiescenceEntry {
                    program: e.program,
                    argv: e.argv,
                    argument: e.argument,
                    side_effects,
                },
            );
        }
        // Exploration is its own list: a program may also have a version
        // entry, whose argv exploration may run too.
        for (program, e) in raw.explore {
            if !valid_program_name(&program) {
                return Err(reg(format!("invalid program name {program:?}")));
            }
            let key = format!("explore.{program}");
            if e.cwd != "/" {
                return Err(reg(format!("{key}: cwd must be /")));
            }
            // The transport passes only the fixed environment.
            if !e.env.is_empty() {
                return Err(reg(format!("{key}: env is not supported yet")));
            }
            let argv: Vec<Vec<String>> = e
                .argv
                .into_iter()
                .map(|shape| {
                    shape
                        .into_iter()
                        .map(|a| a.replace("{py_metadata_reader}", PY_METADATA_CODE))
                        .collect()
                })
                .collect();
            if argv.is_empty()
                || argv
                    .iter()
                    .any(|a| a.is_empty() || !plain_args_or_reader(a))
            {
                return Err(reg(format!("{key}: invalid argv")));
            }
            let contract = |field: &str, n: &str| note(&format!("{key}.{field}"), n);
            out.explore.insert(
                program,
                ExploreEntry {
                    argv,
                    cwd: e.cwd,
                    config_files: contract("config_files", &e.config_files)?,
                    network: contract("network", &e.network)?,
                    fs_effects: contract("fs_effects", &e.fs_effects)?,
                    side_effects: contract("side_effects", &e.side_effects)?,
                },
            );
        }
        for (purpose, e) in raw.os {
            let key = format!("os.{purpose}");
            if !valid_program_name(&purpose) || !valid_program_name(&e.program) {
                return Err(reg(format!("{key}: invalid name")));
            }
            if e.cwd != "/" {
                return Err(reg(format!("{key}: cwd must be /")));
            }
            if e.argv.is_empty() || !plain_args(&e.argv) {
                return Err(reg(format!("{key}: invalid argv")));
            }
            let contract = |field: &str, n: &str| note(&format!("{key}.{field}"), n);
            out.os.insert(
                purpose,
                OsEntry {
                    program: e.program,
                    argv: e.argv,
                    cwd: e.cwd,
                    config_files: contract("config_files", &e.config_files)?,
                    network: contract("network", &e.network)?,
                    fs_effects: contract("fs_effects", &e.fs_effects)?,
                    side_effects: contract("side_effects", &e.side_effects)?,
                },
            );
        }
        if let Some(apt) = raw.apt {
            if apt
                .supported_stamps
                .iter()
                .any(|s| s.is_empty() || s.contains('/') || s.starts_with('.') || s.len() > 64)
            {
                return Err(reg("apt.supported_stamps: invalid name".into()));
            }
            out.apt_stamps = apt.supported_stamps;
        }
        Ok(out)
    }

    /// The full argv of an OS evidence command.
    pub fn os_argv(&self, purpose: &str) -> Option<Vec<String>> {
        let e = self.os.get(purpose)?;
        Some(
            std::iter::once(e.program.clone())
                .chain(e.argv.iter().cloned())
                .collect(),
        )
    }

    /// The refresh stamps read, in the periodic root (DESIGN 3.7.3).
    pub fn apt_stamps(&self) -> &[String] {
        &self.apt_stamps
    }

    /// The exploration entry for `program`, if it has one.
    pub fn explore_entry(&self, program: &str) -> Option<&ExploreEntry> {
        self.explore.get(program)
    }

    /// Every exploration program with its exact argv shapes, by program.
    pub fn explore_commands(&self) -> impl Iterator<Item = (&str, &[Vec<String>])> {
        self.explore
            .iter()
            .map(|(p, e)| (p.as_str(), e.argv.as_slice()))
    }

    /// Whether exploration may run `program` with exactly `args`: one of
    /// its `[explore.*]` shapes, or its `[version.*]` argv (DESIGN 7.8).
    pub fn explore_allows(&self, program: &str, args: &[String]) -> bool {
        self.explore
            .get(program)
            .is_some_and(|e| e.argv.iter().any(|a| a == args))
            || self.version.get(program).is_some_and(|v| v.argv == args)
    }

    pub fn rev(&self) -> u32 {
        self.rev
    }

    fn declared(&self, program: &str) -> Option<Capability> {
        if self.version.contains_key(program) {
            Some(Capability::Version)
        } else if self.hash.contains_key(program) {
            Some(Capability::Hash)
        } else if self.quiescence.values().any(|q| q.program == program) {
            Some(Capability::Quiescence)
        } else {
            None
        }
    }

    fn refuse(&self, program: &str) -> TemplateError {
        match self.declared(program) {
            Some(declared) => TemplateError::WrongCapability {
                program: program.to_owned(),
                declared,
            },
            None => TemplateError::NotInRegistry {
                program: program.to_owned(),
            },
        }
    }

    pub fn version_entry(&self, program: &str) -> Result<&VersionEntry, TemplateError> {
        self.version
            .get(program)
            .ok_or_else(|| self.refuse(program))
    }

    pub fn hash_entry(&self, program: &str) -> Result<&HashEntry, TemplateError> {
        self.hash.get(program).ok_or_else(|| self.refuse(program))
    }

    /// Advisory quiescence probe for a resource kind, if any.
    pub fn quiescence_entry(&self, resource_kind: &str) -> Option<&QuiescenceEntry> {
        self.quiescence.get(resource_kind)
    }

    /// Every entry key with its capability. Quiescence entries are keyed by
    /// resource kind.
    pub fn entries(&self) -> Vec<(&str, Capability)> {
        let v = self
            .version
            .keys()
            .map(|k| (k.as_str(), Capability::Version));
        let h = self.hash.keys().map(|k| (k.as_str(), Capability::Hash));
        let q = self
            .quiescence
            .keys()
            .map(|k| (k.as_str(), Capability::Quiescence));
        v.chain(h).chain(q).collect()
    }

    pub fn side_effect_note(&self, cap: Capability, key: &str) -> Option<&str> {
        match cap {
            Capability::Version => self.version.get(key).map(|e| e.side_effects.as_str()),
            Capability::Hash => self.hash.get(key).map(|e| e.side_effects.as_str()),
            Capability::Quiescence => self.quiescence.get(key).map(|e| e.side_effects.as_str()),
        }
    }
}

// ---------------------------------------------------------------------------
// Custom commands

/// Who trusted a custom command. Only the owner can.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustedBy {
    Owner,
}

/// An owner-trusted raw argv. Badged *Custom* everywhere; never run by
/// assistant-requested re-checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomCommand {
    argv: Vec<String>,
    trusted_by: TrustedBy,
    trusted_at: DateTime<Utc>,
    /// The execution context (host, transport, account, identity) the owner
    /// trusted it for; see `Catalog::execution_context`. `None` (or a
    /// different context) means the trust no longer applies and the
    /// command is not run.
    trusted_for: Option<String>,
    parser: Parser,
}

/// The bounds every raw argv must meet, trusted or only proposed: 1-64
/// non-empty arguments without control characters.
pub fn validate_argv(argv: &[String]) -> Result<(), TemplateError> {
    let trust = |m: &str| TemplateError::Trust(m.to_owned());
    if argv.is_empty() || argv.len() > 64 || !plain_args(argv) {
        return Err(trust("argv must be 1-64 non-empty arguments"));
    }
    if argv.iter().any(|a| a.contains('\0') || a.len() > 4096) {
        return Err(trust("argv contains NUL or an argument over 4096 bytes"));
    }
    Ok(())
}

/// Checks a version pattern as a custom command would use it.
pub fn validate_version_regex(pattern: &str) -> Result<(), TemplateError> {
    Parser::regex(pattern)
        .map(|_| ())
        .map_err(TemplateError::Trust)
}

impl CustomCommand {
    pub fn new(
        argv: Vec<String>,
        trusted_by: Option<&str>,
        trusted_at: Option<&str>,
    ) -> Result<Self, TemplateError> {
        Self::with_parser(argv, trusted_by, trusted_at, None)
    }

    pub fn with_parser(
        argv: Vec<String>,
        trusted_by: Option<&str>,
        trusted_at: Option<&str>,
        version_regex: Option<&str>,
    ) -> Result<Self, TemplateError> {
        let trust = |m: &str| TemplateError::Trust(m.to_owned());
        validate_argv(&argv)?;
        let trusted_by = match trusted_by {
            Some("owner") => TrustedBy::Owner,
            Some(_) => return Err(trust("only the owner can trust a custom command")),
            None => return Err(trust("custom_command_trusted_by is required")),
        };
        let trusted_at = trusted_at
            .ok_or_else(|| trust("custom_command_trusted_at is required"))
            .and_then(|t| {
                DateTime::parse_from_rfc3339(t)
                    .map(|d| d.with_timezone(&Utc))
                    .map_err(|_| trust("custom_command_trusted_at must be RFC 3339"))
            })?;
        let parser = match version_regex {
            Some(r) => Parser::regex(r).map_err(TemplateError::Trust)?,
            None => Parser::FirstLine,
        };
        Ok(CustomCommand {
            argv,
            trusted_by,
            trusted_at,
            trusted_for: None,
            parser,
        })
    }

    pub fn argv(&self) -> &[String] {
        &self.argv
    }

    pub fn trusted_by(&self) -> TrustedBy {
        self.trusted_by
    }

    pub fn trusted_at(&self) -> DateTime<Utc> {
        self.trusted_at
    }

    pub fn trusted_for(&self) -> Option<&str> {
        self.trusted_for.as_deref()
    }

    /// The version pattern, if the command has one.
    pub fn version_regex(&self) -> Option<&str> {
        match &self.parser {
            Parser::Regex { pattern } => Some(pattern),
            _ => None,
        }
    }

    /// Binds the trust to an execution context.
    pub fn for_context(mut self, context: &str) -> Self {
        self.trusted_for = Some(context.to_owned());
        self
    }
}

// ---------------------------------------------------------------------------
// Templates

/// What an update template's install command actually enforces (DESIGN 4.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Guarantee {
    /// The exact bytes are fixed (digest or hashed archive).
    Enforced,
    /// The top-level artifact is fixed; dependencies resolve at install.
    EnforcedTopLevel,
    /// Checked against the package index; bytes can change after approval.
    IndexChecked,
    /// Only the version is fixed; the artifact resolves at install.
    VersionOnly,
    /// An owner-trusted custom step: installs whatever its source serves at
    /// run time. Approvable only with the safeguards of DESIGN 4.2 (M5).
    Unpinned,
}

impl Guarantee {
    /// Whether a template with this guarantee can be approval-ready (v1 has
    /// no override).
    pub fn approval_ready(self) -> bool {
        matches!(self, Guarantee::Enforced | Guarantee::EnforcedTopLevel)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Reads an installed version or upstream document.
    Probe,
    /// Changes a host; rendered and frozen at Review (Task 9).
    Update,
    /// Lists installed software on a host (Task 7).
    Discovery,
}

/// The registry programs an exploration may run in system context: 15.2.9's
/// fixed metadata readers. Any other is refused there (DESIGN 15.3).
pub const SYSTEM_CONTEXT_PROGRAMS: [&str; 1] = ["dpkg-query"];

/// Why a program reader or listing is refused in system context (DESIGN
/// 15.3's reader boundary, ruling P310 point 5).
pub const SYSTEM_CONTEXT_REFUSAL: &str = "a program reader is refused in system context (the \
     control login, or the desk's own account): read the version with a file reader (15.3)";

/// Why a `docker_image_digest` reader is refused in system context (DESIGN
/// 15.3's reader boundary): its digest comes only from the root wrapper's
/// compose read of a container item.
pub const IMAGE_DIGEST_REFUSAL: &str = "an image digest is read only through the root \
     wrapper's compose read of a container item; the docker CLI never runs through the control \
     login (15.3)";

/// Why an owner-trusted custom command reader is refused in system context
/// (DESIGN 15.2.9's table, 15.3's reader boundary).
pub const CUSTOM_REFUSAL: &str = "a custom command runs only as the item's enrolled account, \
     once approved on its card; it never runs through the control login (15.2.9)";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Template {
    // Probes.
    RegistryVersion {
        program: String,
        path: Option<PathBuf>,
    },
    NpmGlobalVersion {
        package: String,
    },
    PipVersion {
        package: String,
    },
    DpkgVersion {
        package: String,
    },
    /// Homebrew's recorded formula version, read from the Cellar without
    /// running `brew` (DESIGN 3.7.1).
    BrewFormulaVersion {
        formula: String,
        prefix: String,
    },
    /// Homebrew's recorded cask version, read from the Caskroom without
    /// running `brew` (DESIGN 3.7.1).
    BrewCaskVersion {
        cask: String,
        prefix: String,
    },
    /// A self-updating app's active version, from its runtime state file;
    /// the app never runs (DESIGN 3.7.4).
    RuntimeStateVersion {
        state_root: String,
        state_file: String,
        versions_root: String,
        bin: String,
    },
    /// A vendor-release app's current release, from its `current` link,
    /// manifest and launcher; the app never runs (DESIGN 3.7.4).
    ReleaseLinkVersion {
        prefix: String,
        platform: String,
        manifest: String,
        launcher: String,
    },
    /// An `os_packages` row's pending-update evidence on an APT host
    /// (DESIGN 3.7.3): never `apt update`. It reads APT's own trees,
    /// [`APT_ROOTS`], the ones `apt-config` and the simulation use (review
    /// P102-C1); only the keyring link roots are the owner's.
    AptUpdates {
        link_roots: Vec<String>,
    },
    DockerImageDigest {
        image: String,
    },
    HttpJsonVersion {
        url: String,
        pointer: String,
    },
    Custom(CustomCommand),
    // Updates (DESIGN 4.2).
    NpmGlobalInstall {
        package: String,
    },
    AptInstallExact {
        packages: Vec<String>,
    },
    AptInstallDebs {
        packages: Vec<String>,
    },
    DockerPullDigest {
        image: String,
    },
    VendorArchive {
        url: String,
    },
    PipInstall {
        package: String,
    },
    // Discovery.
    NpmGlobalList,
    DpkgList,
    PipList,
    BrewList,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PRegistryVersion {
    program: String,
    path: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PPackage {
    package: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PImage {
    image: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PBrewFormula {
    formula: String,
    prefix: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PBrewCask {
    cask: String,
    prefix: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PRuntimeState {
    state_root: String,
    state_file: String,
    versions_root: String,
    bin: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PAptUpdates {
    link_roots: Option<Vec<String>>,
}

/// The trees OS package evidence reads (DESIGN 3.7.3): `/etc/apt`, the
/// lists and the periodic stamps, as APT itself uses them. They are fixed,
/// so the scans and the two registry commands describe one package state
/// (review P102-C1); settings relocated with `Dir::` are out of scope.
pub const APT_ROOTS: [&str; 3] = ["/etc/apt", "/var/lib/apt/lists", "/var/lib/apt/periodic"];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PReleaseLink {
    prefix: String,
    platform: String,
    manifest: String,
    launcher: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PHttpJson {
    url: String,
    pointer: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PUrl {
    url: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PPackages {
    packages: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PCustom {
    argv: Vec<String>,
    custom_command_trusted_by: Option<String>,
    custom_command_trusted_at: Option<String>,
    custom_command_trusted_for: Option<String>,
    version_regex: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PNone {}

fn params<T: DeserializeOwned>(name: &str, rest: toml::Table) -> Result<T, TemplateError> {
    T::deserialize(toml::Value::Table(rest)).map_err(|e| TemplateError::Shape {
        template: name.to_owned(),
        message: e.message().to_owned(),
    })
}

fn no_dash(t: &'static str, f: &'static str, v: &str) -> Result<(), TemplateError> {
    if v.starts_with('-') {
        Err(param(t, f, "must not start with '-'"))
    } else {
        Ok(())
    }
}

/// npm package names, optionally scoped.
pub(crate) fn npm_package(t: &'static str, v: &str) -> Result<String, TemplateError> {
    no_dash(t, "package", v)?;
    let part = |p: &str| {
        let b = p.as_bytes();
        !b.is_empty()
            && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
            && b.iter()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"._~-".contains(c))
    };
    let ok = v.len() <= 214
        && match v.strip_prefix('@') {
            Some(scoped) => scoped
                .split_once('/')
                .is_some_and(|(s, n)| part(s) && part(n)),
            None => part(v),
        };
    if ok {
        Ok(v.to_owned())
    } else {
        Err(param(t, "package", "not a valid npm package name"))
    }
}

/// PyPI project names.
pub(crate) fn pip_package(t: &'static str, v: &str) -> Result<String, TemplateError> {
    no_dash(t, "package", v)?;
    let b = v.as_bytes();
    let ok = !b.is_empty()
        && b.len() <= 100
        && b[0].is_ascii_alphanumeric()
        && b[b.len() - 1].is_ascii_alphanumeric()
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(c));
    if ok {
        Ok(v.to_owned())
    } else {
        Err(param(t, "package", "not a valid Python project name"))
    }
}

/// Debian package names, with an optional `:arch` qualifier.
/// A Homebrew formula name or cask token (DESIGN 3.7.1):
/// `^[a-z0-9][a-z0-9@._+-]{0,99}$`, without `..`.
pub fn brew_name_ok(v: &str) -> bool {
    let b = v.as_bytes();
    !b.is_empty()
        && b.len() <= 100
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"@._+-".contains(c))
        && !v.contains("..")
}

fn brew_name(t: &'static str, f: &'static str, v: &str) -> Result<String, TemplateError> {
    if !brew_name_ok(v) {
        return Err(param(t, f, "must be a Homebrew formula name or cask token"));
    }
    Ok(v.to_owned())
}

/// A root a file-based reader reads beneath (DESIGN 3.7.0): absolute, no
/// `.`, `..` or empty component, no control character, no trailing `/`.
pub fn read_root_ok(v: &str) -> bool {
    v.len() <= 512
        && v.strip_prefix('/').is_some_and(|rest| {
            !rest.is_empty()
                && rest.split('/').all(|c| {
                    !c.is_empty() && c != "." && c != ".." && !c.chars().any(char::is_control)
                })
        })
}

fn read_root(t: &'static str, v: &str) -> Result<String, TemplateError> {
    read_root_field(t, "prefix", v)
}

fn read_root_field(t: &'static str, f: &'static str, v: &str) -> Result<String, TemplateError> {
    if !read_root_ok(v) {
        return Err(param(
            t,
            f,
            "must be an absolute path with no ., .. or empty component",
        ));
    }
    Ok(v.to_owned())
}

/// A path relative to a reader's root: components only, none empty, `.`
/// or `..`, no control character.
pub fn read_rel_ok(v: &str) -> bool {
    v.len() <= 512
        && !v.is_empty()
        && v.split('/')
            .all(|c| !c.is_empty() && c != "." && c != ".." && !c.chars().any(char::is_control))
}

fn read_rel(t: &'static str, f: &'static str, v: &str) -> Result<String, TemplateError> {
    if !read_rel_ok(v) {
        return Err(param(
            t,
            f,
            "must be a relative path with no ., .. or empty component",
        ));
    }
    Ok(v.to_owned())
}

/// A release platform name, as a manifest states it.
fn platform_name(t: &'static str, v: &str) -> Result<String, TemplateError> {
    let b = v.as_bytes();
    let ok = !b.is_empty()
        && b.len() <= 64
        && b[0].is_ascii_alphanumeric()
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(c));
    if !ok {
        return Err(param(
            t,
            "platform",
            "must be a platform name such as linux-x64",
        ));
    }
    Ok(v.to_owned())
}

/// What file-based readers promise (DESIGN 3.7.0); part of their probe
/// fingerprint.
pub const READ_CONTRACT: &str = "read contract 3.7.0, protocol 1";

fn deb_package(t: &'static str, v: &str) -> Result<String, TemplateError> {
    no_dash(t, "package", v)?;
    let (name, arch) = match v.split_once(':') {
        Some((n, a)) => (n, Some(a)),
        None => (v, None),
    };
    let nb = name.as_bytes();
    let name_ok = nb.len() >= 2
        && nb.len() <= 128
        && (nb[0].is_ascii_lowercase() || nb[0].is_ascii_digit())
        && nb
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"+.-".contains(c));
    let arch_ok = arch.is_none_or(|a| {
        !a.is_empty()
            && a.len() <= 32
            && a.bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
    });
    if name_ok && arch_ok {
        Ok(v.to_owned())
    } else {
        Err(param(t, "package", "not a valid Debian package name"))
    }
}

fn apt_pin(t: &'static str, v: &str) -> Result<String, TemplateError> {
    no_dash(t, "packages", v)?;
    let (name, ver) = v
        .split_once('=')
        .ok_or_else(|| param(t, "packages", "each entry must be name=version"))?;
    deb_package(t, name).map_err(|_| param(t, "packages", "not a valid Debian package name"))?;
    version::validate(Scheme::Debian, ver)
        .map_err(|_| param(t, "packages", "not a valid Debian version"))?;
    Ok(v.to_owned())
}

pub(crate) fn docker_image(t: &'static str, v: &str) -> Result<String, TemplateError> {
    no_dash(t, "image", v)?;
    let b = v.as_bytes();
    let ok = !b.is_empty()
        && b.len() <= 255
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && !v.contains("//")
        && !v.ends_with(['/', ':', '.'])
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || b"._:/-".contains(c));
    if ok {
        Ok(v.to_owned())
    } else {
        Err(param(t, "image", "not a valid image reference (no digest)"))
    }
}

/// `http`/`https` only, with a host, no credentials and no fragment.
fn http_url(t: &'static str, v: &str) -> Result<String, TemplateError> {
    let u = url::Url::parse(v).map_err(|_| param(t, "url", "not a URL"))?;
    let ok = matches!(u.scheme(), "http" | "https")
        && u.host_str().is_some()
        && u.username().is_empty()
        && u.password().is_none()
        && u.fragment().is_none()
        && v.len() <= 2048;
    if ok {
        Ok(u.to_string())
    } else {
        Err(param(
            t,
            "url",
            "must be http(s) with a host, no credentials, no fragment",
        ))
    }
}

pub(crate) fn json_pointer(t: &'static str, v: &str) -> Result<String, TemplateError> {
    if (v.is_empty() || v.starts_with('/')) && !v.chars().any(char::is_control) && v.len() <= 256 {
        Ok(v.to_owned())
    } else {
        Err(param(t, "pointer", "must be an RFC 6901 JSON pointer"))
    }
}

fn registry_version(p: PRegistryVersion, reg: &ProbeRegistry) -> Result<Template, TemplateError> {
    const T: &str = "registry_version";
    no_dash(T, "program", &p.program)?;
    reg.version_entry(&p.program)?;
    let path = match p.path {
        None => None,
        Some(raw) => {
            let path = plain_absolute_path(&raw)
                .ok_or_else(|| param(T, "path", "must be a plain absolute path"))?;
            if path.file_name().and_then(|n| n.to_str()) != Some(p.program.as_str()) {
                return Err(param(T, "path", "basename must equal the registry program"));
            }
            Some(path)
        }
    };
    Ok(Template::RegistryVersion {
        program: p.program,
        path,
    })
}

impl Template {
    /// Parses a TOML table with a `template` key. Each template's parameter
    /// table is parsed with unknown fields denied, so raw argv cannot be
    /// smuggled next to a built-in template.
    pub fn from_table(mut t: toml::Table, reg: &ProbeRegistry) -> Result<Self, TemplateError> {
        let name = match t.remove("template") {
            Some(toml::Value::String(s)) => s,
            Some(_) => return Err(TemplateError::UnknownTemplate("<non-string>".into())),
            None => return Err(TemplateError::MissingTemplate),
        };
        let n = name.as_str();
        Ok(match n {
            "registry_version" => registry_version(params(n, t)?, reg)?,
            "npm_global_version" => Template::NpmGlobalVersion {
                package: npm_package("npm_global_version", &params::<PPackage>(n, t)?.package)?,
            },
            "pip_version" => Template::PipVersion {
                package: pip_package("pip_version", &params::<PPackage>(n, t)?.package)?,
            },
            "dpkg_version" => Template::DpkgVersion {
                package: deb_package("dpkg_version", &params::<PPackage>(n, t)?.package)?,
            },
            "brew_formula_version" => {
                let p: PBrewFormula = params(n, t)?;
                Template::BrewFormulaVersion {
                    formula: brew_name("brew_formula_version", "formula", &p.formula)?,
                    prefix: read_root("brew_formula_version", &p.prefix)?,
                }
            }
            "brew_cask_version" => {
                let p: PBrewCask = params(n, t)?;
                Template::BrewCaskVersion {
                    cask: brew_name("brew_cask_version", "cask", &p.cask)?,
                    prefix: read_root("brew_cask_version", &p.prefix)?,
                }
            }
            "runtime_state_version" => {
                let tn = "runtime_state_version";
                let p: PRuntimeState = params(n, t)?;
                Template::RuntimeStateVersion {
                    state_root: read_root_field(tn, "state_root", &p.state_root)?,
                    state_file: read_rel(tn, "state_file", &p.state_file)?,
                    versions_root: read_root_field(tn, "versions_root", &p.versions_root)?,
                    bin: read_rel(tn, "bin", &p.bin)?,
                }
            }
            "apt_updates" => {
                let tn = "apt_updates";
                let p: PAptUpdates = params(n, t)?;
                let link_roots = p
                    .link_roots
                    .unwrap_or_else(|| vec!["/usr/share/keyrings".into()]);
                if link_roots.len() > 16 {
                    return Err(param(tn, "link_roots", "at most 16"));
                }
                Template::AptUpdates {
                    link_roots: link_roots
                        .iter()
                        .map(|r| read_root_field(tn, "link_roots", r))
                        .collect::<Result<_, _>>()?,
                }
            }
            "release_link_version" => {
                let tn = "release_link_version";
                let p: PReleaseLink = params(n, t)?;
                Template::ReleaseLinkVersion {
                    prefix: read_root(tn, &p.prefix)?,
                    platform: platform_name(tn, &p.platform)?,
                    manifest: read_rel(tn, "manifest", &p.manifest)?,
                    launcher: read_rel(tn, "launcher", &p.launcher)?,
                }
            }
            "docker_image_digest" => Template::DockerImageDigest {
                image: docker_image("docker_image_digest", &params::<PImage>(n, t)?.image)?,
            },
            "http_json_version" => {
                let p: PHttpJson = params(n, t)?;
                Template::HttpJsonVersion {
                    url: http_url("http_json_version", &p.url)?,
                    pointer: json_pointer("http_json_version", &p.pointer)?,
                }
            }
            "custom_command" => {
                let p: PCustom = params(n, t)?;
                let mut c = CustomCommand::with_parser(
                    p.argv,
                    p.custom_command_trusted_by.as_deref(),
                    p.custom_command_trusted_at.as_deref(),
                    p.version_regex.as_deref(),
                )?;
                if let Some(ctx) = p.custom_command_trusted_for {
                    if ctx.is_empty() || ctx.len() > 512 || ctx.chars().any(char::is_control) {
                        return Err(TemplateError::Trust("invalid trust context".into()));
                    }
                    c = c.for_context(&ctx);
                }
                Template::Custom(c)
            }
            "npm_global_install" => Template::NpmGlobalInstall {
                package: npm_package("npm_global_install", &params::<PPackage>(n, t)?.package)?,
            },
            "apt_install_exact" | "apt_install_debs" => {
                let tn: &'static str = if n == "apt_install_exact" {
                    "apt_install_exact"
                } else {
                    "apt_install_debs"
                };
                let p: PPackages = params(n, t)?;
                if p.packages.is_empty() || p.packages.len() > 256 {
                    return Err(param(tn, "packages", "must list 1-256 packages"));
                }
                let packages = p
                    .packages
                    .iter()
                    .map(|v| apt_pin(tn, v))
                    .collect::<Result<_, _>>()?;
                if tn == "apt_install_exact" {
                    Template::AptInstallExact { packages }
                } else {
                    Template::AptInstallDebs { packages }
                }
            }
            "docker_pull_digest" => Template::DockerPullDigest {
                image: docker_image("docker_pull_digest", &params::<PImage>(n, t)?.image)?,
            },
            "vendor_archive" => Template::VendorArchive {
                url: http_url("vendor_archive", &params::<PUrl>(n, t)?.url)?,
            },
            "pip_install" => Template::PipInstall {
                package: pip_package("pip_install", &params::<PPackage>(n, t)?.package)?,
            },
            "npm_global_list" | "dpkg_list" | "pip_list" | "brew_list" => {
                params::<PNone>(n, t)?;
                match n {
                    "npm_global_list" => Template::NpmGlobalList,
                    "dpkg_list" => Template::DpkgList,
                    "brew_list" => Template::BrewList,
                    _ => Template::PipList,
                }
            }
            _ => return Err(TemplateError::UnknownTemplate(name)),
        })
    }

    /// A reader that runs a program (DESIGN 15.3's reader boundary): never
    /// in system context, the control login's or the desk's own account's.
    pub fn runs_program(&self) -> bool {
        matches!(
            self,
            Template::RegistryVersion { .. }
                | Template::NpmGlobalVersion { .. }
                | Template::PipVersion { .. }
        )
    }

    /// The class and reason of a reader refused in system context (DESIGN
    /// 15.3): a program reader; a `docker_image_digest` reader, whose
    /// digest only the root wrapper's compose read gives; and a custom
    /// command, which runs only as an enrolled account (15.2.9).
    pub fn system_context_refusal(&self) -> Option<(&'static str, &'static str)> {
        use crate::checker::class;
        match self {
            Template::DockerImageDigest { .. } => {
                Some((class::IMAGE_DIGEST_SYSTEM_CONTEXT, IMAGE_DIGEST_REFUSAL))
            }
            Template::Custom(_) => Some((class::CUSTOM_SYSTEM_CONTEXT, CUSTOM_REFUSAL)),
            t if t.runs_program() => Some((class::PROGRAM_SYSTEM_CONTEXT, SYSTEM_CONTEXT_REFUSAL)),
            _ => None,
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Template::RegistryVersion { .. } => "registry_version",
            Template::NpmGlobalVersion { .. } => "npm_global_version",
            Template::PipVersion { .. } => "pip_version",
            Template::DpkgVersion { .. } => "dpkg_version",
            Template::BrewFormulaVersion { .. } => "brew_formula_version",
            Template::BrewCaskVersion { .. } => "brew_cask_version",
            Template::RuntimeStateVersion { .. } => "runtime_state_version",
            Template::ReleaseLinkVersion { .. } => "release_link_version",
            Template::AptUpdates { .. } => "apt_updates",
            Template::DockerImageDigest { .. } => "docker_image_digest",
            Template::HttpJsonVersion { .. } => "http_json_version",
            Template::Custom(_) => "custom_command",
            Template::NpmGlobalInstall { .. } => "npm_global_install",
            Template::AptInstallExact { .. } => "apt_install_exact",
            Template::AptInstallDebs { .. } => "apt_install_debs",
            Template::DockerPullDigest { .. } => "docker_pull_digest",
            Template::VendorArchive { .. } => "vendor_archive",
            Template::PipInstall { .. } => "pip_install",
            Template::NpmGlobalList => "npm_global_list",
            Template::DpkgList => "dpkg_list",
            Template::PipList => "pip_list",
            Template::BrewList => "brew_list",
        }
    }

    pub fn role(&self) -> Role {
        match self {
            Template::RegistryVersion { .. }
            | Template::NpmGlobalVersion { .. }
            | Template::PipVersion { .. }
            | Template::DpkgVersion { .. }
            | Template::BrewFormulaVersion { .. }
            | Template::BrewCaskVersion { .. }
            | Template::RuntimeStateVersion { .. }
            | Template::ReleaseLinkVersion { .. }
            | Template::AptUpdates { .. }
            | Template::DockerImageDigest { .. }
            | Template::HttpJsonVersion { .. }
            | Template::Custom(_) => Role::Probe,
            Template::NpmGlobalInstall { .. }
            | Template::AptInstallExact { .. }
            | Template::AptInstallDebs { .. }
            | Template::DockerPullDigest { .. }
            | Template::VendorArchive { .. }
            | Template::PipInstall { .. } => Role::Update,
            Template::NpmGlobalList
            | Template::DpkgList
            | Template::PipList
            | Template::BrewList => Role::Discovery,
        }
    }

    /// The artifact guarantee of an update template; `None` for others.
    pub fn guarantee(&self) -> Option<Guarantee> {
        match self {
            Template::NpmGlobalInstall { .. } | Template::AptInstallDebs { .. } => {
                Some(Guarantee::EnforcedTopLevel)
            }
            Template::AptInstallExact { .. } => Some(Guarantee::IndexChecked),
            Template::DockerPullDigest { .. } | Template::VendorArchive { .. } => {
                Some(Guarantee::Enforced)
            }
            Template::PipInstall { .. } => Some(Guarantee::VersionOnly),
            _ => None,
        }
    }

    /// Whether the step installs a file Update Desk downloaded into its own
    /// `artifacts/` directory, which v1 can deliver to local hosts only.
    pub fn needs_artifact_delivery(&self) -> bool {
        matches!(
            self,
            Template::NpmGlobalInstall { .. }
                | Template::AptInstallDebs { .. }
                | Template::VendorArchive { .. }
        )
    }

    pub fn is_custom(&self) -> bool {
        matches!(self, Template::Custom(_))
    }

    /// The executor resource an update step holds on `host` (DESIGN 5.2):
    /// steps that change the same package manager state serialize.
    pub fn resource_key(&self, host: &str) -> Option<String> {
        let kind = match self {
            Template::NpmGlobalInstall { .. } => "npm_global",
            Template::AptInstallExact { .. } | Template::AptInstallDebs { .. } => "dpkg",
            Template::PipInstall { .. } => "pip",
            Template::DockerPullDigest { .. } => "docker",
            Template::VendorArchive { .. } => "vendor_archive",
            _ => return None,
        };
        Some(format!("{host}/{kind}"))
    }

    /// Bump a template's revision whenever what it renders changes.
    pub fn rev(&self) -> String {
        format!("{}@1", self.name())
    }

    /// The canonical TOML table this template parses from.
    pub fn to_table(&self) -> toml::Table {
        let mut t = toml::Table::new();
        let mut put = |k: &str, v: toml::Value| {
            t.insert(k.to_owned(), v);
        };
        put("template", self.name().into());
        let strs = |v: &[String]| toml::Value::Array(v.iter().map(|s| s.as_str().into()).collect());
        match self {
            Template::RegistryVersion { program, path } => {
                put("program", program.as_str().into());
                if let Some(p) = path {
                    put("path", p.to_string_lossy().as_ref().into());
                }
            }
            Template::NpmGlobalVersion { package }
            | Template::PipVersion { package }
            | Template::DpkgVersion { package }
            | Template::NpmGlobalInstall { package }
            | Template::PipInstall { package } => put("package", package.as_str().into()),
            Template::DockerImageDigest { image } | Template::DockerPullDigest { image } => {
                put("image", image.as_str().into())
            }
            Template::BrewFormulaVersion { formula, prefix } => {
                put("formula", formula.as_str().into());
                put("prefix", prefix.as_str().into());
            }
            Template::BrewCaskVersion { cask, prefix } => {
                put("cask", cask.as_str().into());
                put("prefix", prefix.as_str().into());
            }
            Template::RuntimeStateVersion {
                state_root,
                state_file,
                versions_root,
                bin,
            } => {
                put("state_root", state_root.as_str().into());
                put("state_file", state_file.as_str().into());
                put("versions_root", versions_root.as_str().into());
                put("bin", bin.as_str().into());
            }
            Template::AptUpdates { link_roots } => put("link_roots", strs(link_roots)),
            Template::ReleaseLinkVersion {
                prefix,
                platform,
                manifest,
                launcher,
            } => {
                put("prefix", prefix.as_str().into());
                put("platform", platform.as_str().into());
                put("manifest", manifest.as_str().into());
                put("launcher", launcher.as_str().into());
            }
            Template::HttpJsonVersion { url, pointer } => {
                put("url", url.as_str().into());
                put("pointer", pointer.as_str().into());
            }
            Template::VendorArchive { url } => put("url", url.as_str().into()),
            Template::AptInstallExact { packages } | Template::AptInstallDebs { packages } => {
                put("packages", strs(packages))
            }
            Template::Custom(c) => {
                put("argv", strs(&c.argv));
                if let Parser::Regex { pattern } = &c.parser {
                    put("version_regex", pattern.as_str().into());
                }
                put("custom_command_trusted_by", "owner".into());
                put(
                    "custom_command_trusted_at",
                    c.trusted_at
                        .to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true)
                        .into(),
                );
                if let Some(ctx) = &c.trusted_for {
                    put("custom_command_trusted_for", ctx.as_str().into());
                }
            }
            Template::NpmGlobalList
            | Template::DpkgList
            | Template::PipList
            | Template::BrewList => {}
        }
        t
    }
}

/// A rendered probe: an argv to run without a shell, a GET request, or a
/// file-based read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rendered {
    Argv {
        argv: Vec<String>,
        parser: Parser,
        stream: Stream,
    },
    HttpGet {
        url: String,
        pointer: String,
    },
    /// A file-based reader under the read contract (DESIGN 3.7.0): no
    /// program runs.
    FileRead {
        reader: &'static str,
        root: String,
        target: String,
    },
    /// OS package evidence (DESIGN 3.7.3): reads beneath these roots, and
    /// the registry's two commands.
    AptEvidence {
        roots: Vec<String>,
        link_roots: Vec<String>,
        stamps: Vec<String>,
        config: Vec<String>,
        simulate: Vec<String>,
        /// Lists `partial/` with the owner's sudo rule (owner decision
        /// 2026-10-29).
        partial: Vec<String>,
    },
}

fn argv(parts: &[&str], tail: &str) -> Vec<String> {
    parts
        .iter()
        .copied()
        .chain(std::iter::once(tail))
        .map(str::to_owned)
        .collect()
}

/// Renders a probe template. Update templates are rendered against a
/// resolved artifact at Review (Task 9) and discovery templates by the
/// discovery runner (Task 7); both are refused here.
/// Reports Python package versions as the host's normal Python sees them
/// (owner decision 14, DESIGN 3.1; reviews P1-D2 to P8). Run as `python3
/// -c` with `version <name>` or `list`, from `/` with the fixed environment
/// (the transport's execution contract):
/// - Python starts normally, so its own rules decide the package roots and
///   their order: venvs, the user site, `.pth` files and start-up hooks.
///   Those hooks belong to the account the command runs as; running them is
///   the same trust as any `registry_version` probe running installed
///   software, and hostile same-account code is outside the threat model
///   (DESIGN 1, Non-goals). pip itself never runs, and the working directory
///   is `/`, so no module is imported from a directory the transport chose.
/// - Before any metadata is read (but after Python's start-up), the soft
///   address-space limit is lowered to at most 1 GiB, never raised above an
///   existing lower limit. This is best effort: where `RLIMIT_AS` is missing
///   or cannot be set (macOS, for example) the read is uncapped, bounded only
///   by the transport's timeout and output limit.
/// - A version containing whitespace is malformed and treated as
///   unreadable. In `version` mode stdout must be exactly `Version: <v>\n`;
///   anything else a start-up file prints makes the probe fail (P9-C1).
/// - One selection rule for both modes: in `importlib.metadata`'s
///   `sys.path` order, the first distribution whose canonical `Name`
///   (`[-_.]+` to `-`, lowercase) matches wins.
/// - A distribution whose metadata cannot be read has no known identity. In
///   `version` mode, one before the match exits 4 rather than reporting a
///   later copy; no match exits 1. `list` prints `{"entries": [...] (at
///   most 1000), "truncated", "unreadable", "uncertain"}`; versions after the
///   first unreadable distribution are `null` and counted as `uncertain`.
/// - The result is `metadata_only` and never approval-ready by itself.
pub const PY_METADATA_CODE: &str = "import sys,re,json\ntry:\n    import resource\n    s,h=resource.getrlimit(resource.RLIMIT_AS)\n    lim=1<<30\n    for x in (s,h):\n        if x!=resource.RLIM_INFINITY and x<lim:\n            lim=x\n    resource.setrlimit(resource.RLIMIT_AS,(lim,h))\nexcept Exception:\n    pass\nimport importlib.metadata as M\ndef c(n):\n    return re.sub(r'[-_.]+','-',n).lower()\ndef dists():\n    try:\n        for d in M.distributions():\n            try:\n                md=d.metadata\n                n=md['Name'] if md is not None else None\n                v=d.version if n else None\n            except Exception:\n                n=v=None\n            if n and v and not re.search(r'\\s',v):\n                yield ('ok',n,v)\n            else:\n                yield ('bad',None,None)\n    except Exception:\n        yield ('bad',None,None)\nif sys.argv[1]=='version':\n    w=c(sys.argv[2])\n    for k,n,v in dists():\n        if k=='ok' and c(n)==w:\n            print('Version: '+v)\n            sys.exit(0)\n        if k=='bad':\n            sys.exit(4)\n    sys.exit(1)\nout=[]\ns=set()\nbad=0\nunc=0\ntrunc=False\nfor k,n,v in dists():\n    if k=='ok':\n        cn=c(n)\n        if cn in s:\n            continue\n        if len(out)>=1000:\n            trunc=True\n            break\n        s.add(cn)\n        if bad:\n            unc+=1\n            v=None\n        out.append({'name':n,'version':v})\n    else:\n        bad+=1\nprint(json.dumps({'entries':out,'truncated':trunc,'unreadable':bad,'uncertain':unc}))\n";

pub fn render(t: &Template, reg: &ProbeRegistry) -> Result<Rendered, TemplateError> {
    let out = |argv, parser| Rendered::Argv {
        argv,
        parser,
        stream: Stream::Stdout,
    };
    Ok(match t {
        Template::RegistryVersion { program, path } => {
            let e = reg.version_entry(program)?;
            let exe = match path {
                Some(p) => p.to_string_lossy().into_owned(),
                None => program.clone(),
            };
            debug_assert!(path.as_deref().is_none_or(Path::is_absolute));
            Rendered::Argv {
                argv: std::iter::once(exe).chain(e.argv.iter().cloned()).collect(),
                parser: e.parser.clone(),
                stream: e.stream,
            }
        }
        Template::NpmGlobalVersion { package } => out(
            argv(
                &[
                    "npm",
                    "ls",
                    "--global",
                    "--depth=0",
                    "--json",
                    NPM_NO_WRITE[0],
                    NPM_NO_WRITE[1],
                    NPM_NO_WRITE[2],
                    "--",
                ],
                package,
            ),
            Parser::NpmLsJson {
                package: package.clone(),
            },
        ),
        Template::PipVersion { package } => out(
            argv(&["python3", "-c", PY_METADATA_CODE, "version"], package),
            // The whole of stdout must be the reader's one line, so a start-up
            // file that prints is rejected rather than read (review P9-C1).
            Parser::Regex {
                pattern: r"\AVersion: (\S+)\n\z".into(),
            },
        ),
        Template::DpkgVersion { package } => out(
            argv(&["dpkg-query", DPKG_STATUS_FORMAT, "--show", "--"], package),
            Parser::DpkgStatus,
        ),
        Template::DockerImageDigest { image } => out(
            argv(
                &[
                    "docker",
                    "image",
                    "inspect",
                    "--format",
                    "{{json .RepoDigests}}",
                    "--",
                ],
                image,
            ),
            Parser::Regex {
                pattern: r"(sha256:[0-9a-f]{64})".into(),
            },
        ),
        Template::HttpJsonVersion { url, pointer } => Rendered::HttpGet {
            url: url.clone(),
            pointer: pointer.clone(),
        },
        Template::BrewFormulaVersion { formula, prefix } => Rendered::FileRead {
            reader: t.name(),
            root: prefix.clone(),
            target: formula.clone(),
        },
        Template::BrewCaskVersion { cask, prefix } => Rendered::FileRead {
            reader: t.name(),
            root: prefix.clone(),
            target: cask.clone(),
        },
        Template::RuntimeStateVersion {
            state_root,
            state_file,
            ..
        } => Rendered::FileRead {
            reader: t.name(),
            root: state_root.clone(),
            target: state_file.clone(),
        },
        Template::ReleaseLinkVersion { prefix, .. } => Rendered::FileRead {
            reader: t.name(),
            root: prefix.clone(),
            target: "current".into(),
        },
        Template::AptUpdates { link_roots } => Rendered::AptEvidence {
            roots: APT_ROOTS.iter().map(|r| (*r).to_owned()).collect(),
            link_roots: link_roots.clone(),
            stamps: reg.apt_stamps().to_vec(),
            config: reg
                .os_argv("apt-config")
                .ok_or(TemplateError::NotRenderable("apt_updates"))?,
            simulate: reg
                .os_argv("apt-simulate")
                .ok_or(TemplateError::NotRenderable("apt_updates"))?,
            partial: reg
                .os_argv("apt-partial")
                .ok_or(TemplateError::NotRenderable("apt_updates"))?,
        },
        Template::Custom(c) => out(c.argv.clone(), c.parser.clone()),
        other => return Err(TemplateError::NotRenderable(other.name())),
    })
}
