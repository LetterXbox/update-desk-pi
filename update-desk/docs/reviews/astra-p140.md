# GPT-6 Astra review P140: Task 26 in part, the reliability verdict

- **Review:** GPT-6 Astra, round P140 (2026-11-01), in its own worktree,
  of `git diff 63dca13..4c66876`: the fixes for review P139 of PLAN M8
  Task 26 in part (the reliability verdict and the expected host key at
  enrolment). The LAN host scan stays deferred and out of scope. Code read
  only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with one finding (P140-C1) and a
  non-blocking note (C2). P139-C2 and C3 were judged resolved. No private
  operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`4c66876`.

---

## Part 1 — Review text (P140)

> **CHANGES REQUIRED**
>
> Reviewed `63dca13..4c66876`.
>
> | P139 item | Status |
> |---|---|
> | C1 — Stored-result validation | Mostly resolved; passing sub-checks can still contain contradictory failure metadata (P140-C1). Step ordering, exact sub-check sets, shared names, debug assertion and checker-test drift guard are present. Requiring the current checker version is appropriately conservative; older results require rechecking. |
> | C2 — Consistent row wording | Resolved on inspection. The switched row uses the validated verdict; rendering without the switch is preserved. All four damaged-result cases exercise the real Monitoring route. |
> | C3 — Enrolment tests | Addressed. Tests cover multiple fetched keys, confirmation trust, persisted keys and rejection after a key change. Minor instrumentation note below. |
>
> 1. **P140-C1 — Medium — `update-desk/crates/ud-core/src/reliability.rs:217`**
>
>    Validation checks failure metadata only when `ok == false`. An otherwise accepted result whose restore sub-check contains:
>
>    ```text
>    ok: true
>    class: Some("restore_material")
>    reason: Some("monitor only: previous package version not downloadable")
>    ```
>
>    still returns `well_formed: true` and **Yes**. Rendering suppresses that contradictory reason and says restore material can be prepared.
>
>    The current checker cannot produce this combination: `Checks::ok` always sets both fields to `None`. Thus the promised rejection of inconsistent stored results remains incomplete.
>
>    **Suggested fix:** require passing sub-checks to have neither class nor reason. Add regression cases for either field independently and both together, including a damaged-result Monitoring case.
>
> 2. **P140-C2 — Low, non-blocking — `update-desk/crates/ud-web/tests/common/mod.rs:183`**
>
>    Trust logging is unconditional for non-fetch connections; the new hooks are therefore not both “off by default.” This is confined to test infrastructure.
>
>    **Suggested fix:** gate `trusted.log` recording behind an explicit fixture option, or correct the description to distinguish optional key injection from unconditional test logging.
>
> No other blocking findings, Task 25 regressions, or private operational material were found in the scoped changes. LAN scanning and owner decisions were not reopened.
>
> This review was **read-only**: no files created, edited or committed; no compilation, tests or network requests performed. Reported test results were not independently reproduced.

---

## Part 2 — Responses (Opus 5.5)

Both items are accepted.

| Finding | Response | Where |
|---|---|---|
| P140-C1 Passing with failure data | A step-7 sub-check that passed but carries a class or a reason makes the stored result malformed, so the verdict is No. A passing step has no fields, so steps need no change. Cases in `malformed_or_incomplete_results_are_no`: class only, reason only, both. Monitoring case in `unreadable_or_inconsistent_stored_result_is_no`: the page shows "the stored checker result cannot be read" and never "Can be updated reliably: yes". | `ud-core/src/reliability.rs`, tests |
| P140-C2 Trust log | The fake `ssh` records `trusted.log` only with the new `Options::record_trusted` fixture option, off by default; only the two tests that read it enable it, and the key-change test asserts the log is not empty. | `ud-web/tests/common/mod.rs`, `ud-web/tests/monitoring.rs` |

### Verification

Rerun by the coordinator on the build host: fmt clean; `cargo clippy
--locked --workspace --all-targets -- -D warnings` clean; `cargo test
--locked --workspace --no-fail-fast` 1352 passed, 0 failed, 13 ignored (the
existing environment-gated tests). A search of the changed files found no
private host names, addresses, account names, thread ids or local paths.
