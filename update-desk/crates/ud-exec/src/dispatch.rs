//! A clicked batch, dispatched to the run state machine (DESIGN 14.1,
//! 14.5, 5.7; PLAN Task 28 Part C2), and the followers a desk restart
//! left behind.
//!
//! **The click-batch durable dispatch.** Task 21b's `begin_dispatch` is
//! the frozen-plan executor's (5.2), which 14.10 retires. A clicked item's
//! equivalent is Part A's: the click snapshot is committed before anything
//! is taken up; the item's run is committed (*claimed*) before its
//! pre-start checks send anything; each command is committed in the ledger
//! before it is sent. So what is pending is read from the store, never
//! from memory ([`ud_store::Store::pending_click_batches`]): an item with
//! no run is taken up, and one with a run never again.
//!
//! **What an item runs with** ([`item_setup`]), all from the click
//! snapshot: the card at the snapshot's catalog revision, checked against
//! its `card_sha256` (Part B's designer's call: the plan holds parsed
//! sections); the host's enrolment record at the snapshot's revision (its
//! capability, `systemd`, the account homes); the host's card as the
//! catalog holds it now (Part A's `RunTarget::host`: the login is derived
//! from it and checked against the snapshot before anything is sent).
//!
//! **One host at a time.** [`run_click_batch`] gives Part B's
//! [`run::run_batch`] one host's pending items at a time, in the snapshot's
//! host order, each with a transport the caller's [`RunHosts`] pins to the
//! snapshot's host key ([`RunHosts::pinned`]); `run_batch`'s own order is
//! host order then item order, and its host-unknown rule is per host, so
//! this is the same order with a transport per host.
//!
//! **Followers after a restart** ([`follow_again`]). Recovery at start
//! leaves a command *running* in the ledger, its run uncertain (5.7: the
//! item needs a decision); its follower is restarted here from the
//! ledger's stored bound, so a restart neither extends the bound nor
//! leaves the command unwatched. One that cannot be followed again is made
//! uncertain at once. A per-user account's command is followed only after
//! a fresh control-side machine decision finds the machine its run backed
//! up from, and is held to it.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use ud_adapters::capability::ProbeSigner;
use ud_adapters::root::{Context, RequestId, RunSigner, Scope};
use ud_adapters::transport::{FixedEnv, Transport};
use ud_core::checker::ItemAccount;
use ud_core::click::ClickItem;
use ud_core::clock::Clock;
use ud_core::enrolment::HostCapability;
use ud_core::hosts::HostSpec;
use ud_core::machine::{ItemLocks, MachineSections, Update};
use ud_core::redact::Redactor;
use ud_core::version::Scheme;
use ud_store::{CommandKind, CommandRow, Store, StoreError};

use crate::commands::{self, CommandAnswer, CommandDeps, RootDeps, RunTarget};
use crate::driver::UpdateDriver;
use crate::prestart::{self, PreStartDeps};
use crate::run::{
    self, BatchEntry, BatchItem, ItemPlan, ItemReads, RunDeps, SKIPPED_HOST, SKIPPED_HOST_DETAIL,
    StoredCovered,
};

/// How the desk reaches a clicked item's host. Production pins an SSH
/// host's transport to the click snapshot's host key, as the capability
/// probe pins its own; tests give the fake host.
pub trait RunHosts: Send + Sync {
    /// The transport for `item`'s host, whose card the catalog now holds as
    /// `card`: for an SSH host, trusting only the snapshot's host key
    /// (`item.host_key`). `Err` says why there is none; nothing is sent.
    fn pinned(&self, card: &HostSpec, item: &ClickItem) -> Result<Arc<dyn Transport>, String>;

    /// What the desk reads of the host for `item` (the installed version
    /// with the card's reader, the account's packages, a health fetch),
    /// through `transport`.
    fn reads(
        &self,
        transport: Arc<dyn Transport>,
        card: &HostSpec,
        item: &ClickItem,
        sections: &MachineSections,
    ) -> Arc<dyn ItemReads>;

    /// The account helper's release the desk trusts, for user-level
    /// backups kept on the desk (PLAN Task 28 Part B2): in `serve`, the
    /// store's trusted release, read at start (Part B2b). `None` (the
    /// default): a user-level item ends *not started: backup failed*
    /// before anything is done on the host.
    fn account_helper(&self) -> Option<&crate::account_copy::AccountHelper> {
        None
    }
}

/// The times and counts commands and verification run with.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// Between a command's polls.
    pub poll: Duration,
    /// Each transport call's own timeout (commands and pre-start checks).
    pub call_timeout: Duration,
    /// After a stop, the polls the desk waits for a command to be gone.
    pub settle_polls: u32,
    /// A command's grace past its deadline, or past the owner's Stop
    /// (`CommandDeps::unreachable_grace`; Part A's 5 minutes). The Stop
    /// route passes the same to `Store::request_run_stop` (P206's note).
    pub unreachable_grace: Duration,
    /// Between verification samples, and their most.
    pub verify_poll: Duration,
    pub verify_rounds: u32,
}

/// A command's grace past its deadline or the owner's Stop (Part A's
/// designer's call: 5 minutes).
pub const COMMAND_GRACE: Duration = Duration::from_secs(5 * 60);

impl Timing {
    /// The product's (**designer's call** on the poll and the call
    /// timeout; the rest are Parts A's and B's).
    pub fn product() -> Timing {
        Timing {
            poll: Duration::from_secs(2),
            call_timeout: Duration::from_secs(60),
            settle_polls: 3,
            unreachable_grace: COMMAND_GRACE,
            verify_poll: run::VERIFY_POLL,
            verify_rounds: run::VERIFY_ROUNDS,
        }
    }
}

/// What dispatching a clicked batch depends on.
pub struct DispatchDeps<'a> {
    pub store: &'a Store,
    pub hosts: &'a dyn RunHosts,
    pub env: &'a FixedEnv,
    pub clock: &'a dyn Clock,
    pub redactor: Arc<Redactor>,
    /// Signs a run's messages only through the run gate (`AppState`).
    pub signer: &'a dyn RunSigner,
    /// The wrapper's identity check before an item starts (`AppState`).
    pub probe: &'a dyn ProbeSigner,
    pub timing: Timing,
}

impl DispatchDeps<'_> {
    fn cmd<'b>(&'b self, transport: &'b dyn Transport) -> CommandDeps<'b> {
        CommandDeps {
            store: self.store,
            transport,
            env: self.env,
            clock: self.clock,
            redactor: self.redactor.clone(),
            poll: self.timing.poll,
            call_timeout: self.timing.call_timeout,
            limit: commands::COMMAND_LIMIT,
            settle_polls: self.timing.settle_polls,
            unreachable_grace: self.timing.unreachable_grace,
        }
    }
}

/// One clicked item as the state machine runs it, owned: built from the
/// click snapshot ([`item_setup`]).
pub struct ItemSetup {
    pub item: ClickItem,
    /// The host's card as the catalog holds it now.
    pub card: HostSpec,
    /// The snapshot card's machine sections.
    pub sections: MachineSections,
    pub account: ItemAccount,
    /// The host's record at the snapshot's enrolment revision.
    pub capability: HostCapability,
    pub account_homes: Option<Vec<String>>,
    pub locks: ItemLocks,
    pub scheme: Scheme,
}

impl ItemSetup {
    /// Part B's plan for the item, in batch `batch_id`, reading through
    /// `reads`.
    pub fn plan<'a>(&'a self, batch_id: &'a str, reads: &'a dyn ItemReads) -> ItemPlan<'a> {
        ItemPlan {
            batch_id,
            item: &self.item,
            host: &self.card,
            systemd: self.capability.systemd,
            sections: &self.sections,
            account: &self.account,
            capability: &self.capability,
            account_homes: self.account_homes.as_deref(),
            reads,
        }
    }

    /// A system item, whose root actions go through the wrapper: its
    /// identity is checked before it starts (14.1 item 6).
    pub fn uses_wrapper(&self) -> bool {
        matches!(self.account, ItemAccount::Root(_))
    }
}

/// Who the item runs as, from the snapshot card and the host's record at
/// the snapshot's revision (**designer's call**): the checker's rule
/// (`ud_core::checker::item_account`) without the host facts it reads at a
/// check. A card without an install root (apt, container) is a system item
/// (`Root`); an npm card as the host's dedicated account is one too (the
/// checker's root-owned prefix); any other card is the user-level item of
/// its account. The click allowed only an item the checker classified; the
/// one case the snapshot cannot tell apart, an npm prefix owned by the
/// dedicated account itself, is Part B2's kind (it ends *not started:
/// backup failed* before anything runs).
fn account_of(
    sections: &MachineSections,
    item: &ClickItem,
    enrolment: &ud_core::enrolment::HostEnrolment,
) -> ItemAccount {
    let dedicated = enrolment
        .accounts
        .iter()
        .any(|a| a.dedicated && a.name == item.account);
    let root = ud_core::checker::install_root(sections).is_none()
        || (dedicated && matches!(sections.update, Update::Npm { .. }));
    if root {
        ItemAccount::Root(item.account.clone())
    } else {
        ItemAccount::User(item.account.clone())
    }
}

/// What `item` runs with (see the module's comment), or why it cannot run
/// (the inner `Err`, naming no secret).
pub fn item_setup(
    store: &Store,
    item: &ClickItem,
) -> Result<Result<ItemSetup, String>, StoreError> {
    if let Some(sys) = &item.system {
        let sections = match ud_core::system::sections(&sys.selection) {
            Ok(s) => s,
            Err(e) => return Ok(Err(format!("the system row's selection: {e}"))),
        };
        let Some(card) = store
            .current_catalog()?
            .and_then(|(_, c)| c.host(&item.host_id).cloned())
        else {
            return Ok(Err("the host is no longer in the catalog".into()));
        };
        let Some(enrolment) = store.host_enrolment_rev(&item.host_id, item.enrolment_rev)? else {
            return Ok(Err(
                "the host's enrolment record the click named is not stored".into(),
            ));
        };
        let locks = match sections.locks(&item.host_id, &item.account) {
            Ok(l) => l,
            Err(e) => return Ok(Err(format!("the system row's locks: {e}"))),
        };
        return Ok(Ok(ItemSetup {
            account: ItemAccount::Root(item.account.clone()),
            item: item.clone(),
            card,
            scheme: sections.upstream.scheme,
            capability: enrolment.enrolment.capability,
            account_homes: enrolment.enrolment.account_homes,
            locks,
            sections,
        }));
    }
    let cat = match store.catalog_at(item.catalog_rev) {
        Ok(c) => c,
        Err(StoreError::Invalid(_)) => {
            return Ok(Err(
                "the catalog revision the click named is not stored".into()
            ));
        }
        Err(e) => return Err(e),
    };
    let Some(record) = cat.record(&item.record_id) else {
        return Ok(Err(
            "the card is not in the catalog revision the click named".into(),
        ));
    };
    if ud_core::click::card_sha256(record) != item.card_sha256 {
        return Ok(Err("the card is not the one the click fixed".into()));
    }
    let Some(sections) = record.machine.clone() else {
        return Ok(Err("the card is not a version-2 card".into()));
    };
    let Some(card) = store
        .current_catalog()?
        .and_then(|(_, c)| c.host(&item.host_id).cloned())
    else {
        return Ok(Err("the host is no longer in the catalog".into()));
    };
    let Some(enrolment) = store.host_enrolment_rev(&item.host_id, item.enrolment_rev)? else {
        return Ok(Err(
            "the host's enrolment record the click named is not stored".into(),
        ));
    };
    let locks = match sections.locks(&item.host_id, &item.account) {
        Ok(l) => l,
        Err(e) => return Ok(Err(format!("the card's locks: {e}"))),
    };
    Ok(Ok(ItemSetup {
        account: account_of(&sections, item, &enrolment.enrolment),
        item: item.clone(),
        card,
        scheme: sections.upstream.scheme,
        capability: enrolment.enrolment.capability,
        account_homes: enrolment.enrolment.account_homes,
        locks,
        sections,
    }))
}

fn run_id() -> Result<String, StoreError> {
    Ok(RequestId::random()
        .map_err(|_| StoreError::Invalid("no random run id could be made".into()))?
        .as_str()
        .to_owned())
}

/// Records `item` ended *not started* with `why`, claiming nothing; the
/// entry, with the id of the run stored ended (a claimed run that would
/// have resumed keeps its own: review P218-C3), or `AlreadyTaken` if it
/// had a run meanwhile.
fn not_started(
    d: &DispatchDeps<'_>,
    batch_id: &str,
    item: &ClickItem,
    outcome: &str,
    detail: &str,
) -> Result<BatchEntry, StoreError> {
    if let Some(run_id) = d.store.skip_item(
        batch_id,
        &item.item_id,
        &run_id()?,
        outcome,
        detail,
        d.clock.now_utc(),
    )? {
        Ok(if outcome == SKIPPED_HOST {
            BatchEntry::Skipped { run_id }
        } else {
            BatchEntry::NotStarted {
                run_id,
                outcome: outcome.to_owned(),
                detail: detail.to_owned(),
            }
        })
    } else {
        let state = d
            .store
            .item_run(batch_id, &item.item_id)?
            .map(|r| r.state)
            .unwrap_or_default();
        Ok(BatchEntry::AlreadyTaken { state })
    }
}

/// Takes up batch `batch_id`'s pending items (those with no run) with
/// `driver`, one host at a time in the snapshot's host order (see the
/// module's comment), and returns what became of each. An item whose
/// setup cannot be built, or whose host has no pinned transport, ends *not
/// started* with the reason; a host an earlier item of the batch left in a
/// state the desk does not know has its remaining items skipped, as
/// [`run::run_batch`] would (14.5 step 6). An item whose lock another holds is
/// returned waiting, with no run: the caller takes it up again later,
/// until its 6 hours end it (`Store::claim_run`).
pub async fn run_click_batch<D: UpdateDriver + ?Sized>(
    d: &DispatchDeps<'_>,
    batch_id: &str,
    driver: &mut D,
) -> Result<Vec<(String, BatchEntry)>, StoreError> {
    let Some(snap) = d.store.click_snapshot(batch_id)? else {
        return Ok(Vec::new());
    };
    let mut hosts: Vec<&str> = Vec::new();
    for i in &snap.items {
        if !hosts.contains(&i.host_id.as_str()) {
            hosts.push(&i.host_id);
        }
    }
    let mut out = Vec::new();
    for host in hosts {
        let mut pending = Vec::new();
        let mut unknown = false;
        for i in snap.items.iter().filter(|i| i.host_id == host) {
            match d.store.item_run(batch_id, &i.item_id)? {
                None => pending.push(i),
                // A claimed run a restart left resumes (owner decision 46).
                Some(r) if d.store.run_resumes(&r.run_id)? => pending.push(i),
                Some(r) => unknown |= run::leaves_host_unknown(&r),
            }
        }
        if pending.is_empty() {
            continue;
        }
        if unknown {
            for i in pending {
                let e = not_started(d, batch_id, i, SKIPPED_HOST, SKIPPED_HOST_DETAIL)?;
                out.push((i.item_id.clone(), e));
            }
            continue;
        }
        let mut setups = Vec::new();
        for i in pending {
            match item_setup(d.store, i)? {
                Ok(s) => setups.push(s),
                Err(why) => {
                    let detail = format!("not started: {why}");
                    let e = not_started(d, batch_id, i, prestart::NOT_STARTED, &detail)?;
                    out.push((i.item_id.clone(), e));
                }
            }
        }
        let Some(first) = setups.first() else {
            continue;
        };
        let transport = match d.hosts.pinned(&first.card, &first.item) {
            Ok(t) => t,
            Err(why) => {
                let detail = format!(
                    "not started: the host could not be reached as the click saw it: {why}"
                );
                for s in &setups {
                    let e = not_started(d, batch_id, &s.item, prestart::NOT_STARTED, &detail)?;
                    out.push((s.item.item_id.clone(), e));
                }
                continue;
            }
        };
        let reads: Vec<Arc<dyn ItemReads>> = setups
            .iter()
            .map(|s| {
                d.hosts
                    .reads(transport.clone(), &s.card, &s.item, &s.sections)
            })
            .collect();
        let rd = RunDeps {
            cmd: d.cmd(&*transport),
            signer: d.signer,
            verify_poll: d.timing.verify_poll,
            verify_rounds: d.timing.verify_rounds,
            account_helper: d.hosts.account_helper(),
        };
        let pre = PreStartDeps {
            store: d.store,
            transport: &*transport,
            env: d.env,
            clock: d.clock,
            call_timeout: d.timing.call_timeout,
            budget: chrono::Duration::minutes(commands::RUN_BUDGET_MINUTES),
        };
        let items: Vec<BatchItem<'_>> = setups
            .iter()
            .zip(&reads)
            .map(|(s, r)| BatchItem {
                plan: s.plan(batch_id, &**r),
                locks: &s.locks,
                scheme: s.scheme,
                probe: s.uses_wrapper().then_some(d.probe),
            })
            .collect();
        out.extend(run::run_batch(&rd, &pre, &items, driver).await?);
    }
    Ok(out)
}

/// Drives the owner's Restore of run `run_id` of batch `batch_id`'s item
/// `item_id`, reopened by the store for recovery `recovery` (PLAN Task 33
/// Batch 2; [`ud_store::Store::take_over`]): the item's setup and pinned
/// transport as its run had them, then [`run::recover_item`]. If either
/// cannot be had, the run ends *failed, not restored*, its lock
/// quarantined again, nothing sent.
pub async fn run_recovery(
    d: &DispatchDeps<'_>,
    batch_id: &str,
    item_id: &str,
    run_id: &str,
    recovery: i64,
) -> Result<run::ItemRun, StoreError> {
    let fail = |why: String| -> Result<run::ItemRun, StoreError> {
        let mut detail = format!("the owner's Restore (recovery {recovery}): not restored: {why}");
        if let Some(note) = d.store.coverage_note(run_id)? {
            detail = format!("{detail}; {note}");
        }
        let report = serde_json::json!({ "outcome": run::FAILED_NOT_RESTORED, "detail": detail });
        d.store.conclude_run(
            run_id,
            run::FAILED_NOT_RESTORED,
            &detail,
            &report.to_string(),
            true,
            false,
            d.clock.now_utc(),
        )?;
        Ok(run::ItemRun {
            run_id: run_id.to_owned(),
            outcome: run::ItemOutcome::Ended {
                outcome: run::FAILED_NOT_RESTORED.to_owned(),
                detail,
            },
            host_unknown: true,
        })
    };
    let Some(snap) = d.store.click_snapshot(batch_id)? else {
        return fail("the click's snapshot is not stored".into());
    };
    let Some(item) = snap.items.iter().find(|i| i.item_id == item_id) else {
        return fail("the item is not in the click's snapshot".into());
    };
    let setup = match item_setup(d.store, item)? {
        Ok(s) => s,
        Err(why) => return fail(why),
    };
    let transport = match d.hosts.pinned(&setup.card, &setup.item) {
        Ok(t) => t,
        Err(why) => {
            return fail(format!(
                "the host could not be reached as the click saw it: {why}"
            ));
        }
    };
    let reads = d
        .hosts
        .reads(transport.clone(), &setup.card, &setup.item, &setup.sections);
    let rd = RunDeps {
        cmd: d.cmd(&*transport),
        signer: d.signer,
        verify_poll: d.timing.verify_poll,
        verify_rounds: d.timing.verify_rounds,
        account_helper: d.hosts.account_helper(),
    };
    let plan = setup.plan(batch_id, &*reads);
    run::recover_item(&rd, &plan, run_id, recovery).await
}

/// The reason a running command that cannot be followed again is
/// uncertain with.
fn lost(d: &DispatchDeps<'_>, row: &CommandRow, why: &str) -> Result<CommandAnswer, StoreError> {
    let reason = format!("the desk restarted and could not follow the command again: {why}");
    d.store
        .command_uncertain(&row.command_id, &reason, d.clock.now_utc())?;
    Ok(CommandAnswer::Uncertain {
        command_id: row.command_id.clone(),
        reason,
    })
}

/// Follows again command `row`, which the ledger holds *running* after
/// the desk restarted (its run made uncertain by recovery: 5.7), from the
/// ledger's stored bound, through Part A's follower alone: nothing is
/// launched, signed or sent again but what establishes how it ended (a
/// poll, a `status`; a stop or `cancel` at its deadline or on the owner's
/// Stop). Its run stays *uncertain*, for the owner's decision. A command
/// whose item, card, record or pinned transport cannot be had is made
/// uncertain at once, nothing sent. So is a command through a per-user
/// account's login unless the run's covered set records the machine it
/// was backed up from and a fresh control-side machine decision
/// ([`run::check_machine`]) finds that machine within the follower's own
/// bound ([`commands::recovery_left`]: none is started once it has passed,
/// and the whole decision, the transport's connection setup and any
/// second login included, ends when it passes); the follower is then held
/// to it ([`commands::held_refusal`]).
pub async fn follow_again(
    d: &DispatchDeps<'_>,
    row: &CommandRow,
) -> Result<CommandAnswer, StoreError> {
    let Some(run) = d.store.run(&row.run_id)? else {
        return lost(d, row, "its run is not stored");
    };
    let item = d
        .store
        .click_snapshot(&run.batch_id)?
        .and_then(|s| s.items.into_iter().find(|i| i.item_id == run.item_id));
    let Some(item) = item else {
        return lost(d, row, "its clicked item is not stored");
    };
    let setup = match item_setup(d.store, &item)? {
        Ok(s) => s,
        Err(why) => return lost(d, row, &why),
    };
    let transport = match d.hosts.pinned(&setup.card, &setup.item) {
        Ok(t) => t,
        Err(why) => return lost(d, row, &why),
    };
    let cmd = d.cmd(&*transport);
    let stored = d
        .store
        .run_covered(&row.run_id)?
        .and_then(|j| serde_json::from_str::<Option<StoredCovered>>(&j).ok())
        .flatten();
    let per_user = row.kind == CommandKind::Host
        && commands::login_for(&setup.card, &setup.item.account)
            .is_some_and(|l| l.transport != setup.card.transport);
    let machine = if per_user {
        let Some(source) = stored.as_ref().and_then(|c| c.source_machine.as_deref()) else {
            return lost(
                d,
                row,
                "nothing was sent through the account's login: the run records no machine \
                 it backed up from",
            );
        };
        let Some(left) = commands::recovery_left(&cmd, row)? else {
            return lost(
                d,
                row,
                "nothing was sent: the bound on establishing how it ended had passed",
            );
        };
        let checked = tokio::time::timeout(
            left,
            run::check_machine(
                d.store,
                &*transport,
                d.env,
                d.timing.call_timeout.min(left),
                &run.batch_id,
                &setup.item,
                &setup.card,
                Some(source),
            ),
        )
        .await;
        let passed = "nothing was sent through the account's login: the bound on establishing \
                      how it ended passed while the host's machine was checked";
        let Ok(checked) = checked else {
            return lost(d, row, passed);
        };
        match checked? {
            Ok(_) if commands::recovery_left(&cmd, row)?.is_none() => {
                return lost(d, row, passed);
            }
            Ok(c) => Some(c.machine),
            Err(why) => {
                return lost(
                    d,
                    row,
                    &format!("nothing was sent through the account's login: {why}"),
                );
            }
        }
    } else {
        None
    };
    let held = machine.as_deref().map(|machine| commands::Held {
        host_id: &setup.item.host_id,
        account: &setup.item.account,
        machine,
        login_key_id: &setup.item.login_key_id,
    });
    let target = RunTarget {
        run_id: &row.run_id,
        batch_id: &run.batch_id,
        item: &setup.item,
        host: &setup.card,
        systemd: setup.capability.systemd,
        not_after: None,
        held,
    };
    match row.kind {
        CommandKind::Host => commands::host_command_again(&cmd, &target, row).await,
        CommandKind::Root => {
            let covered = stored.and_then(|c| c.to_set());
            let process = ud_core::checker::process_path(&setup.sections);
            let scope = Scope {
                context: Context::Run {
                    run_id: &row.run_id,
                    item: &setup.item,
                },
                update: &setup.sections.update,
                capability: &setup.capability,
                installed: &[],
                covered: covered.as_ref(),
                account_homes: setup.account_homes.as_deref(),
                upstream: Some(&setup.sections.upstream),
                npm: None,
                health_unit: setup.sections.health.unit.as_deref(),
                health_process: process.as_deref(),
                health_account: Some(&setup.account),
                item_paths: &[],
                reader: None,
            };
            let rd = RootDeps { signer: d.signer };
            commands::root_command_again(&cmd, &rd, &target, &scope, row).await
        }
    }
}

/// How one outstanding root request of a run stands after the desk asked
/// its host (review P228-C1, [`close_requests`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestCheck {
    pub command_id: String,
    /// `Ok(state)`: a sealed answer showed it terminal, recorded as closed
    /// (`cancelled_before_start` when the desk's `cancel` closed an
    /// unclaimed id); `Err(why)`: it is still outstanding.
    pub closed: Result<&'static str, String>,
}

/// Before the owner lifts a quarantine (reviews P228-C1, P229): asks the
/// host of run `run_id` about each of the run's outstanding root requests
/// ([`ud_store::Store::outstanding_requests`]: a `go` the desk sent, or a
/// single-phase `act` from before migration 0040), through the transport
/// pinned to the click snapshot's host key, and records each one a sealed
/// answer shows terminal ([`ud_store::Store::record_request_closed`]).
/// Nothing is filtered by expiry before asking (review P229-C1): every
/// outstanding request is asked. In order, for each (**designer's
/// calls**):
/// - a freshly signed `status`. *Ended*, *stopped after start*,
///   *cancelled before start* or *interrupted* (the unit gone, the id still
///   claimed): closed. *Running*: left outstanding, nothing more sent; a
///   lift never stops a request that runs (it could be the middle of a
///   package step);
/// - *unknown* or *claimed*: a freshly signed `cancel`, which creates the
///   request file or writes *cancelled before start* under its lock, so a
///   kept `act` can never claim the id (a later one is `reused`) and a
///   kept `go` reports *cancelled before start*; its sealed *cancelled
///   before start* closes it;
/// - anything else (no sealed answer, a refusal, no transport or key):
///   left outstanding, with why. A host that never answers again (over the
///   snapshot's pinned host key) keeps it outstanding for good, and its
///   lock quarantined: no path releases it without sealed evidence
///   (review P229-C1). The quarantine holds only that item's lock.
///
/// It holds no store lock while it waits for the host. The lift itself
/// checks again, in its own transaction.
pub async fn close_requests(
    d: &DispatchDeps<'_>,
    run_id: &str,
) -> Result<Vec<RequestCheck>, StoreError> {
    use ud_adapters::root::{OutputLog, RunMessage};
    use ud_root_proto::State;
    let open = d.store.outstanding_requests(run_id)?;
    if open.is_empty() {
        return Ok(Vec::new());
    }
    let all_open = |why: String| {
        open.iter()
            .map(|o| RequestCheck {
                command_id: o.command_id.clone(),
                closed: Err(why.clone()),
            })
            .collect::<Vec<_>>()
    };
    let Some(run) = d.store.run(run_id)? else {
        return Ok(all_open("its run is not stored".into()));
    };
    let item = d
        .store
        .click_snapshot(&run.batch_id)?
        .and_then(|s| s.items.into_iter().find(|i| i.item_id == run.item_id));
    let Some(item) = item else {
        return Ok(all_open("its clicked item is not stored".into()));
    };
    let setup = match item_setup(d.store, &item)? {
        Ok(s) => s,
        Err(why) => return Ok(all_open(why)),
    };
    let transport = match d.hosts.pinned(&setup.card, &setup.item) {
        Ok(t) => t,
        Err(why) => return Ok(all_open(why)),
    };
    // PLAN Task 28 Part B2d: each request is asked through the login it
    // went through, the item's or (a user-level item's root read) the
    // host's dedicated account's.
    let accounts: BTreeMap<String, String> = d
        .store
        .run_commands(run_id)?
        .into_iter()
        .map(|c| (c.command_id, c.account))
        .collect();
    let process = ud_core::checker::process_path(&setup.sections);
    let scope = Scope {
        context: Context::Run {
            run_id,
            item: &setup.item,
        },
        update: &setup.sections.update,
        capability: &setup.capability,
        installed: &[],
        covered: None,
        account_homes: setup.account_homes.as_deref(),
        upstream: Some(&setup.sections.upstream),
        npm: None,
        health_unit: setup.sections.health.unit.as_deref(),
        health_process: process.as_deref(),
        health_account: Some(&setup.account),
        item_paths: &[],
        reader: None,
    };
    let ask =
        async |login: &HostSpec, msg: RunMessage<'_>| -> Result<ud_root_proto::Reply, String> {
            let signed = d.signer.sign_run(msg, &scope).map_err(|e| e.to_string())?;
            let mut log = OutputLog::new(d.redactor.clone());
            ud_adapters::root::send(&*transport, login, &signed, &mut log, &d.redactor)
                .await
                .map_err(|e| e.to_string())
        };
    let mut out = Vec::new();
    for o in &open {
        let Some(id) = RequestId::parse(&o.command_id) else {
            out.push(RequestCheck {
                command_id: o.command_id.clone(),
                closed: Err("its id is not a request id".into()),
            });
            continue;
        };
        let account = accounts
            .get(&o.command_id)
            .map_or(setup.item.account.as_str(), String::as_str);
        let login = match commands::login_of_row(
            d.store,
            &run.batch_id,
            &setup.item,
            &setup.card,
            account,
        )? {
            Ok(l) => l,
            Err(why) => {
                out.push(RequestCheck {
                    command_id: o.command_id.clone(),
                    closed: Err(format!("the request's login was not checked: {why}")),
                });
                continue;
            }
        };
        let terminal = |s: State| match s {
            State::Ended => Some("ended"),
            State::StoppedAfterStart => Some("stopped_after_start"),
            State::CancelledBeforeStart => Some("cancelled_before_start"),
            State::Interrupted => Some("interrupted"),
            _ => None,
        };
        let status = ask(
            &login,
            RunMessage::Status {
                id: &id,
                output_from: None,
            },
        )
        .await;
        let closed = match status.map(|r| r.state) {
            Ok(s) if terminal(s).is_some() => Ok(terminal(s).unwrap_or_default()),
            Ok(State::Running | State::Started) => {
                Err("the request is running on the host".to_owned())
            }
            Ok(State::Unknown | State::Claimed) => {
                match ask(
                    &login,
                    RunMessage::Cancel {
                        id: &id,
                        output_from: None,
                    },
                )
                .await
                .map(|r| r.state)
                {
                    Ok(State::CancelledBeforeStart) => Ok("cancelled_before_start"),
                    Ok(s) if terminal(s).is_some() => Ok(terminal(s).unwrap_or_default()),
                    Ok(s) => Err(format!("its cancel left it {s:?}")),
                    Err(why) => Err(format!("its cancel was not answered: {why}")),
                }
            }
            Ok(s) => Err(format!("its status reads {s:?}")),
            Err(why) => Err(format!("its status was not answered: {why}")),
        };
        if let Ok(state) = closed {
            d.store
                .record_request_closed(&o.command_id, state, d.clock.now_utc())?;
        }
        out.push(RequestCheck {
            command_id: o.command_id.clone(),
            closed,
        });
    }
    Ok(out)
}

/// [`close_requests`] for every run of the item a quarantined hold is of
/// (review P228-C1); none for a hold of no run.
pub async fn close_hold_requests(
    d: &DispatchDeps<'_>,
    hold_id: i64,
) -> Result<Vec<RequestCheck>, StoreError> {
    let mut runs: Vec<String> = d
        .store
        .hold_outstanding(hold_id)?
        .into_iter()
        .map(|o| o.run_id)
        .collect();
    runs.dedup();
    let mut out = Vec::new();
    for run in runs {
        out.extend(close_requests(d, &run).await?);
    }
    Ok(out)
}
