//! One assistant session over an [`RpcClient`] (DESIGN 7.6). v1 never
//! queues: a message is accepted only while idle, and a run ends at
//! `agent_settled`. A prompt whose response does not come is never
//! re-sent: the session aborts and stops, saying the message may or may
//! not have been processed.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;

use crate::rpc::{Inbound, Outgoing, Response, RpcClient, RpcError};
use crate::startup::{Cleanup, Launch};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    Idle,
    /// A prompt is written and its response not yet received.
    Sending,
    Running,
    /// The prompt's response did not come; the session is stopping.
    Uncertain,
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SessionError {
    #[error("Assistant is busy")]
    Busy,
    #[error("Assistant stopped")]
    Stopped,
}

/// Why a session stopped; `class` is logged, `text` is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StopReason {
    pub class: &'static str,
    pub text: &'static str,
}

const STOPPED: &str = "Assistant stopped";

impl StopReason {
    const fn new(class: &'static str) -> StopReason {
        StopReason {
            class,
            text: STOPPED,
        }
    }
}

/// What the session reports, in order.
#[derive(Debug, Clone, PartialEq)]
pub enum SessionEvent {
    /// An event of run `run`, including events that arrived before the
    /// prompt's response.
    Run {
        run: u64,
        event: Value,
    },
    /// Run `run` settled.
    Settled {
        run: u64,
        aborted: bool,
    },
    /// The prompt was not accepted (`success: false`) or started no run.
    NotStarted {
        run: u64,
        error: Option<String>,
    },
    /// An extension dialog was cancelled.
    DialogCancelled {
        method: String,
    },
    Stopped(StopReason),
}

enum Cmd {
    /// The message and the run number it was given at submission.
    Send(
        String,
        u64,
        oneshot::Sender<Result<u64, SessionError>>,
        oneshot::Sender<Disposition>,
    ),
    /// Stop the given run, or whatever run is active.
    Stop(Option<u64>, oneshot::Sender<()>),
    End(oneshot::Sender<()>),
}

/// The handle; the session runs in its own task.
pub struct Session {
    cmds: mpsc::Sender<Cmd>,
    state: watch::Receiver<SessionState>,
    admission: Arc<Mutex<SessionState>>,
    answered: Arc<AtomicU64>,
    stopping: Arc<Mutex<Option<StopReason>>>,
    /// The last run number given.
    runs: AtomicU64,
}

/// A message [`Session::submit`] queued.
pub struct Submitted {
    /// The run its events carry.
    pub run: u64,
    reply: oneshot::Receiver<Result<u64, SessionError>>,
    disposition: Option<oneshot::Receiver<Disposition>>,
}

/// Pi's answer to a written prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disposition {
    /// It started a run.
    Started,
    /// Refused (`success: false`) or `handled` without a run.
    NotStarted,
}

impl Submitted {
    /// Once the prompt is written: its run, or why it was not.
    pub async fn written(self) -> Result<u64, SessionError> {
        self.reply.await.unwrap_or(Err(SessionError::Stopped))
    }

    /// Pi's answer to this prompt, given before any of its run's events
    /// are passed on; `None` when no answer is known (no response before
    /// the deadline, the child gone, a protocol error, a Stop while it
    /// was written). Taken once.
    pub fn disposition(&mut self) -> impl Future<Output = Option<Disposition>> + use<> {
        let rx = self.disposition.take();
        async move {
            match rx {
                Some(rx) => rx.await.ok(),
                None => None,
            }
        }
    }
}

fn lock(m: &Mutex<SessionState>) -> std::sync::MutexGuard<'_, SessionState> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Session {
    pub fn start(
        client: RpcClient,
        inbound: mpsc::UnboundedReceiver<Inbound>,
    ) -> (Session, mpsc::UnboundedReceiver<SessionEvent>) {
        Session::start_with(client, inbound, None)
    }

    /// A session over a started launch: when it stops, the launch is torn
    /// down in the order of [`crate::startup`] (the token retired, the child
    /// reaped and drained, the tool server drained, the directory removed)
    /// before `Stopped` is reported.
    pub fn start_launch(launch: Launch) -> (Session, mpsc::UnboundedReceiver<SessionEvent>) {
        Session::start_with(launch.client, launch.inbound, Some(launch.cleanup))
    }

    fn start_with(
        client: RpcClient,
        inbound: mpsc::UnboundedReceiver<Inbound>,
        cleanup: Option<Cleanup>,
    ) -> (Session, mpsc::UnboundedReceiver<SessionEvent>) {
        let (cmds, cmd_rx) = mpsc::channel(8);
        let (state_tx, state) = watch::channel(SessionState::Idle);
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let timeout = client.options().response_timeout;
        let stop_timeout = client.options().stop_timeout;
        let admission = Arc::new(Mutex::new(SessionState::Idle));
        let answered = Arc::new(AtomicU64::new(0));
        let stopping = Arc::new(Mutex::new(None));
        let driver = Driver {
            client,
            inbound,
            cmds: cmd_rx,
            events: ev_tx,
            state: state_tx,
            admission: admission.clone(),
            answered: answered.clone(),
            stopping: stopping.clone(),
            run: 0,
            timeout,
            stop_timeout,
            waiters: Vec::new(),
            cleanup,
        };
        tokio::spawn(driver.drive());
        (
            Session {
                cmds,
                state,
                admission,
                answered,
                stopping,
                runs: AtomicU64::new(0),
            },
            ev_rx,
        )
    }

    pub fn state(&self) -> SessionState {
        *self.state.borrow()
    }

    /// Whether Pi answered run `run`'s prompt, accepting or refusing it.
    /// Recorded before anything that follows from the answer is reported,
    /// and never for a response the session had given up on (DESIGN 7.6).
    pub fn answered(&self, run: u64) -> bool {
        self.answered.load(Ordering::SeqCst) >= run
    }

    /// Why the session is stopping, once it has begun to: decided before
    /// the child is shut down, so a caller can tell a session that is
    /// stopping by itself from one it is about to end.
    pub fn stopping(&self) -> Option<StopReason> {
        *self.stopping.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A receiver of state changes.
    pub fn watch(&self) -> watch::Receiver<SessionState> {
        self.state.clone()
    }

    /// Sends the owner's message: accepted only while idle (409 *Assistant
    /// is busy* otherwise). Returns the run number its events carry, once
    /// the prompt is written.
    pub async fn send(&self, message: String) -> Result<u64, SessionError> {
        self.submit(message)?.written().await
    }

    /// Admits and queues the owner's message without waiting: the queued
    /// prompt is ahead of any command sent after this returns, a Stop
    /// included (review P58-C2). The run number is given here.
    ///
    /// Whether it is accepted is decided here, at submission, under the
    /// lock the session's own state changes take: a message sent before a
    /// run or a Stop has ended is refused however the session's task is
    /// scheduled (review P42-C1).
    pub fn submit(&self, message: String) -> Result<Submitted, SessionError> {
        let (tx, rx) = oneshot::channel();
        let (dtx, drx) = oneshot::channel();
        // Admitting and queueing happen together, with nothing to wait for
        // in between, so a caller that goes away cannot leave the session
        // reserved with no message queued (review P43-C1).
        let mut a = lock(&self.admission);
        match *a {
            SessionState::Idle => {}
            SessionState::Stopped => return Err(SessionError::Stopped),
            _ => return Err(SessionError::Busy),
        }
        let permit = match self.cmds.try_reserve() {
            Ok(p) => p,
            // Commands are still waiting for the session's task.
            Err(mpsc::error::TrySendError::Full(())) => return Err(SessionError::Busy),
            Err(mpsc::error::TrySendError::Closed(())) => return Err(SessionError::Stopped),
        };
        *a = SessionState::Sending;
        let run = self.runs.fetch_add(1, Ordering::SeqCst) + 1;
        permit.send(Cmd::Send(message, run, tx, dtx));
        Ok(Submitted {
            run,
            reply: rx,
            disposition: Some(drx),
        })
    }

    /// Assistant Stop: ends the current run, not the session (unless the
    /// run does not settle in time). Returns once the run has ended.
    pub async fn stop(&self) {
        self.stop_target(None).await;
    }

    /// Stop for run `run` only: if that run has already ended when the
    /// session takes the command, nothing is aborted, so a Stop that
    /// arrives late cannot end a later run (review P59-C1).
    pub async fn stop_run(&self, run: u64) {
        self.stop_target(Some(run)).await;
    }

    async fn stop_target(&self, run: Option<u64>) {
        let (tx, rx) = oneshot::channel();
        if self.cmds.send(Cmd::Stop(run, tx)).await.is_ok() {
            let _ = rx.await;
        }
    }

    /// End session: stops the child.
    pub async fn end(&self) {
        let (tx, rx) = oneshot::channel();
        if self.cmds.send(Cmd::End(tx)).await.is_ok() {
            let _ = rx.await;
        }
    }
}

struct Driver {
    client: RpcClient,
    inbound: mpsc::UnboundedReceiver<Inbound>,
    cmds: mpsc::Receiver<Cmd>,
    events: mpsc::UnboundedSender<SessionEvent>,
    state: watch::Sender<SessionState>,
    /// The state messages are admitted against; shared with [`Session`].
    admission: Arc<Mutex<SessionState>>,
    /// The last run whose prompt Pi answered; see [`Session::answered`].
    answered: Arc<AtomicU64>,
    /// See [`Session::stopping`].
    stopping: Arc<Mutex<Option<StopReason>>>,
    run: u64,
    timeout: Duration,
    stop_timeout: Duration,
    /// Stop and End calls answered when the current wait ends.
    waiters: Vec<oneshot::Sender<()>>,
    /// The launch's tool server and directory, torn down with the child.
    cleanup: Option<Cleanup>,
}

/// A prompt written and not yet answered.
struct Sending {
    run: u64,
    response: oneshot::Receiver<Response>,
    deadline: Instant,
    /// Events that arrived before the response (DESIGN 7.6).
    early: Vec<Value>,
    disposition: oneshot::Sender<Disposition>,
}

/// What ends a wait.
enum Next {
    Inbound(Option<Inbound>),
    Response(Result<Response, oneshot::error::RecvError>),
    Deadline,
    Cmd(Option<Cmd>),
}

/// What a write that took commands meanwhile came to.
enum Written {
    Done(Result<Option<oneshot::Receiver<Response>>, RpcError>),
    /// End was asked for, or the handle is gone: stop now.
    Ended,
}

/// What a prompt's response means (DESIGN 7.6).
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Started,
    /// `handled`, or refused: no run.
    NotStarted,
    /// `queued` or anything else: v1 never queues, so the session stops.
    Protocol,
}

fn outcome(r: &Response) -> Outcome {
    match (r.success, r.data.get("disposition").and_then(Value::as_str)) {
        (true, Some("started")) => Outcome::Started,
        (true, Some("handled")) | (false, _) => Outcome::NotStarted,
        _ => Outcome::Protocol,
    }
}

fn is_settled(v: &Value) -> Option<bool> {
    (v.get("type").and_then(Value::as_str) == Some("agent_settled"))
        .then(|| v.get("aborted").and_then(Value::as_bool) == Some(true))
}

fn queue_not_empty(v: &Value) -> bool {
    v.get("type").and_then(Value::as_str) == Some("queue_update")
        && ["steering", "followUp"].iter().any(|k| {
            v.get(k)
                .and_then(Value::as_array)
                .is_some_and(|a| !a.is_empty())
        })
}

impl Driver {
    /// Publishes `s`, then admits against it: a message is accepted only
    /// once the session really is idle (review P42-C1).
    fn set(&self, s: SessionState) {
        self.state.send_replace(s);
        *lock(&self.admission) = s;
    }

    fn emit(&self, e: SessionEvent) {
        let _ = self.events.send(e);
    }

    /// A command that arrives while a stop or an uncertain prompt is being
    /// waited for. A message cannot be among them: `Session::send` admits
    /// only while idle (review P42-C1); one would be refused. Returns true
    /// if the session must end now.
    fn busy_cmd(&mut self, c: Option<Cmd>) -> bool {
        match c {
            Some(Cmd::Send(_, _, reply, _)) => {
                let _ = reply.send(Err(SessionError::Busy));
                false
            }
            Some(Cmd::Stop(_, reply)) => {
                self.waiters.push(reply);
                false
            }
            Some(Cmd::End(reply)) => {
                self.waiters.push(reply);
                true
            }
            None => true,
        }
    }

    fn release_waiters(&mut self) {
        for w in self.waiters.drain(..) {
            let _ = w.send(());
        }
    }

    async fn drive(mut self) {
        let mut sending: Option<Sending> = None;
        let mut running: Option<u64> = None;
        loop {
            // The response, then the deadline, before anything else: a
            // child that keeps sending events cannot hold them off (review
            // P42-C4).
            let next = match sending.as_mut() {
                // Checked before each event too, not only by the select.
                Some(p) if Instant::now() >= p.deadline => Next::Deadline,
                Some(p) => tokio::select! {
                    biased;
                    r = &mut p.response => Next::Response(r),
                    () = tokio::time::sleep_until(p.deadline) => Next::Deadline,
                    c = self.cmds.recv() => Next::Cmd(c),
                    i = self.inbound.recv() => Next::Inbound(i),
                },
                None => tokio::select! {
                    i = self.inbound.recv() => Next::Inbound(i),
                    c = self.cmds.recv() => Next::Cmd(c),
                },
            };
            match next {
                Next::Cmd(None) => {
                    self.stop_child(StopReason::new("session_ended")).await;
                    return;
                }
                Next::Cmd(Some(Cmd::Send(message, run, reply, disposition))) => {
                    // `Session::send` admits only while idle, so this does
                    // not happen. Were it to, the admission state would
                    // still say busy until the run ends: nothing wedges.
                    if sending.is_some() || running.is_some() {
                        let _ = reply.send(Err(SessionError::Busy));
                        continue;
                    }
                    self.run = run;
                    self.set(SessionState::Sending);
                    let (written, stop) = self
                        .write_taking_cmds(Outgoing::Prompt { message }, Some(run))
                        .await;
                    let written = match written {
                        Written::Ended => {
                            let _ = reply.send(Err(SessionError::Stopped));
                            self.stop_child(StopReason::new("session_ended")).await;
                            return;
                        }
                        Written::Done(r) => r,
                    };
                    match written {
                        Ok(Some(response)) => {
                            let p = Sending {
                                run,
                                response,
                                deadline: Instant::now() + self.timeout,
                                early: Vec::new(),
                                disposition,
                            };
                            let _ = reply.send(Ok(run));
                            if stop {
                                // Stop arrived while the prompt was written.
                                if !self.abort_and_wait(Some(p), Some(run)).await {
                                    return;
                                }
                                self.set(SessionState::Idle);
                                self.release_waiters();
                            } else {
                                sending = Some(p);
                            }
                        }
                        // Cut off mid-record: Pi was killed before stdin
                        // closed, but nothing is claimed about the message
                        // (review P43-C2).
                        Err(RpcError::Interrupted) => {
                            let _ = reply.send(Err(SessionError::Stopped));
                            self.stop_child(StopReason {
                                class: "prompt_write_interrupted",
                                text: "The last message may or may not have been processed",
                            })
                            .await;
                            return;
                        }
                        _ => {
                            let _ = reply.send(Err(SessionError::Stopped));
                            self.stop_child(StopReason::new("pi_write_failed")).await;
                            return;
                        }
                    }
                }
                Next::Cmd(Some(Cmd::Stop(target, reply))) => {
                    self.waiters.push(reply);
                    let run = running.or(sending.as_ref().map(|s| s.run));
                    if run.is_some() && target.is_none_or(|t| Some(t) == run) {
                        if !self.abort_and_wait(sending.take(), run).await {
                            return;
                        }
                        running = None;
                        self.set(SessionState::Idle);
                    }
                    self.release_waiters();
                }
                Next::Cmd(Some(Cmd::End(reply))) => {
                    self.waiters.push(reply);
                    self.stop_child(StopReason::new("session_ended")).await;
                    return;
                }
                Next::Deadline => {
                    // No response: the prompt may or may not have been
                    // accepted. Never re-sent (DESIGN 7.6).
                    self.set(SessionState::Uncertain);
                    let p = sending.take().expect("waiting");
                    self.uncertain(p).await;
                    return;
                }
                Next::Response(Err(_)) => {
                    // The child is gone; `Closed` follows on inbound.
                    sending = None;
                }
                Next::Response(Ok(r)) => {
                    let p = sending.take().expect("waiting");
                    let o = outcome(&r);
                    if o != Outcome::Protocol {
                        self.answered.store(p.run, Ordering::SeqCst);
                    }
                    match o {
                        Outcome::Started => {
                            let _ = p.disposition.send(Disposition::Started);
                            self.set(SessionState::Running);
                            running = Some(p.run);
                            for e in p.early {
                                if self.on_run_event(p.run, e, &mut running).await {
                                    return;
                                }
                            }
                        }
                        Outcome::NotStarted => {
                            let _ = p.disposition.send(Disposition::NotStarted);
                            for e in p.early {
                                self.emit(SessionEvent::Run {
                                    run: p.run,
                                    event: e,
                                });
                            }
                            self.emit(SessionEvent::NotStarted {
                                run: p.run,
                                error: r.error,
                            });
                            self.set(SessionState::Idle);
                        }
                        Outcome::Protocol => {
                            // Decided now, before the abort is written
                            // (review P58-C5).
                            self.decide(StopReason::new("protocol_queued"));
                            // Takes commands too: End is not held up
                            // behind a stalled write (review P44-C1).
                            let _ = self.write_taking_cmds(Outgoing::Abort, None).await;
                            self.stop_child(StopReason::new("protocol_queued")).await;
                            return;
                        }
                    }
                }
                Next::Inbound(None) => {
                    self.stop_child(StopReason::new("pi_exited")).await;
                    return;
                }
                Next::Inbound(Some(i)) => match i {
                    Inbound::Closed(c) => {
                        self.stop_child(StopReason::new(c.class())).await;
                        return;
                    }
                    Inbound::Unclaimed { .. } => {}
                    Inbound::DialogCancelled { method } => {
                        self.emit(SessionEvent::DialogCancelled { method });
                    }
                    Inbound::Event(e) => {
                        if queue_not_empty(&e) {
                            self.stop_child(StopReason::new("protocol_queue_not_empty"))
                                .await;
                            return;
                        }
                        if let Some(p) = sending.as_mut() {
                            p.early.push(e);
                        } else if let Some(run) = running
                            && self.on_run_event(run, e, &mut running).await
                        {
                            return;
                        }
                        // Outside a run there is nothing to attribute it to.
                    }
                },
            }
        }
    }

    /// Passes on a run's event; returns true if the session stopped.
    async fn on_run_event(&mut self, run: u64, e: Value, running: &mut Option<u64>) -> bool {
        if queue_not_empty(&e) {
            self.stop_child(StopReason::new("protocol_queue_not_empty"))
                .await;
            return true;
        }
        let settled = is_settled(&e);
        self.emit(SessionEvent::Run { run, event: e });
        if let Some(aborted) = settled {
            self.emit(SessionEvent::Settled { run, aborted });
            *running = None;
            self.set(SessionState::Idle);
        }
        false
    }

    /// Assistant Stop: `abort`, then up to the timeout for `agent_settled`.
    /// The run ends there, whether or not `abort`'s response has come (it
    /// can come after; it is then discarded). Messages sent meanwhile are
    /// refused. Returns false if the session stopped instead.
    /// Writes `out` while taking commands, since stdin may be slow (reviews
    /// P41-C1, P43): a message is refused (none can be admitted while a
    /// write is under way), Stop is answered when the current wait ends,
    /// and End ends the wait at once. Returns whether a Stop came.
    /// `prompt` is the run whose prompt is being written, if it is one: a
    /// Stop for another run is answered at once and stops nothing.
    async fn write_taking_cmds(&mut self, out: Outgoing, prompt: Option<u64>) -> (Written, bool) {
        let mut stop = false;
        let send = self.client.send(out);
        tokio::pin!(send);
        let w = loop {
            tokio::select! {
                r = &mut send => break Written::Done(r),
                c = self.cmds.recv() => match c {
                    Some(Cmd::Send(_, _, reply, _)) => {
                        let _ = reply.send(Err(SessionError::Busy));
                    }
                    Some(Cmd::Stop(target, reply)) => {
                        if prompt.is_some() && target.is_some_and(|t| Some(t) != prompt) {
                            let _ = reply.send(());
                        } else {
                            self.waiters.push(reply);
                            stop = true;
                        }
                    }
                    Some(Cmd::End(reply)) => {
                        self.waiters.push(reply);
                        break Written::Ended;
                    }
                    None => break Written::Ended,
                },
            }
        };
        (w, stop)
    }

    async fn abort_and_wait(&mut self, sending: Option<Sending>, run: Option<u64>) -> bool {
        match self.write_taking_cmds(Outgoing::Abort, None).await.0 {
            Written::Ended => {
                self.stop_child(StopReason::new("session_ended")).await;
                return false;
            }
            Written::Done(Err(_)) => {
                self.stop_child(StopReason::new("pi_write_failed")).await;
                return false;
            }
            Written::Done(Ok(_)) => {}
        }
        if !self.settle_after_abort(sending, run).await {
            if self.state.borrow().ne(&SessionState::Stopped) {
                self.stop_child(StopReason::new("session_ended")).await;
            }
            return false;
        }
        true
    }

    /// After `abort`: up to the timeout for `agent_settled`. Returns false
    /// if the session stopped instead.
    async fn settle_after_abort(&mut self, mut sending: Option<Sending>, run: Option<u64>) -> bool {
        let run = run.unwrap_or(self.run);
        let deadline = Instant::now() + self.stop_timeout;
        loop {
            // Checked before each event too, not only by the select.
            if Instant::now() >= deadline {
                self.stop_child(StopReason::new("stop_not_settled")).await;
                return false;
            }
            let next = match sending.as_mut() {
                // The response, then the deadline, before commands and
                // events, so neither can hold off the timeout (review
                // P42-C4).
                Some(p) => tokio::select! {
                    biased;
                    r = &mut p.response => Next::Response(r),
                    () = tokio::time::sleep_until(deadline) => Next::Deadline,
                    c = self.cmds.recv() => Next::Cmd(c),
                    i = self.inbound.recv() => Next::Inbound(i),
                },
                None => tokio::select! {
                    biased;
                    () = tokio::time::sleep_until(deadline) => Next::Deadline,
                    c = self.cmds.recv() => Next::Cmd(c),
                    i = self.inbound.recv() => Next::Inbound(i),
                },
            };
            match next {
                Next::Cmd(c) => {
                    if self.busy_cmd(c) {
                        self.stop_child(StopReason::new("session_ended")).await;
                        return false;
                    }
                }
                Next::Deadline => {
                    self.stop_child(StopReason::new("stop_not_settled")).await;
                    return false;
                }
                Next::Response(Err(_)) => {
                    // The child is gone; `Closed` follows on inbound.
                    sending = None;
                }
                Next::Response(Ok(r)) => {
                    let p = sending.take().expect("waiting");
                    // The same judgement as without Stop (review P40-C3).
                    let o = outcome(&r);
                    if o == Outcome::Protocol {
                        self.stop_child(StopReason::new("protocol_queued")).await;
                        return false;
                    }
                    self.answered.store(p.run, Ordering::SeqCst);
                    for e in p.early {
                        if let Some(aborted) = is_settled(&e) {
                            self.emit(SessionEvent::Run { run, event: e });
                            self.emit(SessionEvent::Settled { run, aborted });
                            return true;
                        }
                        self.emit(SessionEvent::Run { run, event: e });
                    }
                    if o == Outcome::NotStarted {
                        self.emit(SessionEvent::NotStarted {
                            run,
                            error: r.error,
                        });
                        return true;
                    }
                }
                Next::Inbound(None) => {
                    self.stop_child(StopReason::new("pi_exited")).await;
                    return false;
                }
                Next::Inbound(Some(Inbound::Closed(c))) => {
                    self.stop_child(StopReason::new(c.class())).await;
                    return false;
                }
                Next::Inbound(Some(Inbound::Event(e))) => {
                    if queue_not_empty(&e) {
                        self.stop_child(StopReason::new("protocol_queue_not_empty"))
                            .await;
                        return false;
                    }
                    if let Some(p) = sending.as_mut() {
                        p.early.push(e);
                        continue;
                    }
                    let settled = is_settled(&e);
                    self.emit(SessionEvent::Run { run, event: e });
                    if let Some(aborted) = settled {
                        self.emit(SessionEvent::Settled { run, aborted });
                        return true;
                    }
                }
                Next::Inbound(Some(Inbound::DialogCancelled { method })) => {
                    self.emit(SessionEvent::DialogCancelled { method });
                }
                Next::Inbound(Some(Inbound::Unclaimed { .. })) => {}
            }
        }
    }

    /// The prompt's response did not come: `abort` (never the prompt
    /// again), wait up to the timeout for its response and any
    /// `agent_settled`, then stop the child. Events already buffered are
    /// passed on, and a settlement among them counts (review P40-C6).
    async fn uncertain(&mut self, p: Sending) {
        // It ends in stopping the child, whatever comes meanwhile.
        self.decide(StopReason {
            class: "prompt_response_timeout",
            text: "The last message may or may not have been processed",
        });
        let run = p.run;
        let mut settled = false;
        for e in p.early {
            let s = is_settled(&e);
            self.emit(SessionEvent::Run { run, event: e });
            if let Some(aborted) = s {
                settled = true;
                self.emit(SessionEvent::Settled { run, aborted });
            }
        }
        let deadline = Instant::now() + self.timeout;
        let (mut abort, ended) = match self.write_taking_cmds(Outgoing::Abort, None).await.0 {
            Written::Ended => (None, true),
            Written::Done(r) => (r.ok().flatten(), false),
        };
        let mut prompt = Some(p.response);
        while !ended && (abort.is_some() || !settled) {
            if Instant::now() >= deadline {
                break;
            }
            let next = tokio::select! {
                biased;
                r = async { abort.as_mut().expect("guarded").await }, if abort.is_some() => {
                    abort = None;
                    Next::Response(r)
                }
                // A late prompt response is discarded.
                _ = async { prompt.as_mut().expect("guarded").await }, if prompt.is_some() => {
                    prompt = None;
                    continue;
                }
                () = tokio::time::sleep_until(deadline) => Next::Deadline,
                c = self.cmds.recv() => Next::Cmd(c),
                i = self.inbound.recv() => Next::Inbound(i),
            };
            match next {
                Next::Deadline | Next::Inbound(None) | Next::Inbound(Some(Inbound::Closed(_))) => {
                    break;
                }
                Next::Cmd(c) => {
                    if self.busy_cmd(c) {
                        break;
                    }
                }
                Next::Inbound(Some(Inbound::Event(e))) => {
                    let s = is_settled(&e);
                    self.emit(SessionEvent::Run { run, event: e });
                    if let Some(aborted) = s {
                        settled = true;
                        self.emit(SessionEvent::Settled { run, aborted });
                    }
                }
                _ => {}
            }
        }
        self.stop_child(StopReason {
            class: "prompt_response_timeout",
            text: "The last message may or may not have been processed",
        })
        .await;
    }

    /// The session will stop for `reason`, unless it has already decided
    /// to for another: [`Session::stopping`] says so from now on.
    fn decide(&self, reason: StopReason) {
        self.stopping
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_or_insert(reason);
    }

    async fn stop_child(&mut self, reason: StopReason) {
        self.decide(reason);
        let cleanup = self.cleanup.take();
        if let Some(c) = &cleanup {
            c.retire();
        }
        self.client.shutdown().await;
        if let Some(c) = cleanup {
            c.finish().await;
        }
        self.set(SessionState::Stopped);
        self.emit(SessionEvent::Stopped(reason));
        self.release_waiters();
    }
}
