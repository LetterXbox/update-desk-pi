//! Test-only faults (DESIGN 5.7, PLAN Task 21b): the desk's own fsyncs and
//! links can be made to fail, a filesystem type can be pretended, and named
//! failpoints can run a hook or end the process. Compiled in only for the
//! store's own tests and with the `test-faults` feature, which only test
//! builds enable; otherwise every check is a no-op.
//!
//! Faults armed by a test apply to its own thread. A child process is
//! steered by environment variables instead: `UD_TEST_FAILPOINT` names the
//! failpoint at which it kills itself, and `UD_TEST_PRETEND_FS` the
//! filesystem type it reports. Before a child kills itself it writes what
//! it reached to the file `UD_TEST_REACHED` names, so its parent can tell
//! the intended kill from any other way of dying (review P95-C1).

use crate::StoreError;

#[cfg(any(test, feature = "test-faults"))]
mod armed {
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;

    type Hooks = HashMap<&'static str, Box<dyn FnOnce()>>;

    thread_local! {
        pub static FAIL_DIR_FSYNC: Cell<bool> = const { Cell::new(false) };
        pub static DIR_FSYNCS: Cell<usize> = const { Cell::new(0) };
        pub static DIR_FSYNC_FAILURES: Cell<usize> = const { Cell::new(0) };
        pub static FAIL_FILE_FSYNC: Cell<bool> = const { Cell::new(false) };
        pub static FILE_FSYNCS: Cell<usize> = const { Cell::new(0) };
        pub static FILE_FSYNC_FAILURES: Cell<usize> = const { Cell::new(0) };
        pub static FAIL_LINK: Cell<Option<i32>> = const { Cell::new(None) };
        pub static LINK_FAILURES: Cell<usize> = const { Cell::new(0) };
        pub static LAST_LINK: RefCell<Option<super::LinkCall>> = const { RefCell::new(None) };
        pub static PRETEND_FS: Cell<Option<i64>> = const { Cell::new(None) };
        pub static HOOKS: RefCell<Hooks> = RefCell::new(HashMap::new());
        pub static FAIL_INCIDENT_SAVE: Cell<bool> = const { Cell::new(false) };
    }
}

#[cfg(any(test, feature = "test-faults"))]
pub use on::*;

/// The operands of a backup's `linkat()` (review P95-C3).
#[cfg(any(test, feature = "test-faults"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkCall {
    /// The source path, relative to `AT_FDCWD`.
    pub from: String,
    /// The inode `from` resolved to just before the call.
    pub source_inode: Option<u64>,
    /// The destination directory's device and inode.
    pub dir: (u64, u64),
    pub name: String,
    pub flags: nix::fcntl::AtFlags,
}

#[cfg(any(test, feature = "test-faults"))]
mod on {
    use super::armed;

    /// Makes the next incident record save on this thread fail (PLAN Task
    /// 33 Batch 1).
    pub fn fail_next_incident_save() {
        armed::FAIL_INCIDENT_SAVE.with(|f| f.set(true));
    }

    /// Makes the next directory fsync on this thread fail.
    pub fn fail_next_dir_fsync() {
        armed::FAIL_DIR_FSYNC.with(|f| f.set(true));
    }

    /// How many directory fsyncs this thread has reached.
    pub fn dir_fsyncs_reached() -> usize {
        armed::DIR_FSYNCS.with(std::cell::Cell::get)
    }

    /// How many directory fsync failures were injected on this thread.
    pub fn dir_fsync_failures() -> usize {
        armed::DIR_FSYNC_FAILURES.with(std::cell::Cell::get)
    }

    /// Makes the next file fsync of the desk's own on this thread fail.
    pub fn fail_next_file_fsync() {
        armed::FAIL_FILE_FSYNC.with(|f| f.set(true));
    }

    /// How many of the desk's own file fsyncs this thread has reached.
    pub fn file_fsyncs_reached() -> usize {
        armed::FILE_FSYNCS.with(std::cell::Cell::get)
    }

    /// How many file fsync failures were injected on this thread.
    pub fn file_fsync_failures() -> usize {
        armed::FILE_FSYNC_FAILURES.with(std::cell::Cell::get)
    }

    /// Makes the next `linkat()` of a backup on this thread fail with
    /// `errno`.
    pub fn fail_next_link(errno: i32) {
        armed::FAIL_LINK.with(|f| f.set(Some(errno)));
    }

    /// How many `linkat()` failures were injected on this thread.
    pub fn link_failures() -> usize {
        armed::LINK_FAILURES.with(std::cell::Cell::get)
    }

    /// The operands of this thread's last backup `linkat()`.
    pub fn last_link() -> Option<super::LinkCall> {
        armed::LAST_LINK.with(|l| l.borrow().clone())
    }

    /// Reports `magic` as the filesystem type on this thread.
    pub fn pretend_filesystem(magic: Option<i64>) {
        armed::PRETEND_FS.with(|f| f.set(magic));
    }

    /// Runs `hook` when this thread reaches the failpoint `name`.
    pub fn on_failpoint(name: &'static str, hook: impl FnOnce() + 'static) {
        armed::HOOKS.with(|h| h.borrow_mut().insert(name, Box::new(hook)));
    }

    /// Runs `hook` each time any thread reaches the failpoint `name`, until
    /// [`clear_failpoint_any`]; for code that runs on a multi-threaded
    /// runtime (review P110-C3).
    pub fn on_failpoint_any(name: &'static str, hook: impl Fn() + Send + Sync + 'static) {
        super::any_hooks()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(name, std::sync::Arc::new(hook));
    }

    pub fn clear_failpoint_any(name: &'static str) {
        super::any_hooks()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(name);
    }
}

#[cfg(any(test, feature = "test-faults"))]
type AnyHooks = std::collections::HashMap<&'static str, std::sync::Arc<dyn Fn() + Send + Sync>>;

#[cfg(any(test, feature = "test-faults"))]
fn any_hooks() -> &'static std::sync::Mutex<AnyHooks> {
    static HOOKS: std::sync::LazyLock<std::sync::Mutex<AnyHooks>> =
        std::sync::LazyLock::new(Default::default);
    &HOOKS
}

/// An incident record save (PLAN Task 33 Batch 1): fails once when a test
/// armed it on this thread.
pub(crate) fn incident_save() -> Result<(), StoreError> {
    #[cfg(any(test, feature = "test-faults"))]
    if armed::FAIL_INCIDENT_SAVE.with(|f| f.replace(false)) {
        return Err(StoreError::Io(std::io::Error::other(
            "injected incident save failure",
        )));
    }
    Ok(())
}

pub(crate) fn dir_fsync() -> Result<(), StoreError> {
    #[cfg(any(test, feature = "test-faults"))]
    {
        armed::DIR_FSYNCS.with(|n| n.set(n.get() + 1));
        if armed::FAIL_DIR_FSYNC.with(|f| f.replace(false)) {
            armed::DIR_FSYNC_FAILURES.with(|n| n.set(n.get() + 1));
            return Err(StoreError::Io(std::io::Error::other(
                "injected directory fsync failure",
            )));
        }
    }
    Ok(())
}

pub(crate) fn file_fsync() -> Result<(), StoreError> {
    #[cfg(any(test, feature = "test-faults"))]
    {
        armed::FILE_FSYNCS.with(|n| n.set(n.get() + 1));
        if armed::FAIL_FILE_FSYNC.with(|f| f.replace(false)) {
            armed::FILE_FSYNC_FAILURES.with(|n| n.set(n.get() + 1));
            return Err(StoreError::Io(std::io::Error::other(
                "injected file fsync failure",
            )));
        }
    }
    Ok(())
}

/// A backup's `linkat()` about to be made: its operands are recorded, and
/// an injected failure is returned, if armed.
pub(crate) fn link(
    from: &str,
    dir: std::os::fd::BorrowedFd<'_>,
    name: &str,
    flags: nix::fcntl::AtFlags,
) -> Option<nix::errno::Errno> {
    #[cfg(any(test, feature = "test-faults"))]
    {
        use std::os::unix::fs::MetadataExt;
        let st = nix::sys::stat::fstat(dir).ok();
        armed::LAST_LINK.with(|l| {
            *l.borrow_mut() = Some(LinkCall {
                from: from.to_owned(),
                source_inode: std::fs::metadata(from).ok().map(|m| m.ino()),
                dir: st.map_or((0, 0), |s| (s.st_dev, s.st_ino)),
                name: name.to_owned(),
                flags,
            });
        });
        if let Some(e) = armed::FAIL_LINK.with(|f| f.take()) {
            armed::LINK_FAILURES.with(|n| n.set(n.get() + 1));
            return Some(nix::errno::Errno::from_raw(e));
        }
    }
    #[cfg(not(any(test, feature = "test-faults")))]
    let _ = (from, dir, name, flags);
    None
}

/// Tells a parent process what was reached, then waits for good.
#[cfg(any(test, feature = "test-faults"))]
fn pause_reached(what: &str) -> ! {
    if let Ok(f) = std::env::var("UD_TEST_REACHED") {
        let _ = std::fs::write(f, what);
    }
    loop {
        std::thread::sleep(std::time::Duration::from_secs(3600));
    }
}

/// Tells a parent process what was reached, then dies by `SIGKILL`.
#[cfg(any(test, feature = "test-faults"))]
fn kill_reached(what: &str) {
    if let Ok(f) = std::env::var("UD_TEST_REACHED") {
        let _ = std::fs::write(f, what);
    }
    let _ = nix::sys::signal::raise(nix::sys::signal::Signal::SIGKILL);
}

/// The filesystem type to judge: the real one, unless a test pretends.
pub(crate) fn filesystem_type(real: i64) -> i64 {
    #[cfg(any(test, feature = "test-faults"))]
    {
        if let Some(p) = armed::PRETEND_FS.with(std::cell::Cell::get) {
            return p;
        }
        if let Some(p) = std::env::var("UD_TEST_PRETEND_FS")
            .ok()
            .and_then(|v| v.parse().ok())
        {
            return p;
        }
    }
    real
}

/// A named point in a procedure: a test's hook runs here, or a child
/// process asked to die here is killed. A process asked to pause here
/// (`UD_TEST_PAUSE_AT`) reports the point and then waits, never going
/// on, so a whole machine can be reset at that point (VM stage A).
pub fn failpoint(name: &'static str) {
    #[cfg(any(test, feature = "test-faults"))]
    {
        if let Some(h) = armed::HOOKS.with(|h| h.borrow_mut().remove(name)) {
            h();
        }
        let any = any_hooks()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(name)
            .cloned();
        if let Some(h) = any {
            h();
        }
        if std::env::var("UD_TEST_FAILPOINT").as_deref() == Ok(name) {
            kill_reached(name);
        }
        if std::env::var("UD_TEST_PAUSE_AT").as_deref() == Ok(name) {
            pause_reached(name);
        }
    }
    #[cfg(not(any(test, feature = "test-faults")))]
    let _ = name;
}

// ---------------------------------------------------------------------
// The writes and syncs of SQLite's files in one state root (DESIGN 5.7,
// review P92-C4). A watch arms on the first write whose bytes contain a
// marker, such as a dispatch row's step ID, and then fails that write, or
// fails or holds the commit's next sync. Watches are keyed by the root's
// device and inode, so tests running at once do not mix.

/// What a [`FileWatch`] does once its marker is written.
#[cfg(any(test, feature = "test-faults"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileFault {
    /// Fail the write that carries the marker.
    FailWrite,
    /// Fail the next sync.
    FailSync,
    /// Hold the next sync until [`FileWatch::release`].
    HoldSync,
    /// Kill the process at the write that carries the marker, before it
    /// is made.
    KillWrite,
    /// Kill the process at the next sync, before it is made.
    KillSync,
}

#[cfg(any(test, feature = "test-faults"))]
mod files {
    use std::collections::HashMap;
    use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard};

    pub struct State {
        pub marker: Vec<u8>,
        pub fault: super::FileFault,
        pub armed: bool,
        pub done: bool,
        pub held: bool,
        pub released: bool,
        pub injected: usize,
    }

    pub struct Watch {
        pub state: Mutex<State>,
        pub cv: Condvar,
    }

    impl Watch {
        pub fn lock(&self) -> MutexGuard<'_, State> {
            self.state.lock().unwrap_or_else(|p| p.into_inner())
        }
    }

    type Watches = HashMap<(u64, u64), Arc<Watch>>;

    pub static WATCHES: LazyLock<Mutex<Watches>> = LazyLock::new(Mutex::default);

    pub fn get(root: Option<(u64, u64)>) -> Option<Arc<Watch>> {
        let root = root?;
        WATCHES
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&root)
            .cloned()
    }
}

/// Faults SQLite's files in one state root once a marker is written,
/// until dropped.
#[cfg(any(test, feature = "test-faults"))]
pub struct FileWatch {
    root: (u64, u64),
    watch: std::sync::Arc<files::Watch>,
}

#[cfg(any(test, feature = "test-faults"))]
impl FileWatch {
    /// Watches the state root at `root` for a write containing `marker`.
    pub fn new(root: &std::path::Path, marker: &[u8], fault: FileFault) -> FileWatch {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::metadata(root).expect("the state root");
        let key = (m.dev(), m.ino());
        let watch = std::sync::Arc::new(files::Watch {
            state: std::sync::Mutex::new(files::State {
                marker: marker.to_vec(),
                fault,
                armed: false,
                done: false,
                held: false,
                released: false,
                injected: 0,
            }),
            cv: std::sync::Condvar::new(),
        });
        files::WATCHES
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(key, watch.clone());
        FileWatch { root: key, watch }
    }

    /// Waits until the commit's sync is held; `false` after `timeout`.
    pub fn wait_held(&self, timeout: std::time::Duration) -> bool {
        let g = self.watch.lock();
        let (g, _) = self
            .watch
            .cv
            .wait_timeout_while(g, timeout, |s| !s.held)
            .unwrap_or_else(|p| p.into_inner());
        g.held
    }

    /// Lets the held sync go on.
    pub fn release(&self) {
        self.watch.lock().released = true;
        self.watch.cv.notify_all();
    }

    /// How many injected faults were reached.
    pub fn injected(&self) -> usize {
        self.watch.lock().injected
    }
}

#[cfg(any(test, feature = "test-faults"))]
impl Drop for FileWatch {
    fn drop(&mut self) {
        self.release();
        files::WATCHES
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.root);
    }
}

/// A write of `bytes` to a file of `root`: whether to fail it.
#[cfg(any(test, feature = "test-faults"))]
pub(crate) fn file_write(root: Option<(u64, u64)>, bytes: &[u8]) -> bool {
    let Some(w) = files::get(root) else {
        return false;
    };
    let mut g = w.lock();
    if g.armed || g.marker.is_empty() || !bytes.windows(g.marker.len()).any(|x| x == g.marker) {
        return false;
    }
    g.armed = true;
    match g.fault {
        FileFault::FailWrite => {
            g.done = true;
            g.injected += 1;
            true
        }
        FileFault::KillWrite => {
            kill_reached("marked write");
            false
        }
        _ => false,
    }
}

/// A sync of a file of `root`: holds it or says whether to fail it, once
/// the marker was written.
#[cfg(any(test, feature = "test-faults"))]
pub(crate) fn file_sync(root: Option<(u64, u64)>) -> bool {
    let Some(w) = files::get(root) else {
        return false;
    };
    let mut g = w.lock();
    if !g.armed || g.done {
        return false;
    }
    g.done = true;
    match g.fault {
        FileFault::FailWrite | FileFault::KillWrite => false,
        FileFault::KillSync => {
            kill_reached("sync after the marked write");
            false
        }
        FileFault::FailSync => {
            g.injected += 1;
            true
        }
        FileFault::HoldSync => {
            g.held = true;
            g.injected += 1;
            w.cv.notify_all();
            let _g =
                w.cv.wait_while(g, |s| !s.released)
                    .unwrap_or_else(|p| p.into_inner());
            false
        }
    }
}
