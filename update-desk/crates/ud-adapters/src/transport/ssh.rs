//! The system `ssh` client with a fixed, self-built argv (DESIGN 3.1).

use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use tokio::process::Command;
use ud_core::hosts::{HostSpec, Transport as HostTransport, validate_user};

use super::local::resolve;
use super::{CmdOutput, FixedEnv, StreamExit, StreamIo, Transport, TransportError, process};
use crate::ssh_compat::{SshCompatError, ssh_compat_check};

/// The `-o` options every connection uses, in order. `ssh_compat` checks
/// that the installed client honours each of them.
pub(crate) fn fixed_options(known_hosts: &Path) -> Vec<String> {
    [
        "IdentitiesOnly=yes".to_owned(),
        "IdentityAgent=none".to_owned(),
        "BatchMode=yes".to_owned(),
        "StrictHostKeyChecking=yes".to_owned(),
        format!("UserKnownHostsFile={}", known_hosts.display()),
        "GlobalKnownHostsFile=none".to_owned(),
        "ProxyCommand=none".to_owned(),
        "ProxyJump=none".to_owned(),
        "ControlMaster=no".to_owned(),
        "ControlPath=none".to_owned(),
        "ForwardAgent=no".to_owned(),
        "ClearAllForwardings=yes".to_owned(),
        "PermitLocalCommand=no".to_owned(),
        "ConnectTimeout=8".to_owned(),
    ]
    .into()
}

/// POSIX single-quoting of one word.
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The remote command string: `cd /`, a fixed `env -i` prefix, then each
/// argv element single-quoted. Parameters never reach the remote shell
/// unquoted. The login shell starts in the account's home, which must not
/// be the working directory (see the local transport).
pub fn remote_command(env: &FixedEnv, argv: &[String]) -> String {
    let mut parts = vec![
        "cd".to_owned(),
        "/".to_owned(),
        "&&".to_owned(),
        "env".to_owned(),
        "-i".to_owned(),
        quote(&format!("PATH={}", env.path)),
        quote(&format!("LANG={}", env.lang)),
        // The remote account's own home, expanded by its login shell.
        "HOME=\"$HOME\"".to_owned(),
    ];
    parts.extend(argv.iter().map(|a| quote(a)));
    parts.join(" ")
}

/// The full `ssh` argv (without the program) for `dest`. Re-validates the
/// destination so a hand-built `HostSpec` cannot inject options.
pub fn ssh_argv(
    dest: &HostSpec,
    known_hosts: &Path,
    remote: &str,
) -> Result<Vec<String>, TransportError> {
    argv_with(dest, known_hosts, "yes", Some(remote), None)
}

/// Review P329's ruling (a): how a command reaches a host through one
/// connection, or how that connection is opened.
#[derive(Debug, Clone, Copy)]
enum Mux<'a> {
    /// A command over the master at this socket (`ControlMaster=no`). Review
    /// P330-8: with no route of its own: where `ssh` would connect directly
    /// because the socket did not answer, its `ProxyCommand` is
    /// [`client_proxy`] with the command's own random token, which connects
    /// nowhere and says so, so a command that could not attach fails
    /// observably, before anything reaches the host.
    Client(&'a Path, &'a str),
    /// The master itself: `ControlMaster=yes` on this socket, `-N`, no
    /// command of its own, in the foreground (review P330-9: no `-f`, no
    /// `ControlPersist`): the transport's own child, which it ends and
    /// reaps.
    Master(&'a Path),
}

/// Review P330-8: what a run's command over a master names as its
/// `ProxyCommand`. `ssh` runs it only when the command could not attach to
/// the master; it writes [`attach_marker`]`(token)` and connects nowhere.
/// The token is the command's own, random, on the desk's command line
/// only: a remote program cannot write it, so it cannot pass its own
/// failure off as one that sent nothing and have itself run again.
pub(crate) fn client_proxy(token: &str) -> String {
    format!("/bin/sh -c 'echo {} >&2; exit 1'", attach_marker(token))
}
/// What [`client_proxy`] writes: a command that did not attach, nothing
/// sent.
fn attach_marker(token: &str) -> String {
    format!("ud-mux-not-attached-{token}")
}
/// A command's attach token: 16 random hex digits.
fn attach_token() -> Result<String, TransportError> {
    let mut b = [0u8; 8];
    getrandom::fill(&mut b).map_err(|_| TransportError::Io("no random token".into()))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// The longest control socket path used (a Unix socket's own limit is
/// 108 bytes; `ssh` adds a suffix while it binds).
const MUX_PATH_MAX: usize = 90;

/// The run transport's master (`master`) or client argv for `dest` on
/// `socket`, without a command, for the compatibility check's `ssh -G`
/// (the coordinator's follow-up to P329's ruling (a)): the very options
/// the transport gives, so the check sees what the transport sends.
pub(crate) fn mux_probe_argv(
    dest: &HostSpec,
    known_hosts: &Path,
    socket: &Path,
    master: bool,
    token: &str,
) -> Result<Vec<String>, TransportError> {
    let mux = if master {
        Mux::Master(socket)
    } else {
        Mux::Client(socket, token)
    };
    argv_with(dest, known_hosts, "yes", None, Some(mux))
}

/// The enrollment variant (DESIGN 3.1): identical options except
/// `StrictHostKeyChecking=accept-new`, pointed at a temporary file.
pub fn enroll_argv(
    dest: &HostSpec,
    temp_known_hosts: &Path,
    remote: &str,
) -> Result<Vec<String>, TransportError> {
    argv_with(dest, temp_known_hosts, "accept-new", Some(remote), None)
}

fn argv_with(
    dest: &HostSpec,
    known_hosts: &Path,
    strict: &str,
    remote: Option<&str>,
    mux: Option<Mux<'_>>,
) -> Result<Vec<String>, TransportError> {
    let HostTransport::Ssh {
        user,
        host,
        port,
        identity,
    } = &dest.transport
    else {
        return Err(TransportError::Refused("not an SSH host".into()));
    };
    let host = host.argv_form();
    if host.is_empty()
        || host.starts_with('-')
        || host.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(TransportError::Refused("invalid host name".into()));
    }
    validate_user(user).map_err(|_| TransportError::Refused("invalid user".into()))?;
    if *port == 0 {
        return Err(TransportError::Refused("invalid port".into()));
    }
    let mut a: Vec<String> = vec!["-F".into(), "none".into(), "-p".into(), port.to_string()];
    if let Some(i) = identity {
        a.push("-o".into());
        a.push(format!("IdentityFile={}", identity_option(i)?));
    }
    // `ssh` takes the first value given for an option, so a run's
    // multiplexing replaces the fixed `ControlMaster` and `ControlPath`.
    let socket = |p: &Path| -> Result<String, TransportError> {
        known_hosts_option(p).map_err(|_| TransportError::Refused("invalid control socket".into()))
    };
    for o in fixed_options(known_hosts) {
        a.push("-o".into());
        a.push(match (o.as_str(), mux) {
            ("StrictHostKeyChecking=yes", _) => format!("StrictHostKeyChecking={strict}"),
            ("ControlMaster=no", Some(Mux::Master(_))) => "ControlMaster=yes".into(),
            ("ProxyCommand=none", Some(Mux::Client(_, token))) => {
                format!("ProxyCommand={}", client_proxy(token))
            }
            ("ControlPath=none", Some(Mux::Client(p, _) | Mux::Master(p))) => {
                format!("ControlPath={}", socket(p)?)
            }
            _ => o,
        });
    }
    if let Some(Mux::Master(_)) = mux {
        // A master whose connection died without a word ends after about
        // 45 s (three keepalives unanswered), so the commands after it
        // connect again rather than wait on it.
        a.extend([
            "-o".into(),
            "ServerAliveInterval=15".into(),
            "-o".into(),
            "ServerAliveCountMax=3".into(),
            "-N".into(),
        ]);
    }
    a.extend(["-l".into(), user.clone(), "--".into(), host]);
    if let Some(r) = remote {
        a.push(r.to_owned());
    }
    Ok(a)
}

/// An explicit identity as `ssh` must be given it so that it can never
/// fall back to another key (review P206-C2). OpenSSH's `-i` checks the
/// file when it parses its arguments and, if the file is not there, warns
/// and drops it; with no identity file left it then offers its default
/// ones (`~/.ssh/id_rsa`, `id_ecdsa`, `id_ed25519`, ...), and
/// `IdentitiesOnly=yes` does not exclude those, so another key authorized
/// for the same account could run the command. `-o IdentityFile=<path>` is
/// added to the identity list whether or not the file exists, and any
/// configured identity file replaces the defaults; with `-F none` no
/// configuration file adds one, and with `IdentityAgent=none` no agent
/// does. A missing or unreadable private key then fails the connection.
/// (Seen with `ssh -G` on OpenSSH 10.0: `-i` to a missing file lists the
/// defaults, `-o IdentityFile=` to it lists only that file.)
///
/// The value goes through `ssh`'s configuration-line parser, which splits
/// on white space and treats quotes and backslashes specially, and `ssh`
/// expands `%` tokens and `${VAR}` in it when it loads the key: so a path
/// holding any of these is refused, since the key `ssh` loaded would not
/// be the one whose public key the desk checked
/// (`capability::login_key_id`). The desk applies the same check before
/// it admits a command or runs a pre-start check
/// (`capability::login_identity_present`, review P208), so a path refused
/// here never reaches the ledger.
pub(crate) fn identity_option(i: &Path) -> Result<String, TransportError> {
    let refused = || {
        TransportError::Refused(
            "identity path must be absolute, without white space, quotes, backslashes, % or $"
                .into(),
        )
    };
    let s = i.to_str().ok_or_else(refused)?;
    if !i.is_absolute()
        || s.chars().any(|c| {
            c.is_whitespace() || c.is_control() || matches!(c, '"' | '\'' | '\\' | '%' | '$')
        })
    {
        return Err(refused());
    }
    Ok(s.to_owned())
}

/// Whether `p` can be given to `UserKnownHostsFile` as exactly that one
/// file (review P216-C4): OpenSSH reads the value as a white-space
/// separated list of files and expands `%` tokens, `${VAR}` and a leading
/// `~` in each, so a path holding white space would make `ssh` trust
/// whatever keys other files supplied. Refused as [`identity_option`]
/// refuses an identity path (absolute only; no white space, control
/// characters, quotes, backslashes, `%` or `$`), and `~` too. The pinned
/// `known_hosts` of a clicked item's run is checked with it before its
/// transport is made.
pub fn known_hosts_option(p: &Path) -> Result<String, TransportError> {
    let refused = || {
        TransportError::Refused(
            "a known_hosts path must be absolute, without white space, quotes, backslashes, \
             %, $ or ~"
                .into(),
        )
    };
    let s = p.to_str().ok_or_else(refused)?;
    if !p.is_absolute()
        || s.chars().any(|c| {
            c.is_whitespace() || c.is_control() || matches!(c, '"' | '\'' | '\\' | '%' | '$' | '~')
        })
    {
        return Err(refused());
    }
    Ok(s.to_owned())
}

#[derive(Debug, Clone)]
pub struct SshTransport {
    ssh: PathBuf,
    known_hosts: PathBuf,
    /// Environment for the local `ssh` process itself.
    local_env: FixedEnv,
    /// Review P329's ruling (a): a run's commands go over one connection
    /// per destination (`ssh`'s multiplexing), so that the run opens no
    /// new login session on the host while a guarded unit action runs;
    /// its socket sits in the directory of the run's pinned
    /// `known_hosts`, the desk's private state directory. Off for every
    /// other transport.
    mux: bool,
    /// One master opened at a time; and what the masters left
    /// ([`MuxState`]).
    mux_start: std::sync::Arc<tokio::sync::Mutex<()>>,
    mux_opened: std::sync::Arc<std::sync::Mutex<MuxState>>,
}

/// A multiplexed transport's state (review P329's ruling (a)).
#[derive(Debug, Default)]
struct MuxState {
    /// Review P330-9: the masters this transport started, each its own
    /// foreground child, on its socket; ended and reaped by
    /// [`SshTransport::close_masters`].
    masters: Vec<(PathBuf, std::process::Child)>,
    /// The sockets whose master could not be opened, or whose command
    /// could not attach: their commands connect on their own for the rest
    /// of the transport's life, and no master is tried again.
    failed: std::collections::BTreeSet<PathBuf>,
    /// Review P330-8: the fallbacks in force, each once per login and
    /// reason, never drained: every run that shares the transport is
    /// shown them ([`Transport::take_events`]), and records each once.
    fallbacks: Vec<super::TransportEvent>,
}

impl SshTransport {
    /// The only way to obtain an SSH transport: `ssh` must pass
    /// [`ssh_compat_check`](crate::ssh_compat::ssh_compat_check), and the
    /// transport then runs exactly that executable.
    pub fn checked(
        ssh: PathBuf,
        known_hosts: PathBuf,
        local_env: FixedEnv,
    ) -> Result<Self, SshCompatError> {
        // One absolute path is checked and then run; a bare or relative
        // name could resolve to a different program at each step.
        if !ssh.is_absolute() {
            return Err(SshCompatError::NotAbsolute(ssh.display().to_string()));
        }
        ssh_compat_check(&ssh)?;
        Ok(SshTransport {
            ssh,
            known_hosts,
            local_env,
            mux: false,
            mux_start: std::sync::Arc::default(),
            mux_opened: std::sync::Arc::default(),
        })
    }

    /// Finds `ssh` on `local_env`'s PATH and checks it.
    pub fn find(local_env: &FixedEnv, known_hosts: PathBuf) -> Result<Self, SshCompatError> {
        let ssh = resolve("ssh", &local_env.path)
            .ok_or_else(|| SshCompatError::Spawn("ssh not found on the fixed PATH".into()))?;
        Self::checked(PathBuf::from(ssh), known_hosts, local_env.clone())
    }

    pub fn program(&self) -> &Path {
        &self.ssh
    }

    pub fn known_hosts(&self) -> &Path {
        &self.known_hosts
    }

    /// The same checked `ssh`, trusting only the keys in `known_hosts`
    /// (for probing a candidate key before it is published).
    pub fn with_known_hosts(&self, known_hosts: PathBuf) -> Self {
        SshTransport {
            known_hosts,
            mux: false,
            mux_start: std::sync::Arc::default(),
            mux_opened: std::sync::Arc::default(),
            ..self.clone()
        }
    }

    /// Review P329's ruling (a): this transport's commands to a host go
    /// over one master connection per login, opened by the first and
    /// ended with the transport ([`SshTransport::close_masters`]).
    pub fn with_mux(&self) -> Self {
        SshTransport {
            mux: true,
            mux_start: std::sync::Arc::default(),
            mux_opened: std::sync::Arc::default(),
            ..self.clone()
        }
    }

    /// Review P329's ruling (a) and P330-9: ends the masters this
    /// transport started, when its run is done with it, so that no master
    /// outlives the transport: each is asked to exit (`ssh -O exit` on its
    /// socket), waited for (5 s), killed if it has not exited, and reaped;
    /// a socket file it left is removed. On threads of their own, so
    /// dropping the transport does not wait.
    pub fn close_masters(&self) {
        let masters = std::mem::take(
            &mut self
                .mux_opened
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .masters,
        );
        for (socket, mut child) in masters {
            let exit = self.exit_command(&socket);
            std::thread::spawn(move || {
                if let Some(mut exit) = exit
                    && let Ok(mut e) = exit.spawn()
                {
                    for _ in 0..20 {
                        if !matches!(e.try_wait(), Ok(None)) {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    let _ = e.kill();
                    let _ = e.wait();
                }
                reap(&mut child, Duration::from_secs(5));
                let _ = std::fs::remove_file(&socket);
            });
        }
    }

    /// Review P330-9 and P331-6: crash cleanup at start. A desk that died
    /// left its masters behind, some perhaps still opening (no socket yet).
    /// Before the desk admits any run, every earlier master is ended and
    /// verified gone, and only then is its socket removed:
    /// - every process of this user whose command line is a master's
    ///   (`ControlMaster=yes`) on a socket of this directory (`m-<16 hex>`
    ///   in the directory of the desk's `known_hosts`, its own state, which
    ///   one desk at a time holds) is killed (`SIGKILL`), opened or still
    ///   opening, and must be gone within 5 s;
    /// - each such socket is then probed: one nothing listens on (the
    ///   connection refused) is removed; one something still answers on,
    ///   or one that cannot be probed, is left, and the sweep fails.
    ///
    /// `Ok`: what was ended and removed; `Err`: why not every earlier
    /// master is shown gone, and the desk then admits no SSH run.
    pub fn sweep_leftover_masters(&self) -> Result<Vec<String>, String> {
        use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _};
        let Some(dir) = self.known_hosts.parent() else {
            return Ok(Vec::new());
        };
        let ours = |name: &str| {
            name.strip_prefix("m-").is_some_and(|t| {
                t.len() == 16 && t.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            })
        };
        let mut done = Vec::new();
        // The masters, opened or opening.
        let me = std::fs::metadata("/proc/self")
            .map_err(|e| format!("this process cannot be read: {e}"))?
            .uid();
        let own = std::process::id();
        let procs = std::fs::read_dir("/proc").map_err(|e| format!("/proc cannot be read: {e}"))?;
        let mut killed = Vec::new();
        for e in procs.flatten() {
            let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else {
                continue;
            };
            if pid == own || !e.metadata().is_ok_and(|m| m.uid() == me) {
                continue;
            }
            let Ok(cmdline) = std::fs::read(e.path().join("cmdline")) else {
                continue;
            };
            let args: Vec<&[u8]> = cmdline.split(|b| *b == 0).collect();
            let master = args.contains(&&b"ControlMaster=yes"[..]);
            let socket = args.iter().find_map(|a| {
                let p = Path::new(std::str::from_utf8(a.strip_prefix(b"ControlPath=")?).ok()?);
                (p.parent() == Some(dir) && p.file_name()?.to_str().is_some_and(ours))
                    .then(|| p.to_owned())
            });
            if let (true, Some(socket)) = (master, socket) {
                let _ = nix::sys::signal::kill(
                    nix::unistd::Pid::from_raw(i32::try_from(pid).unwrap_or(i32::MAX)),
                    nix::sys::signal::Signal::SIGKILL,
                );
                killed.push((pid, socket));
            }
        }
        let gone = |pid: u32| match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Err(_) => true,
            // A zombie has exited; only its reaping is left.
            Ok(stat) => stat
                .rsplit_once(')')
                .is_some_and(|(_, rest)| rest.trim_start().starts_with('Z')),
        };
        let end = std::time::Instant::now() + Duration::from_secs(5);
        while killed.iter().any(|(p, _)| !gone(*p)) && std::time::Instant::now() < end {
            std::thread::sleep(Duration::from_millis(50));
        }
        if let Some((pid, socket)) = killed.iter().find(|(p, _)| !gone(*p)) {
            return Err(format!(
                "an earlier SSH master (process {pid}, {}) did not end",
                socket.display()
            ));
        }
        done.extend(
            killed
                .iter()
                .map(|(pid, s)| format!("master {pid} on {}", s.display())),
        );
        // The sockets: removed only where nothing listens any more. (No
        // directory yet, a desk's first start: nothing to remove.)
        let entries = match std::fs::read_dir(dir) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                done.sort();
                return Ok(done);
            }
            Err(e) => return Err(format!("{} cannot be read: {e}", dir.display())),
        };
        for e in entries.flatten() {
            let name = e.file_name();
            let p = e.path();
            if !name.to_str().is_some_and(ours)
                || !std::fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_socket())
            {
                continue;
            }
            match std::os::unix::net::UnixStream::connect(&p) {
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                    std::fs::remove_file(&p)
                        .map_err(|e| format!("{} cannot be removed: {e}", p.display()))?;
                    done.push(format!("socket {}", p.display()));
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Ok(_) => {
                    return Err(format!(
                        "something still answers on {}, and no master of this desk's is it",
                        p.display()
                    ));
                }
                Err(e) => return Err(format!("{} cannot be probed: {e}", p.display())),
            }
        }
        done.sort();
        Ok(done)
    }

    /// `ssh -O exit` for the master on `socket` (the control command needs
    /// only the socket; its login fields are placeholders it ignores).
    fn exit_command(&self, socket: &Path) -> Option<std::process::Command> {
        let socket = known_hosts_option(socket).ok()?;
        let mut c = std::process::Command::new(&self.ssh);
        c.args([
            "-F",
            "none",
            "-o",
            &format!("ControlPath={socket}"),
            "-O",
            "exit",
            "--",
            "control.invalid",
        ])
        .env_clear()
        .envs(self.local_env.vars())
        .current_dir("/")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
        Some(c)
    }

    /// The control socket for `dest`: `m-<tag>` in the directory of the
    /// transport's `known_hosts` (the desk's state directory). The tag is
    /// a digest of that file's path and the whole login: user, host, port
    /// and identity. So each run has its own, and a master only ever
    /// carries the commands of the one login it authenticated as: `ssh`
    /// sends a command over whatever master answers on the socket it is
    /// given, whatever its own `-l` and identity say, and a command is
    /// only ever given its own login's socket. `Ok(None)`: not
    /// multiplexed; `Err`: multiplexed, but no socket can be used (why).
    fn mux_socket(&self, dest: &HostSpec) -> Result<Option<PathBuf>, String> {
        use sha2::{Digest as _, Sha256};
        if !self.mux {
            return Ok(None);
        }
        let HostTransport::Ssh {
            user,
            host,
            port,
            identity,
        } = &dest.transport
        else {
            return Ok(None);
        };
        let identity = identity
            .as_deref()
            .map(|i| i.display().to_string())
            .unwrap_or_default();
        let d = Sha256::digest(
            format!(
                "{}\n{user}\n{}\n{port}\n{identity}",
                self.known_hosts.display(),
                host.argv_form()
            )
            .as_bytes(),
        );
        let tag: String = d.iter().take(8).map(|b| format!("{b:02x}")).collect();
        let Some(dir) = self.known_hosts.parent() else {
            return Err("the control socket has no directory".into());
        };
        let p = dir.join(format!("m-{tag}"));
        if p.as_os_str().len() > MUX_PATH_MAX {
            return Err(format!(
                "the control socket's path would be longer than {MUX_PATH_MAX} bytes"
            ));
        }
        if known_hosts_option(&p).is_err() {
            return Err("the control socket's path is not one ssh can be given".into());
        }
        Ok(Some(p))
    }

    /// Notes, once per login and reason, that `dest`'s commands connect on
    /// their own (a fallback, never a refusal), and that `socket`, if any,
    /// is not tried again.
    fn note_fallback(&self, dest: &HostSpec, socket: Option<&Path>, why: &str) {
        let login = match &dest.transport {
            HostTransport::Ssh { user, .. } => format!("{user}@{}", dest.id),
            _ => dest.id.clone(),
        };
        let what = format!(
            "the run's commands could not share one SSH connection ({why}); each logged in on \
             its own"
        );
        let mut st = self
            .mux_opened
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(socket) = socket {
            st.failed.insert(socket.to_owned());
        }
        if !st
            .fallbacks
            .iter()
            .any(|e| e.login == login && e.what == what)
        {
            st.fallbacks.push(super::TransportEvent { login, what });
        }
    }

    /// Whether `socket`'s commands already fall back (a master that could
    /// not be opened, or a command that could not attach, earlier).
    fn falls_back(&self, socket: &Path) -> bool {
        self.mux_opened
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .failed
            .contains(socket)
    }

    /// Review P330-9: the master on `socket` that this transport started,
    /// if it is still running and answering. A master of its that ended is
    /// reaped and its socket file removed; anything else on the socket (a
    /// socket this transport did not start, or a probe that fails other
    /// than refused) is `Err`, never removed.
    fn live_master(&self, socket: &Path) -> Result<bool, String> {
        let mut st = self
            .mux_opened
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let owned = st.masters.iter().position(|(p, _)| p == socket);
        if let Some(i) = owned {
            let running = matches!(st.masters[i].1.try_wait(), Ok(None));
            match std::os::unix::net::UnixStream::connect(socket) {
                Ok(_) if running => return Ok(true),
                Err(e) if !running || e.kind() == std::io::ErrorKind::ConnectionRefused => {
                    let (_, mut child) = st.masters.remove(i);
                    drop(st);
                    reap(&mut child, Duration::from_secs(2));
                    let _ = std::fs::remove_file(socket);
                    return Ok(false);
                }
                _ => {
                    let (_, mut child) = st.masters.remove(i);
                    drop(st);
                    reap(&mut child, Duration::from_secs(2));
                    return Err("its master connection stopped answering".into());
                }
            }
        }
        match std::fs::symlink_metadata(socket) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(_) => Err("its control socket cannot be read".into()),
            Ok(_) => Err("its control socket is there, but not this run's".into()),
        }
    }

    /// Opens the master connection to `dest` on `socket` unless this
    /// transport's own master answers there: one login, after which every
    /// command of the run uses it. `Err` (why) when it cannot be used, now
    /// or before: that socket's commands then connect on their own, as
    /// without multiplexing, noted for the runs.
    async fn ensure_master(&self, dest: &HostSpec, socket: &Path) -> Result<(), String> {
        let _one = self.mux_start.lock().await;
        if self.falls_back(socket) {
            // Noted when it failed.
            return Err(String::new());
        }
        if self.live_master(socket)? {
            return Ok(());
        }
        self.open_master(dest, socket).await
    }

    /// Review P330-9: starts the master as this transport's own foreground
    /// child and waits (15 s) for its socket to answer. A master that exits
    /// first, or does not answer in time, is killed and reaped (also when
    /// the wait is cancelled, by [`Opening`]'s drop), so no late master
    /// appears after the fallback.
    async fn open_master(&self, dest: &HostSpec, socket: &Path) -> Result<(), String> {
        let args = argv_with(
            dest,
            &self.known_hosts,
            "yes",
            None,
            Some(Mux::Master(socket)),
        )
        .map_err(|e| format!("its master's options were refused: {e}"))?;
        let child = std::process::Command::new(&self.ssh)
            .args(&args)
            .env_clear()
            .envs(self.local_env.vars())
            .current_dir("/")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|_| "ssh could not be started for its master connection".to_owned())?;
        let mut opening = Opening(Some(child));
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        loop {
            if let Some(c) = opening.0.as_mut()
                && let Ok(Some(st)) = c.try_wait()
            {
                opening.0 = None;
                return Err(match st.code() {
                    Some(c) => format!("its master connection failed: ssh exited {c}"),
                    None => "its master connection failed: ssh was killed".into(),
                });
            }
            if std::os::unix::net::UnixStream::connect(socket).is_ok() {
                let child = opening.0.take().ok_or("its master connection vanished")?;
                self.mux_opened
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .masters
                    .push((socket.to_owned(), child));
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err("its master connection did not open within 15 s".into());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Connects with `accept-new` into `temp_known_hosts` and returns what
    /// ssh wrote there. Authentication may fail; only the key matters.
    pub async fn fetch_host_keys(
        &self,
        dest: &HostSpec,
        temp_known_hosts: &Path,
        timeout: Duration,
    ) -> Result<String, TransportError> {
        let args = enroll_argv(
            dest,
            temp_known_hosts,
            &remote_command(&self.local_env, &["true".to_owned()]),
        )?;
        let mut cmd = Command::new(&self.ssh);
        cmd.args(&args)
            .env_clear()
            .envs(self.local_env.vars())
            .current_dir("/");
        let out = process::run(cmd, None, 64 * 1024, timeout, None).await?;
        match std::fs::read_to_string(temp_known_hosts) {
            Ok(s) if !s.trim().is_empty() => Ok(s),
            _ if out.code == Some(255) => Err(classify_255(&out.stderr)),
            _ => Err(TransportError::Connect("no host key received".into())),
        }
    }
}

fn classify_255(stderr: &str) -> TransportError {
    if stderr.contains("Host key verification failed")
        || stderr.contains("REMOTE HOST IDENTIFICATION HAS CHANGED")
        || stderr.contains("No ED25519 host key is known")
        || stderr.contains("host key for")
    {
        TransportError::HostKey
    } else if stderr.contains("Permission denied") {
        TransportError::AuthDenied
    } else {
        let line = stderr.lines().last().unwrap_or("").trim();
        TransportError::Connect(line.chars().take(200).collect())
    }
}

#[async_trait]
impl Transport for SshTransport {
    /// Review P330-8: the fallbacks in force, every time (never drained):
    /// each run that shares the transport records each once.
    fn take_events(&self) -> Vec<super::TransportEvent> {
        self.mux_opened
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .fallbacks
            .clone()
    }

    async fn run(
        &self,
        dest: &HostSpec,
        argv: &[String],
        env: &FixedEnv,
        limit: usize,
        timeout: Duration,
    ) -> Result<CmdOutput, TransportError> {
        self.ssh_run(dest, argv, env, None, limit, timeout).await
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
        self.ssh_run(dest, argv, env, Some(input.to_vec()), limit, timeout)
            .await
    }

    async fn run_stream(
        &self,
        dest: &HostSpec,
        argv: &[String],
        env: &FixedEnv,
        io: StreamIo,
        timeout: Duration,
    ) -> Result<StreamExit, TransportError> {
        let (cmd, shared) = self.ssh_command(dest, argv, env).await?;
        let out = process::run_stream(cmd, io, timeout).await?;
        if out.code == Some(255) {
            // Review P330-8: a command that could not attach sent nothing;
            // its stream is spent, so it is not run again: the fallback is
            // noted, and the call fails.
            if let Some((socket, token)) = &shared
                && out.stderr.contains(&attach_marker(token))
            {
                self.note_fallback(
                    dest,
                    Some(socket),
                    "a command could not attach to its master",
                );
                return Err(TransportError::Connect(
                    "the command could not attach to the run's SSH connection; nothing was sent"
                        .into(),
                ));
            }
            return Err(classify_255(&out.stderr));
        }
        Ok(out)
    }
}

/// Review P330-9: waits up to `grace` for `child` to exit, then kills it,
/// and reaps it either way.
fn reap(child: &mut std::process::Child, grace: Duration) {
    let end = std::time::Instant::now() + grace;
    while matches!(child.try_wait(), Ok(None)) && std::time::Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
    }
    if matches!(child.try_wait(), Ok(None)) {
        let _ = child.kill();
    }
    let _ = child.wait();
}

/// Review P330-9: a master being opened, killed and reaped if dropped
/// before it is handed to the transport (a timeout, a failure, or the
/// caller's future cancelled).
struct Opening(Option<std::process::Child>);
impl Drop for Opening {
    fn drop(&mut self) {
        if let Some(mut c) = self.0.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl SshTransport {
    async fn ssh_run(
        &self,
        dest: &HostSpec,
        argv: &[String],
        env: &FixedEnv,
        input: Option<Vec<u8>>,
        limit: usize,
        timeout: Duration,
    ) -> Result<CmdOutput, TransportError> {
        let (cmd, shared) = self.ssh_command(dest, argv, env).await?;
        let out = process::run(cmd, input.clone(), limit, timeout, None).await?;
        if out.code == Some(255) {
            // Review P330-8: a command that could not attach to the master
            // sent nothing (its proxy connects nowhere): that fallback is
            // noted, and only then is the command run on its own login.
            // Any other failure is not run again: its submission may have
            // happened.
            if let Some((socket, token)) = &shared
                && out.stderr.contains(&attach_marker(token))
            {
                self.note_fallback(
                    dest,
                    Some(socket),
                    "a command could not attach to its master",
                );
                let cmd = self.direct_command(dest, argv, env)?;
                let out = process::run(cmd, input, limit, timeout, None).await?;
                if out.code == Some(255) {
                    return Err(classify_255(&out.stderr));
                }
                return Ok(out);
            }
            return Err(classify_255(&out.stderr));
        }
        Ok(out)
    }

    /// The command on its own login (the plain argv).
    fn direct_command(
        &self,
        dest: &HostSpec,
        argv: &[String],
        env: &FixedEnv,
    ) -> Result<Command, TransportError> {
        let args = ssh_argv(dest, &self.known_hosts, &remote_command(env, argv))?;
        let mut cmd = Command::new(&self.ssh);
        cmd.args(&args)
            .env_clear()
            .envs(self.local_env.vars())
            .current_dir("/");
        Ok(cmd)
    }

    /// The local `ssh` command that runs `argv` on `dest` through
    /// [`remote_command`]'s fixed, quoted form.
    async fn ssh_command(
        &self,
        dest: &HostSpec,
        argv: &[String],
        env: &FixedEnv,
    ) -> Result<(Command, Option<(PathBuf, String)>), TransportError> {
        if argv.is_empty() {
            return Err(TransportError::Refused("empty argv".into()));
        }
        let remote = remote_command(env, argv);
        // Review P329's ruling (a): over the run's master, or, when none
        // can be used, on its own as before, the fallback noted for the
        // run's record (the coordinator's follow-up).
        let shared = match self.mux_socket(dest) {
            Ok(Some(socket)) => match self.ensure_master(dest, &socket).await {
                Ok(()) => Some(socket),
                Err(why) => {
                    if !why.is_empty() {
                        self.note_fallback(dest, Some(&socket), &why);
                    }
                    None
                }
            },
            Ok(None) => None,
            Err(why) => {
                self.note_fallback(dest, None, &why);
                None
            }
        };
        let shared = match shared {
            Some(socket) => Some((socket, attach_token()?)),
            None => None,
        };
        let args = match &shared {
            Some((socket, token)) => argv_with(
                dest,
                &self.known_hosts,
                "yes",
                Some(&remote),
                Some(Mux::Client(socket, token)),
            )?,
            None => ssh_argv(dest, &self.known_hosts, &remote)?,
        };
        let mut cmd = Command::new(&self.ssh);
        cmd.args(&args)
            .env_clear()
            .envs(self.local_env.vars())
            .current_dir("/");
        Ok((cmd, shared))
    }
}
