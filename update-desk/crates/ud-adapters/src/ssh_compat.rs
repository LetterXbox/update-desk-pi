//! Checks that the installed OpenSSH honours every fixed option, by asking
//! it to evaluate the configuration (`ssh -G`) without connecting. An
//! unsupported option refuses SSH transport rather than dropping the option.
//! Three evaluations: the plain argv every check and pass uses, and the run
//! transport's master and client argv (P329's ruling (a), PLAN Task 33
//! Batch 4's first commit), each with its own control options.

use std::path::Path;
use std::process::{Command, Stdio};

use crate::transport::FixedEnv;

const PROBE_HOST: &str = "probe.invalid";
const PROBE_KNOWN_HOSTS: &str = "/nonexistent/update-desk-compat/known_hosts";
/// A missing identity given as the transport gives an explicit one
/// (review P206-C2): the client must list it, and only it, so that it
/// would never fall back to its default identities.
const PROBE_IDENTITY: &str = "/nonexistent/update-desk-compat/identity";
/// The run transport's control socket, as the master and client name it.
const PROBE_SOCKET: &str = "/nonexistent/update-desk-compat/m-probe";
/// The attach token a probe's client names (a command's own is random).
const PROBE_TOKEN: &str = "0123456789abcdef";
/// The client's proxy with [`PROBE_TOKEN`].
static PROBE_PROXY: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(|| crate::transport::ssh_client_proxy(PROBE_TOKEN));

/// Which argv an evaluation checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Probe {
    /// `ControlMaster=no`, `ControlPath=none`.
    Plain,
    /// The run's master: `ControlMaster=yes` on [`PROBE_SOCKET`], no
    /// `ControlPersist` (review P330-9: a foreground child),
    /// `ServerAliveInterval=15`, `ServerAliveCountMax=3`.
    Master,
    /// A command of the run: `ControlMaster=no` on [`PROBE_SOCKET`], its
    /// `ProxyCommand` the one that connects nowhere (review P330-8).
    Client,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SshCompatError {
    #[error("could not run ssh: {0}")]
    Spawn(String),
    #[error("ssh must be given as an absolute path, not {0:?}")]
    NotAbsolute(String),
    #[error("ssh rejected the options: {0}")]
    Rejected(String),
    #[error("ssh does not apply {option} (reported {reported:?})")]
    Option {
        option: String,
        reported: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshCompat {
    pub options_checked: usize,
}

/// `(ssh -G key, accepted values)` for `probe`; an empty list means
/// "absent or none", and `""` among the values "or absent".
fn expectations(probe: Probe) -> Vec<(&'static str, Vec<&'static str>)> {
    let mut e = vec![
        ("port", vec!["22"]),
        ("user", vec!["probe"]),
        ("identitiesonly", vec!["yes"]),
        ("identityagent", vec!["none"]),
        ("batchmode", vec!["yes"]),
        ("stricthostkeychecking", vec!["true", "yes"]),
        ("userknownhostsfile", vec![PROBE_KNOWN_HOSTS]),
        ("globalknownhostsfile", vec!["none"]),
        ("proxyjump", vec![]),
        ("forwardagent", vec!["no"]),
        ("clearallforwardings", vec!["yes"]),
        ("permitlocalcommand", vec!["no"]),
        ("connecttimeout", vec!["8"]),
        ("identityfile", vec![PROBE_IDENTITY]),
    ];
    match probe {
        Probe::Plain => e.extend([
            ("proxycommand", vec![]),
            ("controlmaster", vec!["false", "no"]),
            ("controlpath", vec![]),
        ]),
        Probe::Master => e.extend([
            ("proxycommand", vec![]),
            ("controlmaster", vec!["true", "yes"]),
            ("controlpath", vec![PROBE_SOCKET]),
            ("controlpersist", vec!["", "no", "false"]),
            ("serveraliveinterval", vec!["15"]),
            ("serveralivecountmax", vec!["3"]),
        ]),
        Probe::Client => e.extend([
            ("proxycommand", vec![PROBE_PROXY.as_str()]),
            ("controlmaster", vec!["false", "no"]),
            ("controlpath", vec![PROBE_SOCKET]),
        ]),
    }
    e
}

/// The argv `probe` evaluates, `-G` after `-F none`.
fn probe_argv(probe: Probe) -> Result<Vec<String>, SshCompatError> {
    let mut args: Vec<String> = match probe {
        Probe::Plain => {
            let mut a: Vec<String> = vec![
                "-F".into(),
                "none".into(),
                "-p".into(),
                "22".into(),
                "-o".into(),
                format!("IdentityFile={PROBE_IDENTITY}"),
            ];
            for o in crate::transport::ssh_fixed_options(Path::new(PROBE_KNOWN_HOSTS)) {
                a.push("-o".into());
                a.push(o);
            }
            a.extend(["-l".into(), "probe".into(), "--".into(), PROBE_HOST.into()]);
            a
        }
        Probe::Master | Probe::Client => {
            let dest = ud_core::hosts::HostSpec::ssh(
                "probe",
                "probe",
                "probe",
                PROBE_HOST,
                Some(22),
                Some(PROBE_IDENTITY),
            )
            .map_err(|e| SshCompatError::Rejected(format!("the probe login: {e}")))?;
            crate::transport::ssh_mux_probe_argv(
                &dest,
                Path::new(PROBE_KNOWN_HOSTS),
                Path::new(PROBE_SOCKET),
                probe == Probe::Master,
                PROBE_TOKEN,
            )
            .map_err(|e| SshCompatError::Rejected(e.to_string()))?
        }
    };
    if args.get(..2) != Some(&["-F".to_owned(), "none".to_owned()][..]) {
        return Err(SshCompatError::Rejected("the probe argv".into()));
    }
    args.insert(2, "-G".into());
    Ok(args)
}

pub fn ssh_compat_check(ssh: &Path) -> Result<SshCompat, SshCompatError> {
    let mut checked = 0;
    for probe in [Probe::Plain, Probe::Master, Probe::Client] {
        checked += evaluate(ssh, probe)?;
    }
    Ok(SshCompat {
        options_checked: checked,
    })
}

/// One `ssh -G` evaluation of `probe`'s argv: the number of options
/// checked, or the first the client does not apply.
fn evaluate(ssh: &Path, probe: Probe) -> Result<usize, SshCompatError> {
    let args = probe_argv(probe)?;
    let env = FixedEnv::standard(None);
    let out = Command::new(ssh)
        .args(&args)
        .env_clear()
        .envs(env.vars())
        .stdin(Stdio::null())
        .output()
        .map_err(|e| SshCompatError::Spawn(e.to_string()))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(SshCompatError::Rejected(
            err.lines().next().unwrap_or("").chars().take(200).collect(),
        ));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let reported = |key: &str| -> Vec<String> {
        text.lines()
            .filter_map(|l| l.split_once(' '))
            .filter(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.trim().to_owned())
            .collect()
    };
    let exp = expectations(probe);
    for (key, accepted) in &exp {
        let got = reported(key);
        let ok = if accepted.is_empty() {
            got.iter().all(|v| v == "none")
        } else if got.is_empty() {
            accepted.contains(&"")
        } else {
            got.len() == 1 && accepted.contains(&got[0].as_str())
        };
        if !ok {
            return Err(SshCompatError::Option {
                option: match probe {
                    Probe::Plain => (*key).to_owned(),
                    Probe::Master => format!("{key} (the run's master)"),
                    Probe::Client => format!("{key} (a run's command)"),
                },
                reported: got.first().cloned(),
            });
        }
    }
    Ok(exp.len())
}
