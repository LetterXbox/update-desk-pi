//! A clicked item's run and its command ledger (DESIGN 14.5 *Locks* and
//! *Commands*, 14.1 item 6, 5.7; PLAN Task 28 Part A). Each function is one
//! transaction; those that decide read the clock inside it, after the
//! write lock (review P195-C2's rule).
//!
//! - **The lock.** An item claims its host-and-account lock
//!   (`ItemLocks::lock_key`) in the claim table of 5.2, `resource_holds`,
//!   so across all batches one item at a time runs as an account on a host.
//!   Its other resources are recorded with the run, so that quarantine
//!   names what is affected; they are not locked.
//! - **The run** (`item_runs`) moves forward only: *claimed*, *running*,
//!   *uncertain*, *ended* with an outcome. An item not started 6 hours
//!   after the click ends *expired, not started*.
//! - **The ledger** (`run_commands`): every command is written, and the
//!   write committed, before anything is sent ([`Store::admit_command_as`]).
//!   Admission refuses a call outside the item's running run, for another
//!   host or account, after the run's time budget, after a Stop, or while
//!   another command of the run runs. A repeated tool-call id is answered
//!   from the ledger and never run again.
//! - **Uncertainty** ([`Store::command_uncertain`]) makes the run
//!   *uncertain* and quarantines its holds with a new generation each, as
//!   an interrupted dispatch does (5.2, 5.7): nothing more is admitted, and
//!   the lock stays until the owner decides.

use chrono::SubsecRound as _;
use chrono::{DateTime, Duration, Utc};
use rusqlite::{OptionalExtension, Transaction, params};
use ud_core::click::ClickItem;
use ud_core::enrolment::Destination;

use crate::enrolments::{StoredEnrolment, TrustedWrapper, latest_in, rev_in, trusted_in};
use crate::exec::event;
use crate::{Store, StoreError, parse_ts, sha256_hex, ts};

/// An item not started this long after its click ends *expired, not
/// started* (DESIGN 14.1 item 6, **designer's call**).
pub const EXPIRY_HOURS: i64 = 6;

/// The outcome of an item that expired before it started.
pub const EXPIRED_NOT_STARTED: &str = "expired_not_started";

/// `item_runs` states.
pub const RUN_CLAIMED: &str = "claimed";
pub const RUN_RUNNING: &str = "running";
pub const RUN_UNCERTAIN: &str = "uncertain";
pub const RUN_ENDED: &str = "ended";

/// A clicked item's run, as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunRow {
    pub run_id: String,
    pub batch_id: String,
    pub item_id: String,
    /// The host-and-account lock the run holds.
    pub lock_key: String,
    /// The recorded resources (14.5 *Locks*).
    pub resources: Vec<String>,
    pub state: String,
    pub outcome: Option<String>,
    pub detail: Option<String>,
    pub claimed_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    /// After this, no command is admitted (the run's time budget).
    pub budget_until: Option<DateTime<Utc>>,
    pub stop_requested_at: Option<DateTime<Utc>>,
    pub ended_at: Option<DateTime<Utc>>,
}

/// What kind of call a command is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandKind {
    /// `ud_host_run`: a command line as the item's account.
    Host,
    /// `ud_root`: one wrapper verb; the command id is its request id.
    Root,
}

impl CommandKind {
    pub fn as_str(self) -> &'static str {
        match self {
            CommandKind::Host => "host",
            CommandKind::Root => "root",
        }
    }

    fn parse(s: &str) -> Result<Self, StoreError> {
        match s {
            "host" => Ok(CommandKind::Host),
            "root" => Ok(CommandKind::Root),
            _ => Err(StoreError::Corrupt(format!("command kind {s:?}"))),
        }
    }
}

/// `run_commands` states.
pub const CMD_RUNNING: &str = "running";
pub const CMD_FINISHED: &str = "finished";
pub const CMD_UNCERTAIN: &str = "uncertain";

/// One command of the ledger.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandRow {
    pub command_id: String,
    pub run_id: String,
    pub seq: i64,
    pub tool_call_id: String,
    pub kind: CommandKind,
    pub account: String,
    pub request_json: String,
    pub state: String,
    pub admitted_at: DateTime<Utc>,
    pub deadline_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    /// The recorded result (finished) or the reason (uncertain).
    pub result_json: Option<String>,
    /// When the desk must have established how the command ended, or
    /// call it uncertain (review P204-C3): set once the desk begins to
    /// stop it or to establish that it is gone, and only ever moved
    /// earlier ([`Store::command_recovery`]), so a follower started again
    /// after a desk restart keeps the bound (P204's note on P202-C6).
    pub recover_by: Option<DateTime<Utc>>,
}

/// The result of claiming an item ([`Store::claim_run`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunClaim {
    /// The lock is held and the run is *claimed*.
    Claimed,
    /// Another item holds the lock, or it is quarantined; nothing changed.
    Waiting { resource: String, quarantined: bool },
    /// 6 hours have passed since the click: the run is recorded as ended
    /// *expired, not started*, and nothing is held. `run_id` is the run
    /// stored ended: the one asked for, or the item's own *claimed* run
    /// that would have resumed (review P218-C3).
    Expired { run_id: String },
    /// The item already has a run, in this state.
    Taken { state: String },
    /// The item's *claimed* run, which a desk restart left without its
    /// lock (owner decision 46: only the read-only pre-start checks had
    /// run), holds the lock again and is taken up again under its own run
    /// id, through the pre-start checks.
    Resumed { run_id: String },
}

/// The result of starting a claimed run ([`Store::start_run`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunStart {
    Started {
        budget_until: DateTime<Utc>,
    },
    /// It expired between the claim and the start: ended, lock released.
    Expired,
    /// The run is not *claimed*.
    NotClaimed {
        state: String,
    },
}

/// Where the desk is about to send a run's command, or its pre-start
/// check (review P202-C2): the host card's id and destination, the SSH
/// login it connects as (`None` for a local host), and the key id of the
/// identity that login offers (review P204-C2:
/// `ud_adapters::capability::login_key_id`). It must be the click
/// snapshot's destination, account and login key, and the host's current
/// record must still say so ([`Store::check_send_to`]).
#[derive(Debug, Clone, Copy)]
pub struct SendTo<'a> {
    pub host_id: &'a str,
    pub destination: &'a Destination,
    pub login: Option<&'a str>,
    pub login_key_id: &'a str,
}

/// One call presented to the ledger.
#[derive(Debug, Clone, Copy)]
pub struct CommandCall<'a> {
    pub run_id: &'a str,
    pub batch_id: &'a str,
    /// The item, which must be exactly the click snapshot's: its host and
    /// account are the call's.
    pub item: &'a ClickItem,
    /// Where the command is sent; checked against the snapshot and the
    /// host's current record before anything is written.
    pub send_to: SendTo<'a>,
    pub tool_call_id: &'a str,
    pub kind: CommandKind,
    /// The command line, or the verb and its arguments, as JSON.
    pub request_json: &'a str,
    /// How long the command may run (14.5 *Limits*).
    pub limit: Duration,
    /// The caller's window for the call (PLAN Task 28 review P205-C2: the
    /// driver's step, or a verification's 2 minutes), checked inside
    /// admission's transaction, after the write lock: at or after it the
    /// call is refused ([`CommandRefusal::WindowPassed`]), and the
    /// command's deadline is never later. `None`: only the run's budget
    /// bounds it (the desk's own steps).
    pub not_after: Option<DateTime<Utc>>,
}

/// Why a call was not admitted (DESIGN 14.5 *Admission*). Nothing was
/// written and nothing may be sent.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CommandRefusal {
    #[error("this item has no run with that id")]
    NoRun,
    #[error("the call is outside the item's active run (the run is {state})")]
    OutsideRun { state: String },
    #[error("the call names another host than the item's")]
    OtherHost,
    #[error("the call names another account than the one the item runs as")]
    OtherAccount,
    #[error("the call's item is not the item as the click snapshot holds it")]
    NotTheClickedItem,
    /// The destination the desk would send it to is not the click's, or
    /// the host's current record no longer says so (review P202-C2).
    #[error("the call would not reach the click's destination: {0}")]
    OtherDestination(String),
    #[error("the item's time budget is spent")]
    BudgetSpent,
    /// The caller's window ([`CommandCall::not_after`]) has passed (review
    /// P205-C2).
    #[error("the call's window has passed")]
    WindowPassed,
    #[error("the owner stopped this item")]
    Stopped,
    #[error("another command of this item is running; one command runs at a time")]
    Busy { command_id: String },
    #[error("this tool-call id was already used for another command")]
    ToolCallReused,
    #[error("the tool-call id is empty or longer than 128 bytes")]
    BadToolCallId,
}

/// The ledger's answer to a call ([`Store::admit_command_as`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandAdmission {
    /// Written and committed; the caller may now send it.
    Admitted {
        command_id: String,
        seq: i64,
        deadline_at: DateTime<Utc>,
    },
    /// The same tool-call id with the same request: never run again; this
    /// is the recorded command.
    Repeated(CommandRow),
    Refused(CommandRefusal),
}

/// What the signer's gate reads about a run
/// ([`Store::with_run_gate_recording`]).
#[derive(Debug, Clone, Default)]
pub struct RunGate {
    pub run: Option<RunRow>,
    /// The run's item as its click snapshot holds it.
    pub item: Option<ClickItem>,
    /// The ledger command the request id names, if it is this run's.
    pub command: Option<CommandRow>,
    /// Whether that command's `act` was signed (review P229): a `go` is
    /// signed only after it.
    pub act_signed: bool,
    /// Whether that command's `go` was signed: at most one is.
    pub go_signed: bool,
}

/// A signing the run gate records before the frame can leave the desk
/// ([`Store::with_run_gate_recording`]): the message's kind and expiry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signing {
    /// An `act` (review P228-C1): it claims, and starts nothing.
    Act(DateTime<Utc>),
    /// A `go` (review P229): what starts the request.
    Go(DateTime<Utc>),
}

const RUN_COLS: &str = "run_id, batch_id, item_id, lock_key, resources_json, state, outcome, \
     detail, claimed_at, started_at, budget_until, stop_requested_at, ended_at";

const CMD_COLS: &str = "command_id, run_id, seq, tool_call_id, kind, account, request_json, \
     state, admitted_at, deadline_at, finished_at, result_json, recover_by";

fn opt_ts(s: Option<String>) -> Result<Option<DateTime<Utc>>, StoreError> {
    s.as_deref().map(parse_ts).transpose()
}

type RawRun = (
    String,
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

fn raw_run(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawRun> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
        r.get(7)?,
        r.get(8)?,
        r.get(9)?,
        r.get(10)?,
        r.get(11)?,
        r.get(12)?,
    ))
}

fn run_of(x: RawRun) -> Result<RunRow, StoreError> {
    let resources: Vec<String> = serde_json::from_str(&x.4)
        .map_err(|_| StoreError::Corrupt(format!("run {}: resources", x.0)))?;
    Ok(RunRow {
        run_id: x.0,
        batch_id: x.1,
        item_id: x.2,
        lock_key: x.3,
        resources,
        state: x.5,
        outcome: x.6,
        detail: x.7,
        claimed_at: parse_ts(&x.8)?,
        started_at: opt_ts(x.9)?,
        budget_until: opt_ts(x.10)?,
        stop_requested_at: opt_ts(x.11)?,
        ended_at: opt_ts(x.12)?,
    })
}

type RawCmd = (
    String,
    String,
    i64,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
);

fn raw_cmd(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawCmd> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
        r.get(7)?,
        r.get(8)?,
        r.get(9)?,
        r.get(10)?,
        r.get(11)?,
        r.get(12)?,
    ))
}

fn cmd_of(x: RawCmd) -> Result<CommandRow, StoreError> {
    Ok(CommandRow {
        command_id: x.0,
        run_id: x.1,
        seq: x.2,
        tool_call_id: x.3,
        kind: CommandKind::parse(&x.4)?,
        account: x.5,
        request_json: x.6,
        state: x.7,
        admitted_at: parse_ts(&x.8)?,
        deadline_at: parse_ts(&x.9)?,
        finished_at: opt_ts(x.10)?,
        result_json: x.11,
        recover_by: opt_ts(x.12)?,
    })
}

pub(crate) fn run_in(
    conn: &rusqlite::Connection,
    run_id: &str,
) -> Result<Option<RunRow>, StoreError> {
    conn.query_row(
        &format!("SELECT {RUN_COLS} FROM item_runs WHERE run_id = ?1"),
        [run_id],
        raw_run,
    )
    .optional()?
    .map(run_of)
    .transpose()
}

fn cmd_in(conn: &rusqlite::Connection, command_id: &str) -> Result<Option<CommandRow>, StoreError> {
    conn.query_row(
        &format!("SELECT {CMD_COLS} FROM run_commands WHERE command_id = ?1"),
        [command_id],
        raw_cmd,
    )
    .optional()?
    .map(cmd_of)
    .transpose()
}

/// The click's time, which bounds when its items may start.
pub(crate) fn click_time(
    tx: &Transaction<'_>,
    batch_id: &str,
) -> Result<DateTime<Utc>, StoreError> {
    let at: Option<String> = tx
        .query_row(
            "SELECT created_at FROM click_batches WHERE batch_id = ?1",
            [batch_id],
            |r| r.get(0),
        )
        .optional()?;
    parse_ts(&at.ok_or_else(|| StoreError::Invalid(format!("no click batch {batch_id:?}")))?)
}

pub(crate) fn expired(clicked: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    now >= clicked + Duration::hours(EXPIRY_HOURS)
}

/// Whether `command_id`'s `act`, and its `go`, were signed (review P229).
fn signings_in(conn: &rusqlite::Connection, command_id: &str) -> Result<(bool, bool), StoreError> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM signed_acts WHERE command_id = ?1),
                EXISTS (SELECT 1 FROM signed_gos WHERE command_id = ?1)",
        [command_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?)
}

/// A root command whose signed request may still start or run on its host
/// (reviews P228-C1, P229): the desk signed its `go` (since review P229 an
/// `act` alone only claims its id, and starts nothing), or it is one of
/// the single-phase `act`s signed before migration 0040, whose wrapper
/// started a unit on the `act` alone; and no sealed answer shows its
/// request terminal. There is **no expiry fallback** (review P229-C1): a
/// unit can outlive every deadline the desk could compute, so the only
/// way out is authenticated terminal evidence. A host that never answers
/// again keeps its item's lock quarantined; nothing releases it otherwise.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outstanding {
    pub command_id: String,
    pub run_id: String,
    /// One of the `act`s signed before migration 0040 (review P229-C3),
    /// which could have started on its own.
    pub single_phase: bool,
}

/// The root command results that a sealed terminal answer recorded, for a
/// command the desk sent a `go`: review P227-C1 finishes `refused` only
/// after `cancel` proved the request never ran.
const TERMINAL_RESULTS: [&str; 4] = [
    "ended",
    "stopped_after_start",
    "cancelled_before_start",
    "refused",
];

/// The outstanding root commands of run `run_id` ([`Outstanding`]).
pub(crate) fn outstanding_in(
    conn: &rusqlite::Connection,
    run_id: &str,
) -> Result<Vec<Outstanding>, StoreError> {
    let mut st = conn.prepare(
        "SELECT c.command_id, c.state, c.result_json,
                EXISTS (SELECT 1 FROM single_phase_acts s WHERE s.command_id = c.command_id)
         FROM run_commands c
         WHERE c.run_id = ?1 AND c.kind = 'root'
           AND (EXISTS (SELECT 1 FROM signed_gos g WHERE g.command_id = c.command_id)
                OR EXISTS (SELECT 1 FROM single_phase_acts s
                           WHERE s.command_id = c.command_id))
           AND NOT EXISTS (SELECT 1 FROM request_closures r WHERE r.command_id = c.command_id)
         ORDER BY c.seq",
    )?;
    let rows: Vec<(String, String, Option<String>, bool)> = st
        .query_map([run_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<Result<_, _>>()?;
    let mut out = Vec::new();
    for (command_id, state, result, single_phase) in rows {
        let finished = (state == CMD_FINISHED)
            .then(|| {
                result
                    .as_deref()
                    .and_then(|j| serde_json::from_str::<serde_json::Value>(j).ok())
                    .filter(|v| v["kind"] == "root")
                    .and_then(|v| v["state"].as_str().map(str::to_owned))
            })
            .flatten();
        // Review P229-C3: a single-phase `act` closes only through a
        // closure recorded since, or a follower that never sent it.
        let terminal = finished.as_deref().is_some_and(|s| {
            if single_phase {
                s == "not_signed"
            } else {
                TERMINAL_RESULTS.contains(&s)
            }
        });
        if !terminal {
            out.push(Outstanding {
                command_id,
                run_id: run_id.to_owned(),
                single_phase,
            });
        }
    }
    Ok(out)
}

/// The outstanding root commands of every run of item `(batch_id,
/// item_id)`.
pub(crate) fn item_outstanding_in(
    conn: &rusqlite::Connection,
    batch_id: &str,
    item_id: &str,
) -> Result<Vec<Outstanding>, StoreError> {
    let mut st =
        conn.prepare("SELECT run_id FROM item_runs WHERE batch_id = ?1 AND item_id = ?2")?;
    let runs: Vec<String> = st
        .query_map(params![batch_id, item_id], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let mut out = Vec::new();
    for run in runs {
        out.extend(outstanding_in(conn, &run)?);
    }
    Ok(out)
}

/// What a hold kept by outstanding signed requests says (reviews P228-C1,
/// P229).
pub const OUTSTANDING_REASON: &str =
    "a signed root request of the run may still start or run on the host";

/// Releases the run's `held` holds (quarantined ones stay). Reviews
/// P228-C1, P229: while a signed `go` of the run (or a single-phase `act`)
/// may still start or run ([`Outstanding`]), the holds are quarantined
/// instead, whatever path ends the run, so no lock is let go behind an
/// executable request.
pub(crate) fn release(
    tx: &Transaction<'_>,
    run: &RunRow,
    at: DateTime<Utc>,
) -> Result<(), StoreError> {
    if !outstanding_in(tx, &run.run_id)?.is_empty() {
        return quarantine(tx, &run.batch_id, &run.item_id, OUTSTANDING_REASON);
    }
    tx.execute(
        "UPDATE resource_holds SET state = 'released', released_at = ?3
         WHERE batch_id = ?1 AND item_id = ?2 AND state = 'held'",
        params![run.batch_id, run.item_id, ts(at)],
    )?;
    Ok(())
}

/// Quarantines the item's `held` holds, each with a new generation (5.2).
pub(crate) fn quarantine(
    tx: &Transaction<'_>,
    batch_id: &str,
    item_id: &str,
    reason: &str,
) -> Result<(), StoreError> {
    let mut stmt = tx.prepare(
        "SELECT hold_id, resource FROM resource_holds
         WHERE batch_id = ?1 AND item_id = ?2 AND state = 'held'",
    )?;
    let holds: Vec<(i64, String)> = stmt
        .query_map(params![batch_id, item_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    drop(stmt);
    for (hold_id, resource) in holds {
        // Update first: inserts that collide are refused (0012).
        if tx.execute(
            "UPDATE resource_gens SET gen = gen + 1 WHERE resource = ?1",
            [&resource],
        )? == 0
        {
            tx.execute(
                "INSERT INTO resource_gens(resource, gen) VALUES (?1, 1)",
                [&resource],
            )?;
        }
        let generation: i64 = tx.query_row(
            "SELECT gen FROM resource_gens WHERE resource = ?1",
            [&resource],
            |r| r.get(0),
        )?;
        tx.execute(
            "UPDATE resource_holds SET state = 'quarantined', quarantine_gen = ?2, reason = ?3
             WHERE hold_id = ?1",
            params![hold_id, generation, reason],
        )?;
    }
    Ok(())
}

/// Whether `to` reaches the destination the click snapshot holds for
/// `item`, as the host's current record still has it (review P202-C2);
/// `None` when it does. In order: the item must be exactly the snapshot's;
/// `to` must name its host, its destination (address and port), log in
/// as its account (a local host: no login) and offer the snapshot's login
/// key (review P204-C2); the host's latest enrolment
/// record must hold the same destination and host key and enrol the
/// account with the same login key; and for an SSH host the recorded host
/// key (what the desk's `known_hosts` is built from) must be the
/// snapshot's.
///
/// `control` (PLAN Task 28 Part B2d; **designer's call**): the command
/// goes as the host's dedicated account, the desk's control account, not
/// as the item's (a root read of a user-level item's paths, whose own
/// account has no sudo). The account must then be the one the host's
/// enrolment record at the snapshot's revision marks dedicated, `to` must
/// log in as it with the login key that record holds for it, and the
/// host's latest record must still enrol it, dedicated, with that key; the
/// item, its host, destination and host key are checked as above.
fn destination_refusal(
    conn: &rusqlite::Connection,
    batch_id: &str,
    item: &ClickItem,
    to: &SendTo<'_>,
    control: Option<&str>,
    dedicated: bool,
) -> Result<Option<CommandRefusal>, StoreError> {
    use CommandRefusal as R;
    let Some(snap) = crate::clicks::read_items(conn, batch_id)?
        .into_iter()
        .find(|i| i.item_id == item.item_id)
    else {
        return Ok(Some(R::NoRun));
    };
    if snap.host_id != item.host_id {
        return Ok(Some(R::OtherHost));
    }
    if snap.account != item.account {
        return Ok(Some(R::OtherAccount));
    }
    if snap != *item {
        return Ok(Some(R::NotTheClickedItem));
    }
    let other = |m: &str| Ok(Some(R::OtherDestination(m.to_owned())));
    if to.host_id != snap.host_id {
        return Ok(Some(R::OtherHost));
    }
    if *to.destination != snap.destination {
        return other("the host card's address or port is not the click's");
    }
    let (account, key) = match control {
        None => (snap.account.as_str(), snap.login_key_id.clone()),
        Some(name) => {
            let at_click = rev_in(conn, &snap.host_id, snap.enrolment_rev)?;
            let Some(a) = at_click
                .as_ref()
                .and_then(|r| r.enrolment.account(name))
                .filter(|a| a.dedicated == dedicated)
            else {
                return other(
                    "the account is not the host's dedicated account in the record the click named",
                );
            };
            (name, a.login_key_id.clone())
        }
    };
    match (&snap.destination, to.login) {
        (Destination::Local, None) => {}
        (Destination::Ssh { .. }, Some(user)) if user == account => {}
        _ => return other("the login is not the click's account"),
    }
    if to.login_key_id != key {
        return other("the login's identity key is not the click's login key");
    }
    let Some(latest) = latest_in(conn, &snap.host_id)? else {
        return other("the host has no enrolment record");
    };
    let e = &latest.enrolment;
    if e.destination != snap.destination || e.host_key != snap.host_key {
        return other("the host's current record has another destination or host key");
    }
    if !e
        .account(account)
        .is_some_and(|a| a.login_key_id == key && (control.is_none() || a.dedicated == dedicated))
    {
        return other("the host's current record does not enrol the click's account and login key");
    }
    if let Some(fp) = &snap.host_key {
        let recorded: Option<String> = conn
            .query_row(
                "SELECT fingerprint FROM host_keys WHERE host_id = ?1",
                [&snap.host_id],
                |r| r.get(0),
            )
            .optional()?;
        if recorded.as_deref() != Some(fp.as_str()) {
            return other("the host's recorded host key is not the click's");
        }
    }
    Ok(None)
}

/// Whether `run` is a *claimed* run that a desk restart left to resume
/// (owner decision 46; [`Store::recover_interrupted_runs`]): claimed, its
/// item holding no lock, held or quarantined. A claimed run holds its lock
/// from the claim's own transaction until it starts or ends, so only the
/// recovery at start can leave one without it.
pub(crate) fn resumable_in(conn: &rusqlite::Connection, run: &RunRow) -> Result<bool, StoreError> {
    if run.state != RUN_CLAIMED {
        return Ok(false);
    }
    let holds: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM resource_holds WHERE batch_id = ?1 AND item_id = ?2
             AND state IN ('held', 'quarantined'))",
        params![run.batch_id, run.item_id],
        |r| r.get(0),
    )?;
    Ok(!holds)
}

pub(crate) fn end_in(
    tx: &Transaction<'_>,
    run: &RunRow,
    outcome: &str,
    detail: &str,
    at: DateTime<Utc>,
) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE item_runs SET state = 'ended', outcome = ?2, detail = ?3, ended_at = ?4
         WHERE run_id = ?1",
        params![run.run_id, outcome, detail, ts(at)],
    )?;
    release(tx, run, at)?;
    event(tx, &run.batch_id, &run.item_id, outcome, detail, at)
}

/// The owner's Stop of `run_id` inside a transaction ([`Store::request_run_stop`],
/// and the batch's Stop, `Store::stop_click_batch`): stored on a *claimed*
/// or *running* run not yet stopped, and every running command's recovery
/// bound moved to `grace` after the Stop (or after its deadline, if that is
/// earlier), unless it is already earlier. `false` if nothing was stored.
pub(crate) fn stop_in(
    tx: &Transaction<'_>,
    run_id: &str,
    at: DateTime<Utc>,
    grace: Duration,
) -> Result<bool, StoreError> {
    let n = tx.execute(
        "UPDATE item_runs SET stop_requested_at = ?2
         WHERE run_id = ?1 AND state IN ('claimed', 'running') AND stop_requested_at IS NULL",
        params![run_id, ts(at)],
    )?;
    if n != 1 {
        return Ok(false);
    }
    let running: Vec<(String, String)> = {
        let mut st = tx.prepare(
            "SELECT command_id, deadline_at FROM run_commands
             WHERE run_id = ?1 AND state = 'running'",
        )?;
        st.query_map([run_id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?
    };
    for (command_id, deadline_at) in running {
        let by = parse_ts(&deadline_at)?.min(at) + grace;
        // Timestamps are written in one fixed RFC 3339 form (`ts`), so
        // they order as text; the trigger allows only an earlier bound.
        tx.execute(
            "UPDATE run_commands SET recover_by = min(coalesce(recover_by, ?2), ?2)
             WHERE command_id = ?1 AND state = 'running'",
            params![command_id, ts(by)],
        )?;
    }
    Ok(true)
}

impl Store {
    /// Claims a clicked item's host-operation lock and records its run
    /// as *claimed*, in one transaction (DESIGN 14.5 *Locks*, 15.2.5). The
    /// lock is derived here from the click snapshot's host
    /// ([`ud_core::machine::machine_lock_key`], review P202), never taken
    /// from the caller. The clock is read inside it: 6 hours after the
    /// click, the run is recorded as ended *expired, not started* instead
    /// (14.1 item 6). If another item, in any batch, holds or has
    /// quarantined the lock, nothing changes. `resources` are recorded with
    /// the run, not locked. An item whose *claimed* run a desk restart
    /// left without its lock (owner decision 46) takes the lock again under
    /// that run's own id ([`RunClaim::Resumed`]; `run_id` is not used), or
    /// expires (that run ended, its id returned) or waits as above.
    pub fn claim_run(
        &self,
        batch_id: &str,
        item_id: &str,
        run_id: &str,
        resources: &[String],
        clock: &dyn ud_core::clock::Clock,
    ) -> Result<RunClaim, StoreError> {
        if run_id.len() != 32
            || !run_id
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(StoreError::Invalid(
                "a run id is 32 lower-case hex digits".into(),
            ));
        }
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let now = clock.now_utc();
        let known: Option<(String, String)> = tx
            .query_row(
                "SELECT host_id, account FROM click_items WHERE batch_id = ?1 AND item_id = ?2",
                params![batch_id, item_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((host_id, _account)) = known else {
            return Err(StoreError::Invalid(format!(
                "no clicked item {item_id:?} in batch {batch_id:?}"
            )));
        };
        // PLAN Task 33 Batch 2 (DESIGN 15.2.5): the machine's lock, whatever
        // the account; taking it raises the lock's epoch.
        let lock_key = ud_core::machine::machine_lock_key(&host_id);
        let lock_key = lock_key.as_str();
        let taken: Option<String> = tx
            .query_row(
                "SELECT state FROM item_runs WHERE batch_id = ?1 AND item_id = ?2",
                params![batch_id, item_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(state) = taken {
            let run_id: String = tx.query_row(
                "SELECT run_id FROM item_runs WHERE batch_id = ?1 AND item_id = ?2",
                params![batch_id, item_id],
                |r| r.get(0),
            )?;
            let run = run_in(&tx, &run_id)?
                .ok_or_else(|| StoreError::Corrupt(format!("run {run_id} vanished")))?;
            if !resumable_in(&tx, &run)? {
                return Ok(RunClaim::Taken { state });
            }
            // Owner decision 46: the claimed run a restart left resumes,
            // under its own id; its recorded resources stay as claimed.
            if expired(click_time(&tx, batch_id)?, now) {
                end_in(
                    &tx,
                    &run,
                    EXPIRED_NOT_STARTED,
                    "not started within 6 hours of the click",
                    now,
                )?;
                tx.commit()?;
                return Ok(RunClaim::Expired { run_id });
            }
            // Review P321-C5: a machine enrolled as two hosts is not
            // resumed either, before any hold.
            if crate::host_lock::conflict_in(&tx, &host_id)? {
                return Ok(RunClaim::Waiting {
                    resource: format!(
                        "{lock_key} (this machine is enrolled as two hosts: enrol one again or \
                         remove the other)"
                    ),
                    quarantined: true,
                });
            }
            // Review P320-C5: a claim from before Batch 2 resumes in the
            // machine lock's domain, its key moved to `<host>/machine` in
            // the same transaction, so it meets the machine's holders
            // (maintenance among them) and advances the machine's epoch.
            if run.lock_key != lock_key {
                tx.execute(
                    "UPDATE item_runs SET lock_key = ?2 WHERE run_id = ?1",
                    params![run.run_id, lock_key],
                )?;
            }
            // A claim, a hold from before Batch 2, or apt maintenance.
            if let Some((resource, quarantined)) =
                crate::host_lock::exclusive_holder(&tx, lock_key)?
            {
                return Ok(RunClaim::Waiting {
                    resource,
                    quarantined,
                });
            }
            tx.execute(
                "INSERT INTO resource_holds(resource, batch_id, item_id, state, since)
                 VALUES (?1, ?2, ?3, 'held', ?4)",
                params![lock_key, batch_id, item_id, ts(now)],
            )?;
            crate::host_lock::raise_epoch(&tx, lock_key)?;
            event(&tx, batch_id, item_id, "claimed again", lock_key, now)?;
            tx.commit()?;
            return Ok(RunClaim::Resumed { run_id });
        }
        let resources_json =
            serde_json::to_string(resources).map_err(|e| StoreError::Invalid(e.to_string()))?;
        if expired(click_time(&tx, batch_id)?, now) {
            tx.execute(
                "INSERT INTO item_runs(run_id, batch_id, item_id, lock_key, resources_json,
                     state, outcome, detail, claimed_at, ended_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'ended', ?6, ?7, ?8, ?8)",
                params![
                    run_id,
                    batch_id,
                    item_id,
                    lock_key,
                    resources_json,
                    EXPIRED_NOT_STARTED,
                    "not started within 6 hours of the click",
                    ts(now)
                ],
            )?;
            event(
                &tx,
                batch_id,
                item_id,
                EXPIRED_NOT_STARTED,
                "not started within 6 hours of the click",
                now,
            )?;
            tx.commit()?;
            return Ok(RunClaim::Expired {
                run_id: run_id.to_owned(),
            });
        }
        // Review P320-C2: a machine enrolled as two hosts is not claimed
        // until the owner resolves it.
        if crate::host_lock::conflict_in(&tx, &host_id)? {
            return Ok(RunClaim::Waiting {
                resource: format!(
                    "{lock_key} (this machine is enrolled as two hosts: enrol one again or \
                     remove the other)"
                ),
                quarantined: true,
            });
        }
        // An item has one run, so a holder is always another item: a
        // claim, a hold from before Batch 2, or apt maintenance.
        if let Some((resource, quarantined)) = crate::host_lock::exclusive_holder(&tx, lock_key)? {
            return Ok(RunClaim::Waiting {
                resource,
                quarantined,
            });
        }
        tx.execute(
            "INSERT INTO resource_holds(resource, batch_id, item_id, state, since)
             VALUES (?1, ?2, ?3, 'held', ?4)",
            params![lock_key, batch_id, item_id, ts(now)],
        )?;
        crate::host_lock::raise_epoch(&tx, lock_key)?;
        tx.execute(
            "INSERT INTO item_runs(run_id, batch_id, item_id, lock_key, resources_json, state,
                 claimed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 'claimed', ?6)",
            params![run_id, batch_id, item_id, lock_key, resources_json, ts(now)],
        )?;
        event(&tx, batch_id, item_id, "claimed", lock_key, now)?;
        tx.commit()?;
        Ok(RunClaim::Claimed)
    }

    /// Starts a claimed run once its pre-start checks passed (14.1 item 6):
    /// *running*, with its time budget from now. Read inside the
    /// transaction, a clock past the click's 6 hours ends it *expired, not
    /// started* and releases its lock instead.
    pub fn start_run(
        &self,
        run_id: &str,
        budget: Duration,
        clock: &dyn ud_core::clock::Clock,
    ) -> Result<RunStart, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let now = clock.now_utc();
        let run = run_in(&tx, run_id)?
            .ok_or_else(|| StoreError::Invalid(format!("no run {run_id:?}")))?;
        if run.state != RUN_CLAIMED {
            return Ok(RunStart::NotClaimed { state: run.state });
        }
        if expired(click_time(&tx, &run.batch_id)?, now) {
            end_in(
                &tx,
                &run,
                EXPIRED_NOT_STARTED,
                "not started within 6 hours of the click",
                now,
            )?;
            tx.commit()?;
            return Ok(RunStart::Expired);
        }
        let budget_until = now + budget;
        tx.execute(
            "UPDATE item_runs SET state = 'running', started_at = ?2, budget_until = ?3
             WHERE run_id = ?1 AND state = 'claimed'",
            params![run_id, ts(now), ts(budget_until)],
        )?;
        event(&tx, &run.batch_id, &run.item_id, "started", run_id, now)?;
        tx.commit()?;
        Ok(RunStart::Started { budget_until })
    }

    /// Ends a *claimed* or *running* run with `outcome`, releasing its
    /// lock. `false` when it is in another state or a command of it is
    /// still running: an item holds its lock until it ends with nothing
    /// running (14.5 *Locks*). An *uncertain* run is ended only by the
    /// owner's decision, which is not built here.
    pub fn end_run(
        &self,
        run_id: &str,
        outcome: &str,
        detail: &str,
        at: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let Some(run) = run_in(&tx, run_id)? else {
            return Ok(false);
        };
        let busy: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM run_commands WHERE run_id = ?1 AND state = 'running')",
            [run_id],
            |r| r.get(0),
        )?;
        if busy || !(run.state == RUN_CLAIMED || run.state == RUN_RUNNING) {
            return Ok(false);
        }
        end_in(&tx, &run, outcome, detail, at)?;
        tx.commit()?;
        Ok(true)
    }

    /// The owner's Stop for a run: no further command is admitted, and a
    /// running one is stopped by its poller. In the same transaction every
    /// running command's recovery bound (`recover_by`) moves to `grace`
    /// after the Stop, or after its deadline if that is earlier, unless it
    /// is already earlier (review P206-C3), so a follower that reads the
    /// stored bound again sees the Stop. `grace` is the followers' own
    /// (`CommandDeps::unreachable_grace`). `false` if the run is not
    /// claimed or running, or was already stopped.
    pub fn request_run_stop(
        &self,
        run_id: &str,
        at: DateTime<Utc>,
        grace: Duration,
    ) -> Result<bool, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if !stop_in(&tx, run_id, at, grace)? {
            return Ok(false);
        }
        tx.commit()?;
        Ok(true)
    }

    /// One run.
    pub fn run(&self, run_id: &str) -> Result<Option<RunRow>, StoreError> {
        run_in(&self.conn(), run_id)
    }

    /// A clicked item's run, if it has one.
    pub fn item_run(&self, batch_id: &str, item_id: &str) -> Result<Option<RunRow>, StoreError> {
        self.conn()
            .query_row(
                &format!("SELECT {RUN_COLS} FROM item_runs WHERE batch_id = ?1 AND item_id = ?2"),
                params![batch_id, item_id],
                raw_run,
            )
            .optional()?
            .map(run_of)
            .transpose()
    }

    /// One ledger command.
    pub fn command(&self, command_id: &str) -> Result<Option<CommandRow>, StoreError> {
        cmd_in(&self.conn(), command_id)
    }

    /// The run's outstanding root commands (reviews P228-C1, P229).
    pub fn outstanding_requests(&self, run_id: &str) -> Result<Vec<Outstanding>, StoreError> {
        outstanding_in(&self.conn(), run_id)
    }

    /// The outstanding root commands of the runs a hold's item has
    /// (reviews P228-C1, P229); none for a hold of no run.
    pub fn hold_outstanding(&self, hold_id: i64) -> Result<Vec<Outstanding>, StoreError> {
        let conn = self.conn();
        let Some((batch, item)) = conn
            .query_row(
                "SELECT batch_id, item_id FROM resource_holds WHERE hold_id = ?1",
                [hold_id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?
        else {
            return Ok(Vec::new());
        };
        item_outstanding_in(&conn, &batch, &item)
    }

    /// Records that a sealed answer showed root command `command_id`'s
    /// request terminal on its host (review P228-C1): `state` one of
    /// `cancelled_before_start`, `stopped_after_start`, `ended`,
    /// `interrupted`. Only for a root command whose `act` was signed;
    /// `false` if it was recorded already. A closure of a command with no
    /// `go` (review P229) changes nothing outstanding, and is kept as
    /// evidence all the same.
    pub fn record_request_closed(
        &self,
        command_id: &str,
        state: &str,
        at: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let signed: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM signed_acts WHERE command_id = ?1)",
            [command_id],
            |r| r.get(0),
        )?;
        if !signed {
            return Err(StoreError::Invalid(format!(
                "{command_id} names no signed root request"
            )));
        }
        let done: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM request_closures WHERE command_id = ?1)",
            [command_id],
            |r| r.get(0),
        )?;
        if done {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO request_closures(command_id, state, at) VALUES (?1, ?2, ?3)",
            params![command_id, state, ts(at)],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// A run's ledger, in order.
    pub fn run_commands(&self, run_id: &str) -> Result<Vec<CommandRow>, StoreError> {
        let conn = self.conn();
        let mut st = conn.prepare(&format!(
            "SELECT {CMD_COLS} FROM run_commands WHERE run_id = ?1 ORDER BY seq"
        ))?;
        let rows = st
            .query_map([run_id], raw_cmd)?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter().map(cmd_of).collect()
    }

    /// Admits one call to the ledger (DESIGN 14.5 *Admission* and
    /// *Identity*), in one transaction that reads the clock after the write
    /// lock. In order:
    /// - the run must be this item's;
    /// - a tool-call id the run already used is answered from the ledger
    ///   ([`CommandAdmission::Repeated`]) when the request is the same, and
    ///   refused otherwise; it is never run again;
    /// - the run must be *running*; the call's item exactly the click
    ///   snapshot's, for its host and account; where it is sent, the
    ///   snapshot's destination and account, as the host's current record
    ///   still has them (review P202-C2); within the run's budget and the
    ///   call's own window (`not_after`, review P205-C2), not stopped, and
    ///   no other command of the run may be running;
    /// - the command is then written as *running* with `command_id` and
    ///   its deadline (its limit from now, never past `not_after`), and
    ///   committed. Only after this returns may anything
    ///   be sent (5.7: a failed commit sends nothing).
    ///
    /// With `control`, for a root command sent as the host's
    /// dedicated account, `control`, rather than as the item's own (PLAN
    /// Task 28 Part B2d: a root read of a user-level item's paths). The
    /// login is checked as [`Store::check_control_send_to`] checks it, and
    /// the ledger's row names `control` as its account, so a follower
    /// started again after a restart knows which login to ask through.
    /// Everything else is admission's: the item's own run, running, within
    /// its budget and window, not stopped, one command at a time.
    pub fn admit_command_as(
        &self,
        call: &CommandCall<'_>,
        command_id: &str,
        clock: &dyn ud_core::clock::Clock,
        control: Option<&str>,
    ) -> Result<CommandAdmission, StoreError> {
        use CommandRefusal as R;
        let account = control.unwrap_or(&call.item.account);
        let refused = |r| Ok(CommandAdmission::Refused(r));
        if call.tool_call_id.is_empty() || call.tool_call_id.len() > 128 {
            return refused(R::BadToolCallId);
        }
        if command_id.len() != 32
            || !command_id
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(StoreError::Invalid(
                "a command id is 32 lower-case hex digits".into(),
            ));
        }
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let now = clock.now_utc();
        let Some(run) = run_in(&tx, call.run_id)? else {
            return refused(R::NoRun);
        };
        if run.batch_id != call.batch_id || run.item_id != call.item.item_id {
            return refused(R::NoRun);
        }
        let sha = sha256_hex(call.request_json.as_bytes());
        let used: Option<RawCmd> = tx
            .query_row(
                &format!(
                    "SELECT {CMD_COLS} FROM run_commands WHERE run_id = ?1 AND tool_call_id = ?2"
                ),
                params![call.run_id, call.tool_call_id],
                raw_cmd,
            )
            .optional()?;
        if let Some(raw) = used {
            let same: bool = tx.query_row(
                "SELECT request_sha256 = ?2 AND kind = ?3 AND account = ?4 FROM run_commands
                 WHERE command_id = ?1",
                params![raw.0, sha, call.kind.as_str(), account],
                |r| r.get(0),
            )?;
            return if same {
                Ok(CommandAdmission::Repeated(cmd_of(raw)?))
            } else {
                refused(R::ToolCallReused)
            };
        }
        if run.state != RUN_RUNNING {
            return refused(R::OutsideRun { state: run.state });
        }
        // The item, its host and account, and where the command would go
        // (review P202-C2).
        if let Some(r) =
            destination_refusal(&tx, &run.batch_id, call.item, &call.send_to, control, true)?
        {
            return refused(r);
        }
        if run.stop_requested_at.is_some() {
            return refused(R::Stopped);
        }
        if run.budget_until.is_none_or(|b| now >= b) {
            return refused(R::BudgetSpent);
        }
        if call.not_after.is_some_and(|n| now >= n) {
            return refused(R::WindowPassed);
        }
        let running: Option<String> = tx
            .query_row(
                "SELECT command_id FROM run_commands WHERE run_id = ?1 AND state = 'running'",
                [call.run_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(command_id) = running {
            return refused(R::Busy { command_id });
        }
        let seq: i64 = tx.query_row(
            "SELECT coalesce(max(seq), 0) + 1 FROM run_commands WHERE run_id = ?1",
            [call.run_id],
            |r| r.get(0),
        )?;
        // PLAN Task 33 Batch 1 (found on the test VM): at the precision the
        // ledger stores (microseconds), so the deadline the caller is given
        // is the one the run gate reads back; a real clock's nanoseconds
        // would otherwise make every `go` "outlive" its own command.
        let deadline_at = call
            .not_after
            .map_or(now + call.limit, |n| n.min(now + call.limit))
            .trunc_subsecs(6);
        tx.execute(
            "INSERT INTO run_commands(command_id, run_id, seq, tool_call_id, kind, account,
                 request_json, request_sha256, state, admitted_at, deadline_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'running', ?9, ?10)",
            params![
                command_id,
                call.run_id,
                seq,
                call.tool_call_id,
                call.kind.as_str(),
                account,
                call.request_json,
                sha,
                ts(now),
                ts(deadline_at)
            ],
        )?;
        tx.commit()?;
        Ok(CommandAdmission::Admitted {
            command_id: command_id.to_owned(),
            seq,
            deadline_at,
        })
    }

    /// Whether `to` reaches the destination the click snapshot of batch
    /// `batch_id` holds for `item`, as the host's current record still has
    /// it (review P202-C2): the pre-start checks ask this before they send
    /// anything, as admission does inside its transaction. `None` when it
    /// does; otherwise why not.
    pub fn check_send_to(
        &self,
        batch_id: &str,
        item: &ClickItem,
        to: &SendTo<'_>,
    ) -> Result<Option<CommandRefusal>, StoreError> {
        destination_refusal(&self.conn(), batch_id, item, to, None, true)
    }

    /// [`Store::check_send_to`] for the host's dedicated account `account`
    /// in place of the item's (PLAN Task 28 Part B2d): it must be the
    /// account the host's record at the snapshot's revision marks
    /// dedicated, `to` its login with that record's login key, and the
    /// latest record must still enrol it so.
    pub fn check_control_send_to(
        &self,
        batch_id: &str,
        item: &ClickItem,
        account: &str,
        to: &SendTo<'_>,
    ) -> Result<Option<CommandRefusal>, StoreError> {
        destination_refusal(&self.conn(), batch_id, item, to, Some(account), true)
    }

    /// [`Store::check_send_to`] for a per-user account `account` of the
    /// host in place of the item's (PLAN Task 33 Batch 5): a system run's
    /// read of a user-level tracked item's unit. It must be a per-user
    /// account the host's record at the snapshot's revision enrols, `to`
    /// its login with that record's login key, and the latest record must
    /// still enrol it so.
    pub fn check_tracked_send_to(
        &self,
        batch_id: &str,
        item: &ClickItem,
        account: &str,
        to: &SendTo<'_>,
    ) -> Result<Option<CommandRefusal>, StoreError> {
        destination_refusal(&self.conn(), batch_id, item, to, Some(account), false)
    }

    /// Records when the desk must have established how a running command
    /// ended (review P204-C3): `by`, or the bound already recorded if it
    /// is earlier, since a bound only ever moves earlier. Returns the
    /// recorded bound; `None` if the command is not running.
    pub fn command_recovery(
        &self,
        command_id: &str,
        by: DateTime<Utc>,
    ) -> Result<Option<DateTime<Utc>>, StoreError> {
        let conn = self.conn();
        // Timestamps are written in one fixed RFC 3339 form (`ts`), so
        // they order as text.
        conn.execute(
            "UPDATE run_commands SET recover_by = min(coalesce(recover_by, ?2), ?2)
             WHERE command_id = ?1 AND state = 'running'",
            params![command_id, ts(by)],
        )?;
        let at: Option<Option<String>> = conn
            .query_row(
                "SELECT recover_by FROM run_commands WHERE command_id = ?1 AND state = 'running'",
                [command_id],
                |r| r.get(0),
            )
            .optional()?;
        at.flatten().as_deref().map(parse_ts).transpose()
    }

    /// Records a running command's result, once. `false` if it is not
    /// running (already finished or uncertain).
    pub fn finish_command(
        &self,
        command_id: &str,
        result_json: &str,
        at: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        let n = self.conn().execute(
            "UPDATE run_commands SET state = 'finished', finished_at = ?2, result_json = ?3
             WHERE command_id = ?1 AND state = 'running'",
            params![command_id, ts(at), result_json],
        )?;
        Ok(n == 1)
    }

    /// The desk cannot establish that a running command finished (DESIGN
    /// 14.5 *Uncertainty comes first*): in one transaction the command and
    /// its run become *uncertain* and the run's holds are quarantined, each
    /// with a new generation (5.2, 5.7). Nothing more is admitted for the
    /// run, and its lock stays until the owner decides. `false` if the
    /// command was not running.
    pub fn command_uncertain(
        &self,
        command_id: &str,
        reason: &str,
        at: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let Some(cmd) = cmd_in(&tx, command_id)? else {
            return Ok(false);
        };
        if cmd.state != CMD_RUNNING {
            return Ok(false);
        }
        let detail = serde_json::json!({ "uncertain": reason }).to_string();
        tx.execute(
            "UPDATE run_commands SET state = 'uncertain', finished_at = ?2, result_json = ?3
             WHERE command_id = ?1 AND state = 'running'",
            params![command_id, ts(at), detail],
        )?;
        let run = run_in(&tx, &cmd.run_id)?
            .ok_or_else(|| StoreError::Corrupt(format!("command {command_id} has no run")))?;
        if run.state == RUN_RUNNING {
            // Review P234-C4: with the run's evidence label, if it has one.
            let reason = crate::run_record::labelled_in(&tx, &run.run_id, reason)?;
            tx.execute(
                "UPDATE item_runs SET state = 'uncertain', detail = ?2 WHERE run_id = ?1",
                params![run.run_id, reason],
            )?;
        }
        quarantine(&tx, &run.batch_id, &run.item_id, reason)?;
        event(&tx, &run.batch_id, &run.item_id, "uncertain", reason, at)?;
        tx.commit()?;
        Ok(true)
    }

    /// Runs `f` inside one `BEGIN IMMEDIATE` transaction, with the host's
    /// latest enrolment revision, the trusted wrapper release and what the
    /// run gate needs: the run, its item as the click snapshot holds it,
    /// and the ledger command `command_id` names, if it is this run's (PLAN
    /// Task 28 Part A). As [`Store::with_latest_enrolment`]: every
    /// capability write and every ledger write takes the same lock, so none
    /// falls between the read and `f`. `f` must not use this store.
    ///
    /// For a signer that may sign an `act` or
    /// a `go` (reviews P228-C1, P229): when `f` returns a [`Signing`], the
    /// signed message of `command_id` is recorded with its expiry
    /// (`signed_acts`, `signed_gos`) and committed in the same
    /// transaction, before the frame can leave the desk; the caller must
    /// not use `R` unless this returns `Ok`. A second signing of either for
    /// one command, or a `go` with no signed `act`, is refused by the
    /// tables.
    pub fn with_run_gate_recording<R>(
        &self,
        host_id: &str,
        run_id: &str,
        command_id: &str,
        f: impl FnOnce(
            Option<&StoredEnrolment>,
            Option<&TrustedWrapper>,
            &RunGate,
        ) -> (R, Option<Signing>),
    ) -> Result<R, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let latest = latest_in(&tx, host_id)?;
        let trusted = trusted_in(&tx)?;
        let mut gate = RunGate {
            run: run_in(&tx, run_id)?,
            ..RunGate::default()
        };
        if let Some(run) = &gate.run {
            gate.item = crate::clicks::read_items(&tx, &run.batch_id)?
                .into_iter()
                .find(|i| i.item_id == run.item_id);
            gate.command = cmd_in(&tx, command_id)?.filter(|c| c.run_id == run.run_id);
            (gate.act_signed, gate.go_signed) = signings_in(&tx, command_id)?;
        }
        let (r, signing) = f(latest.as_ref(), trusted.as_ref(), &gate);
        let (table, at) = match signing {
            None => {
                tx.rollback()?;
                return Ok(r);
            }
            Some(Signing::Act(at)) => ("signed_acts", at),
            Some(Signing::Go(at)) => ("signed_gos", at),
        };
        tx.execute(
            &format!("INSERT INTO {table}(command_id, expires_at) VALUES (?1, ?2)"),
            params![command_id, ts(at)],
        )?;
        tx.commit()?;
        Ok(r)
    }
}
