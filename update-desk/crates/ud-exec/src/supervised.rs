//! Supervised runs (DESIGN 5.3; PLAN Task 21): `ud_step_next` advances a
//! batch delegated to one assistant launch by at most one step per call,
//! through the same per-step machinery as [`crate::run_batch`]. The
//! executor chooses the step; the assistant never names one.
//!
//! A call is admitted in one transaction, and its unit of work starts in a
//! task the desk owns with no `await` between the two. A cancelled call, a
//! closed socket or an ended session never leaves an admitted request
//! without its task, and the task always finishes its unit and writes the
//! answer. Stop revokes future authority; it never cancels a task. A task
//! that fails (a store error, or a panic) keeps its registry entry, which
//! is responsible for the unit until its cleanup commits; the sweep
//! retries that cleanup.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use chrono::{DateTime, Utc};
use tokio::sync::oneshot;
use ud_adapters::fetch::HttpFetch;
use ud_adapters::transport::Transport;
use ud_adapters::upstream::Endpoints;
use ud_core::canonical::hex;
use ud_core::clock::Clock;
use ud_store::{
    Admission, AdmitRefusal, HandBack, OpenRequest, Ownership, Store, StoreError, SupervisedLink,
};

use crate::{
    ExecContext, ExecError, Mode, Prepared, Scrubbed, StepEnd, dispatch_step, finalize, host_of,
    load, prepare, recover_item, refusal, resources, settle, verify_item,
};

/// Where a unit is: a test can stop it there, as a crash or a panic would.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// The ownership transaction committed.
    Owned,
    /// The dispatch committed; the step has not started.
    Dispatched,
    /// The step's exit 0 is recorded.
    Exited,
    /// Verification began.
    Verifying,
    /// The item settled; the answer is not written yet.
    Settled,
    /// The handback, with its answer, committed.
    HandedBack,
}

/// Called at each [`Stage`]; nothing outside tests sets one.
#[derive(Clone, Default)]
pub struct Hook(Option<Arc<dyn Fn(Stage) + Send + Sync>>);

impl Hook {
    pub(crate) fn at(&self, stage: Stage) {
        if let Some(f) = &self.0 {
            f(stage);
        }
    }
}

/// What a supervisor runs steps with: the server's own handles.
pub struct SupervisorConfig {
    pub store: Arc<Store>,
    pub transport: Arc<dyn Transport>,
    pub fetch: Arc<dyn HttpFetch>,
    pub endpoints: Endpoints,
    pub clock: Arc<dyn Clock>,
    /// Applied to step output and every detail before it is stored.
    pub redact: Arc<dyn Fn(&str) -> String + Send + Sync>,
    pub step_timeout: Duration,
    pub probe_timeout: Duration,
    /// The executor lease while a unit owns an item.
    pub lease: Duration,
}

/// A unit the registry is responsible for.
struct Unit {
    request_id: String,
    unit: String,
    /// The task ended without its answer: the batch is blocked until the
    /// cleanup commits.
    failed: bool,
}

/// The desk's supervisor: one per server, shared by every launch.
pub struct Supervisor {
    cfg: SupervisorConfig,
    hook: Hook,
    /// Units by batch.
    units: Mutex<HashMap<String, Unit>>,
}

/// What `ud_step_next` gets back at once.
#[derive(Debug)]
pub enum StepStart {
    /// Admitted: the unit's answer when it is written, or `Err` if its task
    /// failed.
    Started(oneshot::Receiver<Result<String, ()>>),
    /// Seen before: its stored answer.
    Answered(String),
    /// Seen before and still in flight.
    InFlight,
    /// Another request of the batch is in flight, or its last unit failed
    /// and is not cleaned up yet.
    Busy,
    Refused(AdmitRefusal),
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn unit_id() -> String {
    let mut b = [0u8; 8];
    let _ = getrandom::fill(&mut b);
    format!("unit-{}", hex(&b))
}

/// An interrupted request's message, by what it had persisted.
pub(crate) fn interrupted_text(r: &OpenRequest) -> &'static str {
    match (&r.item_id, r.dispatch_id) {
        (None, _) => "The desk stopped before this request took an item: no step was dispatched.",
        (Some(_), None) => {
            "The desk stopped before this request's step was dispatched: no step was dispatched."
        }
        (Some(_), Some(_)) => {
            "The desk stopped while this request's step ran or was checked. It was not run \
             again; the item's state says how it ended."
        }
    }
}

/// How a unit ended, before its answer is written.
enum Ended {
    /// Answered by the store already.
    Answered(String),
    /// To answer from the persisted state: the result and its message.
    Result(&'static str, String),
}

impl Supervisor {
    pub fn new(cfg: SupervisorConfig) -> Arc<Supervisor> {
        Arc::new(Supervisor {
            cfg,
            hook: Hook::default(),
            units: Mutex::new(HashMap::new()),
        })
    }

    /// A supervisor that calls `hook` at each stage of a unit.
    #[doc(hidden)]
    pub fn with_hook(cfg: SupervisorConfig, hook: Arc<dyn Fn(Stage) + Send + Sync>) -> Arc<Self> {
        Arc::new(Supervisor {
            cfg,
            hook: Hook(Some(hook)),
            units: Mutex::new(HashMap::new()),
        })
    }

    fn ctx(&self) -> ExecContext<'_> {
        ExecContext {
            store: &self.cfg.store,
            transport: &*self.cfg.transport,
            fetch: &*self.cfg.fetch,
            endpoints: &self.cfg.endpoints,
            clock: &*self.cfg.clock,
            redact: &*self.cfg.redact,
            step_timeout: self.cfg.step_timeout,
            probe_timeout: self.cfg.probe_timeout,
            lease: self.cfg.lease,
            poll: Duration::from_millis(100),
        }
    }

    /// Whether a failed unit of `batch_id` waits for its cleanup.
    pub fn blocked(&self, batch_id: &str) -> bool {
        lock(&self.units).get(batch_id).is_some_and(|u| u.failed)
    }

    /// `ud_step_next {batch_id}` from `launch_id`, Pi's tool call `call_id`
    /// (DESIGN 5.3 points 4-6). Admission and the unit's start happen here,
    /// with no `await`; a started unit's answer arrives on the receiver.
    pub fn step_next(
        self: &Arc<Self>,
        launch_id: &str,
        batch_id: &str,
        call_id: &str,
    ) -> Result<StepStart, StoreError> {
        let request_id = format!("{launch_id}/{call_id}");
        let store = &self.cfg.store;
        let mut units = lock(&self.units);
        // A unit is responsible for its batch until its task's completion
        // has been handled, even after its answer committed, and a failed
        // one until its cleanup commits (review P84-C1). Meanwhile a request
        // seen before still reads, as admission would read it, and anything
        // else is busy.
        if units.contains_key(batch_id) {
            return Ok(match store.seen_request(&request_id)? {
                Some((b, _)) if b != batch_id => StepStart::Refused(AdmitRefusal::Conflict),
                Some((_, Some(a))) => StepStart::Answered(a),
                Some((_, None)) => StepStart::InFlight,
                None => StepStart::Busy,
            });
        }
        let at = self.cfg.clock.now_utc();
        match store.admit_step_request(&request_id, batch_id, launch_id, at)? {
            Admission::Seen(Some(a)) => Ok(StepStart::Answered(a)),
            Admission::Seen(None) => Ok(StepStart::InFlight),
            Admission::Busy => Ok(StepStart::Busy),
            Admission::Refused(r) => Ok(StepStart::Refused(r)),
            Admission::Admitted => {
                let unit = unit_id();
                units.insert(
                    batch_id.to_owned(),
                    Unit {
                        request_id: request_id.clone(),
                        unit: unit.clone(),
                        failed: false,
                    },
                );
                let (tx, rx) = oneshot::channel();
                let sv = self.clone();
                let batch = batch_id.to_owned();
                let inner = tokio::spawn(run_unit(
                    self.clone(),
                    request_id,
                    batch.clone(),
                    launch_id.to_owned(),
                    unit.clone(),
                ));
                tokio::spawn(async move {
                    let result = inner.await;
                    let mut units = lock(&sv.units);
                    // Only this unit's own entry is ever touched.
                    let mine = units.get(&batch).is_some_and(|u| u.unit == unit);
                    let answer = match result {
                        Ok(Ok(a)) => {
                            if mine {
                                units.remove(&batch);
                            }
                            Ok(a)
                        }
                        // A store error or a panic: the entry stays, failed.
                        _ => {
                            if mine && let Some(u) = units.get_mut(&batch) {
                                u.failed = true;
                            }
                            Err(())
                        }
                    };
                    drop(units);
                    let _ = tx.send(answer);
                });
                Ok(StepStart::Started(rx))
            }
        }
    }

    /// The per-minute sweep (DESIGN 5.3 point 8): items lapsed between
    /// steps settle, and the cleanup of each failed unit is tried again.
    pub async fn sweep(&self) -> Result<(), ExecError> {
        let ctx = self.ctx();
        ctx.store.sweep_supervised(ctx.clock.now_utc())?;
        let failed: Vec<(String, String, String)> = lock(&self.units)
            .iter()
            .filter(|(_, u)| u.failed)
            .map(|(b, u)| (b.clone(), u.request_id.clone(), u.unit.clone()))
            .collect();
        for (batch, request_id, unit) in failed {
            if self.cleanup(&ctx, &batch, &request_id, &unit).await.is_ok() {
                let mut units = lock(&self.units);
                if units
                    .get(&batch)
                    .is_some_and(|u| u.failed && u.request_id == request_id)
                {
                    units.remove(&batch);
                }
            }
        }
        Ok(())
    }

    /// A failed unit's cleanup: startup recovery for what it persisted,
    /// scoped to its request and item (DESIGN 5.3 point 6).
    async fn cleanup(
        &self,
        ctx: &ExecContext<'_>,
        batch: &str,
        request_id: &str,
        unit: &str,
    ) -> Result<(), ExecError> {
        let open = ctx
            .store
            .open_requests()?
            .into_iter()
            .find(|r| r.request_id == request_id);
        if let Some(item) = open.as_ref().and_then(|r| r.item_id.as_deref())
            && let Some((row, resume)) = ctx
                .store
                .interrupted_items()?
                .into_iter()
                .find(|(x, _)| x.batch_id == batch && x.item_id == item)
            && row.task_owner.as_deref() == Some(unit)
        {
            recover_item(ctx, &row, resume).await?;
        }
        let now = ctx.clock.now_utc();
        let expired = load(ctx.store, batch).is_ok_and(|(s, _)| now >= s.expires_at);
        finalize(ctx.store, batch, expired)?;
        if let Some(r) = &open {
            ctx.store
                .interrupt_request(request_id, interrupted_text(r), now)?;
        }
        Ok(())
    }
}

/// One unit: ownership, at most one step, and its settlement or handback;
/// then the answer.
async fn run_unit(
    sv: Arc<Supervisor>,
    request_id: String,
    batch_id: String,
    launch_id: String,
    unit: String,
) -> Result<String, ExecError> {
    let ctx = sv.ctx();
    let b = batch_id.as_str();
    let link = SupervisedLink {
        request_id: &request_id,
        launch_id: &launch_id,
    };
    let mode = Mode::Supervised(link, &sv.hook);
    let mut expires = None;
    let done = match advance(&sv, &ctx, b, &request_id, &unit, mode, &mut expires).await {
        Ok(d) => d,
        Err(ExecError::LostItem { state, .. }) => Ended::Result(
            "lost",
            format!("Something else moved the item (now {state}); this call stopped acting on it."),
        ),
        Err(ExecError::HashMismatch) => Ended::Result(
            "refused",
            "The stored snapshot no longer matches its hash; nothing more was dispatched.".into(),
        ),
        Err(e) => return Err(e),
    };
    match done {
        Ended::Answered(a) => Ok(a),
        Ended::Result(result, message) => {
            let now = ctx.clock.now_utc();
            if let Some(e) = expires {
                finalize(ctx.store, b, now >= e)?;
            }
            sv.hook.at(Stage::Settled);
            match ctx
                .store
                .answer_request(&request_id, result, &message, now)?
            {
                Some(a) => Ok(a),
                None => Ok(ctx
                    .store
                    .step_request(&request_id)?
                    .and_then(|(_, a)| a)
                    .unwrap_or_default()),
            }
        }
    }
}

async fn advance(
    sv: &Supervisor,
    ctx: &ExecContext<'_>,
    b: &str,
    request_id: &str,
    unit: &str,
    mode: Mode<'_>,
    expires: &mut Option<DateTime<Utc>>,
) -> Result<Ended, ExecError> {
    let store = &Scrubbed(ctx);
    let now = || ctx.clock.now_utc();
    let (snap, sha) = load(ctx.store, b)?;
    *expires = Some(snap.expires_at);
    let items: Vec<(String, Vec<String>)> = snap
        .items
        .iter()
        .map(|it| (it.item_id.clone(), resources(it)))
        .collect();
    let lease = chrono::Duration::from_std(ctx.lease).unwrap_or(chrono::Duration::minutes(5));
    let (item_id, idx, claimed) =
        match ctx
            .store
            .take_step_item(request_id, b, unit, &items, now() + lease, now())?
        {
            Ownership::Answered(a) => return Ok(Ended::Answered(a)),
            Ownership::Claimed { item_id } => (item_id, 0, true),
            Ownership::TakenOver {
                item_id,
                step_index,
            } => (item_id, usize::try_from(step_index + 1).unwrap_or(0), false),
        };
    sv.hook.at(Stage::Owned);
    let it = snap
        .items
        .iter()
        .find(|x| x.item_id == item_id)
        .ok_or_else(|| ExecError::LostItem {
            batch: b.to_owned(),
            item: item_id.clone(),
            state: "not in the snapshot".into(),
        })?;
    let i = it.item_id.as_str();
    let from = if claimed { "claimed" } else { "ready" };
    let ended = |state: String| {
        Ended::Result(
            "item_ended",
            format!("The item ended {state}; its detail says why."),
        )
    };
    if let Some(why) = refusal(it) {
        let (to, reason) = if claimed {
            ("not_started", format!("not started: {why}"))
        } else {
            ("needs_decision", why.to_owned())
        };
        return settle(store, b, i, from, to, &reason, now()).map(ended);
    }
    if idx >= it.steps.len() {
        let why = "no step is left for this item, yet it was not verified";
        return settle(store, b, i, from, "needs_decision", why, now()).map(ended);
    }
    let p = if claimed {
        match prepare(ctx, b, it, unit.to_owned(), resources(it), mode).await? {
            Ok(p) => p,
            Err(state) => return Ok(ended(state)),
        }
    } else {
        match host_of(&it.destination) {
            Ok(host) => Prepared {
                claim: unit.to_owned(),
                host,
                before: None,
                needed: resources(it),
            },
            Err(e) => {
                let why = format!("destination, host key or effective user differs: {e}");
                return settle(store, b, i, "ready", "needs_decision", &why, now()).map(ended);
            }
        }
    };
    let total = it.steps.len();
    match dispatch_step(ctx, b, &sha, it, idx, &p, mode).await? {
        StepEnd::Final(state) => Ok(ended(state)),
        // The last step: verified, whatever stop arrived (point 7).
        StepEnd::Done if idx + 1 == total => {
            let state = verify_item(ctx, b, it, &p, Some(&sv.hook)).await?;
            Ok(Ended::Result(
                "item_ended",
                format!(
                    "Step {} of {total} ran and the item was verified: {state}.",
                    idx + 1
                ),
            ))
        }
        StepEnd::Done => match ctx.store.hand_back(request_id, b, i, unit, now())? {
            HandBack::Done(a) => {
                sv.hook.at(Stage::HandedBack);
                Ok(Ended::Answered(a))
            }
            HandBack::Stopped(kind) => settle(
                store,
                b,
                i,
                "step_done",
                "needs_decision",
                kind.after_step(),
                now(),
            )
            .map(ended),
            HandBack::Lost => Err(crate::lost(ctx.store, b, i)),
        },
    }
}
