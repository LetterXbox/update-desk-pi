//! The read contract for file-based readers (DESIGN 3.7.0, PLAN Task 21d).
//!
//! Every read works through descriptors beneath one root, which is opened
//! with no symbolic link in any component. Directories are opened
//! `O_DIRECTORY|O_NOFOLLOW`; a file is opened `O_NOFOLLOW|O_NONBLOCK` and
//! must show, on its own descriptor, a regular file with one link before
//! a byte is read; reads are capped, and a larger file is refused, never
//! truncated. Listings take each entry's type from `fstatat` without
//! following, and a directory is entered through the same directory
//! descriptor, so a type change between the two is reported. Link targets
//! are read with `readlinkat` and never followed. What comes back is
//! extracted structure, never a file's raw bytes.
//!
//! The desk runs these operations in its own process on a local Linux
//! host. Elsewhere the same code is the staged read helper
//! (`ud-read-helper`), which takes one [`Request`] as JSON and prints one
//! [`Response`], so a reader is written once.

mod ops;

use serde::{Deserialize, Serialize};

pub use ops::{Step, Walk, extract_from};

/// The protocol version. A helper refuses any other.
/// 3 since review P252-C2: a helper built before the last-component mount
/// boundary (protocol 2) refuses a request of this protocol before it
/// opens anything, and the desk reads its answer as an older build.
pub const PROTOCOL: u32 = 3;

/// Limits every request is held to, whatever it asks for.
pub mod limits {
    /// Operations in one request.
    pub const OPS: usize = 10_000;
    /// The largest file a read or search may ask for.
    pub const READ_CAP: u64 = 2 * 1024 * 1024;
    /// The most a first-line check reads.
    pub const HEAD: u64 = 4096;
    /// Entries in one listing, and in one directory of it; also how many
    /// names one directory's scan may meet.
    pub const ENTRIES: u32 = 100_000;
    /// Partial marks in one listing; more make it capped.
    pub const PARTIALS: usize = 1000;
    /// How deep a listing may go below the directory it names.
    pub const DEPTH: u32 = 8;
    /// The longest link text returned.
    pub const LINK: usize = 4096;
    /// JSON pointers in one extraction.
    pub const POINTERS: usize = 64;
    /// The longest path, root or literal in a request.
    pub const TEXT: usize = 4096;
    /// The largest request the helper reads from standard input.
    pub const REQUEST_BYTES: usize = 4 * 1024 * 1024;
    /// The largest response: a listing beyond it is cut short and marked
    /// capped; any other result beyond it fails as too large.
    pub const RESPONSE_BYTES: usize = 4 * 1024 * 1024;
    /// The longest text a first-line or capture extraction returns.
    pub const TEXT_OUT: usize = 256;
    /// The longest capture pattern.
    pub const PATTERN: usize = 200;
}

/// One request: operations beneath one root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub protocol: u32,
    /// An absolute path with no `.`, `..` or empty component. The desk
    /// sends only roots a record or the registry authorizes.
    pub root: String,
    pub ops: Vec<Op>,
    /// Exploration's mount boundary (review P248-C3): nothing beneath the
    /// root on another file system is opened, stated or entered. The desk
    /// asks it for an assistant card's installed read, whose value may be
    /// only what exploration would return; the checker's host facts, read
    /// beneath `/` across the host's mounts, do not.
    #[serde(default)]
    pub one_fs: bool,
}

/// An operation. Each `path` is relative to the root, `/`-separated, with
/// no `.`, `..` or empty component; the empty path names the root itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Op {
    /// The entries of a directory, down to `depth` levels below it (0:
    /// its own entries only), at most `per_dir_cap` from each directory
    /// and `total_cap` in all.
    Enumerate {
        path: String,
        depth: u32,
        per_dir_cap: u32,
        total_cap: u32,
    },
    /// One entry, without following it.
    Stat { path: String },
    /// A symbolic link's text.
    Readlink { path: String },
    /// A regular file of at most `cap` bytes, and the fields extracted
    /// from it.
    Read {
        path: String,
        cap: u64,
        extract: Extract,
    },
    /// Whether a regular file of at most `cap` bytes contains `needle`.
    Contains {
        path: String,
        cap: u64,
        needle: String,
    },
    /// Whether a regular file's first line, found within its first `read`
    /// bytes, is exactly `line`. Only those bytes are read, whatever the
    /// file's size, and nothing of them is returned.
    FirstLine {
        path: String,
        read: u64,
        line: String,
    },
}

/// What a read returns from a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Extract {
    /// The file parsed as JSON, and the value at each pointer.
    JsonPointers { pointers: Vec<String> },
    /// The file's first line, without its newline, at most
    /// [`limits::TEXT_OUT`] bytes of UTF-8 (a card's `first_line`
    /// parser, DESIGN 14.2 step 2).
    FirstLine,
    /// The one capture group of `pattern`'s first match in the file, at
    /// most [`limits::TEXT_OUT`] bytes (a card's `version_regex`
    /// parser). The pattern has exactly one group and at most
    /// [`limits::PATTERN`] bytes.
    Capture { pattern: String },
    /// The whole file as UTF-8 text, within the operation's `cap`. Only
    /// the card checker asks for it, for a service's launch inputs (its
    /// unit files, environment files and the script it names) and a
    /// package's `METADATA`; the desk extracts what it needs and redacts
    /// before it keeps anything (PLAN Task 25, review P134).
    Text,
}

/// An entry's type, as `fstatat` without following reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    File,
    Dir,
    Symlink,
    /// A FIFO, socket or device.
    Other,
}

/// A time as seconds and nanoseconds since the epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Time {
    pub sec: i64,
    pub nsec: i64,
}

/// One entry's metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Relative to the root.
    pub path: String,
    pub kind: Kind,
    pub size: u64,
    pub mtime: Time,
    pub ctime: Time,
    pub ino: u64,
    pub dev: u64,
    pub nlink: u64,
    /// The owner and the permission bits (`st_mode & 0o7777`), for the
    /// card checker's ownership checks (DESIGN 14.2 step 2). `None` from
    /// a helper that predates them, which is never read as root.
    #[serde(default)]
    pub uid: Option<u32>,
    #[serde(default)]
    pub gid: Option<u32>,
    #[serde(default)]
    pub mode: Option<u32>,
}

/// Why a listing is partial at one path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Problem {
    /// The entry or directory could not be read.
    Unreadable,
    /// The entry changed between its `fstatat` and its use.
    TypeChanged,
    /// The directory had more entries than `per_dir_cap`; the rest were
    /// not read.
    Capped,
    /// The name is not UTF-8; the entry was not read.
    BadName,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Partial {
    pub path: String,
    pub problem: Problem,
}

/// A directory's entries, in walk order: each directory's entries sorted
/// by name, each followed by what was listed beneath it.
///
/// A directory whose entry changed before it was entered stays listed as
/// first seen, with a [`Problem::TypeChanged`] at its path: a reader treats
/// any partial at or beneath a path as invalidating that subtree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listing {
    pub entries: Vec<Entry>,
    /// Where the listing is incomplete. Empty only when every entry was
    /// read.
    pub partial: Vec<Partial>,
    /// `total_cap` was reached; the rest was not read.
    pub capped: bool,
}

impl Listing {
    /// Every entry was read.
    pub fn complete(&self) -> bool {
        self.partial.is_empty() && !self.capped
    }
}

/// A JSON value's type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JsonKind {
    Object,
    Array,
    String,
    Number,
    Bool,
    Null,
}

impl JsonKind {
    pub fn of(v: &serde_json::Value) -> JsonKind {
        match v {
            serde_json::Value::Object(_) => JsonKind::Object,
            serde_json::Value::Array(_) => JsonKind::Array,
            serde_json::Value::String(_) => JsonKind::String,
            serde_json::Value::Number(_) => JsonKind::Number,
            serde_json::Value::Bool(_) => JsonKind::Bool,
            serde_json::Value::Null => JsonKind::Null,
        }
    }
}

/// The value at one pointer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Field {
    pub pointer: String,
    /// Whether the pointer names anything; `value` is `null` when not.
    pub present: bool,
    pub value: serde_json::Value,
}

/// What an operation found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Outcome {
    Listing(Listing),
    Entry(Entry),
    Link {
        target: String,
    },
    /// The fields read, and the type of the document they were read from.
    Fields {
        document: JsonKind,
        fields: Vec<Field>,
    },
    Contains {
        found: bool,
    },
    FirstLine {
        matches: bool,
    },
    /// The text a first-line or capture extraction found.
    Text {
        text: String,
    },
}

/// Why an operation failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    /// The request's path or parameters break the rules above.
    BadRequest,
    NotFound,
    /// A symbolic link where none may be.
    Symlink,
    NotADirectory,
    /// Not a regular file.
    NotRegular,
    /// A regular file with more than one link.
    Linked,
    /// A link's text was asked of something that is not a link.
    NotASymlink,
    /// Larger than the cap.
    TooLarge,
    /// Not text or JSON the operation can parse.
    Unparsable,
    Io,
    /// On another file system than the root: exploration's mount boundary
    /// (DESIGN 14.2 *Answer to review P248*), which a bind mount beneath
    /// a root does not cross.
    OtherFilesystem,
}

impl Failure {
    pub fn as_str(self) -> &'static str {
        match self {
            Failure::BadRequest => "bad_request",
            Failure::NotFound => "not_found",
            Failure::Symlink => "symlink",
            Failure::NotADirectory => "not_a_directory",
            Failure::NotRegular => "not_regular",
            Failure::Linked => "linked",
            Failure::NotASymlink => "not_a_symlink",
            Failure::TooLarge => "too_large",
            Failure::Unparsable => "unparsable",
            Failure::Io => "io",
            Failure::OtherFilesystem => "other_filesystem",
        }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One operation's result, in request order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpResult {
    Ok(Outcome),
    Err(Failure),
}

/// The answer to a [`Request`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub protocol: u32,
    /// Set when the request as a whole was refused or its root did not
    /// open; `results` is then empty.
    pub refused: Option<Failure>,
    pub results: Vec<OpResult>,
}

impl Response {
    fn refused(f: Failure) -> Response {
        Response {
            protocol: PROTOCOL,
            refused: Some(f),
            results: Vec::new(),
        }
    }
}

/// Answers `req` with the platform's walk and no hook.
pub fn serve(req: &Request) -> Response {
    serve_with(req, Walk::Native, &|_| {})
}

/// Answers `req`; `hook` runs between the steps it names, so tests can
/// change the tree there.
pub fn serve_with(req: &Request, walk: Walk, hook: &dyn Fn(&Step<'_>)) -> Response {
    if req.protocol != PROTOCOL || req.ops.len() > limits::OPS || !valid_request(req) {
        return Response::refused(Failure::BadRequest);
    }
    let root = match ops::Root::open(&req.root, walk, req.one_fs) {
        Ok(r) => r,
        Err(f) => return Response::refused(f),
    };
    // Room for the envelope and, for every operation, a failure, is kept
    // back first; each result may then use what is free plus its own
    // share (review P97-C2).
    let mut free = limits::RESPONSE_BYTES - ENVELOPE - req.ops.len() * RESULT_RESERVE;
    let results = req
        .ops
        .iter()
        .map(|op| {
            let r = match root.run(op, hook) {
                Ok(o) => OpResult::Ok(o),
                Err(f) => OpResult::Err(f),
            };
            let allowance = free + RESULT_RESERVE;
            let (r, n) = within(r, allowance);
            free = allowance - n;
            r
        })
        .collect();
    Response {
        protocol: PROTOCOL,
        refused: None,
        results,
    }
}

/// What a response needs besides its results.
const ENVELOPE: usize = 256;
/// Enough for any one failure and its separator.
const RESULT_RESERVE: usize = 32;

fn size(r: &OpResult) -> usize {
    serde_json::to_vec(r).map_or(usize::MAX, |v| v.len() + 1)
}

/// `r`, cut to fit `budget` bytes, and its size.
fn within(r: OpResult, budget: usize) -> (OpResult, usize) {
    let budget = &budget;
    let mut r = r;
    let mut n = size(&r);
    if n > *budget {
        r = match r {
            OpResult::Ok(Outcome::Listing(mut l)) => {
                l.capped = true;
                while n > *budget && !l.entries.is_empty() {
                    // Drop a share of the entries proportional to the
                    // excess, at least one, then measure again.
                    let excess = n - *budget;
                    let per = (n / (l.entries.len() + 1)).max(1);
                    let cut = (excess / per + 1).min(l.entries.len());
                    l.entries.truncate(l.entries.len() - cut);
                    n = size(&OpResult::Ok(Outcome::Listing(l.clone())));
                }
                OpResult::Ok(Outcome::Listing(l))
            }
            _ => OpResult::Err(Failure::TooLarge),
        };
        n = size(&r);
        if n > *budget {
            r = OpResult::Err(Failure::TooLarge);
            n = size(&r);
        }
    }
    debug_assert!(n <= *budget);
    (r, n)
}

/// Answers a request given as JSON with a response as JSON.
pub fn serve_json(input: &str) -> String {
    let resp = match serde_json::from_str::<Request>(input) {
        Ok(req) => serve(&req),
        Err(_) => Response::refused(Failure::BadRequest),
    };
    serde_json::to_string(&resp).expect("a response serializes")
}

/// The path rules: components only, none empty, `.` or `..`, no NUL.
pub(crate) fn valid_rel(path: &str) -> bool {
    path.len() <= limits::TEXT
        && (path.is_empty()
            || path
                .split('/')
                .all(|c| !c.is_empty() && c != "." && c != ".." && !c.contains('\0')))
}

pub(crate) fn valid_root(root: &str) -> bool {
    root == "/" || (root.strip_prefix('/').is_some_and(valid_rel) && !root.ends_with('/'))
}

fn valid_request(req: &Request) -> bool {
    valid_root(&req.root)
        && req.ops.iter().all(|op| match op {
            Op::Enumerate {
                path,
                depth,
                per_dir_cap,
                total_cap,
            } => {
                valid_rel(path)
                    && *depth <= limits::DEPTH
                    && (1..=limits::ENTRIES).contains(per_dir_cap)
                    && (1..=limits::ENTRIES).contains(total_cap)
            }
            Op::Stat { path } | Op::Readlink { path } => valid_rel(path),
            Op::Read { path, cap, extract } => {
                valid_rel(path)
                    && *cap <= limits::READ_CAP
                    && match extract {
                        Extract::JsonPointers { pointers } => {
                            pointers.len() <= limits::POINTERS
                                && pointers
                                    .iter()
                                    .all(|p| p.len() <= limits::TEXT && p.starts_with('/'))
                        }
                        Extract::FirstLine => true,
                        Extract::Capture { pattern } => ops::capture_regex(pattern).is_some(),
                        Extract::Text => true,
                    }
            }
            Op::Contains { path, cap, needle } => {
                valid_rel(path)
                    && *cap <= limits::READ_CAP
                    && !needle.is_empty()
                    && needle.len() <= limits::TEXT
            }
            Op::FirstLine { path, read, line } => {
                valid_rel(path)
                    && *read <= limits::HEAD
                    && !line.is_empty()
                    && (line.len() as u64) < *read
                    && !line.contains('\n')
            }
        })
}
