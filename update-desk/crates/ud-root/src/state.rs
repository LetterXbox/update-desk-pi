//! Request files (DESIGN 14.4 §2) and their crash-safe state
//! (**designer's call**).
//!
//! In [`ud_root_proto::REQUESTS_DIR`], for request `<id>`:
//! - `<id>`: the **claim and lock file**. Created with `O_CREAT|O_EXCL`
//!   (`create_new`) and synced with its directory; that is the only way an
//!   id is claimed. It stays empty. Every state change holds an exclusive
//!   `flock` on it.
//! - `<id>.state`: the **state record**, replaced whole: written to
//!   `<id>.state.tmp`, synced, renamed over `<id>.state`, then the
//!   directory synced, all under the lock. A rename is atomic, so a crash
//!   leaves the previous record or the new one, never a mix; a record is
//!   durable (*launching* above all) once [`write`] returns.
//! - `<id>.out`: the action's output, written by systemd.
//! - `<id>.act`: the verified `act`, as its canonical JSON, written like
//!   the state record before *claimed* is (every verb since PLAN Task 28
//!   review P229; the apt verbs' step since Part C2a): the `go` that
//!   starts the request rebuilds its command from it, and the step inside
//!   the unit performs exactly what was signed.
//! - `<id>.step`: the step's claim, created with `O_CREAT|O_EXCL`, so the
//!   step runs at most once for a request.
//! - `<id>.outcome`: what the step concluded ([`ud_root_proto::Outcome`]),
//!   replaced whole like the state record; `status` returns it.
//! - `<id>.checked` (`apt-upgrade`, review P158-C1): the checked
//!   transaction, the effect set and each checked download's path and
//!   SHA-256, written before the package step; the `apt-verify` hook
//!   reads it.
//! - `<id>.verify`: the hook's last verdict, which the step reads after
//!   the package step.
//!
//! A claim with no state record is *claimed* with no nonce (an `act` that
//! stopped between its claim and its record): nothing is submitted before
//! *launching* is durable, so a claim without a record has submitted
//! nothing, and no `go` can start it. An `act` that completes writes a
//! *claimed* record with its claim nonce ([`claim_nonce`], review P229);
//! only a `go` naming that nonce writes *launching*. A record that cannot
//! be parsed or is inconsistent reads as [`Stored::Unreadable`], which
//! `status` and `cancel` report as *interrupted*, never as *not run*.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;

use serde::{Deserialize, Serialize};
use ud_root_proto::grammar::{nonce_ok, record_id_ok, verb_name_ok};
use ud_root_proto::{
    Act, Kind, MAX_MESSAGE_BYTES, MAX_OUTCOME_BYTES, Outcome, REQUESTS_DIR, Refusal, ResultRecord,
};

use crate::Fail;

/// A stored phase. *Claimed* is also a claim with no record (no nonce);
/// *cancel requested* is [`Record::cancel_requested`]; *interrupted* is
/// derived, never stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Phase {
    /// Written by `act` (review P229): claimed, with its nonce; nothing
    /// submitted. Only a `go` naming the nonce moves it on.
    Claimed,
    Launching,
    Started,
    CancelledBeforeStart,
    StoppedAfterStart,
    Ended,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Record {
    pub phase: Phase,
    /// The kind of message that wrote the first record: `act` for a
    /// launched request, `cancel` for one cancelled before start (whether
    /// `cancel` claimed the id or found it *claimed* by an `act`).
    pub claimed_by: Kind,
    pub run_id: String,
    pub item_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verb: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cancel_requested: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub submit_failed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<ResultRecord>,
    /// The claim nonce, exactly in *claimed* (review P229).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nonce: Option<String>,
}

impl Record {
    /// Whether the wrapper can have written this record: each state only
    /// with the claimant, verb, flags and result its writer sets (review
    /// P145-C4). Anything else is corruption, read as *interrupted*, so a
    /// record that merely parses can never read as *not run*.
    ///
    /// | state | written by | claimant | verb | cancel requested | submit failed | result | nonce |
    /// |---|---|---|---|---|---|---|---|
    /// | claimed | `act` | act | yes | no | no | no | yes |
    /// | launching | `go` (and `cancel`, adding its flag) | act | yes | either | no | no | no |
    /// | started | `go` (and `cancel`) | act | yes | either | either | no | no |
    /// | cancelled before start | `cancel` only | cancel | no | no | no | no | no |
    /// | stopped after start | `record-result` | act | yes | yes | either | yes | no |
    /// | ended | `record-result` | act | yes | no | either | yes | no |
    pub(crate) fn consistent(&self) -> bool {
        let common = record_id_ok(&self.run_id)
            && record_id_ok(&self.item_id)
            && self.result.as_ref().is_none_or(ResultRecord::valid)
            && self.nonce.as_deref().is_none_or(nonce_ok)
            && self.nonce.is_some() == (self.phase == Phase::Claimed);
        let acted = self.claimed_by == Kind::Act && self.verb.as_deref().is_some_and(verb_name_ok);
        common
            && match self.phase {
                Phase::Claimed => {
                    acted && !self.cancel_requested && !self.submit_failed && self.result.is_none()
                }
                Phase::Launching => acted && !self.submit_failed && self.result.is_none(),
                Phase::Started => acted && self.result.is_none(),
                Phase::CancelledBeforeStart => {
                    self.claimed_by == Kind::Cancel
                        && self.verb.is_none()
                        && !self.cancel_requested
                        && !self.submit_failed
                        && self.result.is_none()
                }
                Phase::StoppedAfterStart => acted && self.cancel_requested && self.result.is_some(),
                Phase::Ended => acted && !self.cancel_requested && self.result.is_some(),
            }
    }
}

/// What a request's files say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Stored {
    Claimed,
    Record(Record),
    Unreadable,
}

/// The largest state record read.
const MAX_RECORD: u64 = 64 * 1024;

fn claim_path(id: &str) -> String {
    format!("{REQUESTS_DIR}/{id}")
}

fn state_path(id: &str) -> String {
    format!("{REQUESTS_DIR}/{id}.state")
}

pub(crate) fn out_path(id: &str) -> String {
    format!("{REQUESTS_DIR}/{id}.out")
}

fn io(path: &str) -> Fail {
    Fail::at(Refusal::Io, path)
}

fn sync_dir() -> Result<(), Fail> {
    crate::checks::sync_dir(REQUESTS_DIR).map_err(|_| io(REQUESTS_DIR))
}

/// A fresh claim nonce (review P229): 128 bits from the operating
/// system's CSPRNG, as 32 lower-case hex digits. `io` if none can be had.
pub(crate) fn claim_nonce() -> Result<String, Fail> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|_| Fail::new(Refusal::Io))?;
    Ok(ud_root_proto::message::hex_encode(&b))
}

/// Claims `id`: `Some` with the new claim file, `None` if it was claimed
/// before. The file and its directory are synced before this returns.
pub(crate) fn claim(id: &str) -> Result<Option<File>, Fail> {
    let path = claim_path(id);
    match OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
    {
        Ok(f) => {
            f.sync_all().map_err(|_| io(&path))?;
            sync_dir()?;
            Ok(Some(f))
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(None),
        Err(_) => Err(io(&path)),
    }
}

/// The existing claim file of `id`, or `None`. Never creates it. Opened
/// without following a link, and checked as a regular file through the
/// descriptor.
pub(crate) fn open(id: &str) -> Result<Option<File>, Fail> {
    let path = claim_path(id);
    match crate::checks::open_regular(&path) {
        Ok(f) => Ok(Some(f)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(io(&path)),
    }
}

/// An exclusive `flock` on a claim file, released when dropped.
///
/// `std::fs::File::lock` (stable since Rust 1.89), which the standard
/// library documents as `flock` on Linux, so no `unsafe` and no other
/// crate is needed.
pub(crate) struct Lock<'a>(&'a File);

impl<'a> Lock<'a> {
    pub(crate) fn take(f: &'a File) -> Result<Lock<'a>, Fail> {
        f.lock().map_err(|_| Fail::new(Refusal::Io))?;
        Ok(Lock(f))
    }
}

impl Drop for Lock<'_> {
    fn drop(&mut self) {
        // Closing the file would release it too.
        let _ = self.0.unlock();
    }
}

/// The state of `id`, read under its lock.
pub(crate) fn read(_held: &Lock<'_>, id: &str) -> Result<Stored, Fail> {
    let path = state_path(id);
    let f = match crate::checks::open_regular(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Stored::Claimed),
        // A link, a FIFO or a directory where the record should be.
        Err(_) if std::fs::symlink_metadata(&path).is_ok() => return Ok(Stored::Unreadable),
        Err(_) => return Err(io(&path)),
    };
    let Some(buf) = crate::checks::read_capped(f, MAX_RECORD).map_err(|_| io(&path))? else {
        return Ok(Stored::Unreadable);
    };
    Ok(match serde_json::from_slice::<Record>(&buf) {
        Ok(r) if r.consistent() => Stored::Record(r),
        _ => Stored::Unreadable,
    })
}

/// Replaces the state of `id`, under its lock; durable on return.
pub(crate) fn write(_held: &Lock<'_>, id: &str, r: &Record) -> Result<(), Fail> {
    let body = serde_json::to_vec(r).map_err(|_| Fail::new(Refusal::Io))?;
    replace_with(&state_path(id), &body, state_fault)
}

/// A test build's injected failure of a state write's stage
/// (`/hook/fail-state-write`, PLAN Task 28 review P236); never in a
/// release build.
fn state_fault(stage: Stage) -> bool {
    #[cfg(feature = "test-hooks")]
    if crate::hooks::fail_state_write(stage) {
        return true;
    }
    let _ = stage;
    false
}

fn act_path(id: &str) -> String {
    format!("{REQUESTS_DIR}/{id}.act")
}

fn step_path(id: &str) -> String {
    format!("{REQUESTS_DIR}/{id}.step")
}

fn outcome_path(id: &str) -> String {
    format!("{REQUESTS_DIR}/{id}.outcome")
}

/// Stores the verified `act` of `id`, under its lock, before *claimed*;
/// durable on return.
pub(crate) fn write_act(_held: &Lock<'_>, id: &str, a: &Act) -> Result<(), Fail> {
    let body = ud_root_proto::canonical::to_vec(a).map_err(|_| Fail::new(Refusal::Io))?;
    replace(&act_path(id), &body)
}

/// The stored `act` of `id`, read under its lock: refused unless it parses
/// strictly and is its own canonical encoding, as a received body must be.
pub(crate) fn read_act(_held: &Lock<'_>, id: &str) -> Result<Act, Fail> {
    let path = act_path(id);
    let bad = || Fail::new(Refusal::BadState);
    let f = crate::checks::open_regular(&path).map_err(|_| bad())?;
    let buf = crate::checks::read_capped(f, MAX_MESSAGE_BYTES as u64)
        .map_err(|_| io(&path))?
        .ok_or_else(bad)?;
    let a: Act = serde_json::from_slice(&buf).map_err(|_| bad())?;
    if ud_root_proto::canonical::to_vec(&a).ok().as_deref() != Some(&buf[..]) {
        return Err(bad());
    }
    Ok(a)
}

fn checked_path(id: &str) -> String {
    format!("{REQUESTS_DIR}/{id}.checked")
}

fn verify_path(id: &str) -> String {
    format!("{REQUESTS_DIR}/{id}.verify")
}

fn apt_pid_path(id: &str) -> String {
    format!("{REQUESTS_DIR}/{id}.apt-pid")
}

fn accepted_path(id: &str) -> String {
    format!("{REQUESTS_DIR}/{id}.accepted")
}

/// Review P329-4: the pid of the request's `apt-get`, as the step started
/// it, for its hooks to find the frontend lock's holder against; durable.
pub(crate) fn write_apt_pid(id: &str, pid: u32) -> Result<(), Fail> {
    replace(&apt_pid_path(id), pid.to_string().as_bytes())
}

pub(crate) fn read_apt_pid(id: &str) -> Option<u32> {
    let f = crate::checks::open_regular(&apt_pid_path(id)).ok()?;
    let b = crate::checks::read_capped(f, 32).ok()??;
    std::str::from_utf8(&b).ok()?.trim().parse().ok()
}

/// Review P329-5: the hook accepted the request's transaction at least
/// once, so dpkg may have run; never removed. A later refusal (apt running
/// its hook again) leaves it.
pub(crate) fn mark_accepted(id: &str) -> Result<(), Fail> {
    replace(&accepted_path(id), b"accepted")
}

/// Review P330-5: what the acceptance marker of request `id` says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Acceptance {
    /// The hook accepted the transaction: dpkg may have run.
    Accepted,
    /// Confirmed absent: the hook never accepted, so dpkg never ran.
    Absent,
    /// The marker cannot be read: what the step did is not established.
    Unavailable,
}

/// Review P329-5 and P330-5: whether the hook ever accepted request `id`'s
/// transaction. Only a confirmed absence (`ENOENT`) is [`Acceptance::Absent`];
/// any other error, or something other than a regular file where the
/// marker goes, is [`Acceptance::Unavailable`], never taken as absent.
pub(crate) fn acceptance(id: &str) -> Acceptance {
    #[cfg(feature = "test-hooks")]
    if std::path::Path::new("/hook/acceptance-unavailable").exists() {
        return Acceptance::Unavailable;
    }
    match std::fs::symlink_metadata(accepted_path(id)) {
        Ok(m) if m.file_type().is_file() => Acceptance::Accepted,
        Ok(_) => Acceptance::Unavailable,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Acceptance::Absent,
        Err(_) => Acceptance::Unavailable,
    }
}

pub(crate) fn snapshot_path(id: &str) -> String {
    format!("{REQUESTS_DIR}/{id}.snapshot")
}

/// Review P328: stores apt's checkpoint of `id`; durable on return.
pub(crate) fn write_snapshot(id: &str, s: &crate::snapshot::Snapshot) -> Result<(), Fail> {
    let body = serde_json::to_vec(s).map_err(|_| Fail::new(Refusal::Io))?;
    if body.len() > crate::snapshot::MAX_SNAPSHOT_BYTES {
        return Err(Fail::new(Refusal::Io));
    }
    replace(&snapshot_path(id), &body)
}

pub(crate) fn read_snapshot(id: &str) -> Option<crate::snapshot::Snapshot> {
    read_record(
        &snapshot_path(id),
        crate::snapshot::MAX_SNAPSHOT_BYTES as u64,
        |_| true,
    )
}

/// Removes any checkpoint of `id` before its package step, so only that
/// step's can be read after it.
pub(crate) fn clear_snapshot(id: &str) -> Result<(), Fail> {
    match std::fs::remove_file(snapshot_path(id)) {
        Ok(()) => sync_dir(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(io(&snapshot_path(id))),
    }
}

/// Whether the step of `id` was claimed: its claim is a regular file.
pub(crate) fn step_claimed(id: &str) -> bool {
    std::fs::symlink_metadata(step_path(id)).is_ok_and(|m| m.file_type().is_file())
}

/// A small JSON record of the request, read without following a link,
/// capped, parsed strictly and accepted only if `ok` holds.
fn read_record<T: serde::de::DeserializeOwned>(
    path: &str,
    cap: u64,
    ok: fn(&T) -> bool,
) -> Option<T> {
    let f = crate::checks::open_regular(path).ok()?;
    let buf = crate::checks::read_capped(f, cap).ok()??;
    serde_json::from_slice::<T>(&buf).ok().filter(ok)
}

/// Stores the checked transaction of `id`; durable on return.
pub(crate) fn write_checked(id: &str, c: &crate::verify::CheckedSet) -> Result<(), Fail> {
    let body = serde_json::to_vec(c).map_err(|_| Fail::new(Refusal::Io))?;
    if !c.valid() || body.len() > MAX_OUTCOME_BYTES * 4 {
        return Err(Fail::new(Refusal::Io));
    }
    replace(&checked_path(id), &body)
}

pub(crate) fn read_checked(id: &str) -> Option<crate::verify::CheckedSet> {
    read_record(
        &checked_path(id),
        MAX_OUTCOME_BYTES as u64 * 4,
        crate::verify::CheckedSet::valid,
    )
}

/// Replaces the hook's verdict for `id`; durable on return.
pub(crate) fn write_verdict(id: &str, v: &crate::verify::Verdict) -> Result<(), Fail> {
    let body = serde_json::to_vec(v).map_err(|_| Fail::new(Refusal::Io))?;
    if !v.valid() {
        return Err(Fail::new(Refusal::Io));
    }
    replace(&verify_path(id), &body)
}

pub(crate) fn read_verdict(id: &str) -> Option<crate::verify::Verdict> {
    read_record(&verify_path(id), 64 * 1024, crate::verify::Verdict::valid)
}

/// Claims the step of `id`: `false` if it was claimed before.
pub(crate) fn claim_step(id: &str) -> Result<bool, Fail> {
    let path = step_path(id);
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
    {
        Ok(f) => {
            f.sync_all().map_err(|_| io(&path))?;
            sync_dir()?;
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(_) => Err(io(&path)),
    }
}

/// Replaces the outcome of `id`; durable on return. Its writers: the step
/// (its provisional and final outcomes, a `backup`'s intent record, and a
/// `restore path`'s record before its first rename, PLAN Task 27 Part D2a),
/// the `apt-verify` hook (its refusal), and `status` reconciling a
/// `backup` (under the request's lock, review P169-C2). A rename is
/// atomic, so a reader sees one whole outcome or the one before.
pub(crate) fn write_outcome(id: &str, o: &Outcome) -> Result<(), Fail> {
    let body = serde_json::to_vec(o).map_err(|_| Fail::new(Refusal::Io))?;
    if body.len() > MAX_OUTCOME_BYTES || !o.valid() {
        return Err(Fail::new(Refusal::Io));
    }
    replace_with(&outcome_path(id), &body, outcome_fault)
}

/// A stage of [`replace_with`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    Write,
    Sync,
    Rename,
    DirSync,
}

/// A test build's injected failure of one stage of an outcome's write
/// (`/hook/fail-outcome-write`, PLAN Task 27 review P171 note); nothing in
/// a release build.
fn outcome_fault(stage: Stage) -> bool {
    #[cfg(feature = "test-hooks")]
    if crate::hooks::fail_outcome_write(stage) {
        return true;
    }
    let _ = stage;
    false
}

/// The outcome of `id` (review P170-C1): `Ok(None)` only when none was
/// written (the file is absent), which the desk reads as *possibly
/// changed* for `apt-upgrade` and as *nothing renamed* for an ended
/// `backup`; `Err` (`io`, naming the file) when one exists but cannot be
/// read whole as its writer writes it ([`Outcome::valid`]): not a regular
/// file, unreadable, too large, or invalid. An unreadable outcome is never
/// taken for an absent one.
pub(crate) fn read_outcome(id: &str) -> Result<Option<Outcome>, Fail> {
    let path = outcome_path(id);
    #[cfg(feature = "test-hooks")]
    if crate::hooks::fail_outcome_read() {
        return Err(io(&path));
    }
    let f = match crate::checks::open_regular(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(io(&path)),
    };
    let buf = crate::checks::read_capped(f, MAX_OUTCOME_BYTES as u64)
        .map_err(|_| io(&path))?
        .ok_or_else(|| io(&path))?;
    serde_json::from_slice::<Outcome>(&buf)
        .ok()
        .filter(Outcome::valid)
        .map(Some)
        .ok_or_else(|| io(&path))
}

/// Replaces `path` whole: written to `<path>.tmp`, synced, renamed over
/// it, and the directory synced.
fn replace(path: &str, body: &[u8]) -> Result<(), Fail> {
    replace_with(path, body, |_| false)
}

/// [`replace`], each of its stages failing where `fault` says so.
fn replace_with(path: &str, body: &[u8], fault: fn(Stage) -> bool) -> Result<(), Fail> {
    let tmp = format!("{path}.tmp");
    let mut f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&tmp)
        .map_err(|_| io(&tmp))?;
    let injected = |stage| {
        if fault(stage) {
            Err(std::io::Error::other("injected"))
        } else {
            Ok(())
        }
    };
    injected(Stage::Write)
        .and_then(|()| f.write_all(body))
        .and_then(|()| injected(Stage::Sync))
        .and_then(|()| f.sync_all())
        .map_err(|_| io(&tmp))?;
    drop(f);
    injected(Stage::Rename)
        .and_then(|()| std::fs::rename(&tmp, path))
        .map_err(|_| io(&tmp))?;
    if fault(Stage::DirSync) {
        return Err(io(REQUESTS_DIR));
    }
    sync_dir()
}
