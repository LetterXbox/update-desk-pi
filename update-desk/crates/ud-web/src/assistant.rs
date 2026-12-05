//! The assistant panel's session (DESIGN 7.6, 7.7, 9.4; PLAN Task 19).
//!
//! One session at a time. It starts with the first message, in assistant
//! mode with the current revision's key, and ends when the owner ends it,
//! after 15 minutes without a message, when a new configuration revision
//! is saved, or when Pi stops. A connection test is a launch of its own and
//! runs beside a session.
//!
//! A message is the owner's text, or the owner's Discover on a host: a
//! discovery session opened in the launch that receives the message, which
//! names the session to Pi (DESIGN 7.8).
//!
//! The panel's state has one authority: [`Panel`], behind a lock that is
//! never held across a wait. Every change to it, every transcript row and
//! every event for the browsers is made under that lock, so the events
//! carry one ordered sequence and a snapshot taken under it is exact
//! (review P57-C3, C4). A message, Stop or End first claims the phase it
//! needs under the lock (`starting`, `running`, `stopping`, `ending`) and
//! only then waits on Pi; while a claim is held, a message is refused as
//! busy at once, never queued (review P57-C2).
//!
//! What Pi reports is redacted before it goes anywhere: text deltas through
//! a stream redactor per message to the browser's event stream, and the
//! completed message, tool calls and notices to the transcript, which is
//! what a browser reloads from. Ending a session or stopping its run is
//! recorded in the transaction that revokes the delegation of every batch
//! bound to its launch (DESIGN 5.3).

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::{RecvError, TryRecvError};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::watch;
use tokio::time::Instant;
use ud_assistant::conntest::{classify, scrub};
use ud_assistant::launch::LaunchMode;
use ud_assistant::providers::catalog;
use ud_assistant::session::{Disposition, Session, SessionError, SessionEvent, Submitted};
use ud_assistant::startup::{Launch, LaunchRequest, launch};
use ud_core::redact::{KeyUse, StreamRedactor};
use ud_secrets::ApiKey;
use ud_store::{Budget, ConfigRevision, Role, StoreError};

use crate::AppState;
use crate::errors::WebError;
use crate::sse::StreamBounds;

pub(crate) const NOT_CONFIGURED: &str = "The assistant is not configured";
pub(crate) const KEY_IN_MESSAGE: &str = "This message contains a saved API key and was not sent";
pub(crate) const KEY_SHAPED: &str =
    "This message contains text that looks like an API key. Send it anyway?";
pub(crate) const BUSY: &str = "Assistant is busy";
pub(crate) const CHANGED: &str =
    "The assistant settings changed while the message was being sent; nothing was sent";
const RUN_STOPPED: &str = "Run stopped by the owner";
const NO_RUN_STOPPED: &str = "Stop pressed with no run active";
const OWNER_ENDED: &str = "Session ended by the owner";
const SETTINGS_ENDED: &str = "Session ended: the assistant settings changed";
pub(crate) const CONTEXT_FULL: &str =
    "The conversation is longer than the model accepts. Start a new conversation to go on.";
/// How long a tool's summarized arguments may be.
const TOOL_SUMMARY: usize = 200;

/// The panel's bounds; the defaults are DESIGN's.
#[derive(Debug, Clone)]
pub struct PanelOptions {
    /// A session with no message for this long is ended.
    pub idle: Duration,
    /// Each browser connection's queue.
    pub stream: StreamBounds,
    /// How often an idle event stream sends a keep-alive; each one, and
    /// each event, first checks that the stream's session still exists.
    pub keep_alive: Duration,
    /// Ended conversations older than this are removed when a session
    /// starts.
    pub retention: chrono::Duration,
    #[doc(hidden)]
    pub gates: Gates,
}

/// Points where a test holds the panel's work, or sign-in's, to force an
/// order between it and something else (reviews P58, P124). All open unless a test closes one;
/// an open point costs one atomic load.
#[doc(hidden)]
#[derive(Clone, Default)]
pub struct Gates(Arc<GateSet>);

#[derive(Default)]
struct GateSet {
    any: std::sync::atomic::AtomicBool,
    /// Per point: closed, and how many are waiting at it.
    points: Mutex<std::collections::HashMap<&'static str, watch::Sender<(bool, usize)>>>,
}

impl std::fmt::Debug for Gates {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Gates")
    }
}

impl Gates {
    /// A message, after reading the configuration, before claiming.
    pub const BEFORE_CLAIM: &str = "before_claim";
    /// A start, after the launch, before keeping it.
    pub const BEFORE_INSTALL: &str = "before_install";
    /// The watcher, before ending a session for a new revision.
    pub const WATCH_REVISION: &str = "watch_revision";
    /// The pump, before passing on a run's settlement.
    pub const PUMP_SETTLED: &str = "pump_settled";
    /// The pump, before passing on the session's stop.
    pub const PUMP_STOPPED: &str = "pump_stopped";
    /// The pump, once it has passed on everything.
    pub const PUMP_DONE: &str = "pump_done";
    /// Stop, after claiming `stopping`, before asking the session.
    pub const STOP_AFTER_CLAIM: &str = "stop_after_claim";
    /// A first visit without a password, after finding no password,
    /// before making its session (DESIGN 14.13).
    pub const OPEN_SESSION_BEFORE_CREATE: &str = "open_session_before_create";
    /// Turning a password on, after hashing it, before storing it.
    pub const ENABLE_BEFORE_STORE: &str = "enable_before_store";
    /// A sign-in or re-authentication, after checking the password,
    /// before using the result.
    pub const PASSWORD_CHECKED: &str = "password_checked";

    fn point(&self, point: &'static str) -> watch::Sender<(bool, usize)> {
        self.0
            .points
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(point)
            .or_insert_with(|| watch::channel((false, 0)).0)
            .clone()
    }

    /// Whatever reaches `point` from now on waits there.
    pub fn close(&self, point: &'static str) {
        self.0.any.store(true, std::sync::atomic::Ordering::SeqCst);
        self.point(point).send_modify(|s| s.0 = true);
    }

    pub fn open(&self, point: &'static str) {
        self.point(point).send_modify(|s| s.0 = false);
    }

    /// Returns once something waits at `point`.
    pub async fn reached(&self, point: &'static str) {
        self.reached_by(point, 1).await;
    }

    /// Returns once at least `n` wait at `point` together (review P257-C2:
    /// competing requests held at the same point).
    pub async fn reached_by(&self, point: &'static str, n: usize) {
        let _ = self.point(point).subscribe().wait_for(|s| s.1 >= n).await;
    }

    pub(crate) async fn pass(&self, point: &'static str) {
        if !self.0.any.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let tx = self.point(point);
        if !tx.borrow().0 {
            return;
        }
        let mut rx = tx.subscribe();
        tx.send_modify(|s| s.1 += 1);
        // Counted out however the wait ends, a cancelled one included.
        struct Waiting(watch::Sender<(bool, usize)>);
        impl Drop for Waiting {
            fn drop(&mut self) {
                self.0.send_modify(|s| s.1 -= 1);
            }
        }
        let _waiting = Waiting(tx);
        let _ = rx.wait_for(|s| !s.0).await;
    }
}

impl Default for PanelOptions {
    fn default() -> PanelOptions {
        PanelOptions {
            idle: Duration::from_secs(15 * 60),
            stream: StreamBounds::default(),
            keep_alive: Duration::from_secs(15),
            retention: chrono::Duration::days(30),
            gates: Gates::default(),
        }
    }
}

/// The once-per-session disclosure (DESIGN 7.7).
pub(crate) fn disclosure(rev: &ConfigRevision) -> String {
    let provider = catalog()
        .get(&rev.provider_id)
        .map_or(rev.provider_id.as_str(), |p| p.name.as_str());
    format!(
        "Messages and the data the assistant reads are sent to {provider} at {}. \
         A reply can take several requests.",
        rev.origin
    )
}

/// Why a message was not sent.
#[derive(Debug)]
pub(crate) enum PanelError {
    /// 422: nothing is configured, or no key.
    NotConfigured,
    /// 422: no text.
    Empty,
    /// 503: Pi or the extension is missing, or the launch failed.
    Unavailable(String),
    /// 422.
    KeyInMessage,
    /// 422 with `needs_confirmation`.
    KeyShaped,
    /// 409.
    Busy,
    /// 409: a revision was saved while the message was being admitted.
    Changed,
    /// 422: discovery is off for the host.
    DiscoveryOff,
    /// 409: the host's destination is no longer the one the page showed
    /// (review P416).
    Moved,
    /// 409: the host's machine is unconfirmed (review P422 finding 1b).
    Suspended,
    /// 409: Pi did not start the prompt that names a discovery session.
    NotTaken,
    Web(WebError),
}

impl From<StoreError> for PanelError {
    fn from(e: StoreError) -> Self {
        PanelError::Web(e.into())
    }
}

/// What the panel is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    /// No session: the next message starts one.
    None,
    /// A message is starting a session.
    Starting,
    Idle,
    /// A message was admitted; its run has not settled.
    Running,
    /// Stop is waiting for the run to end.
    Stopping,
    /// The session is being ended.
    Ending,
}

impl Phase {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Phase::None => "none",
            Phase::Starting => "starting",
            Phase::Idle => "idle",
            Phase::Running => "running",
            Phase::Stopping => "stopping",
            Phase::Ending => "ending",
        }
    }
}

struct Live {
    id: u64,
    session: Arc<Session>,
    /// The launch the session runs in: what a discovery session the owner
    /// starts is bound to (PLAN Task 20b).
    launch_id: String,
    conversation: i64,
    rev: i64,
    /// The run of the last message admitted.
    run: Option<u64>,
    /// When the last message was sent or the last run ended.
    active: Instant,
}

/// The panel's one state (see the module's notes).
pub(crate) struct Panel {
    phase: Phase,
    live: Option<Live>,
    /// The last event's sequence number.
    seq: u64,
    next_id: u64,
}

pub(crate) struct Sessions {
    panel: Mutex<Panel>,
}

impl Default for Sessions {
    fn default() -> Sessions {
        Sessions {
            panel: Mutex::new(Panel {
                phase: Phase::None,
                live: None,
                seq: 0,
                next_id: 0,
            }),
        }
    }
}

fn panel(state: &AppState) -> MutexGuard<'_, Panel> {
    state
        .0
        .sessions
        .panel
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn now(state: &AppState) -> chrono::DateTime<chrono::Utc> {
    state.0.clock.now_utc()
}

/// `15 minutes`, or seconds or milliseconds for a shorter idle limit.
fn span(d: Duration) -> String {
    match (d.as_secs(), d.subsec_millis()) {
        (s, 0) if s % 60 == 0 => format!("{} minutes", s / 60),
        (s, 0) => format!("{s} seconds"),
        _ => format!("{} ms", d.as_millis()),
    }
}

impl Panel {
    /// Sends `ev` to the browsers with the next sequence number and the
    /// conversation it belongs to.
    fn emit(&mut self, state: &AppState, conversation: Option<i64>, mut ev: Value) {
        self.seq += 1;
        ev["seq"] = json!(self.seq);
        ev["conversation"] = json!(conversation);
        state.0.hub.publish(&ev);
    }

    fn set_phase(&mut self, state: &AppState, phase: Phase, conversation: Option<i64>) {
        self.phase = phase;
        self.emit(
            state,
            conversation,
            json!({ "t": "state", "phase": phase.as_str() }),
        );
    }

    /// Records a row and sends it.
    fn row(
        &mut self,
        state: &AppState,
        conversation: i64,
        role: Role,
        text: &str,
    ) -> Result<(), StoreError> {
        let id = state
            .0
            .store
            .append_transcript(conversation, role, text, now(state))?;
        self.emit_row(state, conversation, id, role, text);
        Ok(())
    }

    fn emit_row(&mut self, state: &AppState, conversation: i64, id: i64, role: Role, text: &str) {
        self.emit(
            state,
            Some(conversation),
            json!({ "t": "row", "id": id, "role": role.as_str(), "text": text }),
        );
    }

    fn live_is(&self, id: u64) -> bool {
        self.live.as_ref().is_some_and(|l| l.id == id)
    }

    /// Run `run` of session `id` ended: the panel is idle, if that is the
    /// run it is waiting on (review P58-C1).
    fn run_ended(&mut self, state: &AppState, id: u64, run: u64, conversation: i64) {
        let waiting = matches!(self.phase, Phase::Running | Phase::Stopping)
            && self
                .live
                .as_ref()
                .is_some_and(|l| l.id == id && l.run == Some(run));
        if waiting {
            self.live.as_mut().expect("checked").active = Instant::now();
            self.set_phase(state, Phase::Idle, Some(conversation));
        }
    }

    /// A session that began stopping by itself is no longer the panel's:
    /// what passes on its events records why (review P57-C6).
    fn drop_stopped(&mut self, state: &AppState) {
        if let Some(l) = self
            .live
            .as_ref()
            .filter(|l| l.session.stopping().is_some())
        {
            let conversation = l.conversation;
            self.live = None;
            if self.phase != Phase::Ending {
                self.set_phase(state, Phase::None, Some(conversation));
            }
        }
    }

    /// Claims the end of the live session (only session `id`, if given):
    /// records the end, revoking delegations, unless the session is
    /// already stopping by itself. Returns what the caller stops, then
    /// passes to [`ended`].
    fn claim_end(
        &mut self,
        state: &AppState,
        id: Option<u64>,
        reason: &str,
        notice: &str,
    ) -> Option<(Arc<Session>, i64)> {
        let l = self.live.as_ref()?;
        if id.is_some_and(|id| id != l.id) {
            return None;
        }
        let l = self.live.take().expect("checked");
        self.set_phase(state, Phase::Ending, Some(l.conversation));
        if l.session.stopping().is_none() {
            match state
                .0
                .store
                .end_conversation(l.conversation, reason, notice, now(state))
            {
                Ok(Some((row, _revoked))) => {
                    self.emit_row(state, l.conversation, row, Role::Notice, notice);
                }
                Ok(None) => {}
                Err(e) => {
                    tracing::error!(error = %e, "could not record the end of an assistant session");
                }
            }
        }
        Some((l.session, l.conversation))
    }
}

/// After [`Panel::claim_end`]: stops the child, then frees the panel.
async fn ended(state: &AppState, (session, conversation): (Arc<Session>, i64)) {
    session.end().await;
    let mut p = panel(state);
    if p.phase == Phase::Ending {
        p.set_phase(state, Phase::None, Some(conversation));
    }
}

/// The current revision, its key and the guard that keeps that key
/// redacted (DESIGN 9.4), read together under the key store's lock, with
/// the redactor knowing every key a store may hold. `None` if nothing is
/// configured or no key can be read.
pub(crate) fn current_key(
    state: &AppState,
) -> Result<Option<(ConfigRevision, ApiKey, KeyUse)>, PanelError> {
    let st = &state.0;
    let t = now(state);
    let _ops = st.keys.exclusive();
    st.keys.sync(&st.store, &st.redactor, t);
    let Some(rev) = st.store.current_config()? else {
        return Ok(None);
    };
    let Some(r) = rev.credential_ref().map(|c| c.slot_ref()) else {
        return Ok(None);
    };
    let store = st.keys.for_slot(&st.store, &r, t);
    if !r.is_in(&*store) {
        return Ok(None);
    }
    let Ok(key) = store.get(&r.slot) else {
        return Ok(None);
    };
    st.keys.learn(&st.redactor, &r.slot, &key);
    let Some(key_use) = st.keys.key_use(&st.redactor, &r.slot) else {
        return Ok(None);
    };
    Ok(Some((rev, key, key_use)))
}

/// Whether a revision other than `rev` was saved since `revisions` was
/// subscribed, or is current now.
fn revision_changed(state: &AppState, revisions: &mut Receiver<i64>, rev: i64) -> bool {
    loop {
        match revisions.try_recv() {
            Ok(r) if r != rev => return true,
            Ok(_) => {}
            Err(TryRecvError::Lagged(_)) => return true,
            Err(TryRecvError::Empty | TryRecvError::Closed) => break,
        }
    }
    state
        .0
        .store
        .current_config()
        .ok()
        .flatten()
        .is_none_or(|c| c.rev != rev)
}

/// What the owner sends.
pub(crate) enum Outgoing {
    Text(String),
    /// Discover on a host: a discovery session for it, opened in the launch
    /// the message goes to, with the owner's directed request.
    Discover {
        host_id: String,
        request: Option<String>,
        /// The destination token the owner's page showed (review P416).
        destination: String,
    },
}

/// An owner's message, and whether they confirmed sending key-shaped text.
struct Message {
    out: Outgoing,
    confirmed: bool,
}

impl Outgoing {
    /// The message Pi receives; a discovery names its session `id`.
    fn text(&self, id: i64) -> String {
        match self {
            Outgoing::Text(t) => t.clone(),
            Outgoing::Discover {
                host_id, request, ..
            } => ud_assistant::launch::discover_message(host_id, id, request.as_deref()),
        }
    }
}

/// A message admitted to the live session.
struct Admitted {
    sent: Submitted,
    discovery: Option<Pending>,
}

/// A discovery session no launch may use until Pi starts the prompt that
/// names it.
struct Pending {
    id: i64,
    launch_id: String,
    disposition: std::pin::Pin<Box<dyn Future<Output = Option<Disposition>> + Send>>,
}

/// Where a message went.
pub(crate) struct Delivered {
    pub(crate) conversation: i64,
    pub(crate) discovery: Option<i64>,
}

/// What a message claimed.
enum Claim {
    /// Admitted to the live session, now `running`.
    Sent(Admitted, i64),
    /// No session (or one to end first, already recorded): `starting`.
    Start(Option<Arc<Session>>),
}

/// The owner's message (DESIGN 7.6, 9.4): refused if it holds a saved key,
/// current or retired; held for confirmation if it holds something shaped
/// like one; refused at once unless the panel is idle or has no session.
/// Starts a session if none runs. A discovery's session is opened only
/// with the message's admission, in the launch it goes to, so a refused
/// message opens none.
pub(crate) async fn send(
    state: &AppState,
    out: Outgoing,
    confirmed: bool,
) -> Result<Delivered, PanelError> {
    let st = &state.0;
    // Before the configuration is read, so any revision saved from here
    // on is seen (review P57-C1).
    let mut revisions = st.settings_events.subscribe();
    let configured = current_key(state)?;
    // Refused before any launch; a discovery's message is screened again
    // as sent, once its session's id is known (`admit`).
    screen(state, &out.text(0), confirmed)?;
    let msg = Message { out, confirmed };
    let Some((rev, key, key_use)) = configured else {
        return Err(PanelError::NotConfigured);
    };
    st.panel.gates.pass(Gates::BEFORE_CLAIM).await;
    let claim = {
        let mut p = panel(state);
        p.drop_stopped(state);
        match p.phase {
            Phase::None => {
                p.set_phase(state, Phase::Starting, None);
                Claim::Start(None)
            }
            Phase::Idle => {
                let stale = p.live.as_ref().is_some_and(|l| l.rev != rev.rev);
                if stale {
                    // Its revision is not current: it ends, and a new one
                    // starts (the watcher may not have seen the change yet).
                    let old = p.claim_end(state, None, "settings_changed", SETTINGS_ENDED);
                    p.set_phase(state, Phase::Starting, None);
                    Claim::Start(old.map(|(s, _)| s))
                } else {
                    let conversation = p.live.as_ref().expect("idle with a session").conversation;
                    let ops = st.keys.exclusive();
                    let sent = admit(
                        state,
                        &mut p,
                        &ops,
                        &mut revisions,
                        rev.rev,
                        conversation,
                        &msg,
                    )?;
                    Claim::Sent(sent, conversation)
                }
            }
            _ => return Err(PanelError::Busy),
        }
    };
    let (sent, conversation) = match claim {
        Claim::Sent(s, c) => (s, c),
        Claim::Start(old) => {
            if let Some(old) = old {
                old.end().await;
            }
            start(state, &rev, &key, key_use, revisions, &msg).await?
        }
    };
    let Admitted { sent, discovery } = sent;
    let unsent = discovery.as_ref().map(|d| d.id);
    match sent.written().await {
        Ok(_) => Ok(Delivered {
            conversation,
            discovery: match discovery {
                Some(d) => Some(taken(state, d).await?),
                None => None,
            },
        }),
        // A message is admitted only while the session is idle, so this is
        // not expected; the panel is made consistent first, whatever the
        // notice's fate (review P58-C6).
        Err(SessionError::Busy) => {
            let mut p = panel(state);
            if p.phase == Phase::Running
                && p.live
                    .as_ref()
                    .is_some_and(|l| l.conversation == conversation)
            {
                p.set_phase(state, Phase::Idle, Some(conversation));
                if let Err(e) = p.row(
                    state,
                    conversation,
                    Role::Notice,
                    "The message was not sent: the assistant was busy",
                ) {
                    tracing::error!(error = %e, "could not record a refused message");
                }
            }
            end_unsent(state, unsent);
            Err(PanelError::Busy)
        }
        // The session reports why it stopped.
        Err(SessionError::Stopped) => {
            end_unsent(state, unsent);
            Err(PanelError::Unavailable(
                "The assistant stopped; the message may or may not have been sent".into(),
            ))
        }
    }
}

/// Admits the owner's message to the live session, under the panel's lock
/// and the key store's (`ops`), which every saved revision is committed under: a
/// revision saved before this is seen, one saved after it ends the session
/// after the message (review P58-C3). The lock order is always the panel's,
/// then the key store's. The prompt is queued here, so a Stop claimed
/// after this is behind it (review P58-C2); the session's run number is
/// kept, so only that run's end makes the panel idle (review P58-C1).
fn admit(
    state: &AppState,
    p: &mut Panel,
    _ops: &MutexGuard<'_, ()>,
    revisions: &mut Receiver<i64>,
    rev: i64,
    conversation: i64,
    msg: &Message,
) -> Result<Admitted, PanelError> {
    if revision_changed(state, revisions, rev) {
        return Err(PanelError::Changed);
    }
    let l = p.live.as_mut().expect("a session");
    let launch_id = l.launch_id.clone();
    let Message { out, confirmed } = msg;
    let confirmed = *confirmed;
    let (discovery, text) = match out {
        Outgoing::Text(t) => (None, t.clone()),
        Outgoing::Discover {
            host_id,
            request,
            destination,
        } => {
            let opened = state.0.store.open_discovery_shown(
                host_id,
                destination,
                request.as_deref(),
                Budget::default(),
                now(state),
                |id| {
                    let text = out.text(id);
                    screen(state, &text, confirmed).map(|()| text)
                },
            )?;
            match opened {
                ud_store::DiscoveryOpened::Opened(id, text) => (Some(id), text),
                ud_store::DiscoveryOpened::Off => return Err(PanelError::DiscoveryOff),
                ud_store::DiscoveryOpened::Moved => return Err(PanelError::Moved),
                ud_store::DiscoveryOpened::Suspended => return Err(PanelError::Suspended),
            }
        }
    };
    let mut sent = l.session.submit(text.clone()).map_err(|e| {
        end_unsent(state, discovery);
        match e {
            SessionError::Busy => PanelError::Busy,
            SessionError::Stopped => {
                PanelError::Unavailable("The assistant stopped; the message was not sent".into())
            }
        }
    })?;
    l.run = Some(sent.run);
    l.active = Instant::now();
    // The run exists from here: the phase first, then the record.
    p.set_phase(state, Phase::Running, Some(conversation));
    if let Err(e) = p.row(
        state,
        conversation,
        Role::User,
        &state.0.redactor.redact(&text),
    ) {
        end_unsent(state, discovery);
        return Err(e.into());
    }
    let discovery = discovery.map(|id| Pending {
        id,
        launch_id,
        disposition: Box::pin(sent.disposition()),
    });
    Ok(Admitted { sent, discovery })
}

/// The owner's text, refused if it holds a saved key, current or retired,
/// and held for confirmation if it holds something shaped like one.
fn screen(state: &AppState, text: &str, confirmed: bool) -> Result<(), PanelError> {
    if state.0.redactor.contains_secret(text) {
        return Err(PanelError::KeyInMessage);
    }
    if state.0.redactor.key_shaped(text) && !confirmed {
        return Err(PanelError::KeyShaped);
    }
    Ok(())
}

/// Waits for Pi's answer to the prompt naming discovery session `d`: only
/// a started run gives the session to its launch (review P63-C5). A
/// refusal, or an answer that is not known, closes it; nothing is sent
/// again.
async fn taken(state: &AppState, d: Pending) -> Result<i64, PanelError> {
    match d.disposition.await {
        Some(Disposition::Started) => {
            state.0.store.bind_discovery(d.id, &d.launch_id)?;
            Ok(d.id)
        }
        Some(Disposition::NotStarted) => {
            end_unsent(state, Some(d.id));
            Err(PanelError::NotTaken)
        }
        None => {
            end_unsent(state, Some(d.id));
            Err(PanelError::Unavailable(
                "The assistant may or may not have received the discovery request; its session \
                 was closed, and nothing is sent again"
                    .into(),
            ))
        }
    }
}

/// Ends the discovery session of a message Pi did not take.
fn end_unsent(state: &AppState, discovery: Option<i64>) {
    if let Some(id) = discovery
        && let Err(e) = state.0.store.end_discovery(id, now(state))
    {
        tracing::error!(error = %e, "could not end the discovery session of an unsent message");
    }
}

/// Starts a session for a message that claimed `starting`, and admits the
/// message unless a revision was saved meanwhile.
async fn start(
    state: &AppState,
    rev: &ConfigRevision,
    key: &ApiKey,
    key_use: KeyUse,
    revisions: Receiver<i64>,
    msg: &Message,
) -> Result<(Admitted, i64), PanelError> {
    let launched = launch_session(state, rev, key).await;
    state.0.panel.gates.pass(Gates::BEFORE_INSTALL).await;
    // Decided under the lock; a launch that is not kept is shut down after.
    let refused = {
        let mut p = panel(state);
        match launched {
            Err(e) => {
                p.set_phase(state, Phase::None, None);
                return Err(e);
            }
            Ok(launched) => match install(state, &mut p, rev, key_use, revisions, launched, msg) {
                Ok(installed) => return installed,
                Err(refused) => {
                    p.set_phase(state, Phase::None, None);
                    refused
                }
            },
        }
    };
    let (launched, e) = refused;
    launched.shutdown().await;
    Err(e)
}

/// Keeps a started launch as the panel's session and admits the message,
/// unless a revision was saved meanwhile: all under the key store's lock,
/// as in [`admit`], so the watcher's subscription misses nothing either. A
/// refused launch is handed back to be shut down.
#[allow(clippy::type_complexity)]
fn install(
    state: &AppState,
    p: &mut Panel,
    rev: &ConfigRevision,
    key_use: KeyUse,
    mut revisions: Receiver<i64>,
    launched: Launch,
    msg: &Message,
) -> Result<Result<(Admitted, i64), PanelError>, (Box<Launch>, PanelError)> {
    let st = &state.0;
    let ops = st.keys.exclusive();
    if revision_changed(state, &mut revisions, rev.rev) {
        return Err((Box::new(launched), PanelError::Changed));
    }
    let t = now(state);
    let started = st
        .store
        .prune_transcript(t - st.panel.retention)
        .and_then(|_| {
            st.store
                .start_conversation(launched.dir().launch_id(), rev.rev, t)
        });
    let conversation = match started {
        Ok(c) => c,
        Err(e) => return Err((Box::new(launched), e.into())),
    };
    let launch_id = launched.dir().launch_id().to_owned();
    let (session, events) = Session::start_launch(launched);
    let session = Arc::new(session);
    let id = p.next_id;
    p.next_id += 1;
    p.live = Some(Live {
        id,
        session: session.clone(),
        launch_id,
        conversation,
        rev: rev.rev,
        run: None,
        active: Instant::now(),
    });
    // A new conversation, whatever its number: database ids can be reused
    // once old ones are removed (review P58-C4).
    p.emit(state, Some(conversation), json!({ "t": "conversation" }));
    let admitted = p
        .row(state, conversation, Role::Notice, &disclosure(rev))
        .map_err(PanelError::from)
        .and_then(|()| admit(state, p, &ops, &mut revisions, rev.rev, conversation, msg));
    tokio::spawn(pump(state.clone(), id, conversation, events, key_use));
    tokio::spawn(watch(state.clone(), id, rev.rev, session, revisions));
    match admitted {
        Ok(sent) => Ok(Ok((sent, conversation))),
        Err(e) => {
            // The session is there; the message is not.
            if p.live_is(id) && p.phase == Phase::Starting {
                p.set_phase(state, Phase::Idle, Some(conversation));
            }
            Ok(Err(e))
        }
    }
}

async fn launch_session(
    state: &AppState,
    rev: &ConfigRevision,
    key: &ApiKey,
) -> Result<Launch, PanelError> {
    let st = &state.0;
    let cfg = st.assistant.as_ref().ok_or_else(|| {
        PanelError::Unavailable("Pi was not found when Update Desk started".into())
    })?;
    if cfg.paths.extension.as_os_str().is_empty() {
        return Err(PanelError::Unavailable(
            "The Update Desk extension for Pi was not found; start Update Desk with --pi-extension"
                .into(),
        ));
    }
    launch(LaunchRequest {
        mode: LaunchMode::Assistant,
        rev,
        catalog: catalog(),
        paths: &cfg.paths,
        key,
        tools: Some(state.tool_deps()),
        update: None,
        redactor: st.redactor.clone(),
        rpc: cfg.rpc.clone(),
        startup: cfg.startup.clone(),
    })
    .await
    .map_err(|e| PanelError::Unavailable(format!("The assistant could not start ({})", e.class())))
}

/// Assistant Stop: ends the current run, not the session (DESIGN 7.6).
/// Delegations to the session's launch are revoked whether or not a run is
/// active. Returns whether a session was running.
pub(crate) async fn stop_run(state: &AppState) -> Result<bool, PanelError> {
    let session = {
        let mut p = panel(state);
        p.drop_stopped(state);
        let Some(l) = p.live.as_ref() else {
            return Ok(false);
        };
        let (conversation, session, run) = (l.conversation, l.session.clone(), l.run);
        let notice = match p.phase {
            Phase::Running => RUN_STOPPED,
            Phase::Idle => NO_RUN_STOPPED,
            Phase::Stopping => return Ok(true),
            _ => return Ok(false),
        };
        let (row, _revoked) = state
            .0
            .store
            .record_run_stop(conversation, notice, now(state))?;
        p.emit_row(state, conversation, row, Role::Notice, notice);
        if p.phase == Phase::Idle {
            return Ok(true);
        }
        p.set_phase(state, Phase::Stopping, Some(conversation));
        (session, run.expect("a running phase has its run"))
    };
    let (session, run) = session;
    state.0.panel.gates.pass(Gates::STOP_AFTER_CLAIM).await;
    // The run's own end, which the pump passes on, makes the panel idle:
    // `Settled` or `NotStarted` for it, or the session stopping. A running
    // phase always has its prompt queued ahead of this Stop, so one of
    // them comes (review P58-C1). The Stop names its run: if that run has
    // ended by the time the session takes it, it stops nothing, not a
    // later run (review P59-C1).
    session.stop_run(run).await;
    Ok(true)
}

/// End session: the next message starts a new conversation. Returns
/// whether a session was running.
pub(crate) async fn end_session(state: &AppState) -> bool {
    let claimed = {
        let mut p = panel(state);
        p.drop_stopped(state);
        if matches!(p.phase, Phase::Starting | Phase::Ending) {
            return false;
        }
        p.claim_end(state, None, "owner_ended", OWNER_ENDED)
    };
    match claimed {
        Some(c) => {
            ended(state, c).await;
            true
        }
        None => false,
    }
}

/// Binds a supervised batch to the assistant session running now
/// (DESIGN 5.3 point 3), under the panel's lock, which a panel Stop also
/// records under: the session's launch and its conversation's stop
/// generation are read, and the binding transaction checks them again
/// with the configuration revision. `None` when no session runs.
pub(crate) fn bind_supervised(
    state: &AppState,
    batch_id: &str,
) -> Result<Option<Result<(), ud_store::BindRefusal>>, StoreError> {
    let mut p = panel(state);
    p.drop_stopped(state);
    let Some((launch, conversation)) = p
        .live
        .as_ref()
        .filter(|l| l.session.stopping().is_none())
        .map(|l| (l.launch_id.clone(), l.conversation))
    else {
        return Ok(None);
    };
    let Some(generation) = state.0.store.stop_generation(conversation)? else {
        return Ok(None);
    };
    state
        .0
        .store
        .bind_delegation(batch_id, &launch, conversation, generation, now(state))
        .map(Some)
}

/// What a browser loads: the latest conversation as stored, the panel's
/// phase, and the sequence number of the last event it reflects.
pub(crate) fn snapshot(state: &AppState) -> Result<Value, WebError> {
    let p = panel(state);
    let store = &state.0.store;
    let (conversation, ended, rows) = match store.latest_conversation()? {
        None => (None, true, Vec::new()),
        Some(c) => (Some(c.id), c.ended_at.is_some(), store.transcript(c.id)?),
    };
    let context_full = rows
        .iter()
        .any(|r| r.role == Role::Notice && r.text == CONTEXT_FULL);
    let rows: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id,
                "role": r.role.as_str(),
                "text": r.text,
                "at": r.created_at.to_rfc3339(),
            })
        })
        .collect();
    Ok(json!({
        "seq": p.seq,
        "phase": p.phase.as_str(),
        "conversation": conversation,
        "ended": ended,
        "context_full": context_full,
        "rows": rows,
    }))
}

/// Ends session `id` when a new revision is saved or it has been idle too
/// long; returns once the session has stopped.
async fn watch(
    state: AppState,
    id: u64,
    rev: i64,
    session: Arc<Session>,
    mut revisions: Receiver<i64>,
) {
    let mut states = session.watch();
    let idle = state.0.panel.idle;
    let tick = (idle / 4).clamp(Duration::from_millis(20), Duration::from_secs(5));
    loop {
        let claimed = tokio::select! {
            r = revisions.recv() => {
                let changed = match r {
                    Ok(new) => new != rev,
                    // Missed some: the store says.
                    Err(RecvError::Lagged(_)) => state
                        .0
                        .store
                        .current_config()
                        .ok()
                        .flatten()
                        .is_none_or(|c| c.rev != rev),
                    Err(RecvError::Closed) => return,
                };
                if !changed {
                    continue;
                }
                state.0.panel.gates.pass(Gates::WATCH_REVISION).await;
                panel(&state).claim_end(&state, Some(id), "settings_changed", SETTINGS_ENDED)
            }
            r = states.changed() => {
                if r.is_err() || session.stopping().is_some() {
                    return;
                }
                continue;
            }
            () = tokio::time::sleep(tick) => {
                // Checked and claimed under the lock a message is admitted
                // under, so a message that came in time is not cut off
                // (review P57-C5).
                let mut p = panel(&state);
                let quiet = p.phase == Phase::Idle
                    && p.live.as_ref().is_some_and(|l| l.id == id && l.active.elapsed() >= idle);
                if !quiet {
                    continue;
                }
                let notice = format!("Session ended after {} without a message", span(idle));
                p.claim_end(&state, Some(id), "idle", &notice)
            }
        };
        if let Some(c) = claimed {
            ended(&state, c).await;
        }
        return;
    }
}

/// Requests and tokens of the current run (DESIGN 7.3).
#[derive(Default)]
struct Usage {
    requests: u64,
    tokens: u64,
    /// A reply reported no token count.
    unknown: bool,
}

impl Usage {
    fn notice(&self) -> String {
        let requests = match self.requests {
            1 => "1 provider request".to_owned(),
            n => format!("{n} provider requests"),
        };
        if self.unknown {
            format!("Reply took {requests}; the provider did not report all token usage")
        } else {
            format!("Reply took {requests}, {} tokens", self.tokens)
        }
    }
}

/// Passes on what session `id` reports, redacted, until it has stopped
/// and said why. Holds the key's guard until then.
async fn pump(
    state: AppState,
    id: u64,
    conversation: i64,
    mut events: UnboundedReceiver<SessionEvent>,
    key_use: KeyUse,
) {
    let mut stream: Option<StreamRedactor> = None;
    let mut usage = Usage::default();
    let gates = &state.0.panel.gates;
    while let Some(e) = events.recv().await {
        match &e {
            SessionEvent::Settled { .. } => gates.pass(Gates::PUMP_SETTLED).await,
            SessionEvent::Stopped(_) => gates.pass(Gates::PUMP_STOPPED).await,
            _ => {}
        }
        let mut p = panel(&state);
        let done = match e {
            SessionEvent::Run { event, .. } => on_event(
                &state,
                &mut p,
                conversation,
                &mut stream,
                &mut usage,
                &event,
            ),
            SessionEvent::Settled { run, .. } => {
                flush(&state, &mut p, conversation, &mut stream);
                let u = std::mem::take(&mut usage);
                let r = if u.requests > 0 {
                    p.row(&state, conversation, Role::Notice, &u.notice())
                } else {
                    Ok(())
                };
                p.run_ended(&state, id, run, conversation);
                r
            }
            SessionEvent::NotStarted { run, .. } => {
                let r = p.row(
                    &state,
                    conversation,
                    Role::Notice,
                    "The assistant did not accept the message",
                );
                p.run_ended(&state, id, run, conversation);
                r
            }
            SessionEvent::Stopped(r) => {
                flush(&state, &mut p, conversation, &mut stream);
                let done = state
                    .0
                    .store
                    .end_conversation(conversation, r.class, r.text, now(&state))
                    .map(|recorded| {
                        if let Some((row, _)) = recorded {
                            p.emit_row(&state, conversation, row, Role::Notice, r.text);
                        }
                    });
                if p.live_is(id) {
                    p.live = None;
                    if p.phase != Phase::Ending {
                        p.set_phase(&state, Phase::None, Some(conversation));
                    }
                }
                done
            }
            SessionEvent::DialogCancelled { .. } => Ok(()),
        };
        if let Err(e) = done {
            tracing::error!(error = %e, "could not record the assistant's output");
        }
    }
    gates.pass(Gates::PUMP_DONE).await;
    drop(key_use);
}

/// Sends what the message's stream still holds.
fn flush(state: &AppState, p: &mut Panel, conversation: i64, stream: &mut Option<StreamRedactor>) {
    if let Some(s) = stream.take() {
        let rest = s.finish();
        if !rest.is_empty() {
            p.emit(
                state,
                Some(conversation),
                json!({ "t": "delta", "text": rest }),
            );
        }
    }
}

fn on_event(
    state: &AppState,
    p: &mut Panel,
    conversation: i64,
    stream: &mut Option<StreamRedactor>,
    usage: &mut Usage,
    e: &Value,
) -> Result<(), StoreError> {
    let st = &state.0;
    let role = e.pointer("/message/role").and_then(Value::as_str);
    match e.get("type").and_then(Value::as_str) {
        Some("message_start") if role == Some("assistant") => {
            flush(state, p, conversation, stream);
            *stream = Some(StreamRedactor::new(st.redactor.clone()));
            p.emit(state, Some(conversation), json!({ "t": "start" }));
        }
        Some("message_update") => {
            let u = e.get("assistantMessageEvent");
            if u.and_then(|u| u.get("type")).and_then(Value::as_str) == Some("text_delta")
                && let Some(delta) = u.and_then(|u| u.get("delta")).and_then(Value::as_str)
            {
                let out = stream
                    .get_or_insert_with(|| StreamRedactor::new(st.redactor.clone()))
                    .push(delta);
                if !out.is_empty() {
                    p.emit(
                        state,
                        Some(conversation),
                        json!({ "t": "delta", "text": out }),
                    );
                }
            }
        }
        Some("message_end") if role == Some("assistant") => {
            flush(state, p, conversation, stream);
            let m = &e["message"];
            // One provider request per assistant message (DESIGN 7.3).
            usage.requests += 1;
            match m.pointer("/usage/totalTokens").and_then(Value::as_u64) {
                Some(n) => usage.tokens += n,
                None => usage.unknown = true,
            }
            let text = message_text(m);
            if !text.trim().is_empty() {
                // From the completed message, not from the stream.
                p.row(
                    state,
                    conversation,
                    Role::Assistant,
                    &st.redactor.redact(&text),
                )?;
            }
            if m.get("stopReason").and_then(Value::as_str) == Some("error") {
                let error = m
                    .get("errorMessage")
                    .and_then(Value::as_str)
                    .unwrap_or("The provider returned an error");
                let (class, detail) = classify(error);
                if class == "context_full" {
                    p.row(state, conversation, Role::Notice, CONTEXT_FULL)?;
                    p.emit(state, Some(conversation), json!({ "t": "context_full" }));
                } else {
                    let notice = format!(
                        "The provider returned an error ({class}): {}",
                        scrub(&st.redactor, &detail)
                    );
                    p.row(state, conversation, Role::Notice, &notice)?;
                }
            }
        }
        Some("tool_execution_start") => {
            let name = e.get("toolName").and_then(Value::as_str).unwrap_or("tool");
            let summary = tool_summary(name, e.get("args"));
            p.row(
                state,
                conversation,
                Role::Tool,
                &cut(&st.redactor.redact(&summary)),
            )?;
        }
        _ => {}
    }
    Ok(())
}

/// The text blocks of a message, in order.
fn message_text(m: &Value) -> String {
    m.get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|c| c.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|c| c.get("text").and_then(Value::as_str))
        .collect()
}

/// `name(key: value, …)`. Redacted whole afterwards, so a key is not cut
/// before it is found.
fn tool_summary(name: &str, args: Option<&Value>) -> String {
    let args = match args {
        Some(Value::Object(m)) => m
            .iter()
            // JSON, whose escapes the redactor reads (DESIGN 9.4).
            .map(|(k, v)| format!("{k}: {v}"))
            .collect::<Vec<_>>()
            .join(", "),
        Some(Value::Null) | None => String::new(),
        Some(v) => v.to_string(),
    };
    format!("{name}({args})")
}

/// Cuts a redacted tool summary.
fn cut(text: &str) -> String {
    if text.chars().count() <= TOOL_SUMMARY {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(TOOL_SUMMARY - 1).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ud_core::redact::{Redactor, SecretMatcher};

    /// A key in a tool's arguments is redacted however the summary
    /// escapes it: JSON escapes are what the redactor reads.
    #[test]
    fn tool_summary_keeps_keys_findable() {
        let clock = std::sync::Arc::new(ud_core::clock::TestClock::new(chrono::Utc::now()));
        let r = Redactor::new(clock);
        for key in [
            "sk-cafe\u{301}-0123456789abcdef",
            "sk-a\"b\\c\u{1b}-0123456789abcdef",
        ] {
            r.add(SecretMatcher::new(key));
            let s = tool_summary("ud_x", Some(&json!({ "note": key })));
            let out = r.redact(&s);
            assert!(!out.contains("0123456789"), "{s} -> {out}");
            assert!(out.contains("[REDACTED]"));
        }
    }

    #[test]
    fn idle_span() {
        assert_eq!(span(Duration::from_secs(15 * 60)), "15 minutes");
        assert_eq!(span(Duration::from_secs(90)), "90 seconds");
        assert_eq!(span(Duration::from_millis(600)), "600 ms");
    }

    #[test]
    fn usage_notice() {
        let u = Usage {
            requests: 2,
            tokens: 30,
            unknown: false,
        };
        assert_eq!(u.notice(), "Reply took 2 provider requests, 30 tokens");
        let u = Usage {
            requests: 1,
            tokens: 0,
            unknown: true,
        };
        assert_eq!(
            u.notice(),
            "Reply took 1 provider request; the provider did not report all token usage"
        );
    }
}
