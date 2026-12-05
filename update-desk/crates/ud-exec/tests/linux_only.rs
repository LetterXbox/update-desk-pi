//! Owner decision 56: a test that cannot run never passes silently.
//! `run_user.rs` and `helper_probe.rs` run the account helper's Linux-only
//! code on real processes, and are compiled only on Linux; on any other
//! system they would vanish from the run. There, these ignored tests stand
//! in for them, so the run reports them skipped, with the reason. On Linux
//! this file holds nothing. Checked by reading: the build host has no
//! other target installed.

#![cfg(not(target_os = "linux"))]

#[test]
#[ignore = "Linux only: run_user.rs (user-level items through the real account helper) is compiled only on Linux"]
fn run_user_tests_are_linux_only() {}

#[test]
#[ignore = "Linux only: helper_probe.rs (the account helper's exec probe) is compiled only on Linux"]
fn helper_probe_tests_are_linux_only() {}
