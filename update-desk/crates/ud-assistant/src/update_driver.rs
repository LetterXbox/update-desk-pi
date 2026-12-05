//! Pi as the update driver (DESIGN 14.4 item 3, 14.5 steps 3 and 5, 14.9;
//! PLAN Task 28 Part C): [`PiDriver`] implements `ud_exec`'s
//! [`UpdateDriver`] over Pi's RPC and the update mode's tool socket.
//!
//! **One launch per item** (**designer's call**). The first step of an
//! item launches Pi in the update mode ([`LaunchMode::Update`]): the
//! extension with exactly `ud_host_run`, `ud_root` and `ud_item_report`,
//! and a socket whose calls come to this driver ([`crate::update_tools`]).
//! The update step and the item's fix attempts share that conversation, so
//! a fix attempt sees what Pi did before; the next item's first step ends
//! it and launches a fresh one, so no item sees another's. [`PiDriver::finish`]
//! ends the last. A fix attempt that has to launch Pi again (the launch
//! failed, or Pi stopped by itself) starts a new conversation, so its
//! prompt also gives the item's account, versions and card
//! ([`fix_prompt_new_session`], review P215-C5).
//!
//! **A step** opens the socket's gate, sends the step's procedure (14.9)
//! as one prompt, and then answers Pi's calls one at a time until Pi's run
//! settles: each call is handed to the desk's `RunTools`, which admits,
//! runs and records it, and its answer goes back to Pi. A call for another
//! item, or made in a step that has ended, is refused. Pi's
//! `ud_item_report` is kept as the step's [`DriverReport`], a claim the
//! desk records and never trusts: the desk verifies.
//!
//! **The driver rules** (`UpdateDriver`'s documentation). Between calls the
//! driver awaits Pi (its tool socket and its session's events), both of
//! which can be pending, and yields after every answered call, so a stream
//! of calls the desk refuses at once cannot keep it in one poll. Every
//! poll returns promptly: nothing here blocks.
//!
//! **When the desk ends a step** (its window, the owner's Stop) it drops
//! the step's future. The step's guard then closes the gate, so later
//! calls are refused at the socket and calls still waiting are answered
//! at once, and asks Pi's session to abort the run, in a task of its own;
//! the next step discards what those calls left queued and waits for that
//! run to end before it prompts. The guard holds the run from the moment
//! the prompt is queued, before it is written (review P215-C2), so a step
//! ended while the prompt is still being written aborts its run too.
//!
//! **Reboot and removal** need the owner's new approval (14.6), which is
//! Task 29's. Until then the desk answers them *not available* (an
//! account command by `ud_exec::screen`, a root verb named `reboot`,
//! `apt-remove` or `exec` here). Once Pi has needed one for an item, its
//! fix attempts do not prompt Pi again (**designer's call**): each returns
//! at once with Pi's claim, so a failed verification goes on to the
//! restore. Pi has needed one when it asked for one of those, when the
//! wrapper refused one of its verbs with a removal or reboot code
//! ([`APPROVAL_REFUSALS`]), or when it reported the item `needs_approval`
//! as the procedure tells it to (review P215-C4). That grants nothing: it
//! only stops the fix prompts. The desk's verification still decides; an
//! item that verifies is updated, and one that does not is restored.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use ud_core::checker::ItemAccount;
use ud_core::redact::Redactor;
use ud_exec::commands::{CommandAnswer, CommandResult};
use ud_exec::driver::{Brief, DriverReport, Failure, ToolAnswer, UpdateDriver};
use ud_exec::run::{FIX_ATTEMPTS, RunTools};
use ud_root_proto::{Refusal, Verb};
use ud_secrets::ApiKey;
use ud_store::{ConfigRevision, StoreError};

use crate::launch::{LaunchMode, LaunchPaths};
use crate::providers::Catalog;
use crate::rpc::RpcOptions;
use crate::session::{Session, SessionEvent, SessionState};
use crate::startup::{LaunchRequest, StartupError, StartupOptions, launch};
use crate::update_tools::{StepGate, UpdateCall, UpdateRequest, discard_queued, update_link};

/// The update step's procedure (14.9), product text.
pub const UPDATE_STEP: &str = include_str!("../../../assistant/prompts/update-step.md");
/// A fix attempt's procedure (14.9), product text.
pub const FIX_STEP: &str = include_str!("../../../assistant/prompts/fix-step.md");
/// What a fix attempt in a new conversation adds (14.9, review P215-C5):
/// the item and its card, which the conversation that ended had.
pub const FIX_CONTEXT: &str = include_str!("../../../assistant/prompts/fix-context.md");

/// What Pi's report says when it made none.
pub const NOT_REPORTED: &str = "not_reported";

/// Root verbs that only the owner's new approval could allow (14.6): not
/// available until Task 29.
pub const APPROVAL_VERBS: [&str; 3] = ["reboot", "apt-remove", "exec"];

/// The wrapper's refusals that say a verb would remove a package or could
/// reboot or stop the host (review P215-C4, **designer's call**): the
/// protocol's own list, [`ud_root_proto::reply::APPROVAL_REFUSALS`], which
/// the wrapper's tests check its refusals against (review P285-C1).
/// `apt_removal`, `unit_reboot_action` (a unit's action, in its file or as
/// `systemctl show` reads it, at any depth), `unit_reboot_dependency` and
/// `unit_queued_job_unsafe` (a queued job's timeout action; review
/// P286-C1). Only the owner's new approval could get past them; other
/// refusals (`apt_deconfigure`, `unit_special_drop_in`,
/// `unit_unsafe_dependency`, a hook job mode, …) are left to Pi's fixes.
pub const APPROVAL_REFUSALS: [Refusal; 4] = ud_root_proto::reply::APPROVAL_REFUSALS;

/// The outcome of Pi's report that says the item needs a new approval.
pub const NEEDS_APPROVAL: &str = "needs_approval";

/// The answer to an approval verb.
pub const NOT_AVAILABLE: &str = "this action needs a new approval from the owner, which is not \
                                 available in this version; report that the item needs it";

/// The most of a command's output an answer to Pi carries, in bytes of
/// its JSON text: the output's end, where a failure usually shows
/// (**designer's call**). The ledger keeps the output whole, within its
/// own limit.
pub const OUTPUT_TO_PI: usize = 16 * 1024;

/// What a launch needs: the assistant's configuration revision, its
/// provider catalog, where Pi and the extension are, and the revision's
/// key.
pub struct PiUpdateConfig {
    pub rev: ConfigRevision,
    pub catalog: Catalog,
    pub paths: LaunchPaths,
    pub key: ApiKey,
    pub redactor: Arc<Redactor>,
    pub rpc: RpcOptions,
    pub startup: StartupOptions,
}

/// One item's launch.
struct Active {
    item_id: String,
    session: Arc<Session>,
    events: mpsc::UnboundedReceiver<SessionEvent>,
    calls: mpsc::Receiver<UpdateCall>,
    gate: Arc<StepGate>,
}

/// The driver (see the module's comment).
pub struct PiDriver {
    cfg: PiUpdateConfig,
    active: Option<Active>,
    /// The last step opened, across items.
    step: u64,
    /// The item, and why, once Pi needed what only a new approval allows.
    needs_approval: Option<(String, String)>,
    launches: u64,
}

/// What one step's calls left: Pi's report, and, kept at once (a step the
/// desk drops loses nothing of it), the item and why once Pi needed what
/// only a new approval allows.
struct Claims<'c> {
    report: Option<DriverReport>,
    needs_approval: &'c mut Option<(String, String)>,
}

/// Closes the step's gate however the step ends, and, if Pi's run had not
/// settled, asks the session to abort it.
struct StepGuard {
    gate: Arc<StepGate>,
    session: Arc<Session>,
    step: u64,
    run: Option<u64>,
}

impl Drop for StepGuard {
    fn drop(&mut self) {
        self.gate.close(self.step);
        if let Some(run) = self.run.take()
            && let Ok(h) = tokio::runtime::Handle::try_current()
        {
            let s = self.session.clone();
            h.spawn(async move { s.stop_run(run).await });
        }
    }
}

fn not_reported(why: &str) -> DriverReport {
    DriverReport {
        outcome: NOT_REPORTED.into(),
        summary: why.to_owned(),
    }
}

impl PiDriver {
    pub fn new(cfg: PiUpdateConfig) -> PiDriver {
        PiDriver {
            cfg,
            active: None,
            step: 0,
            needs_approval: None,
            launches: 0,
        }
    }

    /// How many times Pi was launched.
    pub fn launches(&self) -> u64 {
        self.launches
    }

    /// Ends the current item's Pi, if any: the child stopped and reaped,
    /// the socket and the launch directory removed. Call it once the batch
    /// has run.
    pub async fn finish(&mut self) {
        if let Some(a) = self.active.take() {
            // A run a dropped step left going is aborted and waited for
            // first (as the step's guard asked), then the child stopped.
            a.session.stop().await;
            a.session.end().await;
        }
    }

    async fn start(&mut self, item_id: &str) -> Result<Active, StartupError> {
        let (link, calls) = update_link();
        let gate = link.gate.clone();
        let l = launch(LaunchRequest {
            mode: LaunchMode::Update,
            rev: &self.cfg.rev,
            catalog: &self.cfg.catalog,
            paths: &self.cfg.paths,
            key: &self.cfg.key,
            tools: None,
            update: Some(link),
            redactor: self.cfg.redactor.clone(),
            rpc: self.cfg.rpc.clone(),
            startup: self.cfg.startup.clone(),
        })
        .await?;
        self.launches += 1;
        let (session, events) = Session::start_launch(l);
        Ok(Active {
            item_id: item_id.to_owned(),
            session: Arc::new(session),
            events,
            calls,
            gate,
        })
    }

    /// One step: `prompt` to Pi, its calls answered through `tools`, until
    /// its run settles. `new_session`, if given, is sent instead when this
    /// step has to launch Pi: a conversation that does not have the item's
    /// earlier steps (review P215-C5).
    async fn step(
        &mut self,
        tools: &mut RunTools<'_>,
        brief: &Brief<'_>,
        prompt: String,
        new_session: Option<String>,
    ) -> Result<DriverReport, StoreError> {
        let item_id = brief.item.item_id.as_str();
        if self.active.as_ref().is_some_and(|a| {
            a.item_id != item_id
                || a.session.state() == SessionState::Stopped
                || a.session.stopping().is_some()
        }) {
            // Another item's Pi, or one that stopped, or is stopping, by
            // itself (its socket can close before the session says it has
            // stopped): ended before this item's is launched.
            self.finish().await;
        }
        let fresh = self.active.is_none();
        if fresh {
            match self.start(item_id).await {
                Ok(a) => self.active = Some(a),
                Err(e) => {
                    return Ok(not_reported(&format!(
                        "Pi could not be started ({})",
                        e.class()
                    )));
                }
            }
        }
        self.step += 1;
        let step = self.step;
        let Some(a) = self.active.as_mut() else {
            return Ok(not_reported("Pi could not be started"));
        };
        // A step the desk ended may have left Pi's run going: it is
        // stopped, and waited for, before the next prompt.
        if a.session.state() != SessionState::Idle {
            a.session.stop().await;
        }
        // Calls an ended step left queued were answered when it closed;
        // none of them runs (review P215-C3).
        discard_queued(&mut a.calls);
        a.gate.open(step);
        let mut guard = StepGuard {
            gate: a.gate.clone(),
            session: a.session.clone(),
            step,
            run: None,
        };
        let prompt = match new_session {
            Some(p) if fresh => p,
            _ => prompt,
        };
        // The run is the guard's as soon as the prompt is queued, before
        // it is written: a step the desk ends meanwhile still aborts it
        // (review P215-C2). The session takes that abort after the
        // prompt, in order.
        let submitted = match a.session.submit(prompt) {
            Ok(s) => s,
            Err(e) => return Ok(not_reported(&format!("Pi did not take the step: {e}"))),
        };
        guard.run = Some(submitted.run);
        let run = match submitted.written().await {
            Ok(r) => r,
            Err(e) => {
                // Not written, or the session is stopping: nothing to
                // abort.
                guard.run = None;
                return Ok(not_reported(&format!("Pi did not take the step: {e}")));
            }
        };
        let mut claims = Claims {
            report: None,
            needs_approval: &mut self.needs_approval,
        };
        let mut ended: Option<String> = None;
        loop {
            tokio::select! {
                e = a.events.recv() => match e {
                    Some(SessionEvent::Settled { run: r, .. }) if r == run => break,
                    Some(SessionEvent::NotStarted { run: r, .. }) if r == run => {
                        ended = Some("Pi did not start the step".into());
                        break;
                    }
                    Some(SessionEvent::Stopped(reason)) => {
                        ended = Some(format!("Pi stopped ({})", reason.class));
                        break;
                    }
                    None => {
                        ended = Some("Pi stopped".into());
                        break;
                    }
                    Some(_) => {}
                },
                c = a.calls.recv() => match c {
                    Some(c) => {
                        answer(tools, brief, step, c, &mut claims).await?;
                        // Something that can be pending between calls,
                        // whatever the desk answered (the driver rules).
                        tokio::task::yield_now().await;
                    }
                    None => {
                        ended = Some("Pi's tool socket closed".into());
                        break;
                    }
                },
            }
        }
        if ended.is_none() {
            // Settled: nothing to abort.
            guard.run = None;
        }
        drop(guard);
        Ok(claims.report.unwrap_or_else(|| {
            not_reported(
                ended
                    .as_deref()
                    .unwrap_or("Pi ended the step without `ud_item_report`"),
            )
        }))
    }
}

/// The card's machine sections as TOML, for the step's message.
fn card_text(brief: &Brief<'_>) -> String {
    let mut t = toml::Table::new();
    for (name, table) in brief.sections.to_tables() {
        t.insert(name.to_owned(), toml::Value::Table(table));
    }
    toml::to_string(&t).unwrap_or_default()
}

fn fill(template: &str, pairs: &[(&str, String)]) -> String {
    pairs.iter().fold(template.to_owned(), |s, (k, v)| {
        s.replace(&format!("{{{k}}}"), v)
    })
}

/// What the update step says of `ud_root` for the item's account: nothing
/// for a system item; that it is refused for a user-level one.
fn root_note(account: &ItemAccount) -> &'static str {
    match account {
        ItemAccount::Root(_) => "",
        ItemAccount::User(_) => {
            "; this item is user-level, so it has no root access and `ud_root` is refused"
        }
    }
}

/// What the update step says of a container item's compose verbs (PLAN
/// Task 28 Part B2c): the backed-up configuration's hash they must name.
/// Nothing for another kind.
fn compose_note(brief: &Brief<'_>) -> String {
    match brief.compose_config {
        Some(hash) => format!(
            "; `compose-pull` and `compose-up` take the compose file, then the backed-up \
             configuration's hash {hash}, then the services"
        ),
        None => String::new(),
    }
}

/// [`root_note`] and [`compose_note`], as the steps say them.
fn root_text(brief: &Brief<'_>) -> String {
    format!("{}{}", root_note(brief.account), compose_note(brief))
}

/// The installed version as a step's message says it (review P246-C2): the
/// click's value, unless an assistant card's run recorded it under a
/// checker before the provenance rule.
fn installed_text(brief: &Brief<'_>) -> String {
    shown_installed(brief.installed_shown, &brief.item.installed.version)
}

/// [`installed_text`]'s rule on one value.
pub fn shown_installed(shown: bool, v: &str) -> String {
    if shown {
        v.to_owned()
    } else {
        ud_core::checker::MASKED_INSTALLED.to_owned()
    }
}

/// The update step's message (14.9).
pub fn update_prompt(brief: &Brief<'_>) -> String {
    let i = brief.item;
    fill(
        UPDATE_STEP,
        &[
            ("item", i.item_id.clone()),
            ("host", i.host_id.clone()),
            ("record", i.record_id.clone()),
            ("account", i.account.clone()),
            ("installed", installed_text(brief)),
            ("target", i.target_version.clone()),
            ("root_note", root_text(brief)),
            ("card", card_text(brief)),
        ],
    )
}

/// A fix attempt's message (14.9): the failure and the step before's
/// calls as the run's record keeps them.
pub fn fix_prompt(brief: &Brief<'_>, failure: &Failure) -> String {
    let i = brief.item;
    let checks = failure
        .checks
        .iter()
        .map(|c| format!("- {c}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut calls: Vec<String> = failure
        .calls
        .iter()
        .map(|c| format!("- {} `{}`: {}", c.tool, c.request, c.answer.describe()))
        .collect();
    let o = failure.omitted;
    let left = o.calls_not_kept
        + o.refused_unsent.queue_full
        + o.refused_unsent.oversized
        + o.refused_unsent.after_end;
    if left > 0 {
        calls.push(format!("- and {left} more calls, refused or repeated"));
    }
    if calls.is_empty() {
        calls.push("- none".into());
    }
    fill(
        FIX_STEP,
        &[
            ("item", i.item_id.clone()),
            ("host", i.host_id.clone()),
            ("record", i.record_id.clone()),
            ("attempt", failure.attempt.to_string()),
            ("attempts", FIX_ATTEMPTS.to_string()),
            ("until", failure.until.to_rfc3339()),
            ("checks", checks),
            ("calls", calls.join("\n")),
        ],
    )
}

/// A fix attempt's message in a new conversation (14.9, review P215-C5):
/// [`fix_prompt`], then the item's account, versions and card, which the
/// conversation that ended had from the update step.
pub fn fix_prompt_new_session(brief: &Brief<'_>, failure: &Failure) -> String {
    let i = brief.item;
    let context = fill(
        FIX_CONTEXT,
        &[
            ("account", i.account.clone()),
            ("installed", installed_text(brief)),
            ("target", i.target_version.clone()),
            ("root_note", root_text(brief)),
            ("card", card_text(brief)),
        ],
    );
    format!("{}\n{context}", fix_prompt(brief, failure))
}

/// The end of `body`, as untrusted data from `origin` (DESIGN 7.7), cut
/// from the front so that the block, serialized, fits `max`.
fn untrusted_tail(origin: &str, body: &str, max: usize) -> (String, bool) {
    let wrap = |b: &str, cut: bool| {
        format!(
            "<untrusted_source origin=\"{origin}\">\n{}{b}\n</untrusted_source>",
            if cut { "[cut]\n" } else { "" }
        )
    };
    let size = |s: &str| serde_json::to_string(s).map_or(usize::MAX, |j| j.len());
    let whole = wrap(body, false);
    if size(&whole) <= max {
        return (whole, false);
    }
    let mut from = 0;
    loop {
        let block = wrap(&body[from..], true);
        let s = size(&block);
        if s <= max || from >= body.len() {
            return (block, true);
        }
        // Drop in proportion to the overshoot, by at least one byte.
        let keep = (body.len() - from) * max / s;
        from = (body.len() - keep).max(from + 1);
        while !body.is_char_boundary(from) {
            from += 1;
        }
    }
}

/// The desk's answer as Pi sees it.
pub fn answer_json(a: &ToolAnswer) -> Value {
    match a {
        ToolAnswer::Refused(why) => json!({ "status": "refused", "reason": why }),
        ToolAnswer::Command(CommandAnswer::Finished { command_id, result }) => match &**result {
            CommandResult::Host(h) => {
                let (output, cut) = untrusted_tail("host command", &h.output, OUTPUT_TO_PI);
                json!({
                    "status": "finished",
                    "command_id": command_id,
                    "service_result": h.service_result,
                    "exit_status": h.exit_status,
                    "stopped": h.stopped,
                    "background": h.background,
                    "not_started": h.not_started,
                    "output": output,
                    "output_cut": cut || h.output_truncated,
                })
            }
            CommandResult::Root(r) => {
                let (output, cut) = untrusted_tail("root wrapper", &r.output, OUTPUT_TO_PI);
                json!({
                    "status": "finished",
                    "command_id": command_id,
                    "state": r.state,
                    "result": r.result,
                    "outcome": r.outcome,
                    "detail": r.detail,
                    "stopped": r.stopped,
                    "output": output,
                    "output_cut": cut || r.output_truncated,
                })
            }
        },
        ToolAnswer::Command(CommandAnswer::StillRunning { command_id }) => json!({
            "status": "still_running",
            "command_id": command_id,
            "reason": "this tool-call id's command is still running; wait for the desk",
        }),
        ToolAnswer::Command(CommandAnswer::Uncertain { command_id, reason }) => json!({
            "status": "uncertain",
            "command_id": command_id,
            "reason": reason,
            "note": "the desk could not establish that the command ended; the item stops \
                     here for the owner",
        }),
        ToolAnswer::Command(CommandAnswer::Refused(r)) => {
            json!({ "status": "refused", "reason": r.to_string() })
        }
        ToolAnswer::Command(CommandAnswer::Invalid(s)) => {
            json!({ "status": "invalid", "reason": s })
        }
    }
}

/// The wrapper's refusal of a finished root command, if it is one of
/// [`APPROVAL_REFUSALS`]: refused before the wrapper claimed the id (the
/// code is the result's `detail`), or by the verb in its unit (its
/// outcome's `refused`).
pub fn approval_refusal(a: &ToolAnswer) -> Option<Refusal> {
    let ToolAnswer::Command(CommandAnswer::Finished { result, .. }) = a else {
        return None;
    };
    let CommandResult::Root(r) = &**result else {
        return None;
    };
    let in_unit = r
        .outcome
        .as_ref()
        .and_then(|o| o.refused.as_ref())
        .map(|f| f.code);
    let before = (r.state == "refused")
        .then_some(r.detail.as_deref())
        .flatten()
        .and_then(|d| APPROVAL_REFUSALS.into_iter().find(|c| c.as_str() == d));
    in_unit.filter(|c| APPROVAL_REFUSALS.contains(c)).or(before)
}

/// A call's tool, as the step's record names it, and its text.
fn request_text(r: &UpdateRequest) -> (&'static str, String) {
    match r {
        UpdateRequest::HostRun { command, .. } => ("host", command.clone()),
        UpdateRequest::Root { verb, args, .. } => ("root", format!("{verb} {}", args.join(" "))),
        UpdateRequest::Report {
            outcome, summary, ..
        } => ("report", format!("{outcome}: {summary}")),
    }
}

/// Answers one of Pi's calls through the desk, and sends the answer back
/// to the socket (Pi may have gone; the desk has recorded it either way).
///
/// The driver's own refusals (PLAN Task 28 Part C2: a call for another
/// item, an approval verb, a verb the wrapper does not have) are kept in
/// the step's record through [`RunTools::refuse`], bounded as the desk's
/// own are. A call made in a step that has ended belongs to no open step
/// and is answered without a record (**designer's call**; the socket's
/// gate refuses nearly all of them first).
async fn answer(
    tools: &mut RunTools<'_>,
    brief: &Brief<'_>,
    step: u64,
    c: UpdateCall,
    claims: &mut Claims<'_>,
) -> Result<(), StoreError> {
    let item = brief.item.item_id.as_str();
    let v = if c.step != step {
        json!({ "status": "refused", "reason": "the step this call was made in has ended" })
    } else if c.request.item() != item {
        let (tool, text) = request_text(&c.request);
        let why = format!("this step is for item `{item}` only");
        answer_json(&tools.refuse(&c.request_id, tool, &text, &why).await?)
    } else {
        match c.request {
            UpdateRequest::Report {
                outcome, summary, ..
            } => {
                // Pi says the item needs a new approval, as the procedure
                // tells it to: no more fix prompts (review P215-C4). It
                // allows nothing; the desk still verifies and restores.
                if outcome == NEEDS_APPROVAL {
                    *claims.needs_approval = Some((
                        item.to_owned(),
                        "Pi reported that the item needs a new approval".into(),
                    ));
                }
                claims.report = Some(DriverReport { outcome, summary });
                json!({
                    "status": "recorded",
                    "note": "kept as your claim; the desk verifies the item itself",
                })
            }
            UpdateRequest::HostRun { command, .. } => {
                let a = tools.host_run(&c.request_id, &command).await?;
                if matches!(a, ToolAnswer::Refused(_))
                    && let Some(s) = ud_exec::screen::host_command(&command)
                    && s.needs_approval()
                {
                    *claims.needs_approval = Some((item.to_owned(), s.reason().to_owned()));
                }
                answer_json(&a)
            }
            UpdateRequest::Root {
                verb,
                args,
                effects,
                ..
            } => {
                let text = format!("{verb} {}", args.join(" "));
                if APPROVAL_VERBS.contains(&verb.as_str()) {
                    *claims.needs_approval =
                        Some((item.to_owned(), format!("`{verb}`: {NOT_AVAILABLE}")));
                    answer_json(
                        &tools
                            .refuse(&c.request_id, "root", &text, NOT_AVAILABLE)
                            .await?,
                    )
                } else {
                    match Verb::parse(&verb, &args) {
                        Ok(v) => {
                            let a = tools.root(&c.request_id, v, effects).await?;
                            // The wrapper refused it as a removal or a
                            // reboot (review P215-C4).
                            if let Some(code) = approval_refusal(&a) {
                                *claims.needs_approval = Some((
                                    item.to_owned(),
                                    format!("`{verb}`: the wrapper refused it ({})", code.as_str()),
                                ));
                            }
                            answer_json(&a)
                        }
                        Err(e) => {
                            let why = format!(
                                "not one of the wrapper's verbs with valid arguments ({e:?})"
                            );
                            match tools.refuse(&c.request_id, "root", &text, &why).await? {
                                ToolAnswer::Refused(r) if r == why => {
                                    json!({ "status": "invalid", "reason": why })
                                }
                                // The handle's own refusal (the step ended,
                                // the queue full) says more.
                                other => answer_json(&other),
                            }
                        }
                    }
                }
            }
        }
    };
    let _ = c.reply.send(v);
    Ok(())
}

#[async_trait]
impl UpdateDriver for PiDriver {
    async fn update(
        &mut self,
        tools: &mut RunTools<'_>,
        brief: &Brief<'_>,
    ) -> Result<DriverReport, StoreError> {
        let prompt = update_prompt(brief);
        self.step(tools, brief, prompt, None).await
    }

    async fn fix(
        &mut self,
        tools: &mut RunTools<'_>,
        brief: &Brief<'_>,
        failure: &Failure,
    ) -> Result<DriverReport, StoreError> {
        if let Some((item, what)) = &self.needs_approval
            && *item == brief.item.item_id
        {
            return Ok(DriverReport {
                outcome: NEEDS_APPROVAL.into(),
                summary: format!("not asked again: {what}"),
            });
        }
        let prompt = fix_prompt(brief, failure);
        let new_session = fix_prompt_new_session(brief, failure);
        self.step(tools, brief, prompt, Some(new_session)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_keeps_its_end_within_the_bound() {
        let body = format!("{}the error at the end", "a".repeat(40_000));
        let (b, cut) = untrusted_tail("host command", &body, OUTPUT_TO_PI);
        assert!(cut);
        assert!(serde_json::to_string(&b).unwrap().len() <= OUTPUT_TO_PI);
        assert!(b.ends_with("the error at the end\n</untrusted_source>"));
        assert!(b.starts_with("<untrusted_source origin=\"host command\">\n[cut]\n"));
        let (b, cut) = untrusted_tail("host command", "short\n", OUTPUT_TO_PI);
        assert!(!cut);
        assert_eq!(
            b,
            "<untrusted_source origin=\"host command\">\nshort\n\n</untrusted_source>"
        );
        // Multibyte text is cut on a character boundary.
        let body = "é".repeat(20_000);
        let (b, cut) = untrusted_tail("host command", &body, OUTPUT_TO_PI);
        assert!(cut && serde_json::to_string(&b).unwrap().len() <= OUTPUT_TO_PI);
    }

    /// Review P246-C2: a step's message carries the installed value
    /// unless an assistant card recorded it before the provenance rule.
    #[test]
    fn p246_c2_a_prompt_masks_a_value_recorded_before_the_rule() {
        assert_eq!(shown_installed(true, "2024b-0+deb12u1"), "2024b-0+deb12u1");
        assert_eq!(
            shown_installed(false, "3f9a0c71d2e4b5a69c"),
            ud_core::checker::MASKED_INSTALLED
        );
    }

    #[test]
    fn the_update_prompt_says_whether_ud_root_applies() {
        assert_eq!(root_note(&ItemAccount::Root("update-desk".into())), "");
        let user = root_note(&ItemAccount::User("alice".into()));
        assert!(user.contains("user-level") && user.contains("`ud_root` is refused"));
        assert!(UPDATE_STEP.contains("{root_note}."));
    }

    #[test]
    fn templates_have_no_unfilled_placeholders() {
        for (t, keys) in [
            (
                UPDATE_STEP,
                &[
                    "item",
                    "host",
                    "record",
                    "account",
                    "installed",
                    "target",
                    "root_note",
                    "card",
                ][..],
            ),
            (
                FIX_STEP,
                &[
                    "item", "host", "record", "attempt", "attempts", "until", "checks", "calls",
                ][..],
            ),
        ] {
            let filled = fill(
                t,
                &keys
                    .iter()
                    .map(|k| (*k, "x".to_owned()))
                    .collect::<Vec<_>>(),
            );
            assert!(!filled.contains('{') && !filled.contains('}'), "{filled}");
            assert!(filled.starts_with("Item: x\n"));
        }
        // What a fix in a new conversation adds after the fix's own text
        // (review P215-C5): the item's context and its card.
        let keys = ["account", "installed", "target", "root_note", "card"];
        let filled = fill(
            FIX_CONTEXT,
            &keys
                .iter()
                .map(|k| (*k, "x".to_owned()))
                .collect::<Vec<_>>(),
        );
        assert!(!filled.contains('{') && !filled.contains('}'), "{filled}");
        assert!(filled.contains("Account: x\n") && filled.contains("The card:\nx"));
    }

    fn root_answer(state: &str, detail: Option<&str>, in_unit: Option<Refusal>) -> ToolAnswer {
        let outcome = in_unit.map(|code| {
            serde_json::from_value::<ud_root_proto::Outcome>(json!({
                "verb": "apt-upgrade",
                "complete": true,
                "refused": { "code": code },
            }))
            .unwrap()
        });
        ToolAnswer::Command(CommandAnswer::Finished {
            command_id: "c1".into(),
            result: Box::new(CommandResult::Root(ud_exec::commands::RootResult {
                state: state.into(),
                result: None,
                outcome: outcome.map(Box::new),
                detail: detail.map(str::to_owned),
                output: String::new(),
                output_truncated: false,
                output_withheld_bytes: 0,
                output_bytes: None,
                stopped: None,
            })),
        })
    }

    /// Review P215-C4: the wrapper's removal and reboot refusals, before
    /// it claimed the id or in the verb's unit, and only those.
    #[test]
    fn removal_and_reboot_refusals_are_recognised() {
        for code in APPROVAL_REFUSALS {
            assert_eq!(
                approval_refusal(&root_answer("refused", Some(code.as_str()), None)),
                Some(code)
            );
            assert_eq!(
                approval_refusal(&root_answer("ended", None, Some(code))),
                Some(code)
            );
        }
        for other in [
            Refusal::AptDeconfigure,
            Refusal::AptFailed,
            Refusal::AptLocked,
        ] {
            assert_eq!(
                approval_refusal(&root_answer("refused", Some(other.as_str()), None)),
                None
            );
            assert_eq!(
                approval_refusal(&root_answer("ended", None, Some(other))),
                None
            );
        }
        // A code in the detail of a command that was not refused is not one.
        assert_eq!(
            approval_refusal(&root_answer("not_signed", Some("apt_removal"), None)),
            None
        );
        assert_eq!(
            approval_refusal(&ToolAnswer::Refused("apt_removal".into())),
            None
        );
    }
}
