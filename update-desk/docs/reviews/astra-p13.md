# GPT-6 Astra review P13: findings and responses

- **Review:** GPT-6 Astra, round P13 (2026-10-26), verifying the answers
  to P12 ([astra-p12.md](astra-p12.md)) and giving a verdict on Task 20a
  (`56bb973..3ec4e92`).
- **Reviewed:** through `3ec4e92`. The reviewer reported a clean checkout
  with HEAD unchanged.
- **Verdict:** changes required: 2 Minor (C1, C2). No Critical or Important
  findings. P12-C1 resolved; P12-C2 partially resolved (continued as
  P13-C1). No remaining Important authorization or disclosure blocker in
  Task 20a.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text; nothing is changed.

---

## Part 1 — Review text (P13)

> **P13: changes required — Critical: 0 / Important: 0 / Minor: 2.**
>
> **P12 dispositions**
>
> - **P12-C1 resolved.** Compared the serialized `ProposedSpec` fields and explicit `CustomStep::pair_digest` inputs against the rendered page. Command IDs, argv, purposes, parsers, step references, scope, effects, source fields, and the execution-context preimage are disclosed before confirmation. Context text is correctly escaped. The layout issue below remains.
> - **P12-C2 partially resolved.** The regression now exercises the router and detects the old handler under normal scheduling, but its detection remains timing-dependent.
>
> **P13-C1 — Minor: the router regression can pass with the non-atomic handler.**
>
> Location: `update-desk/crates/ud-web/tests/monitoring.rs:1792`.
>
> The writer sleeps 500 ms without synchronizing with the handler's reads. If those reads start after dismissal commits, even the old handler rejects acceptance, so the test passes without exercising the vulnerable interleaving.
>
> Scratch mutation results:
>
> - Current handler: **3/3 passed**.
> - Restored old handler: **3/3 failed**, returning HTTP 200 as expected.
> - Old handler with an injected 750 ms delay before its first read: **3/3 incorrectly passed**.
>
> Suggested fix: synchronize dismissal with the handler reaching its write attempt after validation, using a test hook or busy notification. Assert that this phase occurred and join the writer. Increasing the sleep does not guarantee coverage.
>
> **P13-C2 — Minor: long execution-context paths expand the page horizontally.**
>
> Locations: `update-desk/crates/ud-web/templates/monitoring.html:70` and `:151`.
>
> The new context `<code>` elements sit outside `ul.proposed`, so they do not receive its `overflow-wrap:anywhere` rule.
>
> A valid synthetic 1,954-character identity path, stored and rendered through real application paths, expanded a 1,280-pixel browser viewport to **14,167 pixels before Trust** and **14,667 pixels before Attest**. Contract text and some controls moved off-screen. Short paths rendered normally; HTML-sensitive characters remained literal text.
>
> Suggested fix: apply wrapping to both context elements and add a browser overflow assertion. A browser-only CSS probe restored both pages to their normal **1,265-pixel content width**.
>
> **Verification**
>
> All builds ran in scratch with the specified toolchain and offline flags.
>
> - `cargo test -j 4 --offline --locked --workspace`: **313 passed, 0 failed, 2 ignored helpers**. All three browser tests executed successfully with `UD_PLAYWRIGHT_NODE`, `UD_HEADED=1`, and `DISPLAY=:1`.
> - `cargo clippy -j 4 --offline --locked --workspace --all-targets -- -D warnings`: **passed**.
> - `cargo fmt --all --check`: **passed**.
> - `git diff --check 56bb973..3ec4e92`: **passed**.
> - Final targeted run: **34 monitoring tests and 11 independent scratch checks passed**.
> - Six rendered browser cases verified context text and escaping; the long-path cases reproduced P13-C2.
>
> Task 20a has no remaining Important authorization or digest-disclosure blocker identified in this review. The two Minor issues above prevent unconditional acceptance. Live updates, actual remote execution, model integration, and future M5 safeguards were not exercised.
>
> Removed **2.351 GiB** of scratch build output. Final integrity: branch **main**, HEAD **3ec4e92916b5bee3d948bad8d4240633720e1cc8**; `git status --porcelain=v1 --untracked-files=all` empty; staged and unstaged diffs empty.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P13-C1 | Race test timing-dependent | A test seam on the store, `Store::set_catalog_write_hook` (`#[doc(hidden)]`): a hook that runs once, on the saving thread, just before the next catalog save opens its write transaction, in both `save_catalog` and `accept_suggestion`. That is after the route's reads and on the save path the old handler also used. The test's hook performs the dismissal through a second SQLite connection and records that it ran; the test asserts it ran, then 422 and an unchanged catalog. No sleeps. | `accept_route_loses_race_with_dismissal`: 3/3 pass with the fix; 3/3 fail with the old handler, also with a 750 ms delay before its first read. | Resolved |
| P13-C2 | Long contexts widen the page | Both *Runs in:* elements carry `code.ctx`, which wraps anywhere. | New browser test `long_execution_context_does_not_widen_the_page` (`tests/browser/no_overflow.mjs`): a 1,900-character synthetic identity path, one suggestion before Trust and one record before Attest, at 1,280 px. Page width stays within the viewport. Red without the rule (scroll width 14,458 px). | Resolved |
