//! The release account helper the desk offers in each host's install
//! bundle and trusts (PLAN Task 28 Part B2b; DESIGN 14.5 *As built (PLAN
//! Task 28 Part B2b)*), read as the release wrapper is
//! ([`crate::wrapper_release`]).
//!
//! The desk never builds it. The release artifact is built as documented
//! (`cargo rustc --release -p ud-xfer --bin ud-xfer -- -C
//! target-feature=+crt-static`) and shipped beside the desk, or named with
//! `serve --account-helper FILE`. It is read once, at start, with the
//! wrapper's checks (a regular file, not a link, at most
//! [`RELEASE_MAX`](crate::wrapper_release::RELEASE_MAX) bytes, the ELF
//! magic, a sidecar `<file>.sha256` matched when there is one), and
//! **refused when built with the test hooks**: its bytes hold
//! [`HOOKS_MARKER`], which a `test-hooks` build of the helper links (review
//! P219, P221's note), or the wrapper's own marker. The literal is kept
//! here, on the desk's side, so the release helper links nothing that
//! carries it.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::wrapper_release::{self, ReleaseError};

/// What a `test-hooks` build of the account helper links (`ud-xfer`'s
/// `TEST_HOOKS_MARK`).
pub const HOOKS_MARKER: &[u8] = b"UD-XFER-TEST-HOOKS-BUILT";

/// Every test build's marker the helper's release must not hold: its own
/// and the wrapper's.
const MARKERS: [&[u8]; 2] = [HOOKS_MARKER, wrapper_release::HOOKS_MARKER];

/// The file name of the helper beside the desk's own program.
pub const BESIDE_EXE: &str = "ud-xfer";

/// The release account helper, as read at start.
#[derive(Debug, Clone)]
pub struct ReleaseHelper {
    bytes: Arc<Vec<u8>>,
    sha256: String,
}

impl ReleaseHelper {
    /// `ud-xfer` beside the running program.
    pub fn beside_exe() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        Some(exe.parent()?.join(BESIDE_EXE))
    }

    /// Reads and checks the helper at `path` (see the module text).
    pub fn load(path: &Path) -> Result<ReleaseHelper, ReleaseError> {
        let (bytes, sha256) = wrapper_release::read_release(path, &MARKERS)?;
        Ok(ReleaseHelper {
            bytes: Arc::new(bytes),
            sha256,
        })
    }

    /// Checks helper bytes as [`ReleaseHelper::load`] does, but for the
    /// sidecar; errors name `(bytes)`.
    pub fn from_bytes(bytes: Vec<u8>) -> Result<ReleaseHelper, ReleaseError> {
        let (bytes, sha256) = wrapper_release::check_release(bytes, &MARKERS)?;
        Ok(ReleaseHelper {
            bytes: Arc::new(bytes),
            sha256,
        })
    }

    /// The SHA-256, 64 lower-case hex digits.
    pub fn sha256(&self) -> &str {
        &self.sha256
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn elf(extra: &[u8]) -> Vec<u8> {
        let mut b = b"\x7fELF\x02\x01\x01".to_vec();
        b.extend_from_slice(extra);
        b
    }

    /// The helper's marker, and the wrapper's, refuse its release; the
    /// wrapper's release check still refuses only its own (unchanged).
    #[test]
    fn a_hook_build_of_either_program_is_refused() {
        for marker in [HOOKS_MARKER, wrapper_release::HOOKS_MARKER] {
            let mut hooked = elf(b"..");
            hooked.extend_from_slice(marker);
            hooked.extend_from_slice(b"..");
            assert_eq!(
                ReleaseHelper::from_bytes(hooked).unwrap_err(),
                ReleaseError::TestBuild("(bytes)".into())
            );
        }
        let mut helper_hooked = elf(b"");
        helper_hooked.extend_from_slice(HOOKS_MARKER);
        assert!(wrapper_release::ReleaseWrapper::from_bytes(helper_hooked).is_ok());
        let h = ReleaseHelper::from_bytes(elf(b"release")).unwrap();
        use sha2::Digest as _;
        let want: String = sha2::Sha256::digest(elf(b"release"))
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(h.sha256(), want);
        assert_eq!(h.bytes(), elf(b"release"));
        assert!(matches!(
            ReleaseHelper::from_bytes(b"#!/bin/sh\n".to_vec()),
            Err(ReleaseError::NotElf(_))
        ));
    }

    #[test]
    fn load_checks_the_file_its_sidecar_and_its_marker() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("ud-xfer");
        assert!(matches!(
            ReleaseHelper::load(&p),
            Err(ReleaseError::Missing(_))
        ));
        std::fs::write(&p, elf(b"release")).unwrap();
        let h = ReleaseHelper::load(&p).unwrap();
        let side = d.path().join("ud-xfer.sha256");
        std::fs::write(&side, format!("{}  ud-xfer\n", h.sha256())).unwrap();
        assert_eq!(ReleaseHelper::load(&p).unwrap().sha256(), h.sha256());
        std::fs::write(&side, format!("{}  ud-xfer\n", "0".repeat(64))).unwrap();
        assert!(matches!(
            ReleaseHelper::load(&p),
            Err(ReleaseError::HashMismatch(_, _))
        ));
        std::fs::remove_file(&side).unwrap();
        let link = d.path().join("link");
        std::os::unix::fs::symlink(&p, &link).unwrap();
        assert!(matches!(
            ReleaseHelper::load(&link),
            Err(ReleaseError::NotRegular(_))
        ));
        let mut hooked = elf(b"");
        hooked.extend_from_slice(HOOKS_MARKER);
        std::fs::write(&p, hooked).unwrap();
        assert_eq!(
            ReleaseHelper::load(&p).unwrap_err(),
            ReleaseError::TestBuild(p.display().to_string())
        );
    }
}
