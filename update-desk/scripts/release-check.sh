#!/usr/bin/env bash
# The release check of the two static programs shipped beside the desk,
# the root wrapper (`ud-root`) and the account helper (`ud-xfer`) (owner
# decision 56; reviews P279 to P282). It runs the ignored test
# `release_check` of `crates/ud-root/tests/release_check.rs`, which builds
# through Cargo itself, decodes Cargo's JSON messages with `serde_json`
# (nothing beyond Cargo is needed on the host), and runs the release
# scans; that file's comment is the full contract.
#
# What success means: exit status 0 AND the final line `release-check: ok`
# mean that, for each program, a successful plain-release Cargo invocation
# in this run selected the reported artifact; that exact artifact passed
# the defined static and hook-signature checks; and no later operation of
# the check that could modify it ran before exit. A corresponding
# hook-enabled artifact passed its marker check in this run. Cargo may
# have reused its cache (a successful build invocation, not necessarily a
# new compilation); the marker check shows the marker is detectable for
# the selected configuration, not that any unmarked hook would be found.
#
# After any failure or interruption (the script then exits non-zero and
# prints no `release-check: ok`), the release paths are unspecified: do
# not ship them on that run's authority. Hook builds use a separate
# target-directory setting as hygiene; physical isolation is not
# guaranteed.
#
# Scope: the check assumes trusted Cargo, compiler, linker, build scripts
# and test execution; stable source and configuration during the run; and
# no independent process modifying its inputs or output trees. It does not
# defend against maliciously prepared trees or tools that falsify build or
# check results.
#
# Usage: scripts/release-check.sh
# It runs the `cargo` on PATH in this workspace.
set -euo pipefail
cd "$(dirname "$0")/.."

trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP

log=$(mktemp)
trap 'rm -f -- "$log"' EXIT

cargo test --locked -p ud-root --test release_check -- --ignored --exact release_check \
  --nocapture --test-threads 1 2>&1 | tee "$log"
# The test ran (its own last line) and was the one test run, and passed.
if ! grep -qx '== both releases passed their checks' "$log" ||
  ! grep -q '^test result: ok\. 1 passed; 0 failed' "$log"; then
  echo "release-check: the release check did not run and pass" >&2
  exit 1
fi
echo "release-check: ok"
