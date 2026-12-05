# GPT-6 Astra review P144: Task 27 Part A accepted

- **Review:** GPT-6 Astra, round P144 (2026-11-01), in its own worktree,
  of `git diff ed69cb9..7b5e77a`: the fixes for review P143 of PLAN M8
  Task 27 Part A (enrolment accounts and the host capability record).
  Code read only; the reviewer did not compile or run the tests.
- **Verdict:** **accepted**, with two non-blocking test notes (P144-C1,
  C2). Task 27 Part A closes; Parts B to E follow. No private operational
  material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes. Line numbers refer
to `7b5e77a`.

---

## Part 1 — Review text (P144)

> **ACCEPTED**
>
> No blocking findings in `git diff ed69cb9..7b5e77a`. Two non-blocking notes:
>
> 1. **P144-C1 — Low:** `update-desk/crates/ud-web/tests/capability.rs:963`\
>    `fail-idun-deploy` fails enrolment’s preliminary identity probe, before capability’s own login probe runs. Only `fail-date` is exercised during re-check.\
>    **Suggested fix:** add re-check cases for `fail-idun-deploy` and `fail-idun-demo` to directly cover both capability login failures.
>
> 2. **P144-C2 — Low:** `update-desk/crates/ud-web/tests/capability.rs:1065`\
>    The wrong-key case proves neither call log grows and compares the relevant persisted state. The empty-`known_hosts` case checks only SSH count and enrolment state, leaving its broader preservation claim incompletely asserted.\
>    **Suggested fix:** repeat the full state comparison and probe-log assertion, expecting `known_hosts` to remain empty.
>
> The reviewed error paths use fixed messages without exposing SSH/login diagnostic text, including key fetch, quoting, identity, confirmation and re-check. Existing error classes remain unchanged. Discovery and helper staging are outside the login-probe scope; retaining their redacted errors is consistent with P143-C1.
>
> The failure hooks are off by default and isolated per fixture. Static inspection found no new timing dependency, regression against Tasks 24b–26, or private operational material in the diff.
>
> The review was **read-only**. No files were created, edited or committed; no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5)

Both notes are taken up in the commit that adds this file.

| Note | Response | Where |
|---|---|---|
| P144-C1 Re-check login failures | `login_probe_failures_never_show_ssh_text` now also fails `id -un` through the transport login (`fail-idun-deploy`) and through a per-user login (`fail-idun-demo`) during a re-check, which skips enrolment's identity probe, so both of the capability probe's own login failures are covered. They answer class `connect`, "Could not connect to the host.", and class `capability`, "the login of demo did not answer". The assertions are the same as for the other cases: no diagnostic text in the response, the page or the database bytes, and the earlier record kept. | `ud-web/tests/capability.rs` |
| P144-C2 Empty `known_hosts` case | The empty-`known_hosts` phase of `recheck_refused_before_probing_when_the_recorded_key_is_gone` now repeats the full comparison of the saved state: the enrolment record, host key, identity, catalog revision and `known_hosts` contents. It also checks the 409 message, that neither the ssh call log nor the probe log grew, and that `known_hosts` is empty before and after. The comparison is a helper shared by both phases. | `ud-web/tests/capability.rs` |

### Notes

- Two existing tests were extended, so the test count is unchanged. DESIGN
  and PLAN are unchanged.

### Verification

On the build host: fmt clean; `cargo clippy --locked --workspace
--all-targets -- -D warnings` clean; `cargo test --locked --workspace
--no-fail-fast` 1379 passed, 0 failed, 13 ignored (the existing
environment-gated tests). A search of the changed files found no private
host names, addresses, account names, thread ids or local paths.
