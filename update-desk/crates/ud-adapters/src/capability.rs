//! The host capability probe (DESIGN 14.4, 14.2 step 7; PLAN Task 27):
//! what host enrolment and every re-check record about a host, as one
//! [`HostEnrolment`].
//!
//! Everything runs as the account it is about, through that account's own
//! login, and nothing runs as root:
//! - **Accounts.** The dedicated account is the host's transport login
//!   (the desk's own account on a local host); each per-user account of
//!   the host card is reached through its own login. `id -un` through
//!   each login must answer with the account's name.
//! - **systemd:** `test -d /run/systemd/system`, as `sd_booted` decides.
//! - **User managers** (lingering, 14.4), for each account on a systemd
//!   host: `systemctl --user show --property=Version` answers as the
//!   account, and `loginctl show-user --property=Linger --value <account>`
//!   says `yes`. An SSH session starts a user manager for its own
//!   duration, so the answer alone does not show lingering
//!   (**designer's addition**).
//! - **Account homes:** `getent passwd`, every account's home directory,
//!   normalised ([`ud_core::enrolment::account_homes`]); a database that
//!   cannot be read completely leaves them unknown.
//! - **The wrapper and `dpkg-repack`:** path facts through the read
//!   contract. `dpkg-repack` counts as the checker counts it
//!   ([`checker::repack_present`]). The wrapper's version and hash are
//!   read by the wrapper itself (PLAN Task 27 Part E): when the host has a
//!   request key (made with its install bundle; the probe never makes
//!   one) and systemd, and its fixed path is not known to be empty, the
//!   probe asks `systemctl --version` and then sends a signed `status`
//!   for a fresh request id through the dedicated account's `sudo -n`
//!   ([`root::sign_probe_status`], [`root::send_identified`]). The wrapper
//!   answers with its version and the SHA-256 of the file at its path,
//!   which the record keeps as observed. Observing is not trusting
//!   (review P194-C1): the record marks the wrapper trusted
//!   ([`HostCapability::wrapper_trusted`]) only when its SHA-256 is the
//!   desk's trusted release ([`WrapperProbe::trusted`], kept in the store
//!   so a restart without the release file changes nothing). Any other
//!   wrapper, an older release answering the same protocol included, is
//!   recorded but not actionable, and the probe says why. A host with
//!   systemd older than 240 (the wrapper's
//!   `append:` output, review P146), a test build, a refusal, no answer
//!   or a malformed one records no wrapper, and the probe says why
//!   ([`Probed::wrapper_note`]). Root-needing items then stay monitor
//!   only.
//! - **Clock:** `date -u +%s`, against the desk's clock before and after.
//! - **Login keys:** each login's key id is the `SHA256:` fingerprint of
//!   the public key beside its identity file (`<identity>.pub`), read on
//!   the desk; the private key file is never opened.
//! - **Pi's account and the sealed control account** (PLAN Task 28b Part
//!   1, [`separation`]). The record holds Pi's account only when Part 1's
//!   accounts check passed: the wrapper, asked as root in the same sealed
//!   `status`,
//!   found the control account sealed with the desk's key alone and every
//!   other account the bundle names apart from it
//!   ([`ud_root_proto::accounts::AccountsCheck`]); its names are the
//!   host's; and Pi's account answered as itself through its own login
//!   (the dedicated login's destination and identity). Anything less is
//!   no separation, with the reason ([`Probed::separation_note`]), never a
//!   probe error: Pi's account does not exist before the bundle is
//!   installed, and the bundle is made from this record. Nothing the
//!   control login itself reports is used for this: its startup files are
//!   what is being checked.
//! - **Root's separation result** (PLAN Task 28b Part 2 Batch 1). The
//!   same sealed `status` may carry root's
//!   [`ud_root_proto::reply::SeparationCheck`]. The desk binds it
//!   ([`validate_separation`]): to the host card, the record's
//!   configuration, the trusted wrapper, the host id, the seal's request
//!   key (the answer opens only with it) and its own clock. Missing,
//!   unreadable, ambiguous or unsupported evidence refuses. A Part 1
//!   record alone never enables Part 2. **Batch 1's gate**
//!   ([`record_result`]): every answered check is recorded as *refused:
//!   Part 2's routes are not built yet*, so no *passed* result exists
//!   until Batch 4. No wrapper answers the check before Batch 2.

use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Utc};
use ud_core::checker::{self, HostFacts, PathKind, Walk, walk};
use ud_core::enrolment::{
    self, DEFAULT_IDENTITY_KEY, Destination, EnrolledAccount, HostCapability, HostEnrolment,
    LOCAL_LOGIN_KEY, WRAPPER_PATH, WrapperInstall,
};
use ud_core::hosts::{HostSpec, Transport as HostKind};

use crate::checker::{path_facts, systemctl_argv};
use crate::helper::StagedHelper;
use crate::readers::Reader;
use crate::root::{self, ClientError, RequestId, SignError, Signed};
use crate::transport::{CmdOutput, FixedEnv, Transport, TransportError};
use ud_core::enrolment::{
    CheckedFacts, CheckedIdentity, EnrolledFacts, ProfileRef, ResultBinding, ResultOutcome,
    Separation, SeparationResult, SystemFacts,
};
use ud_root_proto::accounts::{AccountsCheck, Breach, PublicKey, pi_account_for, sha256_hex};
use ud_root_proto::reply::{CheckRefusalCode, SeparationCheck, TransitionState};

/// A probe command's output cap; `getent passwd` has its own.
const PROBE_OUTPUT: usize = 64 * 1024;
/// `getent passwd`'s output cap (**designer's call**).
pub const PASSWD_OUTPUT: usize = 1024 * 1024;
/// The largest public key file read (**designer's call**).
const PUB_KEY_MAX: u64 = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProbeError {
    /// The transport failed on the host's own login.
    #[error(transparent)]
    Transport(#[from] TransportError),
    /// A login did not read the host as its account.
    #[error("{0}")]
    Login(String),
    /// A login key could not be identified.
    #[error("{0}")]
    LoginKey(String),
    /// A probe answered in a way the record cannot hold.
    #[error("{0}")]
    Answer(String),
}

/// What was at the wrapper's fixed path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WrapperSeen {
    Absent,
    /// Something is there; it did not answer as a wrapper the record can
    /// hold ([`Probed::wrapper_note`] says why).
    Unrecognised,
    /// The path could not be read (on an SSH host, until the read helper
    /// is staged), and no wrapper answered.
    Unreadable,
    /// The wrapper answered a signed `status`; the record holds its version
    /// and SHA-256 (PLAN Task 27 Part E), and it is the desk's trusted
    /// release.
    Installed,
    /// The wrapper answered and the record holds its version and SHA-256,
    /// but it is not the desk's trusted release, so it is not actionable
    /// (review P194-C1).
    NotCurrent,
}

impl WrapperSeen {
    pub fn as_str(self) -> &'static str {
        match self {
            WrapperSeen::Absent => "absent",
            WrapperSeen::Unrecognised => "unrecognised",
            WrapperSeen::Unreadable => "unreadable",
            WrapperSeen::Installed => "installed",
            WrapperSeen::NotCurrent => "not_current",
        }
    }
}

/// The oldest systemd the wrapper runs under (DESIGN 14.4 *As built (Part
/// B)*, review P146: `StandardOutput=append:`).
pub const MIN_SYSTEMD: u32 = 240;

/// Signs the capability probe's `status` (PLAN Task 27 Part E).
pub trait ProbeSigner: Send + Sync {
    /// A `status` for request `id` on `host_id`
    /// ([`root::sign_probe_status`]), or `None` when the host has no
    /// request key: the probe never makes one.
    fn sign_probe(&self, host_id: &str, id: &RequestId) -> Option<Result<Signed, SignError>>;
}

/// How the probe asks the wrapper who it is.
pub struct WrapperProbe<'a> {
    pub signer: &'a dyn ProbeSigner,
    pub redactor: std::sync::Arc<ud_core::redact::Redactor>,
    /// The desk's trusted release (review P194-C1): the one wrapper the
    /// record marks trusted. `None`: the desk trusts none yet.
    pub trusted: Option<WrapperInstall>,
}

/// Why an observed wrapper is not actionable (review P194-C1).
pub const NOT_CURRENT: &str =
    "the installed wrapper is not the desk's current release; run the install command again";

/// The probe's answer: the record to write, and what it could not
/// establish (shown with it, never stored).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probed {
    pub enrolment: HostEnrolment,
    pub wrapper: WrapperSeen,
    /// Why no wrapper is recorded, when none is (PLAN Task 27 Part E).
    pub wrapper_note: Option<String>,
    /// Whether the read contract answered for the path facts.
    pub paths_read: bool,
    /// Why Pi's account is not in place (PLAN Task 28b Part 1), when it
    /// is not: shown with the record, never stored.
    pub separation_note: Option<String>,
    /// The desk's own verdict on root's separation check, when the wrapper
    /// answered one (PLAN Task 28b Part 2 Batch 1; [`validate_separation`]).
    /// Shown, never stored, and never what is recorded: see
    /// [`Probed::separation_result`].
    pub separation_verdict: Option<Verdict>,
    /// The result as recorded ([`record_result`], Batch 1's gate), when
    /// the wrapper answered a check: the record holds it
    /// ([`HostCapability::separation_result`]), whether or not Pi's
    /// account is in place (review P301-C2).
    pub separation_result: Option<SeparationResult>,
    /// The SHA-256 of the host's `/etc/machine-id` (PLAN Task 33 Batch 2;
    /// DESIGN 15.2.5): with the host key, the machine's identity, which
    /// refuses a duplicate enrolment and keys the host-operation lock.
    /// `None` where it cannot be read.
    pub machine_id: Option<String>,
}

/// What the probe runs through.
pub struct ProbeDeps<'a> {
    pub transport: &'a dyn Transport,
    pub env: &'a FixedEnv,
    pub timeout: Duration,
    /// The read helper staged on the host, for the path facts.
    pub staged: Option<StagedHelper>,
    /// The desk's clock.
    pub now: &'a (dyn Fn() -> DateTime<Utc> + Send + Sync),
    /// True for text holding a saved secret: such an account name is
    /// refused and such a home leaves the homes unknown, so neither is
    /// stored (review P26-C3).
    pub contains_secret: &'a (dyn Fn(&str) -> bool + Send + Sync),
    /// Asking the wrapper itself (PLAN Task 27 Part E); `None` never asks.
    pub wrapper: Option<WrapperProbe<'a>>,
}

fn argv(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| (*s).to_owned()).collect()
}

async fn run(
    d: &ProbeDeps<'_>,
    spec: &HostSpec,
    a: &[String],
    limit: usize,
) -> Result<CmdOutput, TransportError> {
    d.transport.run(spec, a, d.env, limit, d.timeout).await
}

/// The key id of a login (see the module text).
pub fn login_key_id(spec: &HostSpec) -> Result<String, ProbeError> {
    let identity = match &spec.transport {
        HostKind::Local => return Ok(LOCAL_LOGIN_KEY.to_owned()),
        HostKind::Ssh { identity: None, .. } => return Ok(DEFAULT_IDENTITY_KEY.to_owned()),
        HostKind::Ssh {
            identity: Some(i), ..
        } => i,
    };
    let mut name = identity.as_os_str().to_owned();
    name.push(".pub");
    let pub_path = PathBuf::from(name);
    let missing = |why: &str| {
        ProbeError::LoginKey(format!(
            "the public key {} of the login key {why}; place the identity's public key beside it",
            pub_path.display()
        ))
    };
    let text = read_capped(&pub_path, PUB_KEY_MAX).map_err(|_| missing("cannot be read"))?;
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .ok_or_else(|| missing("is empty"))?;
    let mut words = line.split_ascii_whitespace();
    let (Some(kind), Some(b64)) = (words.next(), words.next()) else {
        return Err(missing("is not an OpenSSH public key"));
    };
    let fp = (kind.starts_with("ssh-") || kind.starts_with("ecdsa-") || kind.starts_with("sk-"))
        .then(|| crate::enroll::fingerprint(b64))
        .flatten()
        .ok_or_else(|| missing("is not an OpenSSH public key"))?;
    Ok(fp)
}

/// Whether a login's explicit identity can be offered (review P206-C2):
/// its path is one `ssh` takes as given (review P208's note: checked here,
/// before anything is admitted, as the SSH transport checks it again when
/// it sends), and its private key file is a regular file the desk can open
/// for reading. Nothing of it is read, and the errors name no path. A
/// local login and the default SSH identity need no file here.
///
/// The file is opened without blocking and judged by the opened
/// descriptor's own metadata (review P208-C3): a FIFO, a device or a
/// directory in its place is refused at once, never waited on, and a
/// path that changes between a check and the open cannot pass for a
/// regular file. A symbolic link is followed (**designer's call**), as
/// `ssh` follows it for its `IdentityFile`; it is the file it leads to
/// that is checked.
pub fn login_identity_present(spec: &HostSpec) -> Result<(), ProbeError> {
    let HostKind::Ssh {
        identity: Some(identity),
        ..
    } = &spec.transport
    else {
        return Ok(());
    };
    crate::transport::ssh_identity_option(identity).map_err(|_| {
        ProbeError::LoginKey(
            "the login key's path cannot be given to ssh as it is (it holds white space, \
             quotes, backslashes, % or $)"
                .into(),
        )
    })?;
    open_regular(identity).map(drop).map_err(|_| {
        ProbeError::LoginKey(
            "the login key's private key file is missing, not a regular file, or unreadable".into(),
        )
    })
}

/// Opens `p` for reading without blocking and without making it the
/// controlling terminal, and keeps it only when the descriptor's metadata
/// (`fstat`) shows a regular file (review P208-C3). Opening a FIFO for
/// reading would otherwise wait for a writer.
fn open_regular(p: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NONBLOCK | nix::libc::O_NOCTTY)
        .open(p)?;
    if !f.metadata()?.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    Ok(f)
}

fn read_capped(p: &Path, max: u64) -> std::io::Result<String> {
    use std::io::Read as _;
    // A public key in a FIFO's place is refused, not waited on (review
    // P208-C3).
    let f = open_regular(p)?;
    let mut s = String::new();
    f.take(max + 1).read_to_string(&mut s)?;
    if s.len() as u64 > max {
        return Err(std::io::Error::other("too large"));
    }
    Ok(s)
}

/// Whom `spec`'s login reads the host as.
async fn reads_as(d: &ProbeDeps<'_>, spec: &HostSpec) -> Result<String, TransportError> {
    let o = run(d, spec, &argv(&["id", "-un"]), PROBE_OUTPUT).await?;
    Ok(if o.code == Some(0) {
        o.stdout.trim().to_owned()
    } else {
        String::new()
    })
}

/// Whether `account`'s user manager answers as it and lingering is on.
async fn user_manager(d: &ProbeDeps<'_>, spec: &HostSpec, account: &str) -> bool {
    let answered = run(
        d,
        spec,
        &systemctl_argv(true, &["show", "--property=Version"]),
        PROBE_OUTPUT,
    )
    .await
    .is_ok_and(|o| o.code == Some(0) && o.stdout.trim_start().starts_with("Version="));
    if !answered {
        return false;
    }
    run(
        d,
        spec,
        &argv(&[
            "loginctl",
            "show-user",
            "--property=Linger",
            "--value",
            account,
        ]),
        PROBE_OUTPUT,
    )
    .await
    .is_ok_and(|o| o.code == Some(0) && o.stdout.trim() == "yes")
}

/// Every account's home from `getent passwd` output, or `None`.
fn homes_of(out: &str, contains_secret: &dyn Fn(&str) -> bool) -> Option<Vec<String>> {
    let mut raw = Vec::new();
    for l in out.lines().filter(|l| !l.is_empty()) {
        let f: Vec<&str> = l.split(':').collect();
        // name:password:uid:gid:gecos:home:shell
        if f.len() != 7 {
            return None;
        }
        raw.push(f[5]);
    }
    let homes = enrolment::account_homes(raw)?;
    if homes.iter().any(|h| contains_secret(h)) {
        return None;
    }
    Some(homes)
}

/// Probes `host` (the host card, with its per-user logins) and returns
/// the record to write: `host_key` is the enrolled fingerprint (`None`
/// for a local host) and `roots` the exploration roots it keeps. Fails
/// when a login does not read the host as its account, a login key
/// cannot be identified, or the transport fails on the host's own login.
pub async fn probe(
    d: &ProbeDeps<'_>,
    host: &HostSpec,
    host_key: Option<String>,
    roots: Vec<String>,
) -> Result<Probed, ProbeError> {
    if let HostKind::Ssh { user, .. } = &host.transport
        && let Some(why) = host
            .accounts
            .iter()
            .find_map(|a| enrolment::per_user_name_refusal(user, &a.user))
    {
        return Err(ProbeError::Answer(why));
    }
    // The dedicated account: the transport login.
    let dedicated = reads_as(d, host).await?;
    if let HostKind::Ssh { user, .. } = &host.transport
        && &dedicated != user
    {
        return Err(ProbeError::Login(format!(
            "the login {user} does not read the host as {user}"
        )));
    }
    if ud_core::hosts::validate_user(&dedicated).is_err() || (d.contains_secret)(&dedicated) {
        return Err(ProbeError::Login(
            "the host's own login answered with an account name the record cannot hold".into(),
        ));
    }
    let mut logins: Vec<(String, HostSpec)> = vec![(dedicated.clone(), host.clone())];
    for a in &host.accounts {
        let spec = host
            .login_as(&a.user)
            .ok_or_else(|| ProbeError::Login(format!("no login for {}", a.user)))?;
        let seen = reads_as(d, &spec)
            .await
            .map_err(|_| ProbeError::Login(format!("the login of {} did not answer", a.user)))?;
        if seen != a.user {
            return Err(ProbeError::Login(format!(
                "the login of {} does not read the host as {}",
                a.user, a.user
            )));
        }
        if (d.contains_secret)(&a.user) {
            return Err(ProbeError::Login(
                "a per-user account name contains a saved secret; it was not recorded".into(),
            ));
        }
        logins.push((a.user.clone(), spec));
    }
    let systemd = {
        let o = run(
            d,
            host,
            &argv(&["test", "-d", "/run/systemd/system"]),
            PROBE_OUTPUT,
        )
        .await?;
        o.code == Some(0)
    };
    let mut accounts = Vec::new();
    for (i, (name, spec)) in logins.iter().enumerate() {
        accounts.push(EnrolledAccount {
            name: name.clone(),
            dedicated: i == 0,
            login_key_id: login_key_id(spec)?,
            user_manager: systemd && user_manager(d, spec, name).await,
        });
    }
    let account_homes = match run(d, host, &argv(&["getent", "passwd"]), PASSWD_OUTPUT).await {
        Ok(o) if o.code == Some(0) => homes_of(&o.stdout, d.contains_secret),
        _ => None,
    };
    // Path facts: dpkg-repack's search path and the wrapper's path.
    let mut wanted: Vec<String> = checker::REPACK_PATH
        .iter()
        .map(|p| format!("{p}/dpkg-repack"))
        .collect();
    wanted.push(WRAPPER_PATH.to_owned());
    let reader = Reader {
        transport: d.transport,
        host,
        staged: d.staged.clone(),
        env: d.env,
        timeout: d.timeout,
        deny: None,
    };
    let facts = path_facts(&reader, &wanted).await.ok();
    let paths_read = facts.is_some();
    let dpkg_repack = facts.as_ref().is_some_and(|f| {
        let h = HostFacts {
            paths: Some(f.clone()),
            ..HostFacts::default()
        };
        checker::repack_present(&h) == Some(true)
    });
    let seen = match facts.as_ref().map(|f| walk(WRAPPER_PATH, f)) {
        Some(Walk::Done { end, .. }) if end.kind == PathKind::Missing => WrapperSeen::Absent,
        Some(Walk::Done { .. }) => WrapperSeen::Unrecognised,
        _ => WrapperSeen::Unreadable,
    };
    let Recognised {
        install: installed,
        seen: wrapper,
        note: wrapper_note,
        checks,
        signed_at,
    } = recognise(d, host, systemd, seen).await;
    let wrapper_trusted = wrapper == WrapperSeen::Installed;
    let (separation, separation_note) = separation(
        d,
        host,
        &dedicated,
        systemd,
        wrapper_trusted,
        checks.accounts,
    )
    .await;
    // PLAN Task 33 Batch 2: the machine id, a fixed read of the probe.
    let machine_id = match run(d, host, &argv(&["cat", "/etc/machine-id"]), PROBE_OUTPUT).await {
        Ok(o) if o.code == Some(0) => ud_core::identity::machine_id_sha256(&o.stdout),
        _ => None,
    };
    // The clock, last: the host's seconds against the desk's midpoint.
    let before = (d.now)();
    let o = run(d, host, &argv(&["date", "-u", "+%s"]), PROBE_OUTPUT).await?;
    let after = (d.now)();
    let secs: i64 =
        match o.code {
            Some(0) => o.stdout.trim().parse().map_err(|_| {
                ProbeError::Answer("the host's clock did not answer in seconds".into())
            })?,
            _ => return Err(ProbeError::Answer("the host's clock did not answer".into())),
        };
    let mid = before.timestamp_millis() + (after - before).num_milliseconds() / 2;
    // The host's time lies in [secs, secs + 1): its middle.
    let clock_offset_ms = secs
        .checked_mul(1000)
        .and_then(|ms| ms.checked_add(500))
        .and_then(|ms| ms.checked_sub(mid))
        .ok_or_else(|| ProbeError::Answer("the host's clock is out of range".into()))?;
    let mut e = HostEnrolment {
        host_id: host.id.clone(),
        destination: Destination::of(host),
        host_key,
        accounts,
        exploration_roots: roots,
        account_homes,
        capability: HostCapability {
            systemd,
            wrapper: installed,
            wrapper_trusted,
            dpkg_repack,
            clock_offset_ms,
            observed_at: after,
            separation,
            separation_result: None,
        },
    };
    // PLAN Task 28b Part 2 Batch 1: root's separation check, bound once the
    // record is assembled, then recorded through the gate.
    let mut separation_verdict = None;
    let mut separation_result = None;
    if let (Some(check), Some(w), Some(signed_at)) = (
        checks.separation.as_ref(),
        e.capability.actionable_wrapper(),
        signed_at,
    ) {
        let mut enrolled: Vec<String> = host.accounts.iter().map(|a| a.user.clone()).collect();
        enrolled.sort();
        let pi = pi_account_for(&dedicated).unwrap_or_default();
        let verdict = validate_separation(
            check,
            &Expected {
                host_id: &host.id,
                control: &dedicated,
                pi: &pi,
                enrolled: &enrolled,
                trusted_sha256: Some(&w.sha256),
                answered_sha256: Some(&w.sha256),
                signed_at,
                received_ms: after.timestamp_millis(),
                clock_offset_ms,
                contains_secret: d.contains_secret,
            },
        );
        let binding = ResultBinding {
            settings_sha256: enrolment::settings_sha256(host),
            configuration_sha256: e.configuration_sha256(),
            wrapper_sha256: w.sha256.clone(),
        };
        let part1 = match (&e.capability.separation, &separation_note) {
            (Some(_), _) => Ok(()),
            (None, Some(why)) => Err(why.clone()),
            (None, None) => Err("Pi's account is not in place".to_owned()),
        };
        let recorded = record_result(&verdict, binding, part1);
        // Review P301-C2: recorded whether or not Part 1's accounts check
        // passed, beside it, never by fabricating its success.
        e.capability.separation_result = Some(recorded.clone());
        separation_verdict = Some(verdict);
        separation_result = Some(recorded);
    }
    e.validate().map_err(|x| ProbeError::Answer(x.0))?;
    Ok(Probed {
        enrolment: e,
        wrapper,
        wrapper_note,
        paths_read,
        separation_note,
        separation_verdict,
        separation_result,
        machine_id,
    })
}

/// What the desk expects of root's separation check on this probe.
pub struct Expected<'a> {
    pub host_id: &'a str,
    /// The control account (the host's login) and Pi's account.
    pub control: &'a str,
    pub pi: &'a str,
    /// The host card's per-user accounts, sorted.
    pub enrolled: &'a [String],
    /// The desk's trusted wrapper release, and the wrapper that answered.
    pub trusted_sha256: Option<&'a str>,
    pub answered_sha256: Option<&'a str>,
    /// When the desk signed the `status` (its clock, seconds since the
    /// epoch), when it had the answer (milliseconds), and the host's clock
    /// minus the desk's.
    pub signed_at: i64,
    pub received_ms: i64,
    pub clock_offset_ms: i64,
    /// Text holding a saved secret is never recorded.
    pub contains_secret: &'a (dyn Fn(&str) -> bool + Send + Sync),
}

/// How far root's check time may lie outside the probe's own exchange,
/// on the desk's clock (**designer's call**).
pub const CHECK_TIME_SKEW_MS: i64 = 30_000;

/// A check that is complete and bound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    pub profile: ProfileRef,
    pub checked_at: DateTime<Utc>,
    pub facts: CheckedFacts,
    pub system: SystemFacts,
}

/// The desk's own verdict on root's separation check (A1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Passed(Box<Checked>),
    /// Refused, with every reason. `accounts` is the account evidence when
    /// only system checks refused (review P298-C3): the check was
    /// authenticated and bound, its identities held, and its enrolled
    /// accounts are this host's. Any binding or identity failure leaves
    /// none.
    Refused {
        reasons: Vec<String>,
        profile: Option<ProfileRef>,
        checked_at: Option<DateTime<Utc>>,
        accounts: Option<Box<CheckedFacts>>,
    },
}

/// Whether a refusal root reports is about the identities the account
/// evidence rests on (**designer's call**, review P298-C3): an unreadable
/// input, identity or NSS resolution, an alias, or something the profile
/// does not name. Every other code is about the system result alone.
fn refusal_touches_accounts(code: CheckRefusalCode) -> bool {
    matches!(
        code,
        CheckRefusalCode::Unreadable
            | CheckRefusalCode::Unsupported
            | CheckRefusalCode::Identity
            | CheckRefusalCode::Nss
            | CheckRefusalCode::Aliases
    )
}

/// Binds root's separation check (PLAN Task 28b Part 2 *The result*, A1):
/// the desk's verdict, every reason it refuses for. A pure function: the
/// recording goes through [`record_result`].
///
/// Refused are: a check outside its grammar or naming a saved secret; each
/// missing field, by name; an unsupported profile, version or family;
/// another host's id; another wrapper than the trusted one that answered;
/// the control account, Pi or the enrolled accounts not this host's, or
/// sharing a UID, or with another local name for the control or Pi UID
/// (P291-Q5), or an enrolled account colliding with them (an invalid
/// enrolment), or UID 0 for control or Pi; one name given two UIDs (review
/// P298-C2); a transition record that is not *complete*, or from another
/// release or profile version; every refusal root reports, an unreadable
/// input included; and a check time outside the probe's exchange on the
/// desk's clock. The seal's request key is bound before this: an answer
/// sealed with another key does not open (`root::send_probe`), so it
/// carries no check.
///
/// The reasons fall in two kinds (review P298-C3). Binding and identity
/// failures invalidate the account evidence; system-only failures (the
/// transition record, polkit, Pi's or the host's own refusals, aliases of
/// the control account or Pi that no enrolled account uses) leave it, in
/// [`Verdict::Refused`]'s `accounts`.
pub fn validate_separation(c: &SeparationCheck, x: &Expected<'_>) -> Verdict {
    // Reasons that invalidate the account evidence, and system-only ones.
    let mut bind: Vec<String> = Vec::new();
    let mut system: Vec<String> = Vec::new();
    let refuse = |reasons: Vec<String>| Verdict::Refused {
        reasons,
        profile: None,
        checked_at: None,
        accounts: None,
    };
    if !c.valid() {
        return refuse(vec!["root's separation check breaks its grammar".into()]);
    }
    let names: Vec<&str> = c
        .control
        .iter()
        .chain(c.pi.iter())
        .flat_map(|i| std::iter::once(&i.name).chain(&i.aliases))
        .chain(
            c.enrolled
                .iter()
                .flatten()
                .flat_map(|e| std::iter::once(&e.name).chain(&e.aliases)),
        )
        .map(String::as_str)
        .collect();
    if names.iter().any(|n| (x.contains_secret)(n)) {
        return refuse(vec!["root's separation check names a saved secret".into()]);
    }
    let missing = |field: &str| format!("root's separation check gives no {field}");
    for (absent, field, touches_accounts) in [
        (c.profile.is_none(), "profile", true),
        (c.profile_version.is_none(), "profile version", true),
        (c.family.is_none(), "family", true),
        (c.host_id.is_none(), "host id", true),
        (c.wrapper_sha256.is_none(), "wrapper SHA-256", true),
        (c.control.is_none(), "control account", true),
        (c.pi.is_none(), "Pi's account", true),
        (c.enrolled.is_none(), "enrolled accounts", true),
        (c.transition.is_none(), "transition record", false),
        (c.polkit.is_none(), "polkit facts", false),
        (c.checked_at.is_none(), "check time", true),
        (c.refusals.is_none(), "refusal list", true),
    ] {
        if absent {
            if touches_accounts {
                bind.push(missing(field));
            } else {
                system.push(missing(field));
            }
        }
    }
    let profile = match (&c.profile, c.profile_version, &c.family) {
        (Some(n), Some(v), Some(f)) => match ud_root_proto::profile::supported(n, v, f) {
            Some(_) => Some(ProfileRef {
                name: n.clone(),
                version: v,
                family: f.clone(),
            }),
            None => {
                bind.push(format!("the profile {n} {v} ({f}) is not supported"));
                None
            }
        },
        _ => None,
    };
    let checked_at = c
        .checked_at
        .and_then(|t| DateTime::<Utc>::from_timestamp(t, 0));
    if let Some(h) = &c.host_id
        && h != x.host_id
    {
        bind.push(format!("the check is another host's ({h})"));
    }
    match (x.trusted_sha256, &c.wrapper_sha256) {
        (None, _) => bind.push("the desk trusts no wrapper release".into()),
        (Some(t), Some(w)) if w != t || x.answered_sha256 != Some(t) => {
            bind.push("the check is not the desk's trusted wrapper's".into());
        }
        _ => {}
    }
    if let (Some(ctl), Some(pi)) = (&c.control, &c.pi) {
        if ctl.name != x.control {
            bind.push(format!(
                "the control account {} is not this host's ({})",
                ctl.name, x.control
            ));
        }
        if pi.name != x.pi {
            bind.push(format!(
                "Pi's account {} is not this host's ({})",
                pi.name, x.pi
            ));
        }
        for (who, i) in [("the control account", ctl), ("Pi's account", pi)] {
            if i.uid == 0 {
                bind.push(format!("{who} has UID 0"));
            }
            if let Some(a) = i.aliases.first() {
                system.push(format!("{who}'s UID has another local name ({a})"));
            }
        }
        if ctl.uid == pi.uid {
            bind.push("the control account and Pi's account share a UID".into());
        }
        let protected: Vec<&String> = std::iter::once(&ctl.name)
            .chain(&ctl.aliases)
            .chain(std::iter::once(&pi.name))
            .chain(&pi.aliases)
            .collect();
        for e in c.enrolled.iter().flatten() {
            let collides = e.uid == ctl.uid
                || e.uid == pi.uid
                || std::iter::once(&e.name)
                    .chain(&e.aliases)
                    .any(|n| protected.contains(&n));
            if collides {
                bind.push(format!(
                    "{} collides with the control account or Pi: an invalid enrolment",
                    e.name
                ));
            }
        }
    }
    // Review P298-C2: one name, one UID.
    let mut uid_of: std::collections::BTreeMap<&str, u32> = std::collections::BTreeMap::new();
    let entries = c
        .control
        .iter()
        .chain(c.pi.iter())
        .flat_map(|i| {
            std::iter::once(&i.name)
                .chain(&i.aliases)
                .map(move |n| (n.as_str(), i.uid))
        })
        .chain(c.enrolled.iter().flatten().flat_map(|e| {
            std::iter::once(&e.name)
                .chain(&e.aliases)
                .map(move |n| (n.as_str(), e.uid))
        }));
    for (n, uid) in entries {
        if let Some(other) = uid_of.insert(n, uid)
            && other != uid
        {
            bind.push(format!("the check gives {n} two UIDs"));
        }
    }
    if let Some(v) = &c.enrolled {
        let mut got: Vec<&str> = v.iter().map(|e| e.name.as_str()).collect();
        got.sort_unstable();
        let want: Vec<&str> = x.enrolled.iter().map(String::as_str).collect();
        if got != want {
            bind.push("the enrolled accounts the check names are not this host's".into());
        }
    }
    if let Some(t) = &c.transition {
        if t.state != TransitionState::Complete {
            system.push("the transition record is not complete".into());
        }
        if Some(t.wrapper_release.as_str()) != x.trusted_sha256 {
            system.push("the transition record was written by another wrapper release".into());
        }
        if t.profile_version != ud_root_proto::profile::VERSION {
            system.push("the transition record is another profile version's".into());
        }
    }
    for r in c.refusals.iter().flatten() {
        let at = r
            .detail
            .as_deref()
            .map(|d| format!(" ({d})"))
            .unwrap_or_default();
        let text = match r.code {
            CheckRefusalCode::Unreadable => format!("root could not read an input{at}"),
            code => format!("root refused: {}{at}", code.as_str()),
        };
        if refusal_touches_accounts(r.code) {
            bind.push(text);
        } else {
            system.push(text);
        }
    }
    if let Some(t) = c.checked_at {
        let desk_ms = t.saturating_mul(1000).saturating_sub(x.clock_offset_ms);
        let from = x.signed_at.saturating_mul(1000) - CHECK_TIME_SKEW_MS;
        let to = x.received_ms + CHECK_TIME_SKEW_MS;
        if !(from..=to).contains(&desk_ms) || checked_at.is_none() {
            bind.push("root's check time is not this probe's".into());
        }
    }
    let id = |i: &ud_root_proto::reply::CheckedIdentity| CheckedIdentity {
        name: i.name.clone(),
        uid: i.uid,
        aliases: i.aliases.clone(),
    };
    // The account evidence, when no binding or identity reason stands.
    let accounts = match (&c.control, &c.pi, &c.enrolled) {
        (Some(ctl), Some(pi), Some(enrolled)) if bind.is_empty() => Some(CheckedFacts {
            control: id(ctl),
            pi: id(pi),
            enrolled: enrolled
                .iter()
                .map(|e| EnrolledFacts {
                    name: e.name.clone(),
                    uid: e.uid,
                    aliases: e.aliases.clone(),
                    admission: ud_core::admission::Admission::of_fact(e.admission.as_ref()),
                })
                .collect(),
        }),
        _ => None,
    };
    if !bind.is_empty() || !system.is_empty() {
        bind.extend(system);
        return Verdict::Refused {
            reasons: bind,
            profile,
            checked_at,
            accounts: accounts.map(Box::new),
        };
    }
    let (Some(facts), Some(t), Some(polkit), Some(profile), Some(at)) =
        (accounts, &c.transition, &c.polkit, profile, checked_at)
    else {
        return refuse(vec!["root's separation check is incomplete".into()]);
    };
    Verdict::Passed(Box::new(Checked {
        profile,
        checked_at: at,
        facts,
        system: SystemFacts {
            transition_sha256: t.digest.clone(),
            polkit: polkit.clone(),
        },
    }))
}

/// Records a verdict (PLAN Task 28b Part 2 Batch 1): **the gate**. While
/// [`ud_core::separation::PART2_ROUTES_BUILT`] is `false`, every answered
/// check, a valid one included, is recorded as *refused:*
/// [`ud_core::separation::ROUTES_NOT_BUILT`], with nothing from the check
/// taken as established (no account or system facts) beyond its profile
/// and time. This is the only place a result is made; the store refuses a
/// passed one, or one with facts, while the gate is off (review P298-C1).
/// `part1` is Part 1's accounts check on this probe, or why it failed.
pub fn record_result(
    v: &Verdict,
    binding: ResultBinding,
    part1: Result<(), String>,
) -> SeparationResult {
    record_with(v, binding, part1, ud_core::separation::PART2_ROUTES_BUILT)
}

/// [`record_result`] with the gate given (review P304-C1): `routes_built`
/// is the activation the production gate keeps off; tests reach the
/// activated logic through it without opening the gate. Once the routes
/// are built:
/// - a passed verdict whose Part 1 accounts check failed is recorded as
///   *refused*, with Part 1's reason, as a system refusal: the account
///   evidence the check bound is kept (review P298-C3), Part 1's success
///   is never fabricated, and the record validates without it;
/// - a passed verdict with Part 1 passed is recorded as passed;
/// - a refusal keeps its account evidence.
pub fn record_with(
    v: &Verdict,
    binding: ResultBinding,
    part1: Result<(), String>,
    routes_built: bool,
) -> SeparationResult {
    let (profile, checked_at) = match v {
        Verdict::Passed(c) => (Some(c.profile.clone()), Some(c.checked_at)),
        Verdict::Refused {
            profile,
            checked_at,
            ..
        } => (profile.clone(), *checked_at),
    };
    let refused = |reasons, facts| SeparationResult {
        outcome: ResultOutcome::Refused,
        reasons,
        profile: profile.clone(),
        checked_at,
        binding: binding.clone(),
        facts,
        system: None,
    };
    if !routes_built {
        return refused(vec![ud_core::separation::ROUTES_NOT_BUILT.to_owned()], None);
    }
    let part1_reason = |why: &str| {
        let why: String = why.chars().take(900).collect();
        format!("Part 1's accounts check did not pass: {why}")
    };
    match (v, part1) {
        (Verdict::Passed(c), Ok(())) => SeparationResult {
            outcome: ResultOutcome::Passed,
            reasons: Vec::new(),
            profile,
            checked_at,
            binding: binding.clone(),
            facts: Some(c.facts.clone()),
            system: Some(c.system.clone()),
        },
        (Verdict::Passed(c), Err(why)) => refused(vec![part1_reason(&why)], Some(c.facts.clone())),
        (
            Verdict::Refused {
                reasons, accounts, ..
            },
            part1,
        ) => {
            let mut reasons = reasons.clone();
            if let Err(why) = part1 {
                reasons.push(part1_reason(&why));
            }
            refused(reasons, accounts.as_deref().cloned())
        }
    }
}

/// The largest private key file read for its public half (review P260-C1).
const PRIVATE_KEY_MAX: u64 = 64 * 1024;

/// What an OpenSSH private key file's header states (review P260-C1):
/// its cipher (`none` when the private part is not encrypted) and its
/// one public key blob.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrivateKeyHeader {
    pub cipher: String,
    pub public_blob: Vec<u8>,
}

/// The header of an OpenSSH private key file (`openssh-key-v1`, OpenSSH's
/// own format since 7.8): the cipher, and the public key blob it stores
/// unencrypted after the cipher, the KDF and its options. `None` for any
/// other text, or for a file of more or fewer than one key. The whole
/// file is decoded, into memory that is zeroized; nothing of the private
/// part is interpreted here (review P261-C1: this says what the file
/// claims, and proves nothing about the private part, which
/// [`prove_possession`] does).
pub fn private_key_header(text: &str) -> Option<PrivateKeyHeader> {
    use base64::Engine as _;
    const BEGIN: &str = "-----BEGIN OPENSSH PRIVATE KEY-----";
    const END: &str = "-----END OPENSSH PRIVATE KEY-----";
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    if lines.next()? != BEGIN {
        return None;
    }
    let mut b64 = zeroize::Zeroizing::new(String::new());
    let mut ended = false;
    for l in lines {
        if ended {
            return None;
        }
        if l == END {
            ended = true;
        } else {
            b64.push_str(l);
        }
    }
    if !ended {
        return None;
    }
    let raw = zeroize::Zeroizing::new(
        base64::engine::general_purpose::STANDARD
            .decode(b64.as_bytes())
            .ok()?,
    );
    let mut rest: &[u8] = raw.strip_prefix(b"openssh-key-v1\0")?;
    let take = |rest: &mut &[u8]| -> Option<Vec<u8>> {
        let (len, tail) = rest.split_at_checked(4)?;
        let n = u32::from_be_bytes(len.try_into().ok()?) as usize;
        let (v, tail) = tail.split_at_checked(n)?;
        *rest = tail;
        Some(v.to_vec())
    };
    // The cipher, the KDF and its options.
    let cipher = String::from_utf8(take(&mut rest)?).ok()?;
    take(&mut rest)?;
    take(&mut rest)?;
    let (count, tail) = rest.split_at_checked(4)?;
    if u32::from_be_bytes(count.try_into().ok()?) != 1 {
        return None;
    }
    rest = tail;
    Some(PrivateKeyHeader {
        cipher,
        public_blob: take(&mut rest)?,
    })
}

/// The SSHSIG namespace of the possession proof (review P261-C1).
pub const POSSESSION_NAMESPACE: &str = "update-desk-seal@update-desk";

/// How long each `ssh-keygen` of the proof may take.
const KEYGEN_TIMEOUT: Duration = Duration::from_secs(20);

/// Runs `program` with `args`, exactly the fixed environment, from `/`,
/// with `input` on its standard input; its exit status and standard
/// output, or `None` on a timeout or a failure to start.
fn run_bounded(
    program: &Path,
    args: &[&str],
    input: &[u8],
    home: &Path,
) -> Option<(bool, Vec<u8>)> {
    use std::io::{Read as _, Write as _};
    use std::process::{Command, Stdio};
    let mut child = Command::new(program)
        .args(args)
        .env_clear()
        .env("PATH", FixedEnv::STANDARD_PATH)
        .env("LANG", "C")
        .env("HOME", home)
        .env("SSH_ASKPASS_REQUIRE", "never")
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdin = child.stdin.take()?;
    let input = input.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = (&mut stdout).take(64 * 1024).read_to_end(&mut out);
        out
    });
    let deadline = std::time::Instant::now() + KEYGEN_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let _ = writer.join();
    let out = reader.join().ok()?;
    Some((status.success(), out))
}

/// A private directory of the desk's own, removed when dropped.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Proves that the desk holds the private key whose public half is `key`
/// (review P261-C1), as the authorisation of a sealing bundle: OpenSSH's
/// own `ssh-keygen` (`keygen`, the one beside the desk's checked `ssh`)
/// signs a fresh 32-byte random challenge with the private key file
/// `identity` (`-Y sign`, namespace [`POSSESSION_NAMESPACE`]), and
/// verifies that signature against `key` alone (`-Y verify` with an
/// allowed-signers file naming it). Only a private key that loads, is
/// whole and is `key`'s own makes a signature that verifies. A missing,
/// corrupt or inconsistent private key, an encrypted one (the desk's
/// `ssh` runs with no agent and asks for no passphrase, so it cannot use
/// one either), or a key replaced by another fails. The files go in a
/// private directory made exclusively under `scratch` and removed after.
pub fn prove_possession(
    keygen: &Path,
    identity: &Path,
    key: &PublicKey,
    scratch: &Path,
) -> Result<(), String> {
    use std::os::unix::fs::DirBuilderExt as _;
    let mut name = [0u8; 16];
    getrandom::fill(&mut name).map_err(|_| "no random name could be made".to_owned())?;
    let dir = scratch.join(format!(
        ".seal-proof-{}",
        name.iter().map(|b| format!("{b:02x}")).collect::<String>()
    ));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(|_| "the desk could not make a private directory for the key proof".to_owned())?;
    let scratch = Scratch(dir);
    let mut challenge = [0u8; 32];
    getrandom::fill(&mut challenge).map_err(|_| "no random challenge could be made".to_owned())?;
    let identity = identity
        .to_str()
        .ok_or_else(|| "the login key's path is not text".to_owned())?;
    let failed = || {
        "the desk could not sign with the login key's private key file, or the signature is \
         not the public key's beside it: the file is missing, damaged, encrypted, or another \
         key's; sealing with this key would lock the desk out, so no sealing bundle is made"
            .to_owned()
    };
    let (ok, sig) = run_bounded(
        keygen,
        &[
            "-q",
            "-Y",
            "sign",
            "-f",
            identity,
            "-n",
            POSSESSION_NAMESPACE,
        ],
        &challenge,
        &scratch.0,
    )
    .ok_or_else(|| "ssh-keygen did not run or did not finish".to_owned())?;
    if !ok || !sig.starts_with(b"-----BEGIN SSH SIGNATURE-----") {
        return Err(failed());
    }
    let sig_path = scratch.0.join("challenge.sig");
    let allowed = scratch.0.join("allowed_signers");
    std::fs::write(&sig_path, &sig).map_err(|_| failed())?;
    std::fs::write(&allowed, format!("update-desk {} {}\n", key.kind, key.body))
        .map_err(|_| failed())?;
    let (ok, _) = run_bounded(
        keygen,
        &[
            "-Y",
            "verify",
            "-f",
            allowed.to_str().ok_or_else(failed)?,
            "-I",
            "update-desk",
            "-n",
            POSSESSION_NAMESPACE,
            "-s",
            sig_path.to_str().ok_or_else(failed)?,
        ],
        &challenge,
        &scratch.0,
    )
    .ok_or_else(|| "ssh-keygen did not run or did not finish".to_owned())?;
    if ok { Ok(()) } else { Err(failed()) }
}

/// The desk's public key for `spec`'s login (PLAN Task 28b Part 1): the
/// key in `<identity>.pub`, the one whose fingerprint is the login's key
/// id ([`login_key_id`]). The bundle seals the control account with it.
/// Since review P260-C1 it must also be the public half the private key
/// file beside it states, unencrypted ([`private_key_header`]):
/// a `.pub` left over from an earlier key would otherwise become the
/// control account's only key and lock the desk out. `Err` (the reason,
/// naming no path) for a local host, a login on ssh's default identity,
/// whose key the desk cannot name (**designer's call**), a public key
/// file that does not hold one key of a type the seal takes, or a private
/// key file that cannot be read, is not in OpenSSH's own format, or
/// states another key.
pub fn login_public_key(spec: &HostSpec) -> Result<PublicKey, String> {
    let identity = match &spec.transport {
        HostKind::Local => return Err("a local host has no SSH login".into()),
        HostKind::Ssh { identity: None, .. } => {
            return Err(
                "the host's login uses ssh's default identity, so the desk cannot name the key \
                 to seal the control account with: give the login an identity file in the \
                 host's settings"
                    .into(),
            );
        }
        HostKind::Ssh {
            identity: Some(i), ..
        } => i,
    };
    let mut name = identity.as_os_str().to_owned();
    name.push(".pub");
    let text = read_capped(Path::new(&name), PUB_KEY_MAX)
        .map_err(|_| "the login key's public key cannot be read".to_owned())?;
    let key = PublicKey::parse(&text).ok_or_else(|| {
        "the login key's public key is not one Ed25519, ECDSA or RSA key".to_owned()
    })?;
    let id = login_key_id(spec).map_err(|e| e.to_string())?;
    if crate::enroll::fingerprint(&key.body).as_deref() != Some(id.as_str()) {
        return Err("the login key's public key is not its first key".into());
    }
    // Review P260-C1: the private key the desk offers states this key.
    let private = {
        use std::io::Read as _;
        let f = open_regular(identity)
            .map_err(|_| "the login key's private key file cannot be read".to_owned())?;
        let mut buf = zeroize::Zeroizing::new(Vec::new());
        f.take(PRIVATE_KEY_MAX + 1)
            .read_to_end(&mut buf)
            .map_err(|_| "the login key's private key file cannot be read".to_owned())?;
        if buf.len() as u64 > PRIVATE_KEY_MAX {
            return Err("the login key's private key file is too large".into());
        }
        let text = zeroize::Zeroizing::new(String::from_utf8_lossy(&buf).into_owned());
        private_key_header(&text)
    };
    let Some(header) = private else {
        return Err(
            "the login key's private key is not in OpenSSH's own format, so the desk cannot \
             confirm that the public key beside it is its own: rewrite it with ssh-keygen -p"
                .into(),
        );
    };
    use base64::Engine as _;
    let stated = base64::engine::general_purpose::STANDARD
        .decode(&key.body)
        .ok();
    if header.cipher != "none" {
        return Err(
            "the login key's private key is encrypted: the desk's ssh uses no agent and asks for \
             no passphrase, so it cannot use this key, and no sealing bundle is made"
                .into(),
        );
    }
    if stated.as_deref() != Some(header.public_blob.as_slice()) {
        return Err(
            "the login key's public key file is not the public half of its private key (an \
             old .pub left beside a new key?): sealing with it would lock the desk out, so no \
             sealing bundle is made"
                .into(),
        );
    }
    Ok(key)
}

/// Pi's account's login to `host` (PLAN Task 28b): the host's own login's
/// destination and identity, as `pi`. `None` for a local host.
pub fn pi_login(host: &HostSpec, pi: &str) -> Option<HostSpec> {
    let HostKind::Ssh {
        host: name,
        port,
        identity,
        ..
    } = &host.transport
    else {
        return None;
    };
    Some(HostSpec {
        id: host.id.clone(),
        name: host.name.clone(),
        transport: HostKind::Ssh {
            user: pi.to_owned(),
            host: name.clone(),
            port: *port,
            identity: identity.clone(),
        },
        accounts: Vec::new(),
    })
}

/// What a breach the wrapper found means to the owner.
pub fn breach_text(b: Breach, detail: Option<&str>) -> String {
    let at = detail.map(|d| format!(" ({d})")).unwrap_or_default();
    match b {
        Breach::NoAccountsFile => {
            "the host has no accounts file from a bundle that separates the accounts: create \
             the host's install bundle again and run its command"
                .to_owned()
        }
        Breach::AccountUnknown => format!(
            "an account the bundle names is not in the host's /etc/passwd exactly once, or has \
             uid 0{at}"
        ),
        Breach::SharedUid => format!("an account shares the control account's uid{at}"),
        Breach::ControlShell => {
            "the control account's shell is not /bin/sh: run the install command again".to_owned()
        }
        Breach::ControlHome => "the control account's home is /, not a plain path, or another \
                                account's home too"
            .to_owned(),
        Breach::NotSealed => format!(
            "the control account's home is not sealed: something on its way or in it is a link, \
             not root's, writable by group or others, has a POSIX ACL, or is on FUSE or network \
             storage{at}; run the install command again"
        ),
        Breach::Unexpected => format!(
            "the control account's sealed home holds something the layout does not{at}; run \
             the install command again"
        ),
        Breach::Io => format!("the wrapper could not read the accounts{at}"),
    }
}

/// Pi's account, when Part 1's accounts check passed (see the module
/// text), and why not.
async fn separation(
    d: &ProbeDeps<'_>,
    host: &HostSpec,
    dedicated: &str,
    systemd: bool,
    wrapper_trusted: bool,
    check: Option<AccountsCheck>,
) -> (Option<Separation>, Option<String>) {
    let not = |why: String| (None, Some(format!("Pi's account is not in place: {why}")));
    if matches!(host.transport, HostKind::Local) {
        return not(
            "the desk's own machine has no separate account for Pi's commands yet (PLAN Task \
             28b, decision 51)"
                .into(),
        );
    }
    let Some(pi) = pi_account_for(dedicated) else {
        return not(format!(
            "{dedicated} is too long a name for Pi's account ({dedicated}-pi)"
        ));
    };
    if host.accounts.iter().any(|a| a.user == pi) {
        return not(format!(
            "{pi}, Pi's account, is also listed as a per-user account"
        ));
    }
    let key = match login_public_key(host) {
        Ok(k) => k,
        Err(why) => return not(why),
    };
    if !wrapper_trusted {
        return not("it is confirmed only by the desk's trusted root wrapper".into());
    }
    let Some(check) = check else {
        return not(
            "the wrapper gave no accounts check: create the host's install bundle again and run \
             its command"
                .into(),
        );
    };
    if let Some(b) = check.breach {
        return not(breach_text(b, check.detail.as_deref()));
    }
    let mut users: Vec<String> = host.accounts.iter().map(|a| a.user.clone()).collect();
    users.sort();
    let names_match = check
        .accounts
        .as_ref()
        .is_some_and(|a| a.control == dedicated && a.pi == pi && a.users == users);
    if !names_match {
        return not(
            "the accounts installed on the host are not this host's (its login or per-user \
             accounts changed): create the install bundle again and run its command"
                .into(),
        );
    }
    if check.authorized_keys_sha256.as_deref()
        != Some(&sha256_hex(key.authorized_keys().as_bytes()))
    {
        return not(
            "the control account's authorized_keys is not the desk's login key alone: create \
             the install bundle again and run its command"
                .into(),
        );
    }
    let Some(spec) = pi_login(host, &pi) else {
        return not("a local host has no SSH login".into());
    };
    match reads_as(d, &spec).await {
        Ok(seen) if seen == pi => {}
        _ => {
            return not(format!(
                "Pi's account {pi} did not answer as itself through its login"
            ));
        }
    }
    let Ok(login_key_id) = login_key_id(&spec) else {
        return not("Pi's login key cannot be identified".into());
    };
    let user_manager = systemd && user_manager(d, &spec, &pi).await;
    (
        Some(Separation {
            pi_account: pi,
            login_key_id,
            user_manager,
        }),
        None,
    )
}

/// The systemd version `systemctl --version` names on its first line
/// (`systemd 257 (257.9-1)`).
pub fn systemd_version(out: &str) -> Option<u32> {
    let mut w = out.lines().next()?.split_ascii_whitespace();
    if w.next()? != "systemd" {
        return None;
    }
    w.next()?.parse().ok()
}

/// What asking the wrapper found: the record's wrapper, what the probe
/// says about the path ([`WrapperSeen::Installed`] only for the trusted
/// release), why no wrapper is recorded or why the recorded one is not
/// actionable, the trusted wrapper's checks, and when the `status` was
/// signed.
struct Recognised {
    install: Option<ud_core::enrolment::WrapperInstall>,
    seen: WrapperSeen,
    note: Option<String>,
    checks: root::ProbeChecks,
    signed_at: Option<i64>,
}

/// Asks the wrapper who it is (see the module text).
async fn recognise(
    d: &ProbeDeps<'_>,
    host: &HostSpec,
    systemd: bool,
    seen: WrapperSeen,
) -> Recognised {
    let not = |why: String| Recognised {
        install: None,
        seen,
        note: Some(why),
        checks: root::ProbeChecks::default(),
        signed_at: None,
    };
    if seen == WrapperSeen::Absent {
        return not(format!(
            "nothing is installed at {WRAPPER_PATH}: install the host's bundle"
        ));
    }
    if !systemd {
        return not("the host has no systemd, which the root wrapper needs".into());
    }
    let Some(access) = &d.wrapper else {
        return not("the desk does not ask the wrapper here".into());
    };
    let Ok(id) = RequestId::random() else {
        return not("no random request id could be made".into());
    };
    let signed = match access.signer.sign_probe(&host.id, &id) {
        None => {
            return not(
                "the host has no request key yet: create its install bundle on its install page, \
                 install it, then re-check"
                    .into(),
            );
        }
        Some(Err(e)) => return not(format!("the probe could not be signed: {e}")),
        Some(Ok(s)) => s,
    };
    let version = run(d, host, &argv(&["systemctl", "--version"]), PROBE_OUTPUT)
        .await
        .ok()
        .filter(|o| o.code == Some(0))
        .and_then(|o| systemd_version(&o.stdout));
    match version {
        None => return not("systemctl --version did not name a systemd version".into()),
        Some(v) if v < MIN_SYSTEMD => {
            return not(format!(
                "systemd {v} is older than {MIN_SYSTEMD}, which the root wrapper needs"
            ));
        }
        Some(_) => {}
    }
    let mut log = root::OutputLog::new(access.redactor.clone());
    let answer = root::send_probe(d.transport, host, &signed, &mut log, &access.redactor).await;
    let why = match answer {
        Ok((w, _, checks)) => match w.sha256 {
            Some(sha256) if !(d.contains_secret)(&w.version) && !(d.contains_secret)(&sha256) => {
                let install = ud_core::enrolment::WrapperInstall {
                    version: w.version,
                    sha256,
                };
                if install.validate().is_ok() {
                    let found = |seen, note: Option<String>, checks| Recognised {
                        install: Some(install.clone()),
                        seen,
                        note,
                        checks,
                        signed_at: Some(signed.signed_at),
                    };
                    return match &access.trusted {
                        Some(t) if t.sha256 == install.sha256 => {
                            found(WrapperSeen::Installed, None, checks)
                        }
                        Some(_) => found(
                            WrapperSeen::NotCurrent,
                            Some(NOT_CURRENT.to_owned()),
                            root::ProbeChecks::default(),
                        ),
                        None => found(
                            WrapperSeen::NotCurrent,
                            Some(
                                "the desk trusts no release wrapper yet: start it with the \
                                 release ud-root (beside the program, or --root-wrapper FILE), \
                                 then re-check"
                                    .to_owned(),
                            ),
                            root::ProbeChecks::default(),
                        ),
                    };
                }
                "the wrapper's answer cannot be recorded".to_owned()
            }
            _ => "the wrapper did not report its SHA-256".to_owned(),
        },
        Err(ClientError::TestBuild) => {
            "a test build of the wrapper answered; install the release wrapper".to_owned()
        }
        Err(ClientError::Refused { code, .. }) => format!(
            "the wrapper refused the probe ({}): run the install command again (the key or host \
             id may differ), and check the host's clock",
            code.as_str()
        ),
        Err(ClientError::Transport(_) | ClientError::NoAnswer(_)) => {
            "the wrapper did not answer through sudo: is the sudoers rule installed?".to_owned()
        }
        Err(e) => e.to_string(),
    };
    not(why)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::FakeTransport;
    use serde_json::{Value, json};
    use std::sync::{Arc, Mutex};
    use ud_core::redact::Redactor;

    const KEY: [u8; 32] = [0x5a; 32];

    fn host() -> HostSpec {
        HostSpec::ssh(
            "demo-web",
            "Demo",
            "update-desk",
            "demo-web.example",
            None,
            None,
        )
        .unwrap()
    }

    fn out(code: i32, stdout: &str) -> Result<CmdOutput, TransportError> {
        Ok(CmdOutput {
            code: Some(code),
            stdout: stdout.into(),
            stderr: String::new(),
            program_path: None,
        })
    }

    /// The probe's ordinary commands, answered for a host with systemd and
    /// `systemd_version`; `answer` makes the wrapper's answer from the
    /// decoded request id (`None`: `sudo` fails with no answer).
    fn fake(
        systemd_version: u32,
        answer: impl Fn(&str) -> Option<Value> + Send + Sync + 'static,
    ) -> FakeTransport {
        FakeTransport::new(move |h, a| {
            let a: Vec<&str> = a.iter().map(String::as_str).collect();
            match a.as_slice() {
                ["id", "-un"] => match &h.transport {
                    HostKind::Ssh { user, .. } => out(0, &format!("{user}\n")),
                    HostKind::Local => out(0, "update-desk\n"),
                },
                ["test", "-d", "/run/systemd/system"] => out(0, ""),
                ["getent", "passwd"] => out(0, "update-desk:x:990:990::/var/lib/ud:/bin/sh\n"),
                ["date", "-u", "+%s"] => out(0, "1800000000\n"),
                ["loginctl", ..] => out(0, "yes\n"),
                ["systemctl", "--version"] => out(
                    0,
                    &format!("systemd {systemd_version} ({systemd_version}.1-1)\n+PAM +AUDIT\n"),
                ),
                [.., "--property=Version"] => out(0, "Version=257\n"),
                _ => Err(TransportError::NotFound),
            }
        })
        .with_input_handler(move |h, a, input| {
            assert_eq!(a, root::sudo_argv());
            let m = ud_root_proto::decode(input, &KEY).unwrap();
            assert_eq!(m.kind, ud_root_proto::Kind::Status);
            assert_eq!(m.host_id, h.id);
            assert_eq!(m.item_id, root::PROBE_ITEM_ID);
            assert!(m.act.is_none());
            // Sealed for the message, as the wrapper seals every answer to
            // a message it authenticated (review P226-C1); `"unsealed"`
            // writes the rest plain, as an older wrapper, or the wrapper
            // refusing before it authenticates a message, does.
            match answer(&m.request_id) {
                Some(mut v) => {
                    if v.as_object_mut().unwrap().remove("unsealed").is_some() {
                        return out(0, &format!("{v}\n"));
                    }
                    // Sealed with another request key's reply key than the
                    // host's.
                    let other = v.as_object_mut().unwrap().remove("other_key").is_some();
                    let a: ud_root_proto::Answer = serde_json::from_value(v).unwrap();
                    let line = if other {
                        let (msg, mac) = ud_root_proto::decode_with_mac(input, &KEY).unwrap();
                        let key = ud_root_proto::seal::ReplyKey::derive(
                            &ud_root_proto::KeyBytes([0x11; 32]),
                            &mac,
                        )
                        .unwrap();
                        ud_root_proto::seal::seal(
                            &ud_root_proto::Sealed {
                                kind: msg.kind,
                                request_id: msg.request_id,
                                host_id: msg.host_id,
                                run_id: msg.run_id,
                                item_id: msg.item_id,
                                answer: a,
                            },
                            &key,
                        )
                        .unwrap()
                    } else {
                        ud_root_proto::seal::seal_for(input, &KEY, &a).unwrap()
                    };
                    out(0, &format!("{}\n", String::from_utf8(line).unwrap()))
                }
                None => out(1, ""),
            }
        })
    }

    struct Signer {
        has_key: bool,
        asked: Mutex<Vec<String>>,
    }

    impl ProbeSigner for Signer {
        fn sign_probe(&self, host_id: &str, id: &RequestId) -> Option<Result<Signed, SignError>> {
            self.asked.lock().unwrap().push(host_id.to_owned());
            self.has_key.then(|| {
                root::sign_probe_status(
                    &ud_root_proto::KeyBytes(KEY),
                    id,
                    host_id,
                    chrono::DateTime::from_timestamp(1_800_000_000, 0).unwrap(),
                )
            })
        }
    }

    /// The release the tests' desk trusts.
    fn trusted() -> WrapperInstall {
        WrapperInstall {
            version: "0.1.0".into(),
            sha256: "ab".repeat(32),
        }
    }

    async fn run_probe(t: &FakeTransport, signer: &Signer) -> Probed {
        run_probe_trusting(t, signer, Some(trusted())).await
    }

    async fn run_probe_trusting(
        t: &FakeTransport,
        signer: &Signer,
        trusted: Option<WrapperInstall>,
    ) -> Probed {
        let env = FixedEnv::standard(None);
        let now = || chrono::DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let no_secret = |_: &str| false;
        let d = ProbeDeps {
            transport: t,
            env: &env,
            timeout: Duration::from_secs(5),
            staged: None,
            now: &now,
            contains_secret: &no_secret,
            wrapper: Some(WrapperProbe {
                signer,
                redactor: Arc::new(Redactor::new(Arc::new(ud_core::clock::SystemClock))),
                trusted,
            }),
        };
        probe(
            &d,
            &host(),
            Some(format!("SHA256:{}", "A".repeat(43))),
            Vec::new(),
        )
        .await
        .unwrap()
    }

    fn signer(has_key: bool) -> Signer {
        Signer {
            has_key,
            asked: Mutex::new(Vec::new()),
        }
    }

    fn answered(version: &str, sha: &str) -> impl Fn(&str) -> Option<Value> + Send + Sync + use<> {
        let (version, sha) = (version.to_owned(), sha.to_owned());
        move |rid| {
            Some(json!({
                "wrapper": {"version": version, "sha256": sha},
                "reply": {"request_id": rid, "state": "unknown"},
            }))
        }
    }

    #[tokio::test]
    async fn probe_without_a_request_key_never_asks_the_wrapper() {
        let t = fake(257, |_| panic!("asked"));
        let s = signer(false);
        let p = run_probe(&t, &s).await;
        assert_eq!(*s.asked.lock().unwrap(), ["demo-web"]);
        assert!(t.inputs().is_empty());
        assert!(
            !t.calls()
                .iter()
                .any(|(_, a)| a.iter().any(|x| x == "--version"))
        );
        assert_eq!(p.enrolment.capability.wrapper, None);
        assert_eq!(p.wrapper, WrapperSeen::Unreadable);
        assert!(p.wrapper_note.unwrap().contains("no request key"));
        // Lingering and each user manager are still read (Part A).
        assert!(p.enrolment.accounts[0].user_manager);
    }

    #[tokio::test]
    async fn probe_records_the_wrapper_that_answers() {
        let sha = "ab".repeat(32);
        let t = fake(257, answered("0.1.0", &sha));
        let p = run_probe(&t, &signer(true)).await;
        assert_eq!(
            p.enrolment.capability.wrapper,
            Some(ud_core::enrolment::WrapperInstall {
                version: "0.1.0".into(),
                sha256: sha,
            })
        );
        assert_eq!(p.wrapper, WrapperSeen::Installed);
        assert_eq!(p.wrapper_note, None);
        assert!(p.enrolment.capability.wrapper_trusted);
        assert_eq!(
            p.enrolment.capability.actionable_wrapper(),
            p.enrolment.capability.wrapper.as_ref()
        );
        assert_eq!(t.inputs().len(), 1, "one signed status");
        p.enrolment.validate().unwrap();
        // PLAN Task 28b Part 1: no accounts check, and a login on ssh's
        // default identity, whose key the desk cannot name: Pi's account is
        // not in place.
        assert_eq!(p.enrolment.capability.separation, None);
        assert!(
            p.separation_note
                .as_deref()
                .unwrap()
                .contains("ssh's default identity"),
            "{:?}",
            p.separation_note
        );
    }

    /// Review P194-C1: an older release answering the same protocol is
    /// observed and recorded, but not trusted, so not actionable; nor is
    /// any wrapper while the desk trusts no release.
    #[tokio::test]
    async fn probe_does_not_trust_a_wrapper_that_is_not_the_trusted_release() {
        let older = "ef".repeat(32);
        let t = fake(257, answered("0.0.9", &older));
        let p = run_probe(&t, &signer(true)).await;
        assert_eq!(
            p.enrolment.capability.wrapper,
            Some(WrapperInstall {
                version: "0.0.9".into(),
                sha256: older.clone(),
            }),
            "observed as it reported itself"
        );
        assert!(!p.enrolment.capability.wrapper_trusted);
        assert_eq!(p.enrolment.capability.actionable_wrapper(), None);
        assert_eq!(p.wrapper, WrapperSeen::NotCurrent);
        assert_eq!(p.wrapper_note.as_deref(), Some(NOT_CURRENT));
        p.enrolment.validate().unwrap();
        // The trusted release's own hash, while the desk trusts nothing.
        let t = fake(257, answered("0.1.0", &trusted().sha256));
        let p = run_probe_trusting(&t, &signer(true), None).await;
        assert_eq!(p.enrolment.capability.wrapper, Some(trusted()));
        assert_eq!(p.enrolment.capability.actionable_wrapper(), None);
        assert_eq!(p.wrapper, WrapperSeen::NotCurrent);
        assert!(
            p.wrapper_note
                .unwrap()
                .contains("trusts no release wrapper")
        );
    }

    #[tokio::test]
    async fn probe_records_no_wrapper_it_cannot_trust() {
        let sha = "ab".repeat(32);
        // Each case: the answer, and what the note must say.
        type Answerer = Box<dyn Fn(&str) -> Option<Value> + Send + Sync>;
        let cases: Vec<(Answerer, &str)> = vec![
            (
                Box::new({
                    let sha = sha.clone();
                    move |rid| {
                        Some(json!({"wrapper": {"version": "0.1.0", "sha256": sha},
                            "test_hooks": true,
                            "reply": {"request_id": rid, "state": "unknown"}}))
                    }
                }),
                "test build",
            ),
            (
                Box::new(|_| {
                    Some(json!({"wrapper": {"version": "0.1.0"},
                        "refused": {"code": "expired"}}))
                }),
                "refused the probe (expired)",
            ),
            // Review P226-C1: a refusal before the wrapper authenticated
            // the message cannot be sealed, and is not read.
            (
                Box::new(|_| {
                    Some(json!({"wrapper": {"version": "0.1.0"}, "unsealed": true,
                        "refused": {"code": "bad_mac"}}))
                }),
                "no answer the desk can verify: run the install command again",
            ),
            // An older wrapper, which does not seal its answers.
            (
                Box::new({
                    let sha = sha.clone();
                    move |rid| {
                        Some(json!({"wrapper": {"version": "0.1.0", "sha256": sha},
                            "unsealed": true,
                            "reply": {"request_id": rid, "state": "unknown"}}))
                    }
                }),
                "run the install command again",
            ),
            (Box::new(|_| None), "is the sudoers rule installed"),
            (
                Box::new(|rid| {
                    Some(json!({"wrapper": {"version": "0.1.0"},
                        "reply": {"request_id": rid, "state": "unknown"}}))
                }),
                "did not report its SHA-256",
            ),
            (
                Box::new(|_| {
                    Some(
                        json!({"wrapper": {"version": "0.1.0", "sha256": "ab".repeat(32)},
                        "reply": {"request_id": "0".repeat(32), "state": "unknown"}}),
                    )
                }),
                "no answer the desk can verify",
            ),
        ];
        for (answer, why) in cases {
            let t = fake(257, answer);
            let p = run_probe(&t, &signer(true)).await;
            assert_eq!(p.enrolment.capability.wrapper, None, "{why}");
            assert_ne!(p.wrapper, WrapperSeen::Installed);
            let note = p.wrapper_note.unwrap();
            assert!(note.contains(why), "{note}");
        }
    }

    #[tokio::test]
    async fn probe_needs_systemd_240() {
        let t = fake(239, |_| panic!("asked"));
        let p = run_probe(&t, &signer(true)).await;
        assert!(t.inputs().is_empty(), "no status below 240");
        assert_eq!(p.enrolment.capability.wrapper, None);
        assert!(
            p.wrapper_note
                .unwrap()
                .contains("systemd 239 is older than 240")
        );
        let t = fake(240, answered("0.1.0", &"cd".repeat(32)));
        let p = run_probe(&t, &signer(true)).await;
        assert_eq!(
            p.enrolment.capability.wrapper,
            Some(WrapperInstall {
                version: "0.1.0".into(),
                sha256: "cd".repeat(32),
            })
        );
    }

    /// A host card naming Pi's account as a per-user login is refused with
    /// the enrolment's reason before anything is sent, and nothing logs in
    /// as Pi's account; another per-user login on the same card is logged
    /// in as.
    #[tokio::test]
    async fn probe_refuses_pis_account_by_name_before_logging_in() {
        for (account, refused) in [("update-desk-pi", true), ("alice", false)] {
            let seen = Arc::new(Mutex::new(Vec::<String>::new()));
            let logins = seen.clone();
            let t = FakeTransport::new(move |h, a| {
                let user = match &h.transport {
                    HostKind::Ssh { user, .. } => user.clone(),
                    HostKind::Local => "update-desk".into(),
                };
                logins.lock().unwrap().push(user.clone());
                let a: Vec<&str> = a.iter().map(String::as_str).collect();
                match a.as_slice() {
                    ["id", "-un"] => out(0, &format!("{user}\n")),
                    ["test", "-d", "/run/systemd/system"] => out(0, ""),
                    _ => Err(TransportError::NotFound),
                }
            });
            let env = FixedEnv::standard(None);
            let now = || chrono::DateTime::from_timestamp(1_800_000_000, 0).unwrap();
            let no_secret = |_: &str| false;
            let d = ProbeDeps {
                transport: &t,
                env: &env,
                timeout: Duration::from_secs(5),
                staged: None,
                now: &now,
                contains_secret: &no_secret,
                wrapper: None,
            };
            let card = host().with_accounts(&[(account, None)]).unwrap();
            let r = probe(
                &d,
                &card,
                Some(format!("SHA256:{}", "A".repeat(43))),
                Vec::new(),
            )
            .await;
            let seen = seen.lock().unwrap().clone();
            if refused {
                assert!(seen.is_empty(), "{seen:?}");
                match r {
                    Err(ProbeError::Answer(why)) => assert_eq!(
                        why,
                        "update-desk-pi is Pi's account, which is never enrolled as a per-user \
                         account"
                    ),
                    other => panic!("{other:?}"),
                }
            } else {
                assert!(seen.iter().any(|u| u == account), "{seen:?}");
            }
        }
    }

    /// A host card naming `root` as a per-user login is refused with the
    /// enrolment's reason before anything is sent: nothing logs in as
    /// root, nor through the control login.
    #[tokio::test]
    async fn probe_refuses_a_root_per_user_login_by_name_before_logging_in() {
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let logins = seen.clone();
        let t = FakeTransport::new(move |h, a| {
            let user = match &h.transport {
                HostKind::Ssh { user, .. } => user.clone(),
                HostKind::Local => "update-desk".into(),
            };
            logins.lock().unwrap().push(user.clone());
            let a: Vec<&str> = a.iter().map(String::as_str).collect();
            match a.as_slice() {
                ["id", "-un"] => out(0, &format!("{user}\n")),
                ["test", "-d", "/run/systemd/system"] => out(0, ""),
                _ => Err(TransportError::NotFound),
            }
        });
        let env = FixedEnv::standard(None);
        let now = || chrono::DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let no_secret = |_: &str| false;
        let d = ProbeDeps {
            transport: &t,
            env: &env,
            timeout: Duration::from_secs(5),
            staged: None,
            now: &now,
            contains_secret: &no_secret,
            wrapper: None,
        };
        let card = host().with_accounts(&[("root", None)]).unwrap();
        let r = probe(
            &d,
            &card,
            Some(format!("SHA256:{}", "A".repeat(43))),
            Vec::new(),
        )
        .await;
        assert!(t.calls().is_empty(), "{:?}", t.calls());
        assert!(seen.lock().unwrap().is_empty());
        match r {
            Err(ProbeError::Answer(why)) => {
                assert_eq!(why, "root is never enrolled as a per-user account");
                assert_eq!(
                    Some(why),
                    enrolment::per_user_name_refusal("update-desk", "root")
                );
            }
            other => panic!("{other:?}"),
        }
    }

    /// An `openssh-key-v1` private key file stating `pub_b64`'s blob, its
    /// private part a synthetic placeholder (PLAN Task 28b, review
    /// P260-C1).
    pub(crate) fn openssh_private_key(pub_b64: &str, keys: u32) -> String {
        use base64::Engine as _;
        let e = base64::engine::general_purpose::STANDARD;
        let s = |v: &[u8]| {
            let mut out = (v.len() as u32).to_be_bytes().to_vec();
            out.extend_from_slice(v);
            out
        };
        let mut raw = b"openssh-key-v1\0".to_vec();
        raw.extend(s(b"none"));
        raw.extend(s(b"none"));
        raw.extend(s(b""));
        raw.extend(keys.to_be_bytes());
        for _ in 0..keys {
            raw.extend(s(&e.decode(pub_b64).unwrap()));
        }
        raw.extend(s(b"synthetic private part"));
        let body = e.encode(&raw);
        let mut text = "-----BEGIN OPENSSH PRIVATE KEY-----\n".to_owned();
        for c in body.as_bytes().chunks(70) {
            text.push_str(std::str::from_utf8(c).unwrap());
            text.push('\n');
        }
        text.push_str("-----END OPENSSH PRIVATE KEY-----\n");
        text
    }

    const PUB_A: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIEBBQkNERUZHSElKS0xNTk9QUVJTVFVWV1hZWltcXV5f";
    const PUB_B: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIGBhYmNkZWZnaGlqa2xtbm9wcXJzdHV2d3h5ent8fX5/";

    /// Review P260-C1: the sealed key must be the public half the private
    /// key states; a stale `.pub`, another format, two keys or no readable
    /// private key give no seal.
    #[test]
    fn the_sealed_key_is_the_private_keys_own() {
        let dir = tempfile::tempdir().unwrap();
        let id = dir.path().join("desk_ed25519");
        let spec = HostSpec::ssh(
            "demo-web",
            "Demo",
            "update-desk",
            "demo-web.example",
            None,
            Some(id.to_str().unwrap()),
        )
        .unwrap();
        std::fs::write(
            dir.path().join("desk_ed25519.pub"),
            format!("ssh-ed25519 {PUB_A} desk\n"),
        )
        .unwrap();
        // No private key.
        let e = login_public_key(&spec).unwrap_err();
        assert!(e.contains("private key file cannot be read"), "{e}");
        // The matching private key.
        std::fs::write(&id, openssh_private_key(PUB_A, 1)).unwrap();
        let k = login_public_key(&spec).unwrap();
        assert_eq!(k.body, PUB_A);
        // A new private key beside the old `.pub`.
        std::fs::write(&id, openssh_private_key(PUB_B, 1)).unwrap();
        let e = login_public_key(&spec).unwrap_err();
        assert!(e.contains("not the public half of its private key"), "{e}");
        // Two keys in one file, and a PEM key, cannot be confirmed.
        for text in [
            openssh_private_key(PUB_A, 2),
            "-----BEGIN RSA PRIVATE KEY-----\nAAAA\n-----END RSA PRIVATE KEY-----\n".to_owned(),
            openssh_private_key(PUB_A, 1).replace("-----END OPENSSH PRIVATE KEY-----\n", ""),
        ] {
            std::fs::write(&id, text).unwrap();
            let e = login_public_key(&spec).unwrap_err();
            assert!(e.contains("not in OpenSSH's own format"), "{e}");
        }
        // Review P261-C1: an encrypted key cannot be the desk's.
        let encrypted = {
            use base64::Engine as _;
            let e = base64::engine::general_purpose::STANDARD;
            let text = openssh_private_key(PUB_A, 1);
            let body: String = text.lines().filter(|l| !l.starts_with("-----")).collect();
            let raw = e.decode(body).unwrap();
            // `none` (4 bytes) becomes `aes256-ctr` (10 bytes).
            let mut out = raw[..15].to_vec();
            out.extend(10u32.to_be_bytes());
            out.extend(b"aes256-ctr");
            out.extend(&raw[15 + 4 + 4..]);
            format!(
                "-----BEGIN OPENSSH PRIVATE KEY-----\n{}\n-----END OPENSSH PRIVATE KEY-----\n",
                e.encode(out)
            )
        };
        assert_eq!(private_key_header(&encrypted).unwrap().cipher, "aes256-ctr");
        std::fs::write(&id, encrypted).unwrap();
        let e = login_public_key(&spec).unwrap_err();
        assert!(e.contains("is encrypted"), "{e}");
        assert_eq!(
            private_key_header(&openssh_private_key(PUB_A, 1)),
            Some(PrivateKeyHeader {
                cipher: "none".into(),
                public_blob: {
                    use base64::Engine as _;
                    base64::engine::general_purpose::STANDARD
                        .decode(PUB_A)
                        .unwrap()
                },
            })
        );
    }

    /// OpenSSH's `ssh-keygen` on this host: the tests of the possession
    /// proof need the real program.
    fn keygen() -> PathBuf {
        let p = PathBuf::from("/usr/bin/ssh-keygen");
        assert!(
            p.exists(),
            "the possession proof's tests need OpenSSH's ssh-keygen at /usr/bin/ssh-keygen"
        );
        p
    }

    /// A real key pair made by `ssh-keygen` at `dir/name`, its public half
    /// as [`PublicKey::parse`] reads it.
    fn real_key(dir: &Path, name: &str, kind: &str) -> (PathBuf, PublicKey) {
        let path = dir.join(name);
        let ok = std::process::Command::new(keygen())
            .args(["-q", "-t", kind, "-N", "", "-C", "test", "-f"])
            .arg(&path)
            .stdin(std::process::Stdio::null())
            .status()
            .unwrap()
            .success();
        assert!(ok, "ssh-keygen -t {kind}");
        let mut pubname = path.as_os_str().to_owned();
        pubname.push(".pub");
        let k = PublicKey::parse(&std::fs::read_to_string(pubname).unwrap()).unwrap();
        (path, k)
    }

    fn spec_with(identity: &Path) -> HostSpec {
        HostSpec::ssh(
            "demo-web",
            "Demo",
            "update-desk",
            "demo-web.example",
            None,
            Some(identity.to_str().unwrap()),
        )
        .unwrap()
    }

    /// A private key file as `ssh-keygen` would accept it: mode 0600, so a
    /// refusal is about its contents, never its mode.
    fn write600(p: &Path, text: &str) {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::write(p, text).unwrap();
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600)).unwrap();
    }

    /// The base64 body of an OpenSSH private key file, decoded.
    fn decoded(text: &str) -> Vec<u8> {
        use base64::Engine as _;
        let body: String = text.lines().filter(|l| !l.starts_with("-----")).collect();
        base64::engine::general_purpose::STANDARD
            .decode(body)
            .unwrap()
    }

    fn encoded(raw: &[u8]) -> String {
        use base64::Engine as _;
        let body = base64::engine::general_purpose::STANDARD.encode(raw);
        let mut text = "-----BEGIN OPENSSH PRIVATE KEY-----\n".to_owned();
        for c in body.as_bytes().chunks(70) {
            text.push_str(std::str::from_utf8(c).unwrap());
            text.push('\n');
        }
        text.push_str("-----END OPENSSH PRIVATE KEY-----\n");
        text
    }

    /// Where the header of an `openssh-key-v1` file ends: after its one
    /// public key blob.
    fn header_len(raw: &[u8]) -> usize {
        let mut at = b"openssh-key-v1\0".len();
        let skip = |at: &mut usize| {
            let n = u32::from_be_bytes(raw[*at..*at + 4].try_into().unwrap()) as usize;
            *at += 4 + n;
        };
        for _ in 0..3 {
            skip(&mut at);
        }
        at += 4;
        skip(&mut at);
        at
    }

    /// Review P261-C1: possession of the matching private key is proved by
    /// a signature it makes over a fresh challenge, verified against the
    /// public key alone. Real keys of two types pass; a missing, corrupt or
    /// inconsistent private key, and a key replaced by another beside the
    /// same `.pub`, fail.
    #[test]
    fn possession_of_the_matching_private_key_is_proved_by_a_signature() {
        let dir = tempfile::tempdir().unwrap();
        let scratch = dir.path().join("scratch");
        std::fs::create_dir(&scratch).unwrap();
        let (ed, ed_pub) = real_key(dir.path(), "desk_ed25519", "ed25519");
        let (ec, ec_pub) = real_key(dir.path(), "desk_ecdsa", "ecdsa");
        let (other, _) = real_key(dir.path(), "other_ed25519", "ed25519");
        let kg = keygen();
        for (id, k) in [(&ed, &ed_pub), (&ec, &ec_pub)] {
            assert_eq!(login_public_key(&spec_with(id)).unwrap(), k.clone());
            prove_possession(&kg, id, k, &scratch).unwrap();
        }
        assert_eq!(
            std::fs::read_dir(&scratch).unwrap().count(),
            0,
            "the proof's files are removed"
        );
        let refused = |id: &Path, k: &PublicKey| {
            let e = prove_possession(&kg, id, k, &scratch).unwrap_err();
            assert!(e.contains("could not sign"), "{e}");
        };
        // Another key's private half: it signs, but not as this key.
        refused(&other, &ed_pub);
        // Missing.
        refused(&dir.path().join("absent"), &ed_pub);
        let good = std::fs::read_to_string(&ed).unwrap();
        let raw = decoded(&good);
        let h = header_len(&raw);
        // Corrupt: the private part's bytes changed, the header intact.
        let mut bad = raw.clone();
        for b in &mut bad[h + 8..h + 40] {
            *b ^= 0x5a;
        }
        let corrupt = dir.path().join("corrupt");
        write600(&corrupt, &encoded(&bad));
        assert_eq!(
            private_key_header(&encoded(&bad)).unwrap().public_blob,
            private_key_header(&good).unwrap().public_blob,
            "the header still says the key's own"
        );
        refused(&corrupt, &ed_pub);
        // Inconsistent: this key's header over another key's private part.
        let other_raw = decoded(&std::fs::read_to_string(&other).unwrap());
        let mut mixed = raw[..h].to_vec();
        mixed.extend(&other_raw[header_len(&other_raw)..]);
        let inconsistent = dir.path().join("inconsistent");
        write600(&inconsistent, &encoded(&mixed));
        refused(&inconsistent, &ed_pub);
        // Truncated: the private part cut short.
        let truncated = dir.path().join("truncated");
        write600(&truncated, &encoded(&raw[..h + 16]));
        refused(&truncated, &ed_pub);
        // Replaced after enrolment: a new pair at the same path is the new
        // key's own, so it proves the new key, never the old one.
        std::fs::copy(&other, &ed).unwrap();
        refused(&ed, &ed_pub);
    }

    #[test]
    fn systemd_versions_read() {
        assert_eq!(
            systemd_version("systemd 257 (257.9-1~deb13u1)\n+PAM"),
            Some(257)
        );
        assert_eq!(systemd_version("systemd 240\n"), Some(240));
        assert_eq!(systemd_version("elogind 252\n"), None);
        assert_eq!(systemd_version(""), None);
        assert_eq!(systemd_version("systemd x\n"), None);
    }

    /// A complete, valid separation check for `host()` (PLAN Task 28b Part
    /// 2 Batch 1): every field present, the trusted wrapper's, no refusal.
    fn valid_check() -> SeparationCheck {
        use ud_root_proto::reply::{
            CheckedIdentity as Id, PolkitFacts, PolkitState, TransitionFacts,
        };
        SeparationCheck {
            profile: Some("debian13-stock".into()),
            profile_version: Some(1),
            family: Some("netinst".into()),
            host_id: Some("demo-web".into()),
            wrapper_sha256: Some(trusted().sha256),
            control: Some(Id {
                name: "update-desk".into(),
                uid: 990,
                aliases: Vec::new(),
            }),
            pi: Some(Id {
                name: "update-desk-pi".into(),
                uid: 991,
                aliases: Vec::new(),
            }),
            enrolled: Some(Vec::new()),
            transition: Some(TransitionFacts {
                state: TransitionState::Complete,
                nonce: "0f".repeat(16),
                profile_version: 1,
                wrapper_release: trusted().sha256,
                digest: "cd".repeat(32),
            }),
            polkit: Some(PolkitFacts {
                state: PolkitState::Active,
                process_start: Some(4242),
                load_report: true,
            }),
            checked_at: Some(1_800_000_000),
            refusals: Some(Vec::new()),
        }
    }

    fn no_secret(_: &str) -> bool {
        false
    }

    fn expected<'a>(enrolled: &'a [String], trusted: &'a str) -> Expected<'a> {
        Expected {
            host_id: "demo-web",
            control: "update-desk",
            pi: "update-desk-pi",
            enrolled,
            trusted_sha256: Some(trusted),
            answered_sha256: Some(trusted),
            signed_at: 1_800_000_000,
            received_ms: 1_800_000_000_000,
            clock_offset_ms: 500,
            contains_secret: &no_secret,
        }
    }

    fn reasons(v: &Verdict) -> String {
        match v {
            Verdict::Passed(_) => "passed".into(),
            Verdict::Refused { reasons, .. } => reasons.join(" | "),
        }
    }

    /// PLAN Task 28b Part 2 Batch 1.1 (A1): valid evidence passes; each
    /// missing field, a wrong host, key, wrapper or revision, an
    /// unsupported profile, version or family, a reported unreadable
    /// input, a transition record that is not complete or from another
    /// release, and a Part 1-only record each refuse.
    #[tokio::test]
    async fn separation_result_is_bound_and_complete() {
        use ud_root_proto::reply::{CheckRefusal, CheckedIdentity as Id, EnrolledIdentity};
        let sha = trusted().sha256;
        let none: Vec<String> = Vec::new();
        let ok = validate_separation(&valid_check(), &expected(&none, &sha));
        let Verdict::Passed(c) = &ok else {
            panic!("valid evidence passes: {}", reasons(&ok));
        };
        assert_eq!(c.profile.text(), "debian13-stock 1 (netinst)");
        assert_eq!(c.facts.pi.uid, 991);
        assert_eq!(c.checked_at.timestamp(), 1_800_000_000);
        // Each case: the check, and what the refusal names.
        let v = valid_check;
        let mut cases: Vec<(SeparationCheck, &str)> = vec![
            (
                SeparationCheck {
                    profile: None,
                    ..v()
                },
                "gives no profile",
            ),
            (
                SeparationCheck {
                    profile_version: None,
                    ..v()
                },
                "gives no profile version",
            ),
            (
                SeparationCheck {
                    family: None,
                    ..v()
                },
                "gives no family",
            ),
            (
                SeparationCheck {
                    host_id: None,
                    ..v()
                },
                "gives no host id",
            ),
            (
                SeparationCheck {
                    wrapper_sha256: None,
                    ..v()
                },
                "gives no wrapper SHA-256",
            ),
            (
                SeparationCheck {
                    control: None,
                    ..v()
                },
                "gives no control account",
            ),
            (SeparationCheck { pi: None, ..v() }, "gives no Pi's account"),
            (
                SeparationCheck {
                    enrolled: None,
                    ..v()
                },
                "gives no enrolled accounts",
            ),
            (
                SeparationCheck {
                    transition: None,
                    ..v()
                },
                "gives no transition record",
            ),
            (
                SeparationCheck {
                    polkit: None,
                    ..v()
                },
                "gives no polkit facts",
            ),
            (
                SeparationCheck {
                    checked_at: None,
                    ..v()
                },
                "gives no check time",
            ),
            (
                SeparationCheck {
                    refusals: None,
                    ..v()
                },
                "gives no refusal list",
            ),
            // A wrong host or wrapper.
            (
                SeparationCheck {
                    host_id: Some("demo-other".into()),
                    ..v()
                },
                "another host's (demo-other)",
            ),
            (
                SeparationCheck {
                    wrapper_sha256: Some("ef".repeat(32)),
                    ..v()
                },
                "not the desk's trusted wrapper's",
            ),
            // An unsupported profile, version or family.
            (
                SeparationCheck {
                    profile: Some("debian12-stock".into()),
                    ..v()
                },
                "is not supported",
            ),
            (
                SeparationCheck {
                    profile_version: Some(2),
                    ..v()
                },
                "is not supported",
            ),
            (
                SeparationCheck {
                    family: Some("desktop".into()),
                    ..v()
                },
                "is not supported",
            ),
            // A reported unreadable input, and any other refusal.
            (
                SeparationCheck {
                    refusals: Some(vec![CheckRefusal {
                        code: CheckRefusalCode::Unreadable,
                        detail: Some("/etc/pam.d/sshd".into()),
                    }]),
                    ..v()
                },
                "could not read an input (/etc/pam.d/sshd)",
            ),
            (
                SeparationCheck {
                    refusals: Some(vec![CheckRefusal {
                        code: CheckRefusalCode::Sudo,
                        detail: None,
                    }]),
                    ..v()
                },
                "root refused: sudo",
            ),
            // A transition record that is not complete, or from another
            // release or profile version.
            (
                {
                    let mut c = v();
                    c.transition.as_mut().unwrap().state = TransitionState::InProgress;
                    c
                },
                "transition record is not complete",
            ),
            (
                {
                    let mut c = v();
                    c.transition.as_mut().unwrap().wrapper_release = "ef".repeat(32);
                    c
                },
                "written by another wrapper release",
            ),
            (
                {
                    let mut c = v();
                    c.transition.as_mut().unwrap().profile_version = 2;
                    c
                },
                "another profile version's",
            ),
            // Identities not this host's, aliases, collisions.
            (
                {
                    let mut c = v();
                    c.control.as_mut().unwrap().name = "deploy".into();
                    c
                },
                "control account deploy is not this host's",
            ),
            (
                {
                    let mut c = v();
                    c.control.as_mut().unwrap().aliases = vec!["ud-twin".into()];
                    c
                },
                "the control account's UID has another local name (ud-twin)",
            ),
            (
                {
                    let mut c = v();
                    c.pi.as_mut().unwrap().aliases = vec!["pi-twin".into()];
                    c
                },
                "Pi's account's UID has another local name",
            ),
            (
                {
                    let mut c = v();
                    c.pi.as_mut().unwrap().uid = 990;
                    c
                },
                "share a UID",
            ),
            (
                {
                    let mut c = v();
                    c.pi.as_mut().unwrap().uid = 0;
                    c
                },
                "Pi's account has UID 0",
            ),
            (
                SeparationCheck {
                    enrolled: Some(vec![EnrolledIdentity {
                        name: "alice".into(),
                        uid: 1001,
                        aliases: Vec::new(),
                        admission: None,
                    }]),
                    ..v()
                },
                "enrolled accounts the check names are not this host's",
            ),
            // The check time, on the desk's clock, outside the exchange.
            (
                SeparationCheck {
                    checked_at: Some(1_800_000_000 - 3600),
                    ..v()
                },
                "check time is not this probe's",
            ),
            // Outside its grammar.
            (
                SeparationCheck {
                    control: Some(Id {
                        name: "Not An Account".into(),
                        uid: 990,
                        aliases: Vec::new(),
                    }),
                    ..v()
                },
                "breaks its grammar",
            ),
        ];
        // An enrolled account colliding with the control account, on a
        // host that enrols it.
        let alice = vec!["alice".to_owned()];
        let collide = SeparationCheck {
            enrolled: Some(vec![EnrolledIdentity {
                name: "alice".into(),
                uid: 990,
                aliases: Vec::new(),
                admission: None,
            }]),
            ..v()
        };
        let got = validate_separation(&collide, &expected(&alice, &sha));
        assert!(
            reasons(&got).contains("alice collides with the control account or Pi"),
            "{}",
            reasons(&got)
        );
        cases.push((SeparationCheck::default(), "gives no profile"));
        for (check, why) in &cases {
            let got = validate_separation(check, &expected(&none, &sha));
            assert!(
                matches!(got, Verdict::Refused { .. }) && reasons(&got).contains(why),
                "{why}: {}",
                reasons(&got)
            );
        }
        // A saved secret named in the check is never recorded.
        let secret = |s: &str| s == "update-desk-pi";
        let got = validate_separation(
            &valid_check(),
            &Expected {
                contains_secret: &secret,
                ..expected(&none, &sha)
            },
        );
        assert!(reasons(&got).contains("saved secret"), "{}", reasons(&got));
        // A desk that trusts no release, or another wrapper answering.
        let got = validate_separation(
            &valid_check(),
            &Expected {
                trusted_sha256: None,
                ..expected(&none, &sha)
            },
        );
        assert!(reasons(&got).contains("trusts no wrapper release"));
        let other = "ef".repeat(32);
        let got = validate_separation(
            &valid_check(),
            &Expected {
                answered_sha256: Some(&other),
                ..expected(&none, &sha)
            },
        );
        assert!(reasons(&got).contains("not the desk's trusted wrapper's"));

        // A wrong key: an answer sealed with another request key does not
        // open, so it carries no check, and no result is recorded.
        let answer_with = |extra: Value| {
            let sha = trusted().sha256;
            move |rid: &str| {
                let mut a = json!({
                    "wrapper": {"version": "0.1.0", "sha256": sha},
                    "reply": {"request_id": rid, "state": "unknown"},
                    "separation": valid_check(),
                });
                for (k, v) in extra.as_object().unwrap() {
                    a[k] = v.clone();
                }
                Some(a)
            }
        };
        let t = fake(257, answer_with(json!({"other_key": true})));
        let p = run_probe(&t, &signer(true)).await;
        assert_eq!(p.enrolment.capability.wrapper, None);
        assert_eq!(p.separation_verdict, None);
        assert_eq!(p.separation_result, None);
        // The right key: the desk's verdict passes, but see the gate.
        let t = fake(257, answer_with(json!({})));
        let p = run_probe(&t, &signer(true)).await;
        assert!(
            matches!(p.separation_verdict, Some(Verdict::Passed(_))),
            "{:?}",
            p.separation_verdict
        );

        // A Part 1-only record: an accounts check and no separation check
        // gives no result at all, so never a pass.
        let t = fake(257, answered("0.1.0", &trusted().sha256));
        let p = run_probe(&t, &signer(true)).await;
        assert_eq!(p.separation_verdict, None);
        assert_eq!(p.separation_result, None);

        // A wrong revision: a passed result is held only by the
        // configuration it was bound to.
        let mut e = p.enrolment.clone();
        e.capability.separation = Some(Separation {
            pi_account: "update-desk-pi".into(),
            login_key_id: e.accounts[0].login_key_id.clone(),
            user_manager: true,
        });
        e.validate().unwrap();
        let Verdict::Passed(c) = ok else {
            unreachable!()
        };
        let passed = SeparationResult {
            outcome: ResultOutcome::Passed,
            reasons: Vec::new(),
            profile: Some(c.profile.clone()),
            checked_at: Some(c.checked_at),
            binding: ResultBinding {
                settings_sha256: enrolment::settings_sha256(&host()),
                configuration_sha256: e.configuration_sha256(),
                wrapper_sha256: sha.clone(),
            },
            facts: Some(c.facts.clone()),
            system: Some(c.system.clone()),
        };
        let mut bound = e.clone();
        bound.capability.separation_result = Some(passed.clone());
        bound.validate().unwrap();
        assert_eq!(bound.configuration_sha256(), e.configuration_sha256());
        let mut moved = bound.clone();
        moved.exploration_roots.push("/srv/demo".into());
        assert!(
            moved
                .validate()
                .unwrap_err()
                .0
                .contains("bound to another configuration")
        );
        let mut rewrapped = bound.clone();
        rewrapped
            .capability
            .separation_result
            .as_mut()
            .unwrap()
            .binding
            .wrapper_sha256 = "ef".repeat(32);
        assert!(
            rewrapped
                .validate()
                .unwrap_err()
                .0
                .contains("another wrapper")
        );
        // A passed result without its facts, or with a reason, is refused.
        for broken in [
            SeparationResult {
                facts: None,
                ..passed.clone()
            },
            SeparationResult {
                reasons: vec!["x".into()],
                ..passed.clone()
            },
        ] {
            let mut b = e.clone();
            b.capability.separation_result = Some(broken);
            assert!(b.validate().is_err());
        }
    }

    /// Review P298-C3: the account evidence of an authenticated, bound
    /// check survives a refusal of the system checks alone (Pi's polkit, the
    /// transition record, the host's own refusals); a binding or identity
    /// failure leaves none. Review P298-C2: a name given two UIDs is such a
    /// failure. Under Batch 1's gate none of it is recorded.
    #[test]
    fn account_evidence_survives_an_unrelated_system_refusal() {
        use ud_root_proto::reply::{AdmissionFact, CheckRefusal, EnrolledIdentity};
        let sha = trusted().sha256;
        let alice = vec!["alice".to_owned()];
        let with_alice = || SeparationCheck {
            enrolled: Some(vec![EnrolledIdentity {
                name: "alice".into(),
                uid: 1001,
                aliases: Vec::new(),
                admission: Some(AdmissionFact::NoListedTrigger),
            }]),
            ..valid_check()
        };
        let accounts_of =
            |c: &SeparationCheck| match validate_separation(c, &expected(&alice, &sha)) {
                Verdict::Refused {
                    accounts, reasons, ..
                } => (accounts, reasons),
                Verdict::Passed(_) => panic!("passed"),
            };
        // System-only refusals: the account evidence stands.
        for (c, why) in [
            (
                SeparationCheck {
                    polkit: None,
                    ..with_alice()
                },
                "gives no polkit facts",
            ),
            (
                {
                    let mut c = with_alice();
                    c.transition.as_mut().unwrap().state = TransitionState::InProgress;
                    c
                },
                "transition record is not complete",
            ),
            (
                SeparationCheck {
                    refusals: Some(vec![CheckRefusal {
                        code: CheckRefusalCode::Polkit,
                        detail: None,
                    }]),
                    ..with_alice()
                },
                "root refused: polkit",
            ),
            (
                {
                    let mut c = with_alice();
                    c.pi.as_mut().unwrap().aliases = vec!["pi-twin".into()];
                    c
                },
                "Pi's account's UID has another local name",
            ),
        ] {
            let (accounts, reasons) = accounts_of(&c);
            assert!(reasons.join(" ").contains(why), "{why}: {reasons:?}");
            let a = accounts.unwrap_or_else(|| panic!("{why}: evidence kept"));
            assert_eq!(a.enrolled[0].name, "alice");
            assert_eq!(
                a.enrolled[0].admission,
                ud_core::admission::Admission::NoListedTrigger
            );
        }
        // Binding and identity failures: none.
        for (c, why) in [
            (
                SeparationCheck {
                    host_id: Some("demo-other".into()),
                    ..with_alice()
                },
                "another host's",
            ),
            (
                SeparationCheck {
                    checked_at: Some(1_800_000_000 - 3600),
                    ..with_alice()
                },
                "check time",
            ),
            (
                SeparationCheck {
                    refusals: Some(vec![CheckRefusal {
                        code: CheckRefusalCode::Identity,
                        detail: None,
                    }]),
                    ..with_alice()
                },
                "root refused: identity",
            ),
            (
                SeparationCheck {
                    enrolled: Some(vec![EnrolledIdentity {
                        name: "alice".into(),
                        uid: 1001,
                        aliases: vec!["bob".into()],
                        admission: Some(AdmissionFact::NoListedTrigger),
                    }]),
                    pi: Some(ud_root_proto::reply::CheckedIdentity {
                        name: "update-desk-pi".into(),
                        uid: 991,
                        aliases: vec!["bob".into()],
                    }),
                    ..with_alice()
                },
                "collides with the control account or Pi",
            ),
            (
                SeparationCheck {
                    enrolled: Some(vec![EnrolledIdentity {
                        name: "alice".into(),
                        uid: 1001,
                        aliases: vec!["update-desk".into()],
                        admission: None,
                    }]),
                    ..with_alice()
                },
                "gives update-desk two UIDs",
            ),
        ] {
            let (accounts, reasons) = accounts_of(&c);
            assert!(reasons.join(" ").contains(why), "{why}: {reasons:?}");
            assert_eq!(accounts, None, "{why}");
        }
        // Recorded under the gate: no facts at all.
        let c = SeparationCheck {
            polkit: None,
            ..with_alice()
        };
        let r = record_result(
            &validate_separation(&c, &expected(&alice, &sha)),
            ResultBinding {
                settings_sha256: "aa".repeat(32),
                configuration_sha256: "bb".repeat(32),
                wrapper_sha256: sha.clone(),
            },
            Ok(()),
        );
        assert_eq!(r.facts, None);
        assert_eq!(r.system, None);
    }

    /// Review P304-C1: with the routes built (reached through
    /// `record_with`, the production gate staying shut), a valid check on
    /// a host whose Part 1 accounts check failed is recorded as refused,
    /// with Part 1's reason, its bound account evidence kept and no system
    /// facts; the record validates without Part 1 and its revision content
    /// round-trips. With Part 1 passed the same check is recorded as
    /// passed; and a refused verdict gains Part 1's reason too.
    #[tokio::test]
    async fn a_part_1_failure_is_a_system_refusal_that_keeps_account_evidence() {
        // The probe's own combination: a valid check, Part 1 failed (a
        // login on ssh's default identity).
        let t = fake(257, {
            let sha = trusted().sha256;
            move |rid| {
                Some(json!({
                    "wrapper": {"version": "0.1.0", "sha256": sha},
                    "reply": {"request_id": rid, "state": "unknown"},
                    "separation": valid_check(),
                }))
            }
        });
        let p = run_probe(&t, &signer(true)).await;
        assert_eq!(p.enrolment.capability.separation, None);
        let verdict = p.separation_verdict.clone().unwrap();
        assert!(matches!(verdict, Verdict::Passed(_)));
        let binding = p
            .enrolment
            .capability
            .separation_result
            .as_ref()
            .unwrap()
            .binding
            .clone();
        let why = p.separation_note.clone().unwrap();
        let activated = record_with(&verdict, binding.clone(), Err(why.clone()), true);
        assert_eq!(activated.outcome, ResultOutcome::Refused);
        assert_eq!(activated.system, None);
        assert!(activated.facts.is_some(), "the account evidence is kept");
        assert_eq!(
            activated.reasons,
            [format!("Part 1's accounts check did not pass: {why}")]
        );
        // It validates on the record without Part 1, and round-trips.
        let mut e = p.enrolment.clone();
        e.capability.separation_result = Some(activated.clone());
        e.validate().unwrap();
        let back = HostEnrolment::from_revision_content(
            &e.revision_content(),
            e.capability.clock_offset_ms,
            e.capability.observed_at,
        )
        .unwrap();
        assert_eq!(back.capability.separation_result, Some(activated));
        assert_eq!(back.capability.separation, None);
        // Part 1 passed: passed, with its facts.
        let passed = record_with(&verdict, binding.clone(), Ok(()), true);
        assert_eq!(passed.outcome, ResultOutcome::Passed);
        assert!(passed.system.is_some());
        // A refused verdict gains Part 1's reason, its evidence as it was.
        let refused = validate_separation(
            &SeparationCheck {
                polkit: None,
                ..valid_check()
            },
            &expected(&[], &trusted().sha256),
        );
        let r = record_with(&refused, binding.clone(), Err("no seal".into()), true);
        assert_eq!(r.outcome, ResultOutcome::Refused);
        assert!(
            r.reasons
                .iter()
                .any(|x| x.contains("gives no polkit facts"))
        );
        assert!(
            r.reasons
                .iter()
                .any(|x| x.contains("did not pass: no seal"))
        );
        assert!(r.facts.is_some());
        // The production path, gate shut: fact-free, as before.
        let gated = record_result(&verdict, binding, Err(why));
        assert_eq!(gated.reasons, [ud_core::separation::ROUTES_NOT_BUILT]);
        assert_eq!(gated.facts, None);
    }

    /// PLAN Task 28b Part 2 Batch 1's gate: until Part 2's routes are
    /// built, the desk records every wrapper answer, a valid one included,
    /// as *refused: Part 2's routes are not built yet*, with no facts, and
    /// never a pass.
    #[tokio::test]
    async fn every_separation_answer_is_refused_until_part_2s_routes_are_built() {
        let sha = trusted().sha256;
        let none: Vec<String> = Vec::new();
        let binding = ResultBinding {
            settings_sha256: "aa".repeat(32),
            configuration_sha256: "bb".repeat(32),
            wrapper_sha256: sha.clone(),
        };
        let mut checks = vec![valid_check(), SeparationCheck::default()];
        checks.push(SeparationCheck {
            host_id: Some("demo-other".into()),
            ..valid_check()
        });
        for c in &checks {
            let v = validate_separation(c, &expected(&none, &sha));
            let r = record_result(&v, binding.clone(), Ok(()));
            assert_eq!(r.outcome, ResultOutcome::Refused, "{c:?}");
            assert_eq!(r.reasons, [ud_core::separation::ROUTES_NOT_BUILT]);
            assert_eq!(r.facts, None);
        }
        // Through the probe: the verdict passes, the recorded result does
        // not.
        let t = fake(257, {
            let sha = sha.clone();
            move |rid| {
                Some(json!({
                    "wrapper": {"version": "0.1.0", "sha256": sha},
                    "reply": {"request_id": rid, "state": "unknown"},
                    "separation": valid_check(),
                }))
            }
        });
        let p = run_probe(&t, &signer(true)).await;
        assert!(matches!(p.separation_verdict, Some(Verdict::Passed(_))));
        // Review P301-C2: Part 1's accounts check failed here (a login on
        // ssh's default identity), yet the record keeps the result beside
        // it, and Part 1's success is not fabricated.
        assert_eq!(p.enrolment.capability.separation, None);
        assert_eq!(
            p.enrolment.capability.separation_result,
            p.separation_result
        );
        p.enrolment.validate().unwrap();
        let r = p.separation_result.unwrap();
        assert_eq!(r.outcome, ResultOutcome::Refused);
        assert_eq!(r.reasons, ["Part 2's routes are not built yet"]);
        assert_eq!(r.profile.unwrap().text(), "debian13-stock 1 (netinst)");
        assert_eq!(r.binding.wrapper_sha256, sha);
    }
}
