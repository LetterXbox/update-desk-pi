//! The per-host install bundle (DESIGN 14.4 *Installed once* and *As
//! built (Part E)*; PLAN Task 27 Part E): the files the wrapper expects at
//! its fixed paths, the sudoers line, and the one install command the
//! desk shows on the host's install page. Here, beside the paths the
//! wrapper reads, so the two cannot drift; the wrapper itself links none
//! of it.
//!
//! The desk never runs any of this. The owner copies the release wrapper,
//! the release account helper (PLAN Task 28 Part B2b) and the generated
//! script to the host and runs the script as root.
//!
//! **The script** (**designer's calls**), POSIX `sh` with numeric
//! ownership checks only (no user database lookup):
//! - **Preflight before any change:** it runs as root, with two
//!   arguments, the release wrapper and the release account helper, each a
//!   regular file whose SHA-256 is the one the desk offered; every directory on the way to each path it writes, where it
//!   exists, is a real directory owned by root that neither group nor
//!   others can write, and every file it would replace is a regular file
//!   of the same kind; the npm configuration files are absent or empty;
//!   `/etc/sudoers.d` exists and `visudo` is present; with systemd,
//!   `loginctl` is present; and, when it seals, every account check below.
//!   Any breach refuses with nothing changed.
//!   `/tmp` must be root's and sticky (review P261-C2).
//! - **Order** (review P260-C3): the two files are first copied, checked,
//!   into a directory of root's alone (`mktemp -d` in `/tmp`) and
//!   installed from there, since sealing may move them away with the
//!   control account's old home (review P261-C2); then the directories
//!   (review P263-C1: the archive record below lives in the wrapper's state
//!   directory), the account steps, the files, the sudoers rule, the
//!   accounts file, lingering and `dpkg-repack`.
//! - **Failures after the checks** (review P261-C3). Every change is
//!   checked, and every way out of the script passes one exit handler:
//!   - it removes only what this run created exclusively (the inputs'
//!     directory, the staging directory);
//!   - it names the steps done, each recorded as it finished (each
//!     directory made, each file written, each account's lingering; review
//!     P263-C3), which are kept;
//!   - a command that fails where no check expected it still reaches it;
//!   - it runs without errexit, keeps the status it was called with, and
//!     names a temporary directory it could not remove (review P263-C2).
//!
//!   Running the command again repeats every step, idempotently: what was
//!   done is done again with the same result, and the rest completes;
//!   unless a tool it ran (`useradd`, `usermod`, `visudo`, `loginctl`,
//!   `apt-get`) stopped half way, or the machine did. That cannot be undone
//!   from here, so the message says to fix what the tool reports first.
//! - **`put`** checks each of its commands and removes its draft on any
//!   failure, so a failed or short write never replaces the file.
//! - **Then the files**, each written beside its place (`<path>.ud-new`)
//!   and renamed over it: the wrapper and the account helper (0755 each,
//!   each SHA-256 checked again on the copy), the request key and host id (0600), the two empty npm
//!   configuration files (0600), the fixed Docker configuration (0600);
//!   the directories with their modes. Running it again leaves the same
//!   state.
//! - **The sudoers drop-in** `/etc/sudoers.d/update-desk` (0440): written
//!   under a name holding a `.` (which sudo's `@includedir` skips), checked
//!   with `visudo -cf`, renamed into place, then the whole configuration
//!   checked with `visudo -c`. A drop-in that was there before is kept
//!   first as `update-desk.ud-old` (a hard link, so its mode and contents
//!   are exactly the same; `@includedir` skips the name too). When the
//!   whole configuration does not check, that drop-in is put back, or
//!   without one the new rule is removed (review P194); either way the
//!   script refuses.
//! - **Lingering** (`loginctl enable-linger`) for the dedicated account
//!   and each enrolled per-user account, on a host with systemd.
//! - **`dpkg-repack`**, installed with `apt-get` where `/usr/bin/apt-get`
//!   exists and `/usr/bin/dpkg-repack` does not. Whether apt is present is
//!   decided on the host, when the script runs, so one script serves a
//!   host with apt and one without.
//! - **The two accounts** (PLAN Task 28b Part 1; [`crate::accounts`]),
//!   when the bundle carries the desk's key ([`Seal`]):
//!   - *checked first:* the control account is in `/etc/passwd` once, not
//!     uid 0, with a home that is no other account's and lies under
//!     directories only root can change; the name its old home would move
//!     to is free (review P260-C3); Pi's account, if it exists, is another
//!     uid with another home, and that home takes the desk's key as Pi's
//!     account itself judges it (`setpriv`, a test that writes nothing: a
//!     directory it can write, and `.ssh`, if there, likewise, with no
//!     directory at `.ssh/authorized_keys`); if it does not exist, neither
//!     its new home nor a group of its name does; `useradd`, `usermod`,
//!     `setpriv`, `chown`, `mktemp` and the text tools are present where
//!     needed;
//!   - *Pi's account* is created when missing (`useradd --system`, a home
//!     of its own under [`crate::accounts::PI_HOME_PARENT`], shell
//!     [`crate::accounts::PI_SHELL`], no password), and the desk's key is
//!     written as its `authorized_keys`, as Pi's account itself, so root
//!     never writes into a directory Pi's account owns. **Review
//!     P261-C4:** both run under `setpriv` (Pi's uid, gid and groups, no
//!     capability, no new privileges), which, unlike `runuser` or `su`,
//!     opens no PAM session: no session module (`pam_mkhomedir`,
//!     `pam_exec`) runs, so the check changes nothing;
//!   - *the control account is sealed:* unless its home is already exactly
//!     the sealed layout, a new one is built in a directory this run
//!     creates exclusively beside it (`mktemp -d`, `.ud-seal.XXXXXXXX`;
//!     review P260-C2: no directory it finds is ever taken for staging or
//!     removed), the old one is moved aside to the name checked free,
//!     `<home>.ud-old-<time>`, and kept for the owner, and the new one is
//!     renamed into place. A failed rename puts the old home back. Once
//!     the new home is in place, the old one is made root's, mode 0700
//!     (review P261-C7), so nothing in it is within any other account's
//!     reach. Its path is recorded ([`ARCHIVE_PENDING`]) before the move and
//!     removed only once it is checked root's, 0700; every sealing run
//!     finishes a recorded archive first, so a run that failed there, or
//!     stopped, is completed by the next and never reported done before
//!     (review P263-C1). A failure removes only the staging directory it created;
//!     its shell becomes [`crate::accounts::CONTROL_SHELL`];
//!   - *the accounts file* names both, and the per-user accounts;
//!   - lingering covers Pi's account too.
//!
//!   Without a seal (a local host, or a login on ssh's default identity,
//!   whose key the desk cannot name), the script does none of this, and
//!   the host is not separated.

use crate::accounts::{
    ACCOUNTS_PATH, Accounts, CONTROL_SHELL, PI_HOME_PARENT, PI_SHELL, PublicKey, pi_account_for,
};
use crate::grammar::{host_id_ok, sha256_ok};
use crate::{HOST_ID_PATH, KEY_PATH, REQUESTS_DIR, WRAPPER_PATH};

/// The wrapper's directory, root-owned, mode 0755.
pub const WRAPPER_DIR: &str = "/usr/local/libexec/update-desk";
/// The account helper's place (DESIGN 14.5 *As built (PLAN Task 28 Part
/// B2)*): beside the wrapper, root-owned, mode 0755, run by the desk as an
/// item's account without sudo (`ud_xfer::proto::HELPER_PATH` is this).
pub const XFER_PATH: &str = "/usr/local/libexec/update-desk/ud-xfer";
/// The directory of the key, the host id and the fixed configuration,
/// root-owned, mode 0700 (**designer's call**).
pub const CONFIG_DIR: &str = "/etc/update-desk";
/// The wrapper's state (requests, backups, the saved `.deb` store),
/// root-owned, mode 0700 (**designer's call**; the wrapper needs root's
/// alone).
pub const STATE_DIR: &str = "/var/lib/update-desk";
/// The saved `.deb` store (DESIGN 14.13), root-owned, mode 0700.
pub const DEBS_DIR: &str = "/var/lib/update-desk/debs";
/// npm's user and global configuration for `npm-global`: empty, 0600
/// (PLAN Task 27 review P177-C1).
pub const NPM_USER_CONFIG: &str = "/etc/update-desk/npm-user.npmrc";
pub const NPM_GLOBAL_CONFIG: &str = "/etc/update-desk/npm-global.npmrc";
/// Docker's configuration directory for the compose verbs, and its file.
pub const DOCKER_CONFIG_DIR: &str = "/etc/update-desk/docker";
pub const DOCKER_CONFIG: &str = "/etc/update-desk/docker/config.json";
/// The Docker configuration's exact bytes (DESIGN 14.4 *As built (Part
/// D2b)*): the checked plugin directory ahead of user configuration.
pub const DOCKER_CONFIG_BYTES: &str =
    r#"{"cliPluginsExtraDirs":["/usr/libexec/docker/cli-plugins"]}"#;
/// The sudoers drop-in (**designer's call**), mode 0440.
pub const SUDOERS_PATH: &str = "/etc/sudoers.d/update-desk";

/// Each directory the script makes or tightens, in order, with its mode.
pub const DIRS: [(&str, &str); 6] = [
    (WRAPPER_DIR, "0755"),
    (CONFIG_DIR, "0700"),
    (DOCKER_CONFIG_DIR, "0700"),
    (STATE_DIR, "0700"),
    (REQUESTS_DIR, "0700"),
    (DEBS_DIR, "0700"),
];

/// The programs at fixed paths, and what needs each: shown on the install
/// page. All but the last are the ones the release wrapper runs, at the
/// fixed paths compiled into it (DESIGN 14.4 *Executables*); a program
/// missing at its path refuses only the verbs that need it
/// (`insecure_path`), so their items stay monitor only, and a test in the
/// wrapper keeps them equal to its own constants. The last is the account
/// helper the bundle installs (PLAN Task 28 Part B2b), which the desk runs
/// as an item's account, never the wrapper.
pub const EXECUTABLES: [(&str, &str); 15] = [
    ("/usr/bin/systemd-run", "every action"),
    ("/usr/bin/systemctl", "every action, status and service"),
    ("/usr/bin/env", "every action"),
    ("/usr/bin/apt-get", "apt items"),
    ("/usr/bin/dpkg", "apt items"),
    ("/usr/bin/dpkg-query", "apt items"),
    ("/usr/bin/dpkg-deb", "apt items"),
    ("/usr/bin/dpkg-repack", "apt restore by rebuild"),
    ("/usr/bin/perl", "apt restore by rebuild"),
    ("/usr/bin/node", "npm items"),
    ("/usr/share/nodejs/npm/bin/npm-cli.js", "npm items"),
    ("/usr/bin/docker", "container items"),
    (
        "/usr/libexec/docker/cli-plugins/docker-compose",
        "container items",
    ),
    (WRAPPER_PATH, "the wrapper itself"),
    (
        XFER_PATH,
        "user-level items' backups and restores (the account helper, run as the item's account)",
    ),
];

/// The most per-user accounts a bundle names (as `ud_core`'s enrolment
/// record allows with the dedicated account: 16 in all).
pub const MAX_PER_USER: usize = 15;

/// What a bundle cannot be made from. No variant holds the key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BundleError {
    HostId,
    /// An account name outside the grammar, or named twice.
    Account(String),
    TooManyAccounts,
    WrapperHash,
    /// The account helper's SHA-256 breaks its grammar.
    HelperHash,
    RequestKey,
    /// The seal's Pi account is not the control account's
    /// ([`pi_account_for`]), or is also a per-user account.
    PiAccount,
}

impl std::fmt::Display for BundleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BundleError::HostId => f.write_str("the host id breaks its grammar"),
            BundleError::Account(a) => write!(f, "the account {a:?} cannot be named here"),
            BundleError::TooManyAccounts => {
                write!(f, "at most {MAX_PER_USER} per-user accounts")
            }
            BundleError::WrapperHash => f.write_str("the wrapper's SHA-256 breaks its grammar"),
            BundleError::HelperHash => {
                f.write_str("the account helper's SHA-256 breaks its grammar")
            }
            BundleError::RequestKey => f.write_str("the request key is not 64 lower-case hex"),
            BundleError::PiAccount => f.write_str(
                "Pi's account must be the control account's name with -pi, and no per-user account",
            ),
        }
    }
}

impl std::error::Error for BundleError {}

/// An account name as the desk's host cards spell them
/// (`ud_core::hosts::validate_user`): a lower-case letter or `_`, then up
/// to 31 of lower-case letters, digits, `_`, `.` and `-`. None of these
/// needs quoting in sudoers or in a single-quoted shell word.
pub fn account_ok(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && (b[0].is_ascii_lowercase() || b[0] == b'_')
        && b[1..]
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"_.-".contains(c))
}

/// The sudoers line for `account` (DESIGN 14.4 §2): the wrapper, with no
/// arguments, as root, without a password.
pub fn sudoers_line(account: &str) -> String {
    format!("{account} ALL=(root) NOPASSWD: {WRAPPER_PATH} \"\"")
}

/// The script's file name for `host_id` (**designer's call**).
pub fn script_name(host_id: &str) -> String {
    format!("update-desk-install-{host_id}.sh")
}

/// The wrapper's file name in the bundle.
pub const WRAPPER_NAME: &str = "ud-root";

/// The account helper's file name in the bundle.
pub const XFER_NAME: &str = "ud-xfer";

/// The one command the owner runs on the host, in the directory where
/// the three files were copied.
pub fn install_command(host_id: &str) -> String {
    format!(
        "sudo sh ./{} ./{WRAPPER_NAME} ./{XFER_NAME}",
        script_name(host_id)
    )
}

/// One host's bundle.
pub struct Bundle<'a> {
    pub host_id: &'a str,
    /// The host's dedicated account (the enrolment record's).
    pub dedicated: &'a str,
    /// The enrolled per-user accounts.
    pub per_user: &'a [String],
    /// The release wrapper's SHA-256, lower-case hex.
    pub wrapper_sha256: &'a str,
    /// The release account helper's SHA-256, lower-case hex.
    pub xfer_sha256: &'a str,
    /// The host's request key, 64 lower-case hex digits.
    pub request_key: &'a str,
    /// Pi's account and the sealed control account (PLAN Task 28b Part 1);
    /// `None`: neither.
    pub seal: Option<Seal<'a>>,
}

/// What separating the accounts needs: Pi's account's name, and the desk's
/// key, the one the control login offers.
pub struct Seal<'a> {
    pub pi: &'a str,
    pub key: &'a PublicKey,
}

fn key_ok(k: &str) -> bool {
    k.len() == 64
        && k.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl Bundle<'_> {
    pub fn validate(&self) -> Result<(), BundleError> {
        if !host_id_ok(self.host_id) {
            return Err(BundleError::HostId);
        }
        if self.per_user.len() > MAX_PER_USER {
            return Err(BundleError::TooManyAccounts);
        }
        let mut seen = std::collections::BTreeSet::new();
        for a in std::iter::once(self.dedicated).chain(self.per_user.iter().map(String::as_str)) {
            if !account_ok(a) || !seen.insert(a) {
                return Err(BundleError::Account(a.to_owned()));
            }
        }
        if !sha256_ok(self.wrapper_sha256) {
            return Err(BundleError::WrapperHash);
        }
        if !sha256_ok(self.xfer_sha256) {
            return Err(BundleError::HelperHash);
        }
        if !key_ok(self.request_key) {
            return Err(BundleError::RequestKey);
        }
        if let Some(seal) = &self.seal {
            let derived = pi_account_for(self.dedicated);
            if derived.as_deref() != Some(seal.pi) || self.per_user.iter().any(|u| u == seal.pi) {
                return Err(BundleError::PiAccount);
            }
        }
        Ok(())
    }

    /// The accounts file the script writes, when it seals.
    pub fn accounts_file(&self) -> Option<Accounts> {
        let seal = self.seal.as_ref()?;
        let mut users = self.per_user.to_vec();
        users.sort();
        Some(Accounts {
            control: self.dedicated.to_owned(),
            pi: seal.pi.to_owned(),
            users,
        })
    }

    /// Every account lingering is enabled for: the dedicated one first,
    /// then Pi's when the bundle seals.
    pub fn accounts(&self) -> Vec<&str> {
        std::iter::once(self.dedicated)
            .chain(self.seal.as_ref().map(|s| s.pi))
            .chain(self.per_user.iter().map(String::as_str))
            .collect()
    }

    /// The install script. Every value it carries is checked against its
    /// grammar first, so each is a plain single-quoted shell word.
    pub fn script(&self) -> Result<String, BundleError> {
        self.validate()?;
        let dirs: Vec<String> = DIRS.iter().map(|(d, m)| format!("{d}:{m}")).collect();
        let (seal, pi, keys) = match &self.seal {
            Some(s) => ("yes", s.pi, s.key.authorized_keys()),
            None => ("no", "", String::new()),
        };
        let accounts_file = self.accounts_file().map(|a| a.render()).unwrap_or_default();
        Ok(SCRIPT
            .replace("@HOST_ID@", self.host_id)
            .replace("@WRAPPER_SHA256@", self.wrapper_sha256)
            .replace("@XFER_SHA256@", self.xfer_sha256)
            .replace("@ACCOUNTS@", &self.accounts().join(" "))
            .replace("@SUDOERS_LINE@", &sudoers_line(self.dedicated))
            .replace("@DIRS@", &dirs.join(" "))
            .replace("@WRAPPER_PATH@", WRAPPER_PATH)
            .replace("@XFER_PATH@", XFER_PATH)
            .replace("@KEY_PATH@", KEY_PATH)
            .replace("@HOST_ID_PATH@", HOST_ID_PATH)
            .replace("@NPM_USER@", NPM_USER_CONFIG)
            .replace("@NPM_GLOBAL@", NPM_GLOBAL_CONFIG)
            .replace("@DOCKER_CONFIG@", DOCKER_CONFIG)
            .replace("@DOCKER_BYTES@", DOCKER_CONFIG_BYTES)
            .replace("@SUDOERS_PATH@", SUDOERS_PATH)
            .replace("@SCRIPT_NAME@", &script_name(self.host_id))
            .replace("@PI_CAN_TAKE_KEY@", PI_CAN_TAKE_KEY)
            .replace("@PI_TAKE_KEY@", PI_TAKE_KEY)
            .replace("@ARCHIVE_PENDING@", ARCHIVE_PENDING)
            .replace("@LAYOUT_DEVICES@", LAYOUT_DEVICES)
            .replace("@LAYOUT_RULES@", LAYOUT_RULES)
            .replace("@MOUNTINFO@", MOUNTINFO)
            .replace("@SEAL@", seal)
            .replace("@CONTROL@", self.dedicated)
            .replace("@PI@", pi)
            .replace("@PI_HOME_PARENT@", PI_HOME_PARENT)
            .replace("@PI_SHELL@", PI_SHELL)
            .replace("@CONTROL_SHELL@", CONTROL_SHELL)
            .replace("@ACCOUNTS_PATH@", ACCOUNTS_PATH)
            .replace("@ACCOUNTS_FILE@", &accounts_file)
            // The desk's public key, then the request key, last, so no
            // other value can be read as a marker in them (a key type may
            // hold `@`).
            .replace("@AUTHORIZED_KEYS@", keys.trim_end_matches('\n'))
            .replace("@REQUEST_KEY@", self.request_key))
    }
}

/// Run by `/bin/sh` as Pi's account (`setpriv`), its home as `$1`, before
/// any change (review P260-C3, P261-C4): whether that account can take
/// the desk's key there. It writes nothing. Exit 3: the home is not a
/// directory it can write and enter; 4: its `.ssh` is there but not such
/// a directory; 5: `.ssh/authorized_keys` is a directory.
pub const PI_CAN_TAKE_KEY: &str = r#"[ -d "$1" ] && [ ! -L "$1" ] && [ -w "$1" ] && [ -x "$1" ] || exit 3
k=$1/.ssh
if [ -e "$k" ] || [ -L "$k" ]; then
  [ -d "$k" ] && [ ! -L "$k" ] && [ -w "$k" ] && [ -x "$k" ] || exit 4
  [ ! -d "$k/authorized_keys" ] || exit 5
fi"#;

/// Run likewise: standard input becomes `$1/.ssh/authorized_keys`,
/// through a file of its own made with `mktemp`, renamed over it.
pub const PI_TAKE_KEY: &str = r#"umask 077; set -eu; mkdir -p -- "$1/.ssh"; t=$(mktemp -- "$1/.ssh/.authorized_keys.XXXXXXXX"); cat > "$t"; mv -fT -- "$t" "$1/.ssh/authorized_keys""#;

/// The supported layout's rule (reviews P268, P269): `sh` functions the
/// script runs read-only before any change, for both homes and every
/// installation directory. Their evidence comes only through
/// [`LAYOUT_DEVICES`]'s functions and the mount table file, so tests can
/// judge any layout with fixtures standing in for those.
pub const LAYOUT_RULES: &str = r#"# --- The supported layout (reviews P268, P269). ------------------------------
# The overlap checks compare places by spelling and by device and inode.
# That is sound only on layouts where a place has one spelling, so the
# install accepts only these, judged read-only before any change from the
# installer's own mount table, and refuses everything else as unsupported:
# - every mount a compared path passes through (`/`, `/home`, `/var` and
#   the like) is a local ext4 file system without the casefold feature, or
#   an XFS file system without ASCII case-insensitive names, and is
#   attached whole (its mount table root is exactly `/`) and only once in
#   this mount namespace (no other line has its device);
# - `/tmp` may also be a tmpfs, and may be a mount of its own; tmpfs is
#   refused anywhere else;
# - no file system is mounted at or below a home or an installation
#   directory, `/tmp` itself excepted;
# - the device a mount table line names is the device its mount point is
#   on, and the device each path's deepest existing directory is on;
# - a mount table that cannot be read or parsed, two file systems at one
#   mount point, or a superblock that cannot be read is refused too.

# unsupported WHY: the layout is not one the install supports.
unsupported() {
  fail "unsupported layout: $*; no installation changes made, sealing not performed"
}

# mount_fields LINE: a mount table line's device, root, mount point, file
# system type and source (m_dev, m_root, m_mp, m_type, m_src); fails for a
# line that does not parse.
mount_fields() {
  set -f
  # shellcheck disable=SC2086
  set -- $1
  set +f
  [ "$#" -ge 10 ] || return 1
  m_dev=$3
  m_root=$4
  m_mp=$5
  shift 6
  while [ "$#" -gt 0 ] && [ "$1" != - ]; do shift; done
  [ "$#" -ge 3 ] || return 1
  m_type=$2
  m_src=$3
  case $m_dev in *[!0-9:]*|:*|*:|*:*:*|'') return 1 ;; esac
  case $m_dev in *:*) ;; *) return 1 ;; esac
}

# dev_field LINE: a mount table line's device (its third field).
dev_field() {
  set -f
  # shellcheck disable=SC2086
  set -- $1
  set +f
  printf '%s' "${3-}"
}

# fs_supported DEV TYPE SOURCE MOUNTPOINT: the file system is one the
# layout allows there, as its own superblock says.
fs_supported() {
  case $2 in
    ext4|xfs)
      case $3 in /dev/*) ;; *) unsupported "the $2 file system at $4 names no device node ($3)" ;; esac
      is_block "$3" || unsupported "$3, the device of the file system at $4, is not a block device"
      [ "$(rdev_of "$3")" = "$1" ] || unsupported "$3 is not device $1, the file system at $4"
      if [ "$2" = ext4 ]; then
        magic=$(sb_bytes "$3" 1080 2) || unsupported "the superblock of $3 cannot be read"
        [ "$magic" = '53 ef' ] || unsupported "$3 holds no ext4 superblock"
        feat=$(sb_bytes "$3" 1120 4) || unsupported "the superblock of $3 cannot be read"
        set -f
        # shellcheck disable=SC2086
        set -- "$1" "$2" "$3" "$4" $feat
        set +f
        [ "$#" -eq 8 ] || unsupported "the ext4 features of $3 cannot be read"
        [ $(( 0x$7 & 0x02 )) -eq 0 ] ||
          unsupported "the ext4 file system at $4 has the casefold feature"
      else
        magic=$(sb_bytes "$3" 0 4) || unsupported "the superblock of $3 cannot be read"
        [ "$magic" = '58 46 53 42' ] || unsupported "$3 holds no XFS superblock"
        version=$(sb_bytes "$3" 100 2) || unsupported "the superblock of $3 cannot be read"
        set -f
        # shellcheck disable=SC2086
        set -- "$1" "$2" "$3" "$4" $version
        set +f
        [ "$#" -eq 6 ] || unsupported "the XFS version of $3 cannot be read"
        [ $(( 0x$5 & 0x40 )) -eq 0 ] ||
          unsupported "the XFS file system at $4 has ASCII case-insensitive names"
      fi
      ;;
    tmpfs)
      [ "$4" = /tmp ] || unsupported "a tmpfs at $4: tmpfs is supported for /tmp only"
      ;;
    *) unsupported "the $2 file system at $4 is not ext4, XFS, or tmpfs at /tmp" ;;
  esac
}

# layout_path PATH: PATH's mounts are as the layout allows (see above),
# from the mount table in `lines`.
layout_path() {
  inner=''
  inner_mp=''
  seen=' '
  todo=$lines
  while [ -n "$todo" ]; do
    line=${todo%%"$nl"*}
    case $todo in *"$nl"*) todo=${todo#*"$nl"} ;; *) todo='' ;; esac
    mount_fields "$line" || unsupported "a line of the mount table does not parse"
    at_or_below=no
    if [ "$m_mp" = "$1" ]; then at_or_below=yes; fi
    case $m_mp in "$1"/*) at_or_below=yes ;; esac
    if [ "$at_or_below" = yes ] && { [ "$1" != /tmp ] || [ "$m_mp" != /tmp ]; }; then
      unsupported "a file system is mounted at $m_mp, at or below $1"
    fi
    on_way=no
    if [ "$m_mp" = / ] || [ "$m_mp" = "$1" ]; then on_way=yes; fi
    case $1 in "$m_mp"/*) on_way=yes ;; esac
    [ "$on_way" = yes ] || continue
    case $seen in *" $m_mp "*) unsupported "two file systems are mounted at $m_mp" ;; esac
    seen="$seen$m_mp "
    [ "$m_root" = / ] || unsupported "the mount at $m_mp shows only a part ($m_root) of its file system"
    n=0
    others=$lines
    while [ -n "$others" ]; do
      other=${others%%"$nl"*}
      case $others in *"$nl"*) others=${others#*"$nl"} ;; *) others='' ;; esac
      [ "$(dev_field "$other")" = "$m_dev" ] && n=$((n + 1))
    done
    [ "$n" -eq 1 ] || unsupported "the file system at $m_mp (device $m_dev) is mounted more than once"
    fs_supported "$m_dev" "$m_type" "$m_src" "$m_mp"
    [ "$(dev_of "$m_mp")" = "$m_dev" ] || unsupported "$m_mp is not on device $m_dev, as the mount table says"
    if [ "${#m_mp}" -ge "${#inner_mp}" ]; then inner=$m_dev; inner_mp=$m_mp; fi
  done
  [ -n "$inner" ] || unsupported "no mount holds $1"
  # The deepest existing directory of PATH is on the file system the table
  # places it on.
  deepest=/
  p=''
  rest=${1#/}
  while [ -n "$rest" ]; do
    case $rest in
      */*) part=${rest%%/*}; rest=${rest#*/} ;;
      *) part=$rest; rest='' ;;
    esac
    p=$p/$part
    if is_dir "$p"; then deepest=$p; else break; fi
  done
  [ "$(dev_of "$deepest")" = "$inner" ] ||
    unsupported "$deepest is not on device $inner, as the mount table says"
}

# layout_check MOUNTINFO PATHS: every path of the space-separated list
# PATHS (each a plain path, so a single word) is in the supported layout.
layout_check() {
  nl='
'
  [ -f "$1" ] && [ -r "$1" ] || unsupported "the mount table $1 cannot be read"
  lines=$(cat -- "$1") || unsupported "the mount table $1 cannot be read"
  [ -n "$lines" ] || unsupported "the mount table $1 is empty"
  set -f
  # shellcheck disable=SC2086
  for path in $2; do layout_path "$path"; done
  set +f
}"#;

/// How the layout's evidence is read on a host: `stat` for the device a
/// path is on and the device a node is, `[ -d ]` and `[ -b ]`, and `dd`
/// with `od` for the superblock's bytes. Nothing is written and no tool is installed.
pub const LAYOUT_DEVICES: &str = r#"# The layout's evidence, read only (reviews P268, P269): the device a path
# is on, the device a node is, whether it is a block device, and N bytes of
# it at OFFSET, as hex pairs.
dev_of() { stat -c '%Hd:%Ld' -- "$1"; }
is_dir() { [ -d "$1" ] && [ ! -L "$1" ]; }
rdev_of() { stat -L -c '%Hr:%Lr' -- "$1"; }
is_block() { [ -b "$1" ]; }
sb_bytes() {
  b=$(dd if="$1" bs=1 skip="$2" count="$3" 2> /dev/null | od -An -v -tx1) || return 1
  set -f
  # shellcheck disable=SC2086
  set -- $b
  set +f
  printf '%s' "$*"
}"#;

/// The mount table the script reads: its own mount namespace's.
pub const MOUNTINFO: &str = "/proc/self/mountinfo";

/// The record of the control account's old home while it is not yet
/// root's alone (review P263-C1): its path, one line, root's, mode 0600, in
/// the wrapper's state directory. Every sealing run finishes the archive it
/// names before anything else of the seal, and removes it only once the
/// archive is root's, mode 0700.
pub const ARCHIVE_PENDING: &str = "/var/lib/update-desk/seal-archive";

/// The script's text; `@NAME@` markers are filled by [`Bundle::script`].
const SCRIPT: &str = r#"#!/bin/sh
# Update Desk: installs the root wrapper and the account helper on host
# '@HOST_ID@' (DESIGN 14.4, 14.5; PLAN Task 27 Part E, Task 28 Part B2b).
# Generated by the desk for this host only. It holds the host's request
# key: keep it private, and delete it once it succeeded.
#
# Run it as root, beside the release wrapper and account helper the desk
# offered:
#   sudo sh ./@SCRIPT_NAME@ ./ud-root ./ud-xfer
# Every check that can be made in advance runs before anything changes,
# so a refusal there changes nothing. After that every change is checked;
# a failure stops the script, which names the steps it had done (they are
# kept). Running the command again repeats every step: each is idempotent,
# so what was done is done again with the same result and the rest
# completes, unless a tool it ran (useradd, usermod, visudo, loginctl,
# apt-get) stopped half way: fix what that tool reports first.
set -eu
umask 077
PATH=/usr/sbin:/usr/bin:/sbin:/bin
LC_ALL=C
export PATH LC_ALL

host_id='@HOST_ID@'
wrapper_sha256='@WRAPPER_SHA256@'
xfer_sha256='@XFER_SHA256@'
accounts='@ACCOUNTS@'
sudoers_line='@SUDOERS_LINE@'
dirs='@DIRS@'
seal='@SEAL@'
control='@CONTROL@'
pi='@PI@'
authorized_keys='@AUTHORIZED_KEYS@'
accounts_file='@ACCOUNTS_FILE@'
request_key='@REQUEST_KEY@'
pi_can_take_key='@PI_CAN_TAKE_KEY@'
pi_take_key='@PI_TAKE_KEY@'
pending_file='@ARCHIVE_PENDING@'

stage=''
inputs=''
failed=no
done_steps=''
say() { printf 'update-desk install: %s\n' "$*"; }
# step TEXT: TEXT was done, and is kept if a later step fails.
step() { done_steps="$done_steps
  - $*"; say "$*"; }
# Review P261-C3: every way out passes here. Only the directories this run
# created exclusively (mktemp) are removed; what the steps did is named.
# Review P263-C2: the handler runs without errexit, so no failure of its
# own cuts the report short; it keeps the status it was called with, and
# names a temporary directory it could not remove.
finish() {
  status=$1
  set +e
  retained=''
  for d in "$stage" "$inputs"; do
    if [ -n "$d" ] && [ -d "$d" ] && [ ! -L "$d" ]; then
      rm -rf -- "$d" 2> /dev/null
      if [ -e "$d" ] || [ -L "$d" ]; then retained="$retained $d"; fi
    fi
  done
  if [ "$status" -ne 0 ]; then
    if [ "$failed" = no ]; then
      printf 'update-desk install: refused: a command failed unexpectedly (exit %s)\n' "$status" >&2
    fi
    if [ -n "$done_steps" ]; then
      printf 'update-desk install: done before this, and kept (nothing is undone):%s\n' "$done_steps" >&2
      printf 'update-desk install: fix the cause, then run the command again: every step is repeated, idempotently, unless a tool it ran stopped half way; then fix what that tool reports first\n' >&2
    fi
  fi
  if [ -n "$retained" ]; then
    printf 'update-desk install: a temporary directory of this run could not be removed; remove it by hand:%s\n' "$retained" >&2
  fi
  exit "$status"
}
trap 'finish $?' EXIT
fail() {
  failed=yes
  printf 'update-desk install: refused: %s\n' "$*" >&2
  exit 1
}

# safe PATH d|f: not a link, the kind asked for, owned by root, and
# writable by neither group nor others.
safe() {
  [ ! -L "$1" ] || fail "$1 is a symbolic link"
  if [ "$2" = d ]; then
    [ -d "$1" ] || fail "$1 is not a directory"
  else
    [ -f "$1" ] || fail "$1 is not a regular file"
  fi
  meta=$(stat -c '%u %a' -- "$1") || fail "cannot read $1"
  [ "${meta%% *}" = 0 ] || fail "$1 is not owned by root"
  [ $(( 0${meta#* } & 022 )) -eq 0 ] || fail "$1 is writable by group or others"
}

# tree DIR: every part of DIR that exists, from / down, is safe.
tree() {
  safe / d
  p=''
  rest=${1#/}
  while [ -n "$rest" ]; do
    case $rest in
      */*) part=${rest%%/*}; rest=${rest#*/} ;;
      *) part=$rest; rest='' ;;
    esac
    p=$p/$part
    if [ -e "$p" ] || [ -L "$p" ]; then safe "$p" d; fi
  done
}

# existing FILE: a file this script replaces is safe if it is there.
existing() {
  if [ -e "$1" ] || [ -L "$1" ]; then safe "$1" f; fi
}

# put FILE MODE: standard input becomes FILE, written beside it and
# renamed over it; each command checked (review P261-C3), so a failed or
# short write never reaches FILE. Fails (status 1) otherwise.
put() {
  rm -f -- "$1.ud-new" || return 1
  if ! cat > "$1.ud-new"; then rm -f -- "$1.ud-new"; return 1; fi
  if ! chmod "$2" -- "$1.ud-new"; then rm -f -- "$1.ud-new"; return 1; fi
  if ! mv -fT -- "$1.ud-new" "$1"; then rm -f -- "$1.ud-new"; return 1; fi
}

# copy_checked FROM TO SHA MODE: FROM copied beside TO, its SHA-256 checked
# on the copy, then renamed over TO.
copy_checked() {
  rm -f -- "$2.ud-new" || fail "$2.ud-new could not be removed"
  if ! cat < "$1" > "$2.ud-new"; then rm -f -- "$2.ud-new"; fail "$1 could not be copied to $2"; fi
  if [ "$(sum_of "$2.ud-new")" != "$3" ]; then rm -f -- "$2.ud-new"; fail "$1 changed while it was copied"; fi
  if ! chmod "$4" -- "$2.ud-new"; then rm -f -- "$2.ud-new"; fail "$2.ud-new's mode could not be set"; fi
  if ! mv -fT -- "$2.ud-new" "$2"; then rm -f -- "$2.ud-new"; fail "$2 could not be put in place"; fi
}

sum_of() {
  s=$(sha256sum < "$1") || fail "cannot read $1"
  printf '%s\n' "${s%% *}"
}

# passwd_line NAME: NAME's one line in /etc/passwd (root's own file, as the
# wrapper reads it); fails unless there is exactly one.
passwd_line() {
  n=0
  found=''
  while IFS= read -r l; do
    case $l in "$1":*) n=$((n + 1)); found=$l ;; esac
  done < /etc/passwd
  [ "$n" -eq 1 ] || return 1
  printf '%s\n' "$found"
}

# named NAME: how many lines of /etc/passwd are NAME's.
named() {
  n=0
  while IFS= read -r l; do
    case $l in "$1":*) n=$((n + 1)) ;; esac
  done < /etc/passwd
  printf '%s\n' "$n"
}

# field LINE N: the Nth field of a passwd line.
field() { printf '%s\n' "$1" | cut -d: -f"$2"; }

# homes_named HOME: how many passwd lines name HOME as their home.
homes_named() {
  n=0
  while IFS= read -r l; do
    [ "$(field "$l" 6)" = "$1" ] && n=$((n + 1))
  done < /etc/passwd
  printf '%s\n' "$n"
}

# names DIR: DIR's entries, one line, sorted.
names() { ls -A -- "$1" | tr '\n' ' '; }

# as_pi SNIPPET HOME: SNIPPET run by /bin/sh as Pi's account, its home as
# $1. Review P261-C4: setpriv sets the uid, gid and groups and drops every
# capability; unlike runuser or su it opens no PAM session, so nothing a
# session module would do happens.
as_pi() {
  setpriv --reuid="$puid" --regid="$pgid" --init-groups --inh-caps=-all --no-new-privs \
    -- /bin/sh -c "$1" sh "$2"
}

# Review P265: one rule for every path the overlap check compares (the
# control home, Pi's home, existing or to be made, and each directory this
# install writes in), so that comparing spellings is comparing places:
# plain_path PATH WHAT: PATH is absolute, below /, and spelt one way only:
# no empty, `.` or `..` component and no trailing slash.
plain_path() {
  case $1 in
    /*/*|/[!/]*) ;;
    *) fail "$2 '$1' is not an absolute path below /" ;;
  esac
  case $1 in
    */|*//*|*/./*|*/../*|*/.|*/..) fail "$2 '$1' is not a plain path" ;;
  esac
  # Review P267: components are single words, so a place can be listed.
  case $1 in
    *[!A-Za-z0-9/._-]*) fail "$2 '$1' holds a character other than letters, digits, '.', '_', '-' and '/'" ;;
  esac
}

# real_path PATH WHAT: no component of PATH that exists is a symbolic link,
# every directory above it is root's and writable by no group or other
# (`tree`), so no other account can change what the spelling names; and
# PATH, if there, is a real directory.
real_path() {
  tree "${1%/*}"
  if [ -e "$1" ] || [ -L "$1" ]; then
    [ -d "$1" ] && [ ! -L "$1" ] || fail "$2 $1 is not a directory"
  fi
}

# Review P267: places compared by identity, not by spelling. A bind
# mount, a second mount of one file system, or any other alias of a
# directory has that directory's device and inode, so:
# place PATH: `ids`, the device:inode of / and of each component of PATH
# that exists as a real directory, in order, down to the deepest one; and
# `names`, every component's name.
place() {
  ids=$(stat -c '%d:%i' -- /) || fail "cannot read /"
  names=''
  p=''
  gone=no
  rest=${1#/}
  while [ -n "$rest" ]; do
    case $rest in
      */*) part=${rest%%/*}; rest=${rest#*/} ;;
      *) part=$rest; rest='' ;;
    esac
    p=$p/$part
    names="$names $part"
    if [ "$gone" = no ] && [ -d "$p" ] && [ ! -L "$p" ]; then
      ids="$ids $(stat -c '%d:%i' -- "$p")" || fail "cannot read $p"
    else
      gone=yes
    fi
  done
}

# from N WORDS...: the words from the Nth on (0-based), space-joined.
from() {
  n=$1
  shift
  while [ "$n" -gt 0 ] && [ "$#" -gt 0 ]; do shift; n=$((n - 1)); done
  printf '%s' "$*"
}

# lined X Y: one list of names is the other's, or begins it.
lined() {
  [ "$1" = "$2" ] && return 0
  [ -z "$1" ] || [ -z "$2" ] && return 0
  case $1 in "$2 "*) return 0 ;; esac
  case $2 in "$1 "*) return 0 ;; esac
  return 1
}

# through IDS_A NAMES_A IDS_B NAMES_B: A's deepest existing directory is
# one of the directories on B's way, and below it A and B go on along one
# line of names: so A is B, lies inside it, or contains it.
through() {
  anchor=''
  ka=0
  for id in $1; do anchor=$id; ka=$((ka + 1)); done
  # shellcheck disable=SC2086
  rem=$(from $((ka - 1)) $2)
  j=0
  for id in $3; do
    if [ "$id" = "$anchor" ]; then
      # shellcheck disable=SC2086
      tail_b=$(from "$j" $4)
      if lined "$rem" "$tail_b"; then return 0; fi
    fi
    j=$((j + 1))
  done
  return 1
}

@LAYOUT_DEVICES@

@LAYOUT_RULES@

# overlaps A B: A is B, lies inside it, or contains it: by spelling, or as
# places (review P267). Under the supported layout (reviews P268, P269:
# `layout_check`, which must also pass, before any change) a place has one
# spelling below each mount, so these two comparisons decide overlap; on
# any other layout they would not, and the install refuses.
overlaps() {
  [ "$1" = "$2" ] && return 0
  case $1 in "$2"/*) return 0 ;; esac
  case $2 in "$1"/*) return 0 ;; esac
  place "$1"
  ids_a=$ids
  names_a=$names
  place "$2"
  through "$ids_a" "$names_a" "$ids" "$names" && return 0
  through "$ids" "$names" "$ids_a" "$names_a" && return 0
  return 1
}

# move_new FROM TO WHAT: FROM renamed to TO, which must not exist (review
# P267, a backstop at the point of use): a TO that exists when it is
# checked is refused, and `-T` keeps mv from moving into a directory. The
# check and the rename are two steps, not one atomic operation: an empty
# directory made at TO between them would be replaced (review P268-C3,
# queued in PLAN Task 28c Part C). The layout rule and the overlap checks,
# not this, are what keep the destinations apart.
move_new() {
  if [ -e "$2" ] || [ -L "$2" ]; then
    fail "$2 exists already, so $3 is not moved there: nothing is moved into or over an existing path"
  fi
  mv -T -- "$1" "$2"
}

# apart_from_installation PATH WHAT: PATH overlaps none of the directories
# the install makes or writes in (review P264-C1): the wrapper's and
# configuration directories, its state (the archive record's included),
# /etc/sudoers.d and /tmp, where the inputs are staged.
apart_from_installation() {
  for d in $dirs /etc/sudoers.d:- /tmp:-; do
    if overlaps "$1" "${d%:*}"; then
      fail "$2, $1, overlaps ${d%:*}, which this install writes in: give the account another home"
    fi
  done
}

# contain ARCHIVE: the control account's old home, kept for the owner, made
# root's alone (review P261-C7) and checked so; until it is, the record in
# $pending_file stays, and every run finishes it before anything else of
# the seal (review P263-C1).
contain() {
  if [ -e "$1" ] || [ -L "$1" ]; then
    [ -d "$1" ] && [ ! -L "$1" ] || fail "$1, the previous home, is not a directory: check it, then remove $pending_file"
    chown -- 0:0 "$1" || fail "chown could not make $1 root's; the install is not complete until it is: fix this, then run the command again"
    chmod 0700 -- "$1" || fail "chmod could not make $1 mode 0700; the install is not complete until it is: fix this, then run the command again"
    [ "$(stat -c '%u %a' -- "$1")" = '0 700' ] || fail "$1 is not root's alone after chown and chmod"
    step "$1 made root's alone (0700); delete it once you no longer need it"
  else
    say "$1, the previous home an earlier run kept, is no longer there"
  fi
  rm -f -- "$pending_file" || fail "$pending_file could not be removed"
}

# sealed_now: the control account's home is exactly the sealed layout
# (the wrapper checks it again, ACLs included).
sealed_now() {
  [ -d "$chome" ] && [ ! -L "$chome" ] || return 1
  [ "$(stat -c '%u %a' -- "$chome")" = '0 755' ] || return 1
  [ "$(names "$chome")" = '.cache .ssh ' ] || return 1
  k=$chome/.ssh
  [ -d "$k" ] && [ ! -L "$k" ] && [ "$(stat -c '%u %a' -- "$k")" = '0 755' ] || return 1
  [ "$(names "$k")" = 'authorized_keys ' ] || return 1
  k=$chome/.ssh/authorized_keys
  [ -f "$k" ] && [ ! -L "$k" ] && [ "$(stat -c '%u %a %h' -- "$k")" = '0 644 1' ] || return 1
  [ "$(cat -- "$k")" = "$authorized_keys" ] || return 1
  [ "$(stat -c %s -- "$k")" -eq $(( ${#authorized_keys} + 1 )) ] || return 1
  k=$chome/.cache
  [ -d "$k" ] && [ ! -L "$k" ] && [ "$(stat -c '%u %a' -- "$k")" = '0 755' ] || return 1
  [ "$(names "$k")" = 'update-desk ' ] || return 1
  k=$chome/.cache/update-desk
  [ -d "$k" ] && [ ! -L "$k" ] && [ "$(stat -c %a -- "$k")" = 700 ]
}

# --- Checks; nothing changes before they all pass. -------------------------
[ "$(id -u)" = 0 ] || fail "run this as root"
[ "$#" -eq 2 ] || fail "usage: sh $0 PATH-OF-ud-root PATH-OF-ud-xfer"
src=$1
xfer_src=$2
[ ! -L "$src" ] && [ -f "$src" ] || fail "$src is not a regular file"
[ "$(sum_of "$src")" = "$wrapper_sha256" ] ||
  fail "$src is not the release wrapper the desk offered (SHA-256 $wrapper_sha256)"
[ ! -L "$xfer_src" ] && [ -f "$xfer_src" ] || fail "$xfer_src is not a regular file"
[ "$(sum_of "$xfer_src")" = "$xfer_sha256" ] ||
  fail "$xfer_src is not the release account helper the desk offered (SHA-256 $xfer_sha256)"
# Review P261-C2: the two files are copied, checked, into a directory of
# root's alone before anything else, and installed from there; /tmp must
# be root's and sticky, so no other account can remove that directory.
[ -d /tmp ] && [ ! -L /tmp ] && [ -k /tmp ] && [ "$(stat -c %u -- /tmp)" = 0 ] ||
  fail "/tmp is not a sticky directory of root's"
command -v mktemp > /dev/null || fail "mktemp is missing"
for d in $dirs /etc/sudoers.d:- /tmp:-; do plain_path "${d%:*}" "the directory"; done
for d in $dirs; do tree "${d%:*}"; done
tree /etc/sudoers.d
[ -d /etc/sudoers.d ] || fail "/etc/sudoers.d is missing: install sudo first"
command -v visudo > /dev/null || fail "visudo is missing: install sudo first"
for f in '@WRAPPER_PATH@' '@XFER_PATH@' '@KEY_PATH@' '@HOST_ID_PATH@' \
  '@DOCKER_CONFIG@' '@SUDOERS_PATH@' '@ACCOUNTS_PATH@'; do
  existing "$f"
done
for f in '@NPM_USER@' '@NPM_GLOBAL@'; do
  existing "$f"
  [ ! -s "$f" ] || fail "$f is not empty; Update Desk needs it empty"
done
systemd=no
if [ -d /run/systemd/system ]; then
  systemd=yes
  command -v loginctl > /dev/null || fail "loginctl is missing"
fi
if [ "$seal" = yes ]; then
  cline=$(passwd_line "$control") ||
    fail "$control is not in /etc/passwd exactly once"
  cuid=$(field "$cline" 3)
  cgid=$(field "$cline" 4)
  chome=$(field "$cline" 6)
  [ "$cuid" != 0 ] || fail "$control has uid 0"
  plain_path "$chome" "$control's home"
  [ "$(homes_named "$chome")" -eq 1 ] || fail "$control's home $chome is another account's home too"
  # Review P264-C1: the home is moved, replaced and archived whole, and the
  # directories are made before it is sealed, so it may neither be nor
  # contain nor lie inside a directory this install writes or keeps state
  # in: then no directory made would land in the home, and no seal would
  # carry the archive record away.
  apart_from_installation "$chome" "$control's home"
  real_path "$chome" "$control's home"
  for t in setpriv chown cut ls tr date dd od; do
    command -v "$t" > /dev/null || fail "$t is missing"
  done
  [ -x '@CONTROL_SHELL@' ] || fail "@CONTROL_SHELL@ is missing"
  # Review P263-C1: an earlier run's archive that is not yet root's alone
  # is recorded; this run finishes it first.
  pending=''
  if [ -e "$pending_file" ] || [ -L "$pending_file" ]; then
    safe "$pending_file" f
    [ "$(stat -c %a -- "$pending_file")" = 600 ] || fail "$pending_file is not mode 0600"
    pending=$(cat -- "$pending_file") || fail "cannot read $pending_file"
    stamp=${pending#"$chome".ud-old-}
    case $stamp in
      "$pending"|*[!0-9]*|'') fail "$pending_file names '$pending', which is not an archive of $chome" ;;
    esac
    [ "${#stamp}" -eq 14 ] || fail "$pending_file names '$pending', which is not an archive of $chome"
  fi
  # Review P260-C3: where the old home goes is decided, and checked free,
  # before anything changes. Only root can create a name in its parent,
  # which `tree` found root's alone.
  sealed=no
  if sealed_now; then sealed=yes; fi
  old=''
  if [ "$sealed" = no ] && [ -e "$chome" ]; then
    old=$chome.ud-old-$(date +%Y%m%d%H%M%S)
    [ ! -e "$old" ] && [ ! -L "$old" ] || fail "$old, where the previous home would go, is in the way"
  fi
  if pline=$(passwd_line "$pi"); then
    puid=$(field "$pline" 3)
    pgid=$(field "$pline" 4)
    [ "$puid" != 0 ] || fail "$pi has uid 0"
    [ "$puid" != "$cuid" ] || fail "$pi has $control's uid"
    phome=$(field "$pline" 6)
  else
    [ "$(named "$pi")" -eq 0 ] || fail "$pi is in /etc/passwd more than once"
    pline=''
    command -v useradd > /dev/null || fail "useradd is missing: it creates $pi"
    phome='@PI_HOME_PARENT@'/"$pi"
    # Review P260-C3: useradd would refuse, or adopt what is there.
    [ ! -e "$phome" ] && [ ! -L "$phome" ] || fail "$phome is in the way of $pi's new home"
    while IFS= read -r l; do
      case $l in "$pi":*) fail "a group $pi exists, so useradd --user-group would refuse" ;; esac
    done < /etc/group
  fi
  # Review P265-C1, C2: Pi's home, existing or to be made, under the same
  # rule as the control home, apart from the installation and from the
  # control home, which the seal moves whole.
  plain_path "$phome" "$pi's home"
  apart_from_installation "$phome" "$pi's home"
  if overlaps "$phome" "$chome"; then
    fail "$pi's home $phome and $control's home $chome overlap: the seal would move one into the other"
  fi
  real_path "$phome" "$pi's home"
  if [ -n "$pline" ]; then
    # Review P260-C3, P261-C4: its home takes the desk's key, as Pi's
    # account itself judges it (as_pi); nothing is written.
    as_pi "$pi_can_take_key" "$phome" ||
      fail "$pi's home $phome cannot take the desk's key: it must be a directory $pi can write, and its .ssh, if there, a directory $pi can write with no directory at .ssh/authorized_keys"
  fi
  [ "$(field "$cline" 7)" = '@CONTROL_SHELL@' ] ||
    command -v usermod > /dev/null || fail "usermod is missing: it sets $control's shell"
  # Reviews P268, P269: the layout every compared path lies in is a
  # supported one, read only, before the first change; the overlap checks
  # above decide only under it.
  compared="$chome $phome"
  for d in $dirs; do compared="$compared ${d%:*}"; done
  layout_check '@MOUNTINFO@' "$compared /etc/sudoers.d /tmp"
fi

# --- Changes, each checked. -------------------------------------------------
# The verified inputs, first (review P261-C2): sealing may move them away
# with the control account's old home.
inputs=$(mktemp -d /tmp/update-desk-install.XXXXXXXX) || fail "no private directory could be made in /tmp"
cat < "$src" > "$inputs/ud-root" || fail "$src could not be copied into $inputs"
cat < "$xfer_src" > "$inputs/ud-xfer" || fail "$xfer_src could not be copied into $inputs"
[ "$(sum_of "$inputs/ud-root")" = "$wrapper_sha256" ] || fail "$src changed while it was copied"
[ "$(sum_of "$inputs/ud-xfer")" = "$xfer_sha256" ] || fail "$xfer_src changed while it was copied"

# The directories (review P263-C1: the archive record lives in the wrapper's
# state directory, so it is there before the accounts).
for d in $dirs; do
  dir=${d%:*}
  p=''
  rest=${dir#/}
  while [ -n "$rest" ]; do
    case $rest in
      */*) part=${rest%%/*}; rest=${rest#*/} ;;
      *) part=$rest; rest='' ;;
    esac
    p=$p/$part
    if [ ! -d "$p" ]; then
      mkdir -m 0755 -- "$p" || fail "$p could not be made"
      step "$p made"
    fi
  done
  chmod "${d#*:}" -- "$dir" || fail "$dir's mode could not be set"
done

# The accounts (PLAN Task 28b), before the files: what can still fail here
# is a tool's own failure.
if [ "$seal" = yes ]; then
  if [ -n "$pending" ]; then contain "$pending"; fi
  # Pi's account: an unprivileged account of its own, with the desk's key.
  if [ -z "$pline" ]; then
    useradd --system --user-group --create-home --home-dir '@PI_HOME_PARENT@'/"$pi" \
      --shell '@PI_SHELL@' "$pi" || fail "useradd could not create $pi"
    pline=$(passwd_line "$pi") || fail "$pi was not created"
    puid=$(field "$pline" 3)
    pgid=$(field "$pline" 4)
    step "account $pi created"
  fi
  # The home checked before any change, and no other (review P265-C1).
  [ "$(field "$pline" 6)" = "$phome" ] ||
    fail "$pi's home is $(field "$pline" 6), not $phome, the one checked before any change"
  # Written as Pi's account itself: root never writes into its home.
  printf '%s\n' "$authorized_keys" | as_pi "$pi_take_key" "$phome" ||
    fail "the desk's key could not be installed for $pi"
  step "the desk's key installed for $pi"

  # The control account, sealed: a root-owned home with the desk's key
  # alone, and its own directory for the read helper. Review P260-C2: it
  # is built in a directory this run creates exclusively (mktemp), never
  # in one it finds.
  if [ "$sealed" = yes ]; then
    say "$control's home $chome is already sealed"
  else
    stage=$(mktemp -d -- "${chome%/*}/.ud-seal.XXXXXXXX") || fail "no staging directory could be made beside $chome"
    { chmod 0755 -- "$stage" &&
      mkdir -m 0755 -- "$stage/.ssh" "$stage/.cache" &&
      printf '%s\n' "$authorized_keys" > "$stage/.ssh/authorized_keys" &&
      chmod 0644 -- "$stage/.ssh/authorized_keys" &&
      mkdir -m 0700 -- "$stage/.cache/update-desk"; } || fail "the sealed home could not be built"
    if [ -n "$old" ]; then
      # Recorded before the move, so a failure or a crash after it leaves
      # the archive to finish (review P263-C1).
      # Review P267: the archive's name, free in the preflight, is checked
      # free again here, before the record names it.
      if [ -e "$old" ] || [ -L "$old" ]; then
        fail "$old exists already, so $chome is not moved there: nothing is moved into or over an existing path"
      fi
      printf '%s\n' "$old" | put "$pending_file" 0600 || fail "$pending_file could not be written"
      move_new "$chome" "$old" "$chome" || fail "$chome could not be moved to $old"
      if [ -e "$chome" ] || [ -L "$chome" ]; then
        fail "$chome exists again after the previous home was moved to $old, so the sealed home is not moved there; the previous home is at $old"
      fi
      if ! mv -T -- "$stage" "$chome"; then
        move_new "$old" "$chome" "the previous home" ||
          fail "the sealed home could not be put in place, nor the previous home put back: it is at $old; move it back to $chome"
        rm -f -- "$pending_file" || fail "the previous home was put back, but $pending_file could not be removed"
        fail "the sealed home could not be put in place, so the previous home was put back"
      fi
      stage=''
      step "$control's previous home was moved to $old"
      # Review P261-C7: what it holds is kept for the owner, out of every
      # account's reach but root's.
      contain "$old"
    else
      move_new "$stage" "$chome" "the sealed home" || fail "the sealed home could not be put in place"
      stage=''
    fi
    step "$control's home $chome sealed"
  fi
  chown -- "$cuid:$cgid" "$chome/.cache/update-desk" || fail "chown could not give $chome/.cache/update-desk to $control"
  if [ "$(field "$cline" 7)" != '@CONTROL_SHELL@' ]; then
    usermod -s '@CONTROL_SHELL@' "$control" || fail "usermod could not set $control's shell"
    step "$control's shell set to @CONTROL_SHELL@"
  fi
fi

# --- Files. -----------------------------------------------------------------
copy_checked "$inputs/ud-root" '@WRAPPER_PATH@' "$wrapper_sha256" 0755
step "wrapper installed at @WRAPPER_PATH@"
copy_checked "$inputs/ud-xfer" '@XFER_PATH@' "$xfer_sha256" 0755
step "account helper installed at @XFER_PATH@"

# Review P263-C3: each write is a step of its own.
printf '%s\n' "$request_key" | put '@KEY_PATH@' 0600 || fail "@KEY_PATH@ could not be written"
step "request key installed at @KEY_PATH@"
printf '%s\n' "$host_id" | put '@HOST_ID_PATH@' 0600 || fail "@HOST_ID_PATH@ could not be written"
step "host id installed at @HOST_ID_PATH@"

for f in '@NPM_USER@' '@NPM_GLOBAL@'; do
  if [ -e "$f" ]; then
    chmod 0600 -- "$f" || fail "$f's mode could not be set"
  else
    put "$f" 0600 < /dev/null || fail "$f could not be written"
  fi
  step "npm configuration $f installed"
done
printf '%s' '@DOCKER_BYTES@' | put '@DOCKER_CONFIG@' 0600 || fail "@DOCKER_CONFIG@ could not be written"
step "Docker configuration installed at @DOCKER_CONFIG@"

rm -f -- '@SUDOERS_PATH@.ud-new' '@SUDOERS_PATH@.ud-old' || fail "an earlier sudoers draft could not be removed"
printf '%s\n' "$sudoers_line" > '@SUDOERS_PATH@.ud-new' || fail "the sudoers draft could not be written"
chmod 0440 -- '@SUDOERS_PATH@.ud-new' || fail "the sudoers draft's mode could not be set"
if ! visudo -cf '@SUDOERS_PATH@.ud-new' > /dev/null; then
  rm -f -- '@SUDOERS_PATH@.ud-new'
  fail "visudo refused the sudoers line"
fi
# The drop-in there before, if any, is kept until the whole configuration
# checks, then put back if it does not.
previous=no
if [ -e '@SUDOERS_PATH@' ]; then
  ln -- '@SUDOERS_PATH@' '@SUDOERS_PATH@.ud-old' || fail "the previous sudoers rule could not be kept aside"
  previous=yes
fi
mv -fT -- '@SUDOERS_PATH@.ud-new' '@SUDOERS_PATH@' || fail "the sudoers rule could not be put in place"
if ! visudo -c > /dev/null; then
  if [ "$previous" = yes ]; then
    mv -fT -- '@SUDOERS_PATH@.ud-old' '@SUDOERS_PATH@' ||
      fail "sudo's configuration does not check with the new rule, and the previous rule could not be put back: it is @SUDOERS_PATH@.ud-old"
    fail "sudo's configuration does not check with the new rule, so the previous rule was put back"
  fi
  rm -f -- '@SUDOERS_PATH@' ||
    fail "sudo's configuration does not check with the new rule, and the rule could not be removed: remove @SUDOERS_PATH@"
  fail "sudo's configuration does not check with the new rule, so the rule was removed"
fi
rm -f -- '@SUDOERS_PATH@.ud-old' || fail "@SUDOERS_PATH@.ud-old could not be removed"
step "sudoers rule installed at @SUDOERS_PATH@"

# The accounts file, once its directory is there: it tells the wrapper
# whom to check.
if [ "$seal" = yes ]; then
  printf '%s' "$accounts_file" | put '@ACCOUNTS_PATH@' 0600 || fail "@ACCOUNTS_PATH@ could not be written"
  step "accounts recorded in @ACCOUNTS_PATH@: re-check the host, then stage the read helper again"
else
  rm -f -- '@ACCOUNTS_PATH@' || fail "@ACCOUNTS_PATH@ could not be removed"
fi

if [ "$systemd" = yes ]; then
  # Review P261-C3: each account is a step of its own.
  for a in $accounts; do
    loginctl enable-linger "$a" || fail "loginctl could not enable lingering for $a"
    step "lingering enabled for $a"
  done
else
  say "no systemd here: lingering skipped; the wrapper needs systemd, so root-needing items stay monitor only"
fi

if [ -x /usr/bin/apt-get ]; then
  if [ -x /usr/bin/dpkg-repack ]; then
    say "dpkg-repack is present"
  else
    DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends dpkg-repack ||
      fail "everything else is installed, but apt-get could not install dpkg-repack; run apt-get update, then run this again"
    step "dpkg-repack installed"
  fi
fi

say "done: re-check the host in Update Desk, then delete this script"
"#;

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a";
    const XFER: &str = "e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1";

    fn bundle(per_user: &[String]) -> Bundle<'_> {
        Bundle {
            host_id: "demo-web",
            dedicated: "update-desk",
            per_user,
            wrapper_sha256: "ab",
            xfer_sha256: XFER,
            request_key: KEY,
            seal: None,
        }
    }

    fn desk_key() -> PublicKey {
        PublicKey::parse("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIDemoDemoDemo desk").unwrap()
    }

    #[test]
    fn sudoers_line_is_designs() {
        assert_eq!(
            sudoers_line("update-desk"),
            "update-desk ALL=(root) NOPASSWD: /usr/local/libexec/update-desk/ud-root \"\""
        );
    }

    #[test]
    fn script_carries_each_value_once_and_no_marker() {
        let sha = "cd".repeat(32);
        let per_user = vec!["demo".to_owned()];
        let mut b = bundle(&per_user);
        b.wrapper_sha256 = &sha;
        let s = b.script().unwrap();
        // Every marker was filled.
        assert!(!s.contains('@'), "{s}");
        assert_eq!(s.matches(KEY).count(), 1, "the key appears once");
        assert!(s.contains(&format!("wrapper_sha256='{sha}'")));
        assert!(s.contains(&format!("xfer_sha256='{XFER}'")));
        assert!(s.contains("'/usr/local/libexec/update-desk/ud-xfer'"));
        assert!(s.contains("accounts='update-desk demo'"));
        assert!(s.contains(&format!("sudoers_line='{}'", sudoers_line("update-desk"))));
        assert!(s.contains(
            "dirs='/usr/local/libexec/update-desk:0755 /etc/update-desk:0700 \
             /etc/update-desk/docker:0700 /var/lib/update-desk:0700 \
             /var/lib/update-desk/requests:0700 /var/lib/update-desk/debs:0700'"
        ));
        assert!(s.contains(DOCKER_CONFIG_BYTES));
        assert!(s.starts_with("#!/bin/sh\n"));
    }

    #[test]
    fn script_refuses_values_outside_their_grammar() {
        let sha = "cd".repeat(32);
        let none: Vec<String> = Vec::new();
        let mut b = bundle(&none);
        assert_eq!(b.script().err(), Some(BundleError::WrapperHash));
        b.wrapper_sha256 = &sha;
        assert!(b.script().is_ok());
        b.xfer_sha256 = "ab";
        assert_eq!(b.script().err(), Some(BundleError::HelperHash));
        b.xfer_sha256 = XFER;
        b.request_key = "5A5A";
        assert_eq!(b.script().err(), Some(BundleError::RequestKey));
        let upper = KEY.to_uppercase();
        b.request_key = &upper;
        assert_eq!(b.script().err(), Some(BundleError::RequestKey));
        b.request_key = KEY;
        b.host_id = "demo web";
        assert_eq!(b.script().err(), Some(BundleError::HostId));
        b.host_id = "demo-web";
        for bad in ["root ALL", "a'b", "Demo", "-x", "", "a\nb"] {
            b.dedicated = bad;
            assert_eq!(
                b.script().err(),
                Some(BundleError::Account(bad.to_owned())),
                "{bad:?}"
            );
        }
        b.dedicated = "update-desk";
        let twice = vec!["update-desk".to_owned()];
        b.per_user = &twice;
        assert!(matches!(b.script(), Err(BundleError::Account(_))));
        let many: Vec<String> = (0..16).map(|i| format!("user{i}")).collect();
        b.per_user = &many;
        assert_eq!(b.script().err(), Some(BundleError::TooManyAccounts));
        // No error names the key.
        b.per_user = &none;
        b.request_key = "zz";
        assert!(!b.script().unwrap_err().to_string().contains("zz"));
    }

    #[test]
    fn script_parses_as_sh() {
        let sha = "cd".repeat(32);
        let none: Vec<String> = Vec::new();
        let key = desk_key();
        for seal in [false, true] {
            let mut b = bundle(&none);
            b.wrapper_sha256 = &sha;
            if seal {
                b.seal = Some(Seal {
                    pi: "update-desk-pi",
                    key: &key,
                });
            }
            let s = b.script().unwrap();
            let mut c = std::process::Command::new("sh")
                .arg("-n")
                .stdin(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            std::io::Write::write_all(c.stdin.as_mut().unwrap(), s.as_bytes()).unwrap();
            drop(c.stdin.take());
            assert!(c.wait().unwrap().success(), "seal {seal}");
        }
    }

    /// PLAN Task 28b Part 1: a sealing bundle names Pi's account, the
    /// desk's key with `restrict`, and the accounts file; one without does
    /// none of it.
    #[test]
    fn script_with_a_seal_carries_pis_account_and_the_desks_key() {
        let sha = "cd".repeat(32);
        let per_user = vec!["demo".to_owned(), "alice".to_owned()];
        let key = desk_key();
        let mut b = bundle(&per_user);
        b.wrapper_sha256 = &sha;
        let plain = b.script().unwrap();
        assert!(plain.contains("seal='no'"));
        assert!(plain.contains("pi=''"));
        assert!(plain.contains("authorized_keys=''"));
        assert!(plain.contains("accounts_file=''"));
        assert!(plain.contains("accounts='update-desk demo alice'"));
        b.seal = Some(Seal {
            pi: "update-desk-pi",
            key: &key,
        });
        let s = b.script().unwrap();
        assert!(!s.contains('@'), "{s}");
        assert!(s.contains("seal='yes'"));
        assert!(s.contains("control='update-desk'"));
        assert!(s.contains("pi='update-desk-pi'"));
        assert!(s.contains(
            "authorized_keys='restrict ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIDemoDemoDemo'"
        ));
        assert!(s.contains(
            "accounts_file='control update-desk\npi update-desk-pi\nuser alice\nuser demo\n'"
        ));
        assert!(s.contains("accounts='update-desk update-desk-pi demo alice'"));
        assert!(s.contains("--home-dir '/home'/\"$pi\""));
        assert!(s.contains("usermod -s '/bin/sh' \"$control\""));
        assert_eq!(s.matches(KEY).count(), 1, "the request key appears once");
        assert_eq!(
            b.accounts_file().unwrap().render(),
            "control update-desk\npi update-desk-pi\nuser alice\nuser demo\n"
        );
    }

    #[test]
    fn a_seal_names_the_control_accounts_pi_account_only() {
        let sha = "cd".repeat(32);
        let key = desk_key();
        for (per_user, pi) in [
            (vec![], "update-desk"),
            (vec![], "other-pi"),
            (vec!["update-desk-pi".to_owned()], "update-desk-pi"),
        ] {
            let mut b = bundle(&per_user);
            b.wrapper_sha256 = &sha;
            b.seal = Some(Seal { pi, key: &key });
            assert_eq!(b.script().err(), Some(BundleError::PiAccount), "{pi}");
        }
    }

    /// Review P261-C4: the two snippets the script runs as Pi's account,
    /// judged with real, unprivileged credentials: this test's own account
    /// plays Pi's, and the kernel, not a stub, decides what it may write.
    /// (The root-ns tests run them as the namespace's root, which may
    /// write anything, so they cannot show this.)
    #[test]
    fn pi_snippets_follow_the_accounts_own_permissions() {
        use std::os::unix::fs::PermissionsExt as _;
        use std::process::{Command, Stdio};
        let uid = Command::new("id").arg("-u").output().unwrap();
        assert_ne!(
            String::from_utf8_lossy(&uid.stdout).trim(),
            "0",
            "run these tests as an account other than root: root passes every permission check"
        );
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base =
            std::env::temp_dir().join(format!("udpi-pi-snippets-{}-{nanos}", std::process::id()));
        std::fs::create_dir(&base).unwrap();
        let mode = |p: &std::path::Path, m: u32| {
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap()
        };
        mode(&base, 0o700);
        // When the test returns or unwinds (not on an abort or a kill), a
        // directory it closed is opened again (`Open`, dropped first) and
        // `base` is removed (`Gone`).
        struct Gone(std::path::PathBuf);
        impl Drop for Gone {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        struct Open(std::path::PathBuf);
        impl Drop for Open {
            fn drop(&mut self) {
                let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700));
            }
        }
        let _gone = Gone(base.clone());
        let run = |snippet: &str, home: &std::path::Path, input: &str| -> Option<i32> {
            let mut c = Command::new("/bin/sh")
                .arg("-c")
                .arg(snippet)
                .arg("sh")
                .arg(home)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            std::io::Write::write_all(c.stdin.as_mut().unwrap(), input.as_bytes()).unwrap();
            drop(c.stdin.take());
            c.wait().unwrap().code()
        };
        let key = "restrict ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIDemoDemoDemo\n";
        // No home.
        let home = base.join("pi");
        assert_eq!(run(PI_CAN_TAKE_KEY, &home, ""), Some(3));
        // A home it cannot write: refused, and nothing is written.
        std::fs::create_dir(&home).unwrap();
        let _home = Open(home.clone());
        mode(&home, 0o555);
        assert_eq!(run(PI_CAN_TAKE_KEY, &home, ""), Some(3));
        assert_ne!(run(PI_TAKE_KEY, &home, key), Some(0));
        assert!(!home.join(".ssh").exists());
        // Its own home, no `.ssh` yet: it takes the key, privately.
        mode(&home, 0o700);
        assert_eq!(run(PI_CAN_TAKE_KEY, &home, ""), Some(0));
        assert_eq!(run(PI_TAKE_KEY, &home, key), Some(0));
        assert_eq!(
            std::fs::read_to_string(home.join(".ssh/authorized_keys")).unwrap(),
            key
        );
        let m = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(m(&home.join(".ssh")), 0o700);
        assert_eq!(m(&home.join(".ssh/authorized_keys")), 0o600);
        // Again, over the key it has: the same file.
        assert_eq!(run(PI_TAKE_KEY, &home, key), Some(0));
        assert_eq!(std::fs::read_dir(home.join(".ssh")).unwrap().count(), 1);
        // A `.ssh` it cannot write: refused, and the key is not replaced.
        let _ssh = Open(home.join(".ssh"));
        mode(&home.join(".ssh"), 0o555);
        assert_eq!(run(PI_CAN_TAKE_KEY, &home, ""), Some(4));
        assert_ne!(run(PI_TAKE_KEY, &home, "other\n"), Some(0));
        assert_eq!(
            std::fs::read_to_string(home.join(".ssh/authorized_keys")).unwrap(),
            key
        );
        mode(&home.join(".ssh"), 0o700);
        // A directory at `.ssh/authorized_keys`.
        std::fs::remove_file(home.join(".ssh/authorized_keys")).unwrap();
        std::fs::create_dir(home.join(".ssh/authorized_keys")).unwrap();
        assert_eq!(run(PI_CAN_TAKE_KEY, &home, ""), Some(5));
        std::fs::remove_dir(home.join(".ssh/authorized_keys")).unwrap();
        // A file at `.ssh`.
        std::fs::remove_dir(home.join(".ssh")).unwrap();
        std::fs::write(home.join(".ssh"), "x").unwrap();
        assert_eq!(run(PI_CAN_TAKE_KEY, &home, ""), Some(4));
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn script_holds_the_pi_snippets_and_no_runuser() {
        let sha = "cd".repeat(32);
        let none: Vec<String> = Vec::new();
        let mut b = bundle(&none);
        b.wrapper_sha256 = &sha;
        let s = b.script().unwrap();
        assert!(s.contains(&format!("pi_can_take_key='{PI_CAN_TAKE_KEY}'")));
        assert!(s.contains(&format!("pi_take_key='{PI_TAKE_KEY}'")));
        assert!(!PI_CAN_TAKE_KEY.contains('\'') && !PI_TAKE_KEY.contains('\''));
        assert!(!s.contains("runuser -u"), "no PAM session (review P261-C4)");
        assert!(s.contains("setpriv --reuid="));
    }

    // --- The supported layout (reviews P268, P269), judged from fixtures ---

    /// A superblock fixture: ext4 (`"ext4"`, or `"ext4-casefold"`), XFS
    /// (`"xfs"`, or `"xfs-ascii-ci"`), or nothing that is either.
    fn superblock(kind: &str) -> Vec<u8> {
        let mut b = vec![0u8; 2048];
        match kind {
            "ext4" | "ext4-casefold" => {
                b[1080] = 0x53;
                b[1081] = 0xef;
                // s_feature_incompat: EXT4_FEATURE_INCOMPAT_CASEFOLD, 0x20000.
                if kind == "ext4-casefold" {
                    b[1122] = 0x02;
                }
            }
            "xfs" | "xfs-ascii-ci" => {
                b[..4].copy_from_slice(b"XFSB");
                // sb_versionnum, big-endian: XFS_SB_VERSION_BORGBIT, 0x4000.
                b[100] = if kind == "xfs" { 0x04 } else { 0x44 };
            }
            _ => {}
        }
        b
    }

    /// One layout: its mount table, the device each path prefix is on, the
    /// directories that exist, and each device node with its device and
    /// superblock.
    struct Layout<'a> {
        mountinfo: Option<String>,
        devs: &'a [(&'a str, &'a str)],
        dirs: &'a [&'a str],
        nodes: &'a [(&'a str, &'a str, &'a str)],
    }

    /// The paths the script compares: both homes and every installation
    /// directory.
    const COMPARED: &str = "/home/update-desk /home/update-desk-pi \
        /usr/local/libexec/update-desk /etc/update-desk /etc/update-desk/docker \
        /var/lib/update-desk /var/lib/update-desk/requests /var/lib/update-desk/debs \
        /etc/sudoers.d /tmp";

    /// Runs [`LAYOUT_RULES`] on `l`, with fixture functions standing in for
    /// [`LAYOUT_DEVICES`]'s (only fixture-tested: the real devices are the
    /// root-ns tests' and the VM's): `None` if it accepts, else its reason.
    fn judge(l: &Layout<'_>) -> Option<String> {
        use std::process::Command;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("udpi-layout-{}-{nanos}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        if let Some(m) = &l.mountinfo {
            std::fs::write(dir.join("mountinfo"), m).unwrap();
        }
        let table = |rows: Vec<String>| rows.join("\n") + "\n";
        std::fs::write(
            dir.join("devs"),
            table(l.devs.iter().map(|(p, d)| format!("{p} {d}")).collect()),
        )
        .unwrap();
        std::fs::write(
            dir.join("dirs"),
            table(l.dirs.iter().map(|d| (*d).to_owned()).collect()),
        )
        .unwrap();
        std::fs::write(
            dir.join("nodes"),
            table(l.nodes.iter().map(|(n, d, _)| format!("{n} {d}")).collect()),
        )
        .unwrap();
        for (n, _, kind) in l.nodes {
            std::fs::write(
                dir.join(format!("sb{}", n.replace('/', "_"))),
                superblock(kind),
            )
            .unwrap();
        }
        let fixture = r#"
dev_of() {
  p=$1
  while :; do
    v=$(grep -m1 "^$p " "$F/devs" | cut -d' ' -f2)
    if [ -n "$v" ]; then printf '%s\n' "$v"; return 0; fi
    [ "$p" = / ] && return 1
    p=${p%/*}
    [ -n "$p" ] || p=/
  done
}
is_dir() { grep -qx -- "$1" "$F/dirs"; }
rdev_of() { grep -m1 "^$1 " "$F/nodes" | cut -d' ' -f2; }
is_block() { grep -q "^$1 " "$F/nodes"; }
sb_bytes() {
  n=$(printf '%s' "$1" | tr / _)
  b=$(dd if="$F/sb$n" bs=1 skip="$2" count="$3" 2> /dev/null | od -An -v -tx1) || return 1
  set -f
  set -- $b
  set +f
  printf '%s' "$*"
}
"#;
        let script = format!(
            "fail() {{ printf '%s\\n' \"$*\"; exit 1; }}\n{LAYOUT_RULES}\n{fixture}\n\
             layout_check \"$F/mountinfo\" \"{COMPARED}\" && echo PASS\n"
        );
        let out = Command::new("/bin/sh")
            .arg("-c")
            .arg(&script)
            .env("F", &dir)
            .output()
            .unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        match (out.status.success(), text.as_str()) {
            (true, "PASS") => None,
            (false, t) if !t.is_empty() => Some(t.to_owned()),
            other => panic!(
                "unexpected: {other:?} {}",
                String::from_utf8_lossy(&out.stderr)
            ),
        }
    }

    /// Directories a conventional Debian host has, for the walks to the
    /// deepest existing directory.
    const DIRS: &[&str] = &[
        "/home",
        "/usr",
        "/usr/local",
        "/usr/local/libexec",
        "/etc",
        "/etc/sudoers.d",
        "/var",
        "/var/lib",
        "/tmp",
    ];
    const ROOT_EXT4: &str = "21 1 8:1 / / rw,relatime shared:1 - ext4 /dev/sda1 rw\n";
    const SYSTEM: &str = "22 21 0:21 / /proc rw,nosuid shared:5 - proc proc rw\n\
        23 21 0:22 / /sys rw,nosuid shared:6 - sysfs sysfs rw\n\
        24 21 0:5 / /dev rw,nosuid shared:2 - devtmpfs udev rw,size=1000k\n\
        25 21 0:24 / /run rw,nosuid shared:7 - tmpfs tmpfs rw,size=200k\n";

    /// Review P269 item 3: the ordinary layouts pass.
    #[test]
    fn layout_rule_accepts_the_ordinary_layouts() {
        let root = [("/", "8:1")];
        let sda1 = [("/dev/sda1", "8:1", "ext4")];
        let cases: Vec<(&str, Layout<'_>)> = vec![
            (
                "one ext4 root file system, casefold off",
                Layout {
                    mountinfo: Some(ROOT_EXT4.into()),
                    devs: &root,
                    dirs: DIRS,
                    nodes: &sda1,
                },
            ),
            (
                "one XFS root file system, case-sensitive",
                Layout {
                    mountinfo: Some("21 1 8:1 / / rw - xfs /dev/sda1 rw\n".into()),
                    devs: &root,
                    dirs: DIRS,
                    nodes: &[("/dev/sda1", "8:1", "xfs")],
                },
            ),
            (
                "/home on an ext4 file system of its own",
                Layout {
                    mountinfo: Some("21 1 8:1 / / rw - ext4 /dev/sda1 rw\n30 21 8:2 / /home rw - ext4 /dev/sda2 rw\n".into()),
                    devs: &[("/", "8:1"), ("/home", "8:2")],
                    dirs: DIRS,
                    nodes: &[("/dev/sda1", "8:1", "ext4"), ("/dev/sda2", "8:2", "ext4")],
                },
            ),
            (
                "/home on an XFS file system of its own",
                Layout {
                    mountinfo: Some("21 1 8:1 / / rw - ext4 /dev/sda1 rw\n30 21 8:2 / /home rw - xfs /dev/sda2 rw\n".into()),
                    devs: &[("/", "8:1"), ("/home", "8:2")],
                    dirs: DIRS,
                    nodes: &[("/dev/sda1", "8:1", "ext4"), ("/dev/sda2", "8:2", "xfs")],
                },
            ),
            (
                "/var on a file system of its own",
                Layout {
                    mountinfo: Some("21 1 8:1 / / rw - ext4 /dev/sda1 rw\n31 21 8:3 / /var rw - xfs /dev/sda3 rw\n".into()),
                    devs: &[("/", "8:1"), ("/var", "8:3")],
                    dirs: DIRS,
                    nodes: &[("/dev/sda1", "8:1", "ext4"), ("/dev/sda3", "8:3", "xfs")],
                },
            ),
            (
                "a conventional Debian 13 VM: ext4 on LVM, /boot, the EFI partition, tmpfs /tmp",
                Layout {
                    mountinfo: Some(format!(
                        "21 1 254:0 / / rw,relatime shared:1 - ext4 /dev/mapper/vg-root rw\n{SYSTEM}\
                         26 21 8:2 / /boot rw - ext4 /dev/vda2 rw\n\
                         27 26 8:1 / /boot/efi rw - vfat /dev/vda1 rw\n\
                         28 21 0:30 / /tmp rw,nosuid,nodev shared:9 - tmpfs tmpfs rw\n\
                         29 25 0:31 / /run/user/1000 rw - tmpfs tmpfs rw\n"
                    )),
                    devs: &[("/", "254:0"), ("/tmp", "0:30"), ("/boot", "8:2")],
                    dirs: DIRS,
                    nodes: &[("/dev/mapper/vg-root", "254:0", "ext4")],
                },
            ),
            (
                "merged /usr: the compared /usr/local path passes no /bin or /lib link",
                Layout {
                    mountinfo: Some(format!("{ROOT_EXT4}{SYSTEM}")),
                    devs: &root,
                    dirs: &[
                        "/home",
                        "/usr",
                        "/usr/local",
                        "/etc",
                        "/var",
                        "/var/lib",
                        "/tmp",
                    ],
                    nodes: &sda1,
                },
            ),
            (
                "/tmp an ext4 file system of its own",
                Layout {
                    mountinfo: Some("21 1 8:1 / / rw - ext4 /dev/sda1 rw\n32 21 8:4 / /tmp rw - ext4 /dev/sda4 rw\n".into()),
                    devs: &[("/", "8:1"), ("/tmp", "8:4")],
                    dirs: DIRS,
                    nodes: &[("/dev/sda1", "8:1", "ext4"), ("/dev/sda4", "8:4", "ext4")],
                },
            ),
        ];
        for (what, l) in cases {
            assert_eq!(judge(&l), None, "{what}");
        }
    }

    /// Reviews P268, P269: everything outside the supported layout is
    /// refused, with the reason, and with "no installation changes made,
    /// sealing not performed". Fixture-tested here: real ext4 casefold,
    /// XFS, Btrfs, overlay and network file systems cannot be made in the
    /// test's sandbox, so their mount table lines and superblocks are
    /// fixtures.
    #[test]
    fn layout_rule_refuses_every_unsupported_layout() {
        let root = [("/", "8:1")];
        let sda1 = [("/dev/sda1", "8:1", "ext4")];
        let two = |extra: &'static str| -> String { format!("{ROOT_EXT4}{extra}") };
        let cases: Vec<(&str, Layout<'_>, &str)> = vec![
            (
                "P268-C1: a part of the control home bind-mounted at /var/lib",
                Layout {
                    mountinfo: Some(two(
                        "40 21 8:1 /home/update-desk/payload /var/lib rw - ext4 /dev/sda1 rw\n",
                    )),
                    devs: &[("/", "8:1"), ("/var/lib", "8:1")],
                    dirs: DIRS,
                    nodes: &sda1,
                },
                "is mounted more than once",
            ),
            (
                "a mount that shows only a part of its file system",
                Layout {
                    mountinfo: Some(two("40 21 8:2 /sub /var/lib rw - ext4 /dev/sda2 rw\n")),
                    devs: &[("/", "8:1"), ("/var/lib", "8:2")],
                    dirs: DIRS,
                    nodes: &[("/dev/sda1", "8:1", "ext4"), ("/dev/sda2", "8:2", "ext4")],
                },
                "the mount at /var/lib shows only a part (/sub) of its file system",
            ),
            (
                "P267: /home's file system attached again, whole, at /srv/homes",
                Layout {
                    mountinfo: Some(two(
                        "30 21 8:2 / /home rw - ext4 /dev/sda2 rw\n41 21 8:2 / /srv/homes rw - ext4 /dev/sda2 rw\n",
                    )),
                    devs: &[("/", "8:1"), ("/home", "8:2"), ("/srv/homes", "8:2")],
                    dirs: DIRS,
                    nodes: &[("/dev/sda1", "8:1", "ext4"), ("/dev/sda2", "8:2", "ext4")],
                },
                "the file system at /home (device 8:2) is mounted more than once",
            ),
            (
                "a file system mounted at the control home",
                Layout {
                    mountinfo: Some(two(
                        "42 21 8:5 / /home/update-desk rw - ext4 /dev/sda5 rw\n",
                    )),
                    devs: &root,
                    dirs: DIRS,
                    nodes: &sda1,
                },
                "a file system is mounted at /home/update-desk, at or below /home/update-desk",
            ),
            (
                "a file system mounted below Pi's home",
                Layout {
                    mountinfo: Some(two(
                        "42 21 8:5 / /home/update-desk-pi/data rw - ext4 /dev/sda5 rw\n",
                    )),
                    devs: &root,
                    dirs: DIRS,
                    nodes: &sda1,
                },
                "a file system is mounted at /home/update-desk-pi/data, at or below \
                 /home/update-desk-pi",
            ),
            (
                "a file system mounted on an installation directory",
                Layout {
                    mountinfo: Some(two(
                        "43 21 8:6 / /var/lib/update-desk rw - ext4 /dev/sda6 rw\n",
                    )),
                    devs: &root,
                    dirs: DIRS,
                    nodes: &sda1,
                },
                "a file system is mounted at /var/lib/update-desk, at or below /var/lib/update-desk",
            ),
            (
                "a file system mounted below /tmp",
                Layout {
                    mountinfo: Some(two("44 21 0:40 / /tmp/x rw - tmpfs tmpfs rw\n")),
                    devs: &root,
                    dirs: DIRS,
                    nodes: &sda1,
                },
                "a file system is mounted at /tmp/x, at or below /tmp",
            ),
            (
                "P268-C2: an ext4 file system with the casefold feature",
                Layout {
                    mountinfo: Some(ROOT_EXT4.into()),
                    devs: &root,
                    dirs: DIRS,
                    nodes: &[("/dev/sda1", "8:1", "ext4-casefold")],
                },
                "the ext4 file system at / has the casefold feature",
            ),
            (
                "an XFS file system with ASCII case-insensitive names",
                Layout {
                    mountinfo: Some("21 1 8:1 / / rw - xfs /dev/sda1 rw\n".into()),
                    devs: &root,
                    dirs: DIRS,
                    nodes: &[("/dev/sda1", "8:1", "xfs-ascii-ci")],
                },
                "the XFS file system at / has ASCII case-insensitive names",
            ),
            (
                "a Btrfs root",
                Layout {
                    mountinfo: Some("21 1 0:40 / / rw - btrfs /dev/sda1 rw\n".into()),
                    devs: &[("/", "0:40")],
                    dirs: DIRS,
                    nodes: &[],
                },
                "the btrfs file system at / is not ext4, XFS, or tmpfs at /tmp",
            ),
            (
                "a ZFS /home",
                Layout {
                    mountinfo: Some(two("30 21 0:41 / /home rw - zfs tank/home rw\n")),
                    devs: &[("/", "8:1"), ("/home", "0:41")],
                    dirs: DIRS,
                    nodes: &sda1,
                },
                "the zfs file system at /home is not ext4, XFS, or tmpfs at /tmp",
            ),
            (
                "an overlay root, as in a container",
                Layout {
                    mountinfo: Some("21 1 0:42 / / rw - overlay overlay rw,lowerdir=/l\n".into()),
                    devs: &[("/", "0:42")],
                    dirs: DIRS,
                    nodes: &[],
                },
                "the overlay file system at / is not ext4, XFS, or tmpfs at /tmp",
            ),
            (
                "homes on a network file system",
                Layout {
                    mountinfo: Some(two("30 21 0:43 / /home rw - nfs4 server:/home rw\n")),
                    devs: &[("/", "8:1"), ("/home", "0:43")],
                    dirs: DIRS,
                    nodes: &sda1,
                },
                "the nfs4 file system at /home is not ext4, XFS, or tmpfs at /tmp",
            ),
            (
                "a tmpfs root: tmpfs is for /tmp only",
                Layout {
                    mountinfo: Some("21 1 0:44 / / rw - tmpfs tmpfs rw\n".into()),
                    devs: &[("/", "0:44")],
                    dirs: DIRS,
                    nodes: &[],
                },
                "a tmpfs at /: tmpfs is supported for /tmp only",
            ),
            (
                "no mount table to read",
                Layout {
                    mountinfo: None,
                    devs: &root,
                    dirs: DIRS,
                    nodes: &sda1,
                },
                "cannot be read",
            ),
            (
                "an empty mount table",
                Layout {
                    mountinfo: Some(String::new()),
                    devs: &root,
                    dirs: DIRS,
                    nodes: &sda1,
                },
                "is empty",
            ),
            (
                "a mount table line that does not parse",
                Layout {
                    mountinfo: Some("21 1 8:1 / / rw ext4 /dev/sda1 rw\n".into()),
                    devs: &root,
                    dirs: DIRS,
                    nodes: &sda1,
                },
                "a line of the mount table does not parse",
            ),
            (
                "two file systems mounted at /home",
                Layout {
                    mountinfo: Some(two(
                        "30 21 8:2 / /home rw - ext4 /dev/sda2 rw\n31 30 8:3 / /home rw - ext4 /dev/sda3 rw\n",
                    )),
                    devs: &[("/", "8:1"), ("/home", "8:2")],
                    dirs: DIRS,
                    nodes: &[
                        ("/dev/sda1", "8:1", "ext4"),
                        ("/dev/sda2", "8:2", "ext4"),
                        ("/dev/sda3", "8:3", "ext4"),
                    ],
                },
                "two file systems are mounted at /home",
            ),
            (
                "a mount point not on the device the table names",
                Layout {
                    mountinfo: Some(two("30 21 8:2 / /home rw - ext4 /dev/sda2 rw\n")),
                    devs: &root,
                    dirs: DIRS,
                    nodes: &[("/dev/sda1", "8:1", "ext4"), ("/dev/sda2", "8:2", "ext4")],
                },
                "/home is not on device 8:2, as the mount table says",
            ),
            (
                "a source that is not a block device",
                Layout {
                    mountinfo: Some(ROOT_EXT4.into()),
                    devs: &root,
                    dirs: DIRS,
                    nodes: &[],
                },
                "/dev/sda1, the device of the file system at /, is not a block device",
            ),
            (
                "a source node of another device",
                Layout {
                    mountinfo: Some(ROOT_EXT4.into()),
                    devs: &root,
                    dirs: DIRS,
                    nodes: &[("/dev/sda1", "8:9", "ext4")],
                },
                "/dev/sda1 is not device 8:1, the file system at /",
            ),
            (
                "a device without an ext4 superblock",
                Layout {
                    mountinfo: Some(ROOT_EXT4.into()),
                    devs: &root,
                    dirs: DIRS,
                    nodes: &[("/dev/sda1", "8:1", "none")],
                },
                "/dev/sda1 holds no ext4 superblock",
            ),
            (
                "an ext4 file system naming no device node",
                Layout {
                    mountinfo: Some("21 1 8:1 / / rw - ext4 /dev/root rw\n".into()),
                    devs: &root,
                    dirs: DIRS,
                    nodes: &[],
                },
                "/dev/root, the device of the file system at /, is not a block device",
            ),
        ];
        for (what, l, why) in cases {
            let got = judge(&l).unwrap_or_else(|| panic!("{what}: accepted"));
            assert!(got.contains(why), "{what}: {got}");
            assert!(
                got.starts_with("unsupported layout: ")
                    && got.ends_with("; no installation changes made, sealing not performed"),
                "{what}: {got}"
            );
        }
    }

    #[test]
    fn command_names_the_script_and_wrapper() {
        assert_eq!(
            install_command("demo-web"),
            "sudo sh ./update-desk-install-demo-web.sh ./ud-root ./ud-xfer"
        );
    }

    #[test]
    fn the_helper_is_installed_beside_the_wrapper() {
        assert_eq!(
            std::path::Path::new(XFER_PATH).parent(),
            Some(std::path::Path::new(WRAPPER_DIR))
        );
        assert_eq!(EXECUTABLES.last().map(|e| e.0), Some(XFER_PATH));
        assert!(XFER_PATH.ends_with(XFER_NAME));
    }
}
