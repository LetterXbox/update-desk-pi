//! The release scans of the root wrapper (PLAN Task 27 Part B *Static
//! binary*, review P145-C6), as the account helper's
//! (`ud-xfer/tests/release.rs`). These ignored tests read the file named by
//! `UD_RELEASE_ARTIFACT`, and fail without it; the release check
//! (`release_check.rs`, run by `scripts/release-check.sh`) names the path
//! Cargo reported for its build, and runs each test exactly once.
//!
//! - `release_build_is_static_and_hook_free`: it asks for no interpreter,
//!   holds none of the test hooks' strings (the marker
//!   `UD-ROOT-TEST-HOOKS-BUILT`, the test verb, the hook and stub paths and
//!   the fault names), and none of the install script's text, which is the
//!   desk's (`ud_root_proto::bundle`). Of the patterns, only two production
//!   controls match: `DPKG_FRONTEND_LOCKED` and `DPkg::NoTriggers=true`.
//!   These are known signatures, not a proof that no unmarked hook exists.
//! - `release_build_with_hooks_holds_the_marker`: a scan that finds no
//!   marker proves something only if a build with the hooks holds it, so
//!   the release check builds the same release with `--features
//!   test-hooks` (a separate target-directory setting, as hygiene; not a
//!   guarantee of physical isolation) and runs this on it (PLAN Task 28
//!   Part B2b, as review P221's note for the helper). The test build's own
//!   check is root-ns `test_build_carries_the_hooks_marker`.
//!
//! What a successful release check promises, and what it does not, is in
//! `release_check.rs`.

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
        p.is_absolute() && p.file_name() == Some("ud-root".as_ref()),
        "UD_RELEASE_ARTIFACT is not an absolute path to ud-root: {}",
        p.display()
    );
    p
}

fn read() -> Vec<u8> {
    let path = artifact();
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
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

const MARKER: &str = "UD-ROOT-TEST-HOOKS-BUILT";

/// What a build with the test hooks holds (PLAN Task 27, As built Part B
/// and D2a/D2b, the release scan's list): two of them are production
/// controls the release keeps ([`PRODUCTION`]).
const PATTERNS: &[&str] = &[
    "/hook/",
    "/hook/fail-backup",
    "/hook/fail-outcome-read",
    "/hook/fail-outcome-write",
    "/hook/fail-state-write",
    "/hook/fail-store-after-rename",
    "/hook/fail-store-metadata",
    "/hook/path-event",
    "/hook/path-limits",
    // PLAN Task 28 Part B2d: the root read's hooks.
    "/hook/read-limits",
    "/hook/mountinfo",
    "/hook/fs-as",
    "/hook/automount",
    // PLAN Task 28 Part B2d, second slice.
    "/hook/uid-as",
    "/hook/fail-sha256-read",
    // Review P330-5: the acceptance marker unreadable.
    "/hook/acceptance-unavailable",
    // Review P330-3: the request's elapsed time.
    "/hook/request-elapsed",
    // Review P331-5: a stalled durable write.
    "/hook/stall-after-outcome",
    // Review P333-3: the judgement's retry window.
    "/hook/retry-window",
    "/stub/",
    "/stub/docker/containers.json",
    "/stub/docker/orphan.json",
    "/stub/service-fails",
    "/stub/service-changed",
    "/stub/show-next/",
    "/stub/jobs",
    "/stub/jobs-fail",
    "/usr/bin/true",
    "ABORT_AFTER_SUBMIT",
    "COMPOSE_REMOVE_ORPHANS",
    "DPKG_FRONTEND_LOCKED",
    "DPkg::NoTriggers=true",
    "PAUSE_AFTER_CLAIM",
    MARKER,
    "UD-XFER-TEST-HOOKS-BUILT",
    "UD_ROOT_TEST",
    "UD_ROOT_TEST_ABORT_AFTER_SUBMIT",
    "UD_ROOT_TEST_PAUSE_AFTER_CLAIM",
    "archive-sync",
    "chmod-before-open",
    "dir-sync ",
    "double-loading npm config as global",
    "grow-on-read",
    "manifest-crash",
    "manifest-intent",
    "manifest-rename",
    "manifest-sync",
    "manifest-write",
    "occupy-probe",
    "occupy-probe-create",
    "path-dir-sync",
    "path-file-sync",
    "probe-sync",
    "probe-unsupported",
    "reconcile-crash",
    "reconcile-sync",
    "restore-built-crash",
    "restore-file-sync",
    "restore-named-crash",
    "restore-parent-sync",
    "restore-record",
    "restore-record-sync",
    "restore-rename-crash",
    "retire-crash",
    "swap-before-check",
    "swap-before-remove",
    "swap-before-rename",
    "swap-probe",
    "swap-probe-cleanup",
    "test-echo",
    "test-hooks",
];

/// The patterns a release keeps: production controls, not hooks.
const PRODUCTION: &[&str] = &["DPKG_FRONTEND_LOCKED", "DPkg::NoTriggers=true"];

/// The install script's own text (`ud_root_proto::bundle`): the desk's,
/// never linked into the wrapper.
const SCRIPT_TEXT: &[&str] = &[
    "update-desk install: refused",
    "@REQUEST_KEY@",
    "@XFER_SHA256@",
    "update-desk.ud-old",
    "previous rule was put back",
    "release account helper the desk offered",
    // PLAN Task 28b Part 1.
    "the desk's key installed for",
    "previous home was moved to",
];

fn holds(b: &[u8], needle: &[u8]) -> bool {
    b.windows(needle.len()).any(|w| w == needle)
}

#[test]
#[ignore = "reads a hook-enabled static release the build host made first"]
fn release_build_with_hooks_holds_the_marker() {
    let b = read();
    assert!(
        holds(&b, MARKER.as_bytes()),
        "{} does not hold the marker",
        artifact().display()
    );
}

#[test]
#[ignore = "reads the release artifact the build host made first"]
fn release_build_is_static_and_hook_free() {
    let b = read();
    // A static-pie keeps a dynamic section for its own relocations; what
    // makes it static is that it asks for no interpreter.
    const PT_INTERP: u32 = 3;
    assert!(
        !program_headers(&b).contains(&PT_INTERP),
        "it asks for an interpreter"
    );
    let found: Vec<&str> = PATTERNS
        .iter()
        .copied()
        .filter(|p| holds(&b, p.as_bytes()))
        .collect();
    println!("patterns: {}", PATTERNS.len());
    println!("matches: {found:?}");
    assert_eq!(found, PRODUCTION, "only the production controls match");
    for s in SCRIPT_TEXT {
        assert!(!holds(&b, s.as_bytes()), "it holds the script's {s:?}");
    }
    assert!(
        holds(&b, ud_root_proto::WRAPPER_PATH.as_bytes()),
        "it is the wrapper"
    );
}
