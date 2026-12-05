//! Exploration for assistant-led discovery (DESIGN 7.8; PLAN Task 20b).
//!
//! Three operations, each bounded and redacted:
//! - [`list_dir`]: names, types, sizes and times under an authorized root,
//!   at most [`LIST_MAX`] entries, denylisted entries omitted;
//! - [`read_file`]: a structured extraction of a known metadata file
//!   (only allowlisted fields, never the text), or, with the owner's
//!   consent for that exact path, at most [`READ_MAX`] bytes of text,
//!   redacted whole before it is cut;
//! - [`run`]: only a registry `[explore.*]` argv, or a `[version.*]` argv,
//!   exactly, over the host's transport from `/` with the fixed
//!   environment.
//!
//! Paths are absolute and normal (no `.`, `..` or empty components), lie
//! under an authorized root, and pass the denylist. Local files are opened
//! beneath the root's descriptor without following any symbolic link
//! (`openat2` with `RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS` on Linux, an
//! `O_NOFOLLOW` walk elsewhere), and read from that descriptor: a path
//! swapped after it was opened changes nothing. On a remote host
//! [`remote_list_dir`] and [`remote_read_file`] give the same answers
//! through the read helper staged for the host's login (DESIGN 3.7.0,
//! 15.3), which holds the same boundary.

use std::ffi::OsStr;
use std::io::Read;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use nix::fcntl::OFlag;
use nix::sys::stat::{FileStat, Mode, SFlag};
use serde_json::{Map, Value, json};
use ud_core::hosts::HostSpec;
use ud_core::templates::ProbeRegistry;

use crate::transport::{FixedEnv, Transport};

/// The most entries one listing returns.
pub const LIST_MAX: usize = 500;
/// The most text one consented read or command returns.
pub const READ_MAX: usize = 64 * 1024;
/// The most of a file read before redaction: enough that a key across the
/// [`READ_MAX`] cut is whole when it is redacted.
const READ_INPUT_MAX: usize = 1024 * 1024;
/// The longest string field an extraction returns.
pub const FIELD_MAX: usize = 500;
/// The largest compose file read; a larger one is refused, never cut.
pub const COMPOSE_MAX: usize = 256 * 1024;
/// The deepest nesting a compose file may have.
const COMPOSE_DEPTH: usize = 64;
/// The most services a compose file's extraction lists.
const SERVICES_MAX: usize = 100;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ExploreError {
    /// DESIGN 15.3's reader boundary: the host's login is system context.
    #[error("{}", ud_core::templates::SYSTEM_CONTEXT_REFUSAL)]
    SystemContext,
    #[error("The path must be absolute and plain, without `.` or `..`")]
    BadPath,
    #[error("The path is outside the exploration roots")]
    OutsideRoots,
    #[error("The path is on the denylist")]
    Denied,
    #[error("The path is a symbolic link or passes through one")]
    Symlink,
    #[error("The path is not a regular file")]
    NotAFile,
    #[error(
        "The path is on another filesystem than its root; add that filesystem as a root of its own"
    )]
    OtherFilesystem,
    #[error("The file has other names (hard links), so it is not read")]
    HardLinked,
    #[error("The path is not a directory")]
    NotADirectory,
    #[error("The path does not exist")]
    NotFound,
    #[error("Needs owner consent: this file is not a known metadata file")]
    NeedsConsent,
    #[error("The owner refused this read")]
    Refused,
    #[error("This file could not be read as its format")]
    Unparsable,
    #[error("Not in the probe registry's exploration list")]
    NotAllowed,
    #[error("The command failed to run")]
    RunFailed,
    #[error("The file could not be read")]
    Io,
    #[error("The file is larger than this read takes")]
    TooLarge,
    #[error("The path cannot be read by the host's login")]
    Unreadable,
    #[error("The read helper is not staged on this host")]
    HelperUnstaged,
    #[error("The host's read helper did not answer as expected")]
    HelperFailed,
}

// --- Paths -------------------------------------------------------------------

/// A request's path: absolute, every component a plain name. Checked on
/// the text, since `Path` drops `.` components silently.
fn plain(path: &str) -> Result<PathBuf, ExploreError> {
    let Some(rest) = path.strip_prefix('/') else {
        return Err(ExploreError::BadPath);
    };
    if !rest.is_empty()
        && rest
            .split('/')
            .any(|c| c.is_empty() || c == "." || c == "..")
    {
        return Err(ExploreError::BadPath);
    }
    Ok(PathBuf::from(path))
}

/// The roots the owner authorized for a host: absolute, canonical paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Roots(Vec<PathBuf>);

impl Roots {
    /// `paths` as given; each must be absolute and plain.
    pub fn new(paths: &[String]) -> Result<Roots, ExploreError> {
        paths
            .iter()
            .map(|p| plain(p))
            .collect::<Result<_, _>>()
            .map(Roots)
    }

    /// The root `path` lies under (the longest), and the rest of the path.
    fn locate<'a>(&'a self, path: &Path) -> Option<(&'a Path, PathBuf)> {
        self.0
            .iter()
            .filter_map(|r| path.strip_prefix(r).ok().map(|rest| (r.as_path(), rest)))
            .max_by_key(|(r, _)| r.as_os_str().len())
            .map(|(r, rest)| (r, rest.to_path_buf()))
    }
}

pub use ud_core::denylist::Denylist;
use ud_core::denylist::{glob, glob_ends};

impl From<ud_core::denylist::DenylistError> for ExploreError {
    fn from(_: ud_core::denylist::DenylistError) -> ExploreError {
        ExploreError::BadPath
    }
}

/// Checks a requested path: plain, under a root, not denylisted.
pub fn admit<'a>(
    path: &str,
    roots: &'a Roots,
    deny: &Denylist,
) -> Result<(&'a Path, PathBuf), ExploreError> {
    let p = plain(path)?;
    if deny.denies(&p) {
        return Err(ExploreError::Denied);
    }
    roots.locate(&p).ok_or(ExploreError::OutsideRoots)
}

// --- Opening beneath a root ---------------------------------------------------

fn errno(e: nix::Error) -> ExploreError {
    match e {
        nix::Error::ELOOP => ExploreError::Symlink,
        // No `..` reaches the resolver, so only another filesystem gives
        // this.
        nix::Error::EXDEV => ExploreError::OtherFilesystem,
        nix::Error::ENOENT => ExploreError::NotFound,
        nix::Error::ENOTDIR => ExploreError::NotADirectory,
        _ => ExploreError::Io,
    }
}

/// `rel` opened beneath `root` with `flags`. The root itself is opened from
/// `/` following no symbolic link in it or its ancestors (review P63-C1);
/// beneath it, no symbolic link is followed and no other filesystem is
/// entered, so a bind mount of an excluded directory under a root is
/// refused (review P63-C2). A filesystem mounted under a root needs a root
/// of its own.
fn open_beneath(root: &Path, rel: &Path, flags: OFlag) -> Result<OwnedFd, ExploreError> {
    let root_fd = open_root(root).map_err(|e| {
        // As below: a link where the root was is reported as one.
        if std::fs::symlink_metadata(root).is_ok_and(|m| m.file_type().is_symlink()) {
            ExploreError::Symlink
        } else {
            e
        }
    })?;
    let rel = if rel.as_os_str().is_empty() {
        Path::new(".")
    } else {
        rel
    };
    open_rel(&root_fd, rel, flags | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC).map_err(|e| {
        // Opening a link with `O_DIRECTORY` fails as "not a directory": say
        // what it is. Only the message depends on this; nothing is read.
        let link = nix::sys::stat::fstatat(&root_fd, rel, nix::fcntl::AtFlags::AT_SYMLINK_NOFOLLOW)
            .is_ok_and(|st| kind(&st) == "symlink");
        if link { ExploreError::Symlink } else { e }
    })
}

fn slash() -> Result<OwnedFd, ExploreError> {
    nix::fcntl::open(
        "/",
        OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_CLOEXEC,
        Mode::empty(),
    )
    .map_err(errno)
}

/// The root's path below `/`, as a relative path (`.` for `/` itself).
fn below_slash(root: &Path) -> &Path {
    match root.strip_prefix("/") {
        Ok(r) if !r.as_os_str().is_empty() => r,
        _ => Path::new("."),
    }
}

#[cfg(target_os = "linux")]
fn open_root(root: &Path) -> Result<OwnedFd, ExploreError> {
    use nix::fcntl::{OpenHow, ResolveFlag, openat2};
    // Mounts may be crossed on the way to a root the owner named; links may
    // not.
    let how = OpenHow::new()
        .flags(OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC)
        .resolve(ResolveFlag::RESOLVE_BENEATH | ResolveFlag::RESOLVE_NO_SYMLINKS);
    openat2(slash()?, below_slash(root), how).map_err(errno)
}

#[cfg(target_os = "linux")]
fn open_rel(root: &OwnedFd, rel: &Path, flags: OFlag) -> Result<OwnedFd, ExploreError> {
    use nix::fcntl::{OpenHow, ResolveFlag, openat2};
    let how = OpenHow::new().flags(flags).resolve(
        ResolveFlag::RESOLVE_BENEATH
            | ResolveFlag::RESOLVE_NO_SYMLINKS
            | ResolveFlag::RESOLVE_NO_XDEV,
    );
    openat2(root, rel, how).map_err(errno)
}

#[cfg(not(target_os = "linux"))]
fn components(rel: &Path) -> Vec<&OsStr> {
    rel.components()
        .filter_map(|c| match c {
            std::path::Component::Normal(n) => Some(n),
            _ => None,
        })
        .collect()
}

/// Opens each component with `O_NOFOLLOW`, from `at`; with `same_dev`,
/// refuses a component on another filesystem than `at`.
#[cfg(not(target_os = "linux"))]
fn walk(at: &OwnedFd, rel: &Path, flags: OFlag, same_dev: bool) -> Result<OwnedFd, ExploreError> {
    use nix::fcntl::openat;
    let dev = nix::sys::stat::fstat(at).map_err(errno)?.st_dev;
    let comps = components(rel);
    let Some((last, dirs)) = comps.split_last() else {
        return openat(at, ".", flags, Mode::empty()).map_err(errno);
    };
    let mut cur: Option<OwnedFd> = None;
    let check = |fd: &OwnedFd| -> Result<(), ExploreError> {
        if same_dev && nix::sys::stat::fstat(fd).map_err(errno)?.st_dev != dev {
            return Err(ExploreError::OtherFilesystem);
        }
        Ok(())
    };
    for d in dirs {
        let fd = openat(
            cur.as_ref().unwrap_or(at),
            *d,
            OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::empty(),
        )
        .map_err(errno)?;
        check(&fd)?;
        cur = Some(fd);
    }
    let fd = openat(cur.as_ref().unwrap_or(at), *last, flags, Mode::empty()).map_err(errno)?;
    check(&fd)?;
    Ok(fd)
}

#[cfg(not(target_os = "linux"))]
fn open_root(root: &Path) -> Result<OwnedFd, ExploreError> {
    walk(
        &slash()?,
        below_slash(root),
        OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
        false,
    )
}

#[cfg(not(target_os = "linux"))]
fn open_rel(root: &OwnedFd, rel: &Path, flags: OFlag) -> Result<OwnedFd, ExploreError> {
    walk(root, rel, flags, true)
}

fn kind(st: &FileStat) -> &'static str {
    let t = SFlag::from_bits_truncate(st.st_mode) & SFlag::S_IFMT;
    if t == SFlag::S_IFREG {
        "file"
    } else if t == SFlag::S_IFDIR {
        "dir"
    } else if t == SFlag::S_IFLNK {
        "symlink"
    } else {
        "other"
    }
}

// --- list_dir --------------------------------------------------------------

/// One directory's entries (DESIGN 7.8): denylisted ones omitted, at most
/// [`LIST_MAX`]; symbolic links are listed as such, never followed.
pub fn list_dir(path: &str, roots: &Roots, deny: &Denylist) -> Result<Value, ExploreError> {
    let (root, rel) = admit(path, roots, deny)?;
    let fd = open_beneath(root, &rel, OFlag::O_RDONLY | OFlag::O_DIRECTORY)?;
    let dir_fd = fd.try_clone().map_err(|_| ExploreError::Io)?;
    let mut dir = nix::dir::Dir::from_fd(dir_fd).map_err(errno)?;
    let base = PathBuf::from(path);
    let mut entries = Vec::new();
    let mut omitted = 0usize;
    let mut truncated = false;
    for e in dir.iter() {
        let e = e.map_err(errno)?;
        let name = OsStr::from_bytes(e.file_name().to_bytes());
        if name == "." || name == ".." {
            continue;
        }
        if deny.denies(&base.join(name)) {
            omitted += 1;
            continue;
        }
        if entries.len() == LIST_MAX {
            truncated = true;
            break;
        }
        let st = nix::sys::stat::fstatat(&fd, name, nix::fcntl::AtFlags::AT_SYMLINK_NOFOLLOW)
            .map_err(errno)?;
        entries.push(json!({
            "name": name.to_string_lossy(),
            "type": kind(&st),
            "size": st.st_size,
            "modified": st.st_mtime,
        }));
    }
    entries.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Ok(json!({
        "path": path,
        "entries": entries,
        "omitted": omitted,
        "truncated": truncated,
    }))
}

// --- read_file -------------------------------------------------------------

/// How a read may go: a structured extraction of a known metadata file, or
/// the text of a file the owner allowed for this session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Consent {
    /// No decision on this path.
    None,
    Allowed,
    Refused,
}

/// The metadata files read without asking (DESIGN 7.8), the same set an
/// assistant card's `file_version` may read (owner decision 53).
use ud_core::denylist::MetadataFile as Class;

fn class(path: &Path) -> Option<Class> {
    ud_core::denylist::metadata_file(path)
}

/// Opens and reads at most `max` bytes of a regular file beneath its root.
/// `after_open` runs between opening and reading (tests swap paths there).
fn read_beneath(
    root: &Path,
    rel: &Path,
    max: usize,
    after_open: &dyn Fn(),
) -> Result<Vec<u8>, ExploreError> {
    let fd = open_beneath(root, rel, OFlag::O_RDONLY | OFlag::O_NONBLOCK)?;
    let st = nix::sys::stat::fstat(&fd).map_err(errno)?;
    if kind(&st) != "file" {
        return Err(ExploreError::NotAFile);
    }
    // Another name for the same file could be an excluded one: a path
    // check cannot tell (review P63-C2).
    if st.st_nlink > 1 {
        return Err(ExploreError::HardLinked);
    }
    after_open();
    let mut buf = Vec::new();
    std::fs::File::from(fd)
        .take(max as u64)
        .read_to_end(&mut buf)
        .map_err(|_| ExploreError::Io)?;
    Ok(buf)
}

/// Reads `path`: a structured extraction if it is a known metadata file,
/// otherwise its text if the owner allowed it (redacted whole, then cut to
/// [`READ_MAX`]), otherwise [`ExploreError::NeedsConsent`].
pub fn read_file(
    path: &str,
    roots: &Roots,
    deny: &Denylist,
    consent: Consent,
    redact: &dyn Fn(&str) -> String,
) -> Result<Value, ExploreError> {
    read_file_with(path, roots, deny, consent, redact, &|| {})
}

/// [`read_file`], running `after_open` between opening and reading.
#[doc(hidden)]
pub fn read_file_with(
    path: &str,
    roots: &Roots,
    deny: &Denylist,
    consent: Consent,
    redact: &dyn Fn(&str) -> String,
    after_open: &dyn Fn(),
) -> Result<Value, ExploreError> {
    let (root, rel) = admit(path, roots, deny)?;
    let p = Path::new(path);
    if let Some(c) = class(p) {
        let bytes = read_beneath(root, &rel, input_max(c) + 1, after_open)?;
        if c == Class::Compose && bytes.len() > COMPOSE_MAX {
            return Err(ExploreError::TooLarge);
        }
        let extraction = no_consent_fields(c, &bytes, redact).ok_or(ExploreError::Unparsable)?;
        return Ok(json!({
            "path": path,
            "extraction": extraction,
        }));
    }
    match consent {
        Consent::None => Err(ExploreError::NeedsConsent),
        Consent::Refused => Err(ExploreError::Refused),
        Consent::Allowed => {
            let bytes = read_beneath(root, &rel, READ_INPUT_MAX, after_open)?;
            // Redacted whole, then cut (review P61-C1).
            let text = redact(&String::from_utf8_lossy(&bytes));
            let truncated = text.len() > READ_MAX || bytes.len() == READ_INPUT_MAX;
            Ok(json!({ "path": path, "text": cut(&text, READ_MAX), "truncated": truncated }))
        }
    }
}

/// The most of a metadata file of class `c` read: a compose file larger
/// than this is refused, any other one is cut.
fn input_max(c: Class) -> usize {
    if c == Class::Compose {
        COMPOSE_MAX
    } else {
        READ_INPUT_MAX
    }
}

/// Where a remote host's exploration reads go: its transport, and the read
/// helper staged for its login.
pub struct Remote<'a> {
    pub transport: &'a dyn Transport,
    pub host: &'a HostSpec,
    pub staged: Option<&'a crate::helper::StagedHelper>,
    pub env: &'a FixedEnv,
    pub timeout: Duration,
}

fn helper_failure(e: crate::helper::HelperError) -> ExploreError {
    match e {
        crate::helper::HelperError::Unstaged => ExploreError::HelperUnstaged,
        _ => ExploreError::HelperFailed,
    }
}

fn read_failure(f: ud_read::Failure) -> ExploreError {
    use ud_read::Failure as F;
    match f {
        F::BadRequest => ExploreError::BadPath,
        F::NotFound => ExploreError::NotFound,
        F::Symlink => ExploreError::Symlink,
        F::NotADirectory => ExploreError::NotADirectory,
        F::NotRegular | F::NotASymlink => ExploreError::NotAFile,
        F::Linked => ExploreError::HardLinked,
        F::TooLarge => ExploreError::TooLarge,
        F::Unparsable => ExploreError::Unparsable,
        F::OtherFilesystem => ExploreError::OtherFilesystem,
        F::Io => ExploreError::Unreadable,
    }
}

/// One operation beneath `root` through the host's helper, held to the
/// root's file system as local exploration is.
async fn remote_op(
    r: &Remote<'_>,
    root: &Path,
    op: ud_read::Op,
) -> Result<ud_read::Outcome, ExploreError> {
    let req = ud_read::Request {
        protocol: ud_read::PROTOCOL,
        root: root.to_str().ok_or(ExploreError::BadPath)?.to_owned(),
        ops: vec![op],
        one_fs: true,
    };
    let resp = crate::helper::ask(r.transport, r.host, r.staged, &req, r.env, r.timeout)
        .await
        .map_err(helper_failure)?;
    if let Some(f) = resp.refused {
        return Err(read_failure(f));
    }
    match resp.results.into_iter().next() {
        Some(ud_read::OpResult::Ok(o)) => Ok(o),
        Some(ud_read::OpResult::Err(f)) => Err(read_failure(f)),
        None => Err(ExploreError::HelperFailed),
    }
}

fn rel_str(rel: &Path) -> Result<String, ExploreError> {
    rel.to_str().map(str::to_owned).ok_or(ExploreError::BadPath)
}

/// [`list_dir`] on a remote host, through its read helper. The helper
/// stops at [`LIST_MAX`] names, denylisted ones included, which are then
/// omitted here; a directory it could not read whole is `incomplete`.
pub async fn remote_list_dir(
    r: &Remote<'_>,
    path: &str,
    roots: &Roots,
    deny: &Denylist,
) -> Result<Value, ExploreError> {
    let (root, rel) = admit(path, roots, deny)?;
    let rel = rel_str(&rel)?;
    let cap = u32::try_from(LIST_MAX).unwrap_or(u32::MAX);
    let o = remote_op(
        r,
        root,
        ud_read::Op::Enumerate {
            path: rel.clone(),
            depth: 0,
            per_dir_cap: cap,
            total_cap: cap,
        },
    )
    .await?;
    let ud_read::Outcome::Listing(l) = o else {
        return Err(ExploreError::HelperFailed);
    };
    if l.partial
        .iter()
        .any(|p| p.path == rel && p.problem == ud_read::Problem::Unreadable)
    {
        return Err(ExploreError::Unreadable);
    }
    let base = PathBuf::from(path);
    let mut entries = Vec::new();
    let mut omitted = 0usize;
    for e in &l.entries {
        let name = e.path.rsplit('/').next().unwrap_or(&e.path);
        if deny.denies(&base.join(name)) {
            omitted += 1;
            continue;
        }
        entries.push(json!({
            "name": name,
            "type": match e.kind {
                ud_read::Kind::File => "file",
                ud_read::Kind::Dir => "dir",
                ud_read::Kind::Symlink => "symlink",
                ud_read::Kind::Other => "other",
            },
            "size": e.size,
            "modified": e.mtime.sec,
        }));
    }
    entries.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    let truncated = l.capped
        || l.partial
            .iter()
            .any(|p| p.problem == ud_read::Problem::Capped);
    let incomplete = l
        .partial
        .iter()
        .any(|p| p.problem != ud_read::Problem::Capped);
    let mut v = json!({
        "path": path,
        "entries": entries,
        "omitted": omitted,
        "truncated": truncated,
    });
    if incomplete {
        v["incomplete"] = Value::Bool(true);
    }
    Ok(v)
}

/// [`read_file`] on a remote host, through its read helper. A file larger
/// than the read takes is refused rather than cut, and one that is not
/// UTF-8 is refused.
pub async fn remote_read_file(
    r: &Remote<'_>,
    path: &str,
    roots: &Roots,
    deny: &Denylist,
    consent: Consent,
    redact: &(dyn Fn(&str) -> String + Send + Sync),
) -> Result<Value, ExploreError> {
    let (root, rel) = admit(path, roots, deny)?;
    let c = class(Path::new(path));
    if c.is_none() {
        match consent {
            Consent::None => return Err(ExploreError::NeedsConsent),
            Consent::Refused => return Err(ExploreError::Refused),
            Consent::Allowed => {}
        }
    }
    let o = remote_op(
        r,
        root,
        ud_read::Op::Read {
            path: rel_str(&rel)?,
            cap: c.map_or(READ_INPUT_MAX, input_max) as u64,
            extract: ud_read::Extract::Text,
        },
    )
    .await?;
    let ud_read::Outcome::Text { text } = o else {
        return Err(ExploreError::HelperFailed);
    };
    match c {
        Some(c) => {
            let extraction =
                no_consent_fields(c, text.as_bytes(), redact).ok_or(ExploreError::Unparsable)?;
            Ok(json!({ "path": path, "extraction": extraction }))
        }
        None => {
            let text = redact(&text);
            let truncated = text.len() > READ_MAX;
            Ok(json!({ "path": path, "text": cut(&text, READ_MAX), "truncated": truncated }))
        }
    }
}

/// What a no-consent read returns of a metadata file of class `c` whose
/// bytes are `bytes`: its fixed fields, redacted whole, then cut. The one
/// definition [`read_file`] and the card checker's provenance rule both
/// use (review P246-C1).
fn no_consent_fields(c: Class, bytes: &[u8], redact: &dyn Fn(&str) -> String) -> Option<Value> {
    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(READ_INPUT_MAX)]);
    extract(c, &text).map(|f| redact_fields(f, redact))
}

/// The `version` field [`read_file`] returns for the metadata file `path`
/// with contents `bytes`, without consent: what an assistant card's
/// installed reader may yield for that file (owner decision 53, review
/// P246-C1). `None` when `path` is no metadata file, the file does not
/// parse, or it names no version.
pub fn no_consent_version(
    path: &str,
    bytes: &[u8],
    redact: &dyn Fn(&str) -> String,
) -> Option<String> {
    let c = class(Path::new(path))?;
    no_consent_fields(c, bytes, redact)?
        .get("version")?
        .as_str()
        .map(str::to_owned)
}

fn cut(text: &str, max: usize) -> String {
    let mut n = text.len().min(max);
    while !text.is_char_boundary(n) {
        n -= 1;
    }
    text[..n].to_owned()
}

/// A field as found: whole, so it is redacted whole before any cut
/// (review P63-C3).
fn field(v: &str) -> Value {
    Value::String(v.trim().to_owned())
}

/// Every string and key redacted whole, then cut: strings to
/// [`FIELD_MAX`], keys to 64 bytes.
fn redact_fields(v: Value, redact: &dyn Fn(&str) -> String) -> Value {
    match v {
        Value::String(s) => Value::String(cut(&redact(&s), FIELD_MAX)),
        Value::Array(a) => Value::Array(a.into_iter().map(|x| redact_fields(x, redact)).collect()),
        Value::Object(o) => Value::Object(
            o.into_iter()
                .map(|(k, x)| (cut(&redact(&k), 64), redact_fields(x, redact)))
                .collect(),
        ),
        v => v,
    }
}

/// A release heading's version and date: `## 1.2.3`, `## [1.2.3] -
/// 2026-01-02`, `# v1.2.3 (2026-01-02)`. Anything else in the line is
/// dropped; a line that is not such a heading gives nothing (review
/// P63-C9).
fn release_heading(line: &str) -> Option<Value> {
    let rest = line.strip_prefix('#')?.trim_start_matches('#');
    let rest = rest.strip_prefix(' ')?.trim_start();
    let rest = rest.strip_prefix('[').unwrap_or(rest);
    let rest = rest.strip_prefix('v').unwrap_or(rest);
    let end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || ".-+".contains(c)))
        .unwrap_or(rest.len());
    let version = &rest[..end];
    let numeric = version.split(['-', '+']).next().unwrap_or("");
    let parts: Vec<&str> = numeric.split('.').collect();
    if !(2..=4).contains(&parts.len())
        || parts
            .iter()
            .any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()))
        || version.len() > 64
    {
        return None;
    }
    let date = rest[end..]
        .char_indices()
        .filter(|(_, c)| c.is_ascii_digit())
        .find_map(|(i, _)| {
            let d = rest[end..].get(i..i + 10)?;
            let b = d.as_bytes();
            (b[4] == b'-'
                && b[7] == b'-'
                && d.bytes()
                    .enumerate()
                    .all(|(j, x)| j == 4 || j == 7 || x.is_ascii_digit()))
            .then(|| d.to_owned())
        });
    Some(match date {
        Some(d) => json!({ "version": version, "date": d }),
        None => json!({ "version": version }),
    })
}

fn put(out: &mut Map<String, Value>, k: &str, v: Option<Value>) {
    if let Some(v) = v {
        out.insert(k.to_owned(), v);
    }
}

/// Only the allowlisted fields of a known format; never the text.
fn extract(c: Class, text: &str) -> Option<Value> {
    let mut out = Map::new();
    let s = |v: Option<&Value>| v.and_then(Value::as_str).map(field);
    match c {
        Class::PackageJson | Class::PluginJson => {
            let j: Value = serde_json::from_str(text).ok()?;
            for k in ["name", "version", "description", "homepage"] {
                put(&mut out, k, s(j.get(k)));
            }
            put(
                &mut out,
                "repository",
                s(j.get("repository"))
                    .or_else(|| s(j.get("repository").and_then(|r| r.get("url")))),
            );
            put(
                &mut out,
                "executables",
                match j.get("bin") {
                    Some(Value::String(_)) => s(j.get("name")).map(|n| json!([n])),
                    Some(Value::Object(m)) => Some(m.keys().take(50).map(|k| field(k)).collect()),
                    _ => None,
                },
            );
            put(
                &mut out,
                "engines",
                j.get("engines").and_then(Value::as_object).map(|m| {
                    m.iter()
                        .take(20)
                        .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), field(v))))
                        .collect::<Map<_, _>>()
                        .into()
                }),
            );
        }
        Class::Pyproject | Class::CargoToml => {
            let t: toml::Table = toml::from_str(text).ok()?;
            let key = if c == Class::Pyproject {
                "project"
            } else {
                "package"
            };
            let sec = t.get(key).and_then(toml::Value::as_table);
            let ts = |k: &str| {
                sec.and_then(|s| s.get(k))
                    .and_then(toml::Value::as_str)
                    .map(field)
            };
            for k in ["name", "version", "description", "homepage", "repository"] {
                put(&mut out, k, ts(k));
            }
            if c == Class::Pyproject {
                let urls = sec
                    .and_then(|s| s.get("urls"))
                    .and_then(toml::Value::as_table);
                for (k, name) in [
                    ("homepage", "Homepage"),
                    ("repository", "Repository"),
                    ("documentation", "Documentation"),
                ] {
                    if !out.contains_key(k) {
                        put(
                            &mut out,
                            k,
                            urls.and_then(|u| u.get(name).or_else(|| u.get(k)))
                                .and_then(toml::Value::as_str)
                                .map(field),
                        );
                    }
                }
                put(
                    &mut out,
                    "executables",
                    sec.and_then(|s| s.get("scripts"))
                        .and_then(toml::Value::as_table)
                        .map(|m| m.keys().take(50).map(|k| field(k)).collect()),
                );
                put(
                    &mut out,
                    "engines",
                    ts("requires-python").map(|v| json!({ "python": v })),
                );
            } else {
                put(&mut out, "documentation", ts("documentation"));
                put(
                    &mut out,
                    "executables",
                    t.get("bin").and_then(toml::Value::as_array).map(|bins| {
                        bins.iter()
                            .take(50)
                            .filter_map(|b| b.get("name").and_then(toml::Value::as_str))
                            .map(field)
                            .collect()
                    }),
                );
            }
        }
        Class::DistInfoMetadata => {
            let mut urls = Map::new();
            for line in text.lines().take_while(|l| !l.is_empty()).take(500) {
                let Some((k, v)) = line.split_once(": ") else {
                    continue;
                };
                match k {
                    "Name" => put(&mut out, "name", Some(field(v))),
                    "Version" => put(&mut out, "version", Some(field(v))),
                    "Summary" => put(&mut out, "description", Some(field(v))),
                    "Home-page" => put(&mut out, "homepage", Some(field(v))),
                    "Requires-Python" => {
                        put(&mut out, "engines", Some(json!({ "python": field(v) })))
                    }
                    "Project-URL" => {
                        if let Some((label, url)) = v.split_once(", ") {
                            let label = label.to_ascii_lowercase();
                            for k in ["homepage", "repository", "source", "documentation"] {
                                if label == k {
                                    urls.insert(k.to_owned(), field(url));
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            for (k, v) in urls {
                let k = if k == "source" {
                    "repository".to_owned()
                } else {
                    k
                };
                out.entry(k).or_insert(v);
            }
        }
        Class::Version => {
            let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
            if line.len() > 64 || line.chars().any(char::is_control) {
                return None;
            }
            put(&mut out, "version", Some(field(line)));
        }
        Class::Changelog => {
            // Release headings only, parsed: no other text of the file.
            let releases: Vec<Value> = text.lines().filter_map(release_heading).take(20).collect();
            put(&mut out, "releases", Some(Value::Array(releases)));
        }
        Class::Compose => {
            let (services, capped) = compose_services(text)?;
            put(&mut out, "services", Some(services));
            if capped {
                put(&mut out, "services_capped", Some(Value::Bool(true)));
            }
        }
        Class::FrontMatter => {
            let rest = text.strip_prefix("---\n")?;
            let (head, _) = rest.split_once("\n---")?;
            for line in head.lines().take(100) {
                if let Some((k, v)) = line.split_once(':') {
                    let k = k.trim();
                    if ["name", "version", "description"].contains(&k) {
                        put(&mut out, k, Some(field(v.trim().trim_matches('"'))));
                    }
                }
            }
        }
    }
    Some(Value::Object(out))
}

/// Where a node of a compose file sits: a mapping (with the key whose
/// value comes next, when it is a plain scalar) or a sequence.
enum Frame {
    Map { key: Option<String>, at_key: bool },
    Seq,
}

/// A compose file's services, from the parser's events: each one's name,
/// its `image` when that is a plain scalar, and whether it has `build:`;
/// and whether more than [`SERVICES_MAX`] were left out. Nothing else of
/// the file is kept, an alias is never expanded, and only the first
/// document is read. `None` when the file is larger than [`COMPOSE_MAX`],
/// deeper than [`COMPOSE_DEPTH`], not a mapping at its top, has a key that
/// is not a scalar, merges services in (`<<` under `services`, whose
/// services only the alias would show), or is not YAML.
fn compose_services(text: &str) -> Option<(Value, bool)> {
    use saphyr_parser::{Event, Parser};
    if text.len() > COMPOSE_MAX {
        return None;
    }
    let mut stack: Vec<Frame> = Vec::new();
    let mut services: Vec<(String, Option<String>, bool)> = Vec::new();
    let mut capped = false;
    for ev in Parser::new_from_str(text) {
        let (ev, _) = ev.ok()?;
        let is_key = matches!(stack.last(), Some(Frame::Map { at_key: true, .. }));
        match &ev {
            Event::DocumentEnd | Event::StreamEnd => break,
            Event::MappingStart(..)
            | Event::SequenceStart(..)
            | Event::Scalar(..)
            | Event::Alias(..) => {
                if (stack.is_empty() && !matches!(ev, Event::MappingStart(..)))
                    || (is_key && !matches!(ev, Event::Scalar(..)))
                {
                    return None;
                }
                if !is_key {
                    let keys: Vec<Option<&str>> = stack
                        .iter()
                        .map(|f| match f {
                            Frame::Map { key, .. } => key.as_deref(),
                            Frame::Seq => None,
                        })
                        .collect();
                    match keys.as_slice() {
                        [Some("services"), Some("<<")] => return None,
                        [Some("services"), Some(name)] => {
                            if services.iter().all(|(n, ..)| n != name) {
                                if services.len() < SERVICES_MAX {
                                    services.push(((*name).to_owned(), None, false));
                                } else {
                                    capped = true;
                                }
                            }
                        }
                        [Some("services"), Some(name), Some(k)] if stack.len() == 3 => {
                            if let Some(s) = services.iter_mut().find(|(n, ..)| n == name) {
                                match (*k, &ev) {
                                    ("image", Event::Scalar(v, ..)) => s.1 = Some(v.to_string()),
                                    ("build", _) => s.2 = true,
                                    _ => {}
                                }
                            }
                        }
                        _ => {}
                    }
                }
                match &ev {
                    Event::MappingStart(..) | Event::SequenceStart(..) => {
                        if stack.len() == COMPOSE_DEPTH {
                            return None;
                        }
                        stack.push(if matches!(ev, Event::MappingStart(..)) {
                            Frame::Map {
                                key: None,
                                at_key: true,
                            }
                        } else {
                            Frame::Seq
                        });
                    }
                    Event::Scalar(v, ..) if is_key => mark(&mut stack, v.to_string()),
                    _ => done(&mut stack),
                }
            }
            Event::MappingEnd | Event::SequenceEnd => {
                stack.pop()?;
                done(&mut stack);
            }
            _ => {}
        }
    }
    let list: Vec<Value> = services
        .into_iter()
        .map(|(name, image, build)| {
            let mut s = Map::new();
            s.insert("name".into(), field(&name));
            put(&mut s, "image", image.as_deref().map(field));
            s.insert("build".into(), Value::Bool(build));
            Value::Object(s)
        })
        .collect();
    Some((Value::Array(list), capped))
}

/// A key was read in the innermost mapping: its value comes next.
fn mark(stack: &mut [Frame], key: String) {
    if let Some(Frame::Map { key: k, at_key }) = stack.last_mut() {
        *k = Some(key);
        *at_key = false;
    }
}

/// A node ended in the innermost container: in a mapping, after a key's
/// value, a key comes next.
fn done(stack: &mut [Frame]) {
    if let Some(Frame::Map { at_key, .. }) = stack.last_mut()
        && !*at_key
    {
        *at_key = true;
    }
}

// --- run ---------------------------------------------------------------------

/// Runs `program args` if the registry allows exactly that argv (an
/// `[explore.*]` shape or the program's `[version.*]` argv), over the
/// host's transport from `/` with the fixed environment, and only through
/// an enrolled per-user account's own login (`account_context`) unless it
/// is one of 15.2.9's fixed metadata readers: the host's control login and
/// the desk's own account are system context, where any other program is
/// refused (DESIGN 15.3's reader boundary). Output is
/// redacted whole, lines naming a denylisted path are dropped, then it is
/// cut to [`READ_MAX`].
#[allow(clippy::too_many_arguments)]
pub async fn run(
    registry: &ProbeRegistry,
    transport: &dyn Transport,
    host: &HostSpec,
    account_context: bool,
    env: &FixedEnv,
    program: &str,
    args: &[String],
    timeout: Duration,
    deny: &Denylist,
    redact: &(dyn Fn(&str) -> String + Sync),
) -> Result<Value, ExploreError> {
    if !registry.explore_allows(program, args) {
        return Err(ExploreError::NotAllowed);
    }
    if !account_context && !ud_core::templates::SYSTEM_CONTEXT_PROGRAMS.contains(&program) {
        return Err(ExploreError::SystemContext);
    }
    let argv: Vec<String> = std::iter::once(program.to_owned())
        .chain(args.iter().cloned())
        .collect();
    let out = transport
        .run(host, &argv, env, READ_INPUT_MAX, timeout)
        .await
        .map_err(|_| ExploreError::RunFailed)?;
    let mut filter = OutputFilter {
        deny,
        work_left: MATCH_WORK_MAX,
    };
    let mut clean = |s: &str| -> (String, usize, usize) {
        let text = redact(s);
        let (mut lines, mut entries) = (0, 0);
        let mut kept = Vec::new();
        for l in text.lines() {
            match filter.line(l) {
                Kept::Line(l) => kept.push(l),
                Kept::Pruned(l, n) => {
                    kept.push(l.into());
                    entries += n;
                }
                Kept::Omitted => lines += 1,
            }
        }
        (kept.join("\n"), lines, entries)
    };
    let (stdout, a, c) = clean(&out.stdout);
    let (stderr, b, d) = clean(&out.stderr);
    Ok(json!({
        "program": program,
        "exit": out.code,
        "stdout": cut(&stdout, READ_MAX),
        "stderr": cut(&stderr, READ_MAX / 4),
        "omitted_lines": a + b,
        "omitted_entries": c + d,
        "truncated": stdout.len() > READ_MAX,
    }))
}

// --- Command output -----------------------------------------------------------

/// The longest name a path component can have (`NAME_MAX`): longer text
/// between separators is not one name.
const NAME_MAX: usize = 255;

/// Matching work allowed for one command's output, in bytes compared with
/// pattern components; past it, the remaining lines are omitted unread
/// (review P64-C2).
const MATCH_WORK_MAX: usize = 32 * 1024 * 1024;

/// Omits denylisted paths from command output (reviews P64-C1, C2,
/// P65).
///
/// Lines that are JSON are decoded and their strings checked, dropping the
/// array entries that name such a path; what is shown is the inspected
/// value, serialized again. Other text names one where a run of
/// `/`-separated components matches a pattern: the components after the
/// first are whole segments between separators, so names with spaces keep
/// theirs; the last may end, and the first begin, at any character that
/// cannot be part of a plain name (not alphanumeric, `_` or `-`), so
/// `/home/u/.env: denied`, `"/home/u/.netrc"` and `see .ssh/config` all
/// name one. Empty and `.` segments are skipped, as path resolution skips
/// them. A `/` is needed: a bare name is not a path. Text is also checked
/// with shell and JSON escapes removed. Matching errs towards omitting.
/// Each segment is examined at most once per pattern component, within
/// its first or last `NAME_MAX` bytes as written, so the work is linear
/// in the output; it is bounded by `MATCH_WORK_MAX`, past which every
/// remaining line is omitted.
struct OutputFilter<'a> {
    deny: &'a Denylist,
    work_left: usize,
}

/// What filtering kept of one line.
enum Kept<'t> {
    Line(std::borrow::Cow<'t, str>),
    /// JSON, less the entries naming denylisted paths.
    Pruned(String, usize),
    Omitted,
}

impl OutputFilter<'_> {
    fn line<'t>(&mut self, line: &'t str) -> Kept<'t> {
        // Past the bound, nothing more is shown (review P65-C4).
        if self.work_left == 0 {
            return Kept::Omitted;
        }
        let t = line.trim_start();
        if (t.starts_with('{') || t.starts_with('['))
            && let Ok(v) = serde_json::from_str::<Value>(line)
        {
            self.charge(line.len());
            let mut dropped = 0;
            let kept = self.prune(v, &mut dropped);
            if self.work_left == 0 {
                return Kept::Omitted;
            }
            // The inspected value, never the line: a key given twice keeps
            // only its last value, and the line would show the others
            // (review P65-C1).
            return match kept {
                None => Kept::Omitted,
                Some(v) if dropped == 0 => Kept::Line(v.to_string().into()),
                Some(v) => Kept::Pruned(v.to_string(), dropped),
            };
        }
        if self.mentions_text(line) {
            Kept::Omitted
        } else {
            Kept::Line(line.into())
        }
    }

    /// `v` less what names a denylisted path: a string that does, an
    /// object with such a key or member, and so an array's entry holding
    /// one; `None` when `v` itself goes.
    fn prune(&mut self, v: Value, dropped: &mut usize) -> Option<Value> {
        match v {
            Value::String(s) => (!self.mentions_text(&s)).then_some(Value::String(s)),
            Value::Array(a) => Some(Value::Array(
                a.into_iter()
                    .filter_map(|x| {
                        let kept = self.prune(x, dropped);
                        *dropped += usize::from(kept.is_none());
                        kept
                    })
                    .collect(),
            )),
            Value::Object(o) => {
                let mut out = Map::new();
                for (k, x) in o {
                    if self.mentions_text(&k) {
                        return None;
                    }
                    out.insert(k, self.prune(x, dropped)?);
                }
                Some(Value::Object(out))
            }
            other => Some(other),
        }
    }

    /// Whether `text` names a denylisted path as written, with shell
    /// escapes removed (`Application\ Support`, review P65-C2), with JSON
    /// string escapes decoded, or with those decoded and then shell escapes
    /// removed. Each reading is its own candidate: `.\netrc` is `.netrc`
    /// to a shell but a newline to JSON (review P66-C1). A malformed `\u`
    /// escape counts as naming one.
    fn mentions_text(&mut self, text: &str) -> bool {
        if self.mentions(text) {
            return true;
        }
        if !text.contains('\\') {
            return false;
        }
        if self.mentions(&shell_unescaped(text)) {
            return true;
        }
        match json_unescaped(text) {
            Some(d) => {
                self.mentions(&d) || (d.contains('\\') && self.mentions(&shell_unescaped(&d)))
            }
            None => true,
        }
    }

    /// Whether `text` names a denylisted path; true once the work allowed
    /// is used up.
    fn mentions(&mut self, text: &str) -> bool {
        if self.work_left == 0 {
            return true;
        }
        if !text.contains('/') {
            return false;
        }
        let parts: Vec<&str> = text.split('/').collect();
        let mut segs = Vec::with_capacity(parts.len());
        for (i, s) in parts.iter().enumerate() {
            // `//` and `/./` name what `/` does (review P65-C2).
            if s.is_empty() || *s == "." {
                continue;
            }
            self.charge(s.len().min(2 * NAME_MAX));
            segs.push(Seg::new(s, i > 0, i + 1 < parts.len()));
        }
        let deny = self.deny;
        for j in 0..segs.len() {
            for pat in deny.patterns() {
                let k = pat.len();
                let hit = if k == 1 {
                    (segs[j].after_slash && self.ends(&segs[j], &pat[0]))
                        || (segs[j].before_slash && self.starts(&segs[j], &pat[0]))
                } else {
                    j + k <= segs.len()
                        && self.starts(&segs[j], &pat[0])
                        && (1..k - 1).all(|i| self.whole(&segs[j + i], &pat[i]))
                        && self.ends(&segs[j + k - 1], &pat[k - 1])
                };
                if hit || self.work_left == 0 {
                    return true;
                }
            }
        }
        false
    }

    fn charge(&mut self, n: usize) {
        self.work_left = self.work_left.saturating_sub(n);
    }

    /// `seg` is the name `pat` matches.
    fn whole(&mut self, seg: &Seg, pat: &str) -> bool {
        self.charge((seg.head.len() + 1) * pat.len());
        seg.whole && glob(pat, &seg.head)
    }

    /// A name `pat` matches begins `seg` and ends at its end or before a
    /// character that cannot be part of a plain name. A cut window's end
    /// counts as an end.
    fn ends(&mut self, seg: &Seg, pat: &str) -> bool {
        let w = seg.head.as_str();
        self.charge(w.len() + pat.len());
        let at =
            |e: usize| e > 0 && (e == w.len() || w[e..].chars().next().is_some_and(outside_name));
        if !pat.contains('*') {
            return w.starts_with(pat) && at(pat.len());
        }
        self.charge(w.len() * pat.len());
        glob_ends(pat.as_bytes(), w.as_bytes())
            .iter()
            .enumerate()
            .any(|(e, m)| *m && w.is_char_boundary(e) && at(e))
    }

    /// A name `pat` matches ends `seg` and begins at its start or after a
    /// character that cannot be part of a plain name. A cut window's start
    /// counts as a start.
    fn starts(&mut self, seg: &Seg, pat: &str) -> bool {
        let w = seg.tail.as_deref().unwrap_or(&seg.head);
        self.charge(w.len() + pat.len());
        let at = |b: usize| {
            b < w.len() && (b == 0 || w[..b].chars().next_back().is_some_and(outside_name))
        };
        if !pat.contains('*') {
            return w.ends_with(pat) && at(w.len() - pat.len());
        }
        self.charge(w.len() * pat.len());
        let pat: Vec<u8> = pat.bytes().rev().collect();
        let rev: Vec<u8> = w.bytes().rev().collect();
        glob_ends(&pat, &rev).iter().enumerate().any(|(r, m)| {
            let b = w.len() - r;
            *m && w.is_char_boundary(b) && at(b)
        })
    }
}

/// One `/`-separated segment of text. Its windows are cut from the text as
/// written, then lower-cased, since lower-casing can lengthen a name
/// beyond `NAME_MAX` bytes (review P65-C3).
struct Seg {
    /// The first `NAME_MAX` bytes, lower-cased.
    head: String,
    /// The last `NAME_MAX` bytes, lower-cased, if the segment is longer.
    tail: Option<String>,
    /// Whether the segment fits in `NAME_MAX` bytes, so may be one name.
    whole: bool,
    after_slash: bool,
    before_slash: bool,
}

impl Seg {
    fn new(s: &str, after_slash: bool, before_slash: bool) -> Seg {
        let whole = s.len() <= NAME_MAX;
        Seg {
            head: s[..floor_boundary(s, NAME_MAX)].to_lowercase(),
            tail: (!whole).then(|| s[ceil_boundary(s, s.len() - NAME_MAX)..].to_lowercase()),
            whole,
            after_slash,
            before_slash,
        }
    }
}

/// `text` with each backslash removed and the character after it kept, as
/// a shell reads an unquoted word.
fn shell_unescaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            out.extend(chars.next());
        } else {
            out.push(c);
        }
    }
    out
}

/// A character that cannot be part of a plain name, so may end or begin
/// one in text.
fn outside_name(c: char) -> bool {
    !(c.is_alphanumeric() || c == '_' || c == '-')
}

/// The largest character boundary of `s` at or below `i`.
fn floor_boundary(s: &str, i: usize) -> usize {
    let mut i = i.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// The smallest character boundary of `s` at or above `i`.
fn ceil_boundary(s: &str, i: usize) -> usize {
    let mut i = i.min(s.len());
    while !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

/// `text` with JSON string escapes decoded, surrogate pairs included;
/// `None` if a `\u` escape is malformed, which is not guessed at (review
/// P64-C1). Other backslashes are kept.
fn json_unescaped(text: &str) -> Option<String> {
    fn hex4(chars: &mut std::str::Chars<'_>) -> Option<u32> {
        let mut v = 0;
        for _ in 0..4 {
            v = v * 16 + chars.next()?.to_digit(16)?;
        }
        Some(v)
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('u') => {
                let hi = hex4(&mut chars)?;
                let c = if (0xD800..0xDC00).contains(&hi) {
                    if chars.next() != Some('\\') || chars.next() != Some('u') {
                        return None;
                    }
                    let lo = hex4(&mut chars)?;
                    if !(0xDC00..0xE000).contains(&lo) {
                        return None;
                    }
                    char::from_u32(0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00))?
                } else {
                    // A lone low surrogate is no character.
                    char::from_u32(hi)?
                };
                out.push(c);
            }
            Some('b') => out.push('\u{8}'),
            Some('f') => out.push('\u{c}'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some(e @ ('/' | '\\' | '"')) => out.push(e),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs() {
        assert!(glob("id_rsa*", "id_rsa"));
        assert!(glob("id_rsa*", "id_rsa.pub"));
        assert!(glob("*.pem", "server.pem"));
        assert!(!glob("*.pem", "server.pem.txt"));
        assert!(glob(".*_history", ".bash_history"));
        assert!(glob("*secret*", "my-secrets.yml"));
        assert!(!glob("*secret*", "README.md"));
        assert!(glob("a*b*c", "aXbYc"));
    }

    #[test]
    fn denylist_matches_component_runs() {
        let d = Denylist::new(&["opt/vault".into()]).unwrap();
        assert!(d.denies(Path::new("/home/u/.ssh/id_ed25519")));
        assert!(d.denies(Path::new("/etc/ssh/ssh_host_rsa_key")));
        assert!(d.denies(Path::new("/srv/app/.env")));
        assert!(d.denies(Path::new("/srv/app/.env.production")));
        assert!(d.denies(Path::new("/home/u/.config/gcloud/creds.db")));
        assert!(d.denies(Path::new("/opt/vault/data")));
        assert!(!d.denies(Path::new("/opt/app/package.json")));
        assert!(!d.denies(Path::new("/usr/local/lib/node_modules/npm")));
    }

    /// Review P64-C1: escapes decoded as JSON does, surrogate pairs and
    /// control escapes included; a malformed `\u` is not guessed at.
    #[test]
    fn json_escapes_decoded_strictly() {
        assert_eq!(
            json_unescaped(r"\/home\u002fu\/.netrc").as_deref(),
            Some("/home/u/.netrc")
        );
        assert_eq!(
            json_unescaped(r"\ud83d\ude00 a\tb\nc\\d \x").as_deref(),
            Some("\u{1F600} a\tb\nc\\d \\x")
        );
        for bad in [r"\u12G4", r"\u12", r"\ud83d", r"\ud83d\u0041", r"\ude00"] {
            assert_eq!(json_unescaped(bad), None, "{bad}");
        }
    }

    /// An owner's pattern beyond the Basic Multilingual Plane matches its
    /// surrogate-pair escape in text.
    #[test]
    fn escaped_text_matched_after_decoding() {
        let d = Denylist::new(&["\u{1F600}vault".into()]).unwrap();
        let mut f = OutputFilter {
            deny: &d,
            work_left: MATCH_WORK_MAX,
        };
        let line = r"x \/srv\/\ud83d\ude00vault\/a";
        assert!(!f.mentions(line), "not before decoding");
        assert!(f.mentions_text(line));
        assert!(!f.mentions_text(r"x \/srv\/\ud83d\ude01vault\/a"));
    }

    /// Review P65-C4: past the bound, a line is omitted however little it
    /// holds to inspect, including the line that reaches it.
    #[test]
    fn nothing_shown_past_the_work_bound() {
        let d = Denylist::new(&[]).unwrap();
        let mut f = OutputFilter {
            deny: &d,
            work_left: 1000,
        };
        assert!(matches!(f.line(&"/a".repeat(1000)), Kept::Omitted));
        assert_eq!(f.work_left, 0);
        for l in ["[1,2,[]]", "[true,null,{}]", "{}", "plain"] {
            assert!(matches!(f.line(l), Kept::Omitted), "{l}");
        }
        let mut f = OutputFilter {
            deny: &d,
            work_left: 5,
        };
        assert!(matches!(f.line("[1,2,3,4,5,6]"), Kept::Omitted));
    }

    #[test]
    fn globs_match_every_prefix_in_one_pass() {
        let ends = glob_ends(b"*.pem", b"a.pem.pem");
        let hits: Vec<usize> = (0..ends.len()).filter(|e| ends[*e]).collect();
        assert_eq!(hits, [5, 9]);
        assert!(glob("*a*a*a*a*b", &format!("{}b", "a".repeat(200))));
        assert!(!glob("*a*a*a*a*b", &"a".repeat(255)));
    }

    #[test]
    fn paths_must_be_plain() {
        for p in ["relative", "/a/../b", "/a/./b", "//a", "/a/", ""] {
            assert_eq!(plain(p), Err(ExploreError::BadPath), "{p}");
        }
        assert!(plain("/").is_ok());
        assert!(plain("/usr/local").is_ok());
    }
}
