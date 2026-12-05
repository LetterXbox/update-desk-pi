//! The execution-identity rule for account methods (DESIGN 15.2.4).

use std::collections::BTreeMap;

/// The longest `getent passwd` output the desk reads for the rule.
pub const PASSWD_LIMIT: usize = 1024 * 1024;

/// Each account's uid from `getent passwd` output, or `None` when a line
/// is malformed or a name is listed with two uids.
pub fn parse_passwd(out: &str) -> Option<BTreeMap<String, u32>> {
    let mut uids = BTreeMap::new();
    for line in out.lines().filter(|l| !l.is_empty()) {
        let f: Vec<&str> = line.split(':').collect();
        if f.len() != 7 {
            return None;
        }
        let uid: u32 = f[2].parse().ok()?;
        if let Some(other) = uids.insert(f[0].to_owned(), uid)
            && other != uid
        {
            return None;
        }
    }
    Some(uids)
}

/// The uid the account's own login reported (`id -u`), or `None` when the
/// output is not one decimal number.
pub fn parse_uid(out: &str) -> Option<u32> {
    let t = out.trim();
    (!t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()))
        .then(|| t.parse().ok())
        .flatten()
}

/// What the rule is judged against.
#[derive(Debug, Clone, Copy)]
pub struct Judged<'a> {
    /// The account an account method runs as.
    pub account: &'a str,
    /// The uid its own login reported.
    pub reported: u32,
    /// The host's accounts by name, as the control login read them.
    pub passwd: &'a BTreeMap<String, u32>,
    /// The host's control (dedicated) account.
    pub control: &'a str,
}

/// Whether a host is the desk's own machine (DESIGN 15.2.4), from the
/// SHA-256 of each one's `/etc/machine-id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeskMachine {
    /// The desk's own machine: a local host, or the same machine id.
    Same,
    /// Another machine: both machine ids are known and differ.
    Different,
    /// Either machine id is unknown.
    Unknown,
}

impl DeskMachine {
    /// The decision for a host reached locally (`local`) or with the
    /// recorded machine id `host`, the desk's own being `desk`.
    pub fn of(local: bool, desk: Option<&str>, host: Option<&str>) -> DeskMachine {
        match (local, desk, host) {
            (true, _, _) => DeskMachine::Same,
            (false, Some(d), Some(h)) if d == h => DeskMachine::Same,
            (false, Some(_), Some(_)) => DeskMachine::Different,
            _ => DeskMachine::Unknown,
        }
    }

    /// Why no account method may run on the host, or `None` on another
    /// machine: on the desk's own machine they wait until Part 3 protects
    /// the desk's state, and a machine not known to be another is treated
    /// as the desk's own.
    pub fn refusal(self) -> Option<&'static str> {
        match self {
            DeskMachine::Different => None,
            DeskMachine::Same => Some(
                "the host is the desk's own machine, where account methods wait until its \
                 state is protected (Part 3)",
            ),
            DeskMachine::Unknown => Some(
                "the desk cannot establish that the host is not its own machine (a machine \
                 identity is unknown), and account methods on the desk's own machine wait \
                 until its state is protected (Part 3)",
            ),
        }
    }
}

/// The SHA-256 of a machine id as `/etc/machine-id` holds it (32
/// hexadecimal digits), or `None` when `text` is not one.
pub fn machine_id_sha256(text: &str) -> Option<String> {
    use sha2::{Digest, Sha256};
    let id = text.trim();
    (id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())).then(|| {
        Sha256::digest(id.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    })
}

/// Why an account action may not run on a host whose machine id, read
/// again at the action, is `fresh` (Astra P349: a machine re-imaged with
/// its SSH key kept): unread, the desk's own (`desk`), or not the id the
/// desk recorded as current (`recorded`). `None` when it may.
pub fn fresh_machine_refusal(
    desk: Option<&str>,
    recorded: Option<&str>,
    fresh: Option<&str>,
) -> Option<&'static str> {
    match (desk, recorded, fresh) {
        (_, _, None) => Some(
            "the host's machine id could not be read again before the account action, so the \
             desk cannot establish that the host is not its own machine",
        ),
        (Some(d), _, Some(f)) if d == f => Some(
            "the host answers with the desk's own machine id, where account methods wait until \
             its state is protected (Part 3)",
        ),
        (None, _, _) => DeskMachine::Unknown.refusal(),
        (_, Some(r), Some(f)) if r == f => None,
        _ => Some(
            "the host's machine id is no longer the one the desk recorded: re-check the host \
             before any account action",
        ),
    }
}

/// Why `j.account` may not run an account method, or `None` when it may.
pub fn refusal(j: &Judged<'_>) -> Option<String> {
    let a = j.account;
    let pi = ud_root_proto::accounts::pi_account_for(j.control);
    let refused = |why: String| Some(format!("the account {a} is refused: {why}"));
    if a == "root" {
        return refused("it is root".into());
    }
    if a == j.control {
        return refused("it is the host's control account".into());
    }
    if pi.as_deref() == Some(a) {
        return refused("it is Pi's account".into());
    }
    let uid = j.reported;
    match j.passwd.get(a) {
        Some(&u) if u == uid => {}
        Some(&u) => {
            return refused(format!(
                "its login reported uid {uid}, and the host's accounts list it as uid {u}"
            ));
        }
        None => return refused("the host's accounts do not list it".into()),
    }
    if uid == 0 {
        return refused("it resolves to uid 0".into());
    }
    if j.passwd.get(j.control) == Some(&uid) {
        return refused(format!("it shares uid {uid} with the control account"));
    }
    if let Some(p) = &pi
        && j.passwd.get(p) == Some(&uid)
    {
        return refused(format!("it shares uid {uid} with Pi's account"));
    }
    if let Some((other, _)) = j.passwd.iter().find(|(n, u)| **u == uid && n.as_str() != a) {
        return refused(format!("it shares uid {uid} with {other}"));
    }
    None
}
