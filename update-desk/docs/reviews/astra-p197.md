# GPT-6 Astra review P197: Task 27b part 1, fixes for review P195

- **Review:** GPT-6 Astra, round P197 (2026-11-07), in its own worktree,
  of `git diff 69305e3..c89cccb`: the answers to P195, made by Opus 5.5
  through a helper session. A reused click id returns its batch only for
  the same request; the click decides freshness by one clock reading
  after the locks; a checker read failure offers Re-check on the row.
  Code read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with two findings (P197-C1 and C2)
  and non-blocking notes. P195-C1 and C2 were found closed. No private
  operational material was found.
- **Responses:** Opus 5.5 made the fixes, through a helper session, in
  the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`c89cccb`.

---

## Part 1 — Review text (P197)

> **CHANGES REQUIRED**
>
> P195-C1 and P195-C2 are closed by inspection. P195-C3 fixes the three selected read-failure classes, but remains incomplete against DESIGN 14.1 item 2.
>
> 1. **P197-C1 — Medium: the narrowed class set still suppresses Re-check for unusable version evidence.**
>
>    References: update-desk/crates/ud-core/src/update_row.rs:333; update-desk/crates/ud-core/src/update_row.rs:367; update-desk/crates/ud-core/src/checker.rs:1632; update-desk/crates/ud-core/src/checker.rs:1901; update-desk/docs/DESIGN.md:5250; update-desk/docs/DESIGN.md:5347.
>
>    **Scenario:** An accepted card’s next check reads an installed version that fails its scheme parser. The checker returns `installed_unparsed`. Inventory exits through `Control::Nothing`, says the desk cannot perform the update, and offers no Re-check. An upstream value that does not parse similarly produces `upstream_no_version`. Neither failure establishes that the update method is unavailable.
>
>    The designer’s blanket exclusion is inconsistent with item 2’s explicit Re-check behavior for missing or non-comparable evidence. Recording that exclusion under *As built* does not resolve the contradiction.
>
>    **Suggested fix:** Include `installed_unparsed`, `upstream_no_version` and `not_comparable` in the evidence-recheck classification, preserving the **No** verdict and prohibition on Update. If retaining the separate “No release in the card’s channel and pin” outcome, distinguish that verified absence from parsing failure using structured evidence; `upstream_no_version` alone covers both. Keep actual card/method incompatibilities and monitor-only capability/restore failures without a control. Reconcile DESIGN and PLAN and extend the checker-produced row tests.
>
>    `not_comparable` is presently largely defensive: steps 3 and 5 validate the versions before step 6 compares them, and unordered schemes have an explicit exception. That does not justify documenting a conflicting control policy for the class.
>
> 2. **P197-C2 — Medium: Monitoring still attributes evidence failures to an unavailable update method.**
>
>    References: update-desk/crates/ud-web/src/view.rs:786; update-desk/crates/ud-core/src/reliability.rs:45; update-desk/crates/ud-web/templates/monitoring.html:229; update-desk/crates/ud-web/tests/update_click.rs:625.
>
>    **Scenario:** A scheduled upstream read times out. Inventory correctly offers Re-check, but Monitoring renders “the desk has no way to perform this update” and explicitly says the reason is the update method, “not the row’s evidence.” Those statements misidentify this failure and contradict Inventory.
>
>    **Suggested fix:** Fix the presentation now. In `verdict_view`, use the shared, validated evidence-failure classification to render an evidence-specific explanation before falling back to `no_update.text()`. For example: “Update is unavailable because this check could not establish usable evidence. Re-check reads the evidence again.” Preserve Task 26’s `yes`, `failed`, `checks`, validation and `no_update` semantics; leave capability/restore explanations unchanged. Add a Monitoring assertion for the same failed-read fixture, including absence of the misleading method explanation.
>
> Non-blocking notes:
>
> - **P195-C1 closed.** `same_request` compares all six submitted item fields, item count and order against the immutable snapshot. The immediate transaction serializes competing writers before lookup. Identical retries return the original batch despite later state changes; different valid requests return `ClickIdReused`, mapped to HTTP 409, without writes. Counting item order is acceptable. References: update-desk/crates/ud-store/src/clicks.rs:339; update-desk/crates/ud-store/src/clicks.rs:504; update-desk/crates/ud-web/src/routes/updates.rs:104.
>
> - **P195-C2 closed.** The injectable `&dyn Clock` is sampled after the store mutex, SQLite write lock and collection of every item’s decision facts. All rows use that reading, as do the snapshot timestamp and batch-date prefix. The route passes the application clock. Later snapshot-integrity reads do not introduce another freshness decision. References: update-desk/crates/ud-store/src/clicks.rs:489; update-desk/crates/ud-store/src/clicks.rs:532; update-desk/crates/ud-store/src/clicks.rs:557; update-desk/crates/ud-web/src/routes/updates.rs:94.
>
> - **Task 24b helper:** No production caller of `insert_click_snapshot` was found. Its callers are integration tests in `ud-store/tests/enrolments.rs` and `ud-store/tests/clicks.rs`; the production route calls `click_update`. It is nevertheless a public compiled method, not a `#[cfg(test)]` method. Leaving its accepted behavior unchanged is non-blocking here. Reference: update-desk/crates/ud-store/src/clicks.rs:451.
>
> - **Tests:** The additions meaningfully cover field mismatches, retry after state changes, concurrent identical/different submissions, clock placement, freshness boundaries and actual checker-produced read failures. Useful remaining coverage includes reordered multi-item retries and Monitoring’s explanation. The lock-wait test uses a 300 ms sleep without proving the worker reached contention, and the backward-clock test changes time before invocation rather than during contention; deterministic synchronization would strengthen those claims. References: update-desk/crates/ud-store/tests/clicks.rs:557; update-desk/crates/ud-store/tests/clicks.rs:625; update-desk/crates/ud-store/tests/clicks.rs:681; update-desk/crates/ud-store/tests/clicks.rs:709.
>
> - No additional production regression or private operational material was found in the scoped diff. The reported test results were not independently executed. P196’s fixes and the specified accepted decisions remained outside this review.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5, through a helper session)

Both findings are accepted and fixed. DESIGN 14.1 *As built (PLAN Task
27b)* is updated: the decision order, the evidence classes, the
`upstream_no_version` split and the Monitoring wording. DESIGN 14.3
*Selectable rows* matches it. PLAN Task 27b has a *Review P197* entry
and marks the P195 designer's call as revised.

| Finding | Response | Where |
|---|---|---|
| P197-C1 the narrowed class set still suppresses Re-check for unusable version evidence | `installed_unparsed` and `not_comparable` join the evidence classes. `upstream_no_version` is split by the run's stored upstream read, not by the reason text. A fetch in which every release parsed and none is in the channel is a verified absence: it shows no control and reads "No release in the card's channel: nothing to update to". An unparsed release, a version that fails the scheme, or a missing read offers Re-check. A shared classification (`NoKind`: evidence, no release, or a desk reason) decides the row. The verdict stays **No**, and card or method incompatibilities and monitor-only failures keep no control. | `ud-core/src/update_row.rs`, tests |
| P197-C2 Monitoring still attributes evidence failures to an unavailable update method | Monitoring's verdict explanation uses the same classification. An evidence failure reads "No Update control: this check could not establish usable evidence. The reason is the row's evidence, not the update method; Re-check on the Inventory reads the evidence again." A verified absence has its own line. Task 26's `yes`, failed check, checks list, validation and `no_update` are unchanged, and so are the capability and restore texts. | `ud-web/src/view.rs`, tests |
| Optional: a reordered multi-item retry | Added: reordered items under a used click id are refused; the original order returns the batch. | `ud-store/tests/clicks.rs` |
| Optional: deterministic lock-wait and backwards-clock tests | Not done: the store has no busy-handler hook a test can observe, so the lock-wait test keeps its sleep. This is recorded in PLAN. | `docs/PLAN.md` |
| Other notes (P195-C1 and C2 closed; `insert_click_snapshot` has no production caller) | No change. | — |

### Notes

- **Designer's calls:**
  - A run whose stored input does not show the upstream read offers Re-check. Re-check only reads, so it can never lead to an Update.
  - An `opaque` scheme's `upstream_no_version` counts as a card problem, because that scheme never picks a release.
  - The real checker cannot produce `not_comparable`, because steps 3 and 5 validate both versions with the parser step 6 compares them with. So it is tested through a stored result and documented as a safeguard.
- **Tests:** the real checker on synthetic inputs gives these results:
  - **Re-check:** an unparsed installed version, an unparsed upstream release, an unparsed upstream version.
  - **No control:** a verified absence, an `opaque` scheme, a dpkg reader under semver.

  Separate tests cover each stored class and the Monitoring explanation, and a web test checks Monitoring's text for a failed upstream read.
- **A flaky test noticed:** one helper run failed `ud-adapters`' `registry_reader_has_cleared_env_and_timeout` with class `io` instead of `timeout` after 0.66 s. That crate is unchanged here, the binary passed alone, and the coordinator's full run passed. It is to be watched.

### Verification

The helper ran fmt, clippy and the privacy scan; all were clean. Opus 5.5 reran on the build host:
- fmt clean;
- `cargo test --locked --workspace --no-fail-fast`: 1946 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 310 root-ns tests passed.

A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
