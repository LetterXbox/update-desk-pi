//! Host enrollment helpers (DESIGN 3.1): host-key fingerprints, the
//! app-owned `known_hosts` file, and the fixed identity and quoting probes.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use sha2::{Digest, Sha256};
use ud_core::hosts::{HostSpec, Transport as HostTransport};

use crate::transport::{FixedEnv, Transport, TransportError};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EnrollError {
    #[error("not an SSH host")]
    NotSsh,
    #[error("no usable host key was received")]
    NoKey,
    #[error("the remote login shell does not round-trip quoted arguments")]
    Quoting,
    #[error("the identity probe failed: {0}")]
    Identity(String),
    #[error(transparent)]
    Transport(#[from] TransportError),
    #[error("known_hosts: {0}")]
    Io(String),
}

/// One public host key as ssh records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostKeyLine {
    /// `pattern key-type base64`, without any comment.
    pub line: String,
    pub key_type: String,
    /// `SHA256:` and the unpadded base64 digest, as `ssh-keygen -l` shows.
    pub fingerprint: String,
}

/// The `known_hosts` host pattern ssh uses: `host` on port 22,
/// `[host]:port` otherwise.
pub fn known_hosts_pattern(dest: &HostSpec) -> Result<String, EnrollError> {
    match &dest.transport {
        HostTransport::Ssh { host, port, .. } if *port == 22 => Ok(host.argv_form()),
        HostTransport::Ssh { host, port, .. } => Ok(format!("[{}]:{port}", host.argv_form())),
        HostTransport::Local => Err(EnrollError::NotSsh),
    }
}

pub fn fingerprint(key_b64: &str) -> Option<String> {
    let blob = STANDARD.decode(key_b64).ok()?;
    Some(format!(
        "SHA256:{}",
        STANDARD_NO_PAD.encode(Sha256::digest(&blob))
    ))
}

/// Parses what ssh wrote, keeping only plain lines for `pattern`.
pub fn parse_known_hosts(text: &str, pattern: &str) -> Vec<HostKeyLine> {
    text.lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let (pat, kt, key) = (f.next()?, f.next()?, f.next()?);
            if pat != pattern || pat.starts_with('|') || pat.starts_with('@') {
                return None;
            }
            let ok_type =
                kt.starts_with("ssh-") || kt.starts_with("ecdsa-") || kt.starts_with("sk-");
            let fp = fingerprint(key)?;
            ok_type.then(|| HostKeyLine {
                line: format!("{pat} {kt} {key}"),
                key_type: kt.to_owned(),
                fingerprint: fp,
            })
        })
        .collect()
}

/// Serializes every read-modify-write of the app's `known_hosts` within
/// this process (the instance lock keeps other processes out).
static KNOWN_HOSTS_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn read_lines(path: &Path) -> Result<Vec<String>, EnrollError> {
    match fs::read_to_string(path) {
        Ok(s) => Ok(s.lines().map(str::to_owned).collect()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(EnrollError::Io(e.to_string())),
    }
}

/// Writes through a uniquely named, exclusively created private temporary
/// file and an atomic rename.
fn write_lines(path: &Path, lines: &[String]) -> Result<(), EnrollError> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let io = |e: std::io::Error| EnrollError::Io(e.to_string());
    let dir = path
        .parent()
        .ok_or_else(|| EnrollError::Io("known_hosts has no directory".into()))?;
    fs::create_dir_all(dir).map_err(io)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).map_err(io)?;
    let (tmp, mut f) = loop {
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = dir.join(format!(".known_hosts.{}.{n}.tmp", std::process::id()));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
        {
            Ok(f) => break (tmp, f),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(io(e)),
        }
    };
    let written = (|| {
        for l in lines {
            writeln!(f, "{l}")?;
        }
        f.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(io(e));
    }
    Ok(())
}

/// The supported app-owned file grammar: one entry per line,
/// `name[,name…] key-type key`, plain (unhashed) names. Removes `pattern`
/// from every line's name list, keeping other names; a line left without
/// names is dropped.
fn without_pattern(lines: Vec<String>, pattern: &str) -> Vec<String> {
    lines
        .into_iter()
        .filter_map(|l| {
            let (names, rest) = match l.split_once(char::is_whitespace) {
                Some(x) => x,
                None => return Some(l),
            };
            if !names.split(',').any(|n| n == pattern) {
                return Some(l);
            }
            let kept: Vec<&str> = names.split(',').filter(|n| *n != pattern).collect();
            (!kept.is_empty()).then(|| format!("{} {}", kept.join(","), rest.trim_start()))
        })
        .collect()
}

/// Replaces every entry for `pattern` in the app's `known_hosts` with
/// `keys`. Other hosts' entries and aliases are kept.
pub fn install_host_keys(
    known_hosts: &Path,
    pattern: &str,
    keys: &[HostKeyLine],
) -> Result<(), EnrollError> {
    let _g = KNOWN_HOSTS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let mut lines = without_pattern(read_lines(known_hosts)?, pattern);
    lines.extend(keys.iter().map(|k| k.line.clone()));
    write_lines(known_hosts, &lines)
}

pub fn remove_host_keys(known_hosts: &Path, pattern: &str) -> Result<(), EnrollError> {
    let _g = KNOWN_HOSTS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let lines = without_pattern(read_lines(known_hosts)?, pattern);
    write_lines(known_hosts, &lines)
}

const PROBE_LIMIT: usize = 4096;

/// The fixed quoting probe: `printf '%s\n' 'a b' "'"` must come back as two
/// lines, `a b` and `'`.
pub async fn quoting_round_trips(
    transport: &dyn Transport,
    dest: &HostSpec,
    env: &FixedEnv,
    timeout: Duration,
) -> Result<bool, EnrollError> {
    let argv: Vec<String> = ["printf", "%s\n", "a b", "'"].map(str::to_owned).into();
    let out = transport
        .run(dest, &argv, env, PROBE_LIMIT, timeout)
        .await?;
    Ok(out.code == Some(0) && out.stdout == "a b\n'\n")
}

/// The fixed machine-id read, `cat /etc/machine-id`: its SHA-256, or
/// `None` when it cannot be read (review P421 finding 1).
pub async fn machine_id(
    transport: &dyn Transport,
    dest: &HostSpec,
    env: &FixedEnv,
    timeout: Duration,
) -> Option<String> {
    let argv: Vec<String> = ["cat", "/etc/machine-id"].map(str::to_owned).into();
    match transport.run(dest, &argv, env, PROBE_LIMIT, timeout).await {
        Ok(o) if o.code == Some(0) => ud_core::identity::machine_id_sha256(&o.stdout),
        _ => None,
    }
}

/// The fixed effective-identity probe: `id -un` and `id -u`.
pub async fn effective_identity(
    transport: &dyn Transport,
    dest: &HostSpec,
    env: &FixedEnv,
    timeout: Duration,
) -> Result<(String, i64), EnrollError> {
    let run = |args: &[&str]| {
        let argv: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
        async move { transport.run(dest, &argv, env, PROBE_LIMIT, timeout).await }
    };
    let name = run(&["id", "-un"]).await?;
    let uid = run(&["id", "-u"]).await?;
    if name.code != Some(0) || uid.code != Some(0) {
        return Err(EnrollError::Identity("id exited with an error".into()));
    }
    let user = name.stdout.trim().to_owned();
    let valid_user = !user.is_empty()
        && user.len() <= 64
        && user
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b));
    let uid: i64 = uid
        .stdout
        .trim()
        .parse()
        .map_err(|_| EnrollError::Identity("uid is not a number".into()))?;
    if !valid_user || uid < 0 {
        return Err(EnrollError::Identity("unexpected output".into()));
    }
    Ok((user, uid))
}
