//! Taking up a clicked item: its lock, the pre-start checks of DESIGN 14.1
//! item 6, and its start (PLAN Task 28 Part A).
//!
//! In order:
//! 1. the item claims its host-and-account lock ([`Store::claim_run`]); an
//!    item clicked more than 6 hours ago ends *expired, not started*, and
//!    one whose lock another item holds, in any batch, waits;
//! 2. the desk derives the account's login from the host's card
//!    ([`crate::commands::login_for`]) and checks, before it sends
//!    anything, that it reaches the snapshot's destination as the
//!    snapshot's account, offering the snapshot's login key (review
//!    P204-C2), and that the host's current record still says so
//!    ([`Store::check_send_to`], review P202-C2); for a per-user account's
//!    item it then checks the host's machine through the control login
//!    ([`crate::run::check_machine`]), and that the machine it accepted and
//!    the click's login key are still the host's current ones
//!    ([`crate::commands::held_refusal`]) immediately before anything goes
//!    through the account's login; it then connects there (the caller's transport
//!    is pinned to the snapshot's host key), and checks the login answers
//!    as that account;
//! 3. if the item uses the root wrapper, it asks the wrapper's SHA-256
//!    with a signed `status` (the capability probe's message) and compares
//!    it with the snapshot's;
//! 4. it reads the installed version again, through the login checked in
//!    2 (the caller's read is given it); unchanged, the item starts;
//!    equal to or newer than the target, it ends *already up to date*;
//!    anything else, *changed since the click*. For a system item (one
//!    that uses the root wrapper) the account's read alone never ends it
//!    *already up to date* (review P226): the account can change what its
//!    own reads return. The run starts instead, asked to confirm it first
//!    ([`Taken::Started::confirm_up_to_date`]), and the run ends it *already
//!    up to date* only on the wrapper's sealed root read
//!    (`crate::run`'s start confirmation). A user-level item whose reader
//!    reads files root reads is confirmed so too (PLAN Task 28 Part B2d,
//!    second slice); any other user-level item ends *already up to date*
//!    on the account's read, labelled as resting on its own evidence;
//! 5. the run starts ([`Store::start_run`]), unless 6 hours have passed
//!    meanwhile.
//!
//! Any failure in 2 to 4 ends the item before a command runs, and releases
//! its lock. Nothing in this module runs a command of Pi's.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use ud_adapters::capability::ProbeSigner;
use ud_adapters::root::{OutputLog, RequestId};
use ud_adapters::transport::{FixedEnv, Transport, TransportError};
use ud_core::click::{ClickItem, PreStart, prestart_decision};
use ud_core::clock::Clock;
use ud_core::hosts::HostSpec;
use ud_core::machine::ItemLocks;
use ud_core::redact::Redactor;
use ud_core::version::Scheme;
use ud_store::{RunClaim, RunStart, Store, StoreError};

use crate::run::RunIdentity;

/// The outcome of an item whose installed version reached the target
/// before it started.
pub const ALREADY_UP_TO_DATE: &str = "already_up_to_date";
/// The outcome of an item whose installed version changed otherwise.
pub const CHANGED_SINCE_CLICK: &str = "changed_since_click";
/// The outcome of an item whose host, account or wrapper differs from the
/// snapshot, or could not be checked.
pub const NOT_STARTED: &str = "not_started";

/// How the desk asks the wrapper for its SHA-256.
pub struct WrapperCheck<'a> {
    pub signer: &'a dyn ProbeSigner,
    pub redactor: Arc<Redactor>,
}

/// What taking up an item depends on.
pub struct PreStartDeps<'a> {
    pub store: &'a Store,
    /// Pinned to the snapshot's host key, for an SSH host.
    pub transport: &'a dyn Transport,
    pub env: &'a FixedEnv,
    pub clock: &'a dyn Clock,
    pub call_timeout: Duration,
    /// The run's command budget ([`crate::commands::RUN_BUDGET_MINUTES`]).
    pub budget: chrono::Duration,
}

/// The item as the executor takes it up.
pub struct ItemTarget<'a> {
    pub batch_id: &'a str,
    pub item: &'a ClickItem,
    /// The host's card as the catalog holds it now, as for
    /// [`crate::commands::RunTarget::host`]: the login is derived from it
    /// and checked against the snapshot before anything is sent.
    pub host: &'a HostSpec,
    /// From the snapshot's card: the recorded resources. The lock itself
    /// is derived by the store from the snapshot's host and account.
    pub locks: &'a ItemLocks,
    /// The card's version scheme.
    pub scheme: Scheme,
    /// `Some` if the item uses the root wrapper.
    pub wrapper: Option<WrapperCheck<'a>>,
    /// PLAN Task 28 Part B2d, second slice: a user-level item's version
    /// class, from the snapshot ([`crate::run::user_up_to_date`]).
    /// `Some(Ok(()))`: its reader's file is read as root, so the account's
    /// read alone never ends it *already up to date*: the run confirms it
    /// first, as a system item's; `Some(Err(label))`: its version rests on
    /// the account's own evidence, and *already up to date* ends here with
    /// that label (owner decision 49); `None`: a system item, or no class.
    pub user_version: Option<Result<(), String>>,
    /// The item runs as an enrolled per-user account
    /// ([`ud_core::checker::ItemAccount::User`]): before the account's
    /// first request, the host's machine is checked through the control
    /// login ([`crate::run::check_machine`]).
    pub user_account: bool,
}

/// How taking up an item ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Taken {
    /// The run is *running*: commands may be admitted.
    /// `confirm_up_to_date`: a system item whose account read says it is
    /// already at the target or newer; the run confirms that through the
    /// wrapper before anything else (review P226).
    /// `machine`: for a per-user account's item, the recorded machine id
    /// the check accepted before the account's first request.
    Started {
        run_id: String,
        confirm_up_to_date: bool,
        machine: Option<String>,
    },
    /// Another item holds the lock, or it is quarantined: nothing changed.
    Waiting { resource: String, quarantined: bool },
    /// The item ended without starting: `outcome` is one of
    /// [`ud_store::EXPIRED_NOT_STARTED`], [`ALREADY_UP_TO_DATE`],
    /// [`CHANGED_SINCE_CLICK`] or [`NOT_STARTED`].
    Ended {
        run_id: String,
        outcome: String,
        detail: String,
    },
    /// The item already has a run.
    AlreadyTaken { state: String },
}

fn transport_class(e: &TransportError) -> &'static str {
    match e {
        TransportError::HostKey => "its host key is not the one the click saw",
        TransportError::AuthDenied => "the snapshot's account could not log in",
        TransportError::Connect(_) => "it could not be reached",
        TransportError::Timeout => "it did not answer in time",
        _ => "the connection failed",
    }
}

/// Takes up one clicked item (see the module's comment). `installed` reads
/// the installed version now with the snapshot card's reader (`None`: not
/// installed; production: `ud_adapters::checker::installed_now`), through
/// the login it is given: the one derived and checked against the click
/// snapshot (P204's note on P202-C2), held to the identity it is given
/// (a per-user account's: the machine accepted before its first request,
/// and the click's login key). It is called only once the host and wrapper
/// checks passed.
pub async fn take_item<I, F>(
    d: &PreStartDeps<'_>,
    t: &ItemTarget<'_>,
    installed: I,
) -> Result<Taken, StoreError>
where
    I: FnOnce(HostSpec, Option<RunIdentity>) -> F,
    F: Future<Output = Result<Option<String>, String>>,
{
    let fresh = RequestId::random()
        .map_err(|_| StoreError::Invalid("no random run id could be made".into()))?
        .as_str()
        .to_owned();
    // PLAN Task 33 Batch 2 (DESIGN 15.2.5): the drain. No read is admitted
    // from now, and those in flight get up to the drain's bound to end; a
    // read still running after it is overlapped by the epoch the claim
    // raises.
    let key = d.store.host_lock_key(&t.item.host_id)?;
    d.store.begin_drain(&key, d.clock.now_utc())?;
    let drained_by = d.clock.now_utc() + chrono::Duration::seconds(ud_store::DRAIN_SECS);
    // Bounded by the desk's clock and by real time alike.
    for _ in 0..ud_store::DRAIN_SECS * 5 {
        if d.store.reads_in_flight(&key)? == 0 || d.clock.now_utc() >= drained_by {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let claimed = d.store.claim_run(
        t.batch_id,
        &t.item.item_id,
        &fresh,
        &t.locks.resource_keys(),
        d.clock,
    );
    if !matches!(claimed, Ok(RunClaim::Claimed | RunClaim::Resumed { .. })) {
        d.store.end_drain(&key)?;
    }
    let run_id = match claimed? {
        RunClaim::Claimed => fresh,
        // Owner decision 46: a claimed run a restart left resumes under
        // its own id, through every check below again.
        RunClaim::Resumed { run_id } => run_id,
        RunClaim::Waiting {
            resource,
            quarantined,
        } => {
            return Ok(Taken::Waiting {
                resource,
                quarantined,
            });
        }
        // The run stored ended: `fresh`, or the claimed run that would
        // have resumed (review P218-C3).
        RunClaim::Expired { run_id } => {
            return Ok(Taken::Ended {
                run_id,
                outcome: ud_store::EXPIRED_NOT_STARTED.into(),
                detail: "not started within 6 hours of the click".into(),
            });
        }
        RunClaim::Taken { state } => return Ok(Taken::AlreadyTaken { state }),
    };
    let end = |outcome: &str, detail: String| -> Result<Taken, StoreError> {
        d.store
            .end_run(&run_id, outcome, &detail, d.clock.now_utc())?;
        Ok(Taken::Ended {
            run_id: run_id.clone(),
            outcome: outcome.to_owned(),
            detail,
        })
    };
    // 2. Where the checks go, then the host and the account.
    let Some(login) = crate::commands::login_for(t.host, &t.item.account) else {
        return end(
            NOT_STARTED,
            "the host card has no login for the click's account".into(),
        );
    };
    let to = match crate::commands::destination_of(&login) {
        Ok(to) => to,
        Err(why) => return end(NOT_STARTED, format!("the host was not checked: {why}")),
    };
    if let Some(why) = d
        .store
        .check_send_to(t.batch_id, t.item, &to.send_to(&login.id))?
    {
        return end(NOT_STARTED, format!("the host was not checked: {why}"));
    }
    let mut identity = None;
    if t.user_account {
        match crate::run::check_machine(
            d.store,
            d.transport,
            d.env,
            d.call_timeout,
            t.batch_id,
            t.item,
            t.host,
            None,
        )
        .await?
        {
            Ok(c) => {
                identity = Some(RunIdentity {
                    machine: c.machine,
                    login_key_id: t.item.login_key_id.clone(),
                });
            }
            Err(why) => return end(NOT_STARTED, format!("the host was not checked: {why}")),
        }
    }
    if let Some(id) = &identity {
        let held = crate::commands::Held {
            host_id: &t.item.host_id,
            account: &t.item.account,
            machine: &id.machine,
            login_key_id: &id.login_key_id,
        };
        if let Some(why) = crate::commands::held_refusal(d.store, &held)? {
            return end(
                NOT_STARTED,
                format!(
                    "the host was not checked: nothing was sent through the account's login: \
                     {why}"
                ),
            );
        }
    }
    let argv = vec!["id".to_owned(), "-un".to_owned()];
    match d
        .transport
        .run(&login, &argv, d.env, 4096, d.call_timeout)
        .await
    {
        Ok(o) if o.code == Some(0) && o.stdout.trim() == t.item.account => {}
        Ok(o) if o.code == Some(0) => {
            return end(
                NOT_STARTED,
                "the host's login answers as another account than the click's".into(),
            );
        }
        Ok(_) => {
            return end(
                NOT_STARTED,
                "the host's login could not say which account it is".into(),
            );
        }
        Err(e) => {
            return end(
                NOT_STARTED,
                format!("the host was not checked: {}", transport_class(&e)),
            );
        }
    }
    // 3. The wrapper.
    if let Some(w) = &t.wrapper {
        let Some(expected) = &t.item.wrapper else {
            return end(
                NOT_STARTED,
                "the item needs the root wrapper, but the click saw none".into(),
            );
        };
        let probe = RequestId::random()
            .map_err(|_| StoreError::Invalid("no random request id could be made".into()))?;
        let Some(Ok(signed)) = w.signer.sign_probe(&t.item.host_id, &probe) else {
            return end(
                NOT_STARTED,
                "the wrapper's identity could not be asked (no usable request key)".into(),
            );
        };
        let mut log = OutputLog::new(w.redactor.clone());
        let seen =
            ud_adapters::root::send_identified(d.transport, &login, &signed, &mut log, &w.redactor)
                .await;
        match seen {
            Ok((id, _)) if id.sha256.as_deref() == Some(expected.sha256.as_str()) => {}
            Ok(_) => {
                return end(
                    NOT_STARTED,
                    "the host's root wrapper is not the one the click saw".into(),
                );
            }
            Err(e) => {
                return end(
                    NOT_STARTED,
                    format!("the host's root wrapper was not checked: {e}"),
                );
            }
        }
    }
    // 4. The installed version.
    let mut confirm_up_to_date = false;
    if t.item.system.is_none() {
        let now = match installed(login, identity.clone()).await {
            Ok(v) => v,
            Err(e) => {
                return end(
                    NOT_STARTED,
                    format!("the installed version could not be read again: {e}"),
                );
            }
        };
        match prestart_decision(
            t.scheme,
            &t.item.installed.version,
            &t.item.target_version,
            now.as_deref(),
        ) {
            PreStart::Start => {}
            // Review P226: a system item's *already up to date* needs the
            // wrapper's sealed root read, which the run asks first; and (PLAN
            // Task 28 Part B2d, second slice) so does a user-level item's whose
            // reader's file root reads.
            PreStart::AlreadyUpToDate if t.wrapper.is_some() || t.user_version == Some(Ok(())) => {
                confirm_up_to_date = true;
            }
            PreStart::AlreadyUpToDate => {
                let label = match &t.user_version {
                    Some(Err(label)) => format!(" ({label})"),
                    _ => String::new(),
                };
                return end(
                    ALREADY_UP_TO_DATE,
                    // The target, not the value read (review P244-C2).
                    format!(
                        "the installed version is the target {} or newer{label}",
                        t.item.target_version
                    ),
                );
            }
            PreStart::ChangedSinceClick(why) => return end(CHANGED_SINCE_CLICK, why),
        }
    }
    // 5. The start.
    match d.store.start_run(&run_id, d.budget, d.clock)? {
        RunStart::Started { .. } => Ok(Taken::Started {
            run_id,
            confirm_up_to_date,
            machine: identity.map(|i| i.machine),
        }),
        RunStart::Expired => Ok(Taken::Ended {
            run_id,
            outcome: ud_store::EXPIRED_NOT_STARTED.into(),
            detail: "not started within 6 hours of the click".into(),
        }),
        RunStart::NotClaimed { state } => Ok(Taken::AlreadyTaken { state }),
    }
}
