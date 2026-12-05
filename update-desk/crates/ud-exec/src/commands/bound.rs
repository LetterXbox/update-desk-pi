//! The one bounded call (review P208; the structure is the coordinator's
//! design): the only way a command's follower reaches its host, signs a
//! message for it, or waits between polls.
//!
//! **The boundary** (review P210-C1). At admission the entry points
//! (`host_command`, `root_command`) hand their dependencies to
//! [`Recovery::host`] or [`Recovery::root`], which take from them what the
//! bound needs and give back two things: the [`Recovery`], which keeps the
//! transport, the signer and the poll interval in fields private to this
//! module, and a [`Ctx`], which holds only the store, the clock, the
//! redactor and three numbers. The entry point's last expression then
//! passes both to the follower (`super::follow`), which never sees
//! `CommandDeps` or `RootDeps`. So the follower's code can reach the
//! transport, the signer and the timer only through [`Recovery::run`],
//! [`Recovery::send`] and [`Recovery::sleep`]; this is enforced by types.
//! Each of the three is made of [`Recovery::call`]s, and each call:
//!
//! 1. reads the stored bound and the run's Stop again
//!    ([`Recovery::refresh`]) and refuses to start once the bound has
//!    passed;
//! 2. gives what it awaits only what is left of the bound: a transport
//!    call's own timeout is cut to it, and the whole call, the
//!    transport's connection setup and any second login included, ends
//!    when it passes ([`Call::Past`]); a call ended that way kills its
//!    local process group as its own timeout does;
//! 3. reads the stored bound and the Stop again, and the clock, when it
//!    returns, and yields [`Call::Past`] instead of the answer once the
//!    bound has passed, terminal or not, so the follower never uses an
//!    answer that came back too late.
//!
//! Signing is a call of its own: a [`Recovery::send`] signs inside one
//! call and sends inside the next, so the time the send is given is taken
//! after signing, with a Stop committed meanwhile already read (review
//! P208-C2). The bound starts at admission ([`Recovery::host`],
//! [`Recovery::root`]), before the launch or the first `act`, so early
//! answers (a launcher's *not started*, a wrapper's refusal) pass through
//! it too (review P208-C1).
//!
//! Inside this module, the transport, the signer and the timer are read
//! only in [`Recovery::run`], [`Recovery::send`] and [`Recovery::sleep`]
//! (and bound to their fields in `Recovery::start`). A source audit
//! (`super::audit`, test-only) checks this module, the follower and the
//! entry points against allowlists of imports, paths, macros and awaits;
//! what it does and does not prove is written there. Two failpoints
//! ([`BOUND_CHECKED`], [`BOUND_ACCEPTED`], with [`BOUND_SLEPT`] for waits)
//! let the integration tests check that every call they script was
//! bracketed by the two checks.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use ud_adapters::root::{ClientError, OutputLog, RunMessage, RunSigner, Scope, SignError, Signed};
use ud_adapters::transport::{CmdOutput, FixedEnv, Transport, TransportError};
use ud_core::clock::Clock;
use ud_core::hosts::HostSpec;
use ud_core::redact::Redactor;
use ud_root_proto::Reply;
use ud_store::{Store, StoreError};

use super::{CommandDeps, Held, RootDeps, held_refusal};

/// Reached once a call's bound was read and has not passed, just before
/// it starts (test-only failpoint).
pub const BOUND_CHECKED: &str = "command.bound.checked";

/// Reached once a call returned and the bound, read again, had not
/// passed, before its answer is handed back (test-only failpoint).
pub const BOUND_ACCEPTED: &str = "command.bound.accepted";

/// Reached when a wait between polls starts (test-only failpoint).
pub const BOUND_SLEPT: &str = "command.bound.slept";

/// What a bounded call yields.
#[must_use]
pub(super) enum Call<T> {
    /// It returned within the bound, as the ledger and the run's Stop held
    /// it when it returned.
    Answer(T),
    /// The bound had passed before it could start, or when it returned:
    /// its answer, if it had one, is not used. The command is uncertain.
    Past,
}

/// What [`Recovery::run`] got.
#[must_use]
pub(super) enum Ran {
    /// The transport's answer, as [`Call::Answer`].
    Answer(Result<CmdOutput, TransportError>),
    /// As [`Call::Past`].
    Past,
    /// The identity held for the account's login no longer held when the
    /// request was admitted ([`held_refusal`]): that request was not sent.
    Unheld(&'static str),
}

/// What [`Recovery::send`] got.
pub(super) enum Sent {
    /// The signer refused; nothing was sent.
    Unsigned(SignError),
    /// Signed, but its own expiry had passed on the desk's clock when the
    /// send was about to invoke the transport (reviews P230-C1, P231-C2: a
    /// `go` expires at its command's deadline); nothing was sent.
    Late,
    /// The wrapper's reply, or why there is none (boxed: a reply is
    /// large).
    Reply(Box<Result<Reply, ClientError>>),
}

/// What the follower uses besides the bound: the store, the clock, the
/// redactor and three numbers. It holds no transport, no signer and no
/// poll interval: those stay in [`Recovery`] (reviews P208, P210-C1).
pub(super) struct Ctx<'a> {
    pub(super) store: &'a Store,
    pub(super) clock: &'a dyn Clock,
    pub(super) redactor: &'a Arc<Redactor>,
    /// After a stop, the polls the desk waits for the command to be gone.
    pub(super) settle_polls: u32,
    /// How long a command may run (the account launcher's limit).
    pub(super) limit: Duration,
}

/// An account command has no signer: every run message is refused.
struct NoSigner;

impl RunSigner for NoSigner {
    fn sign_run(&self, _: RunMessage<'_>, _: &Scope<'_>) -> Result<Signed, SignError> {
        Err(SignError::OutsideRun("an account command's run message"))
    }
}

/// The one bound on establishing how a command ended (review P204-C3):
/// `grace` after the command's deadline, or after the desk began to stop
/// it or to establish that it is gone, whichever is earlier, and never
/// later than the bound the ledger already holds. The owner's Stop, as the
/// run record stores it, is such a beginning wherever the desk learns of
/// it (review P206-C3); it is read again around every call (review P208).
pub(super) struct Recovery<'a> {
    store: &'a Store,
    clock: &'a dyn Clock,
    /// Read only by [`Recovery::run`] and [`Recovery::send`].
    transport: &'a dyn Transport,
    env: &'a FixedEnv,
    redactor: &'a Redactor,
    /// Read only by [`Recovery::send`].
    signer: &'a dyn RunSigner,
    /// Between polls; read only by [`Recovery::sleep`].
    poll: Duration,
    /// Each transport call's own timeout.
    call_timeout: Duration,
    run_id: &'a str,
    id: &'a str,
    deadline: DateTime<Utc>,
    grace: chrono::Duration,
    /// When the desk began to stop the command, or to establish that it
    /// is gone.
    since: Option<DateTime<Utc>>,
    /// The bound as the ledger holds it (`recover_by`): what a follower
    /// started again after a restart begins with, and what a Stop moves
    /// earlier in its own transaction (`Store::request_run_stop`).
    recorded: Option<DateTime<Utc>>,
    /// The run's stored Stop, as last read.
    stop_at: Option<DateTime<Utc>>,
    /// The identity every [`Recovery::run`] through a per-user account's
    /// login is held to.
    held: Option<Held<'a>>,
}

/// What is left now of account command `id`'s bound, as its follower
/// reads it before its first call: `None` once it has passed.
pub(super) fn left_now(
    d: &CommandDeps<'_>,
    run_id: &str,
    id: &str,
    deadline: DateTime<Utc>,
) -> Result<Option<Duration>, StoreError> {
    let (rec, _) = Recovery::host(d, run_id, id, deadline, None)?;
    Ok(rec.left(rec.clock.now_utc()))
}

impl<'a> Recovery<'a> {
    /// Account command `id`'s bound, from its admission (review P208-C1),
    /// and what its follower may use besides it (review P210-C1); each of
    /// its calls to the host is held to `held`, when given.
    pub(super) fn host(
        d: &'a CommandDeps<'a>,
        run_id: &'a str,
        id: &'a str,
        deadline: DateTime<Utc>,
        held: Option<Held<'a>>,
    ) -> Result<(Recovery<'a>, Ctx<'a>), StoreError> {
        Self::start(d, &NoSigner, run_id, id, deadline, held)
    }

    /// Root command `id`'s bound, from its admission, before its `act` is
    /// signed (review P208-C1), and what its follower may use besides it
    /// (review P210-C1).
    pub(super) fn root(
        d: &'a CommandDeps<'a>,
        rd: &'a RootDeps<'a>,
        run_id: &'a str,
        id: &'a str,
        deadline: DateTime<Utc>,
    ) -> Result<(Recovery<'a>, Ctx<'a>), StoreError> {
        let RootDeps { signer } = rd;
        Self::start(d, *signer, run_id, id, deadline, None)
    }

    /// The boundary: the transport, the signer and the poll interval go
    /// into the bound's private fields, and the rest the follower needs
    /// into its [`Ctx`]. Nothing here calls the transport or the signer.
    fn start(
        d: &'a CommandDeps<'a>,
        signer: &'a dyn RunSigner,
        run_id: &'a str,
        id: &'a str,
        deadline: DateTime<Utc>,
        held: Option<Held<'a>>,
    ) -> Result<(Recovery<'a>, Ctx<'a>), StoreError> {
        let CommandDeps {
            store,
            transport,
            env,
            clock,
            redactor,
            poll,
            call_timeout,
            limit,
            settle_polls,
            unreachable_grace,
        } = d;
        let mut rec = Recovery {
            store,
            clock: *clock,
            transport: *transport,
            env,
            redactor,
            signer,
            poll: *poll,
            call_timeout: *call_timeout,
            run_id,
            id,
            deadline,
            grace: chrono::Duration::from_std(*unreachable_grace).unwrap_or_default(),
            since: None,
            recorded: None,
            stop_at: None,
            held,
        };
        rec.refresh()?;
        let cx = Ctx {
            store,
            clock: *clock,
            redactor,
            settle_polls: *settle_polls,
            limit: *limit,
        };
        Ok((rec, cx))
    }

    /// Reads the stored bound again (review P206-C3): the run's Stop, if
    /// the owner stopped it, starts the bound, and a bound the ledger holds
    /// earlier than the desk's (a Stop shortens it in its transaction)
    /// replaces it. Writes only when the Stop moves the bound earlier.
    fn refresh(&mut self) -> Result<(), StoreError> {
        if let Some(at) = self
            .store
            .run(self.run_id)?
            .and_then(|r| r.stop_requested_at)
        {
            self.stop_at = Some(at);
            self.begin(at)?;
        }
        if let Some(r) = self.store.command(self.id)?.and_then(|c| c.recover_by) {
            self.recorded = Some(self.recorded.map_or(r, |x| x.min(r)));
        }
        Ok(())
    }

    /// The absolute bound.
    fn by(&self) -> DateTime<Utc> {
        let b = self.since.map_or(self.deadline, |s| s.min(self.deadline)) + self.grace;
        self.recorded.map_or(b, |r| r.min(b))
    }

    /// What is left of the bound at `now`; `None` once it has passed.
    fn left(&self, now: DateTime<Utc>) -> Option<Duration> {
        (self.by() - now).to_std().ok().filter(|l| !l.is_zero())
    }

    /// The desk began, at `at`, to stop the command or to establish that
    /// it is gone: the bound moves earlier if `at` is, and the ledger
    /// records it.
    pub(super) fn begin(&mut self, at: DateTime<Utc>) -> Result<(), StoreError> {
        if self.since.is_some_and(|s| s <= at) {
            return Ok(());
        }
        self.since = Some(at);
        if let Some(r) = self.store.command_recovery(self.id, self.by())? {
            self.recorded = Some(r);
        }
        Ok(())
    }

    /// When the owner stopped the run, as the store held it at the last
    /// check.
    pub(super) fn stop_at(&self) -> Option<DateTime<Utc>> {
        self.stop_at
    }

    /// The primitive: `f`, given what is left of the bound, awaited
    /// between two checks of the bound as the ledger and the run's Stop
    /// hold it (see the module text). It is the only await in this module
    /// on anything but itself; it touches neither the transport, the
    /// signer nor a timer, which reach it only as the futures `run`,
    /// `send` and `sleep` build.
    async fn call<T, F, Fut>(&mut self, f: F) -> Result<Call<T>, StoreError>
    where
        F: FnOnce(Duration) -> Fut,
        Fut: Future<Output = T>,
    {
        self.refresh()?;
        let Some(left) = self.left(self.clock.now_utc()) else {
            return Ok(Call::Past);
        };
        ud_store::faults::failpoint(BOUND_CHECKED);
        let answer = f(left).await;
        // Read again before the answer is used: a Stop committed while it
        // was awaited counts from its time, and an answer that came back
        // past the bound is not used, however complete.
        self.refresh()?;
        if self.clock.now_utc() >= self.by() {
            return Ok(Call::Past);
        }
        ud_store::faults::failpoint(BOUND_ACCEPTED);
        Ok(Call::Answer(answer))
    }

    /// Runs `argv` on `host` within the bound: its timeout is the call
    /// timeout, cut to what is left, and the whole call ends when the
    /// bound passes ([`Ran::Past`]). One of the two places that read the
    /// transport (the other is [`Recovery::send`]); the call is the
    /// transport's `run` alone. With an identity held, it is read first, at
    /// admission: a refusal there sends nothing ([`Ran::Unheld`]). A request
    /// it admits can still reach the host after the identity is lost.
    pub(super) async fn run(
        &mut self,
        host: &HostSpec,
        argv: &[String],
        limit: usize,
    ) -> Result<Ran, StoreError> {
        if let Some(held) = &self.held
            && let Some(why) = held_refusal(self.store, held)?
        {
            return Ok(Ran::Unheld(why));
        }
        let (transport, env, timeout) = (self.transport, self.env, self.call_timeout);
        Ok(
            match self
                .call(|left| {
                    tokio::time::timeout(
                        left,
                        transport.run(host, argv, env, limit, timeout.min(left)),
                    )
                })
                .await?
            {
                Call::Answer(Ok(a)) => Ran::Answer(a),
                Call::Answer(Err(_)) | Call::Past => Ran::Past,
            },
        )
    }

    /// Signs `msg` (one call: signing takes the store's write lock and may
    /// wait for it), then sends it to `host`'s wrapper (the next call),
    /// its timeout (the root client's own) cut to what is left after
    /// signing (review P208-C2) and the whole send ended when the bound
    /// passes ([`Call::Past`]), and not at all once the message's own
    /// expiry has passed ([`Sent::Late`], review P230-C1). The only place
    /// that reads the signer, and the other that reads the transport.
    pub(super) async fn send(
        &mut self,
        host: &HostSpec,
        msg: RunMessage<'_>,
        scope: &Scope<'_>,
        log: &mut OutputLog,
    ) -> Result<Call<Sent>, StoreError> {
        let signer = self.signer;
        let signed = match self
            .call(|_| std::future::ready(signer.sign_run(msg, scope)))
            .await?
        {
            Call::Past => return Ok(Call::Past),
            Call::Answer(Err(e)) => return Ok(Call::Answer(Sent::Unsigned(e))),
            Call::Answer(Ok(s)) => s,
        };
        // Reviews P230-C1, P231-C2: the clock is read afresh inside the
        // call, after its refresh (which may wait for the store) and right
        // before the transport is invoked: nothing leaves the desk past its
        // own expiry.
        let (transport, redactor, clock) = (self.transport, self.redactor, self.clock);
        let reply = self
            .call(|left| async move {
                if clock.now_utc().timestamp() >= signed.expires_at {
                    return None;
                }
                Some(
                    tokio::time::timeout(
                        left,
                        ud_adapters::root::send_within(
                            transport, host, &signed, log, redactor, left,
                        ),
                    )
                    .await,
                )
            })
            .await?;
        Ok(match reply {
            Call::Answer(Some(Ok(r))) => Call::Answer(Sent::Reply(Box::new(r))),
            Call::Answer(None) => Call::Answer(Sent::Late),
            Call::Answer(Some(Err(_))) | Call::Past => Call::Past,
        })
    }

    /// Waits one poll interval, cut to what is left of the bound. The only
    /// timer in the follower.
    pub(super) async fn sleep(&mut self) -> Result<Call<()>, StoreError> {
        let poll = self.poll;
        self.call(|left| {
            ud_store::faults::failpoint(BOUND_SLEPT);
            tokio::time::sleep(poll.min(left))
        })
        .await
    }
}
