//! Spawning a child in its own process group with bounded output and a
//! timeout that kills the whole group, as does a caller that stops
//! awaiting it before it ends.

use std::process::Stdio;
use std::time::Duration;

use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

use super::{CmdOutput, STREAM_STDERR_LIMIT, StreamExit, StreamIo, TransportError};

async fn read_capped<R: AsyncRead + Unpin>(
    mut r: R,
    limit: usize,
) -> Result<Vec<u8>, TransportError> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let n = r
            .read(&mut chunk)
            .await
            .map_err(|e| TransportError::Io(e.to_string()))?;
        if n == 0 {
            return Ok(buf);
        }
        if buf.len() + n > limit {
            return Err(TransportError::OutputTooLarge);
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

fn kill_group(pid: Option<u32>) {
    if let Some(pid) = pid.and_then(|p| i32::try_from(p).ok()) {
        // The group may already be gone; nothing else to do then.
        let _ = killpg(Pid::from_raw(pid), Signal::SIGKILL);
    }
}

struct Group(Option<u32>);

impl Group {
    fn ended(mut self) {
        self.0 = None;
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        kill_group(self.0.take());
    }
}

/// Runs `cmd`; `input`, if any, is written to its standard input, which
/// is then closed. Otherwise standard input is `/dev/null`.
pub(crate) async fn run(
    mut cmd: Command,
    input: Option<Vec<u8>>,
    limit: usize,
    timeout: Duration,
    program_path: Option<String>,
) -> Result<CmdOutput, TransportError> {
    cmd.stdin(if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .process_group(0)
    .kill_on_drop(true);
    let mut child = cmd.spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => TransportError::NotFound,
        std::io::ErrorKind::PermissionDenied => TransportError::PermissionDenied,
        _ => TransportError::Io(e.to_string()),
    })?;
    let pid = child.id();
    let group = Group(pid);
    let stdin = child.stdin.take();
    let stdout = child.stdout.take().expect("piped");
    let stderr = child.stderr.take().expect("piped");
    let feed = async move {
        if let (Some(mut w), Some(input)) = (stdin, input) {
            // A child that exits without reading it all is not an error
            // here: its status says what happened.
            let _ = w.write_all(&input).await;
            let _ = w.shutdown().await;
        }
        Ok::<_, TransportError>(())
    };
    let work = async {
        let ((), out, err) =
            tokio::try_join!(feed, read_capped(stdout, limit), read_capped(stderr, limit))?;
        let status = child
            .wait()
            .await
            .map_err(|e| TransportError::Io(e.to_string()))?;
        Ok::<_, TransportError>(CmdOutput {
            code: status.code(),
            stdout: String::from_utf8_lossy(&out).into_owned(),
            stderr: String::from_utf8_lossy(&err).into_owned(),
            program_path,
        })
    };
    let done = tokio::time::timeout(timeout, work).await;
    group.ended();
    match done {
        Ok(Ok(out)) => Ok(out),
        Ok(Err(e)) => {
            kill_group(pid);
            Err(e)
        }
        Err(_) => {
            kill_group(pid);
            Err(TransportError::Timeout)
        }
    }
}

/// Runs `cmd` with `input` streamed to its standard input and its standard
/// output streamed to `output`, at most `limit` bytes; standard error kept
/// up to [`STREAM_STDERR_LIMIT`]. A program that stops reading its input
/// is not an error here (its status says what happened); an `output` that
/// stops taking bytes, or more than `limit` of them, stops the program.
pub(crate) async fn run_stream(
    mut cmd: Command,
    io: StreamIo,
    timeout: Duration,
) -> Result<StreamExit, TransportError> {
    let StreamIo {
        mut input,
        mut output,
        limit,
    } = io;
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    let mut child = cmd.spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => TransportError::NotFound,
        std::io::ErrorKind::PermissionDenied => TransportError::PermissionDenied,
        _ => TransportError::Io(e.to_string()),
    })?;
    let pid = child.id();
    let group = Group(pid);
    let mut stdin = child.stdin.take().expect("piped");
    let mut stdout = child.stdout.take().expect("piped");
    let stderr = child.stderr.take().expect("piped");
    let feed = async move {
        let _ = tokio::io::copy(&mut input, &mut stdin).await;
        let _ = stdin.shutdown().await;
        drop(stdin);
        drop(input);
        Ok::<_, TransportError>(())
    };
    let pump = async move {
        let io = |e: std::io::Error| TransportError::Io(e.to_string());
        let mut buf = vec![0u8; 64 * 1024];
        let mut n = 0u64;
        loop {
            let k = stdout.read(&mut buf).await.map_err(io)?;
            if k == 0 {
                break;
            }
            n += k as u64;
            if n > limit {
                return Err(TransportError::OutputTooLarge);
            }
            output.write_all(&buf[..k]).await.map_err(io)?;
        }
        output.shutdown().await.map_err(io)?;
        drop(output);
        Ok::<_, TransportError>(())
    };
    let work = async {
        let ((), (), err) = tokio::try_join!(feed, pump, read_capped(stderr, STREAM_STDERR_LIMIT))?;
        let status = child
            .wait()
            .await
            .map_err(|e| TransportError::Io(e.to_string()))?;
        Ok::<_, TransportError>(StreamExit {
            code: status.code(),
            stderr: String::from_utf8_lossy(&err).into_owned(),
        })
    };
    let done = tokio::time::timeout(timeout, work).await;
    group.ended();
    match done {
        Ok(Ok(out)) => Ok(out),
        Ok(Err(e)) => {
            kill_group(pid);
            Err(e)
        }
        Err(_) => {
            kill_group(pid);
            Err(TransportError::Timeout)
        }
    }
}
