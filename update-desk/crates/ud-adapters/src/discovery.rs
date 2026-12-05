//! Bounded discovery (DESIGN 3.1): list what a host has installed with one
//! fixed, read-only argv and turn each entry into an unsaved suggestion.
//! Discovery never changes the catalog or scope.

use std::time::Duration;

use serde_json::Value;
use ud_core::hosts::HostSpec;
use ud_core::suggestion::{Suggestion, SuggestionSource, record_id_exact, validate};
use ud_core::templates::ProbeRegistry;

use crate::brew::{AppOwner, CaskReceipt, CaskState, ReadError};
use crate::helper::{HelperError, StagedHelper};
use crate::transport::{FixedEnv, Transport, TransportError};

/// The global npm listing, writing nothing into the login's home
/// ([`ud_core::templates::NPM_NO_WRITE`]).
const NPM_LIST: [&str; 8] = [
    "npm",
    "ls",
    "--global",
    "--depth=0",
    "--json",
    ud_core::templates::NPM_NO_WRITE[0],
    ud_core::templates::NPM_NO_WRITE[1],
    ud_core::templates::NPM_NO_WRITE[2],
];

/// The Homebrew prefixes a listing may read beneath: the standard ones,
/// as the registry of roots for discovery (DESIGN 3.7.0). A record's own
/// reader may name any prefix the owner enters.
pub const BREW_PREFIXES: [&str; 3] = ["/opt/homebrew", "/usr/local", "/home/linuxbrew/.linuxbrew"];

/// Where `brew_list` looks for `.app` bundles (DESIGN 3.7.1).
pub const BREW_APPS_ROOT: &str = "/Applications";

/// What `brew_list` reads: one of [`BREW_PREFIXES`], and the read helper
/// staged on the host, if any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrewSource {
    pub prefix: String,
    pub staged: Option<StagedHelper>,
}

/// Suggestions kept from one discovery run.
pub const DISCOVERY_CAP: usize = 1000;
const OUTPUT_LIMIT: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscoveryTemplate {
    NpmGlobalList,
    DpkgList,
    PipList,
    BrewList,
}

impl DiscoveryTemplate {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "npm_global_list" => Some(Self::NpmGlobalList),
            "dpkg_list" => Some(Self::DpkgList),
            "pip_list" => Some(Self::PipList),
            "brew_list" => Some(Self::BrewList),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::NpmGlobalList => "npm_global_list",
            Self::DpkgList => "dpkg_list",
            Self::PipList => "pip_list",
            Self::BrewList => "brew_list",
        }
    }

    /// The fixed listing argv, or `None` when this listing has no reader
    /// that can run yet.
    pub fn argv(self) -> Option<Vec<String>> {
        let a: &[&str] = match self {
            Self::NpmGlobalList => &NPM_LIST,
            Self::DpkgList => &[
                "dpkg-query",
                "--showformat=${Package}\t${Version}\t${db:Status-Abbrev}\n",
                "--show",
            ],
            // The host's normal Python reports its distributions through
            // `importlib.metadata`, as for `pip_version` (see
            // `PY_METADATA_CODE`; owner decision 14). Its start-up files run,
            // as whenever that account runs Python; pip does not. The output
            // is the reader's `{entries, truncated, unreadable, uncertain}`
            // envelope.
            Self::PipList => &[
                "python3",
                "-c",
                ud_core::templates::PY_METADATA_CODE,
                "list",
            ],
            // Never `brew` (DESIGN 3.7.1): running it to read can write to
            // the host, for example by cloning a tap. The listing reads
            // Cellar receipts and Caskroom metadata instead; see
            // `discover_brew`.
            Self::BrewList => return None,
        };
        Some(a.iter().map(|s| (*s).to_owned()).collect())
    }
}

/// What discovery may keep: suggestions the owner has not already got,
/// with nothing a saved secret could show.
#[derive(Debug, Clone, PartialEq)]
pub struct Screened {
    pub fresh: Vec<Suggestion>,
    /// Suggestions dropped because a name or probe held a saved secret.
    pub withheld: usize,
    /// Suggestions dropped because they name a retired record (DESIGN
    /// 3.7.6).
    pub retired: usize,
}

/// Screens discovered suggestions before they are stored, for every caller
/// (the owner's Discover and the assistant's `ud_discovery_run`). What the
/// host reported holding a saved secret is never stored or shown: a
/// tainted version is dropped, a tainted name or probe drops the suggestion
/// (review P26-C3). A record already monitored on the host, by id or by the
/// same probe, is not a suggestion, and neither is a retired one, matched
/// the same way (DESIGN 3.7.6).
pub fn screen(
    suggestions: Vec<Suggestion>,
    catalog: &ud_core::catalog::Catalog,
    retired: &[ud_core::retirement::Retirement],
    redactor: &ud_core::redact::Redactor,
) -> Screened {
    let tainted = |t: &Option<toml::Table>| {
        t.as_ref()
            .is_some_and(|t| redactor.contains_secret(&t.to_string()))
    };
    let mut withheld = 0;
    let mut retired_count = 0;
    let fresh = suggestions
        .into_iter()
        .filter_map(|mut s| {
            if redactor.contains_secret(&s.name)
                || redactor.contains_secret(&s.record_id)
                || tainted(&s.installed)
                || tainted(&s.upstream)
            {
                withheld += 1;
                return None;
            }
            if s.observed_version
                .as_deref()
                .is_some_and(|v| redactor.contains_secret(v))
            {
                s.observed_version = None;
            }
            Some(s)
        })
        .filter(|s| {
            !catalog.records().iter().any(|r| {
                r.host == s.host
                    && (r.id == s.record_id
                        || r.installed
                            .as_ref()
                            .is_some_and(|i| Some(i.to_table()) == s.installed))
            })
        })
        .filter(|s| {
            let gone = retired
                .iter()
                .any(|r| r.matches(&s.host, &s.record_id, s.installed.as_ref()));
            retired_count += usize::from(gone);
            !gone
        })
        .collect();
    Screened {
        fresh,
        withheld,
        retired: retired_count,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Discovered {
    pub suggestions: Vec<Suggestion>,
    /// More entries existed than `DISCOVERY_CAP`, or the listing itself
    /// reported that it stopped early.
    pub capped: bool,
    /// Entries dropped because they did not validate.
    pub skipped: usize,
    /// Entries the listing could not read (Python metadata only); the result
    /// is incomplete when this is not zero.
    pub unreadable: usize,
    /// Entries listed after an unreadable one, whose versions are unknown
    /// because the unreadable entry may shadow them.
    pub uncertain: usize,
}

/// What a listing reports about its own completeness.
#[derive(Default)]
struct ListingMeta {
    truncated: bool,
    unreadable: usize,
    uncertain: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DiscoveryError {
    #[error(transparent)]
    Transport(#[from] TransportError),
    #[error("the listing exited with status {0:?}")]
    Exit(Option<i32>),
    /// DESIGN 15.3's reader boundary: a listing that runs a program, in
    /// system context.
    #[error("{}", ud_core::templates::SYSTEM_CONTEXT_REFUSAL)]
    SystemContext,
    #[error("the listing could not be parsed")]
    Parse,
    #[error("reader unavailable: {0} cannot read this host; for Homebrew, stage the read helper")]
    ReaderUnavailable(&'static str),
    #[error("brew_list reads only beneath a standard Homebrew prefix ({0} is not one)")]
    Prefix(String),
    #[error("reading Homebrew's records failed: {0}")]
    Read(String),
}

fn table(pairs: &[(&str, &str)]) -> toml::Table {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), toml::Value::String((*v).to_owned())))
        .collect()
}

/// `(name, version)` entries from the listing output, and what the listing
/// reports about its completeness.
fn entries(
    t: DiscoveryTemplate,
    out: &str,
) -> Result<(Vec<(String, String)>, ListingMeta), DiscoveryError> {
    let mut meta = ListingMeta::default();
    let list = match t {
        DiscoveryTemplate::NpmGlobalList => {
            let v: Value = serde_json::from_str(out).map_err(|_| DiscoveryError::Parse)?;
            v.get("dependencies")
                .and_then(Value::as_object)
                .map(|deps| {
                    deps.iter()
                        .map(|(k, d)| {
                            let ver = d.get("version").and_then(Value::as_str).unwrap_or("");
                            (k.clone(), ver.to_owned())
                        })
                        .collect()
                })
                .unwrap_or_default()
        }
        DiscoveryTemplate::PipList => {
            let v: Value = serde_json::from_str(out).map_err(|_| DiscoveryError::Parse)?;
            meta.truncated = v
                .get("truncated")
                .and_then(Value::as_bool)
                .ok_or(DiscoveryError::Parse)?;
            let count = |k: &str| {
                v.get(k)
                    .and_then(Value::as_u64)
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or(DiscoveryError::Parse)
            };
            meta.unreadable = count("unreadable")?;
            meta.uncertain = count("uncertain")?;
            v.get("entries")
                .and_then(Value::as_array)
                .ok_or(DiscoveryError::Parse)?
                .iter()
                .filter_map(|p| {
                    // A `null` version is uncertain: the name is kept, the
                    // version is not shown.
                    let version = match p.get("version")? {
                        Value::Null => "",
                        v => v.as_str()?,
                    };
                    Some((p.get("name")?.as_str()?.to_owned(), version.to_owned()))
                })
                .collect()
        }
        DiscoveryTemplate::BrewList => {
            return Err(DiscoveryError::ReaderUnavailable(t.name()));
        }
        DiscoveryTemplate::DpkgList => out
            .lines()
            .filter_map(|l| {
                let mut f = l.split('\t');
                let (name, ver, status) = (f.next()?, f.next()?, f.next()?);
                // Only packages dpkg reports installed and healthy, held
                // ones included: the rule `dpkg_version` uses (DESIGN 3.7.2).
                match ud_core::templates::dpkg_state(&format!("{status}\t{ver}\n"))? {
                    ud_core::templates::DpkgState::Installed { version } => {
                        Some((name.to_owned(), version))
                    }
                    _ => None,
                }
            })
            .collect(),
    };
    Ok((list, meta))
}

/// The suggestion for one listed entry. A cask's `name` ends in ` (cask)`.
pub fn suggestion_for(
    t: DiscoveryTemplate,
    host: &HostSpec,
    name: &str,
    version: &str,
) -> Suggestion {
    let (installed, upstream) = match t {
        DiscoveryTemplate::NpmGlobalList => (
            Some(table(&[
                ("template", "npm_global_version"),
                ("package", name),
            ])),
            Some(table(&[
                ("adapter", "npm_registry"),
                ("package", name),
                ("scheme", "semver"),
                ("channel", "latest"),
            ])),
        ),
        DiscoveryTemplate::PipList => (
            Some(table(&[("template", "pip_version"), ("package", name)])),
            Some(table(&[
                ("adapter", "pypi"),
                ("package", name),
                ("scheme", "pep440"),
                ("channel", "stable"),
            ])),
        ),
        DiscoveryTemplate::DpkgList => (
            Some(table(&[("template", "dpkg_version"), ("package", name)])),
            None,
        ),
        // Homebrew suggestions come from `discover_brew`, which knows the
        // prefix their readers need.
        DiscoveryTemplate::BrewList => (None, None),
    };
    // Each package manager is its own namespace, and Homebrew's formulae
    // and casks are two: the family is part of the ID (reviews P68-C3,
    // P69-C2).
    let record_id = match t {
        DiscoveryTemplate::NpmGlobalList => record_id_exact(&host.id, "npm", name),
        DiscoveryTemplate::PipList => record_id_exact(&host.id, "pip", name),
        DiscoveryTemplate::DpkgList => record_id_exact(&host.id, "dpkg", name),
        DiscoveryTemplate::BrewList => match name.strip_suffix(" (cask)") {
            Some(token) => record_id_exact(&host.id, "cask", token),
            None => record_id_exact(&host.id, "brew", name),
        },
    };
    Suggestion {
        host: host.id.clone(),
        record_id,
        name: name.to_owned(),
        installed,
        upstream,
        observed_version: Some(version.to_owned()).filter(|v| !v.is_empty() && v.len() <= 128),
        source: SuggestionSource::Owner,
        about: None,
        evidence: Vec::new(),
        proposed: Vec::new(),
    }
}

/// Runs one fixed listing on `host` and returns validated suggestions. A
/// listing that runs a program (`npm_global_list`, `pip_list`) runs only
/// through an enrolled per-user account's own login (`account_context`),
/// never in system context (DESIGN 15.3's reader boundary).
pub async fn discover(
    host: &HostSpec,
    account_context: bool,
    t: DiscoveryTemplate,
    transport: &dyn Transport,
    env: &FixedEnv,
    timeout: Duration,
    brew: Option<BrewSource>,
) -> Result<Discovered, DiscoveryError> {
    if t == DiscoveryTemplate::BrewList {
        return discover_brew(host, brew, transport, env, timeout).await;
    }
    if !account_context
        && matches!(
            t,
            DiscoveryTemplate::NpmGlobalList | DiscoveryTemplate::PipList
        )
    {
        return Err(DiscoveryError::SystemContext);
    }
    let Some(argv) = t.argv() else {
        return Err(DiscoveryError::ReaderUnavailable(t.name()));
    };
    let out = transport
        .run(host, &argv, env, OUTPUT_LIMIT, timeout)
        .await?;
    if out.code != Some(0) {
        return Err(DiscoveryError::Exit(out.code));
    }
    let reg = ProbeRegistry::builtin();
    let (list, meta) = entries(t, &out.stdout)?;
    let mut d = Discovered {
        suggestions: Vec::new(),
        capped: meta.truncated,
        skipped: 0,
        unreadable: meta.unreadable,
        uncertain: meta.uncertain,
    };
    for (name, version) in list {
        let s = suggestion_for(t, host, &name, &version);
        if validate(&s, &reg).is_err() {
            d.skipped += 1;
            continue;
        }
        if d.suggestions.len() == DISCOVERY_CAP {
            d.capped = true;
            break;
        }
        d.suggestions.push(s);
    }
    Ok(d)
}

/// `brew_list`, rebuilt (DESIGN 3.7.1): formulae, casks and `.app`
/// bundles from Homebrew's install records, read under the read contract.
/// Each formula or cask suggestion carries its per-record reader. An app
/// a cask installed is that cask's; others are suggested with their
/// ownership, `vendor` only when it is certain.
async fn discover_brew(
    host: &HostSpec,
    brew: Option<BrewSource>,
    transport: &dyn Transport,
    env: &FixedEnv,
    timeout: Duration,
) -> Result<Discovered, DiscoveryError> {
    let b = brew.ok_or_else(|| DiscoveryError::Prefix("no prefix".into()))?;
    if !BREW_PREFIXES.contains(&b.prefix.as_str()) {
        return Err(DiscoveryError::Prefix(b.prefix));
    }
    let r = crate::brew::Reader {
        transport,
        host,
        staged: b.staged,
        env,
        timeout,
        deny: None,
    };
    let inv = crate::brew::inventory(&r, &b.prefix, BREW_APPS_ROOT)
        .await
        .map_err(|e| match e {
            ReadError::Helper(HelperError::Unstaged) => {
                DiscoveryError::ReaderUnavailable("brew_list")
            }
            ReadError::Helper(HelperError::Transport(t)) => DiscoveryError::Transport(t),
            other => DiscoveryError::Read(other.to_string()),
        })?;
    let problems = inv.formulae.problems.len() + inv.casks.problems.len() + inv.apps_problems.len();
    let capped = inv
        .formulae
        .problems
        .iter()
        .chain(&inv.casks.problems)
        .chain(&inv.apps_problems)
        .any(|p| p.contains("Capped") || p.contains("more than"));
    let uncertain = inv
        .casks
        .casks
        .iter()
        .filter(|c| matches!(c.state, CaskState::Uncertain(_)))
        .count();
    let reg = ProbeRegistry::builtin();
    let mut d = Discovered {
        suggestions: Vec::new(),
        capped,
        skipped: 0,
        unreadable: problems,
        uncertain,
    };
    for s in brew_suggestions(host, &b.prefix, &inv) {
        if validate(&s, &reg).is_err() {
            d.skipped += 1;
            continue;
        }
        if d.suggestions.len() == DISCOVERY_CAP {
            d.capped = true;
            break;
        }
        d.suggestions.push(s);
    }
    Ok(d)
}

/// The suggestions an inventory gives (DESIGN 3.7.1).
pub fn brew_suggestions(
    host: &HostSpec,
    prefix: &str,
    inv: &crate::brew::BrewInventory,
) -> Vec<Suggestion> {
    let mut out = Vec::new();
    for f in &inv.formulae.formulae {
        let mut s = suggestion_for(
            DiscoveryTemplate::BrewList,
            host,
            &f.name,
            f.version.as_deref().unwrap_or(""),
        );
        s.installed = Some(table(&[
            ("template", "brew_formula_version"),
            ("formula", &f.name),
            ("prefix", prefix),
        ]));
        out.push(s);
    }
    for c in &inv.casks.casks {
        let version = match &c.state {
            CaskState::Installed {
                receipt: CaskReceipt::Invalid(_),
                ..
            }
            | CaskState::Uncertain(_) => "",
            CaskState::Installed { version, .. } => version,
        };
        let mut s = suggestion_for(
            DiscoveryTemplate::BrewList,
            host,
            &format!("{} (cask)", c.token),
            version,
        );
        s.installed = Some(table(&[
            ("template", "brew_cask_version"),
            ("cask", &c.token),
            ("prefix", prefix),
        ]));
        out.push(s);
    }
    for (bundle, owner) in &inv.apps {
        let method = match owner {
            // The cask's own suggestion covers it.
            AppOwner::HomebrewCask(_) => continue,
            AppOwner::Vendor => "installed outside Homebrew (vendor)",
            AppOwner::Unverified => "not shown to be from Homebrew or a vendor (unverified)",
        };
        out.push(Suggestion {
            host: host.id.clone(),
            record_id: record_id_exact(&host.id, "app", bundle.trim_end_matches(".app")),
            name: bundle.clone(),
            installed: None,
            upstream: None,
            observed_version: None,
            source: SuggestionSource::Owner,
            about: Some(ud_core::card::About {
                summary: None,
                vendor: None,
                homepage: None,
                source_repo: None,
                install_method: Some(method.into()),
                install_path: Some(format!("{BREW_APPS_ROOT}/{bundle}")),
                docs: Vec::new(),
                notes: None,
            }),
            evidence: Vec::new(),
            proposed: Vec::new(),
        });
    }
    out
}
