//! Pi's account and the sealed control account (DESIGN 13 item 48, 14.4
//! *As built (PLAN Task 28b Part 1)*; PLAN Task 28b): the names, the
//! layout the install script makes and the wrapper checks, and the
//! wrapper's answer about them. Here, beside the bundle, so the script and
//! the wrapper's check cannot drift.
//!
//! - **The control account** is the host's dedicated account, the SSH login
//!   that carries the wrapper's messages. Sealed, it has a home owned by
//!   root that holds exactly [`SEALED_HOME`]: `.ssh/authorized_keys` with
//!   the desk's one key (root's, read-only), and `.cache/update-desk`, its
//!   own private directory, where the read helper is staged. Its shell is
//!   [`CONTROL_SHELL`], which reads no startup file for a command `sshd`
//!   passes it, and none could be written anyway.
//! - **Pi's account** ([`pi_account_for`]) is a second unprivileged account
//!   for Pi's commands on system items (PLAN Task 28b Part 2). It logs in
//!   with the same key as the control account, and its home is its own.
//! - **The accounts file** ([`ACCOUNTS_PATH`], root's, mode 0600) names
//!   both, and the per-user accounts the bundle was made for, so the
//!   wrapper knows whom to check ([`Accounts`]).

use serde::{Deserialize, Serialize};

use crate::bundle::account_ok;
use crate::grammar::sha256_ok;

/// The accounts file the install script writes and the wrapper reads.
pub const ACCOUNTS_PATH: &str = "/etc/update-desk/accounts";

/// The control account's shell (**designer's call**): `sh -c` reads no
/// startup file, whichever shell `/bin/sh` is (dash, or bash, busybox or
/// zsh in their `sh` modes), and the login `sshd` makes for a command is
/// not interactive.
pub const CONTROL_SHELL: &str = "/bin/sh";

/// Pi's account's shell, as the script creates it.
pub const PI_SHELL: &str = "/bin/sh";

/// Where the script makes Pi's account's home: `/home/<pi>`
/// (**designer's call**, so the backups' home rule covers it as any home).
pub const PI_HOME_PARENT: &str = "/home";

/// Pi's account's name is the control account's with this suffix
/// (**designer's call**): `update-desk` gives `update-desk-pi`.
pub const PI_SUFFIX: &str = "-pi";

/// The control account's `.ssh` directory, its one file, its cache
/// directory and the one directory in it, which is the control account's
/// own (the read helper's staging, `ud_adapters::helper`).
pub const SSH_DIR: &str = ".ssh";
pub const AUTHORIZED_KEYS: &str = "authorized_keys";
pub const CACHE_DIR: &str = ".cache";
pub const HELPER_CACHE: &str = "update-desk";

/// The sealed home's entries, relative to the home, in the order the
/// script makes them: each root's but the last, which is the control
/// account's own, mode 0700.
pub const SEALED_HOME: [&str; 4] = [
    ".ssh",
    ".ssh/authorized_keys",
    ".cache",
    ".cache/update-desk",
];

/// The largest `authorized_keys` the wrapper reads.
pub const MAX_AUTHORIZED_KEYS_BYTES: u64 = 16 * 1024;

/// The largest accounts file the wrapper reads.
pub const MAX_ACCOUNTS_BYTES: u64 = 4 * 1024;

/// Pi's account's name for the control account `control`, or `None` when
/// it would break the account grammar (`control` over 29 bytes).
pub fn pi_account_for(control: &str) -> Option<String> {
    let pi = format!("{control}{PI_SUFFIX}");
    (account_ok(control) && account_ok(&pi)).then_some(pi)
}

/// The key types an `authorized_keys` line may hold here.
pub const KEY_TYPES: [&str; 6] = [
    "ssh-ed25519",
    "sk-ssh-ed25519@openssh.com",
    "ecdsa-sha2-nistp256",
    "ecdsa-sha2-nistp384",
    "ecdsa-sha2-nistp521",
    "ssh-rsa",
];

/// An OpenSSH public key: its type and its base64 body, nothing else (no
/// options, no comment).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicKey {
    pub kind: String,
    pub body: String,
}

impl PublicKey {
    /// The first key of a `.pub` file's text: `<type> <base64> [comment]`
    /// on the first line that is neither empty nor a comment. `None` for a
    /// type outside [`KEY_TYPES`] or a body outside base64 (at most 8 KiB).
    pub fn parse(text: &str) -> Option<PublicKey> {
        let line = text
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with('#'))?;
        let mut w = line.split_ascii_whitespace();
        let (kind, body) = (w.next()?, w.next()?);
        let body_ok = !body.is_empty()
            && body.len() <= 8192
            && body
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b));
        (KEY_TYPES.contains(&kind) && body_ok).then(|| PublicKey {
            kind: kind.to_owned(),
            body: body.to_owned(),
        })
    }

    /// The sealed `authorized_keys` file's whole text (**designer's
    /// call**): this key alone, with `restrict`, which turns off
    /// forwarding, a terminal and `~/.ssh/rc`.
    pub fn authorized_keys(&self) -> String {
        format!("restrict {} {}\n", self.kind, self.body)
    }
}

/// The SHA-256 of `bytes`, lower-case hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The accounts file's contents: one line each, `control <name>`,
/// `pi <name>`, then `user <name>` for each per-user account, sorted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Accounts {
    pub control: String,
    pub pi: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub users: Vec<String>,
}

impl Accounts {
    /// Whether every name keeps the grammar, no name is given twice, and
    /// the users are sorted.
    pub fn valid(&self) -> bool {
        let mut seen = std::collections::BTreeSet::new();
        std::iter::once(&self.control)
            .chain(std::iter::once(&self.pi))
            .chain(self.users.iter())
            .all(|a| account_ok(a) && seen.insert(a.as_str()))
            && self.users.windows(2).all(|w| w[0] < w[1])
            && self.users.len() <= crate::bundle::MAX_PER_USER
    }

    pub fn render(&self) -> String {
        let mut s = format!("control {}\npi {}\n", self.control, self.pi);
        for u in &self.users {
            s.push_str(&format!("user {u}\n"));
        }
        s
    }

    /// The file's text, exactly as [`Accounts::render`] writes it.
    pub fn parse(text: &str) -> Option<Accounts> {
        let mut lines = text.split_inclusive('\n');
        let take = |l: Option<&str>, tag: &str| -> Option<String> {
            let rest = l?.strip_suffix('\n')?.strip_prefix(tag)?;
            rest.strip_prefix(' ').map(str::to_owned)
        };
        let control = take(lines.next(), "control")?;
        let pi = take(lines.next(), "pi")?;
        let mut users = Vec::new();
        for l in lines {
            users.push(take(Some(l), "user")?);
        }
        let a = Accounts { control, pi, users };
        (a.valid() && a.render() == text).then_some(a)
    }
}

/// Why the wrapper does not find the accounts separated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Breach {
    /// No accounts file, or one that is not root's alone or does not parse:
    /// the bundle was installed before Task 28b, or without the seal.
    NoAccountsFile,
    /// An account the file names is not in root's `/etc/passwd` exactly
    /// once (detail: the name), or has uid 0.
    AccountUnknown,
    /// Two accounts that must differ have one uid (detail: the second).
    SharedUid,
    /// The control account's shell is not [`CONTROL_SHELL`].
    ControlShell,
    /// The control account's home is `/`, not a normalised absolute path,
    /// or another account's home too (Pi's included).
    ControlHome,
    /// A directory on the way to the home, or an entry of the sealed home,
    /// is not as [`SEALED_HOME`] says: a link, another kind, another owner,
    /// writable by group or others, or with a POSIX ACL beyond the mode
    /// (detail: its path).
    NotSealed,
    /// The sealed home, `.ssh` or `.cache` holds an entry the layout does
    /// not name (detail: the directory).
    Unexpected,
    /// A read failed (detail: the path, where fixed).
    Io,
}

/// The wrapper's check of the accounts (a `status` answer to the
/// capability probe only): what the accounts file names, and either the
/// SHA-256 of the control account's sealed `authorized_keys` or the
/// first breach found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountsCheck {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accounts: Option<Accounts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authorized_keys_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub breach: Option<Breach>,
    /// The account or path a breach is about, within
    /// [`crate::grammar::detail_path_ok`] or the account grammar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl AccountsCheck {
    /// Exactly one of a breach and the key's hash; every value within its
    /// grammar.
    pub fn valid(&self) -> bool {
        let detail_ok = self
            .detail
            .as_deref()
            .is_none_or(|d| crate::grammar::detail_path_ok(d) || account_ok(d));
        let shape = match (&self.breach, &self.authorized_keys_sha256) {
            (None, Some(h)) => sha256_ok(h) && self.accounts.is_some() && self.detail.is_none(),
            (Some(_), None) => true,
            _ => false,
        };
        shape && detail_ok && self.accounts.as_ref().is_none_or(Accounts::valid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pis_account_is_the_control_accounts_with_a_suffix() {
        assert_eq!(
            pi_account_for("update-desk").as_deref(),
            Some("update-desk-pi")
        );
        assert_eq!(pi_account_for(&"a".repeat(29)).map(|s| s.len()), Some(32));
        assert_eq!(pi_account_for(&"a".repeat(30)), None);
        assert_eq!(pi_account_for("Root"), None);
    }

    #[test]
    fn accounts_file_round_trips_and_is_strict() {
        let a = Accounts {
            control: "update-desk".into(),
            pi: "update-desk-pi".into(),
            users: vec!["alice".into(), "demo".into()],
        };
        let text = a.render();
        assert_eq!(
            text,
            "control update-desk\npi update-desk-pi\nuser alice\nuser demo\n"
        );
        assert_eq!(Accounts::parse(&text), Some(a));
        for bad in [
            "",
            "control update-desk\n",
            "control update-desk\npi update-desk-pi",
            "pi update-desk-pi\ncontrol update-desk\n",
            "control update-desk\npi update-desk\n",
            "control update-desk\npi update-desk-pi\nuser demo\nuser alice\n",
            "control update-desk\npi update-desk-pi\nuser Demo\n",
            "control  update-desk\npi update-desk-pi\n",
            "control update-desk\npi update-desk-pi\n\n",
            "control update-desk\r\npi update-desk-pi\n",
        ] {
            assert_eq!(Accounts::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn public_keys_parse_strictly_and_seal_with_restrict() {
        let k = PublicKey::parse("# c\n\nssh-ed25519 AAAAC3Nza+/= desk@example\n").unwrap();
        assert_eq!(k.kind, "ssh-ed25519");
        assert_eq!(k.authorized_keys(), "restrict ssh-ed25519 AAAAC3Nza+/=\n");
        for bad in [
            "",
            "ssh-ed25519",
            "ssh-dss AAAA",
            "ssh-ed25519 AA'A",
            "command=\"x\" ssh-ed25519 AAAA",
        ] {
            assert_eq!(PublicKey::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_check_holds_a_breach_or_the_hash() {
        let accounts = Some(Accounts {
            control: "update-desk".into(),
            pi: "update-desk-pi".into(),
            users: Vec::new(),
        });
        let ok = AccountsCheck {
            accounts: accounts.clone(),
            authorized_keys_sha256: Some("ab".repeat(32)),
            breach: None,
            detail: None,
        };
        assert!(ok.valid());
        let breach = AccountsCheck {
            accounts: None,
            authorized_keys_sha256: None,
            breach: Some(Breach::NotSealed),
            detail: Some("/home/update-desk/.profile".into()),
        };
        assert!(breach.valid());
        assert!(
            !AccountsCheck {
                breach: Some(Breach::Io),
                ..ok.clone()
            }
            .valid()
        );
        assert!(
            !AccountsCheck {
                accounts: None,
                ..ok.clone()
            }
            .valid()
        );
        assert!(
            !AccountsCheck {
                detail: Some("a b".into()),
                ..breach
            }
            .valid()
        );
        let json = serde_json::to_string(&ok).unwrap();
        assert_eq!(serde_json::from_str::<AccountsCheck>(&json).unwrap(), ok);
    }
}
