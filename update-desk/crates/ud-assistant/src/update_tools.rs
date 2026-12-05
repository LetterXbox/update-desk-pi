//! The update launch mode's tool socket (DESIGN 7.3, 14.4 item 3; PLAN
//! Task 28 Part C). Pi has no shell of its own: during an item's update
//! or fix step it has exactly `ud_host_run`, `ud_root` and
//! `ud_item_report`, and each call is handed to the step's driver
//! ([`crate::update_driver::PiDriver`]), which hands it to the desk's
//! `RunTools` and returns the desk's answer. The router serves those three
//! tools and the extension's handshake, nothing else: no assistant tool,
//! no approval, settings, credential, catalog, host or scope route.
//!
//! A call is accepted only while a step is open ([`StepGate`]) and is
//! tagged with that step, so a call that arrives after the step ended, or
//! between steps, is refused and never reaches a later step. A call still
//! waiting when its step closes is answered [`STEP_ENDED`] at once (review
//! P215-C3); the driver discards what such calls left in the queue before
//! it opens the next step ([`discard_queued`]). The request, its arguments
//! and Pi's tool-call id alike, is checked for a saved key before it is
//! passed on (review P215-C1), as the assistant's tools check their
//! arguments; the answer is redacted value by value and capped
//! (`tools::finish`).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};
use ud_core::redact::Redactor;
use ud_root_proto::Effect;

use crate::tools::{
    Handshake, MAX_REQUEST, ToolToken, bind_socket, finish, holds_secret, new_token, refuse,
    remove_socket_file, same,
};

/// The update mode's tools (14.4 item 3), sorted. `ud_request_approval`
/// comes with Task 29.
pub const UPDATE_TOOLS: [&str; 3] = ["ud_host_run", "ud_item_report", "ud_root"];

/// Calls the socket holds for the driver beyond the one it answers
/// (**designer's call**): Pi awaits each tool's result before its next
/// turn, so more are refused at once as busy rather than queued.
pub const UPDATE_CALL_QUEUE: usize = 4;

/// The longest item id, verb, argument list text, outcome and summary a
/// call may carry, in bytes.
pub const MAX_ITEM_BYTES: usize = 128;
pub const MAX_VERB_BYTES: usize = 64;
pub const MAX_OUTCOME_BYTES: usize = 64;
pub const MAX_SUMMARY_BYTES: usize = 4096;

/// Every path the update router serves: one per tool, and the handshake.
pub fn update_routes() -> Vec<String> {
    std::iter::once("/handshake".to_owned())
        .chain(UPDATE_TOOLS.iter().map(|t| format!("/tools/{t}")))
        .collect()
}

/// Which step, if any, calls belong to now. The driver opens a step before
/// it prompts Pi and closes it when the step ends, however it ends. Every
/// call waiting for its answer watches the gate, so closing a step answers
/// them at once (review P215-C3).
#[derive(Debug)]
pub struct StepGate {
    open: watch::Sender<Option<u64>>,
}

impl Default for StepGate {
    fn default() -> StepGate {
        StepGate {
            open: watch::Sender::new(None),
        }
    }
}

impl StepGate {
    pub fn open(&self, step: u64) {
        self.open.send_replace(Some(step));
    }

    /// Closes `step`, if it is still the open one, and wakes every call
    /// waiting in it.
    pub fn close(&self, step: u64) {
        self.open.send_if_modified(|g| {
            if *g == Some(step) {
                *g = None;
                true
            } else {
                false
            }
        });
    }

    pub fn current(&self) -> Option<u64> {
        *self.open.borrow()
    }

    /// Returns once `step` is no longer the open one: at once if it is
    /// not open now, so a close between a call's check of the gate and
    /// its wait is not missed.
    pub async fn ended(&self, step: u64) {
        let mut rx = self.open.subscribe();
        loop {
            // The value's guard is dropped before the await below.
            if *rx.borrow_and_update() != Some(step) {
                return;
            }
            if rx.changed().await.is_err() {
                return;
            }
        }
    }
}

/// One tool call, as the router checked it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateRequest {
    /// `ud_host_run { item, command }`.
    HostRun { item: String, command: String },
    /// `ud_root { item, verb, args, effects? }`. `effects` is the expected
    /// effect set of a verb that takes one (`apt-upgrade`, `apt-install`,
    /// `apt-repair`), as `apt-plan` answered it (**designer's call**; the
    /// wrapper checks it against its own simulation, so a misstated set is
    /// refused there).
    Root {
        item: String,
        verb: String,
        args: Vec<String>,
        effects: Option<Vec<Effect>>,
    },
    /// `ud_item_report { item, outcome, summary }`: Pi's claim.
    Report {
        item: String,
        outcome: String,
        summary: String,
    },
}

impl UpdateRequest {
    pub fn item(&self) -> &str {
        match self {
            UpdateRequest::HostRun { item, .. }
            | UpdateRequest::Root { item, .. }
            | UpdateRequest::Report { item, .. } => item,
        }
    }
}

/// A call handed to the driver: the step it was made in, Pi's tool-call
/// id, the request, and where the answer goes.
#[derive(Debug)]
pub struct UpdateCall {
    pub step: u64,
    pub request_id: String,
    pub request: UpdateRequest,
    pub reply: oneshot::Sender<Value>,
}

/// The driver's side of a launch's socket: where calls go, and the step
/// gate they are checked against.
#[derive(Debug, Clone)]
pub struct UpdateLink {
    pub calls: mpsc::Sender<UpdateCall>,
    pub gate: Arc<StepGate>,
}

/// Drops every call waiting in `calls` without answering it, and returns
/// how many there were. The driver calls it before it opens a step: a
/// call left there by an ended step was answered [`STEP_ENDED`] when its
/// step closed, and is never executed (review P215-C3).
pub fn discard_queued(calls: &mut mpsc::Receiver<UpdateCall>) -> usize {
    let mut n = 0;
    while calls.try_recv().is_ok() {
        n += 1;
    }
    n
}

/// A link and the receiver of its calls.
pub fn update_link() -> (UpdateLink, mpsc::Receiver<UpdateCall>) {
    let (calls, rx) = mpsc::channel(UPDATE_CALL_QUEUE);
    (
        UpdateLink {
            calls,
            gate: Arc::new(StepGate::default()),
        },
        rx,
    )
}

/// No step is open: Pi's run belongs to no step of the desk.
pub const NO_STEP: &str = "No update step is open; wait for the desk's next message";
/// The step this call was made in ended before it was answered.
pub const STEP_ENDED: &str = "The step this call was made in has ended";
/// More calls than [`UPDATE_CALL_QUEUE`] are waiting.
pub const BUSY: &str = "The desk is still answering earlier calls; await each result";

struct Inner {
    link: UpdateLink,
    redactor: Arc<Redactor>,
    token: String,
    alive: AtomicBool,
    handshake: Mutex<Option<oneshot::Sender<Handshake>>>,
    handshaken: AtomicBool,
}

/// The update router's state.
#[derive(Clone)]
pub struct UpdateToolState(Arc<Inner>);

impl UpdateToolState {
    /// A state with a fresh 256-bit token, and the receiver of the
    /// extension's handshake.
    pub fn new(
        link: UpdateLink,
        redactor: Arc<Redactor>,
    ) -> std::io::Result<(UpdateToolState, ToolToken, oneshot::Receiver<Handshake>)> {
        let token = new_token()?;
        let (tx, rx) = oneshot::channel();
        Ok((
            UpdateToolState(Arc::new(Inner {
                link,
                redactor,
                token: token.clone(),
                alive: AtomicBool::new(true),
                handshake: Mutex::new(Some(tx)),
                handshaken: AtomicBool::new(false),
            })),
            ToolToken::new(token),
            rx,
        ))
    }

    /// Refuses every later request: the child is being stopped.
    pub fn retire(&self) {
        self.0.alive.store(false, Ordering::SeqCst);
    }

    fn authorized(&self, headers: &HeaderMap) -> bool {
        self.0.alive.load(Ordering::SeqCst)
            && headers
                .get(header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.strip_prefix("Bearer "))
                .is_some_and(|t| same(t.as_bytes(), self.0.token.as_bytes()))
    }
}

fn reply(st: &UpdateToolState, status: StatusCode, v: Value) -> Response {
    let body = finish(v, &st.0.redactor);
    (status, [(header::CONTENT_TYPE, "application/json")], body).into_response()
}

/// The update mode's router (`update_router_route_set_exact`).
pub fn update_router(state: UpdateToolState) -> Router {
    let mut r = Router::new().route("/handshake", post(handshake));
    for name in UPDATE_TOOLS {
        r = r.route(
            &format!("/tools/{name}"),
            post(
                move |State(st): State<UpdateToolState>, headers: HeaderMap, body: Bytes| async move {
                    call(name, st, headers, body).await
                },
            ),
        );
    }
    r.layer(DefaultBodyLimit::max(MAX_REQUEST))
        .with_state(state)
}

async fn handshake(State(st): State<UpdateToolState>, headers: HeaderMap, body: Bytes) -> Response {
    if !st.authorized(&headers) {
        return refuse(StatusCode::UNAUTHORIZED, "Not authorized");
    }
    let Ok(h) = serde_json::from_slice::<Handshake>(&body) else {
        return refuse(
            StatusCode::UNPROCESSABLE_ENTITY,
            "The handshake is not valid",
        );
    };
    let tx =
        st.0.handshake
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
    match tx {
        Some(tx) => {
            st.0.handshaken.store(true, Ordering::SeqCst);
            let _ = tx.send(h);
            reply(&st, StatusCode::OK, json!({ "ok": true }))
        }
        None => refuse(StatusCode::CONFLICT, "The handshake was already made"),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    tool: String,
    #[serde(default)]
    args: Value,
    request_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HostRunArgs {
    item: String,
    command: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RootArgs {
    item: String,
    verb: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    effects: Option<Vec<Effect>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReportArgs {
    item: String,
    outcome: String,
    summary: String,
}

const INVALID: &str = "The tool's arguments are not valid";

/// The call's arguments, checked: every field present, nothing extra, and
/// each text within its bound. The command line's and the verb's own
/// bounds are the desk's (`RunTools`), which counts what it refuses.
fn parse(name: &str, args: Value) -> Result<UpdateRequest, &'static str> {
    let item_ok = |i: &str| !i.is_empty() && i.len() <= MAX_ITEM_BYTES;
    match name {
        "ud_host_run" => {
            let a: HostRunArgs = serde_json::from_value(args).map_err(|_| INVALID)?;
            if !item_ok(&a.item) || a.command.trim().is_empty() {
                return Err(INVALID);
            }
            Ok(UpdateRequest::HostRun {
                item: a.item,
                command: a.command,
            })
        }
        "ud_root" => {
            let a: RootArgs = serde_json::from_value(args).map_err(|_| INVALID)?;
            if !item_ok(&a.item) || a.verb.is_empty() || a.verb.len() > MAX_VERB_BYTES {
                return Err(INVALID);
            }
            Ok(UpdateRequest::Root {
                item: a.item,
                verb: a.verb,
                args: a.args,
                effects: a.effects,
            })
        }
        "ud_item_report" => {
            let a: ReportArgs = serde_json::from_value(args).map_err(|_| INVALID)?;
            if !item_ok(&a.item)
                || a.outcome.is_empty()
                || a.outcome.len() > MAX_OUTCOME_BYTES
                || a.summary.len() > MAX_SUMMARY_BYTES
            {
                return Err(INVALID);
            }
            Ok(UpdateRequest::Report {
                item: a.item,
                outcome: a.outcome,
                summary: a.summary,
            })
        }
        _ => Err("No such tool"),
    }
}

async fn call(
    name: &'static str,
    st: UpdateToolState,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !st.authorized(&headers) {
        return refuse(StatusCode::UNAUTHORIZED, "Not authorized");
    }
    if !st.0.handshaken.load(Ordering::SeqCst) {
        return refuse(
            StatusCode::CONFLICT,
            "The extension has not made its handshake",
        );
    }
    let Ok(c) = serde_json::from_slice::<Call>(&body) else {
        return refuse(StatusCode::UNPROCESSABLE_ENTITY, "The request is not valid");
    };
    if c.tool != name || c.request_id.is_empty() || c.request_id.len() > 128 {
        return refuse(StatusCode::UNPROCESSABLE_ENTITY, "The request is not valid");
    }
    // Decoded values, not the text, so an escaped key is still seen; a
    // saved key never reaches the ledger or the record (DESIGN 9.4). The
    // tool-call id goes to both as it is, so it is checked as the
    // arguments are (review P215-C1).
    if st.0.redactor.contains_secret(&c.request_id) || holds_secret(&c.args, &st.0.redactor) {
        return refuse(
            StatusCode::UNPROCESSABLE_ENTITY,
            "The call holds a saved key and is refused",
        );
    }
    let request = match parse(name, c.args) {
        Ok(r) => r,
        Err(m) => return refuse(StatusCode::UNPROCESSABLE_ENTITY, m),
    };
    let Some(step) = st.0.link.gate.current() else {
        return refuse(StatusCode::CONFLICT, NO_STEP);
    };
    let (tx, rx) = oneshot::channel();
    match st.0.link.calls.try_send(UpdateCall {
        step,
        request_id: c.request_id,
        request,
        reply: tx,
    }) {
        Ok(()) => {}
        Err(mpsc::error::TrySendError::Full(_)) => {
            return refuse(StatusCode::TOO_MANY_REQUESTS, BUSY);
        }
        Err(mpsc::error::TrySendError::Closed(_)) => {
            return refuse(StatusCode::GONE, "This session has ended");
        }
    }
    // The answer, or the step's end, whichever comes first: a call still
    // queued when its step closes is not left waiting for a later step's
    // drain (review P215-C3).
    let gate = st.0.link.gate.clone();
    tokio::select! {
        biased;
        r = rx => match r {
            Ok(v) => reply(&st, StatusCode::OK, v),
            // The driver dropped the call: its step ended.
            Err(_) => refuse(StatusCode::CONFLICT, STEP_ENDED),
        },
        () = gate.ended(step) => refuse(StatusCode::CONFLICT, STEP_ENDED),
    }
}

/// The update mode's socket, `<run>/tools-<launch_id>.sock` (0600), as
/// [`crate::tools::ToolServer`] binds the assistant's.
pub struct UpdateToolServer {
    path: PathBuf,
    socket_id: Option<(u64, u64)>,
    state: UpdateToolState,
    task: tokio::task::JoinHandle<()>,
    handshake: Option<oneshot::Receiver<Handshake>>,
}

impl UpdateToolServer {
    pub fn bind(
        run_dir: &Path,
        launch_id: &str,
        link: UpdateLink,
        redactor: Arc<Redactor>,
    ) -> std::io::Result<(UpdateToolServer, ToolToken)> {
        let (path, listener, socket_id) = bind_socket(run_dir, launch_id)?;
        let (state, token, handshake) = UpdateToolState::new(link, redactor)?;
        let router = update_router(state.clone());
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        Ok((
            UpdateToolServer {
                path,
                socket_id: Some(socket_id),
                state,
                task,
                handshake: Some(handshake),
            },
            token,
        ))
    }

    pub fn socket_path(&self) -> &Path {
        &self.path
    }

    pub fn take_handshake(&mut self) -> Option<oneshot::Receiver<Handshake>> {
        self.handshake.take()
    }

    pub fn retire(&self) {
        self.state.retire();
    }

    /// The child has exited: nothing more is accepted, and the socket is
    /// removed. The server writes nothing itself, so there is nothing to
    /// drain.
    pub async fn shutdown(mut self) {
        self.state.retire();
        self.task.abort();
        remove_socket_file(&self.path, &mut self.socket_id);
    }
}

impl Drop for UpdateToolServer {
    fn drop(&mut self) {
        self.state.retire();
        self.task.abort();
        remove_socket_file(&self.path, &mut self.socket_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_exact_and_bounded() {
        assert!(matches!(
            parse("ud_host_run", json!({ "item": "i1", "command": "true" })),
            Ok(UpdateRequest::HostRun { .. })
        ));
        for bad in [
            json!({ "item": "i1" }),
            json!({ "item": "", "command": "true" }),
            json!({ "item": "i1", "command": "  " }),
            json!({ "item": "i1", "command": "true", "extra": 1 }),
            json!({ "item": "x".repeat(MAX_ITEM_BYTES + 1), "command": "true" }),
        ] {
            assert_eq!(parse("ud_host_run", bad), Err(INVALID));
        }
        assert!(matches!(
            parse(
                "ud_root",
                json!({ "item": "i1", "verb": "apt-upgrade", "args": ["demo"],
                        "effects": [{ "package": "demo", "installed": "1", "candidate": "2" }] })
            ),
            Ok(UpdateRequest::Root {
                effects: Some(_),
                ..
            })
        ));
        assert_eq!(
            parse(
                "ud_root",
                json!({ "item": "i1", "verb": "apt-upgrade", "effects": [{ "package": "d", "x": 1 }] })
            ),
            Err(INVALID)
        );
        assert_eq!(
            parse(
                "ud_item_report",
                json!({ "item": "i1", "outcome": "updated", "summary": "s".repeat(MAX_SUMMARY_BYTES + 1) })
            ),
            Err(INVALID)
        );
        assert_eq!(parse("ud_inventory_list", json!({})), Err("No such tool"));
    }

    #[test]
    fn the_gate_closes_only_its_own_step() {
        let g = StepGate::default();
        assert_eq!(g.current(), None);
        g.open(1);
        g.open(2);
        g.close(1);
        assert_eq!(g.current(), Some(2));
        g.close(2);
        assert_eq!(g.current(), None);
    }

    /// A call waiting in a step learns of the step's end however the two
    /// interleave (review P215-C3).
    #[tokio::test]
    async fn a_waiting_call_sees_its_step_end() {
        let g = Arc::new(StepGate::default());
        g.open(3);
        // Not open: returns at once.
        tokio::time::timeout(std::time::Duration::from_secs(5), g.ended(2))
            .await
            .unwrap();
        let w = tokio::spawn({
            let g = g.clone();
            async move { g.ended(3).await }
        });
        tokio::task::yield_now().await;
        assert!(!w.is_finished());
        // Another step's close does not wake it.
        g.close(2);
        tokio::task::yield_now().await;
        assert!(!w.is_finished());
        g.close(3);
        tokio::time::timeout(std::time::Duration::from_secs(5), w)
            .await
            .unwrap()
            .unwrap();
        // Replaced by the next step: ended too.
        g.open(4);
        let w = tokio::spawn({
            let g = g.clone();
            async move { g.ended(4).await }
        });
        g.open(5);
        tokio::time::timeout(std::time::Duration::from_secs(5), w)
            .await
            .unwrap()
            .unwrap();
    }
}
