//! The account helper's protocol, `ud-xfer/1` (DESIGN 14.5 *As built
//! (PLAN Task 28 Part B2)*), shared by the helper and the desk so the two
//! cannot drift: the frames, the messages, the entry model of a kept path
//! and its validation, the bounds, and the names a restore uses beside a
//! path.
//!
//! **One request per run of the helper** (**designer's call**). The desk
//! starts [`HELPER_PATH`] with no arguments as the item's account and
//! writes one request to its standard input; the helper answers on its
//! standard output and exits: 0 once it sent [`Msg::Done`], 2 after a
//! [`Msg::Refused`], [`Msg::Busy`], [`Msg::Uncertain`] or
//! [`Msg::Unsettled`], 1 for a request it could not read. Each request is
//! one operation ([`Op`]), so the desk journals a rename before the one
//! request that makes it, and a lost answer is settled by the read-only
//! [`Op::Status`].
//!
//! **The item's lock** (review P219-C2; **the coordinator's design**, its
//! place review P221-C3): every operation takes an exclusive `flock` on the
//! item's lock file ([`LOCK_DIR_NAME`] in the account's runtime directory,
//! [`Msg::Hello`]'s `item`) and holds it, open, until it has finished, the
//! parent synced; `status` therefore reads only once no mutating helper of
//! the item is running. A lock not had within [`Msg::Hello`]'s `wait_ms` is
//! [`Msg::Busy`]. Before the final answer the helper checks that the lock's
//! path still names the inode it holds; another is [`Msg::Unsettled`].
//!
//! **Admission** (review P221-C2; **the coordinator's design**): a mutating
//! request (`stage`, `rename`, `discard`) is only its [`Msg::Hello`] until
//! the helper holds the item's lock and has answered [`Msg::Locked`]; only
//! then does the desk send the request's body. A helper whose connection
//! was lost before that finds no body and exits, changing nothing; one
//! whose body has not begun within [`BODY_WAIT_MS`] of `locked` gives up
//! before changing anything ([`Refusal::Expired`]). So no mutating helper
//! can act once a `status` has had the lock after its request was sent.
//!
//! **Frames.** Both directions are a sequence of frames: one tag byte, a
//! 32-bit big-endian length, then that many bytes. [`TAG_JSON`] carries one
//! [`Msg`] (at most [`MAX_JSON_FRAME`] bytes); [`TAG_DATA`] carries file
//! bytes (at most [`MAX_DATA_FRAME`]), exactly the file's size in all
//! (review P219's note on the order). In a `stage` request a regular
//! file's bytes follow its [`Msg::Entry`]. In a `backup` answer they come
//! first, while the walk reads the file, each file's bytes followed by its
//! [`Msg::Hashed`]; the path's entries, sorted, follow once its walk has
//! ended, so the desk binds each file's bytes to an entry only at
//! [`Msg::PathEnd`]. Nothing else is ever written to standard output, so
//! no byte of a backup reaches a log, a transcript or Pi's tools: the desk
//! alone reads the stream.
//!
//! **The entry model is the wrapper's** (PLAN Task 27 Part D2a): an
//! [`Entry`] has the same fields, names and bounds as the wrapper's
//! manifest entry, and a [`KeptPath`] the same order and checks, so a
//! user-level backup kept on the desk is "the same manifest" (14.5
//! *Backups*). **Designer's call:** the two are mirrored here rather than
//! shared with the wrapper's `paths` module, whose code is bound to its
//! root-only parents and its record on the host. Extracting one shared
//! module was considered in Part B2b and deferred to Part B2c: the two
//! validate under different rules (the helper's kept attributes, file size
//! bound, collisions and request budget), so sharing means parametrising
//! the wrapper's reviewed root code.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};

use serde::{Deserialize, Serialize};
use ud_root_proto::grammar::{backup_path_ok, path_id_ok, sha256_ok};
use ud_root_proto::paths::{path_refusal, within};
use ud_root_proto::{PathKind, Refusal};

/// The protocol's name; the first message each way names it.
pub const PROTOCOL: &str = "ud-xfer/1";

/// Where the host's setup installs the helper: beside the wrapper, in its
/// root-owned directory, as the install bundle writes it
/// (`ud_root_proto::bundle::XFER_PATH`, PLAN Task 28 Part B2b).
pub const HELPER_PATH: &str = ud_root_proto::bundle::XFER_PATH;

/// This build's version, as [`Msg::Ready`] reports it.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// A frame holding one message.
pub const TAG_JSON: u8 = b'J';
/// A frame holding file bytes.
pub const TAG_DATA: u8 = b'D';

/// The largest message frame (**designer's call**): an entry is far
/// smaller (its extended attributes are at most 64 KiB, hex doubled).
pub const MAX_JSON_FRAME: usize = 1 << 20;
/// The largest data frame.
pub const MAX_DATA_FRAME: usize = 64 * 1024;

/// The wrapper's bounds (DESIGN 14.4 *As built (Part D2a)*), the same for
/// a user-level backup.
pub const MAX_RUN_PATHS: usize = ud_root_proto::MAX_RUN_PATHS;
pub const MAX_PATH_ENTRIES: usize = 100_000;
pub const MAX_META_BYTES: usize = 40 << 20;
pub const MAX_DEPTH: usize = 128;
pub const MAX_XATTRS: usize = 64;
pub const MAX_XATTR_BYTES: usize = 64 * 1024;
pub const MAX_NAME_BYTES: usize = 255;
pub const MAX_REL_BYTES: usize = 4096;
pub const MAX_TARGET_BYTES: usize = 4095;
/// 2 GiB per item and run (14.5 *Backups*): every file's bytes, a
/// duplicate content counted each time (review P219-C5), since a backup
/// streams and a restore stages each file whole; the desk stores each
/// content once, which is a storage optimization only.
pub const MAX_BACKUP_BYTES: u64 = 2 << 30;

/// The longest a request waits for the item's lock (**designer's call**):
/// 10 minutes, below the desk's 15-minute request bound.
pub const MAX_LOCK_WAIT_MS: u64 = 10 * 60 * 1000;

/// The account's runtime directories (review P221-C3): the item's lock is
/// in `/run/user/<uid>`, the account's own (mode 0700), never a backup or
/// restore target.
pub const RUNTIME_PARENT: &str = "/run/user";

/// The directory of the item's lock files in the account's runtime
/// directory (**designer's call**, review P221-C3): made 0700 when missing,
/// the account's own and writable by no group or other; each lock file
/// `<item>.lock` in it, a regular file of the account's with one link,
/// never removed. The install bundle enables lingering for the account, so
/// its runtime directory exists while no session does.
pub const LOCK_DIR_NAME: &str = "update-desk-xfer";

/// How long the helper waits, once it has answered [`Msg::Locked`], for the
/// request's body to begin (**designer's call**, review P221-C2): the desk
/// sends it at once, so 30 seconds is for a slow link only.
pub const BODY_WAIT_MS: u64 = 30_000;

/// An item as a request names it: its stable key's hex (64 lower-case hex
/// digits, the desk store's directory name).
pub fn item_ok(item: &str) -> bool {
    sha256_ok(item)
}

/// What one request asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    /// Each path read whole and streamed: its entries and its files'
    /// bytes. Changes nothing but the rename probe's own files.
    Backup,
    /// Read-only: each path's destination and sibling, by inode, and, if
    /// asked, its entries with each file's SHA-256 (no bytes).
    Status,
    /// Each copy built whole at its sibling's name from the stream.
    Stage,
    /// One path's one rename.
    Rename,
    /// One sibling removed, if it is still the recorded inode.
    Discard,
}

/// A path's one rename (DESIGN 14.5 *Replacing a path*).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum How {
    /// The copy swapped in with `RENAME_EXCHANGE`; the displaced entry is
    /// left at the sibling's name.
    Exchange,
    /// The copy renamed in with `RENAME_NOREPLACE`: the entry existed
    /// before the run and is absent now.
    Put,
    /// The entry renamed to the sibling's name with `RENAME_NOREPLACE`:
    /// the path was absent before the run.
    Remove,
}

/// Where an entry lives: its device and inode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ident {
    pub dev_major: u32,
    pub dev_minor: u32,
    pub ino: u64,
}

/// One extended attribute: its name, and its value as lower-case hex.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Xattr {
    pub name: String,
    pub value: String,
}

/// One entry of a kept path: the wrapper's manifest entry, field for
/// field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// Relative to the kept path: empty for the path itself, else `a/b`.
    pub rel: String,
    pub kind: PathKind,
    /// The permission bits with setuid, setgid and sticky (`0o7777`).
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub mtime: i64,
    pub mtime_nsec: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub xattrs: Vec<Xattr>,
}

/// One kept path: its entries, the path itself first; none if it was
/// absent before the run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeptPath {
    pub path: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entries: Vec<Entry>,
}

/// Every message, both ways (`t` names it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case", deny_unknown_fields)]
pub enum Msg {
    // --- requests ---
    /// The request's first message: the protocol, the operation, the run
    /// (its id names the sibling and the probe's files), the item (its
    /// lock file, [`item_ok`]) and how long a lock-taking request waits
    /// for the item's lock (at most [`MAX_LOCK_WAIT_MS`]).
    Hello {
        protocol: String,
        op: Op,
        run: String,
        item: String,
        wait_ms: u64,
    },
    /// `backup` and `status`: the paths, sorted, none within another.
    /// `entries`: `status` also reads each path's entries.
    Paths {
        paths: Vec<String>,
        #[serde(default)]
        entries: bool,
    },
    /// `stage`: one path's copy, its `entries` entries following, each
    /// regular file's bytes after its entry.
    Stage { path: String, entries: u64 },
    /// `rename`: the one rename of `path`, the copy (none for a removal)
    /// and the entry it replaces (none for a put) by inode; its `entries`
    /// entries follow, which the copy must read as before it is used.
    Rename {
        path: String,
        how: How,
        copy: Option<Ident>,
        planned: Option<Ident>,
        entries: u64,
    },
    /// `discard`: removes `path`'s sibling if it is still `sibling`.
    Discard { path: String, sibling: Ident },
    /// The request's last message.
    End,

    // --- answers ---
    /// The answer's first message.
    Ready { protocol: String, version: String },
    /// A path's answer begins: for `backup`, its entries follow (none:
    /// absent); for `status`, its destination and sibling now, `parent`
    /// false when the parent does not exist, and, if asked, its entries.
    Path {
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dest: Option<Ident>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sibling: Option<Ident>,
        #[serde(default = "yes")]
        parent: bool,
    },
    /// One entry. In a `backup` answer a regular file's entry carries its
    /// size and no SHA-256: its bytes follow, then [`Msg::Hashed`].
    Entry { entry: Entry },
    /// The SHA-256 of the file whose bytes just ended.
    Hashed { sha256: String },
    /// A path's answer ends.
    PathEnd { path: String },
    /// `stage`: the copy is built at the sibling's name (`copy`, its top),
    /// and what the destination holds now.
    Staged {
        path: String,
        copy: Ident,
        now: Option<Ident>,
    },
    /// `rename`: done, the destination and the sibling as planned.
    Renamed { path: String },
    /// `rename`: the rename happened but left something else than planned
    /// (the uncertain state).
    Uncertain { path: String },
    /// `rename` (review P219-C1): the rename was made, but what it left,
    /// or its durability (the parent's sync), could not be established.
    /// The desk keeps its journal: unlike a refusal, this does not say
    /// that nothing was renamed. Any operation (review P221-C1, C3): a
    /// `status` that could not sync a path's parent, or a request whose
    /// lock's path came to name another inode while it was held; nothing it
    /// said may be concluded from.
    Unsettled { path: String, detail: String },
    /// `status` (review P219-C8): the destination is identified (the
    /// path's [`Msg::Path`] names it) and may be replaced, but its
    /// contents cannot be compared with a backup (a FIFO, a socket, a hard
    /// link, an unreadable directory...): the refusal its walk met. Sent in
    /// place of its entries.
    Unreadable {
        code: Refusal,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    /// Another helper of the item holds its lock: nothing was done
    /// (review P219-C2).
    Busy,
    /// A mutating request (review P221-C2): the helper holds the item's
    /// lock; the desk may now send the request's body, and only now.
    Locked,
    /// `discard`: the sibling is gone.
    Discarded { path: String },
    /// Refused, with the wrapper's code and the path it is about.
    Refused {
        code: Refusal,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    /// The answer's last message, after success.
    Done,
}

fn yes() -> bool {
    true
}

/// A frame: a message, or file bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    Msg(Msg),
    Data(Vec<u8>),
}

/// Why a frame could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameError {
    /// The stream ended inside a frame.
    Truncated,
    /// An unknown tag, a frame over its bound, or a message that does not
    /// parse.
    Bad(String),
    Io(String),
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FrameError::Truncated => f.write_str("the stream ended inside a frame"),
            FrameError::Bad(s) => write!(f, "a malformed frame: {s}"),
            FrameError::Io(s) => write!(f, "reading the stream: {s}"),
        }
    }
}

/// The frame's header: its tag and length, checked against their bounds.
pub fn header(h: [u8; 5]) -> Result<(u8, usize), FrameError> {
    let len = u32::from_be_bytes([h[1], h[2], h[3], h[4]]) as usize;
    let max = match h[0] {
        TAG_JSON => MAX_JSON_FRAME,
        TAG_DATA => MAX_DATA_FRAME,
        t => return Err(FrameError::Bad(format!("tag {t}"))),
    };
    if len > max {
        return Err(FrameError::Bad(format!("{len} bytes")));
    }
    Ok((h[0], len))
}

/// The frame from its tag and payload.
pub fn parse(tag: u8, payload: Vec<u8>) -> Result<Frame, FrameError> {
    match tag {
        TAG_JSON => serde_json::from_slice(&payload)
            .map(Frame::Msg)
            .map_err(|e| FrameError::Bad(e.to_string())),
        _ => Ok(Frame::Data(payload)),
    }
}

/// One frame's bytes.
pub fn encode(tag: u8, payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(payload.len() + 5);
    v.push(tag);
    v.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    v.extend_from_slice(payload);
    v
}

/// One message's frame.
pub fn msg_frame(m: &Msg) -> Vec<u8> {
    // A message of these types always serializes.
    encode(TAG_JSON, &serde_json::to_vec(m).unwrap_or_default())
}

/// Writes one message.
pub fn write_msg(w: &mut dyn Write, m: &Msg) -> std::io::Result<()> {
    w.write_all(&msg_frame(m))
}

/// Writes file bytes, in frames of at most [`MAX_DATA_FRAME`].
pub fn write_data(w: &mut dyn Write, mut b: &[u8]) -> std::io::Result<()> {
    while !b.is_empty() {
        let n = b.len().min(MAX_DATA_FRAME);
        w.write_all(&encode(TAG_DATA, &b[..n]))?;
        b = &b[n..];
    }
    Ok(())
}

/// Reads one frame; `None` at the end of the stream, between frames.
pub fn read_frame(r: &mut dyn Read) -> Result<Option<Frame>, FrameError> {
    let mut h = [0u8; 5];
    let mut got = 0;
    while got < h.len() {
        match r.read(&mut h[got..]) {
            Ok(0) if got == 0 => return Ok(None),
            Ok(0) => return Err(FrameError::Truncated),
            Ok(n) => got += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(FrameError::Io(e.to_string())),
        }
    }
    let (tag, len) = header(h)?;
    let mut payload = vec![0u8; len];
    r.read_exact(&mut payload).map_err(|e| match e.kind() {
        std::io::ErrorKind::UnexpectedEof => FrameError::Truncated,
        _ => FrameError::Io(e.to_string()),
    })?;
    parse(tag, payload).map(Some)
}

// --- names ---

/// `path`'s parent directory and its last component.
pub fn split(path: &str) -> (&str, &str) {
    match path.rsplit_once('/') {
        Some(("", n)) => ("/", n),
        Some((p, n)) => (p, n),
        None => ("/", path),
    }
}

/// The full path of `rel` beneath `path`.
pub fn full(path: &str, rel: &str) -> String {
    if rel.is_empty() {
        path.to_owned()
    } else if path == "/" {
        format!("/{rel}")
    } else {
        format!("{path}/{rel}")
    }
}

/// The directory of a relative path (`""` at the top).
pub fn parent_rel(rel: &str) -> &str {
    rel.rsplit_once('/').map_or("", |(p, _)| p)
}

/// The last component of a relative path.
pub fn last_name(rel: &str) -> &str {
    rel.rsplit_once('/').map_or(rel, |(_, n)| n)
}

/// The one sibling a path's restore uses (the wrapper's, review P173):
/// its copy is built under this name, and the entry its rename displaces
/// is kept under it.
pub fn sibling_name(name: &str, run: &str) -> String {
    format!("{name}.ud-restore-{run}")
}

/// A run id the helper accepts: one plain path component
/// ([`path_id_ok`]), since it names the sibling and the probe's files.
pub fn run_ok(run: &str) -> bool {
    path_id_ok(run)
}

/// A path's two names: itself, and its sibling's.
fn names_of(path: &str, run: &str) -> [String; 2] {
    let (dir, name) = split(path);
    [path.to_owned(), full(dir, &sibling_name(name, run))]
}

/// The first of `paths` whose names (itself, its sibling's) are, lie
/// within or hold a name of an earlier one (the wrapper's rule, review
/// P172-C1): restoring one would then build over, displace or remove the
/// other.
pub fn collision<'a>(paths: &[&'a str], run: &str) -> Option<&'a str> {
    let names: Vec<[String; 2]> = paths.iter().map(|p| names_of(p, run)).collect();
    (1..paths.len()).find_map(|j| {
        let hit = (0..j).any(|i| {
            names[i]
                .iter()
                .any(|a| names[j].iter().any(|b| within(a, b) || within(b, a)))
        });
        hit.then_some(paths[j])
    })
}

/// Why a list of paths cannot be kept, if it cannot: more than
/// [`MAX_RUN_PATHS`], not sorted, a path within another, outside its
/// grammar or refused (`path_refused`, naming it), or two colliding.
pub fn paths_refusal(paths: &[String], run: &str) -> Option<(Refusal, Option<String>)> {
    let names: Vec<&str> = paths.iter().map(String::as_str).collect();
    if names.is_empty() || !ud_root_proto::path_list_ok(&names) {
        return Some((Refusal::BadArgument, None));
    }
    if let Some(p) = names.iter().find(|p| path_refusal(p).is_some()) {
        return Some((Refusal::PathRefused, Some((*p).to_owned())));
    }
    collision(&names, run).map(|p| (Refusal::PathRefused, Some(p.to_owned())))
}

// --- validation ---

fn hex_ok(s: &str) -> bool {
    s.len().is_multiple_of(2)
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Lower-case hex.
pub fn hex(b: &[u8]) -> String {
    ud_root_proto::message::hex_encode(b)
}

/// Bytes from lower-case hex.
pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if !hex_ok(s) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

/// A name of a directory entry: one component, at most 255 bytes.
pub fn name_ok(n: &str) -> bool {
    !n.is_empty() && n.len() <= MAX_NAME_BYTES && n != "." && n != ".." && !n.contains(['/', '\0'])
}

fn rel_ok(r: &str) -> bool {
    r.len() <= MAX_REL_BYTES && r.split('/').all(name_ok)
}

/// The extended attributes a user-level backup keeps (**designer's
/// call**): `user.*` and the two POSIX ACLs, which an account can set on
/// its own files. `security.*` is not kept (an account cannot set it; a
/// restored entry gets the policy's default label, an honest limit) and
/// any other is refused ([`xattr_skipped`]).
pub fn xattr_kept(name: &str) -> bool {
    name.starts_with("user.")
        || name == "system.posix_acl_access"
        || name == "system.posix_acl_default"
}

/// An extended attribute a user-level backup leaves out without refusing
/// (`security.*`).
pub fn xattr_skipped(name: &str) -> bool {
    name.starts_with("security.")
}

impl Entry {
    /// In the wrapper's bounds and shape, its attributes all kept ones.
    pub fn valid(&self) -> bool {
        let xattrs_ok = self.xattrs.len() <= MAX_XATTRS
            && self.xattrs.windows(2).all(|w| w[0].name < w[1].name)
            && self
                .xattrs
                .iter()
                .all(|x| name_ok(&x.name) && xattr_kept(&x.name) && hex_ok(&x.value))
            && self
                .xattrs
                .iter()
                .map(|x| x.name.len() + x.value.len() / 2)
                .sum::<usize>()
                <= MAX_XATTR_BYTES;
        let shape = match self.kind {
            PathKind::File => {
                self.size.is_some_and(|s| s <= MAX_BACKUP_BYTES)
                    && self.sha256.as_deref().is_some_and(sha256_ok)
                    && self.target.is_none()
            }
            PathKind::Directory => {
                self.size.is_none() && self.sha256.is_none() && self.target.is_none()
            }
            PathKind::Symlink => {
                self.size.is_none()
                    && self.sha256.is_none()
                    && self.xattrs.is_empty()
                    && self.target.as_deref().is_some_and(|t| {
                        !t.is_empty() && t.len() <= MAX_TARGET_BYTES && !t.contains('\0')
                    })
            }
        };
        (self.rel.is_empty() || rel_ok(&self.rel))
            && self.mode <= 0o7777
            && self.mtime_nsec < 1_000_000_000
            && xattrs_ok
            && shape
    }
}

impl KeptPath {
    /// As the walk records it (the wrapper's `KeptPath::valid`): the path
    /// in its grammar and not refused; the path itself first, then the
    /// entries beneath it sorted by their relative path, each once, each
    /// under a directory recorded before it, none refused, each valid.
    pub fn valid(&self) -> bool {
        let Some((root, rest)) = self.entries.split_first() else {
            return backup_path_ok(&self.path) && path_refusal(&self.path).is_none();
        };
        let mut dirs = BTreeSet::new();
        if root.kind == PathKind::Directory {
            dirs.insert("");
        }
        let mut prev = "";
        for e in rest {
            if e.rel.is_empty()
                || e.rel.as_str() <= prev
                || !dirs.contains(parent_rel(&e.rel))
                || path_refusal(&full(&self.path, &e.rel)).is_some()
            {
                return false;
            }
            if e.kind == PathKind::Directory {
                dirs.insert(e.rel.as_str());
            }
            prev = e.rel.as_str();
        }
        backup_path_ok(&self.path)
            && path_refusal(&self.path).is_none()
            && root.rel.is_empty()
            && self.entries.iter().all(Entry::valid)
    }

    /// Its files' contents, by SHA-256, with their sizes.
    pub fn blobs(&self) -> impl Iterator<Item = (&str, u64)> {
        self.entries
            .iter()
            .filter_map(|e| Some((e.sha256.as_deref()?, e.size?)))
    }

    /// The bytes of its files.
    pub fn size(&self) -> u64 {
        self.entries.iter().filter_map(|e| e.size).sum()
    }

    /// What the desk's covered set records of it (DESIGN 14.5: "sizes and
    /// hashes only").
    pub fn covered(&self) -> ud_root_proto::CoveredPath {
        ud_root_proto::CoveredPath {
            path: self.path.clone(),
            kind: self.entries.first().map(|e| e.kind),
            entries: self.entries.len() as u64,
            size: self.size(),
        }
    }
}

/// The paths of one run as a manifest holds them: sorted, each once, none
/// within another, at most [`MAX_RUN_PATHS`], [`MAX_PATH_ENTRIES`] entries
/// and [`MAX_META_BYTES`] of entries ([`entry_cost`]) in all, each valid,
/// one size per stored content, every file's bytes, duplicates included,
/// at most [`MAX_BACKUP_BYTES`] ([`total_bytes`], review P219-C5), no two
/// colliding for `run`.
pub fn paths_valid(paths: &[KeptPath], run: &str) -> bool {
    let names: Vec<&str> = paths.iter().map(|k| k.path.as_str()).collect();
    let mut sizes: BTreeMap<&str, u64> = BTreeMap::new();
    let one_size = paths
        .iter()
        .flat_map(KeptPath::blobs)
        .all(|(sha, size)| *sizes.entry(sha).or_insert(size) == size);
    let mut budget = Budget::new();
    names.len() <= MAX_RUN_PATHS
        && ud_root_proto::path_list_ok(&names)
        && collision(&names, run).is_none()
        && paths
            .iter()
            .flat_map(|k| &k.entries)
            .all(|e| budget.entry(e))
        && paths.iter().all(KeptPath::valid)
        && one_size
        && total_bytes(paths).is_some_and(|b| b <= MAX_BACKUP_BYTES)
}

/// The bytes the paths' stored files take, each content once.
pub fn stored_bytes(paths: &[KeptPath]) -> Option<u64> {
    let sizes: BTreeMap<&str, u64> = paths.iter().flat_map(KeptPath::blobs).collect();
    sizes.values().try_fold(0u64, |t, s| t.checked_add(*s))
}

/// The bytes of every file of the paths, a duplicate content counted each
/// time (review P219-C5): what a backup streams and a restore stages.
/// `None` if the sum overflows.
pub fn total_bytes(paths: &[KeptPath]) -> Option<u64> {
    paths
        .iter()
        .flat_map(|k| &k.entries)
        .filter_map(|e| e.size)
        .try_fold(0u64, |t, s| t.checked_add(s))
}

/// What one entry costs a request's metadata budget: its JSON and a
/// little more. The helper's walk charges at least this for each entry it
/// sends, so an answer it could send fits a receiver's [`Budget`].
pub fn entry_cost(e: &Entry) -> usize {
    serde_json::to_vec(e).map_or(usize::MAX / 2, |v| v.len()) + 16
}

/// One request's or answer's shared budget (review P219-C4): entries,
/// their metadata ([`entry_cost`]) and file bytes, each charged before
/// what it pays for is kept or written. The same bounds as a backup's:
/// [`MAX_PATH_ENTRIES`], [`MAX_META_BYTES`] and [`MAX_BACKUP_BYTES`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    pub entries: usize,
    pub meta: usize,
    pub bytes: u64,
}

impl Default for Budget {
    fn default() -> Self {
        Budget::new()
    }
}

impl Budget {
    pub const fn new() -> Budget {
        Budget {
            entries: MAX_PATH_ENTRIES,
            meta: MAX_META_BYTES,
            bytes: MAX_BACKUP_BYTES,
        }
    }

    /// Charges one entry; `false` (nothing charged) past a bound.
    pub fn entry(&mut self, e: &Entry) -> bool {
        let cost = entry_cost(e);
        if self.entries == 0 || cost > self.meta {
            return false;
        }
        self.entries -= 1;
        self.meta -= cost;
        true
    }

    /// Charges `n` file bytes; `false` (nothing charged) past the bound.
    pub fn bytes(&mut self, n: u64) -> bool {
        if n > self.bytes {
            return false;
        }
        self.bytes -= n;
        true
    }
}

/// Whether `got` (a copy as read) reads as `want` records it, its top
/// entry's owner, mode, time and attributes aside: they are set only
/// after this check, just before the rename (the wrapper's
/// `copy_matches`).
pub fn copy_matches(got: &[Entry], want: &[Entry]) -> bool {
    let (Some((top, rest)), Some((w, w_rest))) = (got.split_first(), want.split_first()) else {
        return false;
    };
    (top.kind, &top.size, &top.sha256, &top.target) == (w.kind, &w.size, &w.sha256, &w.target)
        && rest == w_rest
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(rel: &str) -> Entry {
        Entry {
            rel: rel.into(),
            kind: PathKind::Directory,
            mode: 0o755,
            uid: 1000,
            gid: 1000,
            mtime: 1,
            mtime_nsec: 0,
            size: None,
            sha256: None,
            target: None,
            xattrs: Vec::new(),
        }
    }

    #[test]
    fn frames_round_trip_and_bounds_hold() {
        let m = Msg::Hello {
            protocol: PROTOCOL.into(),
            op: Op::Backup,
            run: "run-1".into(),
            item: "ab".repeat(32),
            wait_ms: 0,
        };
        let mut b = msg_frame(&m);
        write_data(&mut b, &vec![7u8; MAX_DATA_FRAME + 3]).unwrap();
        let mut r = &b[..];
        assert_eq!(read_frame(&mut r).unwrap(), Some(Frame::Msg(m)));
        assert_eq!(
            read_frame(&mut r).unwrap(),
            Some(Frame::Data(vec![7u8; MAX_DATA_FRAME]))
        );
        assert_eq!(read_frame(&mut r).unwrap(), Some(Frame::Data(vec![7u8; 3])));
        assert_eq!(read_frame(&mut r).unwrap(), None);
        // A truncated frame, an unknown tag, an oversized frame.
        let mut r = &b[..3];
        assert_eq!(read_frame(&mut r), Err(FrameError::Truncated));
        assert!(matches!(
            header([b'X', 0, 0, 0, 1]),
            Err(FrameError::Bad(_))
        ));
        let big = (MAX_DATA_FRAME as u32 + 1).to_be_bytes();
        assert!(matches!(
            header([TAG_DATA, big[0], big[1], big[2], big[3]]),
            Err(FrameError::Bad(_))
        ));
        // Unknown fields are refused.
        let bad = encode(TAG_JSON, br#"{"t":"renamed","path":"/srv/a","x":1}"#);
        assert!(matches!(read_frame(&mut &bad[..]), Err(FrameError::Bad(_))));
    }

    #[test]
    fn kept_paths_follow_the_wrappers_rules() {
        let k = KeptPath {
            path: "/srv/demo/app".into(),
            entries: vec![dir(""), dir("a"), dir("a/b"), dir("a.x")],
        };
        assert!(!k.valid(), "not sorted by relative path");
        let k = KeptPath {
            path: "/srv/demo/app".into(),
            entries: vec![dir(""), dir("a"), dir("a.x"), dir("a/b")],
        };
        assert!(k.valid());
        let mut x = k.clone();
        x.entries[1].xattrs = vec![Xattr {
            name: "security.selinux".into(),
            value: "00".into(),
        }];
        assert!(!x.valid(), "only kept attributes");
        let ssh = KeptPath {
            path: "/srv/demo/app".into(),
            entries: vec![dir(""), dir(".ssh")],
        };
        assert!(!ssh.valid());
        assert!(paths_valid(&[k], "run-1"));
    }

    #[test]
    fn colliding_and_refused_paths_are_named() {
        let run = "run-1";
        let paths = vec!["/srv/a".to_owned(), "/srv/a.ud-restore-run-1".to_owned()];
        assert_eq!(
            paths_refusal(&paths, run),
            Some((
                Refusal::PathRefused,
                Some("/srv/a.ud-restore-run-1".to_owned())
            ))
        );
        let paths = vec!["/home/demo".to_owned()];
        assert_eq!(
            paths_refusal(&paths, run),
            Some((Refusal::PathRefused, Some("/home/demo".to_owned())))
        );
        let paths = vec!["/srv/b".to_owned(), "/srv/a".to_owned()];
        assert_eq!(
            paths_refusal(&paths, run),
            Some((Refusal::BadArgument, None))
        );
        assert_eq!(paths_refusal(&["/home/demo/app".to_owned()], run), None);
    }

    #[test]
    fn the_helper_is_installed_beside_the_wrapper() {
        assert_eq!(
            split(HELPER_PATH).0,
            ud_root_proto::bundle::WRAPPER_DIR,
            "the helper's directory is the wrapper's"
        );
        assert_eq!(HELPER_PATH, "/usr/local/libexec/update-desk/ud-xfer");
    }
}
