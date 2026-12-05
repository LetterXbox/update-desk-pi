//! The root read of a user-level item's paths (PLAN Task 28 Part B2d,
//! owner decisions 49 and 50; DESIGN 14.4's `path-read` row), shared by
//! the wrapper and the desk so the two cannot drift: the record each entry
//! is compared by, the digest of a path's entries, the answer, its bounds,
//! and the file systems the read never reads through. Which paths rest on
//! the account's own evidence is not this module's: since owner decision
//! 50 it is the owner's host setting, frozen in the click snapshot, never a
//! guess from the host's mounts.
//!
//! **The compared record** (**designer's call**): per entry, its path
//! relative to the named path, its type, its permission bits (`0o7777`),
//! its owner and group, and for a regular file its size and the SHA-256 of
//! its bytes, for a symbolic link its target text. The modification time
//! is left out (a restore built by the account helper sets it, but it is
//! no part of what the item is, and any benign touch would fail the
//! comparison), and so are extended attributes (a user-level backup keeps
//! only `user.*` and the POSIX ACLs, and leaves `security.*` out). A
//! path's record is one SHA-256 over [`TREE_LABEL`] and every entry in the
//! order of their relative paths ([`PathDigest::of`]), so an answer stays
//! small whatever the tree holds: the desk computes the same digest from
//! its own kept manifest and compares the two, with the entry count and the
//! file bytes beside them.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::PathKind;
use crate::grammar::{backup_path_ok, sha256_ok};
use crate::paths::{path_refusal, within};

/// The read's bounds (**designer's calls**): the entries of all its paths
/// together, the bytes of all their files, one file's bytes, and its time
/// from the step's start. The first three are the kept copy's own
/// (`ud_xfer::proto`), so whatever a user-level backup can keep, the read
/// can confirm; the time is below the unit's own deadline
/// ([`crate::RUNTIME_MAX_SECS`]). Breaking any refuses the whole read
/// (`read_limit`): no partial record is ever returned.
pub const MAX_READ_ENTRIES: u64 = 100_000;
pub const MAX_READ_BYTES: u64 = 2 << 30;
pub const MAX_READ_FILE_BYTES: u64 = 2 << 30;
pub const MAX_READ_SECS: u64 = 600;

/// The digest's domain label: a path's record is never another digest's.
pub const TREE_LABEL: &[u8] = b"ud-root-tree/1\0";

/// One entry as it is compared (see the module).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TreeEntry<'a> {
    /// Relative to the named path: empty for the path itself.
    pub rel: &'a str,
    pub kind: PathKind,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    /// A regular file's size and SHA-256 (lower-case hex).
    pub size: Option<u64>,
    pub sha256: Option<&'a str>,
    /// A symbolic link's target.
    pub target: Option<&'a str>,
}

fn put_bytes(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_be_bytes());
    h.update(b);
}

/// One named path as the read found it: what it is (none: absent), how
/// many entries it holds (itself included), the bytes of its files, and
/// the SHA-256 of its entries' records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathDigest {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<PathKind>,
    pub entries: u64,
    pub size: u64,
    pub sha256: String,
}

impl PathDigest {
    /// The record of `path` holding `entries` (none: absent), in any
    /// order: they are taken in the order of their relative paths, each
    /// field of [`TreeEntry`] length-prefixed, so no two different sets of
    /// entries share a digest.
    pub fn of(path: &str, entries: &[TreeEntry<'_>]) -> PathDigest {
        let mut sorted: Vec<&TreeEntry<'_>> = entries.iter().collect();
        sorted.sort_by(|a, b| a.rel.cmp(b.rel));
        let mut h = Sha256::new();
        h.update(TREE_LABEL);
        let mut size = 0u64;
        for e in &sorted {
            put_bytes(&mut h, e.rel.as_bytes());
            h.update([match e.kind {
                PathKind::File => b'f',
                PathKind::Directory => b'd',
                PathKind::Symlink => b'l',
            }]);
            h.update(e.mode.to_be_bytes());
            h.update(e.uid.to_be_bytes());
            h.update(e.gid.to_be_bytes());
            match e.kind {
                PathKind::File => {
                    let s = e.size.unwrap_or(0);
                    size = size.saturating_add(s);
                    h.update(s.to_be_bytes());
                    put_bytes(&mut h, e.sha256.unwrap_or_default().as_bytes());
                }
                PathKind::Symlink => put_bytes(&mut h, e.target.unwrap_or_default().as_bytes()),
                PathKind::Directory => {}
            }
        }
        PathDigest {
            path: path.to_owned(),
            kind: sorted.iter().find(|e| e.rel.is_empty()).map(|e| e.kind),
            entries: sorted.len() as u64,
            size,
            sha256: crate::message::hex_encode(&h.finalize()),
        }
    }

    /// As the wrapper writes it: a path in the backup grammar and not
    /// refused; absent exactly when it has no entry and no bytes.
    pub fn valid(&self) -> bool {
        backup_path_ok(&self.path)
            && path_refusal(&self.path).is_none()
            && sha256_ok(&self.sha256)
            && self.entries <= MAX_READ_ENTRIES
            && self.size <= MAX_READ_BYTES
            && match self.kind {
                None => self.entries == 0 && self.size == 0,
                Some(PathKind::Directory) => self.entries >= 1,
                Some(_) => self.entries == 1,
            }
    }
}

/// Network file systems (**designer's call**): a read through one may
/// wait on another machine.
pub const NETWORK_FS: [&str; 15] = [
    "nfs",
    "nfs4",
    "cifs",
    "smb3",
    "smbfs",
    "9p",
    "ceph",
    "glusterfs",
    "afs",
    "ncpfs",
    "coda",
    "lustre",
    "gpfs",
    "virtiofs",
    "davfs",
];

/// The FUSE family (review P233-C3): `fuse`, `fuseblk` and either with a
/// subtype (`fuse.<x>`, `fuseblk.<x>`), whose daemon answers every read.
/// The one test the read's refusal uses.
pub fn fuse_fs(t: &str) -> bool {
    t == "fuse" || t == "fuseblk" || t.starts_with("fuse.") || t.starts_with("fuseblk.")
}

/// A file system the wrapper never reads through (`path-read` refuses an
/// entry on one, `file_system_unsupported`): FUSE, whose daemon (perhaps
/// the account's own) would answer, and the network ones.
pub fn unread_fs(t: &str) -> bool {
    fuse_fs(t) || NETWORK_FS.contains(&t)
}

// --- `file-read` (PLAN Task 28 Part B2d, second slice) ---

/// The most bytes `file-read` returns (**designer's call**): a `file`
/// read's whole file, a `dist-info` read's header block. It is the
/// account's own `file_version` cap (`ud_adapters::checker::FILE_VERSION_CAP`),
/// so whatever the account's reader can read, root can confirm; a larger
/// file, or a header block that does not end within it, is `read_limit`.
/// In lower-case hex the answer stays within the outcome's bound
/// ([`crate::reply::MAX_OUTCOME_BYTES`]).
pub const MAX_FILE_READ_BYTES: u64 = 64 * 1024;

/// The most names one directory of a venv may hold for a `dist-info`
/// read: the account's own listing cap (`ud_adapters::checker`'s
/// `VENV_ENTRIES`), beyond which its read is not complete either.
pub const MAX_VENV_NAMES: u64 = 20_000;

/// The file a user-level item's version reader reads, as `file-read`
/// names it (PLAN Task 28 Part B2d, second slice; DESIGN 14.4's
/// `file-read` row). Each form names the item's account and its install
/// root first (review P238): the wrapper reads only what that account,
/// as root's own account database knows it, could read itself at that
/// moment ([`Identity`], [`may`]): the install root and the file owned by
/// the account, and every directory on the way searchable by it, the file
/// readable, by mode bits and POSIX ACLs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileRead {
    /// `file-read file <account> <install-root> <path>`: a `file_version`
    /// reader's file, its enrolled root joined with its path.
    File {
        account: String,
        owner: String,
        path: String,
    },
    /// `file-read dist-info <account> <install-root> <venv> <package>`: a
    /// `pip_metadata` reader's `METADATA`, found beneath the venv as the
    /// account's reader finds it (exactly one `.dist-info` directory of the
    /// package in one of `lib/python3*/site-packages`), its header block.
    ///
    /// `held` (review P246-C4): for an assistant card, `file-read
    /// dist-info-held <account> <install-root> <venv> <package>
    /// [<pattern>…]`, the owner's denylist patterns for the host
    /// ([`held_patterns`]). The wrapper then holds every path its
    /// derivation lists, looks at or opens to the built-in patterns and
    /// these, as the account's read was held, the package's `dist-info`
    /// component to these only
    /// ([`crate::denylist::Denylist::denies_for_dist_info`]); a denied one
    /// is `read_path_denied`, before it is opened. `None`: an owner's card,
    /// whose reads no denylist holds.
    DistInfo {
        account: String,
        owner: String,
        venv: String,
        package: String,
        held: Option<Vec<String>>,
    },
}

/// The most owner patterns a held `dist-info` read carries: a message's
/// arguments ([`crate::message::MAX_ARGS`]) less the form's five.
pub const MAX_HELD_PATTERNS: usize = crate::message::MAX_ARGS - 5;

/// A pattern a held `dist-info` read may carry: in its canonical form
/// ([`crate::denylist::canonical_pattern`]), and an argument a message can
/// carry (at most [`crate::message::MAX_ARG_BYTES`], no control character).
fn held_pattern_ok(p: &str) -> bool {
    p.len() <= crate::message::MAX_ARG_BYTES
        && !p.chars().any(char::is_control)
        && crate::denylist::canonical_pattern(p).as_deref() == Some(p)
}

/// The owner's denylist patterns for a host as a held `dist-info` read
/// carries them (review P246-C4): canonical, sorted and each once, so the
/// desk and its signer derive the same read. Patterns that do not parse
/// hold the read to the built-in ones alone, as the account's read is held
/// (`ud_adapters::checker::reader_policy`). `None` when they cannot be
/// carried: more than [`MAX_HELD_PATTERNS`], or one too long or with a
/// control character; root then confirms nothing, and the desk says why.
pub fn held_patterns(owner: &[String]) -> Option<Vec<String>> {
    let Some(mut v) = owner
        .iter()
        .map(|p| crate::denylist::canonical_pattern(p))
        .collect::<Option<Vec<String>>>()
    else {
        return Some(Vec::new());
    };
    v.sort();
    v.dedup();
    (v.len() <= MAX_HELD_PATTERNS && v.iter().all(|p| held_pattern_ok(p))).then_some(v)
}

/// A path `file-read` may name: in the backup grammar and not refused (so
/// never the request key, `/etc/shadow`, a `.ssh` component, `/proc` or
/// the other protected trees).
fn read_path_ok(p: &str) -> bool {
    backup_path_ok(p) && path_refusal(p).is_none()
}

/// A Python project name as a card's `pip_metadata` takes it
/// (`ud_core::templates::pip_package`): 1 to 100 of `[A-Za-z0-9._-]`,
/// starting and ending alphanumeric.
pub fn pip_name_ok(v: &str) -> bool {
    let b = v.as_bytes();
    !b.is_empty()
        && b.len() <= 100
        && b[0].is_ascii_alphanumeric()
        && b[b.len() - 1].is_ascii_alphanumeric()
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(c))
}

/// An account name as an enrolment takes it (`ud_core::hosts::validate_user`):
/// 1 to 32 of `[a-z0-9_.-]`, starting with a lower-case letter or `_`.
pub fn account_name_ok(u: &str) -> bool {
    let b = u.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && (b[0].is_ascii_lowercase() || b[0] == b'_')
        && b[1..]
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"_.-".contains(c))
}

impl FileRead {
    /// From a message's arguments; `None` outside the grammar.
    pub fn parse(args: &[String]) -> Option<FileRead> {
        let r = match args {
            [form, account, owner, path] if form == "file" => FileRead::File {
                account: account.clone(),
                owner: owner.clone(),
                path: path.clone(),
            },
            [form, account, owner, venv, package] if form == "dist-info" => FileRead::DistInfo {
                account: account.clone(),
                owner: owner.clone(),
                venv: venv.clone(),
                package: package.clone(),
                held: None,
            },
            [form, account, owner, venv, package, patterns @ ..] if form == "dist-info-held" => {
                FileRead::DistInfo {
                    account: account.clone(),
                    owner: owner.clone(),
                    venv: venv.clone(),
                    package: package.clone(),
                    held: Some(patterns.to_vec()),
                }
            }
            _ => return None,
        };
        r.valid().then_some(r)
    }

    /// Its arguments, as a message carries them.
    pub fn args(&self) -> Vec<String> {
        match self {
            FileRead::File {
                account,
                owner,
                path,
            } => vec!["file".into(), account.clone(), owner.clone(), path.clone()],
            FileRead::DistInfo {
                account,
                owner,
                venv,
                package,
                held,
            } => {
                let form = if held.is_some() {
                    "dist-info-held"
                } else {
                    "dist-info"
                };
                let mut v = vec![
                    form.into(),
                    account.clone(),
                    owner.clone(),
                    venv.clone(),
                    package.clone(),
                ];
                v.extend(held.iter().flatten().cloned());
                v
            }
        }
    }

    /// The account an account name, every path named readable by the
    /// grammar, and the package a project name.
    pub fn valid(&self) -> bool {
        account_name_ok(self.account())
            && match self {
                FileRead::File { owner, path, .. } => read_path_ok(owner) && read_path_ok(path),
                FileRead::DistInfo {
                    owner,
                    venv,
                    package,
                    held,
                    ..
                } => {
                    read_path_ok(owner)
                        && read_path_ok(venv)
                        && pip_name_ok(package)
                        && held.as_ref().is_none_or(|h| {
                            h.len() <= MAX_HELD_PATTERNS
                                && h.iter().all(|p| held_pattern_ok(p))
                                && h.windows(2).all(|w| w[0] < w[1])
                        })
                }
            }
    }

    /// The account the read is made for.
    pub fn account(&self) -> &str {
        match self {
            FileRead::File { account, .. } | FileRead::DistInfo { account, .. } => account,
        }
    }

    /// The path the answer names: the file, or the venv.
    pub fn named(&self) -> &str {
        match self {
            FileRead::File { path, .. } => path,
            FileRead::DistInfo { venv, .. } => venv,
        }
    }
}

// --- whose read it is (review P238) ---

/// The item's account as root's own account database knows it at the
/// read (review P238-C1): its uid (never 0), from root's `/etc/passwd`,
/// never from the host's directory services (the static wrapper links no
/// NSS), never from the account's answers, and never from the owner of a
/// directory, which anyone who can write that directory's parent can
/// replace. No group (review P241-C1): which groups the account's login
/// holds cannot be told from root's files (NSS `initgroups`, `pam_group`
/// and directory services add and omit them), so [`may`] decides without
/// any, its primary group included.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub uid: u32,
}

/// `account`'s identity from root's `passwd` file: `None` when it names
/// the account not exactly once, its line does not parse, or its uid is 0.
pub fn identity(passwd: &str, account: &str) -> Option<Identity> {
    let mut found = None;
    for line in passwd.lines() {
        let f: Vec<&str> = line.split(':').collect();
        if f.first() != Some(&account) {
            continue;
        }
        if found.is_some() {
            return None;
        }
        let uid = match f.as_slice() {
            [_, _, uid, gid, _, _, _] => {
                gid.parse::<u32>().ok()?;
                uid.parse::<u32>().ok()?
            }
            _ => return None,
        };
        found = Some(uid);
    }
    let uid = found?;
    (uid != 0).then_some(Identity { uid })
}

/// `MAY_READ`, `MAY_EXEC` as the kernel's permission checks take them.
pub const MAY_READ: u32 = 4;
pub const MAY_EXEC: u32 = 1;

/// One entry of a POSIX access ACL (`system.posix_acl_access`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AclEntry {
    pub tag: u16,
    pub perm: u16,
    pub id: u32,
}

const ACL_USER_OBJ: u16 = 0x01;
const ACL_USER: u16 = 0x02;
const ACL_GROUP_OBJ: u16 = 0x04;
const ACL_GROUP: u16 = 0x08;
const ACL_MASK: u16 = 0x10;
const ACL_OTHER: u16 = 0x20;
/// `POSIX_ACL_XATTR_VERSION`.
const ACL_VERSION: u32 = 2;
/// The most entries an ACL the wrapper judges may hold.
pub const MAX_ACL_ENTRIES: usize = 4096;

/// Whether an access ACL names a user or a group beyond the mode's three
/// classes (PLAN Task 28b Part 1: the sealed control account's files may
/// carry no such grant).
pub fn extended_acl(acl: &[AclEntry]) -> bool {
    acl.iter().any(|e| matches!(e.tag, ACL_USER | ACL_GROUP))
}

/// A `system.posix_acl_access` value (`include/uapi/linux/posix_acl_xattr.h`:
/// a little-endian version 2, then entries of tag, permission and id),
/// accepted only in the form the kernel stores (`posix_acl_valid`): one
/// `USER_OBJ` first, named users by rising id, one `GROUP_OBJ`, named
/// groups by rising id, at most one `MASK` and one whenever there is a
/// named entry, one
/// `OTHER` last, each permission within `rwx`. `None` for anything else,
/// which the wrapper refuses rather than reads as the mode bits.
pub fn parse_acl(raw: &[u8]) -> Option<Vec<AclEntry>> {
    let (head, body) = raw.split_at_checked(4)?;
    if u32::from_le_bytes(head.try_into().ok()?) != ACL_VERSION || !body.len().is_multiple_of(8) {
        return None;
    }
    let v: Vec<AclEntry> = body
        .chunks(8)
        .map(|c| AclEntry {
            tag: u16::from_le_bytes([c[0], c[1]]),
            perm: u16::from_le_bytes([c[2], c[3]]),
            id: u32::from_le_bytes([c[4], c[5], c[6], c[7]]),
        })
        .collect();
    if v.len() > MAX_ACL_ENTRIES || v.iter().any(|e| e.perm & !7 != 0) {
        return None;
    }
    // The order the kernel keeps: ranks never fall; only named entries
    // repeat a rank, by rising id; `USER_OBJ`, `GROUP_OBJ` and `OTHER`
    // exactly once, `MASK` at most once and always when a named entry is
    // there.
    let rank = |t: u16| match t {
        ACL_USER_OBJ => Some(1u8),
        ACL_USER => Some(2),
        ACL_GROUP_OBJ => Some(3),
        ACL_GROUP => Some(4),
        ACL_MASK => Some(5),
        ACL_OTHER => Some(6),
        _ => None,
    };
    let mut count = [0usize; 7];
    let mut prev: Option<&AclEntry> = None;
    for e in &v {
        let r = rank(e.tag)?;
        if let Some(p) = prev {
            let pr = rank(p.tag)?;
            let named = matches!(e.tag, ACL_USER | ACL_GROUP);
            if r < pr || (r == pr && !(named && p.id < e.id)) {
                return None;
            }
        }
        count[usize::from(r)] += 1;
        prev = Some(e);
    }
    let named = count[2] + count[4] > 0;
    (count[1] == 1 && count[3] == 1 && count[6] == 1 && count[5] <= 1 && (!named || count[5] == 1))
        .then_some(v)
}

/// Whether the account `who` may `want` (a mask of [`MAY_READ`] and
/// [`MAY_EXEC`]) an entry of owner `uid`, group `gid`, permission bits
/// `mode` and access ACL `acl` (none: no ACL), for a process with the
/// account's uid, **any** set of groups at all (the empty set included,
/// its primary group not assumed: review P241-C1) and no capability:
/// `true` only when the kernel's `acl_permission_check` and
/// `posix_acl_permission` allow it for every such set. `gid` is never
/// consulted: whether the account holds it is not known.
/// - the owner (the uid is known): the owner bits, whatever the ACL says,
///   as the kernel judges an owner (`ACL_USER_OBJ` is the owner bits);
/// - an ACL, when the group bits are not all clear (they are its mask): a
///   named user entry for the account decides, masked (the kernel reaches
///   it before any group entry); otherwise every group-class entry
///   (`ACL_GROUP_OBJ` and each `ACL_GROUP`) must grant after the mask, and
///   `ACL_OTHER` must grant: whichever of them the account's groups
///   match, or none, the kernel then grants;
/// - otherwise: the group bits and the other bits must both grant, since
///   the account may or may not hold the owning group.
pub fn may(
    who: &Identity,
    uid: u32,
    gid: u32,
    mode: u32,
    acl: Option<&[AclEntry]>,
    want: u32,
) -> bool {
    let _ = gid;
    let want = want & 7;
    let grants = |bits: u32| want & !bits == 0;
    if uid == who.uid {
        return grants((mode >> 6) & 7);
    }
    if let Some(acl) = acl
        && mode & 0o070 != 0
    {
        let mask = acl
            .iter()
            .find(|e| e.tag == ACL_MASK)
            .map(|e| u32::from(e.perm));
        let masked = |perm: u16| grants(u32::from(perm) & mask.unwrap_or(7));
        if let Some(u) = acl.iter().find(|e| e.tag == ACL_USER && e.id == who.uid) {
            return masked(u.perm);
        }
        let every_group = acl
            .iter()
            .filter(|e| matches!(e.tag, ACL_GROUP_OBJ | ACL_GROUP))
            .all(|e| masked(e.perm));
        let other = acl
            .iter()
            .find(|e| e.tag == ACL_OTHER)
            .is_some_and(|e| grants(u32::from(e.perm)));
        return every_group && other;
    }
    grants((mode >> 3) & 7) && grants(mode & 7)
}

/// What `file-read` found (`Outcome::file`): the path it was asked for
/// ([`FileRead::named`]), and the bytes root read there, lower-case hex
/// (a `file` read: the whole file; a `dist-info` read: the header block of
/// the one `METADATA` found, [`metadata_header`]), or none: there is no
/// such file (a component, or for `dist-info` the venv's `lib`, a
/// `site-packages`, a matching `.dist-info` directory or its `METADATA`,
/// absent). The desk parses the bytes, with the card's parser, exactly as
/// it parses its own reader's (**designer's call**: the wrapper runs no
/// parser).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileContent {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hex: Option<String>,
}

impl FileContent {
    /// As the wrapper writes it: a readable path; at most
    /// [`MAX_FILE_READ_BYTES`] bytes, in lower-case hex.
    pub fn valid(&self) -> bool {
        read_path_ok(&self.path)
            && self.hex.as_deref().is_none_or(|h| {
                h.len() as u64 <= 2 * MAX_FILE_READ_BYTES
                    && h.len().is_multiple_of(2)
                    && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            })
    }

    /// The bytes read; `None`: absent (or not hex, which [`Self::valid`]
    /// refuses).
    pub fn bytes(&self) -> Option<Vec<u8>> {
        crate::message::hex_decode(self.hex.as_deref()?)
    }
}

/// The header block of a `METADATA` file (PLAN Task 28 Part B2d, second
/// slice): its bytes before the first empty line, the lines split as
/// `str::lines` splits them (at `\n`, a `\r` before it dropped), or all of
/// them when there is none. A `Version:` header is read from this block
/// alone (`ud_adapters::checker::metadata_version`), so the desk's parse
/// of the block gives what its parse of the whole file gives. `None`:
/// `bytes` holds no empty line and is not the whole file (`whole` false),
/// so the block may go on past it.
pub fn metadata_header(bytes: &[u8], whole: bool) -> Option<&[u8]> {
    let mut start = 0;
    while let Some(n) = bytes[start..].iter().position(|b| *b == b'\n') {
        let line = &bytes[start..start + n];
        if line.is_empty() || line == b"\r" {
            return Some(&bytes[..start]);
        }
        start += n + 1;
    }
    whole.then_some(bytes)
}

/// Whether a `.dist-info` directory name is `package`'s: `<name>-<version>`
/// where the name, PEP 503-normalised, equals the package's (wheel names
/// write `-` as `_`), and the version starts with a digit. Shared by the
/// account's `pip_metadata` reader and the wrapper's `dist-info` read, so
/// the two find the same directory.
pub fn dist_info_matches(dir: &str, package: &str) -> bool {
    let Some(stem) = dir.strip_suffix(".dist-info") else {
        return false;
    };
    let want = pep503(package);
    stem.match_indices('-').any(|(i, _)| {
        let (name, version) = (&stem[..i], &stem[i + 1..]);
        version.starts_with(|c: char| c.is_ascii_digit()) && pep503(name) == want
    })
}

/// A project name PEP 503-normalised: lower case, each run of `-`, `_`
/// and `.` one `-`.
pub fn pep503(n: &str) -> String {
    let mut out = String::new();
    let mut sep = false;
    for ch in n.chars() {
        if matches!(ch, '-' | '_' | '.') {
            sep = true;
        } else {
            if sep && !out.is_empty() {
                out.push('-');
            }
            sep = false;
            out.push(ch.to_ascii_lowercase());
        }
    }
    out
}

/// The arguments of `path-read`: 1 to
/// [`crate::verb::MAX_LIST`] paths, each in the backup grammar and not
/// refused, sorted, none within another.
pub fn read_paths_ok(paths: &[String]) -> bool {
    !paths.is_empty()
        && paths.len() <= crate::verb::MAX_LIST
        && paths
            .iter()
            .all(|p| backup_path_ok(p) && path_refusal(p).is_none())
        && paths.windows(2).all(|w| w[0] < w[1])
        && !paths
            .iter()
            .any(|a| paths.iter().any(|b| a != b && within(b, a)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file<'a>(rel: &'a str, sha: &'a str, size: u64) -> TreeEntry<'a> {
        TreeEntry {
            rel,
            kind: PathKind::File,
            mode: 0o644,
            uid: 1000,
            gid: 1000,
            size: Some(size),
            sha256: Some(sha),
            target: None,
        }
    }

    fn dir(rel: &str) -> TreeEntry<'_> {
        TreeEntry {
            rel,
            kind: PathKind::Directory,
            mode: 0o755,
            uid: 1000,
            gid: 1000,
            size: None,
            sha256: None,
            target: None,
        }
    }

    /// Every compared field changes the digest, the order the entries come
    /// in does not, and an absent path has a record of its own.
    #[test]
    fn the_digest_covers_each_compared_field_and_no_order() {
        let a = "aa".repeat(32);
        let b = "bb".repeat(32);
        let base = vec![dir(""), file("x", &a, 3), dir("d"), file("d/y", &b, 4)];
        let d = PathDigest::of("/srv/app", &base);
        assert_eq!(
            (d.kind, d.entries, d.size),
            (Some(PathKind::Directory), 4, 7)
        );
        assert!(d.valid());
        let mut rev = base.clone();
        rev.reverse();
        assert_eq!(PathDigest::of("/srv/app", &rev), d);
        let mut changes: Vec<Vec<TreeEntry<'_>>> = Vec::new();
        for i in 0..6 {
            let mut v = base.clone();
            match i {
                0 => v[1].mode = 0o600,
                1 => v[1].uid = 0,
                2 => v[1].gid = 0,
                3 => v[1].sha256 = Some(&b),
                4 => v[1].size = Some(9),
                _ => v[1].rel = "z",
            }
            changes.push(v);
        }
        let mut link = base.clone();
        link[1] = TreeEntry {
            kind: PathKind::Symlink,
            size: None,
            sha256: None,
            target: Some("x"),
            ..base[1]
        };
        changes.push(link.clone());
        let mut other_target = link.clone();
        other_target[1].target = Some("y");
        changes.push(other_target);
        changes.push(base[..3].to_vec());
        for c in &changes {
            assert_ne!(PathDigest::of("/srv/app", c).sha256, d.sha256, "{c:?}");
        }
        let absent = PathDigest::of("/srv/app", &[]);
        assert_eq!((absent.kind, absent.entries, absent.size), (None, 0, 0));
        assert!(absent.valid());
        assert_ne!(absent.sha256, d.sha256);
        // A name and its neighbour's bytes cannot be shifted between
        // fields.
        let one = PathDigest::of("/srv/app", &[dir(""), dir("ab")]);
        let two = PathDigest::of("/srv/app", &[dir(""), dir("a"), dir("b")]);
        assert_ne!(one.sha256, two.sha256);
    }

    /// The file systems the read never reads through: the network ones and
    /// the whole FUSE family, block subtypes included (review P233-C3), not
    /// the FUSE control file system.
    #[test]
    fn the_read_never_reads_through_fuse_or_network_file_systems() {
        for t in [
            "nfs",
            "nfs4",
            "cifs",
            "fuse",
            "fuseblk",
            "fuse.sshfs",
            "fuseblk.ntfs",
            "fuseblk.exfat",
        ] {
            assert!(unread_fs(t), "{t}");
        }
        for t in ["ext4", "tmpfs", "btrfs", "fusectl", "fusefoo", "autofs"] {
            assert!(!unread_fs(t), "{t}");
        }
    }

    /// PLAN Task 28 Part B2d, second slice: a `METADATA` file's header
    /// block is what `str::lines` reads before its first empty line; a
    /// part of a file that ends before any empty line is not a block.
    #[test]
    fn a_metadata_header_ends_at_the_first_empty_line_as_lines_reads_it() {
        let h = |b: &[u8], whole: bool| metadata_header(b, whole).map(<[u8]>::to_vec);
        assert_eq!(
            h(b"Name: x\nVersion: 1\n\nVersion: 9\n", false).unwrap(),
            b"Name: x\nVersion: 1\n"
        );
        assert_eq!(
            h(b"Name: x\r\nVersion: 1\r\n\r\nbody", false).unwrap(),
            b"Name: x\r\nVersion: 1\r\n"
        );
        assert_eq!(h(b"\nVersion: 1\n", false).unwrap(), b"");
        // A blank line of spaces is a continuation, not the end.
        assert_eq!(h(b"A: 1\n \nB: 2\n", false), None);
        assert_eq!(h(b"A: 1\n \nB: 2\n", true).unwrap(), b"A: 1\n \nB: 2\n");
        // A bare `\r` at the very end is no line ending.
        assert_eq!(h(b"A: 1\n\r", true).unwrap(), b"A: 1\n\r");
        assert_eq!(h(b"A: 1\n\r", false), None);
    }

    /// Review P238-C1, P241-C1: the account's identity is root's own
    /// `passwd` line for its name: exactly one, a uid other than 0; no
    /// group is taken from anywhere.
    #[test]
    fn the_accounts_identity_is_roots_passwd_line_for_its_name() {
        let passwd = "root:x:0:0:root:/root:/bin/sh\n\
                      demo:x:1000:1000::/home/demo:/bin/sh\n\
                      other:x:1001:1001::/home/other:/bin/sh\n";
        assert_eq!(identity(passwd, "demo"), Some(Identity { uid: 1000 }));
        assert_eq!(identity(passwd, "root"), None, "uid 0");
        assert_eq!(identity(passwd, "nobody"), None, "absent");
        assert_eq!(identity(passwd, "dem"), None, "no prefix match");
        let twice = format!("{passwd}demo:x:1002:1002::/x:/bin/sh\n");
        assert_eq!(identity(&twice, "demo"), None, "named twice");
        assert_eq!(identity("demo:x:1000:1000\n", "demo"), None, "a short line");
        assert_eq!(
            identity("demo:x:-1:1000::/home/demo:/bin/sh\n", "demo"),
            None
        );
        assert_eq!(
            identity("demo:x:1000:x::/home/demo:/bin/sh\n", "demo"),
            None,
            "a malformed group field"
        );
        for (name, ok) in [
            ("demo", true),
            ("_svc-1.x", true),
            ("Demo", false),
            ("1d", false),
            ("", false),
        ] {
            assert_eq!(account_name_ok(name), ok, "{name}");
        }
        assert!(!account_name_ok(&"a".repeat(33)));
    }

    fn acl_bytes(entries: &[(u16, u16, u32)]) -> Vec<u8> {
        let mut b = 2u32.to_le_bytes().to_vec();
        for (tag, perm, id) in entries {
            b.extend(tag.to_le_bytes());
            b.extend(perm.to_le_bytes());
            b.extend(id.to_le_bytes());
        }
        b
    }

    const UNDEF: u32 = u32::MAX;

    /// Review P238-C2: an access ACL is read only in the form the kernel
    /// stores; anything else is refused, never read as the mode bits.
    #[test]
    fn an_acl_is_read_only_in_the_kernels_stored_form() {
        let ok = [
            vec![(1, 7, UNDEF), (4, 5, UNDEF), (32, 5, UNDEF)],
            vec![(1, 7, UNDEF), (4, 5, UNDEF), (16, 5, UNDEF), (32, 0, UNDEF)],
            vec![
                (1, 7, UNDEF),
                (2, 4, 1000),
                (2, 0, 1001),
                (4, 5, UNDEF),
                (8, 5, 10),
                (16, 7, UNDEF),
                (32, 0, UNDEF),
            ],
        ];
        for a in &ok {
            assert!(parse_acl(&acl_bytes(a)).is_some(), "{a:?}");
        }
        let bad = [
            // A named entry and no mask; out of order; a repeated id; a
            // repeated owner entry; no other entry; an unknown tag; a
            // permission beyond rwx.
            vec![(1, 7, UNDEF), (2, 4, 1000), (4, 5, UNDEF), (32, 5, UNDEF)],
            vec![(4, 5, UNDEF), (1, 7, UNDEF), (32, 5, UNDEF)],
            vec![
                (1, 7, UNDEF),
                (2, 4, 9),
                (2, 4, 9),
                (4, 5, UNDEF),
                (16, 7, UNDEF),
                (32, 0, UNDEF),
            ],
            vec![(1, 7, UNDEF), (1, 7, UNDEF), (4, 5, UNDEF), (32, 5, UNDEF)],
            vec![(1, 7, UNDEF), (4, 5, UNDEF)],
            vec![(1, 7, UNDEF), (4, 5, UNDEF), (64, 5, UNDEF), (32, 5, UNDEF)],
            vec![(1, 7, UNDEF), (4, 15, UNDEF), (32, 5, UNDEF)],
        ];
        for a in &bad {
            assert!(parse_acl(&acl_bytes(a)).is_none(), "{a:?}");
        }
        let mut wrong = acl_bytes(&ok[0]);
        wrong[0] = 1;
        assert!(parse_acl(&wrong).is_none(), "version 1");
        assert!(parse_acl(&acl_bytes(&ok[0])[..15]).is_none(), "truncated");
        assert!(parse_acl(&[2, 0, 0]).is_none());
    }

    /// Review P238-C2, P241-C1: the decision for a process with the
    /// account's uid, no capability, and whatever groups: the owner's bits
    /// for the owner, a named user entry for it, else every group-class
    /// entry and the other entry together.
    #[test]
    fn access_is_decided_without_any_group() {
        let who = Identity { uid: 1000 };
        let r = MAY_READ;
        let x = MAY_EXEC;
        // No ACL: the owner's bits; else the group's and the other's.
        assert!(may(&who, 1000, 0, 0o700, None, r | x));
        assert!(!may(&who, 1000, 0, 0o077, None, r), "the owner's bits only");
        assert!(!may(&who, 0, 0, 0o700, None, x), "a root-owned 0700 parent");
        assert!(!may(&who, 0, 0, 0o701, None, x), "the other bits alone");
        assert!(
            !may(&who, 0, 1000, 0o750, None, r | x),
            "the group bits alone"
        );
        assert!(
            !may(&who, 0, 2000, 0o705, None, r | x),
            "review P239-C1's route"
        );
        assert!(may(&who, 0, 0, 0o711, None, x));
        assert!(may(&who, 0, 2000, 0o755, None, r | x));
        let acl = |e: &[(u16, u16, u32)]| parse_acl(&acl_bytes(e)).unwrap();
        // A group entry that denies: refused, the other entry granting.
        let deny = acl(&[
            (1, 7, UNDEF),
            (4, 0, UNDEF),
            (8, 0, 10),
            (16, 5, UNDEF),
            (32, 5, UNDEF),
        ]);
        assert!(!may(&who, 0, 10, 0o755, Some(&deny), x));
        // A named user entry decides, masked, whatever the group entries.
        let user = acl(&[
            (1, 7, UNDEF),
            (2, 5, 1000),
            (4, 0, UNDEF),
            (16, 1, UNDEF),
            (32, 0, UNDEF),
        ]);
        assert!(may(&who, 0, 0, 0o710, Some(&user), x));
        assert!(!may(&who, 0, 0, 0o710, Some(&user), r), "the mask");
        // Every group entry and the other entry granting: allowed.
        let open = acl(&[
            (1, 7, UNDEF),
            (4, 5, UNDEF),
            (8, 1, 2000),
            (16, 5, UNDEF),
            (32, 5, UNDEF),
        ]);
        assert!(may(&who, 0, 0, 0o755, Some(&open), x));
        assert!(
            !may(&who, 0, 0, 0o755, Some(&open), r),
            "the named entry lacks r"
        );
        // A minimal ACL, no mask: its entries as they are.
        let minimal = acl(&[(1, 7, UNDEF), (4, 5, UNDEF), (32, 5, UNDEF)]);
        assert!(may(&who, 0, 0, 0o755, Some(&minimal), r | x));
        let closed = acl(&[(1, 7, UNDEF), (4, 5, UNDEF), (32, 0, UNDEF)]);
        assert!(!may(&who, 0, 0, 0o750, Some(&closed), x));
        // Group bits all clear: the kernel does not consult the ACL.
        assert!(!may(&who, 0, 0, 0o705, Some(&deny), x));
        // The owner: its bits, whatever the ACL says.
        assert!(may(&who, 1000, 0, 0o755, Some(&deny), r | x));
        assert!(
            !may(&who, 1000, 0, 0o055, Some(&open), r),
            "owner precedence"
        );
    }

    /// The kernel's own decision (`acl_permission_check`,
    /// `posix_acl_permission`) for a process of uid `uid_of` holding
    /// exactly the groups `groups` (its primary one, if any, included), no
    /// capability: the reference [`may`] must never be looser than, for any
    /// group set at all (review P241-C1).
    fn kernel(
        uid_of: u32,
        groups: &[u32],
        uid: u32,
        gid: u32,
        mode: u32,
        acl: Option<&[AclEntry]>,
        want: u32,
    ) -> bool {
        let want = want & 7;
        let held = |g: u32| groups.contains(&g);
        if uid == uid_of {
            return want & !((mode >> 6) & 7) == 0;
        }
        if let Some(acl) = acl
            && mode & 0o070 != 0
        {
            let mut found = false;
            for (i, pa) in acl.iter().enumerate() {
                let hit = match pa.tag {
                    ACL_USER_OBJ => false,
                    ACL_USER => pa.id == uid_of,
                    ACL_GROUP_OBJ | ACL_GROUP => {
                        let g = if pa.tag == ACL_GROUP_OBJ { gid } else { pa.id };
                        if held(g) {
                            found = true;
                            u32::from(pa.perm) & want == want
                        } else {
                            false
                        }
                    }
                    ACL_MASK => false,
                    ACL_OTHER => {
                        return !found && u32::from(pa.perm) & want == want;
                    }
                    _ => return false,
                };
                if hit {
                    // `goto mask`: the first mask after this entry.
                    return match acl[i + 1..].iter().find(|m| m.tag == ACL_MASK) {
                        Some(m) => u32::from(pa.perm & m.perm) & want == want,
                        None => u32::from(pa.perm) & want == want,
                    };
                }
            }
            return false;
        }
        let mut m = mode;
        if want & (mode ^ (mode >> 3)) != 0 && held(gid) {
            m >>= 3;
        }
        want & !m == 0
    }

    /// Review P241-C1, the property: whenever [`may`] allows, the kernel
    /// allows for **every** group set the account's login may hold: the
    /// empty set, and every subset of a pool holding the owning groups,
    /// the named groups and others (64 sets), over every mode for three
    /// owners and owning groups, and ACL families: minimal ACLs without a
    /// mask, a named group (of the pool or not), a named user (the
    /// account's or another's), owner precedence (the account owning an
    /// entry whose ACL denies), each of five permissions, each want.
    #[test]
    fn what_is_allowed_is_allowed_for_every_group_set() {
        let who = Identity { uid: 1000 };
        let pool = [0u32, 10, 20, 50, 1000, 2000];
        let sets: Vec<Vec<u32>> = (0..1u32 << pool.len())
            .map(|bits| {
                pool.iter()
                    .enumerate()
                    .filter(|(i, _)| bits & (1 << i) != 0)
                    .map(|(_, g)| *g)
                    .collect()
            })
            .collect();
        assert!(sets.iter().any(Vec::is_empty));
        let wants = [MAY_READ, MAY_EXEC, MAY_READ | MAY_EXEC];
        let mut allowed = 0u32;
        let mut check = |uid: u32, gid: u32, mode: u32, acl: Option<&[AclEntry]>| {
            for want in wants {
                if !may(&who, uid, gid, mode, acl, want) {
                    continue;
                }
                allowed += 1;
                for g in &sets {
                    assert!(
                        kernel(who.uid, g, uid, gid, mode, acl, want),
                        "allowed, but the kernel denies with groups {g:?}: uid {uid} gid \
                         {gid} mode {mode:o} want {want} acl {acl:?}"
                    );
                }
            }
        };
        for mode in 0..0o1000 {
            for (uid, gid) in [(1000, 0), (1000, 1000), (0, 0), (0, 1000), (0, 2000)] {
                check(uid, gid, mode, None);
            }
        }
        let perms = [0u16, 1, 4, 5, 7];
        // Minimal ACLs, no mask: the group bits are the owning group's
        // entry.
        for p_user in perms {
            for p_group in perms {
                for p_other in perms {
                    let a = parse_acl(&acl_bytes(&[
                        (1, p_user, UNDEF),
                        (4, p_group, UNDEF),
                        (32, p_other, UNDEF),
                    ]))
                    .unwrap();
                    let mode =
                        (u32::from(p_user) << 6) | (u32::from(p_group) << 3) | u32::from(p_other);
                    for (uid, gid) in [(1000, 0), (0, 1000), (0, 2000)] {
                        check(uid, gid, mode, Some(&a));
                    }
                }
            }
        }
        // Extended ACLs: a named user (the account's or another's) or a
        // named group (of the pool or not), the owning group's entry, the
        // mask and the other entry; the owner the account or root.
        let named = [
            None,
            Some((2u16, 1000u32)),
            Some((2, 1001)),
            Some((8, 10)),
            Some((8, 3000)),
        ];
        for n in named {
            let n_perms: &[u16] = if n.is_some() { &perms } else { &[0] };
            for &p_named in n_perms {
                for p_group in perms {
                    for p_mask in perms {
                        for p_other in perms {
                            let mut e = vec![(1u16, 5u16, UNDEF)];
                            if let Some((2, id)) = n {
                                e.push((2, p_named, id));
                            }
                            e.push((4, p_group, UNDEF));
                            if let Some((8, id)) = n {
                                e.push((8, p_named, id));
                            }
                            e.push((16, p_mask, UNDEF));
                            e.push((32, p_other, UNDEF));
                            let a = parse_acl(&acl_bytes(&e)).unwrap();
                            let mode = 0o500 | (u32::from(p_mask) << 3) | u32::from(p_other);
                            for (uid, gid) in [(1000, 0), (0, 0), (0, 10), (0, 2000)] {
                                check(uid, gid, mode, Some(&a));
                            }
                        }
                    }
                }
            }
        }
        assert!(allowed > 1000, "the table allows ordinary cases: {allowed}");
        // The ordinary cases still read: a world-searchable directory, the
        // account's own 0700 and 0750 directories; and the cost: a 0750
        // directory of another owner is refused, whatever its group.
        assert!(may(&who, 0, 0, 0o755, None, MAY_READ | MAY_EXEC));
        assert!(may(&who, 1000, 1000, 0o700, None, MAY_READ | MAY_EXEC));
        assert!(may(&who, 1000, 1000, 0o750, None, MAY_READ | MAY_EXEC));
        assert!(!may(&who, 0, 1000, 0o750, None, MAY_EXEC));
    }

    /// The name test the account's reader and the wrapper share.
    #[test]
    fn a_dist_info_name_is_the_packages_by_pep_503() {
        assert!(dist_info_matches("demo_tool-1.2.0.dist-info", "Demo-Tool"));
        assert!(dist_info_matches(
            "demo.tool-1.2.0+local.dist-info",
            "demo_tool"
        ));
        assert!(!dist_info_matches("demo_tool-x.dist-info", "demo-tool"));
        assert!(!dist_info_matches("demo_toolx-1.0.dist-info", "demo-tool"));
        assert!(!dist_info_matches("demo_tool-1.0.egg-info", "demo-tool"));
        assert!(pip_name_ok("a") && pip_name_ok("Demo_tool.x-1"));
        for bad in ["", "-a", "a-", "a/b", "a b", &"a".repeat(101)] {
            assert!(!pip_name_ok(bad), "{bad}");
        }
    }

    /// `file-read`'s answer, as the wrapper can write it: a readable path,
    /// at most [`MAX_FILE_READ_BYTES`] in lower-case hex; and its outcome
    /// exactly one of a refusal and that answer.
    #[test]
    fn a_file_read_answer_is_bounded_lower_case_hex() {
        let ok = |hex: Option<String>| FileContent {
            path: "/home/demo/app/VERSION".into(),
            hex,
        };
        assert!(ok(None).valid());
        assert!(ok(Some("312e322e300a".into())).valid());
        assert_eq!(ok(Some("312e".into())).bytes().unwrap(), b"1.");
        assert!(ok(Some("ab".repeat(MAX_FILE_READ_BYTES as usize))).valid());
        for bad in [
            "ab".repeat(MAX_FILE_READ_BYTES as usize + 1),
            "AB".into(),
            "abc".into(),
            "zz".into(),
        ] {
            assert!(!ok(Some(bad.clone())).valid(), "{bad:.8}");
        }
        for path in ["/etc/shadow", "/home/demo", "relative", "/proc/1/environ"] {
            let c = FileContent {
                path: path.into(),
                hex: None,
            };
            assert!(!c.valid(), "{path}");
        }
        let mut o = crate::reply::Outcome {
            verb: "file-read".into(),
            effect_set: None,
            changed: false,
            complete: true,
            refused: None,
            parser_mismatch: false,
            package: None,
            pending: None,
            kept: None,
            backup: None,
            paths: None,
            npm: None,
            compose: None,
            services: None,
            service: None,
            saved_debs: None,
            installed: None,
            reads: None,
            file: Some(ok(Some("31".into()))),
            origins: None,
            journal: None,
            host: None,
            process: None,
            retries: Vec::new(),
            job_units: Vec::new(),
            blocked: None,
            restart: None,
        };
        assert!(o.valid());
        o.refused = Some(crate::Refused {
            code: crate::Refusal::ReadLimit,
            detail: None,
        });
        assert!(!o.valid(), "a refusal with an answer");
        o.file = None;
        assert!(o.valid());
        o.refused = None;
        assert!(!o.valid(), "neither");
        o.file = Some(ok(None));
        o.verb = "path-read".into();
        assert!(!o.valid(), "another verb's answer");
    }

    #[test]
    fn read_paths_are_sorted_distinct_and_never_refused() {
        let s = |v: &[&str]| v.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
        assert!(read_paths_ok(&s(&["/home/demo/app", "/home/demo/cfg"])));
        for bad in [
            s(&[]),
            s(&["/home/demo/cfg", "/home/demo/app"]),
            s(&["/home/demo/app", "/home/demo/app"]),
            s(&["/home/demo/app", "/home/demo/app/x"]),
            s(&["/home/demo"]),
            s(&["/home/demo/.ssh"]),
            s(&["/etc/update-desk"]),
            s(&["relative"]),
            s(&["-o"]),
        ] {
            assert!(!read_paths_ok(&bad), "{bad:?}");
        }
    }

    /// Review P246-C4: the owner's patterns as a held read carries them:
    /// canonical, sorted, each once; patterns that do not parse hold the
    /// read to the built-in ones; more than a message carries, or one it
    /// cannot carry, is none.
    #[test]
    fn p246_c4_held_patterns_are_canonical_or_none() {
        let s = |v: &[&str]| v.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            held_patterns(&s(&["/Private/", "demo-1.3.0.dist-info", "private"])),
            Some(s(&["demo-1.3.0.dist-info", "private"]))
        );
        assert_eq!(held_patterns(&s(&["ok", "a//b"])), Some(Vec::new()));
        let many: Vec<String> = (0..=MAX_HELD_PATTERNS).map(|i| format!("p{i}")).collect();
        assert_eq!(held_patterns(&many), None);
        assert!(held_patterns(&many[..MAX_HELD_PATTERNS]).is_some());
        assert_eq!(held_patterns(&["x".repeat(300)]), None);
        assert_eq!(held_patterns(&s(&["a\u{7}b"])), None);
        let f = |held: Option<Vec<String>>| FileRead::DistInfo {
            account: "demo".into(),
            owner: "/home/demo/venv".into(),
            venv: "/home/demo/venv".into(),
            package: "demo-tool".into(),
            held,
        };
        let held = f(held_patterns(&s(&["private", "demo-1.3.0.dist-info"])));
        assert!(held.valid());
        assert_eq!(FileRead::parse(&held.args()), Some(held.clone()));
        assert_eq!(held.args()[0], "dist-info-held");
        let plain = f(None);
        assert_eq!(FileRead::parse(&plain.args()), Some(plain.clone()));
        assert_eq!(plain.args().len(), 5);
        assert!(f(Some(Vec::new())).valid());
        assert_eq!(f(Some(Vec::new())).args().len(), 5);
    }

    /// Review P246-C4: the largest held read the desk derives (every
    /// pattern it carries, each of an argument's most bytes, each byte one
    /// JSON doubles, and a venv of the grammar's longest) is a message the
    /// encoder signs and the wrapper decodes and parses back to the same
    /// read: a pattern set within the bound is never refused for its size.
    #[test]
    fn p246_c4_the_largest_held_read_is_sent_whole() {
        use crate::message::{Act, KeyBytes, Kind, Message, decode, encode};
        let patterns: Vec<String> = (0..MAX_HELD_PATTERNS)
            .map(|i| format!("{i:02}{}", "\"".repeat(crate::message::MAX_ARG_BYTES - 2)))
            .collect();
        let held = held_patterns(&patterns).unwrap();
        assert_eq!(held.len(), MAX_HELD_PATTERNS);
        let venv = format!(
            "/home/demo/{}",
            "v".repeat(crate::grammar::MAX_BACKUP_PATH_BYTES - 11)
        );
        let f = FileRead::DistInfo {
            account: "demo".into(),
            owner: venv.clone(),
            venv,
            package: "demo-tool".into(),
            held: Some(held),
        };
        assert!(f.valid());
        let m = Message {
            kind: Kind::Act,
            request_id: "0123456789abcdef0123456789abcdef".into(),
            host_id: "demo-web".into(),
            run_id: "run-1".into(),
            item_id: "item-1".into(),
            act: Some(Act {
                verb: "file-read".into(),
                args: f.args(),
                effect_set: None,
                approval_id: None,
                origins: None,
                vector: None,
            }),
            output_from: None,
            nonce: None,
            signed_at: 1_800_000_000,
            expires_at: 1_800_000_000 + crate::LIFETIME_SECS,
        };
        let key = [7u8; 32];
        let frame = encode(&m, &KeyBytes(key)).unwrap();
        let act = decode(&frame, &key).unwrap().act.unwrap();
        assert_eq!(
            crate::verb::Verb::parse(&act.verb, &act.args),
            Ok(crate::verb::Verb::FileRead(f))
        );
    }
}
