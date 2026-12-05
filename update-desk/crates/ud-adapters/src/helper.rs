//! The staged read helper (DESIGN 3.7.0, PLAN Task 21d): its shipped
//! builds, staging it on a host, and asking it to read.
//!
//! On a local Linux host the desk reads in its own process. Anywhere else
//! a file-based reader needs the helper staged on that host; until it is,
//! the reader is unavailable, and nothing falls back to path-based
//! commands. The staged program's hash is checked with the registry's
//! `hash` program before each use.

use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};
use ud_core::hosts::{HostSpec, Transport as HostKind};
use ud_core::templates::{HashAlgorithm, ProbeRegistry};
use ud_read::{PROTOCOL, Request, Response};

use crate::transport::{FixedEnv, Transport, TransportError};

/// The helper's file name on a host.
pub const HELPER_NAME: &str = "ud-read-helper";

/// The output a helper answer may take: the response budget and room for
/// its envelope.
pub const HELPER_OUTPUT_LIMIT: usize = ud_read::limits::RESPONSE_BYTES + 64 * 1024;

/// The largest helper build the desk will stage.
const BUILD_MAX: u64 = 32 * 1024 * 1024;

/// A platform the helper is built for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    LinuxX86_64,
    LinuxAarch64,
    MacosX86_64,
    MacosAarch64,
}

impl Platform {
    pub const ALL: [Platform; 4] = [
        Platform::LinuxX86_64,
        Platform::LinuxAarch64,
        Platform::MacosX86_64,
        Platform::MacosAarch64,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Platform::LinuxX86_64 => "linux-x86_64",
            Platform::LinuxAarch64 => "linux-aarch64",
            Platform::MacosX86_64 => "macos-x86_64",
            Platform::MacosAarch64 => "macos-aarch64",
        }
    }

    pub fn parse(name: &str) -> Option<Platform> {
        Platform::ALL.into_iter().find(|p| p.name() == name)
    }

    /// From `uname -s -m`.
    fn from_uname(out: &str) -> Option<Platform> {
        let mut w = out.split_whitespace();
        Some(match (w.next()?, w.next()?, w.next()) {
            ("Linux", "x86_64", None) => Platform::LinuxX86_64,
            ("Linux", "aarch64" | "arm64", None) => Platform::LinuxAarch64,
            ("Darwin", "x86_64", None) => Platform::MacosX86_64,
            ("Darwin", "arm64", None) => Platform::MacosAarch64,
            _ => return None,
        })
    }

    /// The registry `hash` program present there by default.
    pub fn hash_program(self) -> &'static str {
        match self {
            Platform::LinuxX86_64 | Platform::LinuxAarch64 => "sha256sum",
            Platform::MacosX86_64 | Platform::MacosAarch64 => "shasum",
        }
    }
}

/// Lowercase hex SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// One shipped helper build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperBuild {
    pub platform: Platform,
    pub bytes: Vec<u8>,
    /// Lowercase hex.
    pub sha256: String,
}

impl HelperBuild {
    pub fn new(platform: Platform, bytes: Vec<u8>) -> HelperBuild {
        let sha256 = sha256_hex(&bytes);
        HelperBuild {
            platform,
            bytes,
            sha256,
        }
    }
}

/// The directory of helper builds shipped with the desk, one file per
/// platform named `ud-read-helper-<platform>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperBuilds {
    dir: PathBuf,
}

impl HelperBuilds {
    pub fn new(dir: impl Into<PathBuf>) -> HelperBuilds {
        HelperBuilds { dir: dir.into() }
    }

    /// `helpers/` beside the running program.
    pub fn beside_exe() -> Option<HelperBuilds> {
        let exe = std::env::current_exe().ok()?;
        Some(HelperBuilds::new(exe.parent()?.join("helpers")))
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The build for `platform`: a regular file, not a link.
    pub fn load(&self, platform: Platform) -> Result<HelperBuild, HelperError> {
        let path = self.dir.join(format!("{HELPER_NAME}-{}", platform.name()));
        let missing = || HelperError::NoBuild(platform.name());
        let m = std::fs::symlink_metadata(&path).map_err(|_| missing())?;
        if !m.file_type().is_file() || m.len() > BUILD_MAX {
            return Err(missing());
        }
        let bytes = std::fs::read(&path).map_err(|_| missing())?;
        Ok(HelperBuild::new(platform, bytes))
    }
}

/// The helper staged on one host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedHelper {
    pub platform: Platform,
    pub sha256: String,
    /// Absolute, on the host.
    pub path: String,
    pub hash_program: String,
}

impl StagedHelper {
    /// As the store keeps it.
    pub fn from_row(r: &ud_store::ReadHelper) -> Option<StagedHelper> {
        Some(StagedHelper {
            platform: Platform::parse(&r.platform)?,
            sha256: r.sha256.clone(),
            path: r.path.clone(),
            hash_program: r.hash_program.clone(),
        })
    }

    pub fn to_row(&self, host: &str, at: chrono::DateTime<chrono::Utc>) -> ud_store::ReadHelper {
        ud_store::ReadHelper {
            host: host.to_owned(),
            platform: self.platform.name().to_owned(),
            sha256: self.sha256.clone(),
            path: self.path.clone(),
            hash_program: self.hash_program.clone(),
            staged_at: at,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HelperError {
    #[error(transparent)]
    Transport(#[from] TransportError),
    #[error("reader unavailable: the read helper is not staged on this host")]
    Unstaged,
    #[error("this host's platform is not one the read helper is built for: {0}")]
    Platform(String),
    #[error("no read helper build for {0} is installed with the desk")]
    NoBuild(&'static str),
    #[error("staging the read helper failed: {0}")]
    Staging(String),
    #[error("the staged read helper does not match its hash; stage it again")]
    HashMismatch,
    #[error("the read helper's answer could not be used: {0}")]
    Protocol(String),
    /// The staged helper speaks an older protocol than the desk's build:
    /// it must be staged again (review P248-C3 changed the protocol).
    #[error("the staged read helper is an older build; stage it again (Monitoring, Hosts)")]
    Outdated,
    /// A directory on the way to the helper could be replaced by another
    /// account (review P97-C1).
    #[error("the read helper's location is not safe: {0}")]
    Untrusted(String),
}

/// Shell functions shared by the staging and use scripts (review P97-C1).
/// A directory is *trusted* when no other account can replace an entry
/// in it: not a link; owned by root or this account; not writable by
/// group or others unless sticky and root's, as `/tmp` is. It is the rule
/// of the desk's own state directory (DESIGN 5.7). `trusted_path` checks
/// every directory from `/` down to its argument. A failure exits 67.
const TRUST_FNS: &str = r#"uid=$(id -u)
trusted() {
  [ -d "$1" ] && [ ! -L "$1" ] || return 1
  [ -n "$(find "$1" -prune \( -user 0 -o -user "$uid" \) \( \( ! -perm -020 ! -perm -002 \) -o \( -perm -1000 -user 0 \) \) -print)" ]
}
untrusted() {
  echo "$1 could be replaced by another account: it is a link, owned by another account, or writable by group or others (chmod go-w)" >&2
  exit 67
}
trusted_path() {
  trusted / || untrusted /
  _tp=
  _tifs=$IFS
  IFS=/
  set -f
  for _tc in $1; do
    [ -n "$_tc" ] || continue
    _tp=$_tp/$_tc
    trusted "$_tp" || untrusted "$_tp"
  done
  IFS=$_tifs
  set +f
}
"#;

/// The fixed staging script, after [`TRUST_FNS`]: `$1` is the build's
/// SHA-256, the build comes on standard input. The home directory, every
/// directory above it and `.cache` must be trusted. From `update-desk`
/// down each must be a real directory of this account, mode `0700`. The
/// program is written to a temporary name and renamed into place; its
/// path is printed.
const STAGE_SCRIPT: &str = r#"set -eu
umask 077
sha=$1
case $sha in *[!0-9a-f]*|'') exit 64 ;; esac
[ "${#sha}" -eq 64 ] || exit 64
case ${HOME-} in /*) ;; *) echo 'HOME is not an absolute path' >&2; exit 65 ;; esac
trusted_path "$HOME"
[ -e "$HOME/.cache" ] || [ -L "$HOME/.cache" ] || mkdir -m 700 "$HOME/.cache"
trusted "$HOME/.cache" || untrusted "$HOME/.cache"
d=$HOME/.cache
for p in update-desk helper "$sha"; do
  d=$d/$p
  if [ -L "$d" ] || { [ -e "$d" ] && [ ! -d "$d" ]; }; then
    echo "$d is not a plain directory" >&2; exit 66
  fi
  [ -d "$d" ] || mkdir -m 700 "$d"
  [ -O "$d" ] || { echo "$d belongs to another account" >&2; exit 66; }
  chmod 700 "$d"
done
t=$d/.incoming.$$
rm -f "$t"
cat > "$t"
chmod 700 "$t"
mv -f "$t" "$d/ud-read-helper"
printf '%s\n' "$d/ud-read-helper"
"#;

/// The fixed use script, after [`TRUST_FNS`]: `$1` is the staged
/// program. Every directory above it is checked again just before it is
/// started, so no other account can have swapped it since its hash was
/// checked; the request passes through on standard input.
const RUN_SCRIPT: &str = r#"set -eu
p=$1
case $p in /*/ud-read-helper) ;; *) exit 64 ;; esac
trusted_path "${p%/*}"
[ -f "$p" ] && [ ! -L "$p" ] || { echo "$p is not a regular file" >&2; exit 67; }
exec "$p"
"#;

fn script(body: &str) -> String {
    format!("{TRUST_FNS}{body}")
}

fn argv(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| (*s).to_owned()).collect()
}

/// The host's platform, from `uname -s -m`, which reads the kernel's
/// identification and writes nothing.
pub async fn platform<T: Transport + ?Sized>(
    t: &T,
    dest: &HostSpec,
    env: &FixedEnv,
    timeout: Duration,
) -> Result<Platform, HelperError> {
    let out = t
        .run(dest, &argv(&["uname", "-s", "-m"]), env, 4096, timeout)
        .await?;
    if out.code != Some(0) {
        return Err(HelperError::Platform(format!(
            "uname exited {:?}",
            out.code
        )));
    }
    let line = out.stdout.trim();
    Platform::from_uname(line).ok_or_else(|| HelperError::Platform(line.chars().take(80).collect()))
}

pub(crate) async fn stage<T: Transport + ?Sized>(
    t: &T,
    dest: &HostSpec,
    build: &HelperBuild,
    env: &FixedEnv,
    timeout: Duration,
) -> Result<StagedHelper, HelperError> {
    let out = t
        .run_with_input(
            dest,
            &argv(&["sh", "-c", &script(STAGE_SCRIPT), "sh", &build.sha256]),
            env,
            &build.bytes,
            4096,
            timeout,
        )
        .await?;
    let why = out.stderr.lines().last().unwrap_or("").trim();
    let why: String = why.chars().take(200).collect();
    if out.code == Some(67) {
        return Err(HelperError::Untrusted(why));
    }
    if out.code != Some(0) {
        return Err(HelperError::Staging(format!("exit {:?}: {why}", out.code)));
    }
    let path = out.stdout.trim_end_matches('\n');
    let expected_tail = format!("/.cache/update-desk/helper/{}/{HELPER_NAME}", build.sha256);
    if !path.starts_with('/') || !path.ends_with(&expected_tail) || path.contains('\n') {
        return Err(HelperError::Staging("unexpected staging output".into()));
    }
    let staged = StagedHelper {
        platform: build.platform,
        sha256: build.sha256.clone(),
        path: path.to_owned(),
        hash_program: build.platform.hash_program().to_owned(),
    };
    verify(t, dest, &staged, env, timeout).await?;
    Ok(staged)
}

/// What staging an enrolled per-user account's own read helper is judged
/// against (PLAN Task 33 Batch 6; DESIGN 3.7.0, 15.2.4).
pub struct AccountStaging<'a> {
    /// The host's control login, which reads its accounts and machine id.
    pub control: &'a HostSpec,
    /// The control (dedicated) account's name.
    pub control_account: &'a str,
    /// The enrolled account.
    pub account: &'a ud_core::enrolment::EnrolledAccount,
    /// The host card's login for it, if any.
    pub login: Option<&'a HostSpec>,
    /// Whether the host is the desk's own machine, as recorded.
    pub machine: ud_core::identity::DeskMachine,
    /// The desk's own machine id, and the host's recorded current one
    /// (SHA-256 of each).
    pub desk_id: Option<&'a str>,
    pub recorded_id: Option<&'a str>,
}

/// Stages `build` in the account's own cache through its own login, after
/// the checks staging needs, in this order, each refusing before anything
/// is sent through the account's login: a login on the host card, the
/// machine decision *different*, the login's key being the one enrolled for
/// the account, the host's machine id read again through the control login
/// (the recorded current one, not the desk's), then the identity rule (`id
/// -u` through the account's login, `getent passwd` through the control
/// login). The outer `Err` is a refusal, with its reason.
pub async fn stage_for_account<T: Transport + ?Sized>(
    t: &T,
    s: &AccountStaging<'_>,
    build: &HelperBuild,
    env: &FixedEnv,
    timeout: Duration,
) -> Result<StagedHelper, String> {
    let name = s.account.name.as_str();
    let login = s
        .login
        .ok_or_else(|| format!("the host card has no login for {name}"))?;
    if let Some(why) = s.machine.refusal() {
        return Err(why.to_owned());
    }
    match crate::capability::login_key_id(login) {
        Ok(k) if k == s.account.login_key_id => {}
        _ => {
            return Err(format!(
                "the host card's login for {name} does not use the key enrolled for it"
            ));
        }
    }
    let fresh = match t
        .run(
            s.control,
            &argv(&["cat", "/etc/machine-id"]),
            env,
            128,
            timeout,
        )
        .await
    {
        Ok(o) if o.code == Some(0) => ud_core::identity::machine_id_sha256(&o.stdout),
        _ => None,
    };
    if let Some(why) =
        ud_core::identity::fresh_machine_refusal(s.desk_id, s.recorded_id, fresh.as_deref())
    {
        return Err(why.to_owned());
    }
    let reported = match t.run(login, &argv(&["id", "-u"]), env, 64, timeout).await {
        Ok(o) if o.code == Some(0) => ud_core::identity::parse_uid(&o.stdout)
            .ok_or_else(|| format!("the login of {name} did not report a uid"))?,
        _ => return Err(format!("the uid of {name} could not be read")),
    };
    let passwd = match t
        .run(
            s.control,
            &argv(&["getent", "passwd"]),
            env,
            ud_core::identity::PASSWD_LIMIT,
            timeout,
        )
        .await
    {
        Ok(o) if o.code == Some(0) => ud_core::identity::parse_passwd(&o.stdout)
            .ok_or_else(|| "the host's accounts could not be read whole".to_owned())?,
        _ => return Err("the host's accounts could not be read".into()),
    };
    if let Some(why) = ud_core::identity::refusal(&ud_core::identity::Judged {
        account: name,
        reported,
        passwd: &passwd,
        control: s.control_account,
    }) {
        return Err(why);
    }
    t.stage_helper(login, build, env, timeout)
        .await
        .map_err(|e| e.to_string())
}

/// Checks the staged program's hash with its registry `hash` program.
pub async fn verify<T: Transport + ?Sized>(
    t: &T,
    dest: &HostSpec,
    staged: &StagedHelper,
    env: &FixedEnv,
    timeout: Duration,
) -> Result<(), HelperError> {
    let reg = ProbeRegistry::builtin();
    let h = reg
        .hash_entry(&staged.hash_program)
        .map_err(|e| HelperError::Staging(e.to_string()))?;
    if h.algorithm != HashAlgorithm::Sha256 {
        return Err(HelperError::Staging(format!(
            "{} is not a SHA-256 program",
            staged.hash_program
        )));
    }
    let mut a = vec![staged.hash_program.clone()];
    a.extend(h.argv.iter().map(|x| x.replace("{file}", &staged.path)));
    let out = t.run(dest, &a, env, 4096, timeout).await?;
    if out.code != Some(0) {
        return Err(HelperError::HashMismatch);
    }
    match h.parser.parse(&out.stdout) {
        Some(got) if got == staged.sha256 => Ok(()),
        _ => Err(HelperError::HashMismatch),
    }
}

/// Whether reads on `dest` run in the desk's own process.
pub fn reads_in_process(dest: &HostSpec) -> bool {
    dest.transport == HostKind::Local && cfg!(target_os = "linux")
}

/// Answers `req` for `dest`: in the desk's process on a local Linux host,
/// otherwise through the helper staged there, checked first.
pub async fn ask<T: Transport + ?Sized>(
    t: &T,
    dest: &HostSpec,
    staged: Option<&StagedHelper>,
    req: &Request,
    env: &FixedEnv,
    timeout: Duration,
) -> Result<Response, HelperError> {
    if reads_in_process(dest) {
        // Nothing is sent, but it is still a request of the read: the
        // transport's admission is asked first (review P273-C1).
        t.admit_in_process()?;
        let req = req.clone();
        return tokio::task::spawn_blocking(move || ud_read::serve(&req))
            .await
            .map_err(|e| HelperError::Protocol(e.to_string()));
    }
    ask_helper(t, dest, staged, req, env, timeout).await
}

/// Answers `req` through the staged helper, whatever the host.
pub async fn ask_helper<T: Transport + ?Sized>(
    t: &T,
    dest: &HostSpec,
    staged: Option<&StagedHelper>,
    req: &Request,
    env: &FixedEnv,
    timeout: Duration,
) -> Result<Response, HelperError> {
    let staged = staged.ok_or(HelperError::Unstaged)?;
    verify(t, dest, staged, env, timeout).await?;
    let input = serde_json::to_vec(req).map_err(|e| HelperError::Protocol(e.to_string()))?;
    if input.len() > ud_read::limits::REQUEST_BYTES {
        return Err(HelperError::Protocol("the request is too large".into()));
    }
    let out = t
        .run_with_input(
            dest,
            &argv(&["sh", "-c", &script(RUN_SCRIPT), "sh", &staged.path]),
            env,
            &input,
            HELPER_OUTPUT_LIMIT,
            timeout,
        )
        .await?;
    if out.code == Some(67) {
        let why = out.stderr.lines().last().unwrap_or("").trim();
        return Err(HelperError::Untrusted(why.chars().take(200).collect()));
    }
    if out.code != Some(0) {
        return Err(HelperError::Protocol(format!("exit {:?}", out.code)));
    }
    let resp: Response = serde_json::from_str(out.stdout.trim_end())
        .map_err(|_| HelperError::Protocol("unparsable response".into()))?;
    if resp.protocol < PROTOCOL {
        return Err(HelperError::Outdated);
    }
    if resp.protocol != PROTOCOL {
        return Err(HelperError::Protocol(format!(
            "protocol {} instead of {PROTOCOL}",
            resp.protocol
        )));
    }
    if resp.refused.is_none() && resp.results.len() != req.ops.len() {
        return Err(HelperError::Protocol("wrong number of results".into()));
    }
    Ok(resp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platforms_from_uname() {
        assert_eq!(
            Platform::from_uname("Linux x86_64\n"),
            Some(Platform::LinuxX86_64)
        );
        assert_eq!(
            Platform::from_uname("Darwin arm64"),
            Some(Platform::MacosAarch64)
        );
        assert_eq!(Platform::from_uname("FreeBSD amd64"), None);
        assert_eq!(Platform::from_uname("Linux x86_64 extra"), None);
        for p in Platform::ALL {
            assert_eq!(Platform::parse(p.name()), Some(p));
        }
    }
}
