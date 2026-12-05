//! Version-2 record cards: the machine sections of DESIGN 14.2 (PLAN Task
//! 24b).
//!
//! A version-2 card (`card_version = 2`) carries five machine sections,
//! all required, each parsed with unknown fields refused:
//!
//! ```toml
//! card_version = 2
//!
//! [installed]                 # one reader
//! template = "file_version"
//! root = "/opt/example"
//! path = "app/package.json"
//! parser = { kind = "json_pointer", pointer = "/version" }
//!
//! [upstream]                  # one adapter, plus scheme, channel and pin
//! adapter = "npm_registry"
//! package = "@example/cli"
//! scheme = "semver"
//! channel = "latest"
//! pin = ">=3, <4"
//!
//! [update]                    # the kind and the identity it needs
//! kind = "npm"
//! package = "@example/cli"
//! prefix = "/usr/local"
//!
//! [health]                    # empty: version only
//! unit = { name = "example.service" }
//! http = { port = 8080, path = "/healthz", expect = { statuses = [200] } }
//!
//! [backup]
//! paths = ["/etc/example"]
//! stop_unit = false
//! ```
//!
//! This module is the card's **format** (14.2 step 1) and what can be
//! decided from the card alone. Everything that needs the host (package
//! ownership, unit properties, listening sockets, the item's account) is
//! the checker's (Task 25). The one host input taken here is the list of
//! enrolled exploration roots, in [`MachineSections::check_enrolled_roots`].
//!
//! Every refusal is a [`CardError`] naming the section and field.

use std::collections::BTreeSet;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};

use crate::card::{self, CardError, Expect};
use crate::hosts;
use crate::templates::{self, Parser, ProbeRegistry, Role, Template};
use crate::version::{Channel, Constraint, Scheme};

/// The card version that has these sections. A card without
/// `card_version` is version 1 (`[update_plan]`).
pub const CARD_VERSION: i64 = 2;

/// The sections a version-2 card must have, in [`crate::card::SECTIONS`]
/// order.
pub const V2_SECTIONS: [&str; 5] = ["installed", "upstream", "update", "health", "backup"];

/// The most packages an `apt` update or compose services a `container`
/// update names, and the most backup paths (**designer's calls**).
pub const MAX_PACKAGES: usize = 64;
pub const MAX_SERVICES: usize = 32;
pub const MAX_BACKUP_PATHS: usize = 32;
/// A `version_regex` or `tag_pattern` is at most this long (14.2 step 2).
pub const MAX_PATTERN: usize = 200;
/// A `pin` is at most this long (**designer's call**).
pub const MAX_PIN: usize = 128;

/// systemd's own shutdown and special-boot units, and its sleep units
/// (owner decision 54), as DESIGN 14.13 lists them. They are never a
/// health unit, under these names; their aliases are the checker's to
/// resolve on the host (Task 25).
pub const SYSTEMD_SPECIAL_UNITS: [&str; 27] = [
    "reboot.target",
    "poweroff.target",
    "halt.target",
    "kexec.target",
    "soft-reboot.target",
    "exit.target",
    "systemd-reboot.service",
    "systemd-poweroff.service",
    "systemd-halt.service",
    "systemd-kexec.service",
    "systemd-soft-reboot.service",
    "systemd-exit.service",
    "system-update-cleanup.service",
    "systemd-storagetm.service",
    "systemd-battery-check.service",
    "system-update.target",
    "storage-target-mode.target",
    "initrd.target",
    "sleep.target",
    "suspend.target",
    "hibernate.target",
    "hybrid-sleep.target",
    "suspend-then-hibernate.target",
    "systemd-suspend.service",
    "systemd-hibernate.service",
    "systemd-hybrid-sleep.service",
    "systemd-suspend-then-hibernate.service",
];

/// Trees a backup never names (DESIGN 14.5 *Backups*): a backup path is
/// refused when it is one of these, lies beneath one, or contains one, since
/// restoring `/etc` whole would put back an old `/etc/shadow` and
/// `/etc/sudoers`. The list, and the rule, are the wrapper's own
/// ([`ud_root_proto::paths`], PLAN Task 27 Part D2a), so the two cannot
/// drift: `/etc/shadow-` and `/etc/gshadow-`, the copies `shadow` tools keep
/// (**designer's addition**); `/etc/update-desk`, which holds the request key
/// file (DESIGN 14.4 *As built (Part B)*); `/proc`, `/sys`, `/dev` and `/run`
/// (**designer's call**, Part D2a). `/` (never a normalised path), `/usr`
/// as a whole, home directory roots and every `.ssh` component are refused
/// by [`backup_path_refusal`] as well.
pub use ud_root_proto::paths::REFUSED_TREES as PROTECTED_BACKUP_TREES;

fn err(m: impl Into<String>) -> CardError {
    CardError(m.into())
}

fn shape<T: DeserializeOwned>(section: &str, t: toml::Table) -> Result<T, CardError> {
    T::deserialize(toml::Value::Table(t)).map_err(|e| err(format!("[{section}] {}", e.message())))
}

/// Removes a string key that selects the shape of the rest of the table.
fn take_selector(t: &mut toml::Table, section: &str, key: &str) -> Result<String, CardError> {
    match t.remove(key) {
        Some(toml::Value::String(s)) => Ok(s),
        Some(_) => Err(err(format!("[{section}] {key} must be a string"))),
        None => Err(err(format!("[{section}] needs a `{key}` string"))),
    }
}

/// Maps a template validator's error into the card's, under `field`.
fn tmpl<T>(field: &str, r: Result<T, templates::TemplateError>) -> Result<T, CardError> {
    r.map_err(|e| match e {
        templates::TemplateError::Param { reason, .. } => err(format!("{field}: {reason}")),
        other => err(format!("{field}: {other}")),
    })
}

// ---------------------------------------------------------------------------
// Argument patterns (DESIGN 14.4: every argument matches a strict pattern,
// and the wrapper never passes an option through).

/// An absolute, normalised path: `/` and components that are not empty,
/// `.` or `..`, no control character, no trailing `/`, at most 512 bytes.
/// `/` itself is refused.
pub fn path_ok(v: &str) -> bool {
    templates::read_root_ok(v)
}

fn abs_path(field: &str, v: &str) -> Result<(), CardError> {
    if path_ok(v) {
        Ok(())
    } else {
        Err(err(format!(
            "{field} must be an absolute path with no ., .. or empty component, \
             no control character and no trailing /"
        )))
    }
}

/// Whether `path` is `root` or lies beneath it.
pub fn path_within(path: &str, root: &str) -> bool {
    path == root
        || path
            .strip_prefix(root)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// A Debian package name as the wrapper accepts it (DESIGN 14.4):
/// `^[a-z0-9][a-z0-9+.-]+$`, at most 128 bytes. Unlike the version-1
/// readers, no `:arch` qualifier: the wrapper would refuse it, so a card
/// naming one could never be performed.
pub fn deb_name_ok(v: &str) -> bool {
    let b = v.as_bytes();
    b.len() >= 2
        && b.len() <= 128
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"+.-".contains(c))
}

fn deb_name(field: &str, v: &str) -> Result<(), CardError> {
    if deb_name_ok(v) {
        Ok(())
    } else {
        Err(err(format!(
            "{field}: {v:?} is not a Debian package name (^[a-z0-9][a-z0-9+.-]+$)"
        )))
    }
}

/// A systemd service unit: `name.service` or `template@instance.service`,
/// of `[A-Za-z0-9:_.@-]`, not starting with `-`, at most 255 bytes. An
/// uninstantiated template (`name@.service`) cannot be started and is
/// refused.
pub fn service_unit_ok(v: &str) -> bool {
    ud_root_proto::grammar::service_unit_ok(v)
}

/// A Compose service name: `^[a-zA-Z0-9][a-zA-Z0-9_.-]*$`, at most 63
/// bytes.
pub fn compose_service_ok(v: &str) -> bool {
    let b = v.as_bytes();
    !b.is_empty()
        && b.len() <= 63
        && b[0].is_ascii_alphanumeric()
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(c))
}

/// An image tag: `^[A-Za-z0-9_][A-Za-z0-9_.-]{0,127}$`.
fn image_tag_ok(v: &str) -> bool {
    let b = v.as_bytes();
    !b.is_empty()
        && b.len() <= 128
        && (b[0].is_ascii_alphanumeric() || b[0] == b'_')
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(c))
}

/// A path the desk requests over HTTP: starting with `/` (not `//`), of
/// visible ASCII without `#` or `\`, at most 1024 bytes. A query is
/// allowed.
pub fn http_path_ok(v: &str) -> bool {
    v.starts_with('/')
        && !v.starts_with("//")
        && v.len() <= 1024
        && v.bytes()
            .all(|b| b.is_ascii_graphic() && b != b'#' && b != b'\\')
}

fn port(field: &str, v: i64) -> Result<u16, CardError> {
    u16::try_from(v)
        .ok()
        .filter(|p| *p != 0)
        .ok_or_else(|| err(format!("{field} must be 1-65535")))
}

/// A pattern with one capture group, at most [`MAX_PATTERN`] bytes, with
/// no control character (14.2 step 1). Escapes written as text, such as
/// `\d` or `\t`, are ordinary characters and allowed.
fn one_group_regex(field: &str, pattern: &str) -> Result<(), CardError> {
    if pattern.len() > MAX_PATTERN {
        return Err(err(format!("{field} is longer than {MAX_PATTERN} bytes")));
    }
    if pattern.chars().any(char::is_control) {
        return Err(err(format!("{field} has a control character")));
    }
    Parser::regex(pattern)
        .map(drop)
        .map_err(|m| err(format!("{field}: {m}")))
}

fn unique<'a>(field: &str, items: impl IntoIterator<Item = &'a String>) -> Result<(), CardError> {
    let mut seen = BTreeSet::new();
    for i in items {
        if !seen.insert(i.as_str()) {
            return Err(err(format!("{field} names {i:?} twice")));
        }
    }
    Ok(())
}

/// Why a backup path is refused, if it is (DESIGN 14.5 *Backups*; see
/// [`PROTECTED_BACKUP_TREES`]): the wrapper's rule
/// ([`ud_root_proto::paths::path_refusal`]), which it repeats on every
/// named path and while it walks the tree, which also finds a `.ssh`
/// directory beneath a path (PLAN Task 27 Part D2a).
pub fn backup_path_refusal(p: &str) -> Option<String> {
    use ud_root_proto::paths::{PathRefusal, path_refusal};
    if !path_ok(p) {
        return Some("is not an absolute normalised path".into());
    }
    Some(match path_refusal(p)? {
        PathRefusal::Root => "is the root directory".into(),
        PathRefusal::Ssh => "names a .ssh directory".into(),
        PathRefusal::Probe => "names a component reserved for the root wrapper (.ud-probe-)".into(),
        PathRefusal::UsrWhole => "is /usr as a whole".into(),
        PathRefusal::HomeRoot => "is a home directory root".into(),
        PathRefusal::ContainsHomes(home) => format!("contains the home directories under {home}"),
        PathRefusal::Protected(r) => format!("is protected ({r})"),
        PathRefusal::ContainsProtected(r) => format!("contains the protected path {r}"),
    })
}

// ---------------------------------------------------------------------------
// [installed]

/// How `file_version` turns the file into a version (DESIGN 14.2 step 2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileParser {
    JsonPointer {
        pointer: String,
    },
    FirstLine,
    /// One capture group, at most [`MAX_PATTERN`] bytes.
    VersionRegex {
        pattern: String,
    },
}

impl FileParser {
    fn from_table(mut t: toml::Table) -> Result<FileParser, CardError> {
        const S: &str = "installed.parser";
        let kind = take_selector(&mut t, S, "kind")?;
        match kind.as_str() {
            "json_pointer" => {
                let p: PPointer = shape(S, t)?;
                tmpl(
                    "installed.parser.pointer",
                    templates::json_pointer("file_version", &p.pointer),
                )?;
                Ok(FileParser::JsonPointer { pointer: p.pointer })
            }
            "first_line" => {
                shape::<PNone>(S, t)?;
                Ok(FileParser::FirstLine)
            }
            "version_regex" => {
                let p: PPattern = shape(S, t)?;
                one_group_regex("installed.parser.pattern", &p.pattern)?;
                Ok(FileParser::VersionRegex { pattern: p.pattern })
            }
            other => Err(err(format!(
                "[installed.parser] unknown kind {other:?}: use json_pointer, first_line or \
                 version_regex"
            ))),
        }
    }

    fn to_table(&self) -> toml::Table {
        let mut t = toml::Table::new();
        match self {
            FileParser::JsonPointer { pointer } => {
                t.insert("kind".into(), "json_pointer".into());
                t.insert("pointer".into(), pointer.as_str().into());
            }
            FileParser::FirstLine => {
                t.insert("kind".into(), "first_line".into());
            }
            FileParser::VersionRegex { pattern } => {
                t.insert("kind".into(), "version_regex".into());
                t.insert("pattern".into(), pattern.as_str().into());
            }
        }
        t
    }
}

/// The installed reader (DESIGN 14.2): a built-in probe template, or
/// `file_version`. `registry_version` is a template here too, always
/// without a path: a card cannot supply one, so the field is refused as
/// unknown, and the executable is the one on the host's fixed `PATH`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstalledReader {
    Template(Template),
    /// A file under an enrolled exploration root, read under the read
    /// contract (3.7.0); nothing runs. `path` is relative to `root`
    /// (**designer's call**: the other reading, an absolute path beneath
    /// `root`, says the same with a check more).
    FileVersion {
        root: String,
        path: String,
        parser: FileParser,
    },
    /// A Python project's version in one venv, read from its `METADATA`
    /// through the read contract; nothing runs (review P133-C1). The venv
    /// must lie under an enrolled exploration root.
    PipMetadata {
        venv: String,
        package: String,
    },
}

impl InstalledReader {
    pub fn from_table(t: toml::Table, reg: &ProbeRegistry) -> Result<InstalledReader, CardError> {
        const S: &str = "installed";
        let selector = t
            .get("template")
            .and_then(toml::Value::as_str)
            .map(str::to_owned);
        match selector.as_deref() {
            Some("pip_metadata") => {
                let mut t = t;
                t.remove("template");
                let p: PPipMetadata = shape(S, t)?;
                abs_path("installed.venv", &p.venv)?;
                tmpl(
                    "installed.package",
                    templates::pip_package("pip_metadata", &p.package),
                )?;
                Ok(InstalledReader::PipMetadata {
                    venv: p.venv,
                    package: p.package,
                })
            }
            Some("file_version") => {
                let mut t = t;
                t.remove("template");
                let p: PFileVersion = shape(S, t)?;
                if !templates::read_root_ok(&p.root) {
                    return Err(err(
                        "installed.root must be an absolute path with no ., .. or empty component",
                    ));
                }
                if !templates::read_rel_ok(&p.path) {
                    return Err(err(
                        "installed.path must be a path relative to root, with no ., .. or empty \
                         component",
                    ));
                }
                Ok(InstalledReader::FileVersion {
                    root: p.root,
                    path: p.path,
                    parser: FileParser::from_table(p.parser)?,
                })
            }
            Some("registry_version") => {
                let mut t = t;
                t.remove("template");
                // Only `program`: `path` is refused as an unknown field.
                let p: PProgram = shape(S, t)?;
                let mut tt = toml::Table::new();
                tt.insert("template".into(), "registry_version".into());
                tt.insert("program".into(), p.program.into());
                Template::from_table(tt, reg)
                    .map(InstalledReader::Template)
                    .map_err(|e| err(format!("[installed] {e}")))
            }
            _ => {
                let tm =
                    Template::from_table(t, reg).map_err(|e| err(format!("[installed] {e}")))?;
                if tm.role() != Role::Probe {
                    return Err(err(format!(
                        "[installed] template {} does not read a version",
                        tm.name()
                    )));
                }
                if matches!(tm, Template::AptUpdates { .. }) {
                    return Err(err(
                        "[installed] apt_updates is an os_packages row's evidence, not an item's \
                         version reader",
                    ));
                }
                Ok(InstalledReader::Template(tm))
            }
        }
    }

    pub fn to_table(&self) -> toml::Table {
        match self {
            InstalledReader::Template(t) => t.to_table(),
            InstalledReader::PipMetadata { venv, package } => {
                let mut t = toml::Table::new();
                t.insert("template".into(), "pip_metadata".into());
                t.insert("venv".into(), venv.as_str().into());
                t.insert("package".into(), package.as_str().into());
                t
            }
            InstalledReader::FileVersion { root, path, parser } => {
                let mut t = toml::Table::new();
                t.insert("template".into(), "file_version".into());
                t.insert("root".into(), root.as_str().into());
                t.insert("path".into(), path.as_str().into());
                t.insert("parser".into(), parser.to_table().into());
                t
            }
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            InstalledReader::Template(t) => t.name(),
            InstalledReader::FileVersion { .. } => "file_version",
            InstalledReader::PipMetadata { .. } => "pip_metadata",
        }
    }
}

// ---------------------------------------------------------------------------
// [upstream]

/// Where the upstream version comes from (DESIGN 14.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpstreamSource {
    NpmRegistry {
        package: String,
    },
    Pypi {
        package: String,
    },
    GithubReleases {
        owner: String,
        repo: String,
        /// Selects release tags; its one capture group is the version.
        tag_pattern: Option<String>,
    },
    AptCandidate {
        package: String,
    },
    ContainerRegistry {
        /// Without a tag or digest.
        image: String,
        tag: String,
    },
    /// `https` only (14.2 step 3).
    HttpJsonVersion {
        url: String,
        pointer: String,
    },
}

impl UpstreamSource {
    pub fn name(&self) -> &'static str {
        match self {
            UpstreamSource::NpmRegistry { .. } => "npm_registry",
            UpstreamSource::Pypi { .. } => "pypi",
            UpstreamSource::GithubReleases { .. } => "github_releases",
            UpstreamSource::AptCandidate { .. } => "apt_candidate",
            UpstreamSource::ContainerRegistry { .. } => "container_registry",
            UpstreamSource::HttpJsonVersion { .. } => "http_json_version",
        }
    }
}

/// `[upstream]` of a version-2 card: one adapter, the scheme, the channel
/// and an optional pin. `[upstream.expect]` stays descriptive (3.6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineUpstream {
    pub source: UpstreamSource,
    pub scheme: Scheme,
    pub channel: Channel,
    pub pin: Option<Constraint>,
    pub expect: Option<Expect>,
}

impl MachineUpstream {
    pub fn from_table(mut t: toml::Table) -> Result<MachineUpstream, CardError> {
        const S: &str = "upstream";
        let expect = match t.remove("expect") {
            None => None,
            Some(toml::Value::Table(e)) => {
                let e: Expect = shape("upstream.expect", e)?;
                e.validate()?;
                Some(e)
            }
            Some(_) => return Err(err("[upstream.expect] must be a table")),
        };
        let mut common = toml::Table::new();
        for k in ["scheme", "channel", "pin"] {
            if let Some(v) = t.remove(k) {
                common.insert(k.into(), v);
            }
        }
        let c: PUpstreamCommon = shape(S, common)?;
        let channel: Channel = c
            .channel
            .parse()
            .map_err(|e| err(format!("upstream.channel: {e}")))?;
        // Checked as written, before the parser trims it (14.2 step 1).
        if let Some(p) = &c.pin {
            card::line("upstream.pin", p, MAX_PIN)?;
        }
        let pin = c
            .pin
            .map(|p| Constraint::parse(c.scheme, &p))
            .transpose()
            .map_err(|e| err(format!("upstream.pin: {e}")))?;
        let adapter = take_selector(&mut t, S, "adapter")?;
        let source = match adapter.as_str() {
            "npm_registry" => {
                let p: PPackage = shape(S, t)?;
                tmpl(
                    "upstream.package",
                    templates::npm_package("npm_registry", &p.package),
                )?;
                UpstreamSource::NpmRegistry { package: p.package }
            }
            "pypi" => {
                let p: PPackage = shape(S, t)?;
                tmpl(
                    "upstream.package",
                    templates::pip_package("pypi", &p.package),
                )?;
                UpstreamSource::Pypi { package: p.package }
            }
            "github_releases" => {
                let p: PGithub = shape(S, t)?;
                if !crate::catalog::github_repo(&format!("{}/{}", p.owner, p.repo)) {
                    return Err(err(
                        "upstream.owner and upstream.repo must name a GitHub repository",
                    ));
                }
                if let Some(tp) = &p.tag_pattern {
                    one_group_regex("upstream.tag_pattern", tp)?;
                }
                UpstreamSource::GithubReleases {
                    owner: p.owner,
                    repo: p.repo,
                    tag_pattern: p.tag_pattern,
                }
            }
            "apt_candidate" => {
                let p: PPackage = shape(S, t)?;
                deb_name("upstream.package", &p.package)?;
                UpstreamSource::AptCandidate { package: p.package }
            }
            "container_registry" => {
                let p: PImageTag = shape(S, t)?;
                tmpl(
                    "upstream.image",
                    templates::docker_image("container_registry", &p.image),
                )?;
                if p.image.rsplit('/').next().is_some_and(|l| l.contains(':')) {
                    return Err(err(
                        "upstream.image names the image without a tag; put it in tag",
                    ));
                }
                if !image_tag_ok(&p.tag) {
                    return Err(err("upstream.tag is not an image tag"));
                }
                UpstreamSource::ContainerRegistry {
                    image: p.image,
                    tag: p.tag,
                }
            }
            "http_json_version" => {
                let p: PHttpJson = shape(S, t)?;
                card::https("upstream.url", &p.url)?;
                tmpl(
                    "upstream.pointer",
                    templates::json_pointer("http_json_version", &p.pointer),
                )?;
                UpstreamSource::HttpJsonVersion {
                    url: p.url,
                    pointer: p.pointer,
                }
            }
            other => {
                return Err(err(format!(
                    "[upstream] unknown adapter {other:?}: use npm_registry, pypi, \
                     github_releases, apt_candidate, container_registry or http_json_version"
                )));
            }
        };
        Ok(MachineUpstream {
            source,
            scheme: c.scheme,
            channel,
            pin,
            expect,
        })
    }

    pub fn to_table(&self) -> toml::Table {
        let mut t = toml::Table::new();
        t.insert("adapter".into(), self.source.name().into());
        let mut put = |k: &str, v: &str| {
            t.insert(k.into(), v.into());
        };
        match &self.source {
            UpstreamSource::NpmRegistry { package }
            | UpstreamSource::Pypi { package }
            | UpstreamSource::AptCandidate { package } => put("package", package),
            UpstreamSource::GithubReleases {
                owner,
                repo,
                tag_pattern,
            } => {
                put("owner", owner);
                put("repo", repo);
                if let Some(p) = tag_pattern {
                    put("tag_pattern", p);
                }
            }
            UpstreamSource::ContainerRegistry { image, tag } => {
                put("image", image);
                put("tag", tag);
            }
            UpstreamSource::HttpJsonVersion { url, pointer } => {
                put("url", url);
                put("pointer", pointer);
            }
        }
        put("scheme", &scheme_str(self.scheme));
        put("channel", &self.channel.to_string());
        if let Some(p) = &self.pin {
            put("pin", p.as_str());
        }
        if let Some(e) = &self.expect {
            t.insert("expect".into(), e.to_table().into());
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

// ---------------------------------------------------------------------------
// [update]

/// The update kinds of DESIGN 14.2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum UpdateKind {
    Apt,
    Npm,
    Pip,
    Brew,
    Container,
    SelfUpdate,
    Script,
}

impl UpdateKind {
    pub fn as_str(self) -> &'static str {
        match self {
            UpdateKind::Apt => "apt",
            UpdateKind::Npm => "npm",
            UpdateKind::Pip => "pip",
            UpdateKind::Brew => "brew",
            UpdateKind::Container => "container",
            UpdateKind::SelfUpdate => "self_update",
            UpdateKind::Script => "script",
        }
    }
}

/// `[update]`: the kind, and the identity that kind needs (DESIGN 14.2).
/// The commands are not here: Pi chooses them during a clicked run (14.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Update {
    /// Debian packages, in the wrapper's name pattern ([`deb_name_ok`]).
    Apt {
        packages: Vec<String>,
    },
    /// An npm package in the global `prefix`.
    Npm {
        package: String,
        prefix: String,
    },
    /// A Python project in a venv.
    Pip {
        package: String,
        venv: String,
    },
    Brew {
        formula: String,
    },
    /// Services of a compose file; never an empty list.
    Container {
        compose_file: String,
        services: Vec<String>,
    },
    SelfUpdate {
        install_root: String,
    },
    Script {
        install_root: String,
    },
}

impl Update {
    pub fn kind(&self) -> UpdateKind {
        match self {
            Update::Apt { .. } => UpdateKind::Apt,
            Update::Npm { .. } => UpdateKind::Npm,
            Update::Pip { .. } => UpdateKind::Pip,
            Update::Brew { .. } => UpdateKind::Brew,
            Update::Container { .. } => UpdateKind::Container,
            Update::SelfUpdate { .. } => UpdateKind::SelfUpdate,
            Update::Script { .. } => UpdateKind::Script,
        }
    }

    /// Whether the kind alone says the item runs a service. Only
    /// `container` does; for the others it depends on what the host's
    /// packages and install root ship, which the checker reads (14.2 step
    /// 7, Task 25). A compose service has no systemd unit of its own, so a
    /// container item has no `health.unit` and always gets the compose
    /// check (DESIGN 14.13).
    pub fn runs_service_by_kind(&self) -> bool {
        matches!(self, Update::Container { .. })
    }

    pub fn from_table(mut t: toml::Table) -> Result<Update, CardError> {
        const S: &str = "update";
        let kind = take_selector(&mut t, S, "kind")?;
        Ok(match kind.as_str() {
            "apt" => {
                let p: PPackages = shape(S, t)?;
                if p.packages.is_empty() || p.packages.len() > MAX_PACKAGES {
                    return Err(err(format!(
                        "update.packages must list 1-{MAX_PACKAGES} packages"
                    )));
                }
                for pk in &p.packages {
                    deb_name("update.packages", pk)?;
                }
                unique("update.packages", &p.packages)?;
                Update::Apt {
                    packages: p.packages,
                }
            }
            "npm" => {
                let p: PNpm = shape(S, t)?;
                tmpl("update.package", templates::npm_package("npm", &p.package))?;
                abs_path("update.prefix", &p.prefix)?;
                Update::Npm {
                    package: p.package,
                    prefix: p.prefix,
                }
            }
            "pip" => {
                let p: PPip = shape(S, t)?;
                tmpl("update.package", templates::pip_package("pip", &p.package))?;
                abs_path("update.venv", &p.venv)?;
                Update::Pip {
                    package: p.package,
                    venv: p.venv,
                }
            }
            "brew" => {
                let p: PBrew = shape(S, t)?;
                if !templates::brew_name_ok(&p.formula) {
                    return Err(err("update.formula must be a Homebrew formula name"));
                }
                Update::Brew { formula: p.formula }
            }
            "container" => {
                let p: PContainer = shape(S, t)?;
                abs_path("update.compose_file", &p.compose_file)?;
                if p.services.is_empty() || p.services.len() > MAX_SERVICES {
                    return Err(err(format!(
                        "update.services must name 1-{MAX_SERVICES} compose services"
                    )));
                }
                if let Some(bad) = p.services.iter().find(|s| !compose_service_ok(s)) {
                    return Err(err(format!(
                        "update.services: {bad:?} is not a compose service name"
                    )));
                }
                unique("update.services", &p.services)?;
                Update::Container {
                    compose_file: p.compose_file,
                    services: p.services,
                }
            }
            "self_update" | "script" => {
                let p: PInstallRoot = shape(S, t)?;
                abs_path("update.install_root", &p.install_root)?;
                if kind == "script" {
                    Update::Script {
                        install_root: p.install_root,
                    }
                } else {
                    Update::SelfUpdate {
                        install_root: p.install_root,
                    }
                }
            }
            other => {
                return Err(err(format!(
                    "[update] unknown kind {other:?}: use apt, npm, pip, brew, container, \
                     self_update or script"
                )));
            }
        })
    }

    pub fn to_table(&self) -> toml::Table {
        let mut t = toml::Table::new();
        t.insert("kind".into(), self.kind().as_str().into());
        let strs = |v: &[String]| toml::Value::Array(v.iter().map(|s| s.as_str().into()).collect());
        match self {
            Update::Apt { packages } => {
                t.insert("packages".into(), strs(packages));
            }
            Update::Npm { package, prefix } => {
                t.insert("package".into(), package.as_str().into());
                t.insert("prefix".into(), prefix.as_str().into());
            }
            Update::Pip { package, venv } => {
                t.insert("package".into(), package.as_str().into());
                t.insert("venv".into(), venv.as_str().into());
            }
            Update::Brew { formula } => {
                t.insert("formula".into(), formula.as_str().into());
            }
            Update::Container {
                compose_file,
                services,
            } => {
                t.insert("compose_file".into(), compose_file.as_str().into());
                t.insert("services".into(), strs(services));
            }
            Update::SelfUpdate { install_root } | Update::Script { install_root } => {
                t.insert("install_root".into(), install_root.as_str().into());
            }
        }
        t
    }
}

// ---------------------------------------------------------------------------
// [health]

/// What an `http` health check accepts (DESIGN 14.5 step 4): a set of 2xx
/// statuses, and optionally a text the body must contain. A 3xx always
/// fails; no redirect is followed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpExpect {
    pub statuses: Vec<u16>,
    pub body_contains: Option<String>,
}

/// `http { port, path, expect }`: fetched from the snapshot's address only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpCheck {
    pub port: u16,
    pub path: String,
    pub expect: HttpExpect,
}

/// `[health]`. The version read is always part of it and has no field. An
/// empty table is *Health: version only*.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Health {
    /// `unit { name }`: a `.service` unit. Never for a `container` item.
    pub unit: Option<String>,
    /// Needs `unit`, whose control group must listen on the port; for a
    /// `container` item, a TCP binding one of its services publishes.
    pub http: Option<HttpCheck>,
    /// PLAN Task 33 Batch 3 (DESIGN 15.2.7): `process { exe }` or `process
    /// { install_root = true }`: a process of the host's own root runs that
    /// executable, or one under the item's install root.
    pub process: Option<ProcessCheck>,
    /// PLAN Task 33 Batch 3 (DESIGN 15.2.7, 15.2.3): `command { argv }`,
    /// run as the item's enrolled account only after the owner approves
    /// it; until then the card is *Needs your approval* and it never runs.
    pub command: Option<CommandCheck>,
}

/// `process { exe }` or `process { install_root = true }` (PLAN Task 33
/// Batch 3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProcessCheck {
    /// An absolute path: the executable itself.
    Exe(String),
    /// Under the item's install root.
    InstallRoot,
}

/// `command { argv }` (PLAN Task 33 Batch 3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandCheck {
    pub argv: Vec<String>,
}

impl Health {
    /// Whether the card has a typed check beyond the version read.
    pub fn typed(&self) -> bool {
        self.unit.is_some()
            || self.http.is_some()
            || self.process.is_some()
            || self.command.is_some()
    }
}

impl Health {
    pub fn from_table(t: toml::Table) -> Result<Health, CardError> {
        let p: PHealth = shape("health", t)?;
        let unit = match p.unit {
            None => None,
            Some(u) => {
                if !service_unit_ok(&u.name) {
                    return Err(err(format!(
                        "health.unit.name: {:?} is not a service unit (name.service)",
                        u.name
                    )));
                }
                if SYSTEMD_SPECIAL_UNITS.contains(&u.name.as_str()) {
                    return Err(err(format!(
                        "health.unit.name: {:?} is one of systemd's shutdown units and is never \
                         a health unit",
                        u.name
                    )));
                }
                Some(u.name)
            }
        };
        let http = match p.http {
            None => None,
            Some(h) => {
                // Whether `http` needs `unit` depends on the update kind
                // (a container's port belongs to its compose services):
                // [`MachineSections::validate`].
                let port = port("health.http.port", h.port)?;
                if !http_path_ok(&h.path) {
                    return Err(err(
                        "health.http.path must start with / and be visible ASCII without # or \\",
                    ));
                }
                let e = h.expect;
                if e.statuses.is_empty() || e.statuses.len() > 16 {
                    return Err(err("health.http.expect.statuses must list 1-16 statuses"));
                }
                let mut statuses = Vec::new();
                for s in e.statuses {
                    let s = u16::try_from(s)
                        .ok()
                        .filter(|s| (200..=299).contains(s))
                        .ok_or_else(|| {
                            err(format!(
                                "health.http.expect.statuses: {s} is not a 2xx status"
                            ))
                        })?;
                    if statuses.contains(&s) {
                        return Err(err(format!("health.http.expect.statuses names {s} twice")));
                    }
                    statuses.push(s);
                }
                if let Some(b) = &e.body_contains {
                    card::line("health.http.expect.body_contains", b, 200)?;
                }
                Some(HttpCheck {
                    port,
                    path: h.path,
                    expect: HttpExpect {
                        statuses,
                        body_contains: e.body_contains,
                    },
                })
            }
        };
        let process = match p.process {
            None => None,
            Some(PProcess {
                exe: Some(exe),
                install_root: None | Some(false),
            }) => {
                abs_path("health.process.exe", &exe)?;
                Some(ProcessCheck::Exe(exe))
            }
            Some(PProcess {
                exe: None,
                install_root: Some(true),
            }) => Some(ProcessCheck::InstallRoot),
            Some(_) => {
                return Err(err(
                    "health.process needs exactly one of exe (an absolute path) or \
                     install_root = true",
                ));
            }
        };
        let command = match p.command {
            None => None,
            Some(c) => {
                crate::templates::validate_argv(&c.argv)
                    .map_err(|e| err(format!("health.command.argv: {e}")))?;
                if !c.argv[0].starts_with('/') {
                    return Err(err("health.command.argv[0] must be an absolute path"));
                }
                Some(CommandCheck { argv: c.argv })
            }
        };
        Ok(Health {
            unit,
            http,
            process,
            command,
        })
    }

    pub fn to_table(&self) -> toml::Table {
        let mut t = toml::Table::new();
        if let Some(u) = &self.unit {
            let mut ut = toml::Table::new();
            ut.insert("name".into(), u.as_str().into());
            t.insert("unit".into(), ut.into());
        }
        if let Some(h) = &self.http {
            let mut et = toml::Table::new();
            et.insert(
                "statuses".into(),
                toml::Value::Array(
                    h.expect
                        .statuses
                        .iter()
                        .map(|s| i64::from(*s).into())
                        .collect(),
                ),
            );
            if let Some(b) = &h.expect.body_contains {
                et.insert("body_contains".into(), b.as_str().into());
            }
            let mut ht = toml::Table::new();
            ht.insert("port".into(), i64::from(h.port).into());
            ht.insert("path".into(), h.path.as_str().into());
            ht.insert("expect".into(), et.into());
            t.insert("http".into(), ht.into());
        }
        match &self.process {
            None => {}
            Some(ProcessCheck::Exe(exe)) => {
                let mut pt = toml::Table::new();
                pt.insert("exe".into(), exe.as_str().into());
                t.insert("process".into(), pt.into());
            }
            Some(ProcessCheck::InstallRoot) => {
                let mut pt = toml::Table::new();
                pt.insert("install_root".into(), true.into());
                t.insert("process".into(), pt.into());
            }
        }
        if let Some(c) = &self.command {
            let mut ct = toml::Table::new();
            ct.insert(
                "argv".into(),
                toml::Value::Array(c.argv.iter().map(|a| a.as_str().into()).collect()),
            );
            t.insert("command".into(), ct.into());
        }
        t
    }
}

// ---------------------------------------------------------------------------
// [backup]

/// `[backup]`: extra paths copied before the update (DESIGN 14.5), and
/// whether the health unit is stopped while copying. The kind's own
/// restore material (14.5 table) is not listed here.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Backup {
    pub paths: Vec<String>,
    pub stop_unit: bool,
}

impl Backup {
    pub fn from_table(t: toml::Table) -> Result<Backup, CardError> {
        let p: PBackup = shape("backup", t)?;
        if p.paths.len() > MAX_BACKUP_PATHS {
            return Err(err(format!(
                "backup.paths lists more than {MAX_BACKUP_PATHS} paths"
            )));
        }
        for path in &p.paths {
            if let Some(why) = backup_path_refusal(path) {
                return Err(err(format!("backup.paths: {path:?} {why}")));
            }
        }
        unique("backup.paths", &p.paths)?;
        // Each path is restored by replacing it whole (14.5), so one inside
        // another would be restored twice, in an order that matters.
        for a in &p.paths {
            if let Some(b) = p.paths.iter().find(|b| *b != a && path_within(b, a)) {
                return Err(err(format!("backup.paths: {b:?} lies inside {a:?}")));
            }
        }
        Ok(Backup {
            paths: p.paths,
            stop_unit: p.stop_unit,
        })
    }

    pub fn to_table(&self) -> toml::Table {
        let mut t = toml::Table::new();
        t.insert(
            "paths".into(),
            toml::Value::Array(self.paths.iter().map(|p| p.as_str().into()).collect()),
        );
        t.insert("stop_unit".into(), self.stop_unit.into());
        t
    }
}

// ---------------------------------------------------------------------------
// The sections together

/// A version-2 card's machine sections, each valid on its own and together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineSections {
    pub installed: InstalledReader,
    pub upstream: MachineUpstream,
    pub update: Update,
    pub health: Health,
    pub backup: Backup,
}

/// The raw section tables of a version-2 card, as the record holds them.
#[derive(Debug, Default)]
pub struct SectionTables {
    pub installed: Option<toml::Table>,
    pub upstream: Option<toml::Table>,
    pub update: Option<toml::Table>,
    pub health: Option<toml::Table>,
    pub backup: Option<toml::Table>,
}

impl MachineSections {
    /// Parses and validates the five sections. Every one must be present
    /// (14.2 step 1); `[health]` and `[backup]` may be empty tables.
    pub fn from_tables(
        t: SectionTables,
        reg: &ProbeRegistry,
    ) -> Result<MachineSections, CardError> {
        let need = |v: Option<toml::Table>, s: &str| {
            v.ok_or_else(|| err(format!("a version-2 card needs [{s}]")))
        };
        let m = MachineSections {
            installed: InstalledReader::from_table(need(t.installed, "installed")?, reg)?,
            upstream: MachineUpstream::from_table(need(t.upstream, "upstream")?)?,
            update: Update::from_table(need(t.update, "update")?)?,
            health: Health::from_table(need(t.health, "health")?)?,
            backup: Backup::from_table(need(t.backup, "backup")?)?,
        };
        m.validate()?;
        Ok(m)
    }

    /// The rules between sections. A `container` item's services are its
    /// card's compose `services` (DESIGN 14.13 *Container health*): it has
    /// no `health.unit`, never stops one for the backup, and its `http`
    /// port is published by one of those services. Every other item's
    /// `http` port must belong to its `health.unit`.
    fn validate(&self) -> Result<(), CardError> {
        if self.update.runs_service_by_kind() {
            if self.health.unit.is_some() {
                return Err(err(
                    "health.unit does not apply to a container item: its services are the \
                     card's compose services, checked by the compose check",
                ));
            }
            if self.backup.stop_unit {
                return Err(err(
                    "backup.stop_unit does not apply to a container item: its backup holds the \
                     compose file, its env files and the kept images",
                ));
            }
            if self.health.process.is_some() || self.health.command.is_some() {
                return Err(err(
                    "health.process and health.command do not apply to a container item: the \
                     compose check is its health",
                ));
            }
            return Ok(());
        }
        // PLAN Task 33 Batch 3 (DESIGN 15.2.7): a command check runs as the
        // item's enrolled account, never root; an apt item has none.
        if self.health.command.is_some() && matches!(self.update, Update::Apt { .. }) {
            return Err(err(
                "health.command does not apply to an apt item: it has no enrolled account to \
                 run it as, and a command check never runs as root",
            ));
        }
        if self.health.process == Some(ProcessCheck::InstallRoot)
            && matches!(self.update, Update::Apt { .. })
        {
            return Err(err(
                "health.process.install_root does not apply to an apt item: it has no install \
                 root; name the executable (exe)",
            ));
        }
        if self.health.http.is_some() && self.health.unit.is_none() {
            return Err(err(
                "health.http needs health.unit: the port must belong to it",
            ));
        }
        if self.backup.stop_unit && self.health.unit.is_none() {
            return Err(err("backup.stop_unit needs health.unit"));
        }
        Ok(())
    }

    /// The rules that need the host's enrolled exploration roots (DESIGN
    /// 14.2 step 2 and *Backups*): a `file_version` root must be one of
    /// them, and every backup path must lie in one. The card cannot add a
    /// root.
    pub fn check_enrolled_roots(&self, roots: &[String]) -> Result<(), CardError> {
        if let InstalledReader::FileVersion { root, .. } = &self.installed
            && !roots.contains(root)
        {
            return Err(err(format!(
                "installed.root {root:?} is not one of the host's enrolled exploration roots"
            )));
        }
        if let InstalledReader::PipMetadata { venv, .. } = &self.installed
            && !roots.iter().any(|r| path_within(venv, r))
        {
            return Err(err(format!(
                "installed.venv {venv:?} is not under an enrolled exploration root"
            )));
        }
        if let Some(p) = self
            .backup
            .paths
            .iter()
            .find(|p| !roots.iter().any(|r| path_within(p, r)))
        {
            return Err(err(format!(
                "backup.paths: {p:?} is not under an enrolled exploration root"
            )));
        }
        Ok(())
    }

    /// The rule that needs the host's account home directories (DESIGN
    /// 14.5 *Backups*): no backup path is a home directory or contains one.
    /// [`backup_path_refusal`] refuses the conventional ones (`/home/*`,
    /// `/Users/*`, `/var/home/*`, `/root`); this refuses the homes the host
    /// actually has: the enrolment record's `account_homes`, every account
    /// of the host's account database (PLAN Task 27). The checker's step 2
    /// calls it beside [`MachineSections::check_enrolled_roots`].
    pub fn check_account_homes(&self, homes: &[String]) -> Result<(), CardError> {
        for p in &self.backup.paths {
            if let Some(h) = homes.iter().find(|h| path_within(h, p)) {
                return Err(err(format!(
                    "backup.paths: {p:?} is or contains the home directory {h:?}"
                )));
            }
        }
        Ok(())
    }

    /// The item this card describes on `host` (DESIGN 14.2 *Attempts*).
    pub fn identity(&self, host: &str) -> ItemIdentity {
        ItemIdentity::new(host, &self.update)
    }

    /// The resources recorded with the item (DESIGN 14.5 *Locks*), so that
    /// quarantine names what is affected. They are not what serializes
    /// items; [`ItemLocks`] is.
    pub fn resources(&self) -> Vec<Resource> {
        let mut v = Vec::new();
        match &self.update {
            Update::Apt { .. } => v.push(Resource::PackageManager("dpkg")),
            Update::Npm { prefix, .. } => v.push(Resource::NpmPrefix(prefix.clone())),
            Update::Pip { venv, .. } => v.push(Resource::Venv(venv.clone())),
            Update::Brew { formula } => {
                v.push(Resource::PackageManager("brew"));
                v.push(Resource::BrewKeg(formula.clone()));
            }
            Update::Container {
                compose_file,
                services,
            } => {
                v.push(Resource::ComposeFile(compose_file.clone()));
                let mut s = services.clone();
                s.sort();
                v.extend(s.into_iter().map(|service| Resource::ComposeService {
                    compose_file: compose_file.clone(),
                    service,
                }));
            }
            Update::SelfUpdate { install_root } | Update::Script { install_root } => {
                v.push(Resource::InstallRoot(install_root.clone()));
            }
        }
        let mut paths = self.backup.paths.clone();
        paths.sort();
        v.extend(paths.into_iter().map(Resource::BackupPath));
        if let Some(u) = &self.health.unit {
            v.push(Resource::HealthUnit(u.clone()));
        }
        v
    }

    /// The item's locks on `host` as `account` (DESIGN 14.5 *Locks*). The
    /// account is the one that owns the install root, which only the host
    /// can say (Task 27), so it is an input.
    pub fn locks(&self, host: &str, account: &str) -> Result<ItemLocks, CardError> {
        if !hosts::validate_id(host) {
            return Err(err(format!("invalid host id {host:?}")));
        }
        hosts::validate_user(account).map_err(|e| err(e.to_string()))?;
        Ok(ItemLocks {
            host: host.to_owned(),
            account: account.to_owned(),
            resources: self.resources(),
        })
    }

    /// The sections as TOML tables, keyed by section name.
    pub fn to_tables(&self) -> [(&'static str, toml::Table); 5] {
        [
            ("installed", self.installed.to_table()),
            ("upstream", self.upstream.to_table()),
            ("update", self.update.to_table()),
            ("health", self.health.to_table()),
            ("backup", self.backup.to_table()),
        ]
    }
}

// ---------------------------------------------------------------------------
// Item identity

/// PEP 503: runs of `-`, `_` and `.` become `-`, lowercase.
fn pep503(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut sep = false;
    for c in name.chars() {
        if matches!(c, '-' | '_' | '.') {
            sep = true;
        } else {
            if sep && !out.is_empty() {
                out.push('-');
            }
            sep = false;
            out.push(c.to_ascii_lowercase());
        }
    }
    out
}

/// An item: its host and its `update` identity (DESIGN 14.2 *Attempts*).
/// Canonical: apt packages and compose services are sets, so they are
/// sorted; a PyPI name is compared as PEP 503 normalises it. Two cards
/// with equal identities are the same item, whatever their other sections
/// say.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ItemIdentity {
    pub host: String,
    pub kind: UpdateKind,
    /// The kind's identifying fields, in the kind's fixed order.
    pub fields: Vec<IdentityField>,
}

/// One identifying field of an update kind.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum IdentityField {
    One(&'static str, String),
    Set(&'static str, Vec<String>),
}

impl ItemIdentity {
    pub fn new(host: &str, u: &Update) -> ItemIdentity {
        let one = |k, v: &str| IdentityField::One(k, v.to_owned());
        let set = |k, v: &[String]| {
            let mut v = v.to_vec();
            v.sort();
            v.dedup();
            IdentityField::Set(k, v)
        };
        let fields = match u {
            Update::Apt { packages } => vec![set("packages", packages)],
            Update::Npm { package, prefix } => vec![one("package", package), one("prefix", prefix)],
            Update::Pip { package, venv } => {
                vec![one("package", &pep503(package)), one("venv", venv)]
            }
            Update::Brew { formula } => vec![one("formula", formula)],
            Update::Container {
                compose_file,
                services,
            } => vec![one("compose_file", compose_file), set("services", services)],
            Update::SelfUpdate { install_root } | Update::Script { install_root } => {
                vec![one("install_root", install_root)]
            }
        };
        ItemIdentity {
            host: host.to_owned(),
            kind: u.kind(),
            fields,
        }
    }

    /// The canonical text: a JSON array `["item1", host, kind, [name,
    /// value]…]`, where a set's value is a sorted array. Arrays keep their
    /// order, so the bytes are fixed without key sorting.
    pub fn canonical(&self) -> String {
        let mut a = vec![
            serde_json::Value::from("item1"),
            self.host.as_str().into(),
            self.kind.as_str().into(),
        ];
        for f in &self.fields {
            a.push(match f {
                IdentityField::One(k, v) => serde_json::json!([k, v]),
                IdentityField::Set(k, v) => serde_json::json!([k, v]),
            });
        }
        serde_json::Value::Array(a).to_string()
    }

    /// A fixed-length key for tables and the checker's attempt count:
    /// `item1-sha256:` and the hex SHA-256 of [`ItemIdentity::canonical`].
    pub fn key(&self) -> String {
        let hex: String = Sha256::digest(self.canonical().as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        format!("item1-sha256:{hex}")
    }
}

/// Whether `s` has the shape of an [`ItemIdentity::key`].
pub fn item_key_ok(s: &str) -> bool {
    s.strip_prefix("item1-sha256:").is_some_and(|h| {
        h.len() == 64
            && h.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

// ---------------------------------------------------------------------------
// Locks and recorded resources (DESIGN 14.5 *Locks*)

/// A resource recorded with an item.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Resource {
    /// A host-wide package manager: `dpkg` for apt, `brew` for Homebrew.
    /// `dpkg` matches the version-1 executor's resource name.
    PackageManager(&'static str),
    NpmPrefix(String),
    Venv(String),
    BrewKeg(String),
    InstallRoot(String),
    ComposeFile(String),
    ComposeService {
        compose_file: String,
        service: String,
    },
    BackupPath(String),
    HealthUnit(String),
}

impl Resource {
    /// `<host>/<kind>[:<value>]`, as the claim table names resources
    /// (DESIGN 5.2). A compose service is `<file>#<service>`; a service
    /// name cannot hold `#`, so the last one separates them.
    pub fn key(&self, host: &str) -> String {
        match self {
            Resource::PackageManager(m) => format!("{host}/{m}"),
            Resource::NpmPrefix(p) => format!("{host}/npm_prefix:{p}"),
            Resource::Venv(p) => format!("{host}/venv:{p}"),
            Resource::BrewKeg(f) => format!("{host}/brew_keg:{f}"),
            Resource::InstallRoot(p) => format!("{host}/install_root:{p}"),
            Resource::ComposeFile(p) => format!("{host}/compose_file:{p}"),
            Resource::ComposeService {
                compose_file,
                service,
            } => format!("{host}/compose_service:{compose_file}#{service}"),
            Resource::BackupPath(p) => format!("{host}/backup_path:{p}"),
            Resource::HealthUnit(u) => format!("{host}/unit:{u}"),
        }
    }
}

/// What an item holds while it runs (DESIGN 14.5 *Locks*): its host and
/// account, so across all batches one item at a time runs as an account
/// on a host; and its recorded resources.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemLocks {
    pub host: String,
    pub account: String,
    pub resources: Vec<Resource>,
}

/// The lock that serialized items before PLAN Task 33 Batch 2:
/// `<host>/account:<account>` (DESIGN 14.5 *Locks*). No new claim takes
/// it; a hold of it that is still held or quarantined blocks its host's
/// machine lock ([`machine_lock_key`]) until it is released.
pub fn account_lock_key(host: &str, account: &str) -> String {
    format!("{host}/account:{account}")
}

/// The one host-operation lock of `host` (DESIGN 15.2.5; PLAN Task 33
/// Batch 2): `<host>/machine`, whatever the account. It is fixed per host
/// id, so it never changes under an active hold; it is the machine's
/// because a second enrolment of the same machine (the same host key or
/// `/etc/machine-id`) is refused when it is confirmed (**designer's call**,
/// a DESIGN 15.2.5 clarification). The store derives a run's lock with it
/// from the click snapshot's host (review P202).
pub fn machine_lock_key(host: &str) -> String {
    format!("{host}/machine")
}

impl ItemLocks {
    /// The one lock that serializes items: [`machine_lock_key`].
    pub fn lock_key(&self) -> String {
        machine_lock_key(&self.host)
    }

    /// The recorded resources' keys, in order.
    pub fn resource_keys(&self) -> Vec<String> {
        self.resources.iter().map(|r| r.key(&self.host)).collect()
    }
}

// ---------------------------------------------------------------------------
// Raw shapes

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PNone {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PPointer {
    pointer: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PPattern {
    pattern: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PProgram {
    program: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PFileVersion {
    root: String,
    path: String,
    parser: toml::Table,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PPipMetadata {
    venv: String,
    package: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PUpstreamCommon {
    scheme: Scheme,
    channel: String,
    pin: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PPackage {
    package: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PGithub {
    owner: String,
    repo: String,
    tag_pattern: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PImageTag {
    image: String,
    tag: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PHttpJson {
    url: String,
    pointer: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PPackages {
    packages: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PNpm {
    package: String,
    prefix: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PPip {
    package: String,
    venv: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PBrew {
    formula: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PContainer {
    compose_file: String,
    services: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PInstallRoot {
    install_root: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PUnit {
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PExpect {
    statuses: Vec<i64>,
    body_contains: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PHttp {
    port: i64,
    path: String,
    expect: PExpect,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PHealth {
    unit: Option<PUnit>,
    http: Option<PHttp>,
    process: Option<PProcess>,
    command: Option<PCommand>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PProcess {
    exe: Option<String>,
    install_root: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PCommand {
    argv: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PBackup {
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default)]
    stop_unit: bool,
}
