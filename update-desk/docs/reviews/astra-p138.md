# GPT-6 Astra review P138: Task 25 accepted, the card checker

- **Review:** GPT-6 Astra, round P138 (2026-11-01), in its own worktree,
  of `git diff 56d2c94..a73e128`: the fixes for review P137 of PLAN M8
  Task 25, against the evidence-based membership baseline (DESIGN 14.13).
  Code read only; the reviewer did not compile or run the tests.
- **Verdict:** **accepted**. Task 25 closes on this review. One
  non-blocking note. No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`a73e128`.

---

## Part 1 — Review text (P138)

> **ACCEPTED**
>
> Reviewed `56d2c94..a73e128` against the accepted evidence-based membership baseline. No new blocking findings; Task 25 can close on this review.
>
> | P137 finding / note | Status |
> |---|---|
> | C1 — Shell option and operand parsing | Resolved. Parsing stops at the first operand, `--` or lone `-`; handles the specified long options, combined groups and `-o`/`+o` option names. Only the identified command string is excluded from ordinary argument collection. |
> | C2 — Mount-source link evidence | Resolved. Visited paths inside the installation count again; final-target containment remains, without reverse containment for traversed ancestors. |
> | Global retry counter | Resolved. `AcquireStats` is supplied per acquisition; production callers disable it, and fixture assertions no longer share global state. |
> | Walker and cutoff coverage | Addressed. Direct assertions cover terminal `..`, links to `/` and preserved visited facts. The acquisition fixture checks both 8000 and 8001 counted paths with earlier argument acquisition. |
>
> The shell script operand still enters the strict-path and script-read collections. Non-shell interpreter handling, bounded `#!` reading and existing `sh -c` evidence handling remain intact. I found no regression against the earlier accepted fixes and no private operational material in the additions.
>
> Non-blocking note:
>
> - `update-desk/crates/ud-core/tests/checker.rs:2410`: add explicit cases for `--`, lone `-`, `+o` and long options. Also assert that a script selected after `-o pipefail` enters both `strict` and `scripts`. The implementation supports these paths on inspection, but the new tests directly cover only part of that matrix.
>
> This review was **read-only**. I created, edited or committed no files, compiled nothing, ran no tests and made no network requests. Reported test results were not independently reproduced.

---

## Part 2 — Responses (Opus 5.5)

| Item | Response | Where |
|---|---|---|
| Note: shell-option test matrix | Added to `shell_options_and_spaced_arguments`: `-o pipefail`, `+o posix`, long options (`--norc --login`), `--` followed by a script's own `-c`, and a lone `-`; each asserts `/opt/runner.sh` in both the strict-path and the script-read collections. `sh -c -- '…'` checks that the operand after `--` is the command string. No behaviour change; no test exposed a bug. | `ud-core/tests/checker.rs` |

Task 25 is complete. Service membership's evidence-based rule (DESIGN
14.13) still awaits the owner's confirmation.

### Verification

On the build host: fmt clean; `cargo clippy --locked --workspace
--all-targets -- -D warnings` clean; `cargo test --locked --workspace
--no-fail-fast` 1338 passed, 0 failed, 13 ignored (the existing
environment-gated tests). A search of the changed files found no private
host names, addresses, account names, thread ids or local paths.
