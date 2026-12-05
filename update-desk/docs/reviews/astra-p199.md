# GPT-6 Astra review P199: Task 27b part 1, fixes for review P197

- **Review:** GPT-6 Astra, round P199 (2026-11-07), in its own worktree,
  of `git diff e2c4fa6..cc8291f`: the answers to P197, made by Opus 5.5
  through a helper session. Unusable version evidence offers Re-check;
  `upstream_no_version` is split by the stored read into a verified
  absence and a parse failure; Monitoring explains evidence failures by
  the same classification as the Inventory row. Code read only; the
  reviewer did not compile or run the tests.
- **Verdict:** **accepted**, with two low-severity notes (P199-C1 and
  C2), none blocking. P197-C1 and C2 were found closed, and no stored
  input was found able to promote a refusal to Update. This closes Task
  27b part 1. No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`cc8291f`.

---

## Part 1 — Review text (P199)

> **ACCEPTED**
>
> P197-C1 and P197-C2 are closed for the supported production paths. DESIGN 14.1 item 2, its updated “As built” description, and PLAN agree with the implementation.
>
> - `installed_unparsed` and `not_comparable` now offer Re-check. Missing or unusable upstream evidence also offers Re-check, while a verified channel absence offers no control. The pin distinction is correct: `version` ignores the pin; `eligible` applies it. The explicit `opaque` exception matches the selector’s behavior. References: update-desk/crates/ud-core/src/update_row.rs:397; update-desk/crates/ud-core/src/version/mod.rs:294; update-desk/crates/ud-adapters/src/checker.rs:447.
> - Changing or corrupting the stored input cannot promote a **No** verdict to Update through this classification: every branch returns Re-check or Nothing. Malformed results retain Task 26’s refusal; method and monitor-only capability/restore failures retain no control. Reference: update-desk/crates/ud-core/src/update_row.rs:447.
> - Monitoring now explains evidence failures accurately through the same classification. Reliability validation, `no_update`, the failed-check summary, Yes semantics, and the checks list are unchanged. References: update-desk/crates/ud-web/src/view.rs:791; update-desk/crates/ud-web/src/view.rs:863; update-desk/crates/ud-core/src/reliability.rs:305.
> - The added tests meaningfully cover the requested classes, malformed results, Monitoring’s failed-read explanation, and reordered click retries. No additional blocking regression or private operational material was found in the scoped diff. Reported test results were not independently executed.
>
> Non-blocking notes:
>
> 1. **P199-C1 — Low: strengthen the “verified absence” predicate and its producer-level coverage.**
>
>    References: update-desk/crates/ud-core/src/update_row.rs:419; update-desk/crates/ud-core/src/version/mod.rs:320; update-desk/crates/ud-core/tests/checker.rs:3167.
>
>    **Scenario:** A tampered stored read with `version: None`, `eligible: Some(...)`, and `unparsed: 0` is classified as a verified absence despite contradictory fields. Separately, the generic digest selector returns no version and zero parse failures for multiple distinct in-channel digests. The production container reader supplies one digest, so I found no normal container path triggering that ambiguity. Neither case enables Update.
>
>    **Suggested improvement:** Require consistent absence fields and conservatively classify ambiguous digest inputs as evidence failures. Add tests that obtain `Fetched` fields through the actual eligibility selector, including channels and pins; the new checker tests construct those fields directly.
>
> 2. **P199-C2 — Low: the reported timeout-test flake plausibly originates before the timeout.**
>
>    References: update-desk/crates/ud-adapters/tests/checker_acquire.rs:600; update-desk/crates/ud-adapters/src/transport/process.rs:60; update-desk/crates/ud-adapters/src/transport/process.rs:92; update-desk/crates/ud-adapters/src/checker.rs:829.
>
>    **Scenario:** An early process-spawn failure—for example resource exhaustion during parallel subprocess-heavy tests—is mapped to `io` before the ten-second timeout is installed. Pipe/wait errors also map to `io`. That is consistent with an approximately 0.66-second failure, although the available evidence does not establish its cause.
>
>    **Suggested improvement:** Capture the underlying transport error in test-only diagnostics on failure. Keep the timeout assertion strict; do not accept `io` as equivalent.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5)

The review is accepted as written. Its two low-severity notes are taken
up in a follow-up change.

| Note | Response | Where |
|---|---|---|
| P199-C1 strengthen the verified-absence predicate and its producer-level coverage | The follow-up will require consistent absence fields, classify ambiguous digest inputs as evidence failures, and add tests that obtain the read through the real eligibility selector, with channels and pins. Neither case enables Update. | `ud-core/src/update_row.rs`, tests |
| P199-C2 the timeout-test flake plausibly originates before the timeout | The follow-up will capture the underlying transport error in the test's failure output; the timeout assertion stays strict. | `ud-adapters/tests/checker_acquire.rs` |

### Notes

- Task 27b part 1 is closed, after rounds P195, P197 and P199. Part 2 (a selection of rows in one click, and Re-check of one card) is under review as P200.
- This change touches documentation only, so the P197 verification stands: 1946 passed, 0 failed, 13 ignored; all 310 root-ns tests passed.
