//! Generic host definitions (DESIGN 3.1). Constructors validate every field;
//! a `HostSpec` that exists is safe to place in an `ssh` argv after `--`.

use std::fmt;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HostError {
    #[error("invalid host id {0:?}")]
    Id(String),
    #[error("invalid host name {0:?}")]
    Name(String),
    #[error("invalid user {0:?}")]
    User(String),
    #[error("port {0} is outside 1-65535")]
    Port(u32),
    #[error("identity path must be absolute and plain")]
    Identity,
    #[error("display name must be 1-80 printable characters")]
    DisplayName,
    #[error("per-user account logins: {0}")]
    Accounts(String),
}

/// The most per-user account logins a host has, beside its transport login
/// (DESIGN 14.4 *Accounts*): one less than the enrolment's account limit.
pub const MAX_ACCOUNT_LOGINS: usize = 15;

/// A per-user account's own login on an SSH host (DESIGN 14.4
/// *Accounts*, PLAN Task 27): the account a user-level install belongs to,
/// reached as itself with its own key, on the host's destination and
/// host key. It gets no sudo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountLogin {
    pub user: String,
    pub identity: Option<PathBuf>,
}

/// A validated SSH destination host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostName {
    Dns(String),
    Ipv4(Ipv4Addr),
    Ipv6(Ipv6Addr),
}

impl HostName {
    /// Accepts a DNS name of LDH labels, an IPv4 literal or an IPv6 literal
    /// (bare or in brackets, without a zone). DNS names are lowercased.
    pub fn parse(s: &str) -> Result<Self, HostError> {
        let err = || HostError::Name(s.to_owned());
        if s.is_empty() || s.len() > 253 || s.starts_with('-') {
            return Err(err());
        }
        let bare = s
            .strip_prefix('[')
            .and_then(|r| r.strip_suffix(']'))
            .unwrap_or(s);
        if bare.contains(':') {
            return bare
                .parse::<Ipv6Addr>()
                .map(HostName::Ipv6)
                .map_err(|_| err());
        }
        if bare.len() != s.len() {
            return Err(err());
        }
        let labels: Vec<&str> = s.split('.').collect();
        let all_numeric = |l: &str| l.bytes().all(|b| b.is_ascii_digit());
        if labels.iter().all(|l| !l.is_empty() && all_numeric(l)) {
            return s.parse::<Ipv4Addr>().map(HostName::Ipv4).map_err(|_| err());
        }
        let ldh = |l: &&str| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        };
        if !labels.iter().all(ldh) || all_numeric(labels[labels.len() - 1]) {
            return Err(err());
        }
        Ok(HostName::Dns(s.to_ascii_lowercase()))
    }

    /// The form passed to `ssh` after `--`.
    pub fn argv_form(&self) -> String {
        match self {
            HostName::Dns(d) => d.clone(),
            HostName::Ipv4(a) => a.to_string(),
            HostName::Ipv6(a) => a.to_string(),
        }
    }

    /// The form used in `user@host:port` displays (IPv6 bracketed).
    pub fn display_form(&self) -> String {
        match self {
            HostName::Ipv6(a) => format!("[{a}]"),
            other => other.argv_form(),
        }
    }
}

impl fmt::Display for HostName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display_form())
    }
}

/// `^[a-z_][a-z0-9_.-]{0,31}$`
pub fn validate_user(u: &str) -> Result<(), HostError> {
    let b = u.as_bytes();
    let ok = !b.is_empty()
        && b.len() <= 32
        && (b[0].is_ascii_lowercase() || b[0] == b'_')
        && b[1..]
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"_.-".contains(c));
    if ok {
        Ok(())
    } else {
        Err(HostError::User(u.to_owned()))
    }
}

/// `^[a-z0-9][a-z0-9-]{0,62}$`; also used for record IDs.
pub fn validate_id(id: &str) -> bool {
    let b = id.as_bytes();
    !b.is_empty()
        && b.len() <= 63
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

pub(crate) fn validate_display_name(n: &str) -> bool {
    let n_chars = n.chars().count();
    (1..=80).contains(&n_chars) && !n.chars().any(char::is_control) && n.trim() == n
}

/// An absolute path with no `.`/`..` components and no control characters.
pub(crate) fn plain_absolute_path(p: &str) -> Option<PathBuf> {
    let path = Path::new(p);
    let plain = path.is_absolute()
        && !p.chars().any(char::is_control)
        && !p.ends_with('/')
        && path
            .components()
            .all(|c| matches!(c, Component::RootDir | Component::Normal(_)));
    plain.then(|| path.to_path_buf())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Transport {
    Local,
    Ssh {
        user: String,
        host: HostName,
        port: u16,
        identity: Option<PathBuf>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostSpec {
    pub id: String,
    pub name: String,
    pub transport: Transport,
    /// Per-user account logins, beside the transport login (SSH only;
    /// sorted by account name). The transport login is the host's
    /// dedicated account.
    pub accounts: Vec<AccountLogin>,
}

impl HostSpec {
    pub fn local(id: &str, name: &str) -> Result<Self, HostError> {
        Self::check_common(id, name)?;
        Ok(HostSpec {
            id: id.to_owned(),
            name: name.to_owned(),
            transport: Transport::Local,
            accounts: Vec::new(),
        })
    }

    pub fn ssh(
        id: &str,
        name: &str,
        user: &str,
        host: &str,
        port: Option<u32>,
        identity: Option<&str>,
    ) -> Result<Self, HostError> {
        Self::check_common(id, name)?;
        validate_user(user)?;
        let host = HostName::parse(host)?;
        let port = port.unwrap_or(22);
        let port = u16::try_from(port)
            .ok()
            .filter(|p| *p != 0)
            .ok_or(HostError::Port(port))?;
        let identity = identity
            .map(|i| plain_absolute_path(i).ok_or(HostError::Identity))
            .transpose()?;
        Ok(HostSpec {
            id: id.to_owned(),
            name: name.to_owned(),
            transport: Transport::Ssh {
                user: user.to_owned(),
                host,
                port,
                identity,
            },
            accounts: Vec::new(),
        })
    }

    /// The host with these per-user account logins (`(user, identity)`),
    /// each validated like the transport login. Only an SSH host has them;
    /// none may be the transport account or appear twice.
    pub fn with_accounts(mut self, logins: &[(&str, Option<&str>)]) -> Result<Self, HostError> {
        let bad = |m: String| HostError::Accounts(m);
        let Transport::Ssh { user, .. } = &self.transport else {
            if logins.is_empty() {
                return Ok(self);
            }
            return Err(bad("a local host has no per-user logins".into()));
        };
        if logins.len() > MAX_ACCOUNT_LOGINS {
            return Err(bad(format!("at most {MAX_ACCOUNT_LOGINS}")));
        }
        let mut accounts = Vec::new();
        for (u, identity) in logins {
            validate_user(u)?;
            if u == user {
                return Err(bad(format!("{u} is the host's transport login")));
            }
            if accounts.iter().any(|a: &AccountLogin| a.user == *u) {
                return Err(bad(format!("{u} is listed twice")));
            }
            let identity = identity
                .map(|i| plain_absolute_path(i).ok_or(HostError::Identity))
                .transpose()?;
            accounts.push(AccountLogin {
                user: (*u).to_owned(),
                identity,
            });
        }
        accounts.sort_by(|a, b| a.user.cmp(&b.user));
        self.accounts = accounts;
        Ok(self)
    }

    /// The host as `account` logs in to it: the same destination (and so
    /// the same host key), that account's user and identity, and no
    /// per-user logins of its own. `None` when the host has no such login.
    pub fn login_as(&self, account: &str) -> Option<HostSpec> {
        let Transport::Ssh { host, port, .. } = &self.transport else {
            return None;
        };
        let a = self.accounts.iter().find(|a| a.user == account)?;
        Some(HostSpec {
            id: self.id.clone(),
            name: self.name.clone(),
            transport: Transport::Ssh {
                user: a.user.clone(),
                host: host.clone(),
                port: *port,
                identity: a.identity.clone(),
            },
            accounts: Vec::new(),
        })
    }

    fn check_common(id: &str, name: &str) -> Result<(), HostError> {
        if !validate_id(id) {
            return Err(HostError::Id(id.to_owned()));
        }
        if !validate_display_name(name) {
            return Err(HostError::DisplayName);
        }
        Ok(())
    }

    /// `user@host:port` for SSH hosts, `local` otherwise.
    pub fn destination_display(&self) -> String {
        match &self.transport {
            Transport::Local => "local".to_owned(),
            Transport::Ssh {
                user, host, port, ..
            } => format!("{user}@{}:{port}", host.display_form()),
        }
    }
}
