//! A directory a test closes (a mode without its owner's search or write
//! permission) is opened again when the guard drops, so the test's
//! temporary directory can still be removed (test hygiene; PLAN Task 28c
//! Part D). A guard drops when its test returns or unwinds (a failed
//! assertion included), not when the process aborts or is killed. Included by path like `skip.rs`:
//! `#[path = "<to update-desk>/tests/support/reopen.rs"] mod reopen;`.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

/// Gives `path` mode `mode` when dropped, if it is still there.
pub struct Reopen {
    pub path: PathBuf,
    pub mode: u32,
}

impl Reopen {
    /// Gives `path` mode `closed` now, and mode `open` when the guard drops.
    pub fn close(path: impl Into<PathBuf>, closed: u32, open: u32) -> Reopen {
        let path = path.into();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(closed)).unwrap();
        Reopen { path, mode: open }
    }
}

impl Drop for Reopen {
    fn drop(&mut self) {
        let _ = std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(self.mode));
    }
}
