//! The release scans of the account helper, as the wrapper's (PLAN Task 27
//! Part B *Static binary*). These ignored tests read the file named by
//! `UD_RELEASE_ARTIFACT`, and fail without it; the release check
//! (`ud-root/tests/release_check.rs`, run by `scripts/release-check.sh`)
//! names the path Cargo reported for its build, and runs each test exactly
//! once. `release_build_is_static_and_hook_free` checks that it is a static
//! ELF (no interpreter) and holds no test build's marker (known
//! signatures, not a proof that no unmarked hook exists): the helper's
//! test hooks (`test-hooks`, review P219) are compiled only into test
//! builds, whose marker `UD-XFER-TEST-HOOKS-BUILT` the release must not
//! hold.
//!
//! **The marker is linked** (review P221's note): a scan that finds no
//! marker proves something only if a build with the hooks holds it. The
//! program this test target builds has them (the crate's dev-dependency on
//! itself), and `a_hook_build_links_the_marker` checks that it holds the
//! marker; `release_build_with_hooks_holds_the_marker`, ignored, checks the
//! same of a static release built with `--features test-hooks` (a separate
//! target-directory setting, as hygiene; not a guarantee of physical
//! isolation). What a successful release check promises is in
//! `ud-root/tests/release_check.rs`.

use std::path::PathBuf;

/// The release artifact, as Cargo reported writing it.
/// `scripts/release-check.sh` takes the absolute path from the build's own
/// `compiler-artifact` message and names it here (`UD_RELEASE_ARTIFACT`),
/// so no target directory or target triple is assumed (review P279-C2).
fn artifact() -> PathBuf {
    let p = std::env::var_os("UD_RELEASE_ARTIFACT")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            panic!(
                "UD_RELEASE_ARTIFACT names no file: run scripts/release-check.sh, which names \
                 the file Cargo wrote"
            )
        });
    assert!(
        p.is_absolute() && p.file_name() == Some("ud-xfer".as_ref()),
        "UD_RELEASE_ARTIFACT is not an absolute path to ud-xfer: {}",
        p.display()
    );
    p
}

/// The ELF's program header types (64-bit, little-endian).
fn program_headers(b: &[u8]) -> Vec<u32> {
    let u16_at = |o: usize| u16::from_le_bytes([b[o], b[o + 1]]) as usize;
    let u64_at = |o: usize| u64::from_le_bytes(b[o..o + 8].try_into().unwrap()) as usize;
    assert_eq!(&b[..4], b"\x7fELF", "not an ELF file");
    assert_eq!(b[4], 2, "not a 64-bit ELF");
    assert_eq!(b[5], 1, "not little-endian");
    let (phoff, phentsize, phnum) = (u64_at(0x20), u16_at(0x36), u16_at(0x38));
    (0..phnum)
        .map(|i| {
            let o = phoff + i * phentsize;
            u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
        })
        .collect()
}

const MARKER: &[u8] = b"UD-XFER-TEST-HOOKS-BUILT";

fn holds(b: &[u8], needle: &[u8]) -> bool {
    b.windows(needle.len()).any(|w| w == needle)
}

/// The program as this test target built it, with the hooks: it holds the
/// marker the release scan looks for.
#[test]
fn a_hook_build_links_the_marker() {
    let path = env!("CARGO_BIN_EXE_ud-xfer");
    let b = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    assert!(holds(&b, MARKER), "{path} does not hold the marker");
}

#[test]
#[ignore = "reads a hook-enabled static release the build host made first"]
fn release_build_with_hooks_holds_the_marker() {
    let path = artifact();
    let b = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    assert!(
        holds(&b, MARKER),
        "{} does not hold the marker",
        path.display()
    );
}

#[test]
#[ignore = "reads the release artifact the build host made first"]
fn release_build_is_static_and_hook_free() {
    let path = artifact();
    let b = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    // A static-pie keeps a dynamic section for its own relocations; what
    // makes it static is that it asks for no interpreter.
    const PT_INTERP: u32 = 3;
    assert!(
        !program_headers(&b).contains(&PT_INTERP),
        "it asks for an interpreter"
    );
    for needle in [&b"UD-ROOT-TEST-HOOKS-BUILT"[..], MARKER, b"test-hooks"] {
        assert!(
            !holds(&b, needle),
            "it holds {:?}",
            String::from_utf8_lossy(needle)
        );
    }
    assert!(
        b.windows(ud_xfer::proto::PROTOCOL.len())
            .any(|w| w == ud_xfer::proto::PROTOCOL.as_bytes()),
        "it is the helper"
    );
}
