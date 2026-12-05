# GPT-6 Astra review P279: Task 28c Part D batch 1, changes required

- **Review:** GPT-6 Astra, round P279 (2026-11-15), in its own worktree,
  of `git show 981756f` (Part D batch 1: dead code, honest skips, the
  JavaScript and release scripts, documentation addresses; decisions 56
  and 58). Code read only; both scripts were syntax-checked, nothing was
  built or run.
- **Verdict:** **changes required.** The removals are sound and dispatch
  stays exhaustive, but some capability-dependent tests still skip
  silently (P279-C1, Medium), and the release script's cleanup can miss
  the hook-enabled build when Cargo's output layout differs (P279-C2,
  Medium). Keeping the keyring stays an owner question.
- **Responses:** answered in 397bb75; superseded in part by the P282
  contract (built in 81179b0 and 09fd983); confirmed at P284.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to `981756f`.

---

## Part 1 — Review text (P279)

> **CHANGES REQUIRED**
>
> 1. **P279-C1 — Medium: silent skips remain within batch 1’s scope.**  
>    Evidence: `update-desk/crates/ud-read/tests/helper.rs:329` accepts **any** value of `UD_SKIP_ROOT_NS`, including `0`, then uses captured `eprintln!` and returns successfully. The namespace macros at `update-desk/crates/ud-root/tests/root_ns.rs:81` and `update-desk/crates/ud-xfer/tests/mounts.rs:81` likewise hide their notices during ordinary passing runs.
>
>    Other capability-dependent cases remain silent: the real noexec case at `update-desk/crates/ud-exec/tests/helper_probe.rs:369`, attribute cases at `update-desk/crates/ud-xfer/tests/helper.rs:930`, and root-user exclusions at `update-desk/crates/ud-adapters/tests/apt.rs:431`, `:1285`, `:1305`, and `:1317`.
>
>    **Failure scenario:** a restricted build environment reports successful tests without showing that namespace, mount, attribute, or permission coverage did not execute. This contradicts `update-desk/docs/DESIGN.md:5226`.
>
>    **Required change:** apply consistent, uncaptured skip reporting to these paths, identifying the test and skipped subcase. Require exactly `1` wherever an explicit skip variable controls permission to skip; otherwise fail. Include root-wrapper ACL skips in that sweep. These are unfinished batch 1 changes, not batch 2’s assertion improvements.
>
> 2. **P279-C2 — Medium: release cleanup can target a different file from Cargo’s hook build.**  
>    Evidence: `update-desk/scripts/release-check.sh:28` assumes the output directory; `:33` deletes only its `release/<program>` path. Neither build at `:59` or `:64` pins that layout. The scanners independently assume the same layout at `update-desk/crates/ud-root/tests/release.rs:29` and `update-desk/crates/ud-xfer/tests/release.rs:24`.
>
>    **Failure scenario:** with `CARGO_BUILD_TARGET=x86_64-unknown-linux-gnu`, Cargo writes the hook-enabled binary under the target-triple directory. The marker test reads the wrong path, fails, and cleanup leaves the actual hook-enabled release behind. Cargo’s configured `build.target-dir` creates a similar mismatch. Relative `CARGO_TARGET_DIR` also resolves differently inside package-root test processes.
>
>    **Required change:** establish one authoritative absolute artifact path shared by builds, scans, and cleanup. Explicitly control or support Cargo’s target configuration, and reject unsupported configurations before building hooks. Verify failure cleanup against that actual artifact location.
>
> The removed APIs have no remaining production callers, and the examined store migrations preserve their assertions. Verb dispatch remains exhaustive; surviving refusal encodings are unchanged. The new Linux placeholders do not suppress Linux tests. No private operational details were found.
>
> Keeping setup/observer APIs and promised interfaces is justified. Keyring retention remains an explicit owner-resolution item under `update-desk/docs/PLAN.md:10517`; it should not be represented as completed decision-56 removal. Gap tests, weak assertions, and table merges remain batch 2.
>
> Review was read-only. Both scripts passed `bash -n`; no builds or tests were run.

---

## Part 2 — Responses

- **C1 (Medium), answered in 397bb75.** One shared file,
  `tests/support/skip.rs`, included by path, decides and reports every
  capability-dependent skip: a `SKIPPED` line written past the harness's
  capture, and a whole test that cannot run fails unless its variable is
  exactly `1`, with partial cases reported. Later refined: P280-C1 (whole
  tests need permission) and, under the P282 contract, the noexec probe's
  recorded `mount(2)` results (B1 to B3) and the literal source guard (C1,
  C2), built in 81179b0.
- **C2 (Medium), answered in 397bb75; superseded by the P282 contract.**
  The script took the plain release's path from Cargo's own
  `compiler-artifact` message and removed the file after a failure. That
  clean-up was replaced at P280 and withdrawn at P282 (A2: after a failure
  the release paths are unspecified); the string parsing gave way to
  `serde_json` decoding with exact artifact selection (A5), built in
  81179b0.
