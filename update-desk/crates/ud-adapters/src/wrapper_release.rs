//! The release root wrapper the desk offers in each host's install bundle
//! (DESIGN 14.4 *As built (Part E)*; PLAN Task 27 Part E).
//!
//! The desk never builds it. The release artifact is built as documented
//! (`cargo rustc --release -p ud-root --bin ud-root -- -C
//! target-feature=+crt-static`) and shipped beside the desk, or named with
//! `serve --root-wrapper FILE`. It is read once, at start
//! (**designer's call**), so the bytes offered for download and the
//! SHA-256 the install script checks are always the same file's:
//! - a regular file (not a link), at most [`RELEASE_MAX`] bytes, starting
//!   with the ELF magic;
//! - **refused when built with the test hooks**: its bytes contain
//!   [`HOOKS_MARKER`], which a `test-hooks` build embeds (review P145-C6);
//! - **refused when its SHA-256 is not the one published beside it**:
//!   when a sidecar `<file>.sha256` exists (the first word of its first
//!   line, as `sha256sum` writes it), the file's SHA-256 must equal it
//!   (**designer's call**). Without a sidecar the computed SHA-256 is
//!   shown, for comparison with the release's.
//!
//! The account helper's release (PLAN Task 28 Part B2b) is read the same
//! way ([`crate::xfer_release`], through [`read_release`] and
//! [`check_release`]), against its own marker.

use std::path::{Path, PathBuf};
use std::sync::Arc;

/// What a `test-hooks` build of the wrapper embeds (PLAN Task 27 Part B,
/// review P145-C6). Kept here, on the desk's side, so the release wrapper
/// cannot carry the string.
pub const HOOKS_MARKER: &[u8] = b"UD-ROOT-TEST-HOOKS-BUILT";

/// The largest wrapper file read (**designer's call**; the static release
/// build is a few MiB).
pub const RELEASE_MAX: u64 = 64 * 1024 * 1024;

/// The file name of the wrapper beside the desk's own program.
pub const BESIDE_EXE: &str = "ud-root";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReleaseError {
    #[error("{0}: no release build there")]
    Missing(String),
    #[error("{0}: not a regular file")]
    NotRegular(String),
    #[error("{0}: larger than a release build can be")]
    TooLarge(String),
    #[error("{0}: not an ELF executable")]
    NotElf(String),
    #[error(
        "{0}: built with the test hooks (it contains the test-build marker); offer the release \
         build"
    )]
    TestBuild(String),
    #[error("{0}: its SHA-256 is not the one in {1}")]
    HashMismatch(String, String),
    #[error("{0}: the sidecar SHA-256 file cannot be read")]
    BadSidecar(String),
}

/// The release wrapper, as read at start.
#[derive(Debug, Clone)]
pub struct ReleaseWrapper {
    bytes: Arc<Vec<u8>>,
    sha256: String,
}

impl ReleaseWrapper {
    /// `ud-root` beside the running program.
    pub fn beside_exe() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        Some(exe.parent()?.join(BESIDE_EXE))
    }

    /// Reads and checks the wrapper at `path` (see the module text).
    pub fn load(path: &Path) -> Result<ReleaseWrapper, ReleaseError> {
        let (bytes, sha256) = read_release(path, &[HOOKS_MARKER])?;
        Ok(ReleaseWrapper {
            bytes: Arc::new(bytes),
            sha256,
        })
    }

    /// Checks wrapper bytes: the ELF magic, the size, and no test-build
    /// marker. Errors name `(bytes)`; [`ReleaseWrapper::load`] names the
    /// file instead.
    pub fn from_bytes(bytes: Vec<u8>) -> Result<ReleaseWrapper, ReleaseError> {
        let (bytes, sha256) = check_release(bytes, &[HOOKS_MARKER])?;
        Ok(ReleaseWrapper {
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

/// Reads the release file at `path` and checks it as [`check_release`]
/// does, then against its sidecar `<path>.sha256` when there is one (see
/// the module text): its bytes and SHA-256. Errors name the file.
pub(crate) fn read_release(
    path: &Path,
    markers: &[&[u8]],
) -> Result<(Vec<u8>, String), ReleaseError> {
    let name = path.display().to_string();
    let m = std::fs::symlink_metadata(path).map_err(|_| ReleaseError::Missing(name.clone()))?;
    if !m.file_type().is_file() {
        return Err(ReleaseError::NotRegular(name));
    }
    if m.len() > RELEASE_MAX {
        return Err(ReleaseError::TooLarge(name));
    }
    let bytes = {
        use std::io::Read as _;
        let f = std::fs::File::open(path).map_err(|_| ReleaseError::Missing(name.clone()))?;
        let mut b = Vec::new();
        f.take(RELEASE_MAX + 1)
            .read_to_end(&mut b)
            .map_err(|_| ReleaseError::Missing(name.clone()))?;
        b
    };
    let (bytes, sha256) = check_release(bytes, markers).map_err(|e| e.named(&name))?;
    let mut side = path.as_os_str().to_owned();
    side.push(".sha256");
    let side = PathBuf::from(side);
    if std::fs::symlink_metadata(&side).is_ok() {
        let side_name = side.display().to_string();
        let text = std::fs::read(&side)
            .ok()
            .filter(|t| t.len() <= 4096)
            .and_then(|t| String::from_utf8(t).ok())
            .ok_or_else(|| ReleaseError::BadSidecar(side_name.clone()))?;
        let want = text
            .split_ascii_whitespace()
            .next()
            .map(str::to_ascii_lowercase)
            .ok_or_else(|| ReleaseError::BadSidecar(side_name.clone()))?;
        if want != sha256 {
            return Err(ReleaseError::HashMismatch(name, side_name));
        }
    }
    Ok((bytes, sha256))
}

/// Checks release bytes: at most [`RELEASE_MAX`], the ELF magic, and none
/// of the test builds' `markers`; their SHA-256. Errors name `(bytes)`.
pub(crate) fn check_release(
    bytes: Vec<u8>,
    markers: &[&[u8]],
) -> Result<(Vec<u8>, String), ReleaseError> {
    let name = "(bytes)".to_owned();
    if bytes.len() as u64 > RELEASE_MAX {
        return Err(ReleaseError::TooLarge(name));
    }
    if !bytes.starts_with(b"\x7fELF") {
        return Err(ReleaseError::NotElf(name));
    }
    if markers
        .iter()
        .any(|m| bytes.windows(m.len()).any(|w| w == *m))
    {
        return Err(ReleaseError::TestBuild(name));
    }
    let sha256 = crate::helper::sha256_hex(&bytes);
    Ok((bytes, sha256))
}

impl ReleaseError {
    fn named(self, name: &str) -> ReleaseError {
        let n = name.to_owned();
        match self {
            ReleaseError::Missing(_) => ReleaseError::Missing(n),
            ReleaseError::NotRegular(_) => ReleaseError::NotRegular(n),
            ReleaseError::TooLarge(_) => ReleaseError::TooLarge(n),
            ReleaseError::NotElf(_) => ReleaseError::NotElf(n),
            ReleaseError::TestBuild(_) => ReleaseError::TestBuild(n),
            ReleaseError::HashMismatch(_, s) => ReleaseError::HashMismatch(n, s),
            ReleaseError::BadSidecar(s) => ReleaseError::BadSidecar(s),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn elf(extra: &[u8]) -> Vec<u8> {
        let mut b = b"\x7fELF\x02\x01\x01".to_vec();
        b.extend_from_slice(extra);
        b
    }

    fn dir() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn release_bytes_are_hashed() {
        let w = ReleaseWrapper::from_bytes(elf(b"release")).unwrap();
        let want: String = Sha256::digest(elf(b"release"))
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(w.sha256(), want);
        assert_eq!(w.bytes(), elf(b"release"));
    }

    #[test]
    fn test_build_and_non_elf_refused() {
        let mut hooked = elf(b"..");
        hooked.extend_from_slice(HOOKS_MARKER);
        hooked.extend_from_slice(b"..");
        assert_eq!(
            ReleaseWrapper::from_bytes(hooked).unwrap_err(),
            ReleaseError::TestBuild("(bytes)".into())
        );
        assert!(matches!(
            ReleaseWrapper::from_bytes(b"#!/bin/sh\n".to_vec()),
            Err(ReleaseError::NotElf(_))
        ));
    }

    #[test]
    fn load_checks_the_file_and_its_sidecar() {
        let d = dir();
        let p = d.path().join("ud-root");
        assert!(matches!(
            ReleaseWrapper::load(&p),
            Err(ReleaseError::Missing(_))
        ));
        std::fs::write(&p, elf(b"release")).unwrap();
        let w = ReleaseWrapper::load(&p).unwrap();
        // A matching sidecar, as `sha256sum` writes it.
        let side = d.path().join("ud-root.sha256");
        std::fs::write(&side, format!("{}  ud-root\n", w.sha256())).unwrap();
        assert_eq!(ReleaseWrapper::load(&p).unwrap().sha256(), w.sha256());
        // A mismatching one refuses the wrapper.
        std::fs::write(&side, format!("{}  ud-root\n", "0".repeat(64))).unwrap();
        assert!(matches!(
            ReleaseWrapper::load(&p),
            Err(ReleaseError::HashMismatch(_, _))
        ));
        std::fs::write(&side, "").unwrap();
        assert!(matches!(
            ReleaseWrapper::load(&p),
            Err(ReleaseError::BadSidecar(_))
        ));
        std::fs::remove_file(&side).unwrap();
        // A link is not offered.
        let link = d.path().join("link");
        std::os::unix::fs::symlink(&p, &link).unwrap();
        assert!(matches!(
            ReleaseWrapper::load(&link),
            Err(ReleaseError::NotRegular(_))
        ));
        // A test build is refused by name.
        let mut hooked = elf(b"");
        hooked.extend_from_slice(HOOKS_MARKER);
        std::fs::write(&p, hooked).unwrap();
        let e = ReleaseWrapper::load(&p).unwrap_err();
        assert_eq!(e, ReleaseError::TestBuild(p.display().to_string()));
    }
}
