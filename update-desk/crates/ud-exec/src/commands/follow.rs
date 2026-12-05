//! The follower (review P210-C1): everything a command does after its
//! admission, from the launch or the first `act` to its recorded end.
//!
//! It is given only a [`Recovery`], the one bounded call, and a [`Ctx`]
//! (the store, the clock, the redactor and three numbers), never
//! `CommandDeps` or `RootDeps`: it has no transport, no signer and no
//! timer in scope, and reaches the host, signs and waits only through
//! `Recovery::run`, `Recovery::send` and `Recovery::sleep`. Its imports,
//! paths, macros and awaits are checked against allowlists by the source
//! audit (`super::audit`), so a way around the bound needs a new import or
//! path that the audit refuses.

use chrono::{DateTime, Utc};
use ud_adapters::root::{
    ActRequest, ClientError, OutputLog, RequestId, RunMessage, Scope, go_in_time,
};
use ud_adapters::root_output::{OVERLAP, show_prefix};
use ud_core::hosts::HostSpec;
use ud_root_proto::{MAX_OUTPUT_BYTES, Reply, State};
use ud_store::StoreError;

use super::bound::{Call, Ctx, Ran, Recovery, Sent};
use super::{
    COMMAND_OUTPUT_LIMIT, CommandAnswer, CommandResult, HostResult, NEXT_REQUEST_WITHHELD,
    NOT_STARTED, RootResult, launch_argv, output_argv, poll_argv, read_poll, stop_argv,
};

/// Follows account command `id` from its launch (review P208-C1: the
/// launch, and an early *not started* answer, are bounded calls) to its
/// recorded end. `launch` is the command line to launch; `None` for a
/// command already admitted and launched whose follower a desk restart
/// ended (PLAN Task 28 Part C2): nothing is launched again, and it is
/// polled from where the host is, within the bound the ledger holds.
pub(super) async fn host(
    mut rec: Recovery<'_>,
    cx: &Ctx<'_>,
    systemd: bool,
    login: &HostSpec,
    id: &str,
    deadline: DateTime<Utc>,
    launch: Option<&str>,
) -> Result<CommandAnswer, StoreError> {
    let Some(command) = launch else {
        return follow_host(cx, systemd, login, id, deadline, rec).await;
    };
    let launch = match rec
        .run(
            login,
            &launch_argv(systemd, id, command, cx.limit),
            64 * 1024,
        )
        .await?
    {
        Ran::Answer(launch) => launch,
        // A late answer, *not started* included, is not used: the unit
        // may exist (**designer's call**, review P208-C1).
        Ran::Past => return past(cx, id, None),
        Ran::Unheld(why) => return unheld(cx, id, why),
    };
    if let Ok(out) = &launch
        && out.code == Some(97)
        && let Some(why) = out.stdout.lines().find_map(|l| l.strip_prefix(NOT_STARTED))
    {
        // The launcher stopped before it created anything that runs.
        return finish(
            cx,
            id,
            CommandResult::Host(HostResult {
                service_result: "not-started".into(),
                exit_code: None,
                exit_status: None,
                output: String::new(),
                output_truncated: false,
                output_withheld_bytes: 0,
                stopped: None,
                background: None,
                not_started: Some(why.trim().to_owned()),
            }),
        );
    }
    follow_host(cx, systemd, login, id, deadline, rec).await
}

/// Follows root command `id` from its `act` (review P208-C1: signing the
/// `act` and its answer, a refusal included, are bounded calls) to its
/// recorded end. `act` is the request to send; `None` for a request
/// already admitted whose follower a desk restart ended (PLAN Task 28 Part
/// C2): nothing is signed or sent again but `status` (and `cancel` at its
/// deadline or on a Stop), within the bound the ledger holds; never a
/// `go`.
///
/// Review P229: the `act` only claims the id. Only on a sealed *claimed*
/// answer with its nonce, to the `act` or (the `act`'s answer lost) to a
/// `status`, does the desk sign and send the request's one `go`, which
/// starts the unit; and only while the `act` was not refused, no Stop or
/// deadline has begun, and the follower is the first. A request that
/// reads *claimed* otherwise (its `go` withheld, say) is sent `cancel`, so
/// that no kept `go` can start it.
pub(super) async fn root(
    mut rec: Recovery<'_>,
    cx: &Ctx<'_>,
    login: &HostSpec,
    scope: &Scope<'_>,
    id: &RequestId,
    act: Option<&ActRequest>,
    deadline: DateTime<Utc>,
) -> Result<CommandAnswer, StoreError> {
    // At most the command's limit is received (review P202-C7).
    let mut log = OutputLog::with_limit(cx.redactor.clone(), COMMAND_OUTPUT_LIMIT);
    let mut root = Root {
        cx,
        host: login,
        scope,
        id,
        refused: None,
        may_go: act.is_some(),
        deadline,
    };
    let Some(req) = act else {
        return follow_root(&mut root, deadline, log, rec).await;
    };
    let first = match rec
        .send(login, RunMessage::Act(req), scope, &mut log)
        .await?
    {
        Call::Answer(Sent::Reply(first)) => *first,
        // Past its own expiry when signing returned: never sent either.
        Call::Answer(Sent::Late) => {
            return finish(
                cx,
                id.as_str(),
                root_result(
                    "not_signed",
                    None,
                    Some("its act expired before it was sent".into()),
                    &mut log,
                    None,
                ),
            );
        }
        Call::Answer(Sent::Unsigned(e)) => {
            // Nothing was sent: the command did not run.
            return finish(
                cx,
                id.as_str(),
                root_result("not_signed", None, Some(e.to_string()), &mut log, None),
            );
        }
        // A late answer, a refusal included, is not used (**designer's
        // call**, review P208-C1); past the bound before the `act` was
        // sent, the command is uncertain all the same.
        Call::Past => return past(cx, id.as_str(), None),
    };
    match first {
        // Review P227-C1: a sealed refusal proves who answered this one
        // invocation, not that the request never ran. The account's login
        // can submit the same signed `act` twice, keep the first answer
        // (*started*) and pass on the second (`reused`); or submit it while
        // valid and again once `expired`; and a refusal after the claim
        // (a state write that failed after `systemd-run`) follows a
        // submission. So no refusal of an `act` concludes *not run*: the
        // request is followed like a lost answer. Only `cancel`'s
        // *cancelled before start*, which also bars any later invocation,
        // proves it never ran; the command then finishes *refused* with
        // the refusal's code. Anything else is followed to its end, or is
        // uncertain (**designer's call**).
        Err(ClientError::Refused { code, .. }) => {
            root.refused = Some(code.as_str());
            root.may_go = false;
        }
        // Review P229: claimed, with the nonce the `go` names.
        Ok(reply) if reply.state == State::Claimed => {
            if let Some(nonce) = reply.nonce.as_deref()
                && let Some(answer) = root.go(nonce, &mut log, &mut rec).await?
            {
                return Ok(answer);
            }
        }
        Ok(reply) => {
            if let Some(answer) = root.settle(&reply, &mut log, None, &mut rec).await? {
                return Ok(answer);
            }
        }
        // Lost, garbled or not sealed for the `act` (review P226-C1: an
        // unverifiable refusal is no refusal): `status` tells.
        Err(_) => {}
    }
    follow_root(&mut root, deadline, log, rec).await
}

fn finish(cx: &Ctx<'_>, id: &str, result: CommandResult) -> Result<CommandAnswer, StoreError> {
    let json = serde_json::to_string(&result).map_err(|e| StoreError::Invalid(e.to_string()))?;
    if cx.store.finish_command(id, &json, cx.clock.now_utc())? {
        Ok(CommandAnswer::Finished {
            command_id: id.to_owned(),
            result: Box::new(result),
        })
    } else {
        // Something else ended it (it can only have become uncertain).
        Ok(cx
            .store
            .command(id)?
            .map_or(CommandAnswer::Invalid("the command vanished".into()), |c| {
                CommandAnswer::from(&c)
            }))
    }
}

fn uncertain(cx: &Ctx<'_>, id: &str, reason: &str) -> Result<CommandAnswer, StoreError> {
    cx.store.command_uncertain(id, reason, cx.clock.now_utc())?;
    Ok(CommandAnswer::Uncertain {
        command_id: id.to_owned(),
        reason: reason.to_owned(),
    })
}

/// Why a command is uncertain once the desk's bound has passed before it
/// could establish how the command ended (review P204-C3).
const PAST_BOUND: &str =
    "the desk could not establish within its bound whether the command finished";

/// The command is uncertain because the bound passed ([`Call::Past`]):
/// with what was still unresolved, if anything, as the last answer the
/// desk accepted within the bound showed it (**designer's call**, review
/// P208: a late answer is never used, not even for the reason; the root
/// client has parsed a late reply and added its output to the in-memory
/// log before the check, but nothing of it finishes or records the
/// command).
fn past(cx: &Ctx<'_>, id: &str, pending: Option<&str>) -> Result<CommandAnswer, StoreError> {
    match pending {
        None => uncertain(cx, id, PAST_BOUND),
        Some(p) => uncertain(cx, id, &format!("{PAST_BOUND}: {p}")),
    }
}

/// The command is uncertain because the identity held for the account's
/// login no longer holds ([`Ran::Unheld`]): nothing more is sent through
/// that login, a stop included.
fn unheld(cx: &Ctx<'_>, id: &str, why: &str) -> Result<CommandAnswer, StoreError> {
    uncertain(cx, id, &format!("{NEXT_REQUEST_WITHHELD}: {why}"))
}

/// Polls an account command until the desk establishes that it finished,
/// or that it cannot, within its one bound ([`Recovery`], reviews P204-C3,
/// P208). Every wait and host call is a bounded call; once the bound has
/// passed ([`Call::Past`]) the command is uncertain, with what was still
/// unresolved (`pending`) as the last accepted reading showed it.
async fn follow_host(
    cx: &Ctx<'_>,
    systemd: bool,
    host: &HostSpec,
    id: &str,
    deadline: DateTime<Utc>,
    mut rec: Recovery<'_>,
) -> Result<CommandAnswer, StoreError> {
    // Every branch the desk cannot resolve ends uncertain when the bound
    // passes, whether or not its stops reach the host (review P202-C6):
    // the grace after the deadline, or after the desk began to stop the
    // command or saw processes left after its result, whichever is
    // earlier.
    let mut pending: Option<&'static str> = None;
    let mut stop: Option<&'static str> = None;
    let mut stop_delivered = false;
    let mut polls_since_stop: u32 = 0;
    let mut background = false;
    let mut background_stopped = false;
    let mut background_polls: u32 = 0;
    // Readings in a row of a unit or session gone without a result file: a
    // second confirms the first (review P202-C5).
    let mut gone_without_result: u32 = 0;
    loop {
        if let Call::Past = rec.sleep().await? {
            return past(cx, id, pending);
        }
        let now = cx.clock.now_utc();
        if stop.is_none() {
            // The Stop as the store held it when the wait ended.
            if let Some(at) = rec.stop_at() {
                stop = Some("stop");
                rec.begin(at.min(now))?;
            } else if now >= deadline {
                stop = Some("timeout");
                rec.begin(now)?;
            }
        }
        if stop.is_some() && !stop_delivered {
            stop_delivered = match rec.run(host, &stop_argv(systemd, id), 4096).await? {
                Ran::Answer(r) => r.is_ok_and(|o| o.stdout.lines().any(|l| l == "end=1")),
                Ran::Past => return past(cx, id, pending),
                Ran::Unheld(why) => return unheld(cx, id, why),
            };
        } else if stop_delivered {
            polls_since_stop += 1;
        }
        let reading = match rec.run(host, &poll_argv(systemd, id), 64 * 1024).await? {
            Ran::Answer(r) => r.ok().and_then(|o| read_poll(&o.stdout, systemd)),
            Ran::Past => return past(cx, id, pending),
            Ran::Unheld(why) => return unheld(cx, id, why),
        };
        let now = cx.clock.now_utc();
        let Some(r) = reading else {
            pending =
                Some("the host could not be reached to establish whether the command finished");
            continue;
        };
        if r.bad_result {
            return uncertain(cx, id, "the command's result file does not hold a result");
        }
        if !r.dir {
            return uncertain(cx, id, "the command's files are missing on the host");
        }
        let settled = stop_delivered && polls_since_stop >= cx.settle_polls;
        let gone_bare = if systemd {
            r.gone == Some(true) && r.result.is_none()
        } else {
            r.procs == Some(0) && r.result.is_none() && !stop_delivered
        };
        gone_without_result = if gone_bare {
            gone_without_result + 1
        } else {
            0
        };
        if systemd {
            match (r.gone, &r.result) {
                (Some(true), Some(_)) => {}
                (Some(true), None) => {
                    if gone_without_result >= 2 {
                        return uncertain(
                            cx,
                            id,
                            "the command's unit is gone without a result file",
                        );
                    }
                    continue;
                }
                (Some(false), _) if settled => {
                    return uncertain(cx, id, "the command's unit remains after a stop");
                }
                (Some(false), Some(_)) => {
                    // The result is written but the unit is not gone: its
                    // control group still holds processes (review P202-C3).
                    rec.begin(now)?;
                    pending = Some("processes remain in the command's unit after its result");
                    continue;
                }
                (gone, _) => {
                    pending = Some(if gone.is_none() {
                        "the host's user manager could not tell whether the command's unit is \
                         gone"
                    } else {
                        "the command's unit remains after its deadline or a stop"
                    });
                    continue;
                }
            }
        } else {
            match (r.procs, &r.result) {
                (Some(0), Some(_)) => {}
                (Some(_), Some(_)) => {
                    // The command exited, but processes of its group are
                    // left: the desk stops them, then checks again.
                    background = true;
                    rec.begin(now)?;
                    pending = Some("a process of the command's session remains after its result");
                    if !background_stopped {
                        background_stopped =
                            match rec.run(host, &stop_argv(false, id), 4096).await? {
                                Ran::Answer(r) => {
                                    r.is_ok_and(|o| o.stdout.lines().any(|l| l == "end=1"))
                                }
                                Ran::Past => return past(cx, id, pending),
                                Ran::Unheld(why) => return unheld(cx, id, why),
                            };
                    } else {
                        background_polls += 1;
                        if background_polls >= cx.settle_polls {
                            return uncertain(
                                cx,
                                id,
                                "a process of the command's session remains after a stop",
                            );
                        }
                    }
                    continue;
                }
                (Some(0), None) if stop_delivered => {
                    // Stopped before it wrote a result; nothing is left.
                    rec.begin(now)?;
                    return read_output(
                        cx,
                        host,
                        id,
                        ("killed".into(), None, None),
                        stop,
                        false,
                        &mut rec,
                    )
                    .await;
                }
                (Some(0), None) => {
                    if gone_without_result >= 2 {
                        return uncertain(
                            cx,
                            id,
                            "the command's session ended without a result file",
                        );
                    }
                    continue;
                }
                (Some(_), None) if settled => {
                    return uncertain(
                        cx,
                        id,
                        "a process of the command's session remains after a stop",
                    );
                }
                _ => {
                    // Running, or the process count could not be read.
                    pending = Some("the command's session could not be established as finished");
                    continue;
                }
            }
        }
        if !r.output {
            return uncertain(cx, id, "the command's output file is missing");
        }
        // A finished reading starts the recovery (**designer's call**):
        // reading the output is bounded by the grace too.
        rec.begin(now)?;
        let res = r.result.clone().unwrap_or_default();
        return read_output(cx, host, id, res, stop, background, &mut rec).await;
    }
}

/// Reads the finished command's output and records its result. The output
/// is read to one byte past the limit and redacted whole, by its saved
/// keys' spans, before it is cut; a cut output also withholds the
/// redactor's holdback before the cut (review P202-C8). Each read and wait
/// is a bounded call ([`Recovery`]): an output read that returns past the
/// bound, however complete, makes the command uncertain (reviews P206-C1,
/// C3, P208).
async fn read_output(
    cx: &Ctx<'_>,
    host: &HostSpec,
    id: &str,
    (service_result, exit_code, exit_status): (String, Option<String>, Option<String>),
    stop: Option<&'static str>,
    background: bool,
    rec: &mut Recovery<'_>,
) -> Result<CommandAnswer, StoreError> {
    let mut tries = 0;
    let text = loop {
        let read = match rec
            .run(host, &output_argv(id), COMMAND_OUTPUT_LIMIT + 1)
            .await?
        {
            Ran::Answer(read) => read,
            Ran::Past => return past(cx, id, None),
            Ran::Unheld(why) => return unheld(cx, id, why),
        };
        match read {
            Ok(o) if o.code == Some(0) => break Some(o.stdout),
            _ if tries < cx.settle_polls.max(1) => {
                tries += 1;
                if let Call::Past = rec.sleep().await? {
                    return past(cx, id, Some("the command's output could not be read"));
                }
            }
            _ => break None,
        }
    };
    let Some(text) = text else {
        return uncertain(cx, id, "the command's output could not be read");
    };
    let shown = show_prefix(cx.redactor, &text, COMMAND_OUTPUT_LIMIT);
    finish(
        cx,
        id,
        CommandResult::Host(HostResult {
            service_result,
            exit_code,
            exit_status,
            output: shown.text,
            output_truncated: shown.capped,
            output_withheld_bytes: shown.withheld_bytes,
            stopped: stop.map(str::to_owned),
            background: background.then(|| "stopped".to_owned()),
            not_started: None,
        }),
    )
}

fn root_result(
    state: &str,
    reply: Option<&Reply>,
    detail: Option<String>,
    log: &mut OutputLog,
    stopped: Option<&'static str>,
) -> CommandResult {
    let shown = log.render();
    let total = log.reported_total();
    CommandResult::Root(RootResult {
        state: state.to_owned(),
        result: reply.and_then(|r| r.result.clone()),
        outcome: reply.and_then(|r| r.outcome.clone()).map(Box::new),
        detail,
        output: shown.text,
        output_truncated: shown.capped && total.is_some_and(|n| n > log.received_len() as u64),
        output_withheld_bytes: shown.withheld_bytes,
        output_bytes: total,
        stopped: stopped.map(str::to_owned),
    })
}

/// One root command being followed. It reaches the wrapper and the signer
/// only through its [`Recovery`] (review P208).
struct Root<'a> {
    cx: &'a Ctx<'a>,
    /// The item's login, derived and checked at admission.
    host: &'a HostSpec,
    scope: &'a Scope<'a>,
    id: &'a RequestId,
    /// The code of the wrapper's sealed refusal of the `act`, or of its
    /// `go`, if it gave one (reviews P227-C1, P229): kept until `cancel`
    /// proves the request never ran, which alone finishes the command
    /// *refused*.
    refused: Option<&'static str>,
    /// Whether the desk may still sign this request's one `go` (review
    /// P229): only the first follower, before any `go` was signed, while
    /// its `act` was not refused.
    may_go: bool,
    /// The command's deadline (review P230-C1): no `go` is signed or sent
    /// once it is too near ([`go_in_time`]); the request is cancelled.
    deadline: DateTime<Utc>,
}

/// Why a request that never started is sent a `cancel` (review P229): it
/// reads *claimed* when the desk will send no `go`, or after its `go`.
const CANCELLED_ON_CLAIMED: &str = "cancelled_on_claimed";

/// Why a drain ends once the bound has passed.
const DRAIN_PAST_BOUND: &str =
    "the root request's output could not be read in full within the desk's bound";

impl Root<'_> {
    /// Signs and sends the request's one `go` (review P229), naming the
    /// claim `nonce` of a sealed *claimed* answer: what starts the unit.
    /// The run gate records it before the frame can leave the desk. Its
    /// answer is settled like any; a refusal is kept, as an `act`'s is,
    /// and followed. `None` while the request may still run.
    async fn go(
        &mut self,
        nonce: &str,
        log: &mut OutputLog,
        rec: &mut Recovery<'_>,
    ) -> Result<Option<CommandAnswer>, StoreError> {
        let (cx, id) = (self.cx, self.id.as_str());
        self.may_go = false;
        // Review P230-C1: the clock read now, after the claim arrived. Too
        // near the deadline, no `go`: the follower cancels the claim.
        if !go_in_time(cx.clock.now_utc(), self.deadline) {
            return Ok(None);
        }
        let msg = RunMessage::Go {
            id: self.id,
            nonce,
            not_after: self.deadline,
        };
        let answer = match rec.send(self.host, msg, self.scope, log).await? {
            Call::Answer(Sent::Reply(answer)) => *answer,
            // Signed (so recorded, and outstanding until its `cancel`
            // closes it) but past its expiry, so never sent.
            Call::Answer(Sent::Late) => return Ok(None),
            // Refused for the deadline (the signer's or the run gate's own
            // rule): the cancellation path too.
            Call::Answer(Sent::Unsigned(_)) if !go_in_time(cx.clock.now_utc(), self.deadline) => {
                return Ok(None);
            }
            Call::Answer(Sent::Unsigned(e)) => {
                // No `go` exists, so nothing can start the claim: it is
                // inert on the host for good (**designer's call**).
                return finish(
                    cx,
                    id,
                    root_result(
                        "not_signed",
                        None,
                        Some(format!("its go was not signed: {e}")),
                        log,
                        None,
                    ),
                )
                .map(Some);
            }
            Call::Past => return past(cx, id, None).map(Some),
        };
        match answer {
            Ok(reply) => self.settle(&reply, log, None, rec).await,
            Err(ClientError::Refused { code, .. }) => {
                self.refused = Some(code.as_str());
                Ok(None)
            }
            Err(_) => Ok(None),
        }
    }

    /// A reply that settles the command, recorded once the desk has
    /// received all of the output it may (review P202-C7); `None` while it
    /// runs or is unknown. Every reply reaches it through the bounded call,
    /// checked against the bound as the ledger and the run's Stop held it
    /// when the reply returned (reviews P206-C1, C3, P208). A terminal
    /// reply starts the recovery (**designer's call**), so reading the
    /// rest of the output is bounded by the grace too (review P204-C3).
    async fn settle(
        &self,
        reply: &Reply,
        log: &mut OutputLog,
        stopped: Option<&'static str>,
        rec: &mut Recovery<'_>,
    ) -> Result<Option<CommandAnswer>, StoreError> {
        let cx = self.cx;
        let id = self.id.as_str();
        let state = match reply.state {
            State::Ended => "ended",
            State::StoppedAfterStart => "stopped_after_start",
            // Review P227-C1: the refusal holds only now that `cancel`
            // proved the request never ran.
            State::CancelledBeforeStart if self.refused.is_some() => "refused",
            State::CancelledBeforeStart => "cancelled_before_start",
            State::Interrupted => {
                return uncertain(
                    cx,
                    id,
                    "the root request reads interrupted: it may have changed the host",
                )
                .map(Some);
            }
            // Review P322-C1: *uncertain* is never an end: followed on, to
            // the bound, as a request still running.
            State::Unknown
            | State::Claimed
            | State::Started
            | State::Running
            | State::Uncertain => return Ok(None),
        };
        rec.begin(cx.clock.now_utc())?;
        if let Err(why) = self.drain(reply.state, log, rec).await? {
            return uncertain(cx, id, why).map(Some);
        }
        // A request that started ran in a unit whose output file systemd
        // made (**designer's call**): the latest answer asked for output
        // must have carried that file (review P204-C1). A file once seen,
        // even empty, and then missing has already made the output
        // discontinuous; a capped log asks for no more, so its last answer
        // that carried the file stands.
        let started = reply.state != State::CancelledBeforeStart;
        if started && !log.latest_found_file() {
            return uncertain(cx, id, "the root request's output file is missing").map(Some);
        }
        let (detail, stopped) = match (state, self.refused) {
            ("refused", Some(code)) => (Some(code.to_owned()), None),
            _ => (None, stopped),
        };
        finish(
            cx,
            id,
            root_result(state, Some(reply), detail, log, stopped),
        )
        .map(Some)
    }

    /// Asks `status` for the rest of a settled request's output until the
    /// log holds all the host reports, up to the command's limit. Its
    /// state must stay `settled`. Unreachable answers are retried
    /// `settle_polls` times. Each `status`, its signing and each wait is a
    /// bounded call ([`Recovery`]): nothing is signed or sent once the
    /// bound has passed, and an answer that returns past it, the one that
    /// completes the output included, does not finish the command (reviews
    /// P204-C3, P206-C1, C3, P208).
    async fn drain(
        &self,
        settled: State,
        log: &mut OutputLog,
        rec: &mut Recovery<'_>,
    ) -> Result<Result<(), &'static str>, StoreError> {
        let cx = self.cx;
        // Each answer that continues adds at least a chunk less the overlap
        // while more is reported.
        let mut rounds = COMMAND_OUTPUT_LIMIT / (MAX_OUTPUT_BYTES - OVERLAP) + 2;
        let mut failures: u32 = 0;
        loop {
            if log.is_discontinuous() {
                return Ok(Err(
                    "the root request's output does not continue what the desk holds",
                ));
            }
            if !log.more_reported() {
                return Ok(Ok(()));
            }
            if rounds == 0 {
                return Ok(Err("the root request's output could not be read in full"));
            }
            rounds -= 1;
            let msg = RunMessage::Status {
                id: self.id,
                output_from: log.next_from(),
            };
            let reply = match rec.send(self.host, msg, self.scope, log).await? {
                Call::Answer(Sent::Reply(reply)) => *reply,
                Call::Answer(Sent::Unsigned(_) | Sent::Late) => {
                    return Ok(Err(
                        "the desk can no longer sign a status for the root request, so its \
                         output cannot be read",
                    ));
                }
                Call::Past => return Ok(Err(DRAIN_PAST_BOUND)),
            };
            match reply {
                Ok(r) if r.state == settled => {}
                Ok(_) => {
                    return Ok(Err(
                        "the root request's state changed while its output was read",
                    ));
                }
                Err(ClientError::Transport(_) | ClientError::NoAnswer(_)) => {
                    failures += 1;
                    rounds += 1;
                    if failures > cx.settle_polls.max(1) {
                        return Ok(Err(
                            "the host could not be reached to read the root request's output",
                        ));
                    }
                    if let Call::Past = rec.sleep().await? {
                        return Ok(Err(DRAIN_PAST_BOUND));
                    }
                }
                Err(_) => {
                    return Ok(Err(
                        "the root wrapper's answer about the request cannot be used",
                    ));
                }
            }
        }
    }
}

/// Follows a root command with `status`, and `cancel` at its deadline or
/// on a Stop, until it settles or the desk establishes that it cannot.
/// Every wait, signature and wrapper call is a bounded call ([`Recovery`],
/// review P208): a reply that returns past the bound, terminal or not, is
/// not used, and nothing follows it.
async fn follow_root(
    root: &mut Root<'_>,
    deadline: DateTime<Utc>,
    mut log: OutputLog,
    mut rec: Recovery<'_>,
) -> Result<CommandAnswer, StoreError> {
    let (cx, id) = (root.cx, root.id);
    let mut pending: Option<String> = None;
    let mut stop: Option<&'static str> = None;
    let mut cancelled = false;
    let mut polls_since_cancel: u32 = 0;
    // As for account commands (review P202-C6): every unresolved branch
    // ends uncertain when the one bound passes (review P204-C3), and
    // nothing is sent after it.
    loop {
        if let Call::Past = rec.sleep().await? {
            return past(cx, id.as_str(), pending.as_deref());
        }
        let now = cx.clock.now_utc();
        if stop.is_none() {
            // The Stop as the store held it when the wait ended.
            if let Some(at) = rec.stop_at() {
                stop = Some("stop");
                rec.begin(at.min(now))?;
            } else if now >= deadline {
                stop = Some("timeout");
                rec.begin(now)?;
            }
        }
        let msg = if stop.is_some() && !cancelled {
            RunMessage::Cancel {
                id,
                output_from: log.next_from(),
            }
        } else {
            RunMessage::Status {
                id,
                output_from: log.next_from(),
            }
        };
        let is_cancel = matches!(msg, RunMessage::Cancel { .. });
        // A `cancel` waits for the unit to stop (up to 420 s); its timeout
        // is cut to what is left of the bound once it is signed.
        let answer = match rec.send(root.host, msg, root.scope, &mut log).await? {
            Call::Answer(Sent::Reply(answer)) => *answer,
            Call::Answer(Sent::Unsigned(_) | Sent::Late) => {
                return uncertain(
                    cx,
                    id.as_str(),
                    "the desk can no longer sign a status for the root request, so whether it \
                     finished cannot be established",
                );
            }
            Call::Past => return past(cx, id.as_str(), pending.as_deref()),
        };
        let now = cx.clock.now_utc();
        match answer {
            Ok(reply) => {
                if is_cancel {
                    cancelled = true;
                } else if cancelled {
                    polls_since_cancel += 1;
                }
                if reply.state == State::Unknown && !cancelled {
                    // The `act` may never have arrived: only `cancel`'s
                    // *cancelled before start* means it did not run.
                    if stop.is_none() {
                        stop = Some("cancelled_on_unknown");
                        rec.begin(now)?;
                    }
                    continue;
                }
                if reply.state == State::Claimed && !cancelled {
                    // Review P229: the `act`'s answer was lost; its claim
                    // is the desk's own (only the desk signs an `act`), so
                    // its one `go` may still be sent.
                    if root.may_go
                        && stop.is_none()
                        && let Some(nonce) = reply.nonce.as_deref()
                    {
                        if let Some(answer) = root.go(nonce, &mut log, &mut rec).await? {
                            return Ok(answer);
                        }
                        continue;
                    }
                    // No `go` will be sent, or the one sent has not
                    // arrived (it may be kept): `cancel` makes the claim
                    // inert for good.
                    if stop.is_none() {
                        stop = Some(CANCELLED_ON_CLAIMED);
                        rec.begin(now)?;
                    }
                    continue;
                }
                if let Some(answer) = root.settle(&reply, &mut log, stop, &mut rec).await? {
                    return Ok(answer);
                }
                if matches!(reply.state, State::Unknown | State::Claimed) {
                    return uncertain(
                        cx,
                        id.as_str(),
                        "the root request still reads unknown or claimed after a cancel",
                    );
                }
                if cancelled && polls_since_cancel >= cx.settle_polls {
                    return uncertain(
                        cx,
                        id.as_str(),
                        "the root request still reads running after its deadline or a stop",
                    );
                }
                pending = Some("the root request still reads running".to_owned());
            }
            // Review P226-C1: an answer not sealed for this `status` or
            // `cancel` is no answer, and the request's state cannot be
            // established from it: uncertain, never *not run*.
            Err(ClientError::Refused { .. })
            | Err(ClientError::BadAnswer)
            | Err(ClientError::Unverified)
            | Err(ClientError::TestBuild)
            | Err(ClientError::WrongHost) => {
                return uncertain(
                    cx,
                    id.as_str(),
                    "the root wrapper's answer about the request cannot be used",
                );
            }
            Err(e) => {
                pending = Some(format!(
                    "the host could not be reached to establish whether the root request \
                     finished ({e})"
                ));
            }
        }
    }
}
