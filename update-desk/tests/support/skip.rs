//! How a test that cannot run all or part of itself says so (owner
//! decision 56; reviews P279-C1, P280-C1, P282). Capability-dependent
//! skips in the workspace go through here, included by path by each test
//! crate that needs it (there is no shared test crate):
//! `#[path = "<to update-desk>/tests/support/skip.rs"] mod skip;`.
//!
//! - A whole test that cannot run ([`or_fail`]) **fails**, unless its skip
//!   variable (one of the constants below, such as [`ROOT_NS`]) is exactly
//!   `1` (review P145-C8): any other value, or none, is a failure.
//! - A part of a test that the machine's file system or kernel cannot
//!   exercise, while the rest of the test still checks something real, or
//!   a test whose case does not exist for the account running it (root),
//!   is reported and the rest runs ([`report`]). A test whose subject
//!   would not run at all is a whole test, above (review P280-C1).
//! - An attribute probe counts only `ENOTSUP` as the file system's or
//!   kernel's lack of support ([`supported`]); any other error fails the
//!   test conservatively, because it is not classified as unsupported.
//!
//! Either way the line `SKIPPED: <test>: <what>: <why>` is written to the
//! terminal itself (`std::io::stderr()`), which the test harness does not
//! capture, so it shows in an ordinary passing `cargo test` run.
//!
//! **The names of the skip variables live here only.** The source guard in
//! `crates/ud-core/tests/skip_rule.rs` checks that no scanned source but
//! this file (by its exact workspace path) contains [`VARIABLE_PREFIX`]
//! literally, comments included. That is a literal-source rule: it does
//! not prove that a name cannot be assembled at run time, escaped, or
//! supplied from elsewhere. Its notice lint is best effort (its own
//! comments list the limits); the inventory of capability-dependent skips
//! comes from reading the tests.

#![allow(dead_code)]

use std::ffi::OsStr;
use std::io::Write as _;

/// The prefix of every skip variable's name, and the source guard's needle.
pub const VARIABLE_PREFIX: &str = "UD_SKIP_";
/// User and mount namespaces (the root-ns tests of `ud-root` and `ud-xfer`,
/// and `ud-read`'s bind-mount test).
pub const ROOT_NS: &str = "UD_SKIP_ROOT_NS";
/// A Node runtime with Playwright (`UD_PLAYWRIGHT_NODE`): the browser tests.
pub const BROWSER: &str = "UD_SKIP_BROWSER";
/// `/usr/bin/python3`: the `ud-adapters` `local` tests that run it.
pub const PYTHON: &str = "UD_SKIP_PYTHON";
/// `/usr/bin/ssh`: `ssh_compat_accepts_installed_openssh_if_present`.
pub const SSH: &str = "UD_SKIP_SSH";
pub const DPKG: &str = "UD_SKIP_DPKG";
/// Extended attributes: the two `root_ns.rs` tests whose subject they are.
pub const XATTR: &str = "UD_SKIP_XATTR";
/// The real noexec mount case's preparation: running `bwrap`, entering the
/// namespace, the bind mount (`ud-exec`'s `helper_probe.rs`).
pub const NOEXEC: &str = "UD_SKIP_NOEXEC";
/// A name for the rule's own tests and fixtures only.
pub const EXAMPLE: &str = "UD_SKIP_EXAMPLE";

/// The notice lint's needles (best effort; see `skip_rule.rs`): the start
/// of a string literal that begins like a skip notice.
pub const NOTICE_NEEDLES: &[&str] = &["\"NOTICE", "\"SKIPPED"];
/// The word the notice lint also looks for in a printing macro's arguments.
pub const NOTICE_WORD: &str = "NOTICE";
/// A notice the lint must find: a multi-line printing macro whose message
/// mentions a skip.
pub const NOTICE_FIXTURE: &str = "eprintln!(\n    \"notice: a part is skipped ({})\",\n    e\n);";

/// Whether a skip variable's value allows a skip: exactly `1`.
pub fn permits(value: Option<&OsStr>) -> bool {
    value.is_some_and(|v| v == "1")
}

/// The running test's name: the harness runs each test on a thread named
/// after it.
pub fn test_name() -> String {
    std::thread::current()
        .name()
        .unwrap_or("(unnamed test)")
        .to_owned()
}

/// How every skip line starts.
pub const NOTICE_START: &str = "SKIPPED: ";

/// The line [`report`] writes.
pub fn line(what: &str, why: &str) -> String {
    format!("{NOTICE_START}{}: {what}: {why}", test_name())
}

/// Reports that `what` of the running test did not run, because `why`.
pub fn report(what: &str, why: &str) {
    let _ = writeln!(std::io::stderr().lock(), "{}", line(what, why));
}

/// What a missing capability means for `what` of the running test, given
/// `value`, the skip variable `var`'s: `Ok` with the `SKIPPED` line to
/// write when `value` is exactly `1`, else `Err` with the failure.
pub fn decide(value: Option<&OsStr>, var: &str, what: &str, why: &str) -> Result<String, String> {
    if permits(value) {
        Ok(line(what, &format!("{why} ({var}=1)")))
    } else {
        Err(format!(
            "{}: {what} cannot run here: {why}; set {var}=1 (exactly 1) to skip it",
            test_name()
        ))
    }
}

/// `what` of the running test cannot run here, because `why`: returns
/// (after writing the `SKIPPED` line) only when the skip variable `var` is
/// exactly `1`; otherwise panics, so the test fails.
pub fn or_fail(var: &str, what: &str, why: &str) {
    match decide(std::env::var_os(var).as_deref(), var, what, why) {
        Ok(line) => {
            let _ = writeln!(std::io::stderr().lock(), "{line}");
        }
        Err(failure) => panic!("{failure}"),
    }
}

/// The errors that mean the file system or kernel does not support an
/// operation: `ENOTSUP` (on Linux the same number as `EOPNOTSUPP`), which
/// `setxattr(2)` returns when extended attributes, or the attribute's
/// namespace (a POSIX ACL's `system.posix_acl_*`), are not supported or
/// are disabled (designer's call: only that errno). Any other error, such
/// as `EINVAL`, `EPERM` or `EACCES`, fails the test conservatively,
/// because it is not classified as unsupported; it does not necessarily
/// mean the test's set-up is broken.
const NOT_SUPPORTED: &[i32] = if cfg!(target_os = "linux") {
    &[95]
} else if cfg!(target_os = "macos") {
    &[45, 102]
} else {
    &[]
};

/// Whether `result`, a capability probe's for `what`, shows the operation
/// supported: `Ok` is `true`; an error in [`NOT_SUPPORTED`] is `false`;
/// any other error panics, so the test fails conservatively rather than
/// skipping.
pub fn supported<T, E: Into<std::io::Error>>(what: &str, result: Result<T, E>) -> bool {
    match result {
        Ok(_) => true,
        Err(e) => {
            let e: std::io::Error = e.into();
            if e.raw_os_error().is_some_and(|n| NOT_SUPPORTED.contains(&n)) {
                false
            } else {
                panic!(
                    "{}: {what} failed ({e}), an error not classified as the file system's \
                     or kernel's lack of support, so the test fails conservatively",
                    test_name()
                )
            }
        }
    }
}
