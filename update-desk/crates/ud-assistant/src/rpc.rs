//! The Pi RPC client (DESIGN 7.5): one child speaking JSONL on stdin and
//! stdout. The reader runs before anything is written; commands are
//! correlated by a unique `id`; stderr is a bounded, redacted diagnostic
//! log and never protocol.
//!
//! The client can write exactly the records of [`Outgoing`]: five commands
//! and the cancellation of a dialog the child asked for. Dialog requests
//! are cancelled by the reader as they arrive and never reach the owner as
//! questions.

use std::collections::{HashMap, HashSet};
use std::process::{ExitStatus, Stdio};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nix::sys::signal::{Signal, killpg};
use nix::sys::wait::{Id, WaitPidFlag, WaitStatus, waitid};
use nix::unistd::Pid;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot};
use ud_core::redact::{Redactor, StreamRedactor};

use crate::jsonl::{JsonlError, JsonlReader, MAX_RECORD};

/// Deadlines and bounds; [`Default`] is DESIGN 7.5's. Tests shorten them.
#[derive(Debug, Clone)]
pub struct RpcOptions {
    /// How long a command waits for its response.
    pub response_timeout: Duration,
    /// How long Stop waits for `agent_settled` after `abort`.
    pub stop_timeout: Duration,
    /// How long one record may take to write.
    pub write_deadline: Duration,
    /// After stdin is closed, how long before SIGTERM.
    pub term_after: Duration,
    /// After SIGTERM, how long before SIGKILL.
    pub kill_after: Duration,
    pub max_record: usize,
    /// Stderr kept per launch; the rest is dropped and counted.
    pub stderr_cap: usize,
}

impl Default for RpcOptions {
    fn default() -> RpcOptions {
        RpcOptions {
            response_timeout: Duration::from_secs(15),
            stop_timeout: Duration::from_secs(15),
            write_deadline: Duration::from_secs(15),
            term_after: Duration::from_secs(5),
            kill_after: Duration::from_secs(5),
            max_record: MAX_RECORD,
            stderr_cap: 256 * 1024,
        }
    }
}

/// A dialog `extension_ui_request` received and not yet answered. It is
/// the only way to build [`Outgoing::UiCancel`], and only the reader makes
/// one.
#[derive(Debug, PartialEq, Eq)]
pub struct DialogToken {
    id: String,
}

impl DialogToken {
    pub fn id(&self) -> &str {
        &self.id
    }
}

/// Everything the client can write (DESIGN 7.5). There is no variant for
/// `steer`, `follow_up`, `clear_queue`, `bash`, `set_model` or any other
/// record.
#[derive(Debug)]
pub enum Outgoing {
    /// A prompt, never with `streamingBehavior`.
    Prompt {
        message: String,
    },
    Abort,
    GetState,
    GetAvailableModels,
    GetSessionStats,
    /// `{"type":"extension_ui_response","id":…,"cancelled":true}`.
    UiCancel(DialogToken),
}

impl Outgoing {
    /// The command name, or `None` for the dialog cancellation, which gets
    /// no response.
    pub fn command(&self) -> Option<&'static str> {
        Some(match self {
            Outgoing::Prompt { .. } => "prompt",
            Outgoing::Abort => "abort",
            Outgoing::GetState => "get_state",
            Outgoing::GetAvailableModels => "get_available_models",
            Outgoing::GetSessionStats => "get_session_stats",
            Outgoing::UiCancel(_) => return None,
        })
    }

    /// The record as written; `id` correlates a command's response.
    fn record(&self, id: &str) -> Value {
        match self {
            Outgoing::Prompt { message } => {
                json!({ "id": id, "type": "prompt", "message": message })
            }
            Outgoing::UiCancel(t) => {
                json!({ "type": "extension_ui_response", "id": t.id, "cancelled": true })
            }
            other => json!({ "id": id, "type": other.command().expect("a command") }),
        }
    }
}

/// A command's response.
#[derive(Debug, Clone, PartialEq)]
pub struct Response {
    pub command: String,
    pub success: bool,
    pub data: Value,
    pub error: Option<String>,
}

/// Why the child's output ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Closed {
    /// Stdout ended (the child exited or closed it).
    Exited,
    /// A record over the limit; the child was killed.
    RecordTooLarge,
    /// A record that is not a JSON object; the child was killed.
    NotJson,
    /// Stdout could not be read; the child was killed.
    Io,
    /// More dialog requests than [`MAX_QUEUED_CANCELS`] waited for their
    /// cancellation to be written; the child was killed.
    DialogFlood,
}

impl Closed {
    /// The class shown to the owner and logged; never the child's output.
    pub fn class(&self) -> &'static str {
        match self {
            Closed::Exited => "pi_exited",
            Closed::RecordTooLarge => "protocol_record_too_large",
            Closed::NotJson => "protocol_not_json",
            Closed::Io => "protocol_read_failed",
            Closed::DialogFlood => "protocol_dialog_flood",
        }
    }
}

/// What the reader passes on, in order.
#[derive(Debug, Clone, PartialEq)]
pub enum Inbound {
    /// A session event (anything but a response or an extension UI
    /// request), as received.
    Event(Value),
    /// A response whose command is no longer waited for (a late `abort`
    /// response, say), by its id. Discarded by the session.
    Unclaimed { id: String },
    /// A dialog request, already cancelled.
    DialogCancelled { method: String },
    /// The output ended; nothing follows.
    Closed(Closed),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RpcError {
    #[error("Pi could not be started")]
    Spawn,
    #[error("Pi is not running")]
    Gone,
    /// The record was not written: its deadline passed before any of it
    /// was.
    #[error("writing to Pi timed out")]
    WriteTimeout,
    /// The deadline passed while the record was being written. Pi was
    /// killed before stdin closed, but whether it acted on the record is
    /// not claimed (review P43-C2).
    #[error("writing to Pi was interrupted; Pi was stopped")]
    Interrupted,
    #[error("Pi did not answer in time")]
    Timeout,
}

/// The bounded, redacted stderr of one launch.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StderrLog {
    /// At most the cap, in bytes, cut at a character boundary.
    pub text: String,
    /// Bytes of redacted text dropped over the cap.
    pub dropped: u64,
    /// Stderr was read to its end. False if shutdown had to stop reading
    /// (something outside the group still held it open).
    pub complete: bool,
}

/// The leader, seen without reaping it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Exit {
    Running,
    /// Exited and not reaped: its ID still names our group.
    Unreaped,
    /// Not waitable; nothing may be signalled by its ID.
    Unknown,
}

/// Dialog cancellations that may wait for stdin before the child is
/// treated as flooding. Pi waits for each dialog's answer, so a well-behaved
/// child has very few outstanding.
pub const MAX_QUEUED_CANCELS: usize = 64;

type Pending = Arc<Mutex<HashMap<String, oneshot::Sender<Response>>>>;

struct Write {
    line: Vec<u8>,
    /// Writing starts by then, or not at all (review P42-C2).
    deadline: tokio::time::Instant,
    /// [`QUEUED`], [`WRITING`] or [`CANCELLED`]: the writer and the caller
    /// settle who decides under a compare-and-swap (review P43-C4).
    state: Arc<AtomicU8>,
    done: oneshot::Sender<Result<(), RpcError>>,
}

const QUEUED: u8 = 0;
const WRITING: u8 = 1;
const CANCELLED: u8 = 2;

fn claim(state: &AtomicU8, to: u8) -> bool {
    state
        .compare_exchange(QUEUED, to, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
}

/// A response correlation entry that is removed when dropped unless
/// disarmed (`id` taken).
struct Correlation<'a> {
    pending: &'a Pending,
    id: Option<String>,
}

impl Drop for Correlation<'_> {
    fn drop(&mut self) {
        if let Some(id) = self.id.take() {
            lock(self.pending).remove(&id);
        }
    }
}

/// Cancels a queued record if its caller goes away before the verdict.
struct Ticket(Arc<AtomicU8>);

impl Drop for Ticket {
    fn drop(&mut self) {
        claim(&self.0, CANCELLED);
    }
}

/// Queues `line` and waits for the writer's verdict, but never past
/// `deadline` for a record that has not started: that one is cancelled
/// and is never written (review P43-C4). One being written is finished or
/// cut off by the writer at the same deadline.
async fn submit(
    writes: &mpsc::Sender<Write>,
    line: Vec<u8>,
    deadline: tokio::time::Instant,
) -> Result<(), RpcError> {
    let state = Arc::new(AtomicU8::new(QUEUED));
    let _ticket = Ticket(state.clone());
    let (done, mut verdict) = oneshot::channel();
    tokio::time::timeout_at(
        deadline,
        writes.send(Write {
            line,
            deadline,
            state: state.clone(),
            done,
        }),
    )
    .await
    .map_err(|_| RpcError::WriteTimeout)?
    .map_err(|_| RpcError::Gone)?;
    match tokio::time::timeout_at(deadline, &mut verdict).await {
        Ok(r) => r.map_err(|_| RpcError::Gone)?,
        Err(_) if claim(&state, CANCELLED) => Err(RpcError::WriteTimeout),
        Err(_) => verdict.await.map_err(|_| RpcError::Gone)?,
    }
}

/// The only way to signal the child's process group (review P42-C3). Once
/// the leader is reaped the ID may name someone else, so the handle is
/// retired first, under the same lock every signal takes.
#[derive(Clone)]
struct Group(Arc<Mutex<Option<i32>>>);

impl Group {
    /// Signals the group unless retired; true if it did.
    fn signal(&self, sig: Signal) -> bool {
        let g = lock(&self.0);
        match *g {
            Some(pid) => {
                // The group may already be empty.
                let _ = killpg(Pid::from_raw(pid), sig);
                true
            }
            None => false,
        }
    }

    fn retire(&self) {
        *lock(&self.0) = None;
    }

    /// Kills the group and retires the ID in one step, so no later signal
    /// can reach it (review P43-C3).
    fn kill_and_retire(&self) {
        let mut g = lock(&self.0);
        if let Some(pid) = g.take() {
            let _ = killpg(Pid::from_raw(pid), Signal::SIGKILL);
        }
    }
}

/// A running Pi child.
pub struct RpcClient {
    opts: RpcOptions,
    child: Child,
    pid: Option<i32>,
    writes: Option<mpsc::Sender<Write>>,
    cancels: Option<mpsc::Sender<Cancel>>,
    pending: Pending,
    next_id: AtomicU64,
    stderr: Arc<Mutex<StderrLog>>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
    stderr_task: Option<tokio::task::JoinHandle<()>>,
    group: Group,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

const DIALOG_METHODS: [&str; 4] = ["select", "confirm", "input", "editor"];

impl RpcClient {
    /// Starts `cmd` in its own process group with piped stdio, and the
    /// reader before anything is written (DESIGN 7.5). Everything the child
    /// prints on stdout arrives on the returned receiver, in order; it is
    /// unbounded so the reader never waits for a consumer.
    pub fn spawn(
        mut cmd: Command,
        redactor: Arc<Redactor>,
        opts: RpcOptions,
    ) -> Result<(RpcClient, mpsc::UnboundedReceiver<Inbound>), RpcError> {
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // No `kill_on_drop`, even if the caller asked for it: it signals
            // the direct PID even when the child is no longer ours; `Drop`
            // signals through `Group` (review P43-C3).
            .kill_on_drop(false)
            .process_group(0);
        let mut child = cmd.spawn().map_err(|_| RpcError::Spawn)?;
        let pid = child.id().and_then(|p| i32::try_from(p).ok());
        let stdout = child.stdout.take().ok_or(RpcError::Spawn)?;
        let stderr = child.stderr.take().ok_or(RpcError::Spawn)?;
        let stdin = child.stdin.take().ok_or(RpcError::Spawn)?;
        let pending: Pending = Arc::default();
        let (in_tx, in_rx) = mpsc::unbounded_channel();
        let (w_tx, w_rx) = mpsc::channel::<Write>(16);
        let (c_tx, c_rx) = mpsc::channel::<Cancel>(MAX_QUEUED_CANCELS);
        let log = Arc::new(Mutex::new(StderrLog::default()));
        let group = Group(Arc::new(Mutex::new(pid)));
        let tasks = vec![
            tokio::spawn(read_stdout(
                JsonlReader::with_limit(stdout, opts.max_record),
                pending.clone(),
                in_tx,
                // Weak, so dropping the client's senders still closes stdin.
                c_tx.downgrade(),
                group.clone(),
                opts.write_deadline,
            )),
            tokio::spawn(write_stdin(stdin, w_rx, c_rx, group.clone())),
        ];
        let stderr_task = tokio::spawn(read_stderr(stderr, redactor, log.clone(), opts.stderr_cap));
        Ok((
            RpcClient {
                opts,
                child,
                pid,
                writes: Some(w_tx),
                cancels: Some(c_tx),
                pending,
                next_id: AtomicU64::new(1),
                stderr: log,
                tasks,
                stderr_task: Some(stderr_task),
                group,
            },
            in_rx,
        ))
    }

    pub fn options(&self) -> &RpcOptions {
        &self.opts
    }

    /// Writes `out`. For a command, its response arrives on the returned
    /// receiver; it is registered before the record is written, so a fast
    /// response is never missed.
    pub async fn send(
        &self,
        out: Outgoing,
    ) -> Result<Option<oneshot::Receiver<Response>>, RpcError> {
        let writes = self.writes.as_ref().ok_or(RpcError::Gone)?;
        let id = format!("ud-{}", self.next_id.fetch_add(1, Ordering::Relaxed));
        // Removed again unless the record is written, however this future
        // ends: on error, or dropped by its caller (review P44-C2).
        let mut correlation = Correlation {
            pending: &self.pending,
            id: None,
        };
        let rx = out.command().map(|_| {
            let (tx, rx) = oneshot::channel();
            lock(&self.pending).insert(id.clone(), tx);
            correlation.id = Some(id.clone());
            rx
        });
        let mut line = serde_json::to_vec(&out.record(&id)).expect("serializable");
        line.push(b'\n');
        // One absolute deadline for queueing and starting the write.
        let deadline = tokio::time::Instant::now() + self.opts.write_deadline;
        submit(writes, line, deadline).await?;
        // Written: the response, when it comes, removes the entry.
        correlation.id = None;
        Ok(rx)
    }

    /// Sends a command and waits for its response within the response
    /// timeout.
    pub async fn call(&self, out: Outgoing) -> Result<Response, RpcError> {
        let rx = self.send(out).await?.ok_or(RpcError::Gone)?;
        match tokio::time::timeout(self.opts.response_timeout, rx).await {
            Ok(Ok(r)) => Ok(r),
            Ok(Err(_)) => Err(RpcError::Gone),
            Err(_) => Err(RpcError::Timeout),
        }
    }

    /// The redacted stderr so far. After `shutdown` it is final; `complete`
    /// says whether stderr was read to its end.
    pub fn stderr(&self) -> StderrLog {
        lock(&self.stderr).clone()
    }

    /// How many command responses are awaited (diagnostics).
    pub fn pending_responses(&self) -> usize {
        lock(&self.pending).len()
    }

    /// Kills the child's process group at once. False once shutdown has
    /// retired the group's ID, when nothing is signalled.
    pub fn kill(&self) -> bool {
        self.group.signal(Signal::SIGKILL)
    }

    /// Waits up to `d` for the leader to exit, without reaping it, so its
    /// ID still names our group (review P41-C5).
    async fn exited_within(&self, d: Duration) -> Exit {
        let Some(pid) = self.pid else {
            return Exit::Unknown;
        };
        let deadline = tokio::time::Instant::now() + d;
        loop {
            match waitid(
                Id::Pid(Pid::from_raw(pid)),
                WaitPidFlag::WEXITED | WaitPidFlag::WNOWAIT | WaitPidFlag::WNOHANG,
            ) {
                Ok(WaitStatus::StillAlive) => {}
                Ok(_) => return Exit::Unreaped,
                // Not waitable: the ID may no longer be ours.
                Err(_) => return Exit::Unknown,
            }
            if tokio::time::Instant::now() >= deadline {
                return Exit::Running;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// The shutdown ladder (DESIGN 7.6): close stdin; after `term_after`
    /// SIGTERM; after `kill_after` more SIGKILL. Then, while the exited
    /// leader is not yet reaped and so still reserves the group's ID, the
    /// rest of the group is killed; only then is the leader reaped (reviews
    /// P40-C5, P41-C5). Stderr is drained before returning. Returns the
    /// direct child's exit status.
    pub async fn shutdown(&mut self) -> Option<ExitStatus> {
        // Dropping the last senders ends the writer, which closes stdin.
        self.writes = None;
        self.cancels = None;
        let mut e = self.exited_within(self.opts.term_after).await;
        if e == Exit::Running {
            self.group.signal(Signal::SIGTERM);
            e = self.exited_within(self.opts.kill_after).await;
        }
        if e == Exit::Running {
            self.group.signal(Signal::SIGKILL);
            e = self.exited_within(Duration::from_secs(3600)).await;
        }
        if e == Exit::Unreaped {
            self.group.signal(Signal::SIGKILL);
        }
        // From here the ID may stop being ours: no path signals it again
        // (review P42-C3).
        self.group.retire();
        let status = self.child.wait().await.ok();
        // The group is gone, so stderr reaches its end (review P41-C4). A
        // reader still held open by something outside the group is
        // stopped, and the log says it is incomplete (review P42-C5).
        if let Some(mut t) = self.stderr_task.take()
            && tokio::time::timeout(self.opts.kill_after, &mut t)
                .await
                .is_err()
        {
            t.abort();
            let _ = t.await;
        }
        status
    }
}

impl Drop for RpcClient {
    fn drop(&mut self) {
        for t in &self.tasks {
            t.abort();
        }
        if let Some(t) = &self.stderr_task {
            t.abort();
        }
        // The whole group, leader included, unless shutdown retired the ID
        // (reviews P40-C5, P42-C3). Unreaped, the leader keeps it reserved;
        // retiring it in the same step means a reader still finishing its
        // poll cannot signal it after the child is reaped (review P43-C3).
        self.group.kill_and_retire();
    }
}

async fn read_stdout<R: tokio::io::AsyncRead + Unpin>(
    mut reader: JsonlReader<R>,
    pending: Pending,
    out: mpsc::UnboundedSender<Inbound>,
    cancels: mpsc::WeakSender<Cancel>,
    group: Group,
    write_deadline: Duration,
) {
    let mut answered: HashSet<String> = HashSet::new();
    let closed = loop {
        let rec = match reader.next_record().await {
            Ok(Some(r)) => r,
            Ok(None) => break Closed::Exited,
            Err(JsonlError::TooLarge) => break Closed::RecordTooLarge,
            Err(JsonlError::Io) => break Closed::Io,
        };
        let Ok(Value::Object(v)) = serde_json::from_slice::<Value>(&rec) else {
            break Closed::NotJson;
        };
        let v = Value::Object(v);
        match v.get("type").and_then(Value::as_str) {
            Some("response") => {
                let Some(id) = v.get("id").and_then(Value::as_str) else {
                    // A parse error answers no command of ours.
                    continue;
                };
                let r = Response {
                    command: v
                        .get("command")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    success: v.get("success").and_then(Value::as_bool) == Some(true),
                    data: v.get("data").cloned().unwrap_or(Value::Null),
                    error: v.get("error").and_then(Value::as_str).map(str::to_owned),
                };
                let waiter = lock(&pending).remove(id);
                match waiter.map(|w| w.send(r)) {
                    Some(Ok(())) => {}
                    _ => {
                        let _ = out.send(Inbound::Unclaimed { id: id.to_owned() });
                    }
                }
            }
            Some("extension_ui_request") => {
                let method = v
                    .get("method")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let id = v.get("id").and_then(Value::as_str).map(str::to_owned);
                // Dialogs are cancelled once; fire-and-forget methods get
                // no answer (DESIGN 7.6).
                if let Some(id) = id
                    && DIALOG_METHODS.contains(&method.as_str())
                    && answered.insert(id.clone())
                {
                    let mut line =
                        serde_json::to_vec(&Outgoing::UiCancel(DialogToken { id }).record(""))
                            .expect("serializable");
                    line.push(b'\n');
                    // Never waits: stdout is read continuously even while
                    // stdin is stalled (review P40-C2). The writer is gone
                    // once stdin is being closed.
                    let until = tokio::time::Instant::now() + write_deadline;
                    if let Some(c) = cancels.upgrade()
                        && let Err(mpsc::error::TrySendError::Full(_)) = c.try_send((line, until))
                    {
                        break Closed::DialogFlood;
                    }
                    tracing::info!(method = method.as_str(), "extension dialog cancelled");
                    let _ = out.send(Inbound::DialogCancelled { method });
                }
            }
            _ => {
                let _ = out.send(Inbound::Event(v));
            }
        }
    };
    if closed != Closed::Exited {
        group.signal(Signal::SIGKILL);
    }
    // Waiting commands learn the child is gone.
    lock(&pending).clear();
    let _ = out.send(Inbound::Closed(closed));
}

/// A dialog cancellation and the time by which it must start being
/// written.
type Cancel = (Vec<u8>, tokio::time::Instant);

/// How a write ended short.
enum Fail {
    /// Nothing was written: the stream is intact.
    NotStarted,
    /// Part was written: the stream is cut mid-record.
    Interrupted,
    Gone,
}

async fn write_all_counting<W: tokio::io::AsyncWrite + Unpin>(
    stdin: &mut W,
    line: &[u8],
    written: &mut usize,
) -> std::io::Result<()> {
    while *written < line.len() {
        let n = stdin.write(&line[*written..]).await?;
        if n == 0 {
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        *written += n;
    }
    stdin.flush().await
}

/// Writes `line` by `until`, knowing whether any of it went out.
async fn write_line<W: tokio::io::AsyncWrite + Unpin>(
    stdin: &mut W,
    line: &[u8],
    until: tokio::time::Instant,
) -> Result<(), Fail> {
    let mut written = 0usize;
    let r = tokio::time::timeout_at(until, write_all_counting(stdin, line, &mut written)).await;
    match r {
        Ok(Ok(())) => Ok(()),
        Ok(Err(_)) => Err(Fail::Gone),
        Err(_) if written == 0 => Err(Fail::NotStarted),
        Err(_) => Err(Fail::Interrupted),
    }
}

/// Cancellations written in a row before a waiting command goes first.
const CANCEL_STREAK: u32 = 4;

/// Writes commands and dialog cancellations one record at a time, until
/// the client's senders are gone; then stdin closes. Cancellations go
/// first, but a waiting command is written after at most
/// [`CANCEL_STREAK`] of them, so a child that keeps asking cannot starve
/// commands such as `abort` (review P41-C3).
///
/// A record whose deadline passes before it starts is dropped and its
/// caller told it was not written. One cut off mid-record kills the child
/// before stdin closes, so the child never reads it to an end (an EOF could
/// otherwise complete it); its caller hears `Interrupted` (review P43-C2).
/// A cancellation that cannot even start by its deadline means stdin has
/// been stuck that long: the child is killed too.
async fn write_stdin<W: tokio::io::AsyncWrite + Unpin>(
    mut stdin: W,
    mut rx: mpsc::Receiver<Write>,
    mut cancels: mpsc::Receiver<Cancel>,
    group: Group,
) {
    let mut streak = 0u32;
    loop {
        let w = if streak >= CANCEL_STREAK {
            rx.try_recv().ok()
        } else {
            None
        };
        let w = match w {
            Some(w) => Some(w),
            None => tokio::select! {
                biased;
                c = cancels.recv() => {
                    let Some((line, until)) = c else { break };
                    if tokio::time::Instant::now() >= until
                        || write_line(&mut stdin, &line, until).await.is_err()
                    {
                        group.signal(Signal::SIGKILL);
                        break;
                    }
                    streak += 1;
                    None
                }
                w = rx.recv() => {
                    let Some(w) = w else { break };
                    Some(w)
                }
            },
        };
        if let Some(w) = w {
            streak = 0;
            // Past its deadline, or given up by its caller: never written
            // (reviews P42-C2, P43-C4).
            if tokio::time::Instant::now() >= w.deadline || !claim(&w.state, WRITING) {
                let _ = w.done.send(Err(RpcError::WriteTimeout));
                continue;
            }
            match write_line(&mut stdin, &w.line, w.deadline).await {
                Ok(()) => {
                    let _ = w.done.send(Ok(()));
                }
                Err(Fail::NotStarted) => {
                    let _ = w.done.send(Err(RpcError::WriteTimeout));
                }
                Err(Fail::Interrupted) => {
                    // Killed before stdin closes (review P43-C2).
                    group.signal(Signal::SIGKILL);
                    let _ = w.done.send(Err(RpcError::Interrupted));
                    break;
                }
                Err(Fail::Gone) => {
                    let _ = w.done.send(Err(RpcError::Gone));
                    break;
                }
            }
        }
    }
    // Dropping stdin closes it.
}

/// Decodes what can be decoded of `carry`: invalid bytes become U+FFFD,
/// and an incomplete character at the end is kept for the next read, so a
/// key split across reads after an invalid byte stays whole (review
/// P41-C2).
fn decode(carry: &mut Vec<u8>) -> String {
    let mut out = String::new();
    loop {
        match std::str::from_utf8(carry) {
            Ok(t) => {
                out.push_str(t);
                carry.clear();
                return out;
            }
            Err(e) => {
                let valid = e.valid_up_to();
                out.push_str(std::str::from_utf8(&carry[..valid]).expect("valid prefix"));
                match e.error_len() {
                    Some(n) => {
                        out.push('\u{fffd}');
                        carry.drain(..valid + n);
                    }
                    None => {
                        carry.drain(..valid);
                        return out;
                    }
                }
            }
        }
    }
}

async fn read_stderr<R: tokio::io::AsyncRead + Unpin>(
    mut stderr: R,
    redactor: Arc<Redactor>,
    log: Arc<Mutex<StderrLog>>,
    cap: usize,
) {
    // Everything passes through the redactor, so a key across the cap is
    // still recognized; the cap applies to the redacted text kept (review
    // P40-C1, C7).
    let mut stream = StreamRedactor::new(redactor);
    let mut chunk = [0u8; 8192];
    // Bytes of a UTF-8 character split across reads.
    let mut carry: Vec<u8> = Vec::new();
    let append = |text: String| {
        if text.is_empty() {
            return;
        }
        let mut l = lock(&log);
        let mut room = cap.saturating_sub(l.text.len()).min(text.len());
        while !text.is_char_boundary(room) {
            room -= 1;
        }
        l.text.push_str(&text[..room]);
        l.dropped += (text.len() - room) as u64;
    };
    loop {
        let n = match stderr.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        carry.extend_from_slice(&chunk[..n]);
        let text = decode(&mut carry);
        append(stream.push(&text));
    }
    if !carry.is_empty() {
        append(stream.push(&String::from_utf8_lossy(&carry)));
    }
    append(stream.finish());
    lock(&log).complete = true;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A group handle that signals nothing.
    fn no_group() -> Group {
        Group(Arc::new(Mutex::new(None)))
    }

    /// Review P43-C4: a caller behind slow cancellations returns at its
    /// deadline, and its record is never written afterwards.
    #[tokio::test]
    async fn caller_returns_at_its_deadline() {
        let (w_tx, w_rx) = mpsc::channel::<Write>(16);
        let (c_tx, c_rx) = mpsc::channel::<Cancel>(MAX_QUEUED_CANCELS);
        for _ in 0..4 {
            c_tx.try_send((
                vec![b'c'; 100],
                tokio::time::Instant::now() + Duration::from_secs(5),
            ))
            .unwrap();
        }
        // 64 bytes every 50 ms: the cancellations take about 300 ms.
        let (out, mut back) = tokio::io::duplex(64);
        let writer = tokio::spawn(write_stdin(out, w_rx, c_rx, no_group()));
        let reader = tokio::spawn(async move {
            let mut got = Vec::new();
            let mut buf = [0u8; 64];
            loop {
                tokio::time::sleep(Duration::from_millis(50)).await;
                match back.read(&mut buf).await {
                    Ok(0) | Err(_) => return got,
                    Ok(n) => got.extend_from_slice(&buf[..n]),
                }
            }
        });
        let t0 = tokio::time::Instant::now();
        let r = submit(&w_tx, b"abort\n".to_vec(), t0 + Duration::from_millis(100)).await;
        assert_eq!(r, Err(RpcError::WriteTimeout));
        // Waiting for the writer would take about 350 ms.
        assert!(
            t0.elapsed() < Duration::from_millis(250),
            "{:?}",
            t0.elapsed()
        );
        drop((w_tx, c_tx));
        writer.await.unwrap();
        let got = reader.await.unwrap();
        assert_eq!(got, vec![b'c'; 400]);
    }

    /// Review P43-C3: killing and retiring is one step.
    #[test]
    fn kill_and_retire_leaves_nothing_to_signal() {
        let g = Group(Arc::new(Mutex::new(Some(i32::MAX))));
        let other = g.clone();
        g.kill_and_retire();
        assert!(!other.signal(Signal::SIGKILL));
    }

    /// Review P41-C3: with cancellations always waiting, a command is
    /// written after at most `CANCEL_STREAK` of them.
    #[tokio::test]
    async fn commands_not_starved_by_cancellations() {
        let (w_tx, w_rx) = mpsc::channel::<Write>(16);
        let (c_tx, c_rx) = mpsc::channel::<Cancel>(MAX_QUEUED_CANCELS);
        for i in 0..40 {
            c_tx.try_send((
                format!("cancel {i}\n").into_bytes(),
                tokio::time::Instant::now() + Duration::from_secs(5),
            ))
            .unwrap();
        }
        let (done, _written) = oneshot::channel();
        w_tx.send(Write {
            line: b"command\n".to_vec(),
            deadline: tokio::time::Instant::now() + Duration::from_secs(5),
            state: Arc::new(AtomicU8::new(QUEUED)),
            done,
        })
        .await
        .unwrap();
        let (out, mut back) = tokio::io::duplex(1 << 20);
        let writer = tokio::spawn(write_stdin(out, w_rx, c_rx, no_group()));
        drop((w_tx, c_tx));
        writer.await.unwrap();
        let mut text = String::new();
        back.read_to_string(&mut text).await.unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 41);
        let at = lines.iter().position(|l| *l == "command").unwrap();
        assert!(at <= CANCEL_STREAK as usize, "{at}");
        // Cancellations otherwise go first.
        assert_eq!(lines[0], "cancel 0");
    }

    /// Review P42-C2: a record whose deadline passes while it waits is
    /// never written, and its caller hears `WriteTimeout`.
    #[tokio::test]
    async fn expired_write_is_dropped() {
        let (w_tx, w_rx) = mpsc::channel::<Write>(16);
        let (c_tx, c_rx) = mpsc::channel::<Cancel>(MAX_QUEUED_CANCELS);
        // A cancellation that waits 300 ms for a 100-byte pipe nobody
        // reads; after that the pipe has room at once, so a late write of
        // the expired record would succeed.
        c_tx.try_send((
            vec![b'c'; 128],
            tokio::time::Instant::now() + Duration::from_secs(5),
        ))
        .unwrap();
        let (done, written) = oneshot::channel();
        w_tx.send(Write {
            line: b"abort\n".to_vec(),
            deadline: tokio::time::Instant::now() + Duration::from_millis(100),
            state: Arc::new(AtomicU8::new(QUEUED)),
            done,
        })
        .await
        .unwrap();
        let (out, mut back) = tokio::io::duplex(100);
        let writer = tokio::spawn(write_stdin(out, w_rx, c_rx, no_group()));
        let reader = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            let mut got = Vec::new();
            back.read_to_end(&mut got).await.unwrap();
            got
        });
        assert_eq!(written.await.unwrap(), Err(RpcError::WriteTimeout));
        drop((w_tx, c_tx));
        writer.await.unwrap();
        let got = reader.await.unwrap();
        assert_eq!(got, vec![b'c'; 128]);
    }

    /// Review P42-C3: a retired group handle signals nothing.
    #[test]
    fn retired_group_signals_nothing() {
        // No such process group: signalling it is harmless either way.
        let g = Group(Arc::new(Mutex::new(Some(i32::MAX))));
        assert!(g.signal(Signal::SIGCONT));
        let other = g.clone();
        g.retire();
        assert!(!other.signal(Signal::SIGKILL));
        assert!(!g.signal(Signal::SIGKILL));
    }

    /// Review P41-C2: an invalid byte before a character split across reads
    /// leaves the character whole for the next read.
    #[test]
    fn decode_keeps_split_character() {
        let key = "钥".as_bytes();
        let mut carry = vec![0xff, b'a', key[0]];
        assert_eq!(decode(&mut carry), "\u{fffd}a");
        assert_eq!(carry, [key[0]]);
        carry.extend_from_slice(&key[1..]);
        assert_eq!(decode(&mut carry), "钥");
        assert!(carry.is_empty());
        let mut carry = vec![b'x', 0xff, 0xfe, b'y'];
        assert_eq!(decode(&mut carry), "x\u{fffd}\u{fffd}y");
    }

    /// Every record the client can write, by type; exactly DESIGN 7.5's
    /// allowlist, and the prompt never carries `streamingBehavior`.
    #[test]
    fn serialized_record_types_equal_allowlist() {
        let all = [
            Outgoing::Prompt {
                message: "hello".into(),
            },
            Outgoing::Abort,
            Outgoing::GetState,
            Outgoing::GetAvailableModels,
            Outgoing::GetSessionStats,
            Outgoing::UiCancel(DialogToken { id: "d1".into() }),
        ];
        let mut types: Vec<String> = Vec::new();
        for o in &all {
            let r = o.record("ud-1");
            let obj = r.as_object().unwrap();
            types.push(obj["type"].as_str().unwrap().to_owned());
            assert!(!obj.contains_key("streamingBehavior"), "{r}");
            match o {
                Outgoing::UiCancel(_) => {
                    let mut keys: Vec<&str> = obj.keys().map(String::as_str).collect();
                    keys.sort_unstable();
                    assert_eq!(keys, ["cancelled", "id", "type"]);
                    assert_eq!(r["cancelled"], true);
                    assert_eq!(r["id"], "d1");
                }
                Outgoing::Prompt { .. } => {
                    let mut keys: Vec<&str> = obj.keys().map(String::as_str).collect();
                    keys.sort_unstable();
                    assert_eq!(keys, ["id", "message", "type"]);
                }
                _ => assert_eq!(obj.len(), 2, "{r}"),
            }
        }
        types.sort();
        assert_eq!(
            types,
            [
                "abort",
                "extension_ui_response",
                "get_available_models",
                "get_session_stats",
                "get_state",
                "prompt"
            ]
        );
    }
}
