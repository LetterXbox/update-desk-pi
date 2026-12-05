//! Owner decision 56: a test that cannot run never passes silently.
//! `helper.rs` and `mounts.rs` run the account helper, whose request code
//! is Linux-only, and are compiled only on Linux; on any other system they
//! would vanish from the run. There, these ignored tests stand in for
//! them, so the run reports them skipped, with the reason. On Linux this
//! file holds nothing. Checked by reading: the build host has no other
//! target installed.

#![cfg(not(target_os = "linux"))]

#[test]
#[ignore = "Linux only: helper.rs (the account helper on a real file system) is compiled only on Linux"]
fn helper_tests_are_linux_only() {}

#[test]
#[ignore = "Linux only: mounts.rs (the account helper's root-ns mount tests) is compiled only on Linux"]
fn mounts_tests_are_linux_only() {}
