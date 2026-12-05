//! The accounts check (PLAN Task 28b Part 1; DESIGN 14.4 *As built (PLAN
//! Task 28b Part 1)*): whether the control account is sealed and every
//! other account the bundle names is separate from it, judged by root
//! from root's own files, and answered sealed to the capability probe's
//! `status` alone ([`ud_root_proto::PROBE_ITEM_ID`]).
//!
//! It only reads, and runs nothing. Root's view is the evidence: the
//! control account's own login could rewrite any answer it gave, through a
//! startup file or a function in one (review P226-C1), which is the very
//! thing this check looks for.
//!
//! **What it checks** (**designer's calls**), in order, stopping at the
//! first breach ([`Breach`]):
//! 1. the accounts file ([`ACCOUNTS_PATH`]), root's, mode 0600, under the
//!    wrapper's trusted directory, in its exact form;
//! 2. root's `/etc/passwd` (no NSS, as `file-read` reads it): each named
//!    account exactly once with a uid other than 0, and Pi's account and
//!    each per-user account with a uid other than the control account's;
//! 3. the control account's shell is [`CONTROL_SHELL`], and its home is a
//!    normalised absolute path other than `/` that no other line of
//!    `/etc/passwd` names;
//! 4. every directory from `/` down to the home and every entry of
//!    [`SEALED_HOME`]: looked at without following a link or triggering an
//!    automount, on no FUSE or network file system, of the kind the layout
//!    says, owned by root and writable by neither group nor others, and
//!    with no POSIX ACL naming a user or group; `.cache/update-desk` is
//!    the control account's own instead, mode 0700 or narrower, and is not
//!    looked into. The home, `.ssh` and `.cache` hold exactly the layout's
//!    entries. `authorized_keys` is a regular file with one link, at most
//!    [`MAX_AUTHORIZED_KEYS_BYTES`]; its SHA-256 is the answer, which the
//!    desk compares with the key it sealed.
//!
//! Groups are not judged (review P241-C1: root's files cannot tell which
//! groups a login holds). Nothing above is writable by any account but
//! root, whatever groups it has, so none is needed for the seal.

use std::fs::File;
use std::io::Read;
use std::os::fd::{AsFd, OwnedFd};

use ud_root_proto::accounts::{
    ACCOUNTS_PATH, AUTHORIZED_KEYS, Accounts, AccountsCheck, Breach, CACHE_DIR, CONTROL_SHELL,
    HELPER_CACHE, MAX_ACCOUNTS_BYTES, MAX_AUTHORIZED_KEYS_BYTES, SSH_DIR, sha256_hex,
};
use ud_root_proto::rootread::{extended_acl, unread_fs};
use ud_root_proto::{PathKind, Refusal};

use crate::checks::{self, Want};
use crate::rootread::{self as rr, Meta, Table};

/// Root's own account database, read whole, at most this much (as
/// `file-read` reads it).
const PASSWD: &str = "/etc/passwd";
const MAX_PASSWD: u64 = 8 << 20;
/// The most names a sealed directory is listed up to: more is a breach
/// already.
const MAX_NAMES: u64 = 16;
/// The deepest home walked.
const MAX_DEPTH: usize = 64;

type Found = (Breach, Option<String>);

fn at(b: Breach, path: &str) -> Found {
    (b, Some(path.to_owned()))
}

/// The check, as the probe's `status` answer carries it.
pub(crate) fn check() -> AccountsCheck {
    let mut accounts = None;
    let r = run(&mut accounts);
    let (sha, breach, detail) = match r {
        Ok(sha) => (Some(sha), None, None),
        Err((b, d)) => (None, Some(b), d),
    };
    let mut c = AccountsCheck {
        accounts,
        authorized_keys_sha256: sha,
        breach,
        detail,
    };
    if !c.valid() {
        // A detail outside its grammar is dropped, never sent.
        c.detail = None;
    }
    c
}

fn run(accounts: &mut Option<Accounts>) -> Result<String, Found> {
    let a = read_accounts()?;
    *accounts = Some(a.clone());
    let passwd = read_passwd()?;
    let lines = parse_passwd(&passwd);
    let entry = |name: &str| -> Result<&Line, Found> {
        let mut it = lines.iter().filter(|l| l.name == name);
        match (it.next(), it.next()) {
            (Some(l), None) if l.uid != 0 => Ok(l),
            _ => Err((Breach::AccountUnknown, Some(name.to_owned()))),
        }
    };
    // Every named account is a line of its own before any is judged.
    let unparsed = |name: &str| {
        passwd
            .lines()
            .any(|l| l.split(':').next() == Some(name) && !lines.iter().any(|p| p.raw == l))
    };
    for n in std::iter::once(&a.control)
        .chain(std::iter::once(&a.pi))
        .chain(a.users.iter())
    {
        if unparsed(n) {
            return Err((Breach::AccountUnknown, Some(n.clone())));
        }
    }
    let control = entry(&a.control)?;
    let pi = entry(&a.pi)?;
    for other in std::iter::once(&a.pi).chain(a.users.iter()) {
        if entry(other)?.uid == control.uid {
            return Err((Breach::SharedUid, Some(other.clone())));
        }
    }
    if control.shell != CONTROL_SHELL {
        return Err((Breach::ControlShell, None));
    }
    let home = control.home.as_str();
    if !home_ok(home)
        || lines
            .iter()
            .any(|l| l.name != control.name && same_home(&l.home, home))
        || same_home(&pi.home, home)
    {
        return Err((Breach::ControlHome, None));
    }
    sealed(home, control.uid)
}

fn read_accounts() -> Result<Accounts, Found> {
    let none = || (Breach::NoAccountsFile, None);
    checks::trusted(ACCOUNTS_PATH, Want::SecretFile, Refusal::InsecurePath).map_err(|_| none())?;
    let raw = checks::read_secret(ACCOUNTS_PATH, MAX_ACCOUNTS_BYTES, Refusal::InsecurePath)
        .map_err(|_| none())?;
    let text = String::from_utf8(raw).map_err(|_| none())?;
    Accounts::parse(&text).ok_or_else(none)
}

fn read_passwd() -> Result<String, Found> {
    let mut raw = Vec::new();
    File::open(PASSWD)
        .and_then(|f| f.take(MAX_PASSWD + 1).read_to_end(&mut raw))
        .map_err(|_| at(Breach::Io, PASSWD))?;
    if raw.len() as u64 > MAX_PASSWD {
        return Err(at(Breach::Io, PASSWD));
    }
    String::from_utf8(raw).map_err(|_| at(Breach::Io, PASSWD))
}

/// One `/etc/passwd` line that parses: seven fields, numeric ids.
struct Line<'a> {
    raw: &'a str,
    name: &'a str,
    uid: u32,
    home: String,
    shell: &'a str,
}

fn parse_passwd(text: &str) -> Vec<Line<'_>> {
    text.lines()
        .filter_map(|raw| match raw.split(':').collect::<Vec<_>>().as_slice() {
            [name, _, uid, gid, _, home, shell] => {
                gid.parse::<u32>().ok()?;
                Some(Line {
                    raw,
                    name,
                    uid: uid.parse().ok()?,
                    home: (*home).to_owned(),
                    shell,
                })
            }
            _ => None,
        })
        .collect()
}

/// A normalised absolute path other than `/`: `/`-separated components,
/// none empty, `.` or `..`.
fn home_ok(h: &str) -> bool {
    h.len() <= 4096
        && h.strip_prefix('/').is_some_and(|rest| {
            !rest.is_empty()
                && rest
                    .split('/')
                    .all(|c| !c.is_empty() && c != "." && c != ".." && !c.contains('\0'))
        })
}

/// Whether two `/etc/passwd` homes name one directory, read as the login
/// would: trailing slashes aside.
fn same_home(a: &str, b: &str) -> bool {
    let trim = |s: &str| s.trim_end_matches('/').to_owned();
    !a.is_empty() && trim(a) == trim(b)
}

/// The kind, owner and mode one entry must have.
#[derive(Clone, Copy)]
enum Want2 {
    /// A directory of root's, writable by neither group nor others.
    RootDir,
    /// A regular file of root's, likewise, with one link.
    RootFile,
    /// A directory of `uid`'s, mode 0700 or narrower.
    OwnDir(u32),
}

/// Judges the entry of metadata `m` at `path`, open readable at `fd`.
fn judge(m: &Meta, fd: &OwnedFd, path: &str, want: Want2) -> Result<(), Found> {
    let owner = rr::owner(m, path);
    let ok = match want {
        Want2::RootDir => m.kind == Some(PathKind::Directory) && owner == 0 && m.mode & 0o022 == 0,
        Want2::RootFile => {
            m.kind == Some(PathKind::File) && owner == 0 && m.mode & 0o022 == 0 && m.nlink == 1
        }
        Want2::OwnDir(uid) => {
            m.kind == Some(PathKind::Directory) && owner == uid && m.mode & 0o077 == 0
        }
    };
    if !ok {
        return Err(at(Breach::NotSealed, path));
    }
    match rr::acl_of(fd.as_fd(), path) {
        Ok(Some(acl)) if extended_acl(&acl) => Err(at(Breach::NotSealed, path)),
        Ok(_) => Ok(()),
        Err(_) => Err(at(Breach::NotSealed, path)),
    }
}

fn join(dir: &str, name: &str) -> String {
    if dir == "/" {
        format!("/{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// `name` in the directory `dir` (at `dir_path`): looked at, on a file
/// system the wrapper reads through, then opened readable (a directory as
/// `rootread` opens one: no automount fires) and judged.
fn step(
    table: &mut Table,
    dir: &OwnedFd,
    dir_path: &str,
    name: &str,
    want: Want2,
) -> Result<(OwnedFd, Meta), Found> {
    let path = join(dir_path, name);
    let seen = match rr::look(dir.as_fd(), name, &path) {
        Ok(Some(m)) => m,
        Ok(None) => return Err(at(Breach::NotSealed, &path)),
        Err(_) => return Err(at(Breach::Io, &path)),
    };
    if seen.automount {
        return Err(at(Breach::NotSealed, &path));
    }
    let fs = table
        .mount(seen.mnt, &path)
        .map_err(|_| at(Breach::NotSealed, &path))?;
    if unread_fs(&fs.fs_type) {
        return Err(at(Breach::NotSealed, &path));
    }
    let fd = match want {
        Want2::RootFile => {
            if seen.kind != Some(PathKind::File) {
                return Err(at(Breach::NotSealed, &path));
            }
            let fd = rr::open_file_at(dir.as_fd(), name).map_err(|_| at(Breach::Io, &path))?;
            let m = rr::meta_of(fd.as_fd()).map_err(|_| at(Breach::Io, &path))?;
            if !m.same_entry(&seen) {
                return Err(at(Breach::NotSealed, &path));
            }
            fd
        }
        Want2::RootDir | Want2::OwnDir(_) => {
            if seen.kind != Some(PathKind::Directory) {
                return Err(at(Breach::NotSealed, &path));
            }
            rr::open_dir_at(dir.as_fd(), name, &seen).map_err(|_| at(Breach::NotSealed, &path))?
        }
    };
    judge(&seen, &fd, &path, want)?;
    Ok((fd, seen))
}

/// The names in the directory `fd` must be exactly `names` (sorted).
fn holds(fd: &OwnedFd, path: &str, names: &[&str]) -> Result<(), Found> {
    let got =
        rr::list_dir(fd.as_fd(), path, MAX_NAMES).map_err(|_| at(Breach::Unexpected, path))?;
    if got.iter().map(String::as_str).eq(names.iter().copied()) {
        Ok(())
    } else {
        Err(at(Breach::Unexpected, path))
    }
}

/// The sealed home `home` of the control account (uid `control`): its
/// `authorized_keys`'s SHA-256.
fn sealed(home: &str, control: u32) -> Result<String, Found> {
    let mut table = Table::read().map_err(|_| (Breach::Io, None))?;
    let (root_path_fd, root_meta) = rr::open_root().map_err(|_| at(Breach::Io, "/"))?;
    // `/` itself, opened readable from its path descriptor.
    let mut cur =
        rr::open_dir_at(root_path_fd.as_fd(), ".", &root_meta).map_err(|_| at(Breach::Io, "/"))?;
    let fs = table
        .mount(root_meta.mnt, "/")
        .map_err(|_| at(Breach::NotSealed, "/"))?;
    if unread_fs(&fs.fs_type) {
        return Err(at(Breach::NotSealed, "/"));
    }
    judge(&root_meta, &cur, "/", Want2::RootDir)?;
    let parts: Vec<&str> = home.trim_start_matches('/').split('/').collect();
    if parts.len() > MAX_DEPTH {
        return Err((Breach::ControlHome, None));
    }
    let mut path = "/".to_owned();
    for p in parts {
        let (fd, _) = step(&mut table, &cur, &path, p, Want2::RootDir)?;
        path = join(&path, p);
        cur = fd;
    }
    holds(&cur, &path, &[CACHE_DIR, SSH_DIR])?;
    let (ssh, _) = step(&mut table, &cur, &path, SSH_DIR, Want2::RootDir)?;
    let ssh_path = join(&path, SSH_DIR);
    holds(&ssh, &ssh_path, &[AUTHORIZED_KEYS])?;
    let (keys, keys_meta) = step(
        &mut table,
        &ssh,
        &ssh_path,
        AUTHORIZED_KEYS,
        Want2::RootFile,
    )?;
    let keys_path = join(&ssh_path, AUTHORIZED_KEYS);
    if keys_meta.size > MAX_AUTHORIZED_KEYS_BYTES {
        return Err(at(Breach::NotSealed, &keys_path));
    }
    let mut raw = Vec::new();
    File::from(keys)
        .take(MAX_AUTHORIZED_KEYS_BYTES + 1)
        .read_to_end(&mut raw)
        .map_err(|_| at(Breach::Io, &keys_path))?;
    if raw.len() as u64 > MAX_AUTHORIZED_KEYS_BYTES {
        return Err(at(Breach::NotSealed, &keys_path));
    }
    let (cache, _) = step(&mut table, &cur, &path, CACHE_DIR, Want2::RootDir)?;
    let cache_path = join(&path, CACHE_DIR);
    holds(&cache, &cache_path, &[HELPER_CACHE])?;
    step(
        &mut table,
        &cache,
        &cache_path,
        HELPER_CACHE,
        Want2::OwnDir(control),
    )?;
    Ok(sha256_hex(&raw))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn homes_must_be_normalised_and_not_root() {
        for ok in ["/home/update-desk", "/var/lib/ud"] {
            assert!(home_ok(ok), "{ok}");
        }
        for bad in [
            "",
            "/",
            "home/x",
            "/home//x",
            "/home/./x",
            "/home/../x",
            "/home/x/",
        ] {
            assert!(!home_ok(bad), "{bad}");
        }
        assert!(same_home("/home/x/", "/home/x"));
        assert!(!same_home("", "/home/x"));
        assert!(!same_home("/home/xy", "/home/x"));
    }

    #[test]
    fn passwd_lines_parse_with_seven_fields_and_numeric_ids() {
        let text = "root:x:0:0:root:/root:/bin/sh\n\
                    update-desk:x:990:990::/home/update-desk:/bin/sh\n\
                    broken:x:991\n\
                    bad:x:a:1::/h:/bin/sh\n";
        let v = parse_passwd(text);
        assert_eq!(
            v.iter().map(|l| (l.name, l.uid)).collect::<Vec<_>>(),
            [("root", 0), ("update-desk", 990)]
        );
        assert_eq!(v[1].home, "/home/update-desk");
        assert_eq!(v[1].shell, "/bin/sh");
    }
}
