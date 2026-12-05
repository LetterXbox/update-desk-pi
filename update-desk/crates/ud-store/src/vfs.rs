//! The desk's SQLite VFS (DESIGN 5.7): every database file is reached
//! through the held state-root descriptor, never by the root's name.
//!
//! The bundled SQLite resolves each symbolic link in a database name, so
//! `/proc/self/fd/<root>/desk.db` alone would still be opened by the
//! directory's current name. This module therefore:
//! - registers a VFS, `update-desk`, that delegates to the `unix` VFS but
//!   keeps `/proc/self/fd/<root>/<name>` unchanged (`xFullPathname`) and
//!   refuses unnamed temporary files (`xOpen`);
//! - replaces the `unix` VFS's path-based system calls, once per process.
//!   Paths outside `/proc/self/fd/` go to the original call. Paths under
//!   it are looked up in a process-wide registry of roots, and act on the
//!   held descriptor (`openat` with `O_NOFOLLOW`, `fstatat`, `faccessat`,
//!   `unlinkat`, and `openat(root, ".")` for the directory fsync).
//!
//! What it guarantees (review P92-C1): calls reach only registered roots,
//! through their held descriptors, and only the names authorized for each.
//! It does not separate connections: the hooks receive none.
//!
//! This is the only module of the store that uses `unsafe`.
#![allow(unsafe_code)]

use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_int};
use std::os::fd::{AsRawFd, BorrowedFd, RawFd};
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock};

use nix::libc;
use rusqlite::ffi;

/// The registered VFS's name.
pub(crate) const VFS_NAME: &str = "update-desk";
const VFS_NAME_C: &CStr = c"update-desk";
const PREFIX: &[u8] = b"/proc/self/fd/";
/// Side files the `unix` VFS names by adding a suffix to the main name.
const SUFFIXES: [&[u8]; 3] = [b"-wal", b"-shm", b"-journal"];

// ---------------------------------------------------------------------
// The root registry.

struct Root {
    dev: u64,
    ino: u64,
    /// Authorized basenames, each counted by its open reservations.
    names: HashMap<String, usize>,
}

static REGISTRY: LazyLock<Mutex<HashMap<RawFd, Root>>> = LazyLock::new(Mutex::default);

fn registry() -> MutexGuard<'static, HashMap<RawFd, Root>> {
    // The hooks must never panic across the FFI boundary.
    REGISTRY.lock().unwrap_or_else(|p| p.into_inner())
}

fn dev_ino(fd: RawFd) -> Option<(u64, u64)> {
    // SAFETY: `fd` is only inspected; a closed or reused number fails or
    // shows another identity.
    let fd = unsafe { BorrowedFd::borrow_raw(fd) };
    nix::sys::stat::fstat(fd).ok().map(|s| (s.st_dev, s.st_ino))
}

/// A registered root. The caller keeps its descriptor open until
/// [`RootRegistration::release`] says it may close it.
#[derive(Debug)]
pub(crate) struct RootRegistration {
    fd: RawFd,
}

impl RootRegistration {
    /// Registers `fd`, a held directory descriptor.
    pub(crate) fn new(fd: BorrowedFd<'_>) -> std::io::Result<RootRegistration> {
        let raw = fd.as_raw_fd();
        let (dev, ino) = dev_ino(raw).ok_or_else(std::io::Error::last_os_error)?;
        let mut r = registry();
        if r.contains_key(&raw) {
            return Err(std::io::Error::other("descriptor already registered"));
        }
        r.insert(
            raw,
            Root {
                dev,
                ino,
                names: HashMap::new(),
            },
        );
        Ok(RootRegistration { fd: raw })
    }

    /// The path SQLite is given for `name` in this root.
    pub(crate) fn path(&self, name: &str) -> String {
        format!("/proc/self/fd/{}/{name}", self.fd)
    }

    /// Authorizes `name` until the guard is dropped. Take it **before**
    /// opening a connection, and drop it only after the connection closed
    /// (review P93-C1).
    pub(crate) fn reserve(&self, name: &str) -> NameGuard {
        if let Some(root) = registry().get_mut(&self.fd) {
            *root.names.entry(name.to_owned()).or_insert(0) += 1;
        }
        NameGuard {
            fd: self.fd,
            name: name.to_owned(),
        }
    }

    /// Removes the entry if no name is reserved any more. Returns whether
    /// it was removed; only then may the descriptor be closed.
    pub(crate) fn release(self) -> bool {
        let mut r = registry();
        let unused = r
            .get(&self.fd)
            .is_none_or(|root| root.names.values().all(|n| *n == 0));
        if unused {
            r.remove(&self.fd);
        }
        unused
    }
}

/// A reserved name; see [`RootRegistration::reserve`].
#[derive(Debug)]
pub(crate) struct NameGuard {
    fd: RawFd,
    name: String,
}

impl Drop for NameGuard {
    fn drop(&mut self) {
        if let Some(root) = registry().get_mut(&self.fd)
            && let Some(n) = root.names.get_mut(&self.name)
        {
            *n = n.saturating_sub(1);
            if *n == 0 {
                root.names.remove(&self.name);
            }
        }
    }
}

/// How a path is handled.
enum Route {
    /// Not under `/proc/self/fd/`: the original system call.
    Outside,
    /// Under it, but not a registered root and authorized name.
    Refused,
    /// The root's descriptor and the basename to use relative to it.
    Inside(RawFd, CString),
}

/// Parses `/proc/self/fd/<n>/<basename>`. A side-file suffix is removed
/// once before the name is checked.
fn route(path: *const c_char) -> Route {
    if path.is_null() {
        return Route::Outside;
    }
    // SAFETY: SQLite passes NUL-terminated strings.
    let bytes = unsafe { CStr::from_ptr(path) }.to_bytes();
    let Some(rest) = bytes.strip_prefix(PREFIX) else {
        return Route::Outside;
    };
    let Some(slash) = rest.iter().position(|b| *b == b'/') else {
        return Route::Refused;
    };
    let (num, name) = (&rest[..slash], &rest[slash + 1..]);
    if num.is_empty() || !num.iter().all(u8::is_ascii_digit) {
        return Route::Refused;
    }
    let Some(fd) = std::str::from_utf8(num)
        .ok()
        .and_then(|s| s.parse::<RawFd>().ok())
    else {
        return Route::Refused;
    };
    if name.is_empty() || name.contains(&b'/') || name == b"." || name == b".." {
        return Route::Refused;
    }
    let base = SUFFIXES
        .iter()
        .find_map(|s| name.strip_suffix(*s))
        .unwrap_or(name);
    let Ok(base) = std::str::from_utf8(base) else {
        return Route::Refused;
    };
    let r = registry();
    let Some(root) = r.get(&fd) else {
        return Route::Refused;
    };
    if !root.names.get(base).is_some_and(|n| *n > 0) {
        return Route::Refused;
    }
    // A reused descriptor number shows another identity.
    if dev_ino(fd) != Some((root.dev, root.ino)) {
        return Route::Refused;
    }
    match CString::new(name) {
        Ok(c) => Route::Inside(fd, c),
        Err(_) => Route::Refused,
    }
}

/// [`route`], recorded in the test log.
fn routed(call: &'static str, path: *const c_char) -> Route {
    let r = route(path);
    #[cfg(test)]
    log::record(call, path, &r);
    #[cfg(not(test))]
    let _ = call;
    r
}

/// A log of routed calls, for the crate's own tests: which root each
/// call acted on. Entries are keyed by the root's device and inode, so
/// tests running at once do not mix.
#[cfg(test)]
pub(crate) mod log {
    use super::*;

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) struct Call {
        pub call: &'static str,
        /// The root acted on; `None` when refused.
        pub root: Option<(u64, u64)>,
        /// The path as SQLite gave it.
        pub path: String,
    }

    static LOG: LazyLock<Mutex<Vec<Call>>> = LazyLock::new(Mutex::default);

    pub(super) fn record(call: &'static str, path: *const c_char, r: &Route) {
        if path.is_null() {
            return;
        }
        // SAFETY: as in `route`.
        let p = unsafe { CStr::from_ptr(path) }
            .to_string_lossy()
            .into_owned();
        let root = match r {
            Route::Outside => return,
            Route::Refused => None,
            Route::Inside(fd, _) => dev_ino(*fd),
        };
        LOG.lock().unwrap_or_else(|p| p.into_inner()).push(Call {
            call,
            root,
            path: p,
        });
    }

    /// Calls since now whose path names the root `fd`, or that `fd`'s
    /// identity acted on.
    pub(crate) fn mark() -> usize {
        LOG.lock().unwrap_or_else(|p| p.into_inner()).len()
    }

    pub(crate) fn since(mark: usize) -> Vec<Call> {
        LOG.lock().unwrap_or_else(|p| p.into_inner())[mark..].to_vec()
    }
}

/// Whether `path` names an authorized main database name (no suffix).
fn authorized_main(path: *const c_char) -> bool {
    // SAFETY: as in `route`.
    let bytes = unsafe { CStr::from_ptr(path) }.to_bytes();
    if SUFFIXES.iter().any(|s| bytes.ends_with(s)) {
        return false;
    }
    matches!(route(path), Route::Inside(..))
}

fn fail(errno: c_int) -> c_int {
    // SAFETY: the thread's errno.
    unsafe { *libc::__errno_location() = errno };
    -1
}

// ---------------------------------------------------------------------
// The replaced system calls. Their C signatures are those of the `unix`
// VFS's `aSyscall` casts in the bundled sqlite3.c (3.53.2).

type OpenFn = unsafe extern "C" fn(*const c_char, c_int, c_int) -> c_int;
type AccessFn = unsafe extern "C" fn(*const c_char, c_int) -> c_int;
type StatFn = unsafe extern "C" fn(*const c_char, *mut libc::stat) -> c_int;
type UnlinkFn = unsafe extern "C" fn(*const c_char) -> c_int;
type OpenDirFn = unsafe extern "C" fn(*const c_char, *mut c_int) -> c_int;
type MkdirFn = unsafe extern "C" fn(*const c_char, libc::mode_t) -> c_int;
type ReadlinkFn = unsafe extern "C" fn(*const c_char, *mut c_char, libc::size_t) -> libc::ssize_t;

struct Originals {
    open: OpenFn,
    access: AccessFn,
    stat: StatFn,
    lstat: StatFn,
    unlink: UnlinkFn,
    open_directory: OpenDirFn,
    mkdir: MkdirFn,
    rmdir: UnlinkFn,
    readlink: ReadlinkFn,
    /// The `unix` VFS's own `xOpen`, and the VFS itself.
    x_open: XOpenFn,
    unix: usize,
}

type XOpenFn = unsafe extern "C" fn(
    *mut ffi::sqlite3_vfs,
    ffi::sqlite3_filename,
    *mut ffi::sqlite3_file,
    c_int,
    *mut c_int,
) -> c_int;

static ORIGINALS: OnceLock<Originals> = OnceLock::new();

fn originals() -> &'static Originals {
    // Hooks are installed only after the originals are saved.
    ORIGINALS
        .get()
        .expect("vfs originals saved before installation")
}

unsafe extern "C" fn hook_open(path: *const c_char, flags: c_int, mode: c_int) -> c_int {
    match routed("open", path) {
        // SAFETY: the saved original, with the caller's arguments.
        Route::Outside => unsafe { (originals().open)(path, flags, mode) },
        Route::Refused => fail(libc::EACCES),
        // SAFETY: a registered, identity-checked directory descriptor.
        Route::Inside(fd, name) => unsafe {
            libc::openat(
                fd,
                name.as_ptr(),
                flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                mode as libc::c_uint,
            )
        },
    }
}

unsafe extern "C" fn hook_access(path: *const c_char, mode: c_int) -> c_int {
    match routed("access", path) {
        // SAFETY: as in `hook_open`.
        Route::Outside => unsafe { (originals().access)(path, mode) },
        Route::Refused => fail(libc::EACCES),
        Route::Inside(fd, name) => unsafe {
            libc::faccessat(fd, name.as_ptr(), mode, libc::AT_SYMLINK_NOFOLLOW)
        },
    }
}

fn stat_at(fd: RawFd, name: &CStr, buf: *mut libc::stat) -> c_int {
    // SAFETY: SQLite passes a valid `struct stat` buffer.
    unsafe { libc::fstatat(fd, name.as_ptr(), buf, libc::AT_SYMLINK_NOFOLLOW) }
}

unsafe extern "C" fn hook_stat(path: *const c_char, buf: *mut libc::stat) -> c_int {
    match routed("stat", path) {
        // SAFETY: as in `hook_open`.
        Route::Outside => unsafe { (originals().stat)(path, buf) },
        Route::Refused => fail(libc::EACCES),
        Route::Inside(fd, name) => stat_at(fd, &name, buf),
    }
}

unsafe extern "C" fn hook_lstat(path: *const c_char, buf: *mut libc::stat) -> c_int {
    match routed("lstat", path) {
        // SAFETY: as in `hook_open`.
        Route::Outside => unsafe { (originals().lstat)(path, buf) },
        Route::Refused => fail(libc::EACCES),
        Route::Inside(fd, name) => stat_at(fd, &name, buf),
    }
}

unsafe extern "C" fn hook_unlink(path: *const c_char) -> c_int {
    match routed("unlink", path) {
        // SAFETY: as in `hook_open`.
        Route::Outside => unsafe { (originals().unlink)(path) },
        Route::Refused => fail(libc::EACCES),
        Route::Inside(fd, name) => unsafe { libc::unlinkat(fd, name.as_ptr(), 0) },
    }
}

/// Opens the directory holding the file `path`, for its fsync. Returns an
/// SQLite result code, as the original does.
unsafe extern "C" fn hook_open_directory(path: *const c_char, out: *mut c_int) -> c_int {
    match routed("openDirectory", path) {
        // SAFETY: as in `hook_open`.
        Route::Outside => unsafe { (originals().open_directory)(path, out) },
        Route::Refused => {
            // SAFETY: SQLite passes a valid out pointer.
            unsafe { *out = -1 };
            ffi::SQLITE_CANTOPEN
        }
        Route::Inside(fd, _) => {
            // SAFETY: a registered, identity-checked directory descriptor.
            let d = unsafe {
                libc::openat(
                    fd,
                    c".".as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
                )
            };
            // SAFETY: as above.
            unsafe { *out = d };
            if d >= 0 {
                ffi::SQLITE_OK
            } else {
                ffi::SQLITE_CANTOPEN
            }
        }
    }
}

unsafe extern "C" fn hook_mkdir(path: *const c_char, mode: libc::mode_t) -> c_int {
    match routed("mkdir", path) {
        // SAFETY: as in `hook_open`.
        Route::Outside => unsafe { (originals().mkdir)(path, mode) },
        _ => fail(libc::EACCES),
    }
}

unsafe extern "C" fn hook_rmdir(path: *const c_char) -> c_int {
    match routed("rmdir", path) {
        // SAFETY: as in `hook_open`.
        Route::Outside => unsafe { (originals().rmdir)(path) },
        _ => fail(libc::EACCES),
    }
}

unsafe extern "C" fn hook_readlink(
    path: *const c_char,
    buf: *mut c_char,
    len: libc::size_t,
) -> libc::ssize_t {
    match routed("readlink", path) {
        // SAFETY: as in `hook_open`.
        Route::Outside => unsafe { (originals().readlink)(path, buf, len) },
        _ => fail(libc::EACCES) as libc::ssize_t,
    }
}

// ---------------------------------------------------------------------
// The VFS.

unsafe extern "C" fn x_full_pathname(
    _vfs: *mut ffi::sqlite3_vfs,
    name: *const c_char,
    n_out: c_int,
    out: *mut c_char,
) -> c_int {
    if name.is_null() || !authorized_main(name) {
        return ffi::SQLITE_CANTOPEN;
    }
    // SAFETY: NUL-terminated input; `out` holds `n_out` bytes.
    let bytes = unsafe { CStr::from_ptr(name) }.to_bytes_with_nul();
    if bytes.len() > usize::try_from(n_out).unwrap_or(0) {
        return ffi::SQLITE_CANTOPEN;
    }
    // SAFETY: lengths checked above; the buffers do not overlap.
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr().cast(), out, bytes.len()) };
    ffi::SQLITE_OK
}

unsafe extern "C" fn x_open(
    _vfs: *mut ffi::sqlite3_vfs,
    name: ffi::sqlite3_filename,
    file: *mut ffi::sqlite3_file,
    flags: c_int,
    out_flags: *mut c_int,
) -> c_int {
    // No unnamed temporary files: every connection uses
    // `temp_store=MEMORY`.
    if name.is_null() {
        return ffi::SQLITE_CANTOPEN;
    }
    let o = originals();
    // SAFETY: SQLite gives a buffer of our `szOsFile`, which holds the
    // wrapper and the `unix` file after it.
    #[cfg(any(test, feature = "test-faults"))]
    unsafe {
        wrap::open(o, name, file, flags, out_flags)
    }
    // The name is passed unchanged: URI parameters follow its NUL.
    // SAFETY: the `unix` VFS with SQLite's own arguments.
    #[cfg(not(any(test, feature = "test-faults")))]
    unsafe {
        (o.x_open)(
            o.unix as *mut ffi::sqlite3_vfs,
            name,
            file,
            flags,
            out_flags,
        )
    }
}

/// Test builds only: every file the VFS opens is wrapped, so a test can
/// hold, fail or count its writes and syncs (DESIGN 5.7, review P92-C4).
/// `fsync` is not a replaceable system call in the `unix` VFS (3.53.2's
/// `unixSync` calls it directly), so this is where faults are injected.
#[cfg(any(test, feature = "test-faults"))]
mod wrap {
    use super::*;
    use crate::faults;

    #[repr(C)]
    struct File {
        base: ffi::sqlite3_file,
        inner: *mut ffi::sqlite3_file,
        /// The root the file is in, for the faults armed on it.
        root: Option<(u64, u64)>,
    }

    /// The wrapper's size, rounded so the `unix` file after it is aligned.
    pub(super) const HEADER: usize = (std::mem::size_of::<File>() + 15) & !15;

    /// # Safety
    /// `file` is a buffer of our `szOsFile` from SQLite.
    pub(super) unsafe fn open(
        o: &Originals,
        name: ffi::sqlite3_filename,
        file: *mut ffi::sqlite3_file,
        flags: c_int,
        out_flags: *mut c_int,
    ) -> c_int {
        let w = file.cast::<File>();
        // SAFETY: inside the buffer, after the header.
        let inner = unsafe { file.cast::<u8>().add(HEADER) }.cast::<ffi::sqlite3_file>();
        let root = match route(name) {
            Route::Inside(fd, _) => dev_ino(fd),
            _ => None,
        };
        // SAFETY: writing the header of our own buffer.
        unsafe {
            (*w).base.pMethods = std::ptr::null();
            (*w).inner = inner;
            (*w).root = root;
        }
        // SAFETY: the `unix` VFS opens its file in the rest of the buffer.
        let rc = unsafe {
            (o.x_open)(
                o.unix as *mut ffi::sqlite3_vfs,
                name,
                inner,
                flags,
                out_flags,
            )
        };
        // SAFETY: as above.
        unsafe {
            if rc == ffi::SQLITE_OK && !(*inner).pMethods.is_null() {
                (*w).base.pMethods = &METHODS;
            }
        }
        rc
    }

    /// # Safety
    /// `f` is a file this module opened.
    unsafe fn parts(
        f: *mut ffi::sqlite3_file,
    ) -> (
        *mut ffi::sqlite3_file,
        &'static ffi::sqlite3_io_methods,
        Option<(u64, u64)>,
    ) {
        // SAFETY: the caller's contract; the inner methods live as long as
        // the `unix` VFS.
        unsafe {
            let w = &*f.cast::<File>();
            (w.inner, &*(*w.inner).pMethods, w.root)
        }
    }

    unsafe extern "C" fn close(f: *mut ffi::sqlite3_file) -> c_int {
        // SAFETY: forwarding to the `unix` file.
        unsafe {
            let (i, m, _) = parts(f);
            let rc = m.xClose.map_or(ffi::SQLITE_OK, |x| x(i));
            (*f).pMethods = std::ptr::null();
            rc
        }
    }

    unsafe extern "C" fn read(
        f: *mut ffi::sqlite3_file,
        b: *mut std::ffi::c_void,
        n: c_int,
        off: ffi::sqlite3_int64,
    ) -> c_int {
        // SAFETY: forwarding.
        unsafe {
            let (i, m, _) = parts(f);
            m.xRead.map_or(ffi::SQLITE_IOERR_READ, |x| x(i, b, n, off))
        }
    }

    unsafe extern "C" fn write(
        f: *mut ffi::sqlite3_file,
        b: *const std::ffi::c_void,
        n: c_int,
        off: ffi::sqlite3_int64,
    ) -> c_int {
        // SAFETY: forwarding.
        unsafe {
            let (i, m, root) = parts(f);
            let bytes = std::slice::from_raw_parts(b.cast::<u8>(), usize::try_from(n).unwrap_or(0));
            if faults::file_write(root, bytes) {
                return ffi::SQLITE_IOERR_WRITE;
            }
            m.xWrite
                .map_or(ffi::SQLITE_IOERR_WRITE, |x| x(i, b, n, off))
        }
    }

    unsafe extern "C" fn truncate(f: *mut ffi::sqlite3_file, size: ffi::sqlite3_int64) -> c_int {
        // SAFETY: forwarding.
        unsafe {
            let (i, m, _) = parts(f);
            m.xTruncate
                .map_or(ffi::SQLITE_IOERR_TRUNCATE, |x| x(i, size))
        }
    }

    unsafe extern "C" fn sync(f: *mut ffi::sqlite3_file, flags: c_int) -> c_int {
        // SAFETY: forwarding.
        unsafe {
            let (i, m, root) = parts(f);
            if faults::file_sync(root) {
                return ffi::SQLITE_IOERR_FSYNC;
            }
            m.xSync.map_or(ffi::SQLITE_IOERR_FSYNC, |x| x(i, flags))
        }
    }

    unsafe extern "C" fn file_size(
        f: *mut ffi::sqlite3_file,
        out: *mut ffi::sqlite3_int64,
    ) -> c_int {
        // SAFETY: forwarding.
        unsafe {
            let (i, m, _) = parts(f);
            m.xFileSize.map_or(ffi::SQLITE_IOERR_FSTAT, |x| x(i, out))
        }
    }

    unsafe extern "C" fn lock(f: *mut ffi::sqlite3_file, l: c_int) -> c_int {
        // SAFETY: forwarding.
        unsafe {
            let (i, m, _) = parts(f);
            m.xLock.map_or(ffi::SQLITE_IOERR_LOCK, |x| x(i, l))
        }
    }

    unsafe extern "C" fn unlock(f: *mut ffi::sqlite3_file, l: c_int) -> c_int {
        // SAFETY: forwarding.
        unsafe {
            let (i, m, _) = parts(f);
            m.xUnlock.map_or(ffi::SQLITE_IOERR_UNLOCK, |x| x(i, l))
        }
    }

    unsafe extern "C" fn check_reserved(f: *mut ffi::sqlite3_file, out: *mut c_int) -> c_int {
        // SAFETY: forwarding.
        unsafe {
            let (i, m, _) = parts(f);
            m.xCheckReservedLock
                .map_or(ffi::SQLITE_IOERR_CHECKRESERVEDLOCK, |x| x(i, out))
        }
    }

    unsafe extern "C" fn file_control(
        f: *mut ffi::sqlite3_file,
        op: c_int,
        arg: *mut std::ffi::c_void,
    ) -> c_int {
        // SAFETY: forwarding.
        unsafe {
            let (i, m, _) = parts(f);
            m.xFileControl
                .map_or(ffi::SQLITE_NOTFOUND, |x| x(i, op, arg))
        }
    }

    unsafe extern "C" fn sector_size(f: *mut ffi::sqlite3_file) -> c_int {
        // SAFETY: forwarding.
        unsafe {
            let (i, m, _) = parts(f);
            m.xSectorSize.map_or(4096, |x| x(i))
        }
    }

    unsafe extern "C" fn device_characteristics(f: *mut ffi::sqlite3_file) -> c_int {
        // SAFETY: forwarding.
        unsafe {
            let (i, m, _) = parts(f);
            m.xDeviceCharacteristics.map_or(0, |x| x(i))
        }
    }

    unsafe extern "C" fn shm_map(
        f: *mut ffi::sqlite3_file,
        pg: c_int,
        sz: c_int,
        extend: c_int,
        out: *mut *mut std::ffi::c_void,
    ) -> c_int {
        // SAFETY: forwarding.
        unsafe {
            let (i, m, _) = parts(f);
            m.xShmMap
                .map_or(ffi::SQLITE_IOERR_SHMMAP, |x| x(i, pg, sz, extend, out))
        }
    }

    unsafe extern "C" fn shm_lock(
        f: *mut ffi::sqlite3_file,
        off: c_int,
        n: c_int,
        flags: c_int,
    ) -> c_int {
        // SAFETY: forwarding.
        unsafe {
            let (i, m, _) = parts(f);
            m.xShmLock
                .map_or(ffi::SQLITE_IOERR_SHMLOCK, |x| x(i, off, n, flags))
        }
    }

    unsafe extern "C" fn shm_barrier(f: *mut ffi::sqlite3_file) {
        // SAFETY: forwarding.
        unsafe {
            let (i, m, _) = parts(f);
            if let Some(x) = m.xShmBarrier {
                x(i);
            }
        }
    }

    unsafe extern "C" fn shm_unmap(f: *mut ffi::sqlite3_file, delete: c_int) -> c_int {
        // SAFETY: forwarding.
        unsafe {
            let (i, m, _) = parts(f);
            m.xShmUnmap.map_or(ffi::SQLITE_OK, |x| x(i, delete))
        }
    }

    unsafe extern "C" fn fetch(
        f: *mut ffi::sqlite3_file,
        off: ffi::sqlite3_int64,
        n: c_int,
        out: *mut *mut std::ffi::c_void,
    ) -> c_int {
        // SAFETY: forwarding; without memory mapping the answer is none.
        unsafe {
            let (i, m, _) = parts(f);
            match m.xFetch {
                Some(x) if m.iVersion >= 3 => x(i, off, n, out),
                _ => {
                    *out = std::ptr::null_mut();
                    ffi::SQLITE_OK
                }
            }
        }
    }

    unsafe extern "C" fn unfetch(
        f: *mut ffi::sqlite3_file,
        off: ffi::sqlite3_int64,
        p: *mut std::ffi::c_void,
    ) -> c_int {
        // SAFETY: forwarding.
        unsafe {
            let (i, m, _) = parts(f);
            match m.xUnfetch {
                Some(x) if m.iVersion >= 3 => x(i, off, p),
                _ => ffi::SQLITE_OK,
            }
        }
    }

    static METHODS: ffi::sqlite3_io_methods = ffi::sqlite3_io_methods {
        iVersion: 3,
        xClose: Some(close),
        xRead: Some(read),
        xWrite: Some(write),
        xTruncate: Some(truncate),
        xSync: Some(sync),
        xFileSize: Some(file_size),
        xLock: Some(lock),
        xUnlock: Some(unlock),
        xCheckReservedLock: Some(check_reserved),
        xFileControl: Some(file_control),
        xSectorSize: Some(sector_size),
        xDeviceCharacteristics: Some(device_characteristics),
        xShmMap: Some(shm_map),
        xShmLock: Some(shm_lock),
        xShmBarrier: Some(shm_barrier),
        xShmUnmap: Some(shm_unmap),
        xFetch: Some(fetch),
        xUnfetch: Some(unfetch),
    };
}

/// The system calls replaced, with their hooks.
fn hooks() -> [(&'static CStr, ffi::sqlite3_syscall_ptr); 9] {
    // SAFETY: each hook is called through the matching `aSyscall` cast;
    // the pointer type here is SQLite's generic one.
    unsafe {
        [
            (
                c"open",
                Some(std::mem::transmute::<OpenFn, unsafe extern "C" fn()>(
                    hook_open,
                )),
            ),
            (
                c"access",
                Some(std::mem::transmute::<AccessFn, unsafe extern "C" fn()>(
                    hook_access,
                )),
            ),
            (
                c"stat",
                Some(std::mem::transmute::<StatFn, unsafe extern "C" fn()>(
                    hook_stat,
                )),
            ),
            (
                c"lstat",
                Some(std::mem::transmute::<StatFn, unsafe extern "C" fn()>(
                    hook_lstat,
                )),
            ),
            (
                c"unlink",
                Some(std::mem::transmute::<UnlinkFn, unsafe extern "C" fn()>(
                    hook_unlink,
                )),
            ),
            (
                c"openDirectory",
                Some(std::mem::transmute::<OpenDirFn, unsafe extern "C" fn()>(
                    hook_open_directory,
                )),
            ),
            (
                c"mkdir",
                Some(std::mem::transmute::<MkdirFn, unsafe extern "C" fn()>(
                    hook_mkdir,
                )),
            ),
            (
                c"rmdir",
                Some(std::mem::transmute::<UnlinkFn, unsafe extern "C" fn()>(
                    hook_rmdir,
                )),
            ),
            (
                c"readlink",
                Some(std::mem::transmute::<ReadlinkFn, unsafe extern "C" fn()>(
                    hook_readlink,
                )),
            ),
        ]
    }
}

/// Replaces each system call on `vfs` and reads it back. Any failure, or a
/// pointer that does not read back, is an error naming the call.
///
/// # Safety
/// `vfs` must point to a live VFS with `iVersion >= 3`.
unsafe fn install_hooks(vfs: *mut ffi::sqlite3_vfs) -> Result<(), String> {
    // SAFETY: the caller's contract.
    let v = unsafe { &*vfs };
    if v.iVersion < 3 {
        return Err("the unix VFS cannot replace system calls".into());
    }
    let (Some(set), Some(get)) = (v.xSetSystemCall, v.xGetSystemCall) else {
        return Err("the unix VFS cannot replace system calls".into());
    };
    for (name, hook) in hooks() {
        // SAFETY: SQLite's documented interface on a live VFS.
        let rc = unsafe { set(vfs, name.as_ptr(), hook) };
        if rc != ffi::SQLITE_OK {
            return Err(format!("could not replace {}", name.to_string_lossy()));
        }
        // SAFETY: as above.
        let now = unsafe { get(vfs, name.as_ptr()) };
        if now.map(|f| f as usize) != hook.map(|f| f as usize) {
            return Err(format!("{} did not read back", name.to_string_lossy()));
        }
    }
    Ok(())
}

/// Saves the originals of `vfs`'s system calls.
///
/// # Safety
/// As [`install_hooks`].
unsafe fn save_originals(vfs: *mut ffi::sqlite3_vfs) -> Result<Originals, String> {
    // SAFETY: the caller's contract.
    let v = unsafe { &*vfs };
    let get = v
        .xGetSystemCall
        .ok_or("the unix VFS cannot replace system calls")?;
    let x_open = v.xOpen.ok_or("the unix VFS has no xOpen")?;
    let one = |name: &CStr| -> Result<unsafe extern "C" fn(), String> {
        // SAFETY: SQLite's documented interface on a live VFS.
        unsafe { get(vfs, name.as_ptr()) }
            .ok_or_else(|| format!("{} is not a system call", name.to_string_lossy()))
    };
    // SAFETY: each pointer is cast back to the signature SQLite uses.
    unsafe {
        Ok(Originals {
            open: std::mem::transmute::<unsafe extern "C" fn(), OpenFn>(one(c"open")?),
            access: std::mem::transmute::<unsafe extern "C" fn(), AccessFn>(one(c"access")?),
            stat: std::mem::transmute::<unsafe extern "C" fn(), StatFn>(one(c"stat")?),
            lstat: std::mem::transmute::<unsafe extern "C" fn(), StatFn>(one(c"lstat")?),
            unlink: std::mem::transmute::<unsafe extern "C" fn(), UnlinkFn>(one(c"unlink")?),
            open_directory: std::mem::transmute::<unsafe extern "C" fn(), OpenDirFn>(one(
                c"openDirectory",
            )?),
            mkdir: std::mem::transmute::<unsafe extern "C" fn(), MkdirFn>(one(c"mkdir")?),
            rmdir: std::mem::transmute::<unsafe extern "C" fn(), UnlinkFn>(one(c"rmdir")?),
            readlink: std::mem::transmute::<unsafe extern "C" fn(), ReadlinkFn>(one(c"readlink")?),
            x_open,
            unix: vfs as usize,
        })
    }
}

fn install_once() -> Result<(), String> {
    // SAFETY: `sqlite3_vfs_find` initializes SQLite and returns a VFS that
    // lives for the process.
    let unix = unsafe { ffi::sqlite3_vfs_find(c"unix".as_ptr()) };
    if unix.is_null() {
        return Err("SQLite has no unix VFS".into());
    }
    // SAFETY: a live VFS.
    let originals = unsafe { save_originals(unix)? };
    if ORIGINALS.set(originals).is_err() {
        return Err("the VFS was installed twice".into());
    }
    // SAFETY: a live VFS of version 3.
    unsafe { install_hooks(unix)? };
    // Our VFS: the unix VFS with two methods replaced. It lives for the
    // process.
    // SAFETY: copying a plain C struct.
    let mut ours: ffi::sqlite3_vfs = unsafe { std::ptr::read(unix) };
    ours.zName = VFS_NAME_C.as_ptr();
    ours.pNext = std::ptr::null_mut();
    ours.xFullPathname = Some(x_full_pathname);
    ours.xOpen = Some(x_open);
    #[cfg(any(test, feature = "test-faults"))]
    {
        ours.szOsFile += c_int::try_from(wrap::HEADER).map_err(|_| "file size")?;
    }
    let ours = Box::into_raw(Box::new(ours));
    // SAFETY: a VFS that is never freed.
    let rc = unsafe { ffi::sqlite3_vfs_register(ours, 0) };
    if rc != ffi::SQLITE_OK {
        return Err("could not register the update-desk VFS".into());
    }
    Ok(())
}

/// Installs the VFS and its system-call hooks, once per process. A failure
/// refuses startup.
pub(crate) fn install() -> Result<(), String> {
    static DONE: OnceLock<Result<(), String>> = OnceLock::new();
    DONE.get_or_init(install_once).clone()
}

/// Checks that `/proc/self/fd/<root>` is the held root on procfs.
pub(crate) fn check_proc(root: BorrowedFd<'_>) -> Result<(), String> {
    use nix::fcntl::{OFlag, open};
    use nix::sys::stat::Mode;
    let path = format!("/proc/self/fd/{}", root.as_raw_fd());
    let proc_fd = open(
        "/proc/self",
        OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_CLOEXEC,
        Mode::empty(),
    )
    .map_err(|_| "/proc is not available".to_owned())?;
    let fs = nix::sys::statfs::fstatfs(&proc_fd).map_err(|_| "/proc is not available")?;
    if fs.filesystem_type() != nix::sys::statfs::PROC_SUPER_MAGIC {
        return Err("/proc is not procfs".into());
    }
    let via = open(
        path.as_str(),
        OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_CLOEXEC,
        Mode::empty(),
    )
    .map_err(|_| "/proc/self/fd does not reach the state directory".to_owned())?;
    let a = nix::sys::stat::fstat(&via).map_err(|_| "/proc/self/fd check failed")?;
    let b = nix::sys::stat::fstat(root).map_err(|_| "/proc/self/fd check failed")?;
    if (a.st_dev, a.st_ino) != (b.st_dev, b.st_ino) {
        return Err("/proc/self/fd does not reach the state directory".into());
    }
    Ok(())
}

/// The file name SQLite reports for the connection's main database.
pub(crate) fn db_filename(conn: &rusqlite::Connection) -> Option<String> {
    conn.path().map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C" fn refuse_set(
        _: *mut ffi::sqlite3_vfs,
        _: *const c_char,
        _: ffi::sqlite3_syscall_ptr,
    ) -> c_int {
        ffi::SQLITE_NOTFOUND
    }

    unsafe extern "C" fn accept_set(
        _: *mut ffi::sqlite3_vfs,
        _: *const c_char,
        _: ffi::sqlite3_syscall_ptr,
    ) -> c_int {
        ffi::SQLITE_OK
    }

    unsafe extern "C" fn get_nothing(
        _: *mut ffi::sqlite3_vfs,
        _: *const c_char,
    ) -> ffi::sqlite3_syscall_ptr {
        None
    }

    fn fake(
        set: Option<
            unsafe extern "C" fn(
                *mut ffi::sqlite3_vfs,
                *const c_char,
                ffi::sqlite3_syscall_ptr,
            ) -> c_int,
        >,
    ) -> ffi::sqlite3_vfs {
        // SAFETY: an all-zero C struct is valid (null pointers, `None`).
        let mut v: ffi::sqlite3_vfs = unsafe { std::mem::zeroed() };
        v.iVersion = 3;
        v.xSetSystemCall = set;
        v.xGetSystemCall = Some(get_nothing);
        v
    }

    /// PLAN Task 21b `hook_installation_failure_refuses_startup`: a call
    /// that cannot be replaced, or does not read back, is an error. The
    /// process-wide installation is not touched.
    #[test]
    fn hook_installation_failure_refuses_startup() {
        let mut v = fake(Some(refuse_set));
        let e = unsafe { install_hooks(&mut v) }.unwrap_err();
        assert!(e.contains("could not replace open"), "{e}");
        let mut v = fake(Some(accept_set));
        let e = unsafe { install_hooks(&mut v) }.unwrap_err();
        assert!(e.contains("did not read back"), "{e}");
        let mut v = fake(None);
        assert!(unsafe { install_hooks(&mut v) }.is_err());
        let mut v = fake(Some(accept_set));
        v.iVersion = 2;
        assert!(unsafe { install_hooks(&mut v) }.is_err());
    }

    use std::os::fd::{AsFd, OwnedFd};

    use rusqlite::{Connection, OpenFlags};

    fn tmp() -> tempfile::TempDir {
        use std::os::unix::fs::PermissionsExt;
        tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap()
    }

    fn open_dir(p: &std::path::Path) -> OwnedFd {
        nix::fcntl::open(
            p,
            nix::fcntl::OFlag::O_RDONLY
                | nix::fcntl::OFlag::O_DIRECTORY
                | nix::fcntl::OFlag::O_CLOEXEC,
            nix::sys::stat::Mode::empty(),
        )
        .unwrap()
    }

    fn inside(p: &str) -> bool {
        let c = CString::new(p).unwrap();
        matches!(route(c.as_ptr()), Route::Inside(..))
    }

    const RW_CREATE: OpenFlags =
        OpenFlags::SQLITE_OPEN_READ_WRITE.union(OpenFlags::SQLITE_OPEN_CREATE);

    /// PLAN Task 21b `cross_root_attempts_refused` (review P92-C1).
    #[test]
    fn cross_root_attempts_refused() {
        install().unwrap();
        let (a, b, c) = (tmp(), tmp(), tmp());
        let (fa, fb, fc) = (open_dir(a.path()), open_dir(b.path()), open_dir(c.path()));
        let ra = RootRegistration::new(fa.as_fd()).unwrap();
        let rb = RootRegistration::new(fb.as_fd()).unwrap();
        let ga = ra.reserve("desk.db");
        let gb = rb.reserve("desk.db.new-0011");
        assert!(inside(&ra.path("desk.db")));
        assert!(inside(&ra.path("desk.db-wal")));
        assert!(inside(&ra.path("desk.db-journal")));
        assert!(inside(&rb.path("desk.db.new-0011-shm")));
        // The other root's private name under this root, and the reverse.
        assert!(!inside(&ra.path("desk.db.new-0011")));
        assert!(!inside(&rb.path("desk.db")));
        // One suffix only, and nothing that is not a name.
        assert!(!inside(&ra.path("desk.db-wal-wal")));
        assert!(!inside(&ra.path("other.db")));
        // An unregistered descriptor number.
        assert!(!inside(&format!(
            "/proc/self/fd/{}/desk.db",
            fc.as_raw_fd()
        )));
        // A root after its teardown.
        let gone = ra.path("desk.db");
        drop(ga);
        assert!(ra.release());
        assert!(!inside(&gone));
        drop(gb);
        assert!(rb.release());
    }

    #[test]
    fn reused_descriptor_number_refused_by_identity_check() {
        install().unwrap();
        let (a, b) = (tmp(), tmp());
        let (fa, fb) = (open_dir(a.path()), open_dir(b.path()));
        let reg = RootRegistration::new(fa.as_fd()).unwrap();
        let g = reg.reserve("desk.db");
        let path = reg.path("desk.db");
        assert!(inside(&path));
        // The number now names another directory.
        // SAFETY: both descriptors are open and owned by this test.
        assert!(unsafe { libc::dup2(fb.as_raw_fd(), fa.as_raw_fd()) } >= 0);
        assert!(!inside(&path));
        drop(g);
        assert!(reg.release());
    }

    /// PLAN Task 21b `busy_close_keeps_registration` (review P93-C1): an
    /// unfinished statement, and separately an unfinished backup, make
    /// `sqlite3_close` refuse; the files stay reachable until they end.
    #[test]
    fn busy_close_keeps_registration() {
        install().unwrap();
        for with_backup in [false, true] {
            let d = tmp();
            let fd = open_dir(d.path());
            let reg = RootRegistration::new(fd.as_fd()).unwrap();
            let guard = reg.reserve("desk.db");
            let conn =
                Connection::open_with_flags_and_vfs(reg.path("desk.db"), RW_CREATE, VFS_NAME)
                    .unwrap();
            conn.pragma_update(None, "journal_mode", "WAL").unwrap();
            conn.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1);")
                .unwrap();
            let other = Connection::open_in_memory().unwrap();
            let mut stmt: *mut ffi::sqlite3_stmt = std::ptr::null_mut();
            let mut backup: *mut ffi::sqlite3_backup = std::ptr::null_mut();
            // SAFETY: raw handles on live connections, ended below.
            unsafe {
                if with_backup {
                    backup = ffi::sqlite3_backup_init(
                        other.handle(),
                        c"main".as_ptr(),
                        conn.handle(),
                        c"main".as_ptr(),
                    );
                    assert!(!backup.is_null());
                } else {
                    let rc = ffi::sqlite3_prepare_v2(
                        conn.handle(),
                        c"SELECT x FROM t".as_ptr(),
                        -1,
                        &mut stmt,
                        std::ptr::null_mut(),
                    );
                    assert_eq!(rc, ffi::SQLITE_OK);
                }
            }
            let (conn, e) = conn.close().unwrap_err();
            assert!(e.to_string().contains("unable to close"), "{e}");
            // Still open, still registered, still reachable.
            assert!(inside(&reg.path("desk.db")));
            let x: i64 = conn.query_row("SELECT x FROM t", [], |r| r.get(0)).unwrap();
            assert_eq!(x, 1);
            // SAFETY: ending the raw handles made above.
            unsafe {
                if with_backup {
                    ffi::sqlite3_backup_finish(backup);
                } else {
                    ffi::sqlite3_finalize(stmt);
                }
            }
            conn.close().unwrap();
            drop(guard);
            assert!(reg.release());
        }
    }

    /// PLAN Task 21b `registration_held_through_failed_open_and_close`.
    #[test]
    fn registration_held_through_failed_open_and_close() {
        install().unwrap();
        let d = tmp();
        let fd = open_dir(d.path());
        let reg = RootRegistration::new(fd.as_fd()).unwrap();
        let prefix = reg.path("");
        let mark = log::mark();
        // A failed open: no file, and no permission to create one.
        let guard = reg.reserve("desk.db");
        assert!(
            Connection::open_with_flags_and_vfs(
                reg.path("desk.db"),
                OpenFlags::SQLITE_OPEN_READ_WRITE,
                VFS_NAME
            )
            .is_err()
        );
        // The last close removes -wal and -shm through the root.
        let conn =
            Connection::open_with_flags_and_vfs(reg.path("desk.db"), RW_CREATE, VFS_NAME).unwrap();
        conn.pragma_update(None, "journal_mode", "WAL").unwrap();
        conn.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1);")
            .unwrap();
        assert!(d.path().join("desk.db-wal").exists());
        conn.close().unwrap();
        assert!(!d.path().join("desk.db-wal").exists());
        assert!(!d.path().join("desk.db-shm").exists());
        let calls: Vec<_> = log::since(mark)
            .into_iter()
            .filter(|c| c.path.starts_with(&prefix))
            .collect();
        assert!(calls.iter().all(|c| c.root.is_some()), "{calls:?}");
        assert!(
            calls
                .iter()
                .any(|c| c.call == "unlink" && c.path.ends_with("-wal")),
            "{calls:?}"
        );
        drop(guard);
        let path = reg.path("desk.db");
        assert!(reg.release());
        // The reservation was released: nothing is reachable any more.
        assert!(!inside(&path));
    }

    #[test]
    fn failed_open_without_handle_releases_reservation() {
        install().unwrap();
        let d = tmp();
        let fd = open_dir(d.path());
        let reg = RootRegistration::new(fd.as_fd()).unwrap();
        {
            let _guard = reg.reserve("desk.db");
            // Refused by `xFullPathname`: the name is not authorized.
            assert!(
                Connection::open_with_flags_and_vfs(reg.path("other.db"), RW_CREATE, VFS_NAME)
                    .is_err()
            );
        }
        assert!(!d.path().join("other.db").exists());
        assert!(reg.release());
    }

    /// PLAN Task 21b `vfs_shim_refuses_other_paths`.
    #[test]
    fn vfs_shim_refuses_other_paths() {
        install().unwrap();
        let d = tmp();
        let fd = open_dir(d.path());
        let reg = RootRegistration::new(fd.as_fd()).unwrap();
        let guard = reg.reserve("desk.db");
        let conn =
            Connection::open_with_flags_and_vfs(reg.path("desk.db"), RW_CREATE, VFS_NAME).unwrap();
        // An unnamed temporary file, as SQLite asks for one when a
        // temporary table spills to disk.
        // SAFETY: our registered VFS, with a buffer of its file size.
        unsafe {
            let v = ffi::sqlite3_vfs_find(VFS_NAME_C.as_ptr());
            assert!(!v.is_null());
            let mut buf = vec![0u8; usize::try_from((*v).szOsFile).unwrap()];
            let mut out = 0;
            let rc = ((*v).xOpen.unwrap())(
                v,
                std::ptr::null(),
                buf.as_mut_ptr().cast(),
                ffi::SQLITE_OPEN_TEMP_DB
                    | ffi::SQLITE_OPEN_READWRITE
                    | ffi::SQLITE_OPEN_CREATE
                    | ffi::SQLITE_OPEN_DELETEONCLOSE,
                &mut out,
            );
            assert_eq!(rc, ffi::SQLITE_CANTOPEN);
        }
        // And every connection keeps temporary tables in memory.
        let store_temp: i64 = conn
            .query_row("PRAGMA temp_store", [], |r| r.get(0))
            .unwrap();
        assert_eq!(store_temp, 0, "this raw connection has the default");
        // mkdir and readlink on an authorized name.
        let p = CString::new(reg.path("desk.db")).unwrap();
        // SAFETY: calling the hooks as SQLite would.
        unsafe {
            assert_eq!(hook_mkdir(p.as_ptr(), 0o700), -1);
            let mut buf = [0 as c_char; 64];
            assert_eq!(hook_readlink(p.as_ptr(), buf.as_mut_ptr(), 64), -1);
            assert_eq!(hook_rmdir(p.as_ptr()), -1);
        }
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::EACCES)
        );
        conn.close().unwrap();
        drop(guard);
        assert!(reg.release());
    }

    #[test]
    fn paths_outside_proc_fd_pass_through_unchanged() {
        install().unwrap();
        let d = tmp();
        let conn = Connection::open(d.path().join("plain.db")).unwrap();
        conn.pragma_update(None, "journal_mode", "WAL").unwrap();
        conn.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (7);")
            .unwrap();
        assert!(d.path().join("plain.db-wal").exists());
        conn.close().unwrap();
        let again = Connection::open(d.path().join("plain.db")).unwrap();
        let x: i64 = again
            .query_row("SELECT x FROM t", [], |r| r.get(0))
            .unwrap();
        assert_eq!(x, 7);
    }

    #[test]
    fn routes_parse_strictly() {
        let r = |s: &str| {
            let c = CString::new(s).unwrap();
            match route(c.as_ptr()) {
                Route::Outside => "outside",
                Route::Refused => "refused",
                Route::Inside(..) => "inside",
            }
        };
        assert_eq!(r("/var/lib/x.db"), "outside");
        assert_eq!(r("/proc/self/fdx/3/desk.db"), "outside");
        for bad in [
            "/proc/self/fd/",
            "/proc/self/fd/3",
            "/proc/self/fd//desk.db",
            "/proc/self/fd/x/desk.db",
            "/proc/self/fd/3/",
            "/proc/self/fd/3/a/b",
            "/proc/self/fd/3/..",
            "/proc/self/fd/999999/desk.db",
        ] {
            assert_eq!(r(bad), "refused", "{bad}");
        }
    }
}
