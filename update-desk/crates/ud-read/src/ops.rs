//! The operations, on descriptors (DESIGN 3.7.0).

use std::ffi::CStr;
use std::io::Read;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};

use nix::errno::Errno;
use nix::fcntl::{AtFlags, OFlag, openat};
use nix::sys::stat::{FileStat, Mode, SFlag, fstat, fstatat};

use crate::{
    Entry, Extract, Failure, Field, Kind, Listing, Op, Outcome, Partial, Problem, Time, limits,
};

const DIR_FLAGS: OFlag = OFlag::O_RDONLY
    .union(OFlag::O_DIRECTORY)
    .union(OFlag::O_NOFOLLOW)
    .union(OFlag::O_CLOEXEC);

const FILE_FLAGS: OFlag = OFlag::O_RDONLY
    .union(OFlag::O_NOFOLLOW)
    .union(OFlag::O_NONBLOCK)
    .union(OFlag::O_CLOEXEC);

/// How directories on the way to an entry are opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Walk {
    /// `openat2` with `RESOLVE_BENEATH|RESOLVE_NO_SYMLINKS` on Linux; one
    /// component at a time elsewhere.
    Native,
    /// One component at a time, each `O_DIRECTORY|O_NOFOLLOW`, as the
    /// helper does where `openat2` is missing. Selectable so Linux tests
    /// cover it.
    PerComponent,
}

/// A point between two steps, where a test's hook may change the tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step<'a> {
    /// The entry at `path` is about to be opened, its parent already open.
    BeforeOpen { path: &'a str },
    /// A listing has `fstatat` the directory at `path` and is about to
    /// open it through the same directory descriptor.
    BeforeDescend { path: &'a str },
    /// A listing has read one name (not `.` or `..`) from the directory at
    /// `dir`, before deciding whether its budget admits it; tests count
    /// scan work with it (review P99-C1).
    NameRead { dir: &'a str },
}

fn failure(e: Errno) -> Failure {
    match e {
        Errno::ELOOP => Failure::Symlink,
        Errno::ENOENT => Failure::NotFound,
        Errno::ENOTDIR => Failure::NotADirectory,
        // A socket, or a device that will not open without blocking.
        Errno::ENXIO | Errno::EWOULDBLOCK => Failure::NotRegular,
        _ => Failure::Io,
    }
}

fn kind(st: &FileStat) -> Kind {
    let t = SFlag::from_bits_truncate(st.st_mode) & SFlag::S_IFMT;
    if t == SFlag::S_IFREG {
        Kind::File
    } else if t == SFlag::S_IFDIR {
        Kind::Dir
    } else if t == SFlag::S_IFLNK {
        Kind::Symlink
    } else {
        Kind::Other
    }
}

/// `stat` fields widened to `u64`/`i64`; their types differ by platform.
#[allow(clippy::unnecessary_cast, clippy::cast_sign_loss)]
fn entry(path: String, st: &FileStat) -> Entry {
    Entry {
        path,
        kind: kind(st),
        size: st.st_size.max(0) as u64,
        mtime: Time {
            sec: st.st_mtime as i64,
            nsec: st.st_mtime_nsec as i64,
        },
        ctime: Time {
            sec: st.st_ctime as i64,
            nsec: st.st_ctime_nsec as i64,
        },
        ino: st.st_ino as u64,
        dev: st.st_dev as u64,
        nlink: st.st_nlink as u64,
        uid: Some(st.st_uid as u32),
        gid: Some(st.st_gid as u32),
        mode: Some(st.st_mode as u32 & 0o7777),
    }
}

/// A capture pattern as [`crate::Extract::Capture`] allows it: at most
/// [`limits::PATTERN`] bytes, no control character, exactly one group,
/// and a small compiled size.
pub(crate) fn capture_regex(pattern: &str) -> Option<regex::Regex> {
    if pattern.len() > limits::PATTERN || pattern.chars().any(char::is_control) {
        return None;
    }
    let re = regex::RegexBuilder::new(pattern)
        .size_limit(1 << 20)
        .build()
        .ok()?;
    (re.captures_len() == 2).then_some(re)
}

/// The text an extraction returns: UTF-8 within [`limits::TEXT_OUT`].
fn text_out(bytes: &[u8]) -> Result<crate::Outcome, Failure> {
    let t = std::str::from_utf8(bytes).map_err(|_| Failure::Unparsable)?;
    if t.len() > limits::TEXT_OUT {
        return Err(Failure::TooLarge);
    }
    Ok(crate::Outcome::Text { text: t.to_owned() })
}

/// What `extract` takes from a file's `bytes` (an [`Op::Read`]'s
/// extraction, here once so that whoever read the bytes, this helper or
/// the root wrapper, PLAN Task 28 Part B2d's second slice, the same parse
/// gives the same answer).
pub fn extract_from(bytes: &[u8], extract: &Extract) -> Result<Outcome, Failure> {
    match extract {
        Extract::JsonPointers { pointers } => {
            let v: serde_json::Value =
                serde_json::from_slice(bytes).map_err(|_| Failure::Unparsable)?;
            Ok(Outcome::Fields {
                document: crate::JsonKind::of(&v),
                fields: pointers
                    .iter()
                    .map(|p| {
                        let at = v.pointer(p);
                        Field {
                            pointer: p.clone(),
                            present: at.is_some(),
                            value: at.cloned().unwrap_or(serde_json::Value::Null),
                        }
                    })
                    .collect(),
            })
        }
        Extract::FirstLine => {
            let line = bytes.split(|b| *b == b'\n').next().unwrap_or_default();
            text_out(line.strip_suffix(b"\r").unwrap_or(line))
        }
        Extract::Text => {
            let text = std::str::from_utf8(bytes).map_err(|_| Failure::Unparsable)?;
            Ok(crate::Outcome::Text {
                text: text.to_owned(),
            })
        }
        Extract::Capture { pattern } => {
            let re = capture_regex(pattern).ok_or(Failure::BadRequest)?;
            let text = std::str::from_utf8(bytes).map_err(|_| Failure::Unparsable)?;
            let m = re
                .captures(text)
                .and_then(|c| c.get(1))
                .ok_or(Failure::Unparsable)?;
            text_out(m.as_str().as_bytes())
        }
    }
}

fn identity(e: &Entry) -> (u64, u64) {
    (e.dev, e.ino)
}

/// Opens directory `name` in `at`; a link where it is is reported as one,
/// since `O_DIRECTORY` makes some systems say "not a directory".
fn open_dir_at(at: BorrowedFd<'_>, name: &str) -> Result<OwnedFd, Failure> {
    openat(at, name, DIR_FLAGS, Mode::empty()).map_err(|e| {
        if e == Errno::ENOTDIR
            && fstatat(at, name, AtFlags::AT_SYMLINK_NOFOLLOW)
                .is_ok_and(|st| kind(&st) == Kind::Symlink)
        {
            Failure::Symlink
        } else {
            failure(e)
        }
    })
}

fn slash() -> Result<OwnedFd, Failure> {
    nix::fcntl::open(
        "/",
        OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_CLOEXEC,
        Mode::empty(),
    )
    .map_err(failure)
}

/// The open root, and the file system it is on: nothing beneath it on
/// another is opened (review P248-C3, exploration's mount boundary).
pub(crate) struct Root {
    fd: OwnedFd,
    walk: Walk,
    /// The root's file system, when the request keeps to it.
    dev: Option<u64>,
}

impl Root {
    /// Opens `root`, an absolute path checked by `valid_root`, with no
    /// symbolic link in any component.
    pub(crate) fn open(root: &str, walk: Walk, one_fs: bool) -> Result<Root, Failure> {
        let below = root.trim_start_matches('/');
        // The way to the root may cross mounts; beneath it nothing does.
        let fd = if below.is_empty() {
            slash()?
        } else {
            open_dirs(slash()?.as_fd(), below, walk, None)?
        };
        let dev = if one_fs {
            Some(fstat(&fd).map_err(failure)?.st_dev as u64)
        } else {
            None
        };
        Ok(Root { fd, walk, dev })
    }

    /// `Ok` when the root keeps to no file system, or `st_dev` is its.
    fn on_root_fs(&self, st_dev: u64) -> Result<(), Failure> {
        match self.dev {
            Some(d) if d != st_dev => Err(Failure::OtherFilesystem),
            _ => Ok(()),
        }
    }

    /// Opens the last component `name` of an operation's path in `parent`
    /// with `flags`. When the root keeps to its file system it is opened
    /// as exploration opens it (review P250-C3): on Linux, `openat2` with
    /// `RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS | RESOLVE_NO_XDEV`, so a
    /// mount on the last component, a same-device bind mount included, is
    /// refused; elsewhere `openat` and a device comparison, exploration's
    /// walk there.
    fn open_last(&self, parent: &OwnedFd, name: &str, flags: OFlag) -> Result<OwnedFd, Failure> {
        #[cfg(target_os = "linux")]
        if self.dev.is_some() {
            use nix::fcntl::{OpenHow, ResolveFlag, openat2};
            let how = OpenHow::new().flags(flags).resolve(
                ResolveFlag::RESOLVE_BENEATH
                    | ResolveFlag::RESOLVE_NO_SYMLINKS
                    | ResolveFlag::RESOLVE_NO_XDEV,
            );
            return openat2(parent.as_fd(), name, how).map_err(|e| match e {
                Errno::EXDEV => Failure::OtherFilesystem,
                e => failure(e),
            });
        }
        let fd = openat(parent, name, flags, Mode::empty()).map_err(failure)?;
        self.same_fs(&fd)?;
        Ok(fd)
    }

    /// `Ok` when `fd` is on the root's file system, if it keeps to one.
    fn same_fs(&self, fd: &OwnedFd) -> Result<(), Failure> {
        if self.dev.is_none() {
            return Ok(());
        }
        self.on_root_fs(fstat(fd).map_err(failure)?.st_dev as u64)
    }

    /// The directory holding `path`, and `path`'s last component; `None`
    /// for the root itself.
    fn parent<'p>(&self, path: &'p str) -> Result<(OwnedFd, Option<&'p str>), Failure> {
        let dup = || openat(self.fd.as_fd(), ".", DIR_FLAGS, Mode::empty()).map_err(failure);
        match path.rsplit_once('/') {
            _ if path.is_empty() => Ok((dup()?, None)),
            None => Ok((dup()?, Some(path))),
            Some((dirs, name)) => Ok((
                open_dirs(self.fd.as_fd(), dirs, self.walk, self.dev)?,
                Some(name),
            )),
        }
    }

    pub(crate) fn run(&self, op: &Op, hook: &dyn Fn(&crate::Step<'_>)) -> Result<Outcome, Failure> {
        match op {
            Op::Enumerate {
                path,
                depth,
                per_dir_cap,
                total_cap,
            } => {
                let dir = match self.parent(path)? {
                    (fd, None) => fd,
                    (parent, Some(name)) if self.dev.is_some() => {
                        hook(&Step::BeforeOpen { path });
                        self.open_last(&parent, name, DIR_FLAGS)?
                    }
                    (parent, Some(name)) => {
                        hook(&Step::BeforeOpen { path });
                        open_dir_at(parent.as_fd(), name)?
                    }
                };
                self.same_fs(&dir)?;
                let mut out = Listing {
                    entries: Vec::new(),
                    partial: Vec::new(),
                    capped: false,
                };
                let caps = Caps {
                    per_dir: *per_dir_cap,
                    total: (*total_cap).min(limits::ENTRIES),
                };
                let mut budget = u64::from(caps.total);
                list(
                    &dir,
                    path,
                    *depth,
                    caps,
                    &mut out,
                    &mut budget,
                    self.dev,
                    hook,
                );
                Ok(Outcome::Listing(out))
            }
            Op::Stat { path } => match self.parent(path)? {
                (fd, None) => Ok(Outcome::Entry(entry(
                    String::new(),
                    &fstat(&fd).map_err(failure)?,
                ))),
                // Review P250-C3: the entry itself, a mount point or a
                // same-device bind mount included, is checked as it is
                // reached (an `O_PATH` open, which reads nothing). Linux
                // only (review P252-C3): elsewhere the device comparison
                // below is exploration's check there.
                #[cfg(target_os = "linux")]
                (parent, Some(name)) if self.dev.is_some() => {
                    let fd = self.open_last(
                        &parent,
                        name,
                        OFlag::O_PATH | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                    )?;
                    let st = fstat(&fd).map_err(failure)?;
                    Ok(Outcome::Entry(entry(path.clone(), &st)))
                }
                (parent, Some(name)) => {
                    let st =
                        fstatat(&parent, name, AtFlags::AT_SYMLINK_NOFOLLOW).map_err(failure)?;
                    self.on_root_fs(st.st_dev as u64)?;
                    Ok(Outcome::Entry(entry(path.clone(), &st)))
                }
            },
            Op::Readlink { path } => {
                let (parent, Some(name)) = self.parent(path)? else {
                    return Err(Failure::NotASymlink);
                };
                let text = nix::fcntl::readlinkat(&parent, name).map_err(|e| match e {
                    Errno::EINVAL => Failure::NotASymlink,
                    e => failure(e),
                })?;
                let text = text.into_string().map_err(|_| Failure::Unparsable)?;
                if text.len() > limits::LINK {
                    return Err(Failure::TooLarge);
                }
                Ok(Outcome::Link { target: text })
            }
            Op::Read { path, cap, extract } => {
                let bytes = self.read(path, *cap, hook)?;
                extract_from(&bytes, extract)
            }
            Op::Contains { path, cap, needle } => {
                let bytes = self.read(path, *cap, hook)?;
                let n = needle.as_bytes();
                Ok(Outcome::Contains {
                    found: bytes.windows(n.len()).any(|w| w == n),
                })
            }
            Op::FirstLine { path, read, line } => {
                let (file, _) = self.open_regular(path, hook)?;
                let mut bytes = Vec::new();
                file.take(*read)
                    .read_to_end(&mut bytes)
                    .map_err(|_| Failure::Io)?;
                let l = line.as_bytes();
                Ok(Outcome::FirstLine {
                    matches: bytes.starts_with(l)
                        && matches!(bytes.get(l.len()), None | Some(b'\n')),
                })
            }
        }
    }

    /// A regular file with one link, checked on its own descriptor before
    /// any byte is read.
    fn open_regular(
        &self,
        path: &str,
        hook: &dyn Fn(&Step<'_>),
    ) -> Result<(std::fs::File, Entry), Failure> {
        let (parent, Some(name)) = self.parent(path)? else {
            return Err(Failure::NotRegular);
        };
        hook(&Step::BeforeOpen { path });
        let fd = self.open_last(&parent, name, FILE_FLAGS)?;
        let st = fstat(&fd).map_err(failure)?;
        let e = entry(String::new(), &st);
        if e.kind != Kind::File {
            return Err(Failure::NotRegular);
        }
        if e.nlink != 1 {
            return Err(Failure::Linked);
        }
        Ok((std::fs::File::from(fd), e))
    }

    /// A regular file with one link, of at most `cap` bytes, checked on
    /// its own descriptor before any byte is read.
    fn read(&self, path: &str, cap: u64, hook: &dyn Fn(&Step<'_>)) -> Result<Vec<u8>, Failure> {
        let (file, e) = self.open_regular(path, hook)?;
        if e.size > cap {
            return Err(Failure::TooLarge);
        }
        // One byte more than the cap shows a file that grew meanwhile.
        let mut bytes = Vec::new();
        file.take(cap + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| Failure::Io)?;
        if bytes.len() as u64 > cap {
            return Err(Failure::TooLarge);
        }
        Ok(bytes)
    }
}

/// Opens the directories of `dirs` (relative, checked) beneath `at`. With
/// `dev`, every directory on the way must be on that file system, as
/// exploration's walk requires (`RESOLVE_NO_XDEV`, or a device comparison
/// one component at a time; review P248-C3).
fn open_dirs(
    at: BorrowedFd<'_>,
    dirs: &str,
    walk: Walk,
    dev: Option<u64>,
) -> Result<OwnedFd, Failure> {
    // Kept to a file system, Linux walks as exploration does, with
    // `openat2` whatever the selected walk (review P250-C3): a per-component
    // walk compares devices, which a same-device bind mount passes.
    #[cfg(target_os = "linux")]
    if walk == Walk::Native || dev.is_some() {
        use nix::fcntl::{OpenHow, ResolveFlag, openat2};
        let mut resolve = ResolveFlag::RESOLVE_BENEATH | ResolveFlag::RESOLVE_NO_SYMLINKS;
        if dev.is_some() {
            resolve |= ResolveFlag::RESOLVE_NO_XDEV;
        }
        let how = OpenHow::new().flags(DIR_FLAGS).resolve(resolve);
        return match openat2(at, dirs, how) {
            // `O_DIRECTORY` makes a link in the last place read as "not a
            // directory": the walk below words the failure exactly.
            Err(Errno::ENOTDIR) => open_each(at, dirs, dev),
            // A kernel before `openat2` (5.6): the walk this helper uses
            // where `openat2` is missing; but a walk kept to a file system
            // is refused there, as exploration's is.
            Err(Errno::ENOSYS) if dev.is_some() => Err(Failure::Io),
            Err(Errno::ENOSYS) => open_each(at, dirs, dev),
            Err(Errno::EXDEV) if dev.is_some() => Err(Failure::OtherFilesystem),
            r => r.map_err(failure),
        };
    }
    #[cfg(not(target_os = "linux"))]
    let _ = walk;
    open_each(at, dirs, dev)
}

/// [`open_dirs`] one `O_NOFOLLOW` component at a time, comparing devices
/// with `dev`.
fn open_each(at: BorrowedFd<'_>, dirs: &str, dev: Option<u64>) -> Result<OwnedFd, Failure> {
    let mut cur: Option<OwnedFd> = None;
    for c in dirs.split('/') {
        let next = open_dir_at(cur.as_ref().map_or(at, AsFd::as_fd), c)?;
        if let Some(dev) = dev
            && fstat(&next).map_err(failure)?.st_dev as u64 != dev
        {
            return Err(Failure::OtherFilesystem);
        }
        cur = Some(next);
    }
    cur.ok_or(Failure::BadRequest)
}

#[derive(Clone, Copy)]
struct Caps {
    per_dir: u32,
    total: u32,
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    }
}

/// Opens directory `name` in `dir` to list it; when the listing keeps to
/// a file system, on Linux, with `RESOLVE_NO_XDEV`, so a same-device bind
/// mount is not entered either (review P250-C3).
fn descend_open(dir: &OwnedFd, name: &str, dev: Option<u64>) -> Result<OwnedFd, Errno> {
    #[cfg(target_os = "linux")]
    if dev.is_some() {
        use nix::fcntl::{OpenHow, ResolveFlag, openat2};
        let how = OpenHow::new().flags(DIR_FLAGS).resolve(
            ResolveFlag::RESOLVE_BENEATH
                | ResolveFlag::RESOLVE_NO_SYMLINKS
                | ResolveFlag::RESOLVE_NO_XDEV,
        );
        return openat2(dir.as_fd(), name, how);
    }
    let _ = dev;
    openat(dir, name, DIR_FLAGS, Mode::empty())
}

/// Marks the listing partial at `path`; past [`limits::PARTIALS`] marks it
/// capped instead.
fn mark(out: &mut Listing, path: &str, problem: Problem) {
    if out.partial.len() >= limits::PARTIALS {
        out.capped = true;
    } else {
        out.partial.push(Partial {
            path: path.to_owned(),
            problem,
        });
    }
}

/// Lists `dir` (shown as `rel`) into `out`; `false` once the listing's
/// total or its scan budget is used up, so nothing more is scanned.
#[allow(clippy::too_many_arguments)]
fn list(
    dir: &OwnedFd,
    rel: &str,
    depth: u32,
    caps: Caps,
    out: &mut Listing,
    budget: &mut u64,
    dev: Option<u64>,
    hook: &dyn Fn(&Step<'_>),
) -> bool {
    // What this directory's scan may meet: its own cap and what is left
    // of `budget`, the names the whole listing may still meet. Every name
    // met uses it up, valid or not, whatever then happens to it (reviews
    // P97-C3, P98-C1).
    let room = u64::from(caps.per_dir).min(*budget);
    let mut met: u64 = 0;
    let mut bad = false;
    let mut names: Vec<String> = Vec::new();
    let mut over = false;
    match nix::dir::Dir::openat(
        dir,
        ".",
        OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_CLOEXEC,
        Mode::empty(),
    ) {
        Err(_) => {
            mark(out, rel, Problem::Unreadable);
            return true;
        }
        Ok(mut d) => {
            for e in d.iter() {
                let Ok(e) = e else {
                    mark(out, rel, Problem::Unreadable);
                    break;
                };
                let n: &CStr = e.file_name();
                let n = n.to_bytes();
                if n == b"." || n == b".." {
                    continue;
                }
                hook(&Step::NameRead { dir: rel });
                if met >= room {
                    over = true;
                    break;
                }
                met += 1;
                *budget -= 1;
                match std::str::from_utf8(n) {
                    Ok(n) => names.push(n.to_owned()),
                    Err(_) => bad = true,
                }
            }
        }
    }
    names.sort();
    if bad {
        mark(out, rel, Problem::BadName);
    }
    // A probe found more names than were admitted. If this directory's
    // own cap admitted them all, the directory is marked. If the
    // listing's budget is used up, whether or not the cap also was, the
    // listing is capped and nothing more is scanned (review P100-C1).
    if over && room == u64::from(caps.per_dir) {
        mark(out, rel, Problem::Capped);
    }
    let exhausted = over && *budget == 0;
    if exhausted {
        out.capped = true;
    }
    for name in names {
        if out.entries.len() as u64 >= u64::from(caps.total) {
            out.capped = true;
            return false;
        }
        let path = join(rel, &name);
        let st = match fstatat(dir, name.as_str(), AtFlags::AT_SYMLINK_NOFOLLOW) {
            Ok(st) => st,
            Err(_) => {
                mark(out, &path, Problem::Unreadable);
                continue;
            }
        };
        let e = entry(path.clone(), &st);
        // A mount point is listed, as exploration lists it, and never
        // entered (review P248-C3).
        let descend =
            e.kind == Kind::Dir && depth > 0 && !exhausted && dev.is_none_or(|d| e.dev == d);
        let id = identity(&e);
        out.entries.push(e);
        if !descend {
            continue;
        }
        hook(&Step::BeforeDescend { path: &path });
        let sub = match descend_open(dir, name.as_str(), dev) {
            Ok(fd) => fd,
            Err(e) => {
                let problem = match e {
                    Errno::ELOOP | Errno::ENOTDIR | Errno::ENOENT => Problem::TypeChanged,
                    _ => Problem::Unreadable,
                };
                mark(out, &path, problem);
                continue;
            }
        };
        let same = fstat(&sub).is_ok_and(|st| identity(&entry(String::new(), &st)) == id);
        if !same {
            mark(out, &path, Problem::TypeChanged);
            continue;
        }
        if !list(&sub, &path, depth - 1, caps, out, budget, dev, hook) {
            return false;
        }
    }
    !exhausted
}
