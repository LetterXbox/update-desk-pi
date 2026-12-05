//! The desk's side of Pi's commands in an update run (DESIGN 14.5
//! *Commands*; PLAN Task 28 Part A).
//!
//! Every call goes through the run's ledger first ([`Store::admit_command_as`]):
//! it is admitted only inside the item's running run, for its host and
//! account, within the run's budget, not after a Stop, and while no other
//! command of the run runs. The ledger row, with Pi's tool-call id, is
//! committed before anything is sent; a repeated tool-call id is answered
//! from the ledger and never run again.
//!
//! - **Account commands** ([`host_command`]) run on systemd hosts as
//!   transient user units, `ud-cmd-<id>.service`, with `RuntimeMaxSec`,
//!   `KillMode=control-group` and `--collect`; their output and result go
//!   to files under the account's `~/.local/state/update-desk/cmd/<id>/`,
//!   the result written by the unit's `ExecStopPost`. Without systemd they
//!   start under `setsid`, and on every completion the desk checks that no
//!   process of the command's process group remains. The desk polls the
//!   unit or the session and the files, so a dropped connection loses
//!   nothing. A command is finished only when its result file exists and
//!   its unit (or session) is gone: a unit not loaded, or inactive or
//!   failed with an empty control group, as the wrapper decides for its own
//!   units (review P202-C3); a session with no process left in its group,
//!   counted only from a process listing that succeeded (P202-C4). Each
//!   poll reads the unit or the session before the files, so a result
//!   written as the command ended is seen (P202-C5).
//! - **Where it goes.** The desk derives the login it sends to from the
//!   host's card and the item's account ([`login_for`]), with the key id
//!   of the identity it offers ([`destination_of`], review P204-C2), and
//!   admission checks it against the click snapshot and the host's current
//!   record before anything is written or sent (review P202-C2). An
//!   explicit identity's private key file must be there too, and the SSH
//!   transport passes it so that `ssh` offers no other key (review
//!   P206-C2).
//! - **Root commands** ([`root_command`]) are wrapper verbs: the command id
//!   is the request id, the `act` is signed only through the run gate
//!   ([`ud_adapters::root::RunSigner`]), and the desk follows it with
//!   `status`, and `cancel` on a timeout or Stop.
//! - **Uncertainty comes first.** When the desk cannot establish that a
//!   command finished (a unit or session process remains after a stop,
//!   the result or output file is missing, a root request reads *running*
//!   past its deadline or reads *interrupted*, or the host stays out of
//!   reach), the command and its run become *uncertain* and the run's
//!   locks are quarantined ([`Store::command_uncertain`]). Nothing more is
//!   admitted for the item; no fix and no restore may start (Part B's
//!   state machine reads the run's state).
//! - **One bound** (review P204-C3). Establishing how a command ended has
//!   one absolute deadline: the grace after the command's deadline, or
//!   after the desk began to stop it or to establish that it is gone
//!   (a Stop's stored time, a terminal reading), whichever is earlier. The
//!   ledger keeps it (`recover_by`, only ever moved earlier), so a follower
//!   started again after a restart keeps it. The owner's Stop shortens the
//!   stored bound in its own transaction (review P206-C3).
//! - **One bounded call** (review P208; the coordinator's design). The
//!   follower reaches the host, signs and waits only through
//!   `bound::Recovery`, which holds the transport and the signer in
//!   fields no other code here can read. It starts at admission, before
//!   the launch or the `act`. Each call reads the stored bound and Stop
//!   again and starts only if the bound has not passed, is given only what
//!   is left of it, and is followed by the same reading and the clock
//!   before its answer is handed back: an answer that returns past the
//!   bound, early or terminal, complete or not, is never used to finish
//!   the command, which is then uncertain. Signing is a call of its own,
//!   so a send is given only what is left after signing.
//! - **The boundary** (review P210-C1). This file is the admission
//!   prologue: it validates the call, admits it, hands its dependencies to
//!   `Recovery::host` or `Recovery::root` and, as its last expression,
//!   passes the bound and the follower's context (`bound::Ctx`: the store,
//!   the clock, the redactor and three numbers) to the follower
//!   (`follow::host`, `follow::root`). The follower's functions never get
//!   `CommandDeps` or `RootDeps`, so they have no transport, signer or
//!   timer in scope; that is enforced by types. A test-only source audit
//!   (`audit`) checks the follower and `bound` against allowlists of
//!   imports, paths, macros and awaits, `bound`'s calls for a direct
//!   closure, and this prologue for each entry point's exact suffix: the
//!   statement that builds the `Recovery`, at most one failpoint, and the
//!   awaited follower call as the final expression (review P212).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use ud_adapters::root::{ActRequest, RequestId, RunSigner, Scope};
use ud_adapters::transport::{FixedEnv, Transport};
use ud_core::click::ClickItem;
use ud_core::clock::Clock;
use ud_core::enrolment::Destination;
use ud_core::hosts::{HostSpec, Transport as HostKind};
use ud_core::redact::Redactor;
use ud_root_proto::grammar::{exit_code_ok, exit_status_ok, service_result_ok};
use ud_root_proto::{Effect, Verb};
use ud_store::{
    CMD_FINISHED, CMD_RUNNING, CMD_UNCERTAIN, CommandAdmission, CommandCall, CommandKind,
    CommandRefusal, CommandRow, SendTo, Store, StoreError,
};

#[cfg(test)]
mod audit;
mod bound;
mod follow;

use bound::Recovery;
pub use bound::{BOUND_ACCEPTED, BOUND_CHECKED, BOUND_SLEPT};

/// How long one command may run (DESIGN 14.5 *Limits*, **designer's
/// call**). Account units carry it as `RuntimeMaxSec`; the wrapper's units
/// have the same deadline (14.4).
pub const COMMAND_LIMIT: Duration = Duration::from_secs(15 * 60);

/// The most of a command's output the desk keeps (14.5 *Limits*).
pub const COMMAND_OUTPUT_LIMIT: usize = crate::OUTPUT_LIMIT;

/// The longest command line Pi may pass (**designer's call**).
pub const MAX_COMMAND_BYTES: usize = 64 * 1024;

/// The run's time budget for commands, from its start (DESIGN 14.5
/// *Admission*, **designer's call**): DESIGN fixes the fix window (20
/// minutes, 14.5 step 5) but not the update step's, so the run starts with
/// one hour; Part B's state machine extends it for the fix attempts.
pub const RUN_BUDGET_MINUTES: i64 = 60;

/// Where an account command's files live, under the account's home.
pub const STATE_DIR: &str = ".local/state/update-desk/cmd";

/// What a launcher prints, before anything starts, when it refuses.
pub const NOT_STARTED: &str = "ud-cmd-not-started:";

/// The launcher on a systemd host (`sh -c LAUNCH_UNIT sh <id> <command>
/// <limit-secs>`). It refuses a home outside `[A-Za-z0-9/._-]`, so every
/// path it names is safe inside a unit setting; writes the command and the
/// `ExecStopPost` step into the command's directory, so systemd expands
/// nothing in Pi's text; and submits the unit with `--no-block`.
pub const LAUNCH_UNIT: &str = r#"set -u
cid=$1
case "$HOME" in ''|*[!A-Za-z0-9/._-]*) echo 'ud-cmd-not-started:home'; exit 97;; esac
base="$HOME/.local/state/update-desk/cmd"
d="$base/$cid"
umask 077
mkdir -p "$base" || { echo 'ud-cmd-not-started:state'; exit 97; }
mkdir "$d" || { echo 'ud-cmd-not-started:exists'; exit 97; }
printf '%s' "$2" > "$d/cmd" || { echo 'ud-cmd-not-started:write'; exit 97; }
printf '%s\n' '#!/bin/sh' 'd=$(dirname "$0")' 'printf "%s\n%s\n%s\n" "$SERVICE_RESULT" "$EXIT_CODE" "$EXIT_STATUS" > "$d/result.tmp" && mv -f "$d/result.tmp" "$d/result"' > "$d/post" || { echo 'ud-cmd-not-started:write'; exit 97; }
: > "$d/output" || { echo 'ud-cmd-not-started:write'; exit 97; }
XDG_RUNTIME_DIR=/run/user/$(id -u); export XDG_RUNTIME_DIR
exec systemd-run --user --no-block --collect --quiet --unit="ud-cmd-$cid" -p "RuntimeMaxSec=$3" -p UMask=0022 -p KillMode=control-group -p "WorkingDirectory=$HOME" -p StandardInput=null -p "StandardOutput=append:$d/output" -p "StandardError=append:$d/output" -p "ExecStopPost=/bin/sh $d/post" -- /bin/sh "$d/cmd""#;

/// The launcher without systemd (`sh -c LAUNCH_SESSION sh <id> <command>`):
/// the command runs under `setsid`, so it leads a new session and process
/// group whose id is written to `pid`; the session's shell writes the
/// result when the command exits. A host without `setsid(1)` refuses
/// before anything starts (an honest limit: macOS ships none).
pub const LAUNCH_SESSION: &str = r#"set -u
cid=$1
case "$HOME" in ''|*[!A-Za-z0-9/._-]*) echo 'ud-cmd-not-started:home'; exit 97;; esac
command -v setsid >/dev/null 2>&1 || { echo 'ud-cmd-not-started:setsid'; exit 97; }
base="$HOME/.local/state/update-desk/cmd"
d="$base/$cid"
umask 077
mkdir -p "$base" || { echo 'ud-cmd-not-started:state'; exit 97; }
mkdir "$d" || { echo 'ud-cmd-not-started:exists'; exit 97; }
printf '%s' "$2" > "$d/cmd" || { echo 'ud-cmd-not-started:write'; exit 97; }
: > "$d/output" || { echo 'ud-cmd-not-started:write'; exit 97; }
cd "$HOME" || { echo 'ud-cmd-not-started:home'; exit 97; }
setsid /bin/sh -c 'd=$1; /bin/sh "$d/cmd" >> "$d/output" 2>&1 < /dev/null; s=$?; if [ "$s" -eq 0 ]; then r=success; else r=exit-code; fi; printf "%s\nexited\n%s\n" "$r" "$s" > "$d/result.tmp" && mv -f "$d/result.tmp" "$d/result"' sh "$d" < /dev/null > /dev/null 2>&1 &
echo "$!" > "$d/pid"
echo started"#;

/// Where every poll starts (`sh -c POLL_UNIT sh <id>` or `POLL_SESSION`).
const POLL_HEAD: &str = r#"set -u
d="$HOME/.local/state/update-desk/cmd/$1"
"#;

/// A systemd host's unit, read first (review P202-C5): its load and active
/// states and its control group (P202-C3), and whether `systemctl` itself
/// answered (`unit=ok`).
const POLL_UNIT_STATE: &str = r#"XDG_RUNTIME_DIR=/run/user/$(id -u); export XDG_RUNTIME_DIR
if u=$(systemctl --user show "ud-cmd-$1.service" --property=LoadState,ActiveState,SubState,ControlGroup 2>/dev/null); then
  printf '%s\n' "$u"
  echo unit=ok
else
  echo unit=failed
fi
"#;

/// Without systemd, read first (review P202-C5): how many processes are
/// left in the command's process group. The listing's own exit status is
/// taken from the assignment, not through a pipeline, and every line must
/// be one process group id; a count is printed only from a listing that
/// succeeded and parsed, else `procs=bad` (review P202-C4).
const POLL_SESSION_STATE: &str = r#"if [ -f "$d/pid" ]; then
  p=$(cat "$d/pid")
  case "$p" in
    ''|*[!0-9]*) echo pid=bad;;
    *)
      echo "pid=$p"
      if l=$(ps -A -o pgid=); then
        if n=$(printf '%s\n' "$l" | awk -v g="$p" 'BEGIN { n = 0; c = 0; bad = 0 }
            /^[ \t]*$/ { next }
            { c++; if (NF != 1 || $1 !~ /^[0-9]+$/) bad = 1; else if ($1 + 0 == g + 0) n++ }
            END { if (bad || c == 0) exit 3; print n }'); then
          case "$n" in ''|*[!0-9]*) echo procs=bad;; *) echo "procs=$n";; esac
        else
          echo procs=bad
        fi
      else
        echo procs=bad
      fi;;
  esac
fi
"#;

/// The files, read after the unit or the session: the directory, the
/// output and the result file.
const POLL_FILES: &str = r#"if [ -d "$d" ]; then echo dir=yes; else echo dir=no; fi
if [ -f "$d/output" ]; then echo output=yes; else echo output=no; fi
if [ -f "$d/result" ]; then
  printf 'result_service=%s\n' "$(sed -n 1p "$d/result")"
  printf 'result_code=%s\n' "$(sed -n 2p "$d/result")"
  printf 'result_status=%s\n' "$(sed -n 3p "$d/result")"
fi
echo end=1"#;

/// A systemd host's poll: the unit, then the files.
pub fn poll_unit_script() -> String {
    [POLL_HEAD, POLL_UNIT_STATE, POLL_FILES].concat()
}

/// A host without systemd: the processes left in the command's process
/// group, then the files.
pub fn poll_session_script() -> String {
    [POLL_HEAD, POLL_SESSION_STATE, POLL_FILES].concat()
}

/// Stops a systemd command's unit (`sh -c STOP_UNIT sh <id>`).
pub const STOP_UNIT: &str = r#"XDG_RUNTIME_DIR=/run/user/$(id -u); export XDG_RUNTIME_DIR
systemctl --user stop "ud-cmd-$1.service"
echo end=1"#;

/// Stops a command's process group without systemd (`sh -c STOP_SESSION
/// sh <id>`): `TERM`, a second, then `KILL`.
pub const STOP_SESSION: &str = r#"p=$(cat "$HOME/.local/state/update-desk/cmd/$1/pid" 2>/dev/null)
case "$p" in ''|*[!0-9]*) echo end=1; exit 0;; esac
kill -s TERM -- "-$p" 2>/dev/null
sleep 1
kill -s KILL -- "-$p" 2>/dev/null
echo end=1"#;

/// Reads the first bytes of a command's output (`sh -c READ_OUTPUT sh <id>
/// <bytes>`).
pub const READ_OUTPUT: &str = r#"head -c "$2" "$HOME/.local/state/update-desk/cmd/$1/output""#;

fn sh(script: &str, args: &[&str]) -> Vec<String> {
    let mut v = vec![
        "sh".to_owned(),
        "-c".to_owned(),
        script.to_owned(),
        "sh".to_owned(),
    ];
    v.extend(args.iter().map(|a| (*a).to_owned()));
    v
}

/// The argv that launches command `id` (exact, for tests and review).
pub fn launch_argv(systemd: bool, id: &str, command: &str, limit: Duration) -> Vec<String> {
    if systemd {
        sh(
            LAUNCH_UNIT,
            &[id, command, &limit.as_secs().max(1).to_string()],
        )
    } else {
        sh(LAUNCH_SESSION, &[id, command])
    }
}

/// The argv that polls command `id`.
pub fn poll_argv(systemd: bool, id: &str) -> Vec<String> {
    let script = if systemd {
        poll_unit_script()
    } else {
        poll_session_script()
    };
    sh(&script, &[id])
}

/// The argv that stops command `id`.
pub fn stop_argv(systemd: bool, id: &str) -> Vec<String> {
    sh(if systemd { STOP_UNIT } else { STOP_SESSION }, &[id])
}

/// The argv that reads command `id`'s output.
pub fn output_argv(id: &str) -> Vec<String> {
    sh(READ_OUTPUT, &[id, &(COMMAND_OUTPUT_LIMIT + 1).to_string()])
}

/// What the desk depends on to run commands.
pub struct CommandDeps<'a> {
    pub store: &'a Store,
    /// For an SSH host, pinned by the caller to the snapshot's host key
    /// (14.1 item 6), as the capability probe is.
    pub transport: &'a dyn Transport,
    pub env: &'a FixedEnv,
    pub clock: &'a dyn Clock,
    /// Applied to every output the desk keeps (DESIGN 9.4): saved keys by
    /// their spans in all the desk read, before any cut (review P202-C8).
    pub redactor: Arc<Redactor>,
    /// Between polls.
    pub poll: Duration,
    /// Each transport call's own timeout.
    pub call_timeout: Duration,
    /// How long a command may run ([`COMMAND_LIMIT`]).
    pub limit: Duration,
    /// After a stop, the polls the desk waits for the unit or session to
    /// be gone before it calls the command uncertain.
    pub settle_polls: u32,
    /// Past the deadline, how long an unreachable host may stay so before
    /// the command is uncertain (**designer's call**). Every other branch
    /// the desk cannot resolve is bounded by it too, from the deadline or
    /// from when the desk began to stop the command, whichever is earlier,
    /// whether or not its stops reach the host (review P202-C6).
    pub unreachable_grace: Duration,
}

/// The run a command belongs to.
#[derive(Clone, Copy)]
pub struct RunTarget<'a> {
    pub run_id: &'a str,
    pub batch_id: &'a str,
    /// The item as its click snapshot holds it; admission refuses any
    /// other.
    pub item: &'a ClickItem,
    /// The host's card as the catalog holds it now, with its per-user
    /// logins (or the item account's own login to it). The desk derives
    /// the login it sends to from it ([`login_for`]); admission checks
    /// that login's host, address, port and account against the click
    /// snapshot and the host's current record before anything is written
    /// or sent (review P202-C2).
    pub host: &'a HostSpec,
    /// The host has systemd and the account a user manager (the capability
    /// record): transient user units; otherwise `setsid`.
    pub systemd: bool,
    /// The caller's window for this call (review P205-C2): admission
    /// refuses it at or after this time, in its transaction, and the
    /// command's deadline is never later, so the follower stops it there.
    /// `None`: the run's budget alone bounds it.
    pub not_after: Option<chrono::DateTime<chrono::Utc>>,
    /// The identity the run accepted for a per-user account's login
    /// (DESIGN 15.2.4). A command through that login needs one, and is
    /// held to it until its end ([`held_refusal`]).
    pub held: Option<Held<'a>>,
}

/// The identity a run accepted for a per-user account on its host: the
/// recorded machine id its control-side machine decision matched, and the
/// click's login key for the account.
#[derive(Debug, Clone, Copy)]
pub struct Held<'a> {
    pub host_id: &'a str,
    pub account: &'a str,
    pub machine: &'a str,
    pub login_key_id: &'a str,
}

/// How the desk's reason begins once the identity held for an account's
/// login no longer holds: the request it was about to make is not made.
pub const NEXT_REQUEST_WITHHELD: &str =
    "the desk withheld the next request through the account's login";

/// Why a command through a per-user account's login has no identity to be
/// held to.
pub const NOT_HELD: &str = "the run holds no machine identity it checked for the account";

/// Why nothing may be sent through the account's login of `held` now: the
/// host's current machine id (lost, or no longer current after a probe)
/// or its enrolled login key for the account is no longer the one held,
/// read together ([`Store::account_binding_now`]).
pub fn held_refusal(store: &Store, held: &Held<'_>) -> Result<Option<&'static str>, StoreError> {
    let (machine, key) = store.account_binding_now(held.host_id, held.account)?;
    Ok(if machine.as_deref() != Some(held.machine) {
        Some(crate::run::MACHINE_MOVED)
    } else if key.as_deref() != Some(held.login_key_id) {
        Some(crate::run::LOGIN_KEY_MOVED)
    } else {
        None
    })
}

/// Why nothing may be sent through `login` for `t` now: it is a per-user
/// account's login, not the card's own, and `t` holds no identity for it
/// or the one it holds no longer holds ([`held_refusal`]).
fn unheld(
    store: &Store,
    t: &RunTarget<'_>,
    login: &HostSpec,
) -> Result<Option<String>, StoreError> {
    if login.transport == t.host.transport {
        return Ok(None);
    }
    let why = match &t.held {
        None => Some(NOT_HELD),
        Some(h) => held_refusal(store, h)?,
    };
    Ok(why.map(|w| format!("nothing was sent through the account's login: {w}")))
}

/// The login on the host's card `card` that `account` runs as (review
/// P202-C2): a local host's card itself; an SSH card's own login when it
/// is `account`'s, else its per-user login for `account`. `None` when the
/// card has no login for `account`.
pub fn login_for(card: &HostSpec, account: &str) -> Option<HostSpec> {
    match &card.transport {
        HostKind::Local => Some(card.clone()),
        HostKind::Ssh { user, .. } if user == account => Some(HostSpec {
            accounts: Vec::new(),
            ..card.clone()
        }),
        HostKind::Ssh { .. } => card.login_as(account),
    }
}

/// Where a login sends ([`destination_of`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginTo {
    pub destination: Destination,
    /// Its SSH user; `None` for a local host.
    pub user: Option<String>,
    /// The key id of the identity it offers, as the capability probe
    /// derives it ([`ud_adapters::capability::login_key_id`]): `local`, the
    /// default SSH identity's id, or the fingerprint of the identity
    /// file's public key (review P204-C2).
    pub key_id: String,
}

impl LoginTo {
    /// What the store checks against the click snapshot, for host `host_id`.
    pub fn send_to<'a>(&'a self, host_id: &'a str) -> SendTo<'a> {
        SendTo {
            host_id,
            destination: &self.destination,
            login: self.user.as_deref(),
            login_key_id: &self.key_id,
        }
    }
}

/// Where `login` sends: its destination, its SSH user and the key id of
/// the identity it offers (review P204-C2). `Err` when that key id cannot
/// be derived (the identity's public key is missing or unreadable), when
/// an explicit identity's path is one the SSH transport would refuse to
/// pass (review P208's note: refused here, so no ledger row is written
/// for a call that could never be sent), or when its private key file is
/// not a regular file the desk can open (review P206-C2: the key id comes
/// from the public key beside it, so it alone does not show the key can
/// be offered; P208-C3: a FIFO in its place is refused without waiting);
/// the reason names no path. The SSH transport passes an explicit
/// identity so that `ssh` cannot fall back to a default one
/// (`ud_adapters::transport::ssh_argv`).
pub fn destination_of(login: &HostSpec) -> Result<LoginTo, String> {
    let user = match &login.transport {
        HostKind::Local => None,
        HostKind::Ssh { user, .. } => Some(user.clone()),
    };
    let key_id = ud_adapters::capability::login_key_id(login).map_err(|_| {
        "the login's identity key id cannot be derived (its public key is missing or \
         unreadable)"
            .to_owned()
    })?;
    // The reason names no path.
    ud_adapters::capability::login_identity_present(login)
        .map_err(|e| format!("the login's identity key cannot be offered: {e}"))?;
    Ok(LoginTo {
        destination: Destination::of(login),
        user,
        key_id,
    })
}

/// The login on host card `card` that clicked item `item` of batch
/// `batch_id` runs as ([`login_for`]), checked against the click snapshot
/// and the host's current record as admission checks it: destination,
/// account and identity key (reviews P202-C2, P204-C2). For the desk's own
/// reads outside the ledger (the installed version a verification reads).
/// The inner `Err` says why it may not be used.
pub fn checked_login(
    store: &Store,
    batch_id: &str,
    item: &ClickItem,
    card: &HostSpec,
) -> Result<Result<HostSpec, String>, StoreError> {
    Ok(
        checked_login_refusal(store, batch_id, item, card)?.map_err(|r| match r {
            LoginRefused::Login(why) => why,
            LoginRefused::Send(r) => r.to_string(),
        }),
    )
}

enum LoginRefused {
    Login(String),
    Send(CommandRefusal),
}

fn checked_login_refusal(
    store: &Store,
    batch_id: &str,
    item: &ClickItem,
    card: &HostSpec,
) -> Result<Result<HostSpec, LoginRefused>, StoreError> {
    let Some(login) = login_for(card, &item.account) else {
        return Ok(Err(LoginRefused::Login(
            "the host card has no login for the item's account".into(),
        )));
    };
    let to = match destination_of(&login) {
        Ok(to) => to,
        Err(why) => return Ok(Err(LoginRefused::Login(why))),
    };
    Ok(
        match store.check_send_to(batch_id, item, &to.send_to(&login.id))? {
            None => Ok(login),
            Some(why) => Err(LoginRefused::Send(why)),
        },
    )
}

/// The host's dedicated account, the desk's control account, in the
/// host's enrolment record at the click snapshot's revision (PLAN Task 28
/// Part B2d): the one account the record marks dedicated. `None` if the
/// record is not stored or names no such account (or more than one).
pub fn dedicated_account(store: &Store, item: &ClickItem) -> Result<Option<String>, StoreError> {
    let Some(rec) = store.host_enrolment_rev(&item.host_id, item.enrolment_rev)? else {
        return Ok(None);
    };
    let mut d = rec.enrolment.accounts.iter().filter(|a| a.dedicated);
    Ok(match (d.next(), d.next()) {
        (Some(a), None) => Some(a.name.clone()),
        _ => None,
    })
}

/// The control login (PLAN Task 28 Part B2d, **designer's call**): the
/// login on host card `card` of the host's dedicated account, the account
/// the root wrapper's sudo rule is for, checked against the host's record
/// at the snapshot's revision and its current one as admission checks it
/// ([`Store::check_control_send_to`]): the snapshot's destination and host
/// key, that account, dedicated, with that record's login key. With its
/// account's name. A user-level item's root read goes through it, since
/// the item's own account has no sudo. The inner `Err` says why not.
pub fn control_login(
    store: &Store,
    batch_id: &str,
    item: &ClickItem,
    card: &HostSpec,
) -> Result<Result<(HostSpec, String), String>, StoreError> {
    let Some(account) = dedicated_account(store, item)? else {
        return Ok(Err(
            "the host's record names no dedicated account to reach its root wrapper".into(),
        ));
    };
    let Some(login) = login_for(card, &account) else {
        return Ok(Err(
            "the host card has no login for the host's dedicated account".into(),
        ));
    };
    let to = match destination_of(&login) {
        Ok(to) => to,
        Err(why) => return Ok(Err(why)),
    };
    Ok(
        match store.check_control_send_to(batch_id, item, &account, &to.send_to(&login.id))? {
            None => Ok((login, account)),
            Some(why) => Err(why.to_string()),
        },
    )
}

/// The item's login on its host card, or why there is none.
fn login_of(t: &RunTarget<'_>) -> Result<HostSpec, CommandAnswer> {
    login_for(t.host, &t.item.account).ok_or_else(|| {
        CommandAnswer::Refused(CommandRefusal::OtherDestination(
            "the host card has no login for the item's account".into(),
        ))
    })
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// An account command's result, as the ledger records it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostResult {
    /// systemd's `SERVICE_RESULT` (`success`, `exit-code`, `timeout`,
    /// `signal`, ...); `exited` style on a host without systemd; `killed`
    /// when a stop ended a session before it wrote a result.
    pub service_result: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_status: Option<String>,
    /// Redacted, at most [`COMMAND_OUTPUT_LIMIT`] bytes of it.
    pub output: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub output_truncated: bool,
    /// Bytes before the cut of a truncated output that are not shown: the
    /// redactor's holdback, where a saved key crossing the cut would start
    /// (review P202-C8).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub output_withheld_bytes: usize,
    /// Why the desk stopped it: `timeout` or `stop`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped: Option<String>,
    /// Without systemd: processes of the command's group were still running
    /// after it exited, and the desk stopped them (`stopped`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    /// The launcher refused before anything started, and why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_started: Option<String>,
}

impl HostResult {
    /// Whether the command exited with status 0, not stopped.
    pub fn succeeded(&self) -> bool {
        self.service_result == "success" && self.stopped.is_none() && self.not_started.is_none()
    }
}

/// A root command's result, as the ledger records it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootResult {
    /// `ended`, `stopped_after_start`, `cancelled_before_start`,
    /// `refused` (by the wrapper, before it claimed the id) or `not_signed`
    /// (by the desk; nothing was sent).
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<ud_root_proto::ResultRecord>,
    /// The verb's own report, where it writes one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Box<ud_root_proto::Outcome>>,
    /// Why it was refused or not signed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Redacted, as the request's output log shows it: at most
    /// [`COMMAND_OUTPUT_LIMIT`] bytes received, all of them read before the
    /// result was recorded (review P202-C7).
    pub output: String,
    /// The output file held more than [`COMMAND_OUTPUT_LIMIT`]; the desk
    /// received the first part.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub output_truncated: bool,
    /// Received but not shown: the redactor's held-back tail and an
    /// incomplete character at the end (DESIGN 14.4 §2 *Output*).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub output_withheld_bytes: usize,
    /// The output file's size as the wrapper last reported it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_bytes: Option<u64>,
    /// Why the desk sent `cancel`: `timeout`, `stop`, or
    /// `cancelled_on_unknown` (a `status` read *unknown*, so only
    /// `cancel` could tell whether it ran).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped: Option<String>,
}

/// A finished command's result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CommandResult {
    Host(HostResult),
    Root(RootResult),
}

/// What the desk answers a call with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandAnswer {
    /// The command finished; its result is in the ledger. A repeated
    /// tool-call id gets this again, from the ledger.
    Finished {
        command_id: String,
        result: Box<CommandResult>,
    },
    /// A repeated tool-call id whose command is still being followed.
    StillRunning { command_id: String },
    /// The desk could not establish that the command finished: the item is
    /// uncertain and its locks quarantined.
    Uncertain { command_id: String, reason: String },
    /// Not admitted; nothing was written or sent.
    Refused(CommandRefusal),
    /// The call itself is malformed; nothing was written or sent.
    Invalid(String),
}

impl From<&CommandRow> for CommandAnswer {
    fn from(c: &CommandRow) -> Self {
        let id = c.command_id.clone();
        match c.state.as_str() {
            CMD_FINISHED => match c
                .result_json
                .as_deref()
                .and_then(|j| serde_json::from_str::<CommandResult>(j).ok())
            {
                Some(result) => CommandAnswer::Finished {
                    command_id: id,
                    result: Box::new(result),
                },
                None => CommandAnswer::Uncertain {
                    command_id: id,
                    reason: "the recorded result does not parse".into(),
                },
            },
            CMD_UNCERTAIN => CommandAnswer::Uncertain {
                command_id: id,
                reason: c
                    .result_json
                    .as_deref()
                    .and_then(|j| serde_json::from_str::<serde_json::Value>(j).ok())
                    .and_then(|v| {
                        v.get("uncertain")
                            .and_then(|s| s.as_str())
                            .map(str::to_owned)
                    })
                    .unwrap_or_default(),
            },
            _ => CommandAnswer::StillRunning { command_id: id },
        }
    }
}

fn admit(
    d: &CommandDeps<'_>,
    t: &RunTarget<'_>,
    login: &HostSpec,
    tool_call_id: &str,
    kind: CommandKind,
    request_json: &str,
    command_id: &str,
) -> Result<Result<chrono::DateTime<chrono::Utc>, CommandAnswer>, StoreError> {
    admit_as(
        d,
        t,
        login,
        tool_call_id,
        kind,
        request_json,
        command_id,
        None,
    )
}

/// [`admit`], as the host's dedicated account `control` when given (PLAN
/// Task 28 Part B2d).
#[allow(clippy::too_many_arguments)]
fn admit_as(
    d: &CommandDeps<'_>,
    t: &RunTarget<'_>,
    login: &HostSpec,
    tool_call_id: &str,
    kind: CommandKind,
    request_json: &str,
    command_id: &str,
    control: Option<&str>,
) -> Result<Result<chrono::DateTime<chrono::Utc>, CommandAnswer>, StoreError> {
    // What the transport noted since the last command. A run that is no
    // longer running cannot take it (its record is closed) and is refused
    // below in any case.
    let user = match &login.transport {
        HostKind::Ssh { user, .. } => Some(user.as_str()),
        HostKind::Local => None,
    };
    if let Some(user) = user {
        let _ = crate::transport_events::record(
            d.store,
            d.transport,
            t.run_id,
            Some(user),
            d.clock.now_utc(),
        );
    }
    // The login's destination, account and identity key, compared with the
    // snapshot inside admission's transaction (reviews P202-C2, P204-C2).
    let to = match destination_of(login) {
        Ok(to) => to,
        Err(why) => {
            return Ok(Err(CommandAnswer::Refused(
                CommandRefusal::OtherDestination(why),
            )));
        }
    };
    let call = CommandCall {
        run_id: t.run_id,
        batch_id: t.batch_id,
        item: t.item,
        send_to: to.send_to(&login.id),
        tool_call_id,
        kind,
        request_json,
        limit: chrono::Duration::from_std(d.limit).unwrap_or(chrono::Duration::minutes(15)),
        not_after: t.not_after,
    };
    Ok(
        match d
            .store
            .admit_command_as(&call, command_id, d.clock, control)?
        {
            CommandAdmission::Admitted { deadline_at, .. } => Ok(deadline_at),
            CommandAdmission::Repeated(row) => Err(CommandAnswer::from(&row)),
            CommandAdmission::Refused(r) => Err(CommandAnswer::Refused(r)),
        },
    )
}

/// One poll's reading of an account command ([`read_poll`]).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Reading {
    pub dir: bool,
    pub output: bool,
    pub result: Option<(String, Option<String>, Option<String>)>,
    /// The result file exists but does not hold systemd's grammar.
    pub bad_result: bool,
    /// systemd: `Some(true)` when the unit is gone (not loaded, or
    /// inactive or failed with an empty control group: review P202-C3),
    /// `Some(false)` when it is not, `None` when `systemctl` did not answer
    /// all of it.
    pub gone: Option<bool>,
    /// Without systemd: processes left in the command's group; `None`
    /// before the pid is written, or when the process listing failed or
    /// did not parse (review P202-C4).
    pub procs: Option<u64>,
}

/// Reads one poll's output (exact, for tests and review): `None` when the
/// poll did not run to its end.
pub fn read_poll(out: &str, systemd: bool) -> Option<Reading> {
    let kv: BTreeMap<&str, &str> = out.lines().filter_map(|l| l.split_once('=')).collect();
    if kv.get("end") != Some(&"1") {
        return None;
    }
    let mut r = Reading {
        dir: kv.get("dir") == Some(&"yes"),
        output: kv.get("output") == Some(&"yes"),
        ..Reading::default()
    };
    if let Some(service) = kv.get("result_service") {
        let some = |s: Option<&&str>| s.filter(|v| !v.is_empty()).map(|v| (*v).to_owned());
        let code = some(kv.get("result_code"));
        let status = some(kv.get("result_status"));
        if service_result_ok(service)
            && code.as_deref().is_none_or(exit_code_ok)
            && status.as_deref().is_none_or(exit_status_ok)
        {
            r.result = Some(((*service).to_owned(), code, status));
        } else {
            r.bad_result = true;
        }
    }
    if systemd {
        let load = kv.get("LoadState").copied();
        let active = kv.get("ActiveState").copied();
        let cgroup = kv.get("ControlGroup").copied();
        r.gone = if kv.get("unit") != Some(&"ok") {
            // `systemctl` did not answer: nothing is concluded.
            None
        } else {
            // As the wrapper decides for its own units (`ud-root`'s
            // `Unit::gone`), with any load state but these two not
            // concluded.
            match (load, active, cgroup) {
                (Some("not-found"), _, _) => Some(true),
                (Some("loaded"), Some("inactive" | "failed"), Some("")) => Some(true),
                (Some("loaded"), Some(_), Some(_)) => Some(false),
                _ => None,
            }
        };
    } else if kv.get("procs") != Some(&"bad") {
        r.procs = kv.get("procs").and_then(|p| p.parse().ok());
    }
    Some(r)
}

/// Runs one account command for Pi (`ud_host_run`; DESIGN 14.5
/// *Commands*). The ledger row is committed before the launcher is sent.
/// The command's bound starts at admission, so the launch, and an early
/// *not started* answer, are bounded calls too (review P208-C1).
pub async fn host_command(
    d: &CommandDeps<'_>,
    t: &RunTarget<'_>,
    tool_call_id: &str,
    command: &str,
) -> Result<CommandAnswer, StoreError> {
    if command.trim().is_empty() || command.len() > MAX_COMMAND_BYTES || command.contains('\0') {
        return Ok(CommandAnswer::Invalid(format!(
            "a command is 1 to {MAX_COMMAND_BYTES} bytes, without NUL"
        )));
    }
    let login = match checked_login_refusal(d.store, t.batch_id, t.item, t.host)? {
        Ok(l) => l,
        Err(LoginRefused::Login(why)) => {
            return Ok(CommandAnswer::Refused(CommandRefusal::OtherDestination(
                why,
            )));
        }
        Err(LoginRefused::Send(why)) => return Ok(CommandAnswer::Refused(why)),
    };
    if let Some(why) = unheld(d.store, t, &login)? {
        return Ok(CommandAnswer::Refused(CommandRefusal::OtherDestination(
            why,
        )));
    }
    let id = RequestId::random()
        .map_err(|_| StoreError::Invalid("no random command id could be made".into()))?;
    let id = id.as_str();
    let request = serde_json::json!({ "command": command }).to_string();
    let deadline = match admit(d, t, &login, tool_call_id, CommandKind::Host, &request, id)? {
        Ok(deadline) => deadline,
        Err(answer) => return Ok(answer),
    };
    let launch = Some(command);
    ud_store::faults::failpoint("command.after_admit");
    // The boundary (review P210-C1): the dependencies go into the bound
    // and the follower's context, and only those reach the follower.
    let (rec, cx) = Recovery::host(d, t.run_id, id, deadline, t.held)?;
    follow::host(rec, &cx, t.systemd, &login, id, deadline, launch).await
}

/// Why `row` cannot be followed again for run target `t` as a command of
/// `kind`, as the answer to give; `None` when it can: it is this run's,
/// of that kind, and still *running* in the ledger.
fn not_followable(t: &RunTarget<'_>, row: &CommandRow, kind: CommandKind) -> Option<CommandAnswer> {
    if row.run_id != t.run_id || row.kind != kind {
        return Some(CommandAnswer::Invalid(
            "the command is not this run's, or not of this kind".into(),
        ));
    }
    (row.state != CMD_RUNNING).then(|| CommandAnswer::from(row))
}

/// A running command the desk cannot follow again (PLAN Task 28 Part C2):
/// uncertain at once, its run's lock quarantined (it already is, after
/// recovery), so the ledger never keeps a command *running* that nothing
/// watches.
fn not_followed_again(
    d: &CommandDeps<'_>,
    row: &CommandRow,
    why: &str,
) -> Result<CommandAnswer, StoreError> {
    let reason = format!("the desk restarted and could not follow the command again: {why}");
    d.store
        .command_uncertain(&row.command_id, &reason, d.clock.now_utc())?;
    Ok(CommandAnswer::Uncertain {
        command_id: row.command_id.clone(),
        reason,
    })
}

/// Follows again an account command the ledger holds *running* whose
/// follower a desk restart ended (PLAN Task 28 Part C2): nothing is
/// launched again; it is polled from where the host is, stopped at its
/// deadline or on the owner's Stop, and finished or made uncertain within
/// its one bound, which starts from the ledger's `recover_by`
/// (`Recovery::host` reads it), so a restart never extends it. Sent only
/// to the login checked against the click snapshot ([`checked_login`]),
/// and through a per-user account's login only while the identity `t`
/// holds for it holds ([`held_refusal`]); otherwise the command is made
/// uncertain, nothing sent.
pub async fn host_command_again(
    d: &CommandDeps<'_>,
    t: &RunTarget<'_>,
    row: &CommandRow,
) -> Result<CommandAnswer, StoreError> {
    if let Some(answer) = not_followable(t, row, CommandKind::Host) {
        return Ok(answer);
    }
    let login = match checked_login(d.store, t.batch_id, t.item, t.host)? {
        Ok(login) => login,
        Err(why) => return not_followed_again(d, row, &why),
    };
    if let Some(why) = unheld(d.store, t, &login)? {
        return not_followed_again(d, row, &why);
    }
    let id = row.command_id.as_str();
    let deadline = row.deadline_at;
    let resume: Option<&str> = None;
    let (rec, cx) = Recovery::host(d, t.run_id, id, deadline, t.held)?;
    follow::host(rec, &cx, t.systemd, &login, id, deadline, resume).await
}

/// What is left now of the bound on establishing how running account
/// command `row` ended, as its follower reads it before its first call
/// (the ledger's `recover_by`, the command's deadline and grace, the run's
/// Stop): `None` once it has passed.
pub fn recovery_left(
    d: &CommandDeps<'_>,
    row: &CommandRow,
) -> Result<Option<Duration>, StoreError> {
    bound::left_now(d, &row.run_id, &row.command_id, row.deadline_at)
}

/// What a root command needs beyond [`CommandDeps`].
pub struct RootDeps<'a> {
    /// Signs only through the run gate (the application's `AppState`).
    pub signer: &'a dyn RunSigner,
}

/// Sends one wrapper verb for Pi (`ud_root`; DESIGN 14.5 *Commands*,
/// 14.4). `scope` must be the item's run scope (its card's sections, the
/// host's capability record, the run's covered set); the verb is checked
/// against it when signed. The command id is the request id, and the
/// ledger row is committed before anything is signed or sent. The
/// command's bound starts at admission, so signing the `act` and its
/// answer, a refusal included, are bounded calls too (review P208-C1).
#[allow(clippy::too_many_arguments)]
pub async fn root_command(
    d: &CommandDeps<'_>,
    rd: &RootDeps<'_>,
    t: &RunTarget<'_>,
    scope: &Scope<'_>,
    tool_call_id: &str,
    verb: Verb,
    effect_set: Option<Vec<Effect>>,
    vector: Option<ud_root_proto::message::Vector>,
) -> Result<CommandAnswer, StoreError> {
    match scope.context {
        ud_adapters::root::Context::Run { run_id, item }
            if run_id == t.run_id && item == t.item => {}
        _ => {
            return Ok(CommandAnswer::Invalid(
                "the scope is not this item's run".into(),
            ));
        }
    }
    let login = match login_of(t) {
        Ok(l) => l,
        Err(answer) => return Ok(answer),
    };
    let id = RequestId::random()
        .map_err(|_| StoreError::Invalid("no random request id could be made".into()))?;
    // PLAN Task 33 Batch 1 (DESIGN 15.2.2): an `apt-upgrade` carries the
    // origins the click froze, so the wrapper compares them inside the
    // call; the desk attaches them from the snapshot, never the driver.
    let origins = match verb {
        Verb::AptUpgrade(_) | Verb::AptUpgradeSystem(_) => ud_adapters::root::frozen_origins(scope),
        _ => None,
    };
    let req = ActRequest {
        id: id.clone(),
        verb,
        effect_set,
        approval_id: None,
        origins,
        vector,
    };
    let request = ud_adapters::root::ledger_request(&req);
    let deadline = match admit(
        d,
        t,
        &login,
        tool_call_id,
        CommandKind::Root,
        &request,
        id.as_str(),
    )? {
        Ok(deadline) => deadline,
        Err(answer) => return Ok(answer),
    };
    let act = Some(&req);
    ud_store::faults::failpoint("command.after_admit");
    // One bound on establishing how it ended (review P204-C3), from
    // admission (review P208-C1); the boundary (review P210-C1).
    let (rec, cx) = Recovery::root(d, rd, t.run_id, id.as_str(), deadline)?;
    follow::root(rec, &cx, &login, scope, &req.id, act, deadline).await
}

/// The wrapper's reads a user-level item's run sends through the control
/// login ([`root_read_command`]): its paths and version file, and the
/// host's facts, a unit's journal and a process's status for its capture.
/// They change nothing on the host.
pub fn control_read(verb: &Verb) -> bool {
    matches!(
        verb,
        Verb::PathRead(_)
            | Verb::FileRead(_)
            | Verb::HostFacts
            | Verb::JournalRead { .. }
            | Verb::ProcRead(_)
    )
}

/// A root **read** for a user-level item ([`control_read`]: its paths, its
/// version reader's file, and its capture's host facts, journal and
/// process status), sent through the host's dedicated account's login
/// ([`control_login`]), not the item's: the item's own account has no
/// sudo. Admitted to the item's own run's ledger as any root command
/// ([`Store::admit_command_as`], the row naming the dedicated account),
/// signed under the run gate and
/// followed to its sealed end as [`root_command`] follows one. Any other
/// verb is refused here (**designer's call**: only these reads travel
/// through the control login on behalf of a user-level item).
///
/// **The lock rule** (**designer's call**): the read runs under the
/// user-level item's own host-and-account lock, which its run holds; it
/// neither takes nor waits for the dedicated account's lock, which a
/// system item of the same host may hold meanwhile. The read changes
/// nothing on the host (its unit reads files and the mount table, and
/// writes only its own request's files), so it cannot interleave with
/// that item's changes in any way the lock exists to prevent; and it is
/// bounded as every command is (its limit from admission, its recovery
/// bound), so it can never wait for that lock, or anything else, without
/// end.
pub async fn root_read_command(
    d: &CommandDeps<'_>,
    rd: &RootDeps<'_>,
    t: &RunTarget<'_>,
    scope: &Scope<'_>,
    tool_call_id: &str,
    verb: Verb,
) -> Result<CommandAnswer, StoreError> {
    match scope.context {
        ud_adapters::root::Context::Run { run_id, item }
            if run_id == t.run_id && item == t.item => {}
        _ => {
            return Ok(CommandAnswer::Invalid(
                "the scope is not this item's run".into(),
            ));
        }
    }
    if !control_read(&verb) {
        return Ok(CommandAnswer::Invalid(
            "only a root read goes through the host's dedicated account".into(),
        ));
    }
    let (login, account) = match control_login(d.store, t.batch_id, t.item, t.host)? {
        Ok(l) => l,
        Err(why) => {
            return Ok(CommandAnswer::Refused(CommandRefusal::OtherDestination(
                why,
            )));
        }
    };
    let id = RequestId::random()
        .map_err(|_| StoreError::Invalid("no random request id could be made".into()))?;
    let req = ActRequest {
        id: id.clone(),
        verb,
        effect_set: None,
        approval_id: None,
        origins: None,
        vector: None,
    };
    let request = ud_adapters::root::ledger_request(&req);
    let deadline = match admit_as(
        d,
        t,
        &login,
        tool_call_id,
        CommandKind::Root,
        &request,
        id.as_str(),
        Some(&account),
    )? {
        Ok(deadline) => deadline,
        Err(answer) => return Ok(answer),
    };
    let act = Some(&req);
    let (rec, cx) = Recovery::root(d, rd, t.run_id, id.as_str(), deadline)?;
    follow::root(rec, &cx, &login, scope, &req.id, act, deadline).await
}

/// The login a root command of the ledger went through (PLAN Task 28
/// Part B2d): the item's own ([`checked_login`]) when the row names the
/// item's account, else the control login, whose account the row must
/// name ([`control_login`]).
pub fn login_of_row(
    store: &Store,
    batch_id: &str,
    item: &ClickItem,
    card: &HostSpec,
    row_account: &str,
) -> Result<Result<HostSpec, String>, StoreError> {
    if row_account == item.account {
        return checked_login(store, batch_id, item, card);
    }
    Ok(match control_login(store, batch_id, item, card)? {
        Ok((login, account)) if account == row_account => Ok(login),
        Ok(_) => Err("the command's account is not the host's dedicated account".into()),
        Err(why) => Err(why),
    })
}

/// Follows again a root command the ledger holds *running* whose follower
/// a desk restart ended (PLAN Task 28 Part C2): nothing is signed or sent
/// again but its `status`, and `cancel` at its deadline or on the owner's
/// Stop (the run gate signs both for a running or uncertain run), within
/// its one bound from the ledger's `recover_by`. `scope` must be the
/// item's run scope, as for [`root_command`]. Sent only to the login
/// checked against the click snapshot; one that no longer matches makes
/// the command uncertain, nothing sent.
pub async fn root_command_again(
    d: &CommandDeps<'_>,
    rd: &RootDeps<'_>,
    t: &RunTarget<'_>,
    scope: &Scope<'_>,
    row: &CommandRow,
) -> Result<CommandAnswer, StoreError> {
    match scope.context {
        ud_adapters::root::Context::Run { run_id, item }
            if run_id == t.run_id && item == t.item => {}
        _ => {
            return Ok(CommandAnswer::Invalid(
                "the scope is not this item's run".into(),
            ));
        }
    }
    if let Some(answer) = not_followable(t, row, CommandKind::Root) {
        return Ok(answer);
    }
    let Some(id) = RequestId::parse(&row.command_id) else {
        return not_followed_again(d, row, "its command id is not a request id");
    };
    // PLAN Task 28 Part B2d: a root read went through the control login.
    let login = match login_of_row(d.store, t.batch_id, t.item, t.host, &row.account)? {
        Ok(login) => login,
        Err(why) => return not_followed_again(d, row, &why),
    };
    let deadline = row.deadline_at;
    let act: Option<&ActRequest> = None;
    let (rec, cx) = Recovery::root(d, rd, t.run_id, id.as_str(), deadline)?;
    follow::root(rec, &cx, &login, scope, &id, act, deadline).await
}
