//! `ud-root`, the root wrapper (DESIGN 14.4 §2).
//!
//! The sudo rule lets the host's `update-desk` account run
//! [`ud_root_proto::WRAPPER_PATH`] with **no arguments**. Run that way, the
//! wrapper reads one signed message from standard input (`act`, `go`,
//! `status` or `cancel`) and writes one [`ud_root_proto::Answer`] line, sealed
//! under the message's reply key ([`ud_root_proto::seal`], review
//! P226-C1): refusals included, once the message is authenticated; only a
//! refusal before that (its size, frame or HMAC, an unusable key) is
//! written unsealed, and the desk reads nothing of it. Before a
//! request file is touched it checks, in order: the size cap, the key
//! file's ownership and mode, the HMAC over the raw bytes, the parse with
//! unknown fields refused, the canonical encoding, every grammar, the host
//! id, the clock, the verb and its arguments, and every fixed executable
//! and directory it will use. A refused message claims nothing.
//!
//! **No root action starts on a single frame** (PLAN Task 28 review P229).
//! An `act` claims its id and answers *claimed* with a fresh claim nonce;
//! it starts nothing. A second signed message, `go`, naming the id and
//! that nonce, starts the unit, and only from *claimed*, under the
//! request's lock. A claim no `go` reaches stays inert; `cancel` makes it
//! *cancelled before start*, which any later `go` reports.
//!
//! The only other invocations are `record-result <id>`, which systemd
//! runs as the unit's `ExecStopPost`, `apt-step <id>`, the apt verbs'
//! command inside their unit ([`step`], PLAN Task 27 Part C2a; also the
//! apt `backup` and `restore`, Part D1, and their path kind and
//! `discard-replaced`, Part D2a), and `apt-verify <id>`, the hook
//! apt runs before dpkg in the package step of the installing verbs
//! ([`verify`], review P158). The sudo rule cannot reach any
//! of them (it allows no arguments), and each refuses to run anywhere but
//! inside the request's own unit (its control group), so no account can
//! forge a result, start a step or pass a transaction.
//!
//! **Environment.** The wrapper reads nothing from the environment it
//! inherits, except `SERVICE_RESULT`, `EXIT_CODE` and `EXIT_STATUS` in
//! `record-result` (and, in a `test-hooks` build only, its hook
//! variables). Every program it runs gets an empty environment plus a
//! fixed `PATH` and `LC_ALL` ([`systemd`]); so does the action, inside its
//! unit, through `/usr/bin/env -i`, since systemd starts it with the
//! manager's environment, not `systemd-run`'s. (Clearing its own
//! environment would need `unsafe` in Rust 2024; `sudo`'s `env_reset`
//! already scrubs it.)
//!
//! **No capability needed.** Everything here works for a uid 0 without
//! capabilities that owns the files, which is how the root-ns tests run
//! it.

use std::ffi::OsString;
use std::io::{Read, Seek, Write};
use std::time::{SystemTime, UNIX_EPOCH};

use ud_root_proto::grammar::{host_id_ok, request_id_ok};
use ud_root_proto::message::{KeyBytes, parse_key_file};
use ud_root_proto::{
    Answer, HOST_ID_PATH, KEY_PATH, Kind, MAX_MESSAGE_BYTES, MAX_OUTPUT_BYTES, Message, Output,
    PROBE_ITEM_ID, REQUESTS_DIR, Refusal, Refused, Reply, ReplyKey, ResultRecord, Sealed, State,
    WRAPPER_PATH, WrapperId,
};

mod accounts;
mod apt;
mod backup;
mod budget;
mod checks;
mod compose_inputs;
mod docker;
mod frontend;
#[cfg(feature = "test-hooks")]
mod hooks;
mod hostfacts;
mod interest;
mod journal;
mod lz4;
mod npm;
mod origin;
mod paths;
mod proc;
mod program;
#[cfg(test)]
mod real_dpkg;
mod rootread;
pub mod separation;
mod service;
mod snapshot;
mod state;
mod step;
mod store;
mod systemd;
pub mod units;
mod unpack;
mod verbs;
mod verify;

use checks::Want;
use state::{Lock, Phase, Record, Stored};

/// A refusal and the fixed path it is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Fail {
    code: Refusal,
    detail: Option<String>,
}

impl Fail {
    pub(crate) fn new(code: Refusal) -> Fail {
        Fail { code, detail: None }
    }

    pub(crate) fn at(code: Refusal, path: &str) -> Fail {
        Fail {
            code,
            detail: Some(path.to_owned()),
        }
    }
}

impl From<Refusal> for Fail {
    fn from(code: Refusal) -> Fail {
        Fail::new(code)
    }
}

/// Present only in a build with the test hooks, so an artifact can be
/// checked for them before it is shipped: Part E's bundle step refuses a
/// wrapper whose bytes contain it (review P145-C6). Answers say
/// `test_hooks` as well.
#[cfg(feature = "test-hooks")]
#[used]
static TEST_HOOKS_MARK: [u8; 24] = *b"UD-ROOT-TEST-HOOKS-BUILT";

/// `/proc/self/cgroup`, read by `record-result`.
const PROC_SELF_CGROUP: &str = "/proc/self/cgroup";

/// Runs the wrapper with `args` (`argv[0]` first) and returns the exit
/// status: 0 with a reply, 2 with a refusal.
///
/// `record-result` runs as the unit's `ExecStopPost`, whose output systemd
/// appends to the action's output file, so it writes **nothing**, not even
/// a panic message: its exit status alone says what happened
/// ([`silent_status`]), and systemd logs it (review P146-C2).
pub fn run(args: Vec<OsString>) -> i32 {
    // Review P330-3: the request's clock starts with its process.
    let _ = budget::started();
    if args.len() == 3 && args[1] == "record-result" {
        std::panic::set_hook(Box::new(|_| {}));
        return match record_result(&args[2]) {
            Ok(_) => 0,
            Err(f) => silent_status(f.code),
        };
    }
    // Its output is the unit's output file, which the desk reads as the
    // log: progress lines and apt's own output, no answer.
    if args.len() == 3 && args[1] == step::STEP_ARG {
        return match step::run(&args[2]) {
            Ok(status) => status,
            Err(f) => silent_status(f.code),
        };
    }
    // apt's `DPkg::Pre-Install-Pkgs` hook inside `apt-upgrade`'s unit
    // (review P158-C1); its output joins apt's in the unit's output file.
    if args.len() == 3 && args[1] == verify::VERIFY_ARG {
        return match verify::run(&args[2]) {
            Ok(status) => status,
            Err(f) => silent_status(f.code),
        };
    }
    // Review P328: apt's `DPkg::Post-Invoke` checkpoint inside the same
    // unit, after its last dpkg call, under its lock.
    if args.len() == 3 && args[1] == snapshot::SNAPSHOT_ARG {
        return match snapshot::run(&args[2]) {
            Ok(status) => status,
            Err(f) => silent_status(f.code),
        };
    }
    let (answer, with_hash, bound) = match args.len() {
        1 => serve(),
        _ => (Err(Fail::new(Refusal::BadInvocation)), false, None),
    };
    // The accounts check answers the capability probe's `status` alone
    // (PLAN Task 28b Part 1), once the message is authenticated and
    // admitted.
    let accounts = match &bound {
        Some(b) if b.kind == Kind::Status && b.item_id == PROBE_ITEM_ID && answer.is_ok() => {
            Some(accounts::check())
        }
        _ => None,
    };
    let refused = answer.is_err();
    let answer = Answer {
        wrapper: WrapperId {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            sha256: if with_hash { own_sha256() } else { None },
        },
        test_hooks: cfg!(feature = "test-hooks"),
        reply: answer.as_ref().ok().cloned(),
        refused: answer.err().map(|f| Refused {
            code: f.code,
            detail: f.detail,
        }),
        accounts,
        separation: None,
    };
    // Sealed for the message it answers (review P226-C1); a refusal
    // before the message was authenticated cannot be, and the desk reads
    // nothing of an unsealed line.
    let mut line = match bound {
        Some(b) => ud_root_proto::seal::seal(
            &Sealed {
                kind: b.kind,
                request_id: b.request_id,
                host_id: b.host_id,
                run_id: b.run_id,
                item_id: b.item_id,
                answer,
            },
            &b.key,
        )
        .unwrap_or_default(),
        None => serde_json::to_vec(&answer).unwrap_or_default(),
    };
    line.push(b'\n');
    let _ = std::io::stdout().lock().write_all(&line);
    if refused { 2 } else { 0 }
}

/// The message an answer is sealed for: its kind and ids, and its reply
/// key (review P226-C1).
struct Bound {
    kind: Kind,
    request_id: String,
    host_id: String,
    run_id: String,
    item_id: String,
    key: ReplyKey,
}

/// `record-result`'s exit status for a refusal; 0 is success.
pub fn silent_status(code: Refusal) -> i32 {
    match code {
        Refusal::BadRequestId => 3,
        Refusal::NotInUnit => 4,
        Refusal::BadResult => 5,
        Refusal::InsecurePath => 6,
        Refusal::NoSuchRequest => 7,
        Refusal::BadState => 8,
        _ => 9,
    }
}

/// The SHA-256 of the file at the wrapper's fixed path.
fn own_sha256() -> Option<String> {
    use sha2::{Digest, Sha256};
    let mut f = std::fs::File::open(WRAPPER_PATH).ok()?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Some(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// One message from standard input; the flag says whether the answer
/// carries the wrapper's hash (`status` only), and the message, once
/// authenticated, is what the answer is sealed for.
fn serve() -> (Result<Reply, Fail>, bool, Option<Bound>) {
    let (msg, bound) = match read_stdin().and_then(|input| authenticate(&input)) {
        Ok(m) => m,
        Err(f) => return (Err(f), false, None),
    };
    if let Err(f) = admit(&msg) {
        return (Err(f), false, Some(bound));
    }
    let (reply, with_hash) = match msg.kind {
        Kind::Act => (act(&msg), false),
        Kind::Go => (go(&msg), false),
        Kind::Status => (status(&msg), true),
        Kind::Cancel => (cancel(&msg), false),
    };
    (reply, with_hash, Some(bound))
}

fn read_stdin() -> Result<Vec<u8>, Fail> {
    let mut input = Vec::new();
    std::io::stdin()
        .lock()
        .take(MAX_MESSAGE_BYTES as u64 + 1)
        .read_to_end(&mut input)
        .map_err(|_| Fail::new(Refusal::Io))?;
    if input.len() > MAX_MESSAGE_BYTES {
        return Err(Fail::new(Refusal::TooLarge));
    }
    Ok(input)
}

/// The key, the HMAC and everything [`ud_root_proto::decode`] checks; and
/// the reply key of the message, which seals its answer.
fn authenticate(input: &[u8]) -> Result<(Message, Bound), Fail> {
    checks::trusted(KEY_PATH, Want::SecretFile, Refusal::KeyUnusable)?;
    let key = parse_key_file(&checks::read_secret(KEY_PATH, 128, Refusal::KeyUnusable)?)
        .ok_or_else(|| Fail::at(Refusal::KeyUnusable, KEY_PATH))?;
    let (msg, mac) = ud_root_proto::decode_with_mac(input, &key)?;
    let key = ReplyKey::derive(&KeyBytes(key), &mac).ok_or(Refusal::KeyUnusable)?;
    let bound = Bound {
        kind: msg.kind,
        request_id: msg.request_id.clone(),
        host_id: msg.host_id.clone(),
        run_id: msg.run_id.clone(),
        item_id: msg.item_id.clone(),
        key,
    };
    Ok((msg, bound))
}

/// An authenticated message's host id and the host's clock: refusals
/// here are sealed.
fn admit(msg: &Message) -> Result<(), Fail> {
    checks::trusted(HOST_ID_PATH, Want::SecretFile, Refusal::HostIdUnusable)?;
    let raw = checks::read_secret(HOST_ID_PATH, 128, Refusal::HostIdUnusable)?;
    let host = std::str::from_utf8(raw.strip_suffix(b"\n").unwrap_or(&raw))
        .ok()
        .filter(|h| host_id_ok(h))
        .ok_or_else(|| Fail::at(Refusal::HostIdUnusable, HOST_ID_PATH))?;
    if host != msg.host_id {
        return Err(Fail::new(Refusal::WrongHost));
    }
    msg.check_time(now_secs())?;
    Ok(())
}

fn reply(msg_id: &str, state: State) -> Reply {
    Reply {
        request_id: msg_id.to_owned(),
        state,
        cancel_requested: false,
        submit_failed: false,
        result: None,
        output: None,
        outcome: None,
        nonce: None,
    }
}

/// The reply for record `r`; its nonce only with *claimed* (review P229).
fn reply_of(id: &str, state: State, r: &Record) -> Reply {
    Reply {
        cancel_requested: r.cancel_requested,
        submit_failed: r.submit_failed,
        result: r.result.clone(),
        nonce: r.nonce.clone().filter(|_| state == State::Claimed),
        ..reply(id, state)
    }
}

/// What an `act` asks to run, checked: the verb parsed, the unit's
/// command, and every fixed executable, directory and file it names
/// trusted. `act` runs it before it claims anything, and `go` again, under
/// the request's lock, on the stored `act`, just before it submits (review
/// P229: the `act`'s checks are stale by then).
fn prepare(id: &str, run_id: &str, a: &ud_root_proto::Act) -> Result<Vec<String>, Fail> {
    let verb = verbs::parse(a)?;
    // `backup` and `restore` keep the run's files under a directory named
    // by its run id (PLAN Task 27 Part D1).
    if matches!(&verb, verbs::Parsed::Proto(v) if verbs::names_run_dir(v))
        && !ud_root_proto::grammar::path_id_ok(run_id)
    {
        return Err(Fail::new(Refusal::BadArgument));
    }
    let exec = verbs::exec(&verb, id)?;
    let program = exec.first().ok_or(Refusal::BadState)?;
    if !program.starts_with('/') || program.contains('=') {
        return Err(Fail::new(Refusal::BadState));
    }
    let more: &[(&str, Want)] = match &verb {
        verbs::Parsed::Proto(v) => verbs::executables(v),
        #[cfg(feature = "test-hooks")]
        verbs::Parsed::TestEcho(_) => &[],
    };
    for p in [
        systemd::SYSTEMD_RUN,
        systemd::ENV,
        WRAPPER_PATH,
        program.as_str(),
    ] {
        checks::trusted(p, Want::Executable, Refusal::InsecurePath)?;
    }
    for (p, want) in more {
        checks::trusted(p, *want, Refusal::InsecurePath)?;
    }
    // PLAN Task 27 Part D2b: the item's compose file, root's alone.
    if let verbs::Parsed::Proto(v) = &verb
        && let Some(file) = verbs::compose_file(v)
    {
        checks::trusted(file, Want::PackageFile, Refusal::InsecurePath)?;
    }
    checks::trusted(REQUESTS_DIR, Want::PrivateDir, Refusal::InsecurePath)?;
    Ok(exec)
}

/// `act` (DESIGN 14.4 §2; PLAN Task 28 review P229): check, claim, lock,
/// re-read; only if still *claimed* with no record: store the `act`, then
/// *claimed* with a fresh claim nonce (both durable), unlock, and answer
/// *claimed* with the nonce. It starts nothing: only a `go` naming the
/// nonce does ([`go`]).
fn act(msg: &Message) -> Result<Reply, Fail> {
    let id = msg.request_id.as_str();
    let a = msg.act.as_ref().ok_or(Refusal::BadMessage)?;
    prepare(id, &msg.run_id, a)?;
    let Some(claim) = state::claim(id)? else {
        return Err(Fail::new(Refusal::Reused));
    };
    #[cfg(feature = "test-hooks")]
    hooks::pause_after_claim();
    let lock = Lock::take(&claim)?;
    match state::read(&lock, id)? {
        Stored::Claimed => {}
        // Only `cancel` writes here between the claim and the lock.
        Stored::Record(r) if r.phase == Phase::CancelledBeforeStart => {
            return Ok(reply_of(id, State::CancelledBeforeStart, &r));
        }
        _ => return Err(Fail::new(Refusal::BadState)),
    }
    // The `go` rebuilds the command from it, and the step inside the unit
    // performs exactly this `act` (PLAN Task 27 Part C2a), so it is
    // durable before *claimed* is.
    state::write_act(&lock, id, a)?;
    let rec = Record {
        phase: Phase::Claimed,
        claimed_by: Kind::Act,
        run_id: msg.run_id.clone(),
        item_id: msg.item_id.clone(),
        verb: Some(a.verb.clone()),
        cancel_requested: false,
        submit_failed: false,
        result: None,
        nonce: Some(state::claim_nonce()?),
    };
    state::write(&lock, id, &rec)?;
    drop(lock);
    Ok(reply_of(id, State::Claimed, &rec))
}

/// Whether `given` is the claim's nonce `held`, in constant time.
fn nonce_matches(held: Option<&str>, given: &str) -> bool {
    let as_array = |s: &str| <[u8; 32]>::try_from(s.as_bytes()).ok();
    match (held.and_then(as_array), as_array(given)) {
        (Some(a), Some(b)) => ud_root_proto::hmac::equal(&a, &b),
        _ => false,
    }
}

/// `go` (PLAN Task 28 review P229): open the request (never create it),
/// lock, re-read. *Cancelled before start* is answered as it is. Only
/// *claimed* with this nonce, run and item: the stored `act` is checked
/// again ([`prepare`]), then *launching* (durable), submit, *started*,
/// unlock. Anything else is refused, sealed: no request file
/// (`no_such_request`), another nonce, run or item (`nonce_mismatch`),
/// any other state, a second `go` included (`bad_state`).
fn go(msg: &Message) -> Result<Reply, Fail> {
    let id = msg.request_id.as_str();
    let nonce = msg.nonce.as_deref().ok_or(Refusal::BadMessage)?;
    checks::trusted(REQUESTS_DIR, Want::PrivateDir, Refusal::InsecurePath)?;
    let Some(claim) = state::open(id)? else {
        return Err(Fail::new(Refusal::NoSuchRequest));
    };
    let lock = Lock::take(&claim)?;
    let mut rec = match state::read(&lock, id)? {
        Stored::Record(r) if r.phase == Phase::CancelledBeforeStart => {
            return Ok(reply_of(id, State::CancelledBeforeStart, &r));
        }
        Stored::Record(r) if r.phase == Phase::Claimed => r,
        _ => return Err(Fail::new(Refusal::BadState)),
    };
    if !nonce_matches(rec.nonce.as_deref(), nonce)
        || rec.run_id != msg.run_id
        || rec.item_id != msg.item_id
    {
        return Err(Fail::new(Refusal::NonceMismatch));
    }
    let a = state::read_act(&lock, id)?;
    if rec.verb.as_deref() != Some(a.verb.as_str()) {
        return Err(Fail::new(Refusal::BadState));
    }
    let exec = prepare(id, &rec.run_id, &a)?;
    rec.phase = Phase::Launching;
    rec.nonce = None;
    state::write(&lock, id, &rec)?;
    let submitted = systemd::submit(id, &exec);
    #[cfg(feature = "test-hooks")]
    hooks::abort_after_submit();
    // A failed or timed-out submission may still have made the unit, so
    // it stays a started request: `status` then reads the unit, and never
    // concludes *not run* (**designer's call**).
    rec.phase = Phase::Started;
    rec.submit_failed = !submitted;
    state::write(&lock, id, &rec)?;
    drop(lock);
    Ok(reply_of(id, State::Started, &rec))
}

/// What a request's state and its unit say, without changing anything.
/// The lock is held only to read: `systemctl show` runs without it, and
/// the state is read again afterwards, so a `record-result` in between is
/// seen (DESIGN 14.4: *ended* only with a result record and the unit
/// gone).
fn derive(id: &str, claim: &std::fs::File, first: Stored) -> Result<Reply, Fail> {
    match first {
        Stored::Claimed => return Ok(reply(id, State::Claimed)),
        // Review P322-C1: *interrupted* only once the unit is confirmed
        // gone; still there, or not checkable, it is *uncertain*.
        Stored::Unreadable => {
            return Ok(reply(
                id,
                match systemd::show(id) {
                    Ok(u) if u.gone() => State::Interrupted,
                    _ => State::Uncertain,
                },
            ));
        }
        Stored::Record(r) if r.phase == Phase::CancelledBeforeStart => {
            return Ok(reply_of(id, State::CancelledBeforeStart, &r));
        }
        // Review P229: claimed by an `act`, with the nonce a `go` names.
        Stored::Record(r) if r.phase == Phase::Claimed => {
            return Ok(reply_of(id, State::Claimed, &r));
        }
        Stored::Record(_) => {}
    }
    let unit = systemd::show(id)?;
    let again = {
        let lock = Lock::take(claim)?;
        state::read(&lock, id)?
    };
    let Stored::Record(r) = again else {
        // Review P322-C1: as above, on the unit just read.
        return Ok(reply(
            id,
            if unit.gone() {
                State::Interrupted
            } else {
                State::Uncertain
            },
        ));
    };
    let state = match r.phase {
        // A `go` started it between the two reads: *launching* at least.
        Phase::Claimed => return Ok(reply_of(id, State::Claimed, &r)),
        Phase::CancelledBeforeStart => State::CancelledBeforeStart,
        Phase::StoppedAfterStart if unit.gone() => State::StoppedAfterStart,
        Phase::Ended if unit.gone() => State::Ended,
        Phase::StoppedAfterStart | Phase::Ended => State::Running,
        Phase::Launching | Phase::Started if unit.loaded() => State::Running,
        Phase::Launching | Phase::Started => State::Interrupted,
    };
    Ok(reply_of(id, state, &r))
}

/// `status`: never creates the request file.
fn status(msg: &Message) -> Result<Reply, Fail> {
    let id = msg.request_id.as_str();
    checks::trusted(systemd::SYSTEMCTL, Want::Executable, Refusal::InsecurePath)?;
    checks::trusted(REQUESTS_DIR, Want::PrivateDir, Refusal::InsecurePath)?;
    let Some(claim) = state::open(id)? else {
        return Ok(reply(id, State::Unknown));
    };
    let first = {
        let lock = Lock::take(&claim)?;
        state::read(&lock, id)?
    };
    let mut r = derive(id, &claim, first)?;
    r.output = output_chunk(id, msg.output_from);
    let ended = matches!(
        r.state,
        State::Ended | State::StoppedAfterStart | State::Interrupted
    );
    r.outcome = outcome_under_lock(id, &claim, ended)?;
    Ok(r)
}

/// The request's outcome, read under its lock (review P170-C1): the one
/// the reply carries, every time. An outcome that exists but cannot be
/// read fails `status` itself (`io`): *unknown, ask again*, never taken
/// for an absent one. For a request no longer running (`ended`), a
/// `backup` outcome still unconfirmed is reconciled first
/// ([`reconcile_backup`]).
fn outcome_under_lock(
    id: &str,
    claim: &std::fs::File,
    ended: bool,
) -> Result<Option<ud_root_proto::Outcome>, Fail> {
    let lock = Lock::take(claim)?;
    let stored = state::read_outcome(id)?;
    match stored {
        Some(o) if ended => Ok(Some(reconcile_backup(&lock, id, &o).unwrap_or(o))),
        other => Ok(other),
    }
}

/// The one change `status` may make (review P169-C2; DESIGN 14.4 *As built
/// (Part D1)*): for a `backup` request no longer running whose stored
/// outcome (`stored`, read under the request's lock, `held`) is a report
/// marked unconfirmed (its intent record, written before the manifest's
/// rename, or a report whose directory sync failed), [`backup::reconcile`]
/// judges it against the run's manifest (one sync of the run's directory
/// and of its entry, under the backup lock taken without waiting), and the
/// answer replaces the request's outcome, still under the request's lock,
/// so later reads do not drift as the run's manifest changes. The answer is
/// reported only once it is stored: if storing it fails (or the process
/// ends first), the stored outcome stands, and a later `status` reconciles
/// again. The request's verb, key, `prev`, run and item ids are read from
/// its own signed `act` and record. `None`: nothing to do or nothing
/// resolved; the caller reports `stored`.
fn reconcile_backup(
    held: &Lock<'_>,
    id: &str,
    stored: &ud_root_proto::Outcome,
) -> Option<ud_root_proto::Outcome> {
    let report = stored.backup.as_ref().filter(|b| b.unconfirmed)?;
    let Stored::Record(rec) = state::read(held, id).ok()? else {
        return None;
    };
    let act = state::read_act(held, id).ok()?;
    let verbs::Parsed::Proto(
        ud_root_proto::Verb::BackupApt { key, prev, .. }
        | ud_root_proto::Verb::BackupPath { key, prev, .. }
        | ud_root_proto::Verb::BackupCompose { key, prev, .. },
    ) = verbs::parse(&act).ok()?
    else {
        return None;
    };
    let resolved = backup::reconcile(&rec.run_id, &rec.item_id, &key, prev.as_deref(), report)?;
    #[cfg(feature = "test-hooks")]
    hooks::reconcile_crash("before");
    state::write_outcome(id, &resolved).ok()?;
    #[cfg(feature = "test-hooks")]
    hooks::reconcile_crash("after");
    Some(resolved)
}

/// `cancel` (DESIGN 14.4 §2). Claims an unknown id as *cancelled before
/// start*; stops a *claimed* one, with or without its nonce (review
/// P229), from ever launching; for a launched one, sets *cancel
/// requested*, releases the lock and only then stops the unit.
fn cancel(msg: &Message) -> Result<Reply, Fail> {
    let id = msg.request_id.as_str();
    checks::trusted(systemd::SYSTEMCTL, Want::Executable, Refusal::InsecurePath)?;
    checks::trusted(REQUESTS_DIR, Want::PrivateDir, Refusal::InsecurePath)?;
    let claim = match state::claim(id)? {
        Some(f) => f,
        None => state::open(id)?.ok_or(Refusal::Io)?,
    };
    let lock = Lock::take(&claim)?;
    match state::read(&lock, id)? {
        // A `go` re-reads under this lock before it writes *launching*, so
        // it can no longer start the unit (review P229).
        Stored::Claimed => return cancel_claimed(&lock, msg),
        Stored::Record(r) if r.phase == Phase::Claimed => return cancel_claimed(&lock, msg),
        Stored::Record(mut r) if matches!(r.phase, Phase::Launching | Phase::Started) => {
            r.cancel_requested = true;
            state::write(&lock, id, &r)?;
        }
        // A terminal or unreadable state: nothing changes.
        other => {
            drop(lock);
            let mut r = derive(id, &claim, other)?;
            r.output = output_chunk(id, msg.output_from);
            r.outcome = state::read_outcome(id)?;
            return Ok(r);
        }
    }
    drop(lock);
    systemd::stop(id);
    let after = {
        let lock = Lock::take(&claim)?;
        state::read(&lock, id)?
    };
    // `stop`'s own answer guarantees nothing (it may have failed or timed
    // out), so the unit decides as for `status`: a result record reads
    // *stopped after start* only once the unit is gone, and *running*
    // until then (review P145-C2).
    let mut r = derive(id, &claim, after)?;
    r.output = output_chunk(id, msg.output_from);
    // As for `status`, an outcome that cannot be read fails the answer
    // (review P170-C1); the unit is stopped either way, and `status` tells.
    r.outcome = state::read_outcome(id)?;
    Ok(r)
}

/// `cancel` of a request no unit was submitted for (no record, or
/// *claimed*): *cancelled before start*, under its lock.
fn cancel_claimed(lock: &Lock<'_>, msg: &Message) -> Result<Reply, Fail> {
    let r = Record {
        phase: Phase::CancelledBeforeStart,
        claimed_by: Kind::Cancel,
        run_id: msg.run_id.clone(),
        item_id: msg.item_id.clone(),
        verb: None,
        cancel_requested: false,
        submit_failed: false,
        result: None,
        nonce: None,
    };
    state::write(lock, &msg.request_id, &r)?;
    Ok(reply_of(&msg.request_id, State::CancelledBeforeStart, &r))
}

/// The action's output from `from`, the offset the desk signed: at most
/// [`MAX_OUTPUT_BYTES`], exactly `min(MAX_OUTPUT_BYTES, total − from)`
/// unless the file shrank while it was read (then `total` says how much it
/// read). Nothing without a `from`, or without an output file. The desk,
/// not the wrapper, decides what it can show (review P146).
fn output_chunk(id: &str, from: Option<u64>) -> Option<Output> {
    let from = from?;
    let mut f = checks::open_regular(&state::out_path(id)).ok()?;
    let total = f.metadata().ok()?.len();
    let want = total.saturating_sub(from).min(MAX_OUTPUT_BYTES as u64);
    let mut buf = Vec::new();
    if want > 0 {
        f.seek(std::io::SeekFrom::Start(from)).ok()?;
        (&mut f).take(want).read_to_end(&mut buf).ok()?;
    }
    let total = if (buf.len() as u64) < want {
        from + buf.len() as u64
    } else {
        total
    };
    Some(Output {
        from,
        bytes: ud_root_proto::message::hex_encode(&buf),
        total,
    })
}

/// Whether this process runs in the control group of `unit`: a line of
/// `/proc/self/cgroup` for the unified hierarchy (`0::<path>`) or the
/// systemd one (`<n>:name=systemd:<path>`), its path ending in the unit.
pub(crate) fn in_unit(unit: &str) -> bool {
    let Some(raw) = checks::open_regular(PROC_SELF_CGROUP)
        .and_then(|f| checks::read_capped(f, 64 * 1024))
        .ok()
        .flatten()
    else {
        return false;
    };
    let suffix = format!("/{unit}");
    String::from_utf8_lossy(&raw).lines().any(|l| {
        let mut parts = l.splitn(3, ':');
        let (Some(h), Some(c), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
            return false;
        };
        ((h == "0" && c.is_empty()) || c == "name=systemd") && path.ends_with(&suffix)
    })
}

/// A systemd variable, if set; its grammar is checked with the others
/// ([`ResultRecord::valid`]).
fn var_ok(name: &str) -> Result<Option<String>, Fail> {
    match std::env::var(name) {
        Ok(v) => Ok(Some(v)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => Err(Fail::new(Refusal::BadResult)),
    }
}

/// `record-result <id>`, the unit's `ExecStopPost` (DESIGN 14.4 §2).
fn record_result(arg: &std::ffi::OsStr) -> Result<Reply, Fail> {
    let id = arg
        .to_str()
        .filter(|s| request_id_ok(s))
        .ok_or(Refusal::BadRequestId)?;
    if !in_unit(&ud_root_proto::unit_name(id)) {
        return Err(Fail::new(Refusal::NotInUnit));
    }
    let service_result = var_ok("SERVICE_RESULT")?.ok_or(Refusal::BadResult)?;
    // Absent when the main process never ran.
    let result = ResultRecord {
        service_result,
        exit_code: var_ok("EXIT_CODE")?,
        exit_status: var_ok("EXIT_STATUS")?,
    };
    if !result.valid() {
        return Err(Fail::new(Refusal::BadResult));
    }
    checks::trusted(REQUESTS_DIR, Want::PrivateDir, Refusal::InsecurePath)?;
    let claim = state::open(id)?.ok_or(Refusal::NoSuchRequest)?;
    let lock = Lock::take(&claim)?;
    let Stored::Record(mut r) = state::read(&lock, id)? else {
        return Err(Fail::new(Refusal::BadState));
    };
    if !matches!(r.phase, Phase::Launching | Phase::Started) {
        return Err(Fail::new(Refusal::BadState));
    }
    let (phase, state) = if r.cancel_requested {
        (Phase::StoppedAfterStart, State::StoppedAfterStart)
    } else {
        (Phase::Ended, State::Ended)
    };
    r.phase = phase;
    r.result = Some(result);
    state::write(&lock, id, &r)?;
    Ok(reply_of(id, state, &r))
}

/// The install bundle (PLAN Task 27 Part E) writes the files and lists
/// the programs this wrapper expects at its fixed paths; the two lists
/// are kept equal here.
#[cfg(test)]
mod bundle_drift {
    use super::*;
    use ud_root_proto::bundle;

    #[test]
    fn bundle_paths_are_the_wrappers() {
        let ours = [
            systemd::SYSTEMD_RUN,
            systemd::SYSTEMCTL,
            systemd::ENV,
            apt::APT_GET,
            apt::DPKG,
            units::dpkg::DPKG_QUERY,
            units::dpkg::DPKG_DEB,
            backup::DPKG_REPACK,
            backup::PERL,
            npm::NODE,
            npm::NPM_CLI,
            docker::DOCKER,
            docker::PLUGIN,
            WRAPPER_PATH,
        ];
        // All but the last: the last is the account helper (PLAN Task 28
        // Part B2b), which the desk runs as an item's account, not this
        // wrapper.
        let (helper, listed) = bundle::EXECUTABLES.split_last().unwrap();
        let listed: Vec<&str> = listed.iter().map(|(p, _)| *p).collect();
        assert_eq!(listed, ours);
        assert_eq!(helper.0, bundle::XFER_PATH);
        assert_eq!(bundle::NPM_USER_CONFIG, npm::USER_CONFIG);
        assert_eq!(bundle::NPM_GLOBAL_CONFIG, npm::GLOBAL_CONFIG);
        assert_eq!(bundle::DOCKER_CONFIG_DIR, docker::CONFIG_DIR);
        assert_eq!(bundle::DOCKER_CONFIG, docker::CONFIG);
        assert_eq!(bundle::DOCKER_CONFIG_BYTES.as_bytes(), docker::CONFIG_BYTES);
        assert_eq!(bundle::STATE_DIR, backup::STATE_DIR);
        assert_eq!(bundle::DEBS_DIR, store::DEBS_DIR);
        assert_eq!(
            std::path::Path::new(WRAPPER_PATH).parent(),
            Some(std::path::Path::new(bundle::WRAPPER_DIR))
        );
    }
}
