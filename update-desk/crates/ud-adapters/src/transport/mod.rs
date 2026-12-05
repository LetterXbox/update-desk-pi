//! Running argv on a host without a shell (DESIGN 3.1).

mod fake;
mod local;
mod process;
mod ssh;

use std::time::Duration;

use async_trait::async_trait;
use ud_core::hosts::HostSpec;

pub use fake::FakeTransport;
pub use local::LocalTransport;
pub(crate) use ssh::client_proxy as ssh_client_proxy;
pub(crate) use ssh::fixed_options as ssh_fixed_options;
pub(crate) use ssh::identity_option as ssh_identity_option;
pub(crate) use ssh::mux_probe_argv as ssh_mux_probe_argv;
pub use ssh::{SshTransport, enroll_argv, known_hosts_option, remote_command, ssh_argv};

/// The fixed environment a probe or step runs with. Nothing else from the
/// Update Desk process reaches the child.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixedEnv {
    pub path: String,
    pub lang: String,
    pub home: Option<String>,
}

impl FixedEnv {
    pub const STANDARD_PATH: &'static str = "/usr/local/bin:/usr/bin:/bin";

    pub fn standard(home: Option<&str>) -> Self {
        FixedEnv {
            path: Self::STANDARD_PATH.into(),
            lang: "C.UTF-8".into(),
            home: home.map(str::to_owned),
        }
    }

    pub(crate) fn vars(&self) -> Vec<(&'static str, &str)> {
        let mut v = vec![("PATH", self.path.as_str()), ("LANG", self.lang.as_str())];
        if let Some(h) = &self.home {
            v.push(("HOME", h.as_str()));
        }
        v
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CmdOutput {
    /// Exit code; `None` if killed by a signal.
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    /// The resolved executable, when the transport knows it.
    pub program_path: Option<String>,
}

/// What a streamed run ([`Transport::run_stream`]) ended with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamExit {
    /// Exit code; `None` if killed by a signal.
    pub code: Option<i32>,
    pub stderr: String,
}

/// A streamed run's standard input.
pub type StreamIn = Box<dyn tokio::io::AsyncRead + Send + Unpin>;
/// Where a streamed run's standard output goes.
pub type StreamOut = Box<dyn tokio::io::AsyncWrite + Send + Unpin>;

/// A streamed run's two ends and the most bytes of output it may give.
pub struct StreamIo {
    pub input: StreamIn,
    pub output: StreamOut,
    pub limit: u64,
}

/// The most standard error a streamed run keeps.
pub const STREAM_STDERR_LIMIT: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TransportError {
    #[error("program not found")]
    NotFound,
    #[error("permission denied")]
    PermissionDenied,
    #[error("timed out")]
    Timeout,
    #[error("output exceeded the limit")]
    OutputTooLarge,
    #[error("could not connect: {0}")]
    Connect(String),
    #[error("host key verification failed")]
    HostKey,
    #[error("authentication denied")]
    AuthDenied,
    #[error("refused before running: {0}")]
    Refused(String),
    #[error("transport I/O: {0}")]
    Io(String),
}

#[async_trait]
pub trait Transport: Send + Sync {
    /// Runs `argv` on `dest` with exactly `env`, capturing at most `limit`
    /// bytes of each output stream, within `timeout`.
    async fn run(
        &self,
        dest: &HostSpec,
        argv: &[String],
        env: &FixedEnv,
        limit: usize,
        timeout: Duration,
    ) -> Result<CmdOutput, TransportError>;

    /// As [`Transport::run`], with `input` on the program's standard
    /// input. Used to stage and to ask the read helper (DESIGN 3.7.0).
    async fn run_with_input(
        &self,
        dest: &HostSpec,
        argv: &[String],
        env: &FixedEnv,
        input: &[u8],
        limit: usize,
        timeout: Duration,
    ) -> Result<CmdOutput, TransportError> {
        let _ = (dest, argv, env, input, limit, timeout);
        Err(TransportError::Refused(
            "this transport cannot pass input to a program".into(),
        ))
    }

    /// Runs `argv` on `dest` with `io.input` streamed to its standard
    /// input and its standard output streamed to `io.output`, at most
    /// `io.limit` bytes of it (more is [`TransportError::OutputTooLarge`]); standard error is
    /// kept up to [`STREAM_STDERR_LIMIT`]; all within `timeout`. Both ends
    /// are dropped once the program ends, so the reader of `output`'s other
    /// end sees its end. The account helper's bounded stream (DESIGN 14.5
    /// *As built (PLAN Task 28 Part B2)*): backup bytes and restore input,
    /// which never pass through a [`CmdOutput`].
    async fn run_stream(
        &self,
        dest: &HostSpec,
        argv: &[String],
        env: &FixedEnv,
        io: StreamIo,
        timeout: Duration,
    ) -> Result<StreamExit, TransportError> {
        let _ = (dest, argv, env, io, timeout);
        Err(TransportError::Refused(
            "this transport cannot stream to a program".into(),
        ))
    }

    /// Stages the read helper `build` on `dest` (DESIGN 3.7.0, review
    /// P89-C9): written by standard input to
    /// `~/.cache/update-desk/helper/<sha256>/`, a private directory, then
    /// its hash checked with the registry's `hash` program for the
    /// build's platform. Not the update-artifact staging of DESIGN 4.2.
    async fn stage_helper(
        &self,
        dest: &HostSpec,
        build: &crate::helper::HelperBuild,
        env: &FixedEnv,
        timeout: Duration,
    ) -> Result<crate::helper::StagedHelper, crate::helper::HelperError> {
        crate::helper::stage(self, dest, build, env, timeout).await
    }

    /// Asked immediately before a request this transport's caller would
    /// send is answered in the desk's own process instead (the read
    /// contract on a local Linux host, [`crate::helper::ask`]), which
    /// starts no command. Every transport admits it; the admission wrapper
    /// of a run's account read ([`crate::admission::AdmittedTransport`])
    /// asks the run's Stop check, as it does before each command (review
    /// P273-C1). That wrapper is always the outermost transport, so a
    /// transport that forwards to another need not forward this.
    fn admit_in_process(&self) -> Result<(), TransportError> {
        Ok(())
    }

    /// Review P329's ruling (a), the coordinator's follow-up: what this
    /// transport noted since it was last asked, for the run's record (a
    /// run's SSH commands that could not share one connection), each
    /// once. Empty for every transport that notes nothing.
    fn take_events(&self) -> Vec<TransportEvent> {
        Vec::new()
    }
}

/// Something a transport noted about how it reached a host, for the run's
/// record ([`Transport::take_events`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportEvent {
    /// The login it is about: `<user>@<host id>`.
    pub login: String,
    /// What happened, as one clause.
    pub what: String,
}

/// Routes each destination to the local or SSH transport.
pub struct HostTransport {
    pub local: Box<dyn Transport>,
    /// `None` when the SSH compatibility check failed or `ssh` is missing.
    pub ssh: Option<Box<dyn Transport>>,
}

#[async_trait]
impl Transport for HostTransport {
    async fn run(
        &self,
        dest: &HostSpec,
        argv: &[String],
        env: &FixedEnv,
        limit: usize,
        timeout: Duration,
    ) -> Result<CmdOutput, TransportError> {
        match (&dest.transport, &self.ssh) {
            (ud_core::hosts::Transport::Local, _) => {
                self.local.run(dest, argv, env, limit, timeout).await
            }
            (ud_core::hosts::Transport::Ssh { .. }, Some(ssh)) => {
                ssh.run(dest, argv, env, limit, timeout).await
            }
            (ud_core::hosts::Transport::Ssh { .. }, None) => Err(TransportError::Refused(
                "SSH transport is unavailable on this installation".into(),
            )),
        }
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
        match (&dest.transport, &self.ssh) {
            (ud_core::hosts::Transport::Local, _) => {
                self.local
                    .run_with_input(dest, argv, env, input, limit, timeout)
                    .await
            }
            (ud_core::hosts::Transport::Ssh { .. }, Some(ssh)) => {
                ssh.run_with_input(dest, argv, env, input, limit, timeout)
                    .await
            }
            (ud_core::hosts::Transport::Ssh { .. }, None) => Err(TransportError::Refused(
                "SSH transport is unavailable on this installation".into(),
            )),
        }
    }

    async fn run_stream(
        &self,
        dest: &HostSpec,
        argv: &[String],
        env: &FixedEnv,
        io: StreamIo,
        timeout: Duration,
    ) -> Result<StreamExit, TransportError> {
        match (&dest.transport, &self.ssh) {
            (ud_core::hosts::Transport::Local, _) => {
                self.local.run_stream(dest, argv, env, io, timeout).await
            }
            (ud_core::hosts::Transport::Ssh { .. }, Some(ssh)) => {
                ssh.run_stream(dest, argv, env, io, timeout).await
            }
            (ud_core::hosts::Transport::Ssh { .. }, None) => Err(TransportError::Refused(
                "SSH transport is unavailable on this installation".into(),
            )),
        }
    }

    fn take_events(&self) -> Vec<TransportEvent> {
        let mut e = self.local.take_events();
        if let Some(ssh) = &self.ssh {
            e.extend(ssh.take_events());
        }
        e
    }
}
