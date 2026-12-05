//! A host's enrolment and capability record (DESIGN 14.1 item 3, 14.2 step
//! 7, 14.4; PLAN Task 24b).
//!
//! The record is written at host enrolment and on every re-check. Its
//! **revision content** is everything that decides whether a click may
//! proceed: the destination, the host key, the enrolled accounts and
//! exploration roots, and what the host can do (systemd, each account's
//! user manager, the wrapper and `dpkg-repack`). The enrolment revision
//! increments whenever that content changes (the store keeps the count).
//!
//! The clock offset and the observation time are recorded with it but are
//! **not** revision content (**designer's call**): they change on every
//! re-check, and 14.1 item 4 refuses a click whose enrolment revision moved,
//! so jitter would make every page out of date. The offset is compared
//! again at the start of each item (14.4 *Host clock*).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::hosts::{self, HostName, HostSpec, Transport};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct EnrolmentError(pub String);

fn err(m: impl Into<String>) -> EnrolmentError {
    EnrolmentError(m.into())
}

/// The most accounts and exploration roots one host enrols
/// (**designer's calls**).
pub const MAX_ACCOUNTS: usize = 16;
pub const MAX_ROOTS: usize = 64;
/// The most account home directories a record holds; a host with more is
/// recorded with its homes unknown (**designer's call**).
pub const MAX_HOMES: usize = 4096;
/// The longest home directory path kept (**designer's call**).
pub const MAX_HOME_LEN: usize = 4096;

/// The root wrapper's fixed path (DESIGN 14.4).
pub const WRAPPER_PATH: &str = "/usr/local/libexec/update-desk/ud-root";

/// The login key id of a local host's account: the desk runs as it, with
/// no key.
pub const LOCAL_LOGIN_KEY: &str = "local";
/// The login key id of an SSH login with no identity file configured:
/// `ssh` then offers its default identities (**designer's call**).
pub const DEFAULT_IDENTITY_KEY: &str = "ssh-default-identity";

/// Where the desk reaches the host: the destination of the host card, as
/// the snapshot holds it (14.1 item 5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "transport", rename_all = "snake_case", deny_unknown_fields)]
pub enum Destination {
    Local,
    /// `address` in the form passed to `ssh` (an IPv6 literal unbracketed).
    Ssh {
        address: String,
        port: u16,
    },
}

impl Destination {
    /// The destination of a host card.
    pub fn of(h: &HostSpec) -> Destination {
        match &h.transport {
            Transport::Local => Destination::Local,
            Transport::Ssh { host, port, .. } => Destination::Ssh {
                address: host.argv_form(),
                port: *port,
            },
        }
    }

    pub fn validate(&self) -> Result<(), EnrolmentError> {
        match self {
            Destination::Local => Ok(()),
            Destination::Ssh { address, port } => {
                let canonical = HostName::parse(address).is_ok_and(|h| h.argv_form() == *address);
                if !canonical {
                    return Err(err(format!(
                        "destination address {address:?} is not a canonical host name or address"
                    )));
                }
                if *port == 0 {
                    return Err(err("destination port must be 1-65535"));
                }
                Ok(())
            }
        }
    }
}

/// `SHA256:` and 43 unpadded base64 characters, as `ssh-keygen -l` shows.
pub fn fingerprint_ok(v: &str) -> bool {
    v.strip_prefix("SHA256:").is_some_and(|b| {
        b.len() == 43
            && b.bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'+' || c == b'/')
    })
}

/// Lower-case hex SHA-256.
pub fn sha256_hex_ok(v: &str) -> bool {
    v.len() == 64
        && v.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// An identifier the desk gives a login key: 1-128 of
/// `[A-Za-z0-9+/=:._-]`, such as its public key fingerprint.
pub fn key_id_ok(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 128
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+/=:._-".contains(&b))
}

/// Why `name` is never enrolled as a per-user account on a host whose
/// control account is `control`: it is `root`, or the host's Pi account
/// (`control` with `-pi`; DESIGN 15.2.4). `None` otherwise. Known by the
/// name alone, so refused before anything is sent through a login of it.
pub fn per_user_name_refusal(control: &str, name: &str) -> Option<String> {
    if name == "root" {
        return Some("root is never enrolled as a per-user account".into());
    }
    (ud_root_proto::accounts::pi_account_for(control).as_deref() == Some(name))
        .then(|| format!("{name} is Pi's account, which is never enrolled as a per-user account"))
}

/// One account enrolled on the host (DESIGN 14.4 *Accounts*).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnrolledAccount {
    pub name: String,
    /// The host's dedicated account (`update-desk` by default); the others
    /// are per-user accounts for user-level installs.
    pub dedicated: bool,
    /// The desk's login key for this account.
    pub login_key_id: String,
    /// `systemctl --user` answered as this account (lingering, 14.4).
    pub user_manager: bool,
}

/// The root wrapper as installed (DESIGN 14.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WrapperInstall {
    pub version: String,
    /// Of the installed executable, lower-case hex.
    pub sha256: String,
}

impl WrapperInstall {
    pub fn validate(&self) -> Result<(), EnrolmentError> {
        let v = &self.version;
        let version_ok = !v.is_empty()
            && v.len() <= 64
            && v.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+.~-".contains(&b));
        if !version_ok {
            return Err(err(format!("wrapper version {v:?} is not a version")));
        }
        if !sha256_hex_ok(&self.sha256) {
            return Err(err("wrapper sha256 must be 64 lower-case hex digits"));
        }
        Ok(())
    }
}

/// What the host can do (DESIGN 14.2 step 7, 14.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostCapability {
    pub systemd: bool,
    /// The wrapper the probe observed, as it reported itself (PLAN Task 27
    /// Part E). `None`: no wrapper answered, so root-needing items are
    /// monitor only. Observing a wrapper does not make it trusted: see
    /// [`HostCapability::wrapper_trusted`].
    pub wrapper: Option<WrapperInstall>,
    /// The observed wrapper's SHA-256 was the desk's trusted release when
    /// it was observed (review P194-C1). Only then is the wrapper
    /// *actionable* ([`HostCapability::actionable_wrapper`]). When the
    /// desk's trusted release changes, the store withdraws it with a new
    /// revision that observes nothing new
    /// (`Store::trust_wrapper_release`), until the host is re-checked.
    #[serde(default, skip_serializing_if = "is_false")]
    pub wrapper_trusted: bool,
    pub dpkg_repack: bool,
    /// The host's clock minus the desk's, in milliseconds. Not revision
    /// content.
    pub clock_offset_ms: i64,
    /// When the capability was observed. Not revision content.
    pub observed_at: DateTime<Utc>,
    /// Pi's account, when Part 1's accounts check passed (PLAN Task 28b
    /// Part 1): the wrapper found the control account sealed with the
    /// desk's key and every other account it names apart from it, and
    /// Pi's account answered through its own login. `None`: Pi's account
    /// is not in place, so Pi's commands on system items are refused
    /// (Part 2).
    pub separation: Option<Separation>,
    /// Root's system-item control separation result, bound by the desk
    /// (PLAN Task 28b Part 2 Batch 1). Kept apart from Part 1's
    /// [`HostCapability::separation`] (review P301-C2): a Part 1 failure
    /// keeps the durable diagnostic result, without fabricating Part 1's
    /// success. Revision content, absent unless set, so a record without it
    /// has the content it had before. Until Batch 4 the desk records every
    /// result as refused ([`crate::separation::PART2_ROUTES_BUILT`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub separation_result: Option<SeparationResult>,
}

/// Pi's account, once Part 1's accounts check passed (PLAN Task 28b;
/// DESIGN 13 item 48).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Separation {
    /// Its name: the dedicated account's with `-pi`
    /// (`ud_root_proto::accounts::pi_account_for`).
    pub pi_account: String,
    /// The desk's login key for it: the dedicated login's.
    pub login_key_id: String,
    /// `systemctl --user` answered as it (lingering, 14.4).
    pub user_manager: bool,
}

/// Whether a separation result passed (PLAN Task 28b Part 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResultOutcome {
    Passed,
    Refused,
}

/// The profile a result was checked under ([`ud_root_proto::profile`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileRef {
    pub name: String,
    pub version: u32,
    pub family: String,
}

impl ProfileRef {
    /// `debian13-stock 1 (cloud)`.
    pub fn text(&self) -> String {
        format!("{} {} ({})", self.name, self.version, self.family)
    }
}

/// What a result is bound to on the desk's side (PLAN Task 28b Part 2
/// *The result*; **designer's call** for the form): the host card it was
/// checked under ([`settings_sha256`]), the record's configuration (the
/// SHA-256 of its revision content without the result,
/// [`HostEnrolment::configuration_sha256`]) and the trusted wrapper that
/// answered. A record whose configuration differs cannot hold the result
/// ([`HostEnrolment::validate`]), and the store withdraws it when the host
/// card differs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResultBinding {
    pub settings_sha256: String,
    pub configuration_sha256: String,
    pub wrapper_sha256: String,
}

/// An identity as root's sealed check resolved it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckedIdentity {
    pub name: String,
    pub uid: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
}

/// An enrolled per-user account as root's sealed check resolved it, with
/// its decision-69 admission state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnrolledFacts {
    pub name: String,
    pub uid: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    pub admission: crate::admission::Admission,
}

/// The account evidence of an authenticated, bound sealed check: the
/// identities and each enrolled account's decision-69 state. Kept apart
/// from the system verdict (review P298-C3), so it may stand when only a
/// system check refuses; binding and identity failures leave none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckedFacts {
    pub control: CheckedIdentity,
    pub pi: CheckedIdentity,
    pub enrolled: Vec<EnrolledFacts>,
}

/// The system facts of a complete check (only a passed result has them).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemFacts {
    /// The transition record's digest.
    pub transition_sha256: String,
    pub polkit: ud_root_proto::reply::PolkitFacts,
}

/// Root's system-item control separation result, as the desk recorded it
/// (PLAN Task 28b Part 2 *The result*, A1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeparationResult {
    pub outcome: ResultOutcome,
    /// Why it was refused; empty exactly when it passed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<String>,
    /// The profile and root's check time (the host's clock), where the
    /// check named them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<ProfileRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<DateTime<Utc>>,
    pub binding: ResultBinding,
    /// The account evidence, when the check's binding and identities held
    /// and it is recorded (never under Batch 1's gate).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facts: Option<CheckedFacts>,
    /// The system facts, exactly with a passed result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<SystemFacts>,
}

/// The longest reason a result records (**designer's call**).
pub const MAX_RESULT_REASON: usize = 1024;

fn is_false(b: &bool) -> bool {
    !*b
}

impl HostCapability {
    /// The wrapper root actions may go through: the observed wrapper, when
    /// it is the desk's trusted release (review P194-C1). Every gate that
    /// needs the wrapper (the checker's step 7, the Update row, the signer)
    /// asks this, never whether some wrapper was observed.
    pub fn actionable_wrapper(&self) -> Option<&WrapperInstall> {
        self.wrapper.as_ref().filter(|_| self.wrapper_trusted)
    }
}

/// A host's enrolment and capability record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostEnrolment {
    pub host_id: String,
    pub destination: Destination,
    /// The enrolled host key's fingerprint; `None` exactly for a local
    /// host.
    pub host_key: Option<String>,
    pub accounts: Vec<EnrolledAccount>,
    /// The roots the owner allows exploration under (7.8). A
    /// `file_version` reader and every backup path must lie in one.
    pub exploration_roots: Vec<String>,
    /// The home directory of every account in the host's account database
    /// (`getent passwd`), enrolled or not, normalised ([`normalise_home`]),
    /// sorted. No backup path may be or contain one (DESIGN 14.5
    /// *Backups*). `None`: the database could not be read completely, so
    /// every backup path is refused.
    pub account_homes: Option<Vec<String>>,
    pub capability: HostCapability,
}

/// Whether `v` is a normalised absolute home path: `/`-separated
/// components, none empty, `.` or `..`, no control character, at most
/// [`MAX_HOME_LEN`] bytes, and not `/` itself.
pub fn home_ok(v: &str) -> bool {
    v.len() <= MAX_HOME_LEN
        && v.strip_prefix('/').is_some_and(|rest| {
            !rest.is_empty()
                && rest.split('/').all(|c| {
                    !c.is_empty() && c != "." && c != ".." && !c.chars().any(char::is_control)
                })
        })
}

/// What one account database entry's home directory contributes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Home {
    /// A normalised home path.
    Path(String),
    /// A home that can contain no backup path: empty, relative, or `/`
    /// itself (a backup path is never `/`).
    Nothing,
    /// A home that cannot be compared (a control character, or too long),
    /// so the homes are not known.
    Unusable,
}

/// Normalises a home directory as the account database states it:
/// repeated and trailing `/` and `.` components dropped, `..` taken
/// lexically (never above `/`). The kernel would follow links instead;
/// a home reached through a link is compared as written (**honest
/// limit**).
pub fn normalise_home(raw: &str) -> Home {
    if !raw.starts_with('/') {
        return Home::Nothing;
    }
    let mut parts: Vec<&str> = Vec::new();
    for c in raw.split('/') {
        match c {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            c => parts.push(c),
        }
    }
    if parts.is_empty() {
        return Home::Nothing;
    }
    let p = format!("/{}", parts.join("/"));
    if home_ok(&p) {
        Home::Path(p)
    } else {
        Home::Unusable
    }
}

/// The normalised, sorted, de-duplicated homes of `raw` (each entry's
/// home field), or `None` if one is unusable or there are more than
/// [`MAX_HOMES`].
pub fn account_homes<'a>(raw: impl IntoIterator<Item = &'a str>) -> Option<Vec<String>> {
    let mut set = std::collections::BTreeSet::new();
    for r in raw {
        match normalise_home(r) {
            Home::Path(p) => {
                set.insert(p);
            }
            Home::Nothing => {}
            Home::Unusable => return None,
        }
        if set.len() > MAX_HOMES {
            return None;
        }
    }
    Some(set.into_iter().collect())
}

/// What the enrolment revision covers, in canonical order.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RevisionContent {
    host_id: String,
    destination: Destination,
    host_key: Option<String>,
    accounts: Vec<EnrolledAccount>,
    exploration_roots: Vec<String>,
    /// Absent in content recorded before PLAN Task 27: unknown.
    #[serde(default)]
    account_homes: Option<Vec<String>>,
    systemd: bool,
    wrapper: Option<WrapperInstall>,
    /// Absent unless true (review P194-C1), so a record without a trusted
    /// wrapper has the content it had before, and content recorded before
    /// it reads as untrusted.
    #[serde(default, skip_serializing_if = "is_false")]
    wrapper_trusted: bool,
    dpkg_repack: bool,
    /// Absent unless Part 1's accounts check passed (PLAN Task 28b), so a
    /// record without it has the content it had before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    separation: Option<Separation>,
    /// Absent unless a result is recorded (PLAN Task 28b Part 2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    separation_result: Option<SeparationResult>,
}

impl HostEnrolment {
    pub fn validate(&self) -> Result<(), EnrolmentError> {
        if !hosts::validate_id(&self.host_id) {
            return Err(err(format!("invalid host id {:?}", self.host_id)));
        }
        self.destination.validate()?;
        match (&self.destination, &self.host_key) {
            (Destination::Local, None) => {}
            (Destination::Local, Some(_)) => {
                return Err(err("a local host has no host key"));
            }
            (Destination::Ssh { .. }, Some(fp)) if fingerprint_ok(fp) => {}
            (Destination::Ssh { .. }, _) => {
                return Err(err("an SSH host needs its host key fingerprint (SHA256:…)"));
            }
        }
        if self.accounts.is_empty() || self.accounts.len() > MAX_ACCOUNTS {
            return Err(err(format!("a host enrols 1-{MAX_ACCOUNTS} accounts")));
        }
        let mut names = std::collections::BTreeSet::new();
        for a in &self.accounts {
            hosts::validate_user(&a.name).map_err(|e| err(e.to_string()))?;
            if !names.insert(a.name.as_str()) {
                return Err(err(format!("account {:?} is enrolled twice", a.name)));
            }
            if !key_id_ok(&a.login_key_id) {
                return Err(err(format!(
                    "account {:?} has an invalid login key id",
                    a.name
                )));
            }
            if a.user_manager && !self.capability.systemd {
                return Err(err(format!(
                    "account {:?} has a user manager on a host without systemd",
                    a.name
                )));
            }
        }
        if self.accounts.iter().filter(|a| a.dedicated).count() != 1 {
            return Err(err("a host has exactly one dedicated account"));
        }
        let control = self
            .accounts
            .iter()
            .find(|a| a.dedicated)
            .map_or("", |a| a.name.as_str());
        for a in self.accounts.iter().filter(|a| !a.dedicated) {
            if let Some(why) = per_user_name_refusal(control, &a.name) {
                return Err(err(why));
            }
        }
        if self.exploration_roots.len() > MAX_ROOTS {
            return Err(err(format!(
                "a host has at most {MAX_ROOTS} exploration roots"
            )));
        }
        let mut roots = std::collections::BTreeSet::new();
        for r in &self.exploration_roots {
            if !crate::templates::read_root_ok(r) {
                return Err(err(format!(
                    "exploration root {r:?} is not an absolute normalised path"
                )));
            }
            if !roots.insert(r.as_str()) {
                return Err(err(format!("exploration root {r:?} is listed twice")));
            }
        }
        if let Some(homes) = &self.account_homes {
            if homes.len() > MAX_HOMES {
                return Err(err(format!("a host has at most {MAX_HOMES} account homes")));
            }
            let mut seen = std::collections::BTreeSet::new();
            for h in homes {
                if !home_ok(h) {
                    return Err(err(format!(
                        "account home {h:?} is not an absolute normalised path"
                    )));
                }
                if !seen.insert(h.as_str()) {
                    return Err(err(format!("account home {h:?} is listed twice")));
                }
            }
        }
        if let Some(w) = &self.capability.wrapper {
            w.validate()?;
        }
        if self.capability.wrapper_trusted && self.capability.wrapper.is_none() {
            return Err(err("a record trusts a wrapper only when it observed one"));
        }
        if let Some(s) = &self.capability.separation {
            let pi = ud_root_proto::accounts::pi_account_for(
                self.accounts
                    .iter()
                    .find(|a| a.dedicated)
                    .map_or("", |a| a.name.as_str()),
            );
            if pi.as_deref() != Some(s.pi_account.as_str()) {
                return Err(err(
                    "Pi's account must be the dedicated account's name with -pi",
                ));
            }
            if self.account(&s.pi_account).is_some() {
                return Err(err("Pi's account is not an enrolled account"));
            }
            if !key_id_ok(&s.login_key_id) {
                return Err(err("Pi's account has an invalid login key id"));
            }
            if s.user_manager && !self.capability.systemd {
                return Err(err(
                    "Pi's account has a user manager on a host without systemd",
                ));
            }
            if !self.capability.wrapper_trusted || self.destination == Destination::Local {
                return Err(err(
                    "a record holds Pi's account only on an SSH host with the trusted wrapper",
                ));
            }
        }
        if let Some(r) = &self.capability.separation_result {
            self.validate_result(r)?;
        }
        Ok(())
    }

    /// A recorded separation result's own rules (PLAN Task 28b Part 2
    /// Batch 1): bound to this record's configuration and wrapper; a
    /// passed result with its profile, check time and facts and no reason,
    /// its identities this record's; a refused one with its reasons.
    fn validate_result(&self, r: &SeparationResult) -> Result<(), EnrolmentError> {
        if self.destination == Destination::Local {
            return Err(err("the desk's own machine holds no separation result"));
        }
        let b = &r.binding;
        if !sha256_hex_ok(&b.settings_sha256)
            || !sha256_hex_ok(&b.configuration_sha256)
            || !sha256_hex_ok(&b.wrapper_sha256)
        {
            return Err(err("a separation result's binding is not three SHA-256s"));
        }
        if b.configuration_sha256 != self.configuration_sha256() {
            return Err(err(
                "a separation result is bound to another configuration of the host",
            ));
        }
        if self
            .capability
            .actionable_wrapper()
            .map(|w| w.sha256.as_str())
            != Some(b.wrapper_sha256.as_str())
        {
            return Err(err("a separation result is bound to another wrapper"));
        }
        if r.reasons
            .iter()
            .any(|x| x.is_empty() || x.len() > MAX_RESULT_REASON || x.chars().any(char::is_control))
        {
            return Err(err(
                "a separation result's reason is empty, too long or not text",
            ));
        }
        match r.outcome {
            ResultOutcome::Refused if r.reasons.is_empty() => {
                Err(err("a refused separation result gives its reason"))
            }
            ResultOutcome::Refused if r.system.is_some() => {
                Err(err("a refused separation result carries no system facts"))
            }
            ResultOutcome::Refused => r.facts.as_ref().map_or(Ok(()), |f| self.facts_are_ours(f)),
            ResultOutcome::Passed => {
                let (Some(_), Some(_), Some(f), Some(_), true) = (
                    &r.profile,
                    &r.checked_at,
                    &r.facts,
                    &r.system,
                    r.reasons.is_empty(),
                ) else {
                    return Err(err(
                        "a passed separation result has its profile, check time, account and \
                         system facts, and no reason",
                    ));
                };
                // A pass needs Part 1's accounts check passed: its first
                // stage. A refusal does not (review P301-C2).
                if self.capability.separation.is_none() {
                    return Err(err(
                        "a passed separation result needs Part 1's accounts check passed",
                    ));
                }
                self.facts_are_ours(f)
            }
        }
    }

    /// Whether a result's account evidence names this record's accounts:
    /// its control account, Pi's and its enrolled per-user accounts.
    fn facts_are_ours(&self, f: &CheckedFacts) -> Result<(), EnrolmentError> {
        let dedicated = self.accounts.iter().find(|a| a.dedicated);
        let mut want: Vec<&str> = self
            .accounts
            .iter()
            .filter(|a| !a.dedicated)
            .map(|a| a.name.as_str())
            .collect();
        want.sort_unstable();
        let mut got: Vec<&str> = f.enrolled.iter().map(|e| e.name.as_str()).collect();
        got.sort_unstable();
        if dedicated.map(|a| a.name.as_str()) != Some(f.control.name.as_str())
            || Some(f.pi.name.as_str())
                != dedicated
                    .and_then(|a| ud_root_proto::accounts::pi_account_for(&a.name))
                    .as_deref()
            || want != got
        {
            return Err(err(
                "a separation result's account evidence names other accounts than the record",
            ));
        }
        Ok(())
    }

    /// The hex SHA-256 of the revision content without the separation
    /// result: the configuration a result is bound to
    /// ([`ResultBinding::configuration_sha256`]).
    pub fn configuration_sha256(&self) -> String {
        let mut e = self.clone();
        e.capability.separation_result = None;
        e.content_sha256()
    }

    /// The account enrolled under `name`.
    pub fn account(&self, name: &str) -> Option<&EnrolledAccount> {
        self.accounts.iter().find(|a| a.name == name)
    }

    /// The canonical revision content: JSON of the fields the revision
    /// covers, in a fixed field order, with accounts sorted by name and
    /// roots and homes sorted. Two records that differ only in order, clock
    /// offset or observation time have the same content.
    pub fn revision_content(&self) -> String {
        let mut accounts = self.accounts.clone();
        accounts.sort_by(|a, b| a.name.cmp(&b.name));
        let mut exploration_roots = self.exploration_roots.clone();
        exploration_roots.sort();
        let account_homes = self.account_homes.clone().map(|mut h| {
            h.sort();
            h
        });
        let c = RevisionContent {
            host_id: self.host_id.clone(),
            destination: self.destination.clone(),
            host_key: self.host_key.clone(),
            accounts,
            exploration_roots,
            account_homes,
            systemd: self.capability.systemd,
            wrapper: self.capability.wrapper.clone(),
            wrapper_trusted: self.capability.wrapper_trusted,
            dpkg_repack: self.capability.dpkg_repack,
            separation: self.capability.separation.clone(),
            separation_result: self.capability.separation_result.clone(),
        };
        serde_json::to_string(&c).expect("the revision content serializes")
    }

    /// The hex SHA-256 of [`HostEnrolment::revision_content`].
    pub fn content_sha256(&self) -> String {
        Sha256::digest(self.revision_content().as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// Rebuilds a record from stored revision content and its observation.
    pub fn from_revision_content(
        content: &str,
        clock_offset_ms: i64,
        observed_at: DateTime<Utc>,
    ) -> Result<HostEnrolment, EnrolmentError> {
        let c: RevisionContent = serde_json::from_str(content)
            .map_err(|e| err(format!("stored enrolment content: {e}")))?;
        let e = HostEnrolment {
            host_id: c.host_id,
            destination: c.destination,
            host_key: c.host_key,
            accounts: c.accounts,
            exploration_roots: c.exploration_roots,
            account_homes: c.account_homes,
            capability: HostCapability {
                systemd: c.systemd,
                wrapper: c.wrapper,
                wrapper_trusted: c.wrapper_trusted,
                dpkg_repack: c.dpkg_repack,
                clock_offset_ms,
                observed_at,
                separation: c.separation,
                separation_result: c.separation_result,
            },
        };
        e.validate()?;
        Ok(e)
    }
}

/// The SHA-256 of a host's transport and trust settings as the catalog
/// states them (review P134-C4): the transport, and for SSH the login
/// account, address, port and identity file, and each per-user account's
/// login and identity file (PLAN Task 27). A change to any of them changes
/// what a check reaches and as whom. A host with no per-user logins hashes
/// as it did before they existed.
pub fn settings_sha256(h: &HostSpec) -> String {
    let mut canonical = match &h.transport {
        Transport::Local => serde_json::json!(["settings1", h.id, "local"]),
        Transport::Ssh {
            user,
            host,
            port,
            identity,
        } => serde_json::json!([
            "settings1",
            h.id,
            "ssh",
            user,
            host.argv_form(),
            port,
            identity.as_ref().map(|p| p.to_string_lossy().into_owned())
        ]),
    };
    if !h.accounts.is_empty()
        && let serde_json::Value::Array(v) = &mut canonical
    {
        v.push(serde_json::json!(
            h.accounts
                .iter()
                .map(|a| serde_json::json!([
                    a.user,
                    a.identity
                        .as_ref()
                        .map(|p| p.to_string_lossy().into_owned())
                ]))
                .collect::<Vec<_>>()
        ));
    }
    Sha256::digest(canonical.to_string().as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
