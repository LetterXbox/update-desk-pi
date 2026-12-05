//! The mode-specific startup contracts (DESIGN 7.3; PLAN Task 17), and the
//! one owner of a launch's cleanup.
//!
//! [`launch`] runs the steps in order: 0, the catalog has a gate pass for
//! the Pi version, the provider and its API mode; 1, `pi --version` in a
//! scratch environment names that version; 2, spawn, reader first; 3, in
//! the assistant and update modes, the extension's handshake within 10 s;
//! 4, its active tools are exactly the mode's set ([`expected_tools`]: the
//! assistant's `ud_*` tools, or the update mode's three, PLAN Task 28 Part
//! C); 5, `get_state` reports the configured
//! provider and model; 6, `auth.json` holds no credential. Any failure kills
//! the child and tears the launch down before the error is returned.
//!
//! Teardown is always the same sequence ([`Cleanup`]): the tool token is
//! retired; the child is stopped, reaped and its stderr drained
//! ([`RpcClient::shutdown`]); the tool server drains its re-checks and
//! removes its socket; the launch directory is removed. Nothing in it runs
//! under a timeout that could cut it short.

use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::sync::Arc;
use std::time::Duration;

use nix::sys::signal::{Signal, killpg};
use nix::sys::wait::{Id, WaitPidFlag, WaitStatus, waitid};
use nix::unistd::Pid;
use serde_json::Value;
use tokio::io::AsyncReadExt;
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;
use ud_core::redact::Redactor;
use ud_secrets::ApiKey;
use ud_store::ConfigRevision;

use crate::launch::{
    LaunchDir, LaunchError, LaunchMode, LaunchPaths, build_command, pi_version_supported,
    prepare_launch, version_command,
};
use crate::providers::{Catalog, Provider};
use crate::rpc::{Closed, Inbound, Outgoing, RpcClient, RpcOptions};
use crate::tools::{Handshake, TOOLS, ToolDeps, ToolServer, ToolToken};
use crate::update_tools::{UPDATE_TOOLS, UpdateLink, UpdateToolServer};

/// Startup deadlines; [`Default`] is DESIGN 7.3's. `get_state` waits the
/// client's `response_timeout`.
#[derive(Debug, Clone)]
pub struct StartupOptions {
    /// For `pi --version` (step 1).
    pub version_timeout: Duration,
    /// For the extension's handshake (step 3).
    pub handshake_timeout: Duration,
}

impl Default for StartupOptions {
    fn default() -> Self {
        StartupOptions {
            version_timeout: Duration::from_secs(10),
            handshake_timeout: Duration::from_secs(10),
        }
    }
}

/// Why a launch did not start. The text and class are fixed; Pi's output is
/// never part of them.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StartupError {
    #[error("{0}")]
    Launch(#[from] LaunchError),
    /// Step 0, with the catalog's reason.
    #[error("{0}")]
    NotValidated(String),
    #[error("Pi was not found")]
    PiMissing,
    #[error("This Pi version is not supported")]
    PiVersionUnsupported,
    #[error("Pi did not report its version")]
    PiVersionFailed,
    #[error("The tool socket could not be opened")]
    ToolSocket,
    #[error("Pi could not be started")]
    Spawn,
    /// Pi exited, or its output was not the protocol.
    #[error("Pi stopped during startup")]
    Closed(Closed),
    #[error("Update Desk's extension did not connect")]
    NoHandshake,
    #[error("Pi's active tools are not Update Desk's")]
    UnexpectedTools,
    #[error("Pi did not report its state")]
    StateFailed,
    #[error("Pi is not using the configured provider and model")]
    StateMismatch,
    #[error("Pi did not finish starting in time")]
    Timeout,
    #[error("Pi's agent directory holds a credential")]
    AuthCredential,
}

impl StartupError {
    /// The class shown with *Assistant disabled* and logged.
    pub fn class(&self) -> &'static str {
        match self {
            StartupError::Launch(e) => e.class(),
            StartupError::NotValidated(_) => "not_validated",
            StartupError::PiMissing => "pi_missing",
            StartupError::PiVersionUnsupported => "pi_version_unsupported",
            StartupError::PiVersionFailed => "pi_version_failed",
            StartupError::ToolSocket => "tool_socket_failed",
            StartupError::Spawn => "pi_spawn_failed",
            StartupError::Closed(c) => c.class(),
            StartupError::NoHandshake => "no_handshake",
            StartupError::UnexpectedTools => "unexpected_tools",
            StartupError::StateFailed => "state_failed",
            StartupError::StateMismatch => "state_mismatch",
            StartupError::Timeout => "startup_timeout",
            StartupError::AuthCredential => "auth_credential",
        }
    }
}

/// Step 0: the provider is in the catalog with a gate pass for its API
/// mode, and the catalog's Pi version is one Update Desk supports.
pub fn preflight<'c>(
    catalog: &'c Catalog,
    provider_id: &str,
) -> Result<&'c Provider, StartupError> {
    if !pi_version_supported(&catalog.pi_version) {
        return Err(StartupError::PiVersionUnsupported);
    }
    let p = catalog
        .get(provider_id)
        .ok_or(StartupError::Launch(LaunchError::UnknownProvider))?;
    match &p.disabled {
        Some(reason) => Err(StartupError::NotValidated(reason.clone())),
        None => Ok(p),
    }
}

/// The version check's child while its group may still be signalled. If
/// the check is cancelled (the launch's future dropped), it kills the group,
/// which the unreaped leader still reserves, and stops the reader (review
/// P48-C1). Declared after the `Child`, so it drops first.
struct VersionGuard {
    pid: i32,
    armed: bool,
    reader: tokio::task::AbortHandle,
}

impl Drop for VersionGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = killpg(Pid::from_raw(self.pid), Signal::SIGKILL);
        }
        self.reader.abort();
    }
}

/// Step 1: runs `pi --version` ([`version_command`]) and returns what it
/// printed, if that is a supported version. The child runs in its own
/// process group, which is killed before it is reaped, also when the check
/// is cancelled.
pub async fn pi_version(dir: &LaunchDir, timeout: Duration) -> Result<String, StartupError> {
    let mut cmd = version_command(dir);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(false)
        .process_group(0);
    let mut child = cmd.spawn().map_err(|_| StartupError::PiMissing)?;
    let Some(pid) = child.id().and_then(|p| i32::try_from(p).ok()) else {
        return Err(StartupError::PiVersionFailed);
    };
    let stdout = child.stdout.take();
    let reader = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(s) = stdout {
            let _ = s.take(256).read_to_end(&mut buf).await;
        }
        buf
    });
    let mut guard = VersionGuard {
        pid,
        armed: true,
        reader: reader.abort_handle(),
    };
    let deadline = Instant::now() + timeout;
    let mut in_time = true;
    loop {
        match waitid(
            Id::Pid(Pid::from_raw(pid)),
            WaitPidFlag::WEXITED | WaitPidFlag::WNOWAIT | WaitPidFlag::WNOHANG,
        ) {
            Ok(WaitStatus::StillAlive) => {}
            // Exited and not reaped: the group's ID is still ours.
            Ok(_) => break,
            // Not waitable: nothing may be signalled by its ID.
            Err(_) => {
                guard.armed = false;
                return Err(StartupError::PiVersionFailed);
            }
        }
        if Instant::now() >= deadline {
            in_time = false;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // The leader is unreaped, so its ID names our group: anything it left
    // is killed, then it is reaped.
    let _ = killpg(Pid::from_raw(pid), Signal::SIGKILL);
    // Reaping may free the ID: nothing signals it from here.
    guard.armed = false;
    let status = child.wait().await.ok();
    // Something outside the group may still hold stdout: the guard stops
    // the reader.
    let out = match tokio::time::timeout(Duration::from_secs(1), reader).await {
        Ok(Ok(b)) => b,
        _ => Vec::new(),
    };
    drop(guard);
    if !in_time || !status.is_some_and(|s| s.success()) {
        return Err(StartupError::PiVersionFailed);
    }
    let v = String::from_utf8(out).map_err(|_| StartupError::PiVersionFailed)?;
    let v = v.trim();
    if !pi_version_supported(v) {
        return Err(StartupError::PiVersionUnsupported);
    }
    Ok(v.to_owned())
}

/// Step 6's rule: `auth.json` holds no credential when it is absent or is a
/// JSON object with no keys (what Pi writes, `{}`). Anything else (another
/// file type, unreadable, not JSON, not an object, any key) counts as a
/// credential.
pub fn auth_holds_credential(agent: &Path) -> bool {
    let p = agent.join("auth.json");
    match std::fs::symlink_metadata(&p) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Ok(m) if m.is_file() && m.len() <= 64 * 1024 => match std::fs::read(&p) {
            Ok(b) => !matches!(
                serde_json::from_slice::<Value>(&b),
                Ok(Value::Object(o)) if o.is_empty()
            ),
            Err(_) => true,
        },
        _ => true,
    }
}

/// What a successful startup established.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Started {
    /// The Pi version step 1 read.
    pub version: String,
    /// The extension's handshake, in assistant mode.
    pub handshake: Option<Handshake>,
}

enum Wait {
    Deadline,
    Closed(Closed),
    Dropped,
}

/// Waits for `rx` until `deadline`, ending early if Pi's output ends. What
/// the reader has passed on is looked at before `rx`, so an end it has
/// already seen wins over a response that came before it (review P48-C2).
/// Pi emits no session events before the first prompt; anything else that
/// arrives meanwhile is dropped (dialogs are already cancelled).
async fn until<T>(
    inbound: &mut mpsc::UnboundedReceiver<Inbound>,
    deadline: Instant,
    rx: oneshot::Receiver<T>,
) -> Result<T, Wait> {
    tokio::pin!(rx);
    loop {
        tokio::select! {
            biased;
            _ = tokio::time::sleep_until(deadline) => return Err(Wait::Deadline),
            m = inbound.recv() => match m {
                Some(Inbound::Closed(c)) => return Err(Wait::Closed(c)),
                None => return Err(Wait::Closed(Closed::Exited)),
                Some(_) => {}
            },
            r = &mut rx => return r.map_err(|_| Wait::Dropped),
        }
    }
}

/// Why Pi's output ended, if it does by `deadline` (a command that could
/// not be written or answered usually means it has); `StateFailed`
/// otherwise.
async fn why_ended(
    inbound: &mut mpsc::UnboundedReceiver<Inbound>,
    deadline: Instant,
) -> StartupError {
    let (_held, never) = oneshot::channel::<()>();
    match until(inbound, deadline, never).await {
        Err(Wait::Closed(c)) => StartupError::Closed(c),
        _ => StartupError::StateFailed,
    }
}

/// A launch's tool socket: the assistant's tools, or the update mode's.
pub enum ToolSocket {
    Assistant(ToolServer),
    Update(UpdateToolServer),
}

impl ToolSocket {
    fn mode(&self) -> LaunchMode {
        match self {
            ToolSocket::Assistant(_) => LaunchMode::Assistant,
            ToolSocket::Update(_) => LaunchMode::Update,
        }
    }

    pub fn socket_path(&self) -> &Path {
        match self {
            ToolSocket::Assistant(t) => t.socket_path(),
            ToolSocket::Update(t) => t.socket_path(),
        }
    }

    pub fn take_handshake(&mut self) -> Option<oneshot::Receiver<Handshake>> {
        match self {
            ToolSocket::Assistant(t) => t.take_handshake(),
            ToolSocket::Update(t) => t.take_handshake(),
        }
    }

    fn retire(&self) {
        match self {
            ToolSocket::Assistant(t) => t.retire(),
            ToolSocket::Update(t) => t.retire(),
        }
    }

    async fn shutdown(self) {
        match self {
            ToolSocket::Assistant(t) => t.shutdown().await,
            ToolSocket::Update(t) => t.shutdown().await,
        }
    }
}

/// The tools a mode's extension must report as active (step 4), sorted:
/// none for the connection test.
pub fn expected_tools(mode: LaunchMode) -> Vec<String> {
    let mut v: Vec<String> = match mode {
        LaunchMode::Assistant => TOOLS.iter().map(|t| (*t).to_owned()).collect(),
        LaunchMode::Update => UPDATE_TOOLS.iter().map(|t| (*t).to_owned()).collect(),
        LaunchMode::ConnTest => Vec::new(),
    };
    v.sort();
    v
}

/// Steps 3 to 6 against a spawned child. On error the caller tears the
/// launch down ([`launch`] does).
pub async fn startup(
    client: &RpcClient,
    inbound: &mut mpsc::UnboundedReceiver<Inbound>,
    dir: &LaunchDir,
    tools: Option<&mut ToolSocket>,
    opts: &StartupOptions,
) -> Result<Option<Handshake>, StartupError> {
    let handshake = match (dir.mode(), tools) {
        (mode, Some(t)) if mode.has_tools() && t.mode() == mode => {
            let rx = t.take_handshake().ok_or(StartupError::NoHandshake)?;
            let h = until(inbound, Instant::now() + opts.handshake_timeout, rx)
                .await
                .map_err(|w| match w {
                    Wait::Closed(c) => StartupError::Closed(c),
                    Wait::Deadline | Wait::Dropped => StartupError::NoHandshake,
                })?;
            // Step 4: exactly the mode's set, each once.
            let mut got = h.active_tools.clone();
            got.sort();
            if got != expected_tools(mode) {
                return Err(StartupError::UnexpectedTools);
            }
            Some(h)
        }
        // No handshake is expected, and none is waited for.
        (LaunchMode::ConnTest, None) => None,
        _ => return Err(StartupError::Launch(LaunchError::Mismatch)),
    };
    // Step 5.
    let deadline = Instant::now() + client.options().response_timeout;
    let waited = match client.send(Outgoing::GetState).await {
        Ok(Some(rx)) => until(inbound, deadline, rx).await,
        // Not written: Pi may already have exited.
        _ => Err(Wait::Dropped),
    };
    let r = match waited {
        Ok(r) => r,
        Err(Wait::Closed(c)) => return Err(StartupError::Closed(c)),
        Err(Wait::Deadline) => return Err(StartupError::Timeout),
        Err(Wait::Dropped) => return Err(why_ended(inbound, deadline).await),
    };
    if !r.success {
        return Err(StartupError::StateFailed);
    }
    let model = &r.data["model"];
    if model["provider"].as_str() != Some(dir.pi_provider())
        || model["id"].as_str() != Some(dir.model())
    {
        return Err(StartupError::StateMismatch);
    }
    // Step 6, once the contract has completed.
    if auth_holds_credential(&dir.agent()) {
        return Err(StartupError::AuthCredential);
    }
    // An end the reader has already seen (a bad record after the response,
    // say) outranks success (review P48-C2).
    while let Ok(m) = inbound.try_recv() {
        if let Inbound::Closed(c) = m {
            return Err(StartupError::Closed(c));
        }
    }
    Ok(handshake)
}

/// Everything a launch needs.
pub struct LaunchRequest<'a> {
    pub mode: LaunchMode,
    pub rev: &'a ConfigRevision,
    pub catalog: &'a Catalog,
    pub paths: &'a LaunchPaths,
    /// The revision's key.
    pub key: &'a ApiKey,
    /// The tools' dependencies, in assistant mode only: the owner's check
    /// flag and the process's re-check budget, shared.
    pub tools: Option<ToolDeps>,
    /// In the update mode only: where the update tools' calls go (the
    /// item's driver, [`crate::update_driver::PiDriver`]).
    pub update: Option<UpdateLink>,
    pub redactor: Arc<Redactor>,
    pub rpc: RpcOptions,
    pub startup: StartupOptions,
}

/// What is torn down after the child: the tool server and the launch
/// directory.
pub struct Cleanup {
    tools: Option<ToolSocket>,
    dir: LaunchDir,
}

impl Cleanup {
    /// Before the child is stopped: the token stops working.
    pub(crate) fn retire(&self) {
        if let Some(t) = &self.tools {
            t.retire();
        }
    }

    /// After the child is reaped and its output drained: the re-checks this
    /// launch started are waited for, the socket and the directory removed.
    pub(crate) async fn finish(self) {
        if let Some(t) = self.tools {
            t.shutdown().await;
        }
        if !self.dir.remove() {
            tracing::warn!(
                launch_id = self.dir.launch_id(),
                "launch directory not removed; it is removed at the next start"
            );
        }
    }

    pub fn dir(&self) -> &LaunchDir {
        &self.dir
    }
}

/// A started launch. [`Launch::shutdown`], or the session it is handed to
/// ([`crate::session::Session::start_launch`]), tears it down.
///
/// Its parts stay together: the client is not handed out without the
/// cleanup that must follow it.
pub struct Launch {
    pub(crate) client: RpcClient,
    pub(crate) inbound: mpsc::UnboundedReceiver<Inbound>,
    pub started: Started,
    pub(crate) cleanup: Cleanup,
}

impl Launch {
    pub fn dir(&self) -> &LaunchDir {
        &self.cleanup.dir
    }

    pub fn client(&self) -> &RpcClient {
        &self.client
    }

    /// Tears the launch down (the module's sequence). Returns the child's
    /// exit status.
    pub async fn shutdown(mut self) -> Option<ExitStatus> {
        self.cleanup.retire();
        let status = self.client.shutdown().await;
        self.cleanup.finish().await;
        status
    }
}

/// Runs the startup contract for `req.mode` (DESIGN 7.3). On failure
/// everything started is torn down before the error is returned.
pub async fn launch(req: LaunchRequest<'_>) -> Result<Launch, StartupError> {
    // Step 0.
    let provider = preflight(req.catalog, &req.rev.provider_id)?;
    if (req.mode == LaunchMode::Assistant) != req.tools.is_some()
        || (req.mode == LaunchMode::Update) != req.update.is_some()
    {
        return Err(LaunchError::Mismatch.into());
    }
    let dir = prepare_launch(req.rev, req.mode, req.paths, req.catalog)?;
    // Step 1.
    let version = match pi_version(&dir, req.startup.version_timeout).await {
        Ok(v) if v == req.catalog.pi_version => v,
        Ok(_) => {
            dir.remove();
            return Err(StartupError::PiVersionUnsupported);
        }
        Err(e) => {
            dir.remove();
            return Err(e);
        }
    };
    let bound: Option<std::io::Result<(ToolSocket, ToolToken)>> = match (req.tools, req.update) {
        (Some(deps), _) => Some(
            ToolServer::bind(dir.run_dir(), dir.launch_id(), deps)
                .map(|(s, t)| (ToolSocket::Assistant(s), t)),
        ),
        (None, Some(link)) => Some(
            UpdateToolServer::bind(dir.run_dir(), dir.launch_id(), link, req.redactor.clone())
                .map(|(s, t)| (ToolSocket::Update(s), t)),
        ),
        (None, None) => None,
    };
    let (server, token) = match bound {
        Some(Ok((s, t))) => (Some(s), Some(t)),
        Some(Err(_)) => {
            dir.remove();
            return Err(StartupError::ToolSocket);
        }
        None => (None, None),
    };
    let built = build_command(
        &dir,
        provider,
        req.key,
        server
            .as_ref()
            .zip(token.as_ref())
            .map(|(s, t)| (s.socket_path(), t)),
    );
    drop(token);
    let mut cleanup = Cleanup { tools: server, dir };
    let cmd = match built {
        Ok(c) => c,
        Err(e) => {
            cleanup.finish().await;
            return Err(e.into());
        }
    };
    // Step 2: the reader starts before anything is written.
    let (mut client, mut inbound) = match RpcClient::spawn(cmd, req.redactor, req.rpc) {
        Ok(x) => x,
        Err(_) => {
            cleanup.finish().await;
            return Err(StartupError::Spawn);
        }
    };
    match startup(
        &client,
        &mut inbound,
        &cleanup.dir,
        cleanup.tools.as_mut(),
        &req.startup,
    )
    .await
    {
        Ok(handshake) => Ok(Launch {
            client,
            inbound,
            started: Started { version, handshake },
            cleanup,
        }),
        Err(e) => {
            cleanup.retire();
            client.kill();
            client.shutdown().await;
            cleanup.finish().await;
            Err(e)
        }
    }
}
