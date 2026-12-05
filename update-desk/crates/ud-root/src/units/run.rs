//! Running the unit check's fixed programs (`dpkg-query`, `dpkg-deb`,
//! `systemctl`): the fixed environment of [`crate::systemd::command`]
//! (empty but for `PATH` and `LC_ALL`, standard input from `/dev/null`,
//! standard error discarded), a time bound after which the program is
//! killed, and standard output either capped or streamed into a reader
//! that bounds what it reads.

use std::io::Read;
use std::process::{ChildStdout, ExitStatus, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunError {
    /// It could not be started.
    Start,
    /// It ran past its bound and was killed.
    Timeout,
    /// Its output exceeded the cap.
    TooLarge,
}

/// Runs `program args…` and hands its standard output to `f` on a thread
/// of its own. Returns the exit status and what `f` returned, once both
/// are done; kills the program at `limit`. If `f` stops reading early, the
/// pipe is closed when it returns, so a program still writing ends.
pub(crate) fn stream<T: Send + 'static>(
    program: &str,
    args: &[String],
    limit: Duration,
    f: impl FnOnce(&mut ChildStdout) -> T + Send + 'static,
) -> Result<(ExitStatus, T), RunError> {
    // Review P330-3 and P331-5: the bound is fixed before the spawn, within
    // the judgement's budget when one is in force; nothing is started with
    // nothing left of it. It covers the output and the exit alike.
    let bound = crate::budget::cap(limit);
    if bound.is_zero() {
        return Err(RunError::Timeout);
    }
    let deadline = Instant::now() + bound;
    let mut c = crate::systemd::command(program);
    c.args(args).stdout(Stdio::piped());
    let mut child = c.spawn().map_err(|_| RunError::Start)?;
    let Some(mut out) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(RunError::Start);
    };
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let v = f(&mut out);
        drop(out);
        let _ = tx.send(v);
    });
    let mut got: Option<T> = None;
    let mut status: Option<ExitStatus> = None;
    loop {
        if got.is_none() {
            match rx.try_recv() {
                Ok(v) => got = Some(v),
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(RunError::Start);
                }
            }
        }
        if status.is_none() {
            match child.try_wait() {
                Ok(Some(s)) => status = Some(s),
                Ok(None) => {}
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(RunError::Start);
                }
            }
        }
        if let (Some(_), Some(_)) = (&got, &status) {
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(RunError::Timeout);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    match (status, got) {
        (Some(s), Some(v)) => Ok((s, v)),
        _ => Err(RunError::Start),
    }
}

/// Runs `program args…` keeping at most `cap` bytes of its standard
/// output; more is [`RunError::TooLarge`].
pub(crate) fn capture(
    program: &str,
    args: &[String],
    cap: usize,
    limit: Duration,
) -> Result<(ExitStatus, Vec<u8>), RunError> {
    let (status, out) = stream(program, args, limit, move |o| {
        let mut v = Vec::new();
        o.take(cap as u64 + 1).read_to_end(&mut v).map(|_| v)
    })?;
    let out = out.map_err(|_| RunError::Start)?;
    if out.len() > cap {
        return Err(RunError::TooLarge);
    }
    Ok((status, out))
}
