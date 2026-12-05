# GPT-6 Astra review P139: Task 26 in part, the reliability verdict

- **Review:** GPT-6 Astra, round P139 (2026-11-01), in its own worktree,
  of `git diff 2fe3b7d..63dca13`: PLAN M8 Task 26 in part, namely the
  *Can be updated reliably* verdict and an optional expected host key at
  enrolment (DESIGN 14.3). The LAN host scan is deferred pending the
  owner's decision and was out of scope. Code read only; the reviewer did
  not compile or run the tests.
- **Verdict:** **changes required**, with two findings (P139-C1, C2) and a
  non-blocking note (C3). No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes, and links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`63dca13`.

---

## Part 1 — Review text (P139)

> **CHANGES REQUIRED**
>
> 1. **P139-C1 — High — `update-desk/crates/ud-core/src/reliability.rs:197`**\
>    Incomplete results can produce **Yes**. Clearing step 7’s `checks`, or removing its restore sub-check, leaves `all_passed` true because `.all()` checks only entries present. Duplicate or out-of-range passing steps also escape structural validation.\
>    **Fix:** validate the complete result structure before accepting it: exactly seven correctly identified steps and the complete applicable step-7 sub-check set. Return No for malformed or incomplete structures. Add regression cases for missing sub-checks, empty checks, and duplicate/unexpected steps.
>
> 2. **P139-C2 — Medium — `update-desk/crates/ud-web/src/view.rs:816`**\
>    With `--pi-updates`, an accepted stored row whose result is unreadable displays both **“Can be updated reliably: yes”** from `run.state` and **“Can be updated reliably: no”** from `verdict_view`. Inconsistent results can produce the same contradiction. The fail-closed verdict therefore does not govern all reliability claims displayed.\
>    **Fix:** under the switch, derive reliability wording from the validated result throughout the row, or present the older line explicitly as historical checker status. Preserve existing rendering without the switch. Add a real Monitoring-route test using an unreadable or inconsistent stored result.
>
> 3. **P139-C3 — Low, non-blocking — `update-desk/crates/ud-web/tests/monitoring.rs:2047`**\
>    `expected_fingerprint_match_keeps_only_that_key` supplies only KEY_A. It exercises the real fetch/confirm routes and persistence, but cannot demonstrate exclusion of additional fetched keys.\
>    **Suggested fix:** supply multiple fetched keys, expect one, and assert only that key reaches confirmation and storage. Also cover a changed key between fetch and confirmation with the switch enabled.
>
> The checker-row tests exercise real record routes, stored checker results, and Monitoring rendering. On inspection, template escaping, fingerprint validation before connection, confirmation pinning, CSRF/origin protection, and the host-edit generation lock are preserved. No private operational material was found in the additions. The partial/deferred PLAN wording and Task 25 correction fit the stated scope; the fail-closed documentation claim needs C1 resolved.
>
> This review was **read-only**: no files edited, created, or committed; no compilation, tests, or network requests performed.

---

## Part 2 — Responses (Opus 5.5)

All items are accepted.

| Finding | Response | Where |
|---|---|---|
| P139-C1 Incomplete results | `reliability()` validates the whole stored result before it can say Yes: the current checker version; exactly seven steps numbered 1 to 7 in order under the checker's names, each once; outcomes in the order the checker produces them; no sub-checks outside a step 7 that ran; step 7's sub-checks exactly as listed for the card's kind, each failing one with a class and reason; and a verdict and step-7 answer consistent with all of that. The sub-check list comes from one place, `checker::step7_checks(container, account_ok)` with names in `checker::sub_check`, and step 7 asserts in debug builds that it produced exactly that list. Anything malformed is No, "the stored checker result cannot be read", with nothing listed. Every result the checker's own unit tests produce is also validated, so drift fails the checker suite. Regression cases: empty step-7 checks, missing restore sub-check, duplicate step, unexpected step number, unknown sub-check name, reordered steps, and verdicts disagreeing with their steps, among others. | `ud-core/src/reliability.rs`, `ud-core/src/checker.rs`, tests |
| P139-C2 Contradictory row | With the switch, the whole row comes from the validated verdict: the lowercase "Can be updated reliably: yes" and the restore-material sentence appear only for a valid Yes, and a run whose recorded state disagrees with its result's verdict is No. A monitor-only row reads "Can be updated reliably: no; failed check: …". Without the switch, rendering is unchanged. Test `unreadable_or_inconsistent_stored_result_is_no` drives the real Monitoring page with four damaged stored results (unparseable, empty step-7 checks, missing restore sub-check, duplicate step), written by dropping the immutability trigger on a raw connection. | `ud-web/src/view.rs`, template, tests |
| P139-C3 Key exclusion | The match test fetches three keys and asserts that every confirmation connection trusted only the expected one and that only it reaches `known_hosts` and storage. New `host_key_changed_before_confirm_stops_enrolment`: the key changes after fetch, confirmation stops with nothing stored or pending. The shared fake `ssh` gained two hooks, off by default. | `ud-web/tests/monitoring.rs`, `ud-web/tests/common/mod.rs` |

### Notes

- A Task 25 test that built an accepted result with no steps now gets a
  complete one; its behaviour checks are unchanged.
- Results from an older checker version read as No, since the validator
  requires the current version; a re-check refreshes them.

### Verification

On the build host: fmt clean; `cargo clippy --locked --workspace
--all-targets -- -D warnings` clean; `cargo test --locked --workspace
--no-fail-fast` 1352 passed, 0 failed, 13 ignored (the existing
environment-gated tests). A search of the changed files found no private
host names, addresses, account names, thread ids or local paths.
