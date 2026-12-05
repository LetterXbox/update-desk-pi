use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use async_trait::async_trait;
use tokio::process::Command;
use ud_core::hosts::{HostSpec, Transport as HostTransport};

use super::{CmdOutput, FixedEnv, StreamExit, StreamIo, Transport, TransportError, process};

/// Runs argv directly (no shell) with a cleared environment.
#[derive(Debug, Default, Clone, Copy)]
pub struct LocalTransport;

/// Resolves `program` through the fixed PATH, as the child would.
pub(crate) fn resolve(program: &str, path: &str) -> Option<String> {
    if program.contains('/') {
        return Some(program.to_owned());
    }
    path.split(':')
        .filter(|d| d.starts_with('/'))
        .map(|d| Path::new(d).join(program))
        .find(|p| {
            p.metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
        .map(|p| p.to_string_lossy().into_owned())
}

#[async_trait]
impl Transport for LocalTransport {
    async fn run(
        &self,
        dest: &HostSpec,
        argv: &[String],
        env: &FixedEnv,
        limit: usize,
        timeout: Duration,
    ) -> Result<CmdOutput, TransportError> {
        local_run(dest, argv, env, None, limit, timeout).await
    }

    async fn run_with_input(
        &self,
        dest: &HostSpec,
        argv: &[String],
        env: &FixedEnv,
        input: &[u8],
        limit: usize,
        timeout: Duration,
    ) -> Result<CmdOutput, TransportError> {
        local_run(dest, argv, env, Some(input.to_vec()), limit, timeout).await
    }

    async fn run_stream(
        &self,
        dest: &HostSpec,
        argv: &[String],
        env: &FixedEnv,
        io: StreamIo,
        timeout: Duration,
    ) -> Result<StreamExit, TransportError> {
        let (cmd, _) = local_command(dest, argv, env)?;
        process::run_stream(cmd, io, timeout).await
    }
}

/// The command `argv` names on the local host, its program resolved
/// through the fixed PATH, with exactly `env`, from `/`.
fn local_command(
    dest: &HostSpec,
    argv: &[String],
    env: &FixedEnv,
) -> Result<(Command, String), TransportError> {
    if dest.transport != HostTransport::Local {
        return Err(TransportError::Refused("not a local host".into()));
    }
    let (program, args) = argv
        .split_first()
        .ok_or_else(|| TransportError::Refused("empty argv".into()))?;
    let exe = match resolve(program, &env.path) {
        Some(p) => p,
        None => {
            // Distinguish "present but not executable" from "absent".
            let present = env
                .path
                .split(':')
                .filter(|d| d.starts_with('/'))
                .any(|d| Path::new(d).join(program).is_file());
            return Err(if present {
                TransportError::PermissionDenied
            } else {
                TransportError::NotFound
            });
        }
    };
    let mut cmd = Command::new(&exe);
    // Always from `/`: a working directory the account can write to
    // (its home) lets interpreters import local modules, so that even a
    // registry argv such as `python3 -m pip` could run planted code.
    cmd.args(args).env_clear().envs(env.vars()).current_dir("/");
    Ok((cmd, exe))
}

async fn local_run(
    dest: &HostSpec,
    argv: &[String],
    env: &FixedEnv,
    input: Option<Vec<u8>>,
    limit: usize,
    timeout: Duration,
) -> Result<CmdOutput, TransportError> {
    let (cmd, exe) = local_command(dest, argv, env)?;
    process::run(cmd, input, limit, timeout, Some(exe)).await
}
