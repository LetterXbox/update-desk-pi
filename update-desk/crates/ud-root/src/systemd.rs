//! The two systemd programs the wrapper runs, at fixed paths, each with an
//! empty environment but for a fixed `PATH` and `LC_ALL`, standard input
//! from `/dev/null`, and a time bound.

use std::io::Read;
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use ud_root_proto::{
    REQUESTS_DIR, RUNTIME_MAX_SECS, Refusal, STOP_TIMEOUT_SECS, WRAPPER_PATH, unit_name,
};

use crate::Fail;

/// Fixed executables (DESIGN 14.4 §2: recorded when the wrapper is
/// built; Part E's install page lists them, DESIGN 14.4 *As built (Part
/// E)*).
pub(crate) const SYSTEMD_RUN: &str = "/usr/bin/systemd-run";
pub(crate) const SYSTEMCTL: &str = "/usr/bin/systemctl";

/// The action's environment is set inside its unit by this program
/// (**designer's call**, review P145-C3): systemd starts a unit's command
/// with the manager's own environment, not `systemd-run`'s, so the
/// unit's command is `env -i PATH=… LC_ALL=C <argv>`.
pub(crate) const ENV: &str = "/usr/bin/env";

/// Every child's environment, and the action's: these two, nothing
/// inherited.
pub(crate) const CHILD_PATH: &str = "/usr/sbin:/usr/bin:/sbin:/bin";
pub(crate) const CHILD_LOCALE: &str = "C";

pub(crate) fn command(program: &str) -> Command {
    let mut c = Command::new(program);
    c.env_clear()
        .env("PATH", CHILD_PATH)
        .env("LC_ALL", CHILD_LOCALE)
        .current_dir("/")
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    c
}

/// Runs `c` for at most `limit`, keeping at most 16 KiB of its standard
/// output when `capture`. `None` if it could not start or ran too long
/// (then it is killed).
fn run_bounded(mut c: Command, limit: Duration, capture: bool) -> Option<(ExitStatus, Vec<u8>)> {
    c.stdout(if capture {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    // Review P330-3 and P331-5: the bound is fixed before the spawn.
    let bound = crate::budget::cap(limit);
    if bound.is_zero() {
        return None;
    }
    let deadline = Instant::now() + bound;
    let mut child = c.spawn().ok()?;
    // Review P331-5: the output is collected within the same bound (a child
    // left holding the pipe does not hold the caller past it).
    let reader = child.stdout.take().map(|o| {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut v = Vec::new();
            let _ = o.take(16 * 1024).read_to_end(&mut v);
            let _ = tx.send(v);
        });
        rx
    });
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let out = match reader {
                    Some(rx) => rx
                        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                        .ok()?,
                    None => Vec::new(),
                };
                return Some((status, out));
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// `systemd-run`'s arguments for request `id` running `exec`
/// (DESIGN 14.4 §2).
pub(crate) fn submit_args(id: &str, exec: &[String]) -> Vec<String> {
    let mut a: Vec<String> = vec![
        "--no-block".into(),
        "--collect".into(),
        "--quiet".into(),
        format!("--unit={}", unit_name(id)),
        "-p".into(),
        format!("RuntimeMaxSec={RUNTIME_MAX_SECS}"),
        "-p".into(),
        "KillMode=control-group".into(),
        // Review P229: the stop is bounded here, whatever the host's
        // `DefaultTimeoutStopSec`, and ends in `SIGKILL` for a child that
        // ignores `SIGTERM`. It also bounds `ExecStopPost`
        // (`record-result`, which takes milliseconds).
        "-p".into(),
        format!("TimeoutStopSec={STOP_TIMEOUT_SECS}"),
        "-p".into(),
        "SendSIGKILL=yes".into(),
        // `append:` (systemd 240): every command of the unit, the action
        // and `ExecStopPost` alike, only ever adds to the file; `file:`
        // would open each at offset 0 and overwrite (review P146-C2). It
        // is root-only because the directory is; no `UMask=`, which would
        // reach the action's own files.
        "-p".into(),
        format!("StandardOutput=append:{REQUESTS_DIR}/{id}.out"),
        "-p".into(),
        format!("StandardError=append:{REQUESTS_DIR}/{id}.out"),
        "-p".into(),
        format!("ExecStopPost={WRAPPER_PATH} record-result {id}"),
        "--".into(),
    ];
    a.extend(unit_command(exec));
    a
}

/// The unit's command: `exec` under `env -i` with the fixed environment.
/// `exec`'s program is an absolute path with no `=`, so `env` cannot read
/// it as a variable.
pub(crate) fn unit_command(exec: &[String]) -> Vec<String> {
    let mut a = vec![
        ENV.to_owned(),
        "-i".to_owned(),
        format!("PATH={CHILD_PATH}"),
        format!("LC_ALL={CHILD_LOCALE}"),
    ];
    a.extend(exec.iter().cloned());
    a
}

/// Submits the unit. `true` only if `systemd-run` said it queued it.
/// `systemd-run --no-block` returns once the unit exists and its start job
/// is queued, so this is short.
pub(crate) fn submit(id: &str, exec: &[String]) -> bool {
    let mut c = command(SYSTEMD_RUN);
    c.args(submit_args(id, exec));
    matches!(run_bounded(c, Duration::from_secs(60), false), Some((s, _)) if s.success())
}

/// A unit as `systemctl show` saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Unit {
    pub load: String,
    pub active: String,
    pub cgroup: String,
}

impl Unit {
    pub(crate) fn loaded(&self) -> bool {
        self.load == "loaded"
    }

    /// DESIGN 14.4: not loaded, or inactive with an empty control group.
    pub(crate) fn gone(&self) -> bool {
        !self.loaded()
            || (matches!(self.active.as_str(), "inactive" | "failed") && self.cgroup.is_empty())
    }
}

/// How long a request's unit is asked about again while systemd does not
/// answer: it refuses connections while it re-executes itself, as an
/// upgrade of systemd or the C library makes it do.
const MANAGER_WAIT: Duration =
    Duration::from_secs(if cfg!(feature = "test-hooks") { 2 } else { 10 });
const MANAGER_RETRY: Duration = Duration::from_millis(200);

pub(crate) fn show(id: &str) -> Result<Unit, Fail> {
    let deadline = Instant::now() + MANAGER_WAIT;
    loop {
        match show_once(id) {
            Err(_) if Instant::now() < deadline => std::thread::sleep(MANAGER_RETRY),
            answered => return answered,
        }
    }
}

fn show_once(id: &str) -> Result<Unit, Fail> {
    let mut c = command(SYSTEMCTL);
    c.args([
        "show",
        "--property=LoadState,ActiveState,ControlGroup",
        &unit_name(id),
    ]);
    let failed = || Fail::new(Refusal::UnitQueryFailed);
    let (status, out) = run_bounded(c, Duration::from_secs(30), true).ok_or_else(failed)?;
    if !status.success() {
        return Err(failed());
    }
    let text = String::from_utf8(out).map_err(|_| failed())?;
    let get = |k: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(k)?.strip_prefix('='))
            .map(str::to_owned)
    };
    Ok(Unit {
        load: get("LoadState").ok_or_else(failed)?,
        active: get("ActiveState").ok_or_else(failed)?,
        cgroup: get("ControlGroup").ok_or_else(failed)?,
    })
}

/// `systemctl daemon-reload` (PLAN Task 27 Part C2a: once after a stale
/// view), within 120 s (**designer's call**). `true` only if it succeeded.
pub(crate) fn daemon_reload() -> bool {
    let mut c = command(SYSTEMCTL);
    c.arg("daemon-reload");
    matches!(run_bounded(c, Duration::from_secs(120), false), Some((s, _)) if s.success())
}

/// `systemctl stop` on the request's unit. Called without the lock, so
/// the unit's `record-result` step can take it. Its answer is not used:
/// the state and the unit say what happened.
pub(crate) fn stop(id: &str) {
    let mut c = command(SYSTEMCTL);
    c.args(["stop", &unit_name(id)]);
    let _ = run_bounded(c, Duration::from_secs(300), false);
}
