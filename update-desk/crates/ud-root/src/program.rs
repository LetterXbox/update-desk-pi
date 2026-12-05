//! Running one of Part D2b's fixed programs (`npm` under `node`, `docker`)
//! from a step: the fixed environment ([`crate::systemd::command`]: an
//! empty one but for `PATH` and `LC_ALL`, standard input from `/dev/null`,
//! the working directory `/`), mutation output to the unit's log, or
//! captured standard output with standard error suppressed. Captured
//! output is **never echoed** (**designer's call**: `docker compose config`
//! prints the effective configuration with its variables interpolated,
//! which may hold secrets the log must not show), under a time bound that
//! kills the program when it is passed.

use std::io::Read;
use std::process::Stdio;
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Why a program gave no result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ran {
    /// It could not start, or its output could not be read.
    Start,
    /// It ran past its bound, and was killed.
    Timeout,
    /// It exited with a failure.
    Failed,
    /// Its captured output exceeded the cap.
    TooLarge,
}

/// How long, once the program has exited, its pipe may stay open (a child
/// it left behind may hold it).
const PIPE_GRACE: Duration = Duration::from_secs(5);

/// Runs `program args…`; with `capture`, its standard output (at most
/// that many bytes) is returned, else it goes to the log and nothing is.
pub(crate) fn run(
    program: &str,
    args: &[String],
    capture: Option<usize>,
    limit: Duration,
) -> Result<Vec<u8>, Ran> {
    // Review P330-3 and P331-5: the bound is fixed before the program is
    // spawned, within the judgement's budget when one is in force, and it
    // covers collecting the output too: nothing is started with nothing
    // left of it.
    let bound = crate::budget::cap(limit);
    if bound.is_zero() {
        return Err(Ran::Timeout);
    }
    let deadline = Instant::now() + bound;
    let mut c = crate::systemd::command(program);
    c.args(args).stderr(if capture.is_some() {
        Stdio::null()
    } else {
        Stdio::inherit()
    });
    c.stdout(if capture.is_some() {
        Stdio::piped()
    } else {
        Stdio::inherit()
    });
    let mut child = c.spawn().map_err(|_| Ran::Start)?;
    let (tx, rx) = mpsc::channel();
    if let (Some(cap), Some(o)) = (capture, child.stdout.take()) {
        std::thread::spawn(move || {
            let mut v = Vec::new();
            let r = o.take(cap as u64 + 1).read_to_end(&mut v).map(|_| v);
            let _ = tx.send(r);
        });
    }
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Ran::Timeout);
            }
        }
    };
    let out = match capture {
        Some(cap) => {
            let v = rx
                .recv_timeout(PIPE_GRACE.min(deadline.saturating_duration_since(Instant::now())))
                .map_err(|_| Ran::Start)?
                .map_err(|_| Ran::Start)?;
            if v.len() > cap {
                return Err(Ran::TooLarge);
            }
            v
        }
        None => Vec::new(),
    };
    if status.success() {
        Ok(out)
    } else {
        Err(Ran::Failed)
    }
}
