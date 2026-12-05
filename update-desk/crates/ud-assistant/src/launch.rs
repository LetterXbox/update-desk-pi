//! The launch profile (DESIGN 7.3; PLAN Task 17): a fresh private directory
//! for each launch, written once before spawn, and the child's exact argv
//! and environment. The owner cannot add flags or variables.

use std::ffi::OsString;
use std::fs::{DirBuilder, OpenOptions};
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde_json::json;
use tokio::process::Command;
use ud_secrets::ApiKey;
use ud_store::ConfigRevision;

use crate::providers::{Catalog, Provider, models_json, valid_model};
use crate::tools::ToolToken;

/// The Pi versions Update Desk has a gate 0b pass for. The shipped catalog
/// names one of them (`catalog_version_is_supported`).
pub const SUPPORTED_PI_VERSIONS: [&str; 1] = ["1.7.0"];

/// Exact membership in [`SUPPORTED_PI_VERSIONS`].
pub fn pi_version_supported(v: &str) -> bool {
    SUPPORTED_PI_VERSIONS.contains(&v)
}

/// The fixed part of the child's `PATH`; the resolved Node directory comes
/// first, so Pi's `#!/usr/bin/env node` finds that Node.
pub const SAFE_PATH: &str = "/usr/local/bin:/usr/bin:/bin";

/// The message the owner's Discover sends Pi, naming the host, the
/// session and the request; the cards eval sends the same.
pub fn discover_message(host_id: &str, session: i64, request: Option<&str>) -> String {
    match request {
        Some(r) => format!(
            "Discover host {host_id} in discovery session {session}. The owner's request: {r}\n\
             Follow the discovery procedure: start with ud_host_explore op session, \
             explore read-only, and suggest a record card with ud_record_suggest for what \
             the request asks for, and nothing else."
        ),
        None => format!(
            "Discover host {host_id} in discovery session {session}. A full survey.\n\
             Follow the discovery procedure: start with ud_host_explore op session, \
             explore read-only, and suggest a record card for each app with \
             ud_record_suggest."
        ),
    }
}

const LANG: &str = "C.UTF-8";

/// The system prompt additions, product text versioned with Update Desk
/// (DESIGN 7.7).
const APPEND_ASSISTANT: &str = include_str!("../../../assistant/prompts/assistant.md");
const APPEND_CONNTEST: &str = include_str!("../../../assistant/prompts/conntest.md");
/// The update mode's system prompt addition (DESIGN 14.9; PLAN Task 28
/// Part C): what Pi is and may do in an item's run. Each step's procedure
/// comes with the step's message ([`crate::update_driver`]).
pub const APPEND_UPDATE: &str = include_str!("../../../assistant/prompts/update.md");

/// The variable that tells the extension which tools to register: `update`
/// in the update mode; unset in the assistant mode (DESIGN 7.3, **designer's
/// call**: the same extension, one more variable).
pub const TOOL_MODE_ENV: &str = "UD_TOOL_MODE";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchMode {
    /// The assistant: the extension and the `ud_*` tools.
    Assistant,
    /// The connection test: no extension, no tools.
    ConnTest,
    /// An item's update (DESIGN 7.3, 14.4 item 3, 14.5): the extension
    /// with exactly the update tools, one item at a time.
    Update,
}

impl LaunchMode {
    /// Whether the mode loads the extension and serves a tool socket.
    pub fn has_tools(self) -> bool {
        matches!(self, LaunchMode::Assistant | LaunchMode::Update)
    }
}

/// Where a launch finds its parts.
#[derive(Debug, Clone)]
pub struct LaunchPaths {
    /// Update Desk's state directory: launches live in `pi-launch/`, tool
    /// sockets in `run/`.
    pub state_dir: PathBuf,
    /// The `pi` executable.
    pub pi: PathBuf,
    /// The directory of the Node binary Pi runs with, if not on
    /// [`SAFE_PATH`].
    pub node_dir: Option<PathBuf>,
    /// The Update Desk extension, `assistant/pi-extension/index.ts`.
    pub extension: PathBuf,
}

/// Why a launch could not be prepared.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LaunchError {
    #[error("No API key is configured")]
    NoKey,
    #[error("Key not set for this destination")]
    KeyNotSetForDestination,
    #[error("The configured provider is not available in this version")]
    UnknownProvider,
    #[error("The configured model ID is not valid")]
    InvalidModel,
    #[error("The Pi, Node or extension path is not usable")]
    Paths,
    #[error("The launch does not match its configuration")]
    Mismatch,
    #[error("The launch directory could not be prepared")]
    Io,
}

impl LaunchError {
    pub fn class(&self) -> &'static str {
        match self {
            LaunchError::NoKey => "no_key",
            LaunchError::KeyNotSetForDestination => "key_not_set_for_destination",
            LaunchError::UnknownProvider => "unknown_provider",
            LaunchError::InvalidModel => "invalid_model",
            LaunchError::Paths => "launch_paths",
            LaunchError::Mismatch => "launch_mismatch",
            LaunchError::Io => "launch_io",
        }
    }
}

/// One launch's directory, `<state>/pi-launch/<launch_id>/` (0700), and what
/// it was prepared for. Nothing in it changes after [`prepare_launch`]
/// returns; Pi itself adds `auth.json` and `models-store.json` to `agent/`.
///
/// Dropping it removes nothing: the directory goes only after the child has
/// exited and its output is drained ([`crate::startup::Cleanup`]). One left
/// by a crash is removed by [`remove_stale_launches`] at the next start.
#[derive(Debug)]
pub struct LaunchDir {
    launch_id: String,
    mode: LaunchMode,
    root: PathBuf,
    /// The directory created, by device and inode; only it is removed.
    root_id: (u64, u64),
    run_dir: PathBuf,
    pi: PathBuf,
    path_env: String,
    extension: PathBuf,
    provider_id: String,
    pi_provider: String,
    model: String,
}

impl LaunchDir {
    pub fn launch_id(&self) -> &str {
        &self.launch_id
    }

    pub fn mode(&self) -> LaunchMode {
        self.mode
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `PI_CODING_AGENT_DIR`.
    pub fn agent(&self) -> PathBuf {
        self.root.join("agent")
    }

    pub fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    /// The child's working directory, empty.
    pub fn cwd(&self) -> PathBuf {
        self.root.join("cwd")
    }

    pub fn append(&self) -> PathBuf {
        self.root.join("append.md")
    }

    /// The scratch directory `pi --version` runs in (step 1): its own
    /// `agent/` and `home/`, never the launch's.
    pub fn version_dir(&self) -> PathBuf {
        self.root.join("version")
    }

    /// Where the tool socket is bound.
    pub fn run_dir(&self) -> &Path {
        &self.run_dir
    }

    /// The provider Pi must report (step 5).
    pub fn pi_provider(&self) -> &str {
        &self.pi_provider
    }

    /// The model Pi must report (step 5).
    pub fn model(&self) -> &str {
        &self.model
    }

    /// Removes the directory if it is still the one created. Called once
    /// the child has exited and its output is drained.
    pub(crate) fn remove(&self) -> bool {
        match std::fs::symlink_metadata(&self.root) {
            Ok(m) if m.is_dir() && (m.dev(), m.ino()) == self.root_id => {
                std::fs::remove_dir_all(&self.root).is_ok()
            }
            _ => false,
        }
    }
}

/// Creates `p` 0700 if missing; refuses one that exists with other
/// permissions, another owner, or is not a directory. Created or found, it
/// is checked the same way, so a launch racing another to create it gets
/// the one that won (review P48-C4).
pub(crate) fn private_dir(p: &Path) -> std::io::Result<()> {
    match DirBuilder::new().mode(0o700).create(p) {
        // The umask may have narrowed it; never widened.
        Ok(()) => std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700))?,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let m = std::fs::symlink_metadata(p)?;
    if !m.is_dir() || m.mode() & 0o777 != 0o700 || m.uid() != nix::unistd::getuid().as_raw() {
        return Err(std::io::Error::other("the directory is not private"));
    }
    Ok(())
}

/// The spelling of the state directory the tool socket is bound under:
/// `given` (absolute) if it is UTF-8, since the extension reads
/// `UD_TOOL_SOCKET` as a string (review P50-C1), and shorter than
/// `canonical` (UTF-8, checked by the caller); otherwise `canonical`. Both
/// name the same directory while the path is not changed during the
/// launch: the kernel resolves any `..` in `given` the way `canonicalize`
/// did. A Unix socket's path has a length limit, so a short alias the
/// owner chose for a long directory still binds, and a `../` spelling
/// longer than the real path is not used (review P49-C1).
fn socket_base(given: &Path, canonical: &Path) -> PathBuf {
    if given.to_str().is_some() && given.as_os_str().len() < canonical.as_os_str().len() {
        given.to_owned()
    } else {
        canonical.to_owned()
    }
}

fn new_launch_id() -> Result<String, LaunchError> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|_| LaunchError::Io)?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

fn is_launch_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Pi's `settings.json` for every launch (DESIGN 7.3): no project trust, no
/// default tools, and none of Pi's automatic requests.
pub fn settings_json() -> String {
    json!({
        "defaultProjectTrust": "never",
        "defaultTools": [],
        "retry": { "enabled": false, "provider": { "maxRetries": 0 } },
        "compaction": { "enabled": false },
        "cacheWarming": "off",
    })
    .to_string()
}

/// Prepares a fresh launch directory for `rev` in `mode`. Refuses a
/// credential bound to another destination before anything is created
/// (DESIGN 6.5).
pub fn prepare_launch(
    rev: &ConfigRevision,
    mode: LaunchMode,
    paths: &LaunchPaths,
    catalog: &Catalog,
) -> Result<LaunchDir, LaunchError> {
    let cred = rev.credential_ref().ok_or(LaunchError::NoKey)?;
    if !cred.bound_here {
        return Err(LaunchError::KeyNotSetForDestination);
    }
    let provider = catalog
        .get(&rev.provider_id)
        .ok_or(LaunchError::UnknownProvider)?;
    if !valid_model(&rev.model) {
        return Err(LaunchError::InvalidModel);
    }
    let path_env = match &paths.node_dir {
        Some(d) => {
            let s = d.to_str().ok_or(LaunchError::Paths)?;
            if !d.is_absolute() || s.contains(':') {
                return Err(LaunchError::Paths);
            }
            format!("{s}:{SAFE_PATH}")
        }
        None => SAFE_PATH.to_owned(),
    };
    // Node reads its arguments and environment as strings, so every path
    // the child gets is UTF-8 (review P51-C1).
    let usable = |p: &Path| p.is_absolute() && p.to_str().is_some();
    if !usable(&paths.pi) || (mode.has_tools() && !usable(&paths.extension)) {
        return Err(LaunchError::Paths);
    }
    // Every path the child gets is absolute, since it runs in `cwd/`
    // (review P48-C3). The state directory exists. The working directory
    // is read once (review P50).
    let given = std::path::absolute(&paths.state_dir).map_err(|_| LaunchError::Paths)?;
    let state_dir = std::fs::canonicalize(&given).map_err(|_| LaunchError::Paths)?;
    if state_dir.to_str().is_none() {
        return Err(LaunchError::Paths);
    }
    let run_dir = socket_base(&given, &state_dir).join("run");
    let parent = state_dir.join("pi-launch");
    private_dir(&parent).map_err(|_| LaunchError::Io)?;
    let launch_id = new_launch_id()?;
    let root = parent.join(&launch_id);
    // Not recursive: fails if the name exists, so a directory is never
    // shared.
    DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .map_err(|_| LaunchError::Io)?;
    let m = std::fs::symlink_metadata(&root).map_err(|_| LaunchError::Io)?;
    let dir = LaunchDir {
        launch_id,
        mode,
        root,
        root_id: (m.dev(), m.ino()),
        run_dir,
        pi: paths.pi.clone(),
        path_env,
        extension: paths.extension.clone(),
        provider_id: provider.id.clone(),
        pi_provider: provider.pi_provider.clone(),
        model: rev.model.clone(),
    };
    match write_files(&dir, provider, rev) {
        Ok(()) => Ok(dir),
        Err(_) => {
            dir.remove();
            Err(LaunchError::Io)
        }
    }
}

fn write_files(dir: &LaunchDir, p: &Provider, rev: &ConfigRevision) -> std::io::Result<()> {
    std::fs::set_permissions(&dir.root, std::fs::Permissions::from_mode(0o700))?;
    for d in [
        dir.agent(),
        dir.home(),
        dir.cwd(),
        dir.version_dir(),
        dir.version_dir().join("agent"),
        dir.version_dir().join("home"),
    ] {
        DirBuilder::new().mode(0o700).create(d)?;
    }
    let append = match dir.mode {
        LaunchMode::Assistant => APPEND_ASSISTANT,
        LaunchMode::ConnTest => APPEND_CONNTEST,
        LaunchMode::Update => APPEND_UPDATE,
    };
    write_once(&dir.append(), append.as_bytes())?;
    write_once(
        &dir.agent().join("settings.json"),
        settings_json().as_bytes(),
    )?;
    // Only a compatible endpoint or an overridden address needs one (6.3).
    if p.compatible || rev.base_url.is_some() {
        let mj = models_json(p, rev.base_url.as_deref(), &rev.model);
        write_once(&dir.agent().join("models.json"), mj.as_bytes())?;
    }
    Ok(())
}

/// Writes a new file and makes it read-only: never an existing file, never
/// through a link.
fn write_once(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o400))
}

/// The child's arguments (DESIGN 7.3), exactly.
pub fn argv(dir: &LaunchDir) -> Vec<OsString> {
    let mut a: Vec<OsString> = [
        "--mode",
        "rpc",
        "--no-session",
        "--no-approve",
        "--offline",
        "--no-extensions",
        "--no-mcp",
        "--no-skills",
        "--no-prompt-templates",
        "--no-context-files",
        "--no-themes",
        "--append-system-prompt",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    a.push(dir.append().into());
    a.extend(
        [
            "--provider",
            dir.pi_provider.as_str(),
            "--model",
            dir.model.as_str(),
        ]
        .map(OsString::from),
    );
    match dir.mode {
        LaunchMode::Assistant | LaunchMode::Update => {
            a.push("-e".into());
            a.push(dir.extension.clone().into());
            a.push("--tools".into());
            a.push("ud_*".into());
        }
        LaunchMode::ConnTest => a.push("--no-tools".into()),
    }
    a
}

/// The cleared environment both of Pi's commands get (DESIGN 7.3), without
/// the key or the tool socket.
fn isolated_env(cmd: &mut Command, path: &str, home: &Path, agent: &Path) {
    cmd.env_clear()
        .env("PATH", path)
        .env("HOME", home)
        .env("LANG", LANG)
        .env("PI_CODING_AGENT_DIR", agent)
        .env("PI_OFFLINE", "1")
        .env("PI_SKIP_VERSION_CHECK", "1");
}

/// The child's command: the argv of [`argv`], run in the empty `cwd/`,
/// with the cleared environment, the key in the provider's variable (never
/// an argument) and, in the modes with tools, the tool socket and its
/// token; in the update mode also [`TOOL_MODE_ENV`]` = update`.
pub fn build_command(
    dir: &LaunchDir,
    provider: &Provider,
    key: &ApiKey,
    tools: Option<(&Path, &ToolToken)>,
) -> Result<Command, LaunchError> {
    if provider.id != dir.provider_id
        || provider.pi_provider != dir.pi_provider
        || dir.mode.has_tools() != tools.is_some()
    {
        return Err(LaunchError::Mismatch);
    }
    let mut cmd = Command::new(&dir.pi);
    cmd.args(argv(dir)).current_dir(dir.cwd());
    isolated_env(&mut cmd, &dir.path_env, &dir.home(), &dir.agent());
    key.inject_env(cmd.as_std_mut(), &provider.key_env);
    if let Some((socket, token)) = tools {
        cmd.env("UD_TOOL_SOCKET", socket)
            .env("UD_TOOL_TOKEN", token.as_str());
        if dir.mode == LaunchMode::Update {
            cmd.env(TOOL_MODE_ENV, "update");
        }
    }
    Ok(cmd)
}

/// `pi --version` (step 1): the same cleared environment, with the scratch
/// agent and home directories of [`LaunchDir::version_dir`], and no key.
pub fn version_command(dir: &LaunchDir) -> Command {
    let v = dir.version_dir();
    let mut cmd = Command::new(&dir.pi);
    cmd.arg("--version").current_dir(&v);
    isolated_env(&mut cmd, &dir.path_env, &v.join("home"), &v.join("agent"));
    cmd
}

/// Removes every launch directory a previous run left (after a crash, say).
/// Call once at start, before any launch. Returns how many were removed.
pub fn remove_stale_launches(state_dir: &Path) -> usize {
    let parent = state_dir.join("pi-launch");
    let Ok(entries) = std::fs::read_dir(&parent) else {
        return 0;
    };
    let mut n = 0;
    for e in entries.flatten() {
        let name = e.file_name();
        let is_dir = std::fs::symlink_metadata(e.path()).is_ok_and(|m| m.is_dir());
        if name.to_str().is_some_and(is_launch_id)
            && is_dir
            && std::fs::remove_dir_all(e.path()).is_ok()
        {
            n += 1;
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::APPEND_ASSISTANT;

    /// The prompt's words, whatever their line breaks.
    fn words() -> String {
        APPEND_ASSISTANT
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Audit A-M7: the assistant's prompt describes the current card
    /// version (version 2: `card` with its five sections, accepted by the
    /// checker), keeps version 1 for a desk that does not check cards, and
    /// puts the host's listings under the owner's discovery session, its
    /// host and its budget, as the tool enforces. The card's shape is the
    /// tool schema's, not restated here.
    #[test]
    fn a_m7_the_prompt_describes_version_2_cards_and_listings_in_a_session() {
        let w = words();
        for want in [
            "**A version-2 card** is the current version: `card` with its five sections, in \
             the shape the tool's schema and its minimal valid cards give.",
            "Leave `session_id` out; the desk uses this conversation's discovery session.",
            "The desk's deterministic checker, not a model and not you, accepts or refuses it.",
            "A refusal names the field, or the checker's step, class and reason",
            "three checker runs per discovery session",
            "The inventory's record ids are not package names, and an item the inventory \
             already tracks gets no new card.",
            "they answer with counts only. Their results become suggestions on their own, so a \
             listed package needs no card from you unless the owner's request asks for it.",
            "**A version-1 card** is for a desk that answers that it does not check cards.",
            "`evidence` holds only `sha256:` hashes that a tool's answer gave as evidence; \
             leave it out when none did.",
            "within a discovery session the owner started, and only on its host: the host's \
             built-in listings (`ud_discovery_run`)",
            "Every `ud_host_explore`, `ud_discovery_run` and `ud_docs_fetch` call it admits \
             uses one operation",
            "Run the host's listings with `ud_discovery_run`, giving the session's id and its \
             host",
        ] {
            assert!(w.contains(want), "missing: {want}");
        }
        // The listing is no longer described as runnable on its own, and the
        // card's grammar lives in the tool's schema only.
        for gone in [
            "- a host's built-in listings (`ud_discovery_run`);",
            "\"update\": {\"kind\": \"apt\"",
            "`pip_metadata` for pip",
            "--pi-updates",
        ] {
            assert!(!w.contains(gone), "still there: {gone}");
        }
    }

    /// Owner eval, 2026-12-03: in a full survey a real model ran the
    /// listing command, carded the listed packages and stopped, never
    /// listing a root. A listed package needs no card unless the request
    /// asks for one, and a survey lists every root first; a directed
    /// request looks at the listed packages first, keeps exploring for
    /// each item it asks for that is still unresolved, and cards nothing
    /// else (review P374, eval 5, review P380).
    #[test]
    fn a_full_survey_explores_the_roots_not_the_listed_packages() {
        let w = words();
        for want in [
            "so a listed package needs no card from you unless the owner's request asks for \
             it.",
            "For a directed request, look there first: use `run` with a listing command the \
             session lists to see the packages' names, and card each listed package the \
             request asks for.",
            "Explore for what the listings cannot see",
            "A full survey lists every root the session gave first; a directed request keeps \
             exploring, only where it needs, for each item it asks for that is still \
             unresolved: neither carded yet nor found missing.",
            "A directed request is answered by the items it asks for: card nothing else.",
        ] {
            assert!(w.contains(want), "missing: {want}");
        }
        assert!(
            !w.contains(
                "their results become suggestions on their own, and they answer with counts \
                 only. To see the packages' names"
            ),
            "the listing's names are no longer offered for every survey"
        );
        assert!(
            !w.contains("only when no listed package answers it"),
            "a mixed request does not stop at its listed package"
        );
    }

    /// Eval 8 (P387 M1): a card's upstream is linked only by metadata the
    /// desk read in the session, so the prompt has Pi read the file that
    /// names the repository before such a card, and follow a refusal's
    /// `next` rather than stop.
    #[test]
    fn a_card_reads_the_metadata_naming_its_upstream_first() {
        let w = words();
        for want in [
            "An upstream is linked only by the host's own metadata the desk read in this \
             session: before a card with a `github_releases` or `http_json_version` upstream, \
             read the app's metadata file that names its repository (`Cargo.toml`, \
             `package.json`, `pyproject.toml`, `*.dist-info/METADATA`). A `VERSION` file names \
             none.",
            "A refusal names the field, or the checker's step, class and reason, and may say \
             what to do `next`: do that and call again. Give up on an item only when its runs \
             are used or you cannot fix it.",
        ] {
            assert!(w.contains(want), "missing: {want}");
        }
        assert!(!w.contains("fix that and call again, or stop"));
    }

    /// The owner's Discover hands the session to the assistant in a
    /// message; the owner no longer tells it the id (owner feedback,
    /// 2026-12-02).
    #[test]
    fn the_prompt_says_the_desk_sends_the_session() {
        let w = words();
        assert!(w.contains(
            "The owner starts a session for one host with **Discover this host** in Monitoring, \
             for a full survey or with a directed request. The desk then sends you a message \
             naming the host, the session's id and the request."
        ));
        assert!(!w.contains("tells you its id"));
    }
}
