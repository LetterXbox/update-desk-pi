# GPT-6 Astra review P18: findings and responses

- **Review:** GPT-6 Astra, round P18 (2026-10-26), of PLAN Task 11 parts
  2–3 (quiescence advisories and lifts; unpinned execution), Task 12
  (Review and Batches pages) and the P17 fixes, range `0dd8787..c100e47`,
  in its own worktree.
- **Verdict:** changes required: 5 Important (C1–C5) and 1 Minor (C6).
  No Critical findings. P17-C1 to C8 resolved.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text. A link to the reviewer's scratch is
removed; nothing else is changed.

---

## Part 1 — Review text (P18)

> **P18: changes required — Critical: 0 / Important: 5 / Minor: 1.**
>
> Reviewed `0dd8787..c100e47`, at `c100e47ff1a6bb6fa6a721d9633bf7e8208f68fa`.
>
> **P17 dispositions**
>
> - **P17-C1 — Resolved.** Dispatch samples the clock after acquiring the SQLite write transaction. The transaction-lock/expiry regression passes.
> - **P17-C2 — Resolved at dispatch.** Claim identity, lease validity and required holds are checked transactionally; lapsed renewal is refused. Handling lease loss *during execution* remains defective: P18-C4 below.
> - **P17-C3 — Resolved for the reported races.** Settlement couples successful state comparison with hold release. Stale recovery and late worker results retain quarantine and do not report completion. Both regressions pass.
> - **P17-C4 — Resolved.** Recovery reconciles running/pending batches, interrupted releases and finalization. An additional test interrupted recovery after quarantine was committed; subsequent recovery preserved quarantine, finalized the batch and was idempotent.
> - **P17-C5 — Resolved.** Signal termination produces uncertainty and quarantine. The surviving-child regression passes.
> - **P17-C6 — Resolved for dispatch history.** Conflicting dispatch inserts, identity changes and exit rewrites are rejected. The newly added resource-hold guards have a separate replacement loophole: P18-C1.
> - **P17-C7 — Resolved.** Frozen-probe publication checks the revision before starting the check and against the check’s catalog revision when appending. Changed-probe and unchanged-probe cases pass.
> - **P17-C8 — Resolved.** Absent SSH fields preserve legacy encoding. The version-9 migration and canonical-hash regressions pass.
>
> **Findings**
>
> 1. **P18-C1 — Important — A quarantined hold remains replaceable through the active-resource unique index.**  
>    `update-desk/crates/ud-store/src/migrations/0012_executor_guards.sql:34`
>
>    The insert guard checks only `hold_id`. An `INSERT OR REPLACE` with a fresh or omitted ID can instead collide with `resource_holds_active(resource)`. With recursive triggers disabled, SQLite deletes the quarantined row without invoking its delete trigger.
>
>    **Evidence:** `p18_replace_hold_via_active_resource_unique_index` returned `Ok(1)`. Quarantined hold 1, generation 1, was replaced by held hold 2 with no generation or dispatch association. No owner lift claim existed; foreign keys and all triggers were enabled.
>
>    **Fix:** Guard collisions on the active-resource unique index as well as the primary key. Test replacement with both omitted and different hold IDs. This is a storage-invariant failure, not evidence of an exposed SQL endpoint.
>
> 2. **P18-C2 — Important — An early end marker silently hides collateral changes.**  
>    `update-desk/crates/ud-exec/src/unpinned.rs:42`
>
>    `parse_listing` stops at the first end marker and ignores all remaining output. An output containing additional pages, entries or errors is therefore accepted as complete.
>
>    **Evidence:** `p18_trailing_listing_rows_must_not_be_ignored` supplied the approved component, the end marker, then another component. The synthetic updater changed that other component from `3.0.0` to `9.0.0`. The batch returned `completed` / `verified_installed`.
>
>    **Fix:** Require the marker to terminate the listing. Reject subsequent nonblank content, duplicate markers and trailing errors before dispatch and during post-step verification.
>
> 3. **P18-C3 — Important — A failed unpinned installer bypasses collateral verification.**  
>    `update-desk/crates/ud-exec/src/lib.rs:547`
>
>    A known nonzero exit returns immediately as `step_failed`, before `unpinned::after_step`. An installer can partially change components outside its approved effect set and then fail; those changes receive no collateral check or observation.
>
>    **Evidence:** `p18_failed_step_still_checks_collateral` changed both the approved component and an unrelated component, then exited 1. History ended with `step_failed: exit 1`; the unrelated change was never reported.
>
>    **Fix:** Run the frozen post-step collateral check after known exits of dispatched unpinned installers, including nonzero exits. Preserve the failed-exit evidence and report collateral mismatches or unavailable verification; retain exclusion until those checks finish.
>
> 4. **P18-C4 — Important — Lease expiry during a dispatched step is ignored.**  
>    `update-desk/crates/ud-exec/src/lib.rs:389`
>
>    `leased` discards failed renewal results and returns the transport result without checking ownership or lease validity. Refusing to renew a lapsed lease therefore does not implement DESIGN §5.2’s required uncertainty/quarantine transition.
>
>    **Evidence:** `p18_expired_running_lease_keeps_quarantine` advanced the test clock beyond the lease while the step result remained pending, allowing heartbeat attempts against the expired lease. The executor subsequently returned `completed` / `verified_installed` and released every hold. The persisted lease remained expired.
>
>    **Fix:** Propagate renewal failure and check lease ownership when accepting completion. An expired dispatched claim must enter uncertainty with quarantine; a later exit must not silently release that quarantine.
>
> 5. **P18-C5 — Important — Stop strands an approved batch that has no executor.**  
>    `update-desk/crates/ud-web/src/routes/batches.rs:96`
>
>    After restart, an approved-but-unstarted batch has no worker. Stop only sets its flag. Start then refuses it, but its state remains `approved`, so it continues blocking replacement approvals until expiry.
>
>    **Evidence:** `p18_stop_unstarted_batch_releases_membership` received 200 from Stop, 409 from Start, and 409 when approving a newly rendered replacement: the record was “already in an unfinished batch.” The original batch remained `approved`.
>
>    **Fix:** Transactionally stop an unstarted approval, mark pending items `not_started`, and release its nonterminal membership reservation. Preserve the existing finish-current-step behavior for running batches.
>
> 6. **P18-C6 — Minor — Review omits frozen probe details.**  
>    `update-desk/crates/ud-web/src/view_batches.rs:34`  
>    `update-desk/crates/ud-web/src/view_batches.rs:200`
>
>    Probe rendering omits the selected output stream; installed-evidence rendering omits the observed executable path. Both affect frozen execution or drift checks, despite the page claiming approval freezes exactly what it shows.
>
>    **Evidence:** `p18_frozen_probe_stream_and_installed_path_visible` supplied a stderr probe and a distinct observed path. Neither appeared in Review.
>
>    **Fix:** Display each probe’s stream and the frozen installed executable path. Extend the disclosure test beyond argv and environment values.
>
> **Satisfactory findings**
>
> - All eight new POST route families rejected missing sessions, invalid CSRF tokens, foreign Origins and cross-site Fetch Metadata. Approval and lift require recent authentication.
> - Basket tampering and duplicate selection were rejected. Concurrent double approval created one batch and one dispatch; replay was rejected.
> - Untrusted record names, item details and event text were escaped. Raw stored stdout/stderr is not rendered by these templates.
> - Ordinary upstream/candidate drift, missing listing markers, collateral additions/removals and target mismatches fail closed.
> - Advisory checks do not lift quarantine. Busy results block lifts; hold/generation binding and fixed attestation work.
> - Legitimate lifts, increasing quarantine generations and dispatch associations continue working under migration 0012.
>
> **Verification**
>
> All Cargo builds/tests used `--offline --locked -j 4`, with build output and temporary state under the permitted P18 scratch directory.
>
> - `cargo test -p ud-core -p ud-store -p ud-exec -p ud-sched`: **236 passed, 1 ignored**, including all 14 P17 regressions.
> - `cargo test -p ud-web --test review --test csrf --test auth`: **29 passed**.
> - `cargo test -p ud-adapters --test render`: **25 passed**.
> - Independent `reviewer_p18` additions: **4 passed, 6 failed**, reproducing the findings above.
> - Eight targeted mutations: **all detected**—upstream target, candidate target, completeness marker, collateral comparison, busy-lift refusal, generation binding, recent authentication and Origin enforcement.
> - Scoped library/binary clippy with `-D warnings`, workspace formatting and `git diff --check`: **passed**.
>
> No timing flake was observed. Existing tests using fixed delays to await activity remain less reliable than explicit synchronization.
>
>
> **Limits and final integrity**
>
> No external network, real-host SSH, real package-manager execution, model calls or prohibited-path reads were performed. Web tests used only `127.0.0.1` with synthetic transports and scratch state; their servers stopped. Browser interaction and production SSH execution were not certified.
>
> Branch: `t3/review-p18-update-desk`  
> HEAD: `c100e47ff1a6bb6fa6a721d9633bf7e8208f68fa`  
> Status: **clean**, with empty staged and unstaged diffs. No commits, pushes or tracked-file modifications.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P18-C1 | Quarantined hold replaceable through the active-resource index | Migration 0013 replaces the hold insert guard: an insert is refused when its hold id exists **or** when it is active (`held`/`quarantined`) and the resource already has an active hold. Claims insert only after checking for an active holder, so they are unaffected; released history rows still insert. The other guarded tables' unique keys (batches `plan_id`, dispatches `step_id`, primary keys) were already covered. | `quarantined_hold_cannot_be_replaced_by_resource` (p18.rs: omitted and different ids, held and quarantined). | Resolved |
| P18-C2 | Rows after the end marker ignored | The marker must end the listing: any later non-blank line (another entry, a second marker, an error) makes it incomplete, before dispatch and after the step. `parse_listing` is now public for a direct test. | `listing_rows_after_the_end_marker_stop_before_dispatch`, `listing_end_marker_must_end_it` (unpinned.rs). | Resolved |
| P18-C3 | Failed unpinned step skipped the collateral check | `finish_dispatch` gains `release_on_failure`; unpinned items keep their holds after a known nonzero exit, run the frozen listing check, then settle: `verify_mismatch` for changes outside the effect set (detail keeps the exit), `verify_unavailable` for a failed listing, else `step_failed`. Members are not held to their target after a failure. "Did not start" still releases at once (nothing ran). | `failed_step_still_checks_collateral`, `failed_step_with_clean_collateral_is_step_failed`, `failed_step_keeps_holds_through_the_collateral_check` (unpinned.rs). | Resolved |
| P18-C4 | Lease expiry during a step ignored | `leased` reports whether every renewal succeeded, plus a final renewal when the step ends (covering steps shorter than one heartbeat). A lapsed or foreign lease makes the outcome unknown: `uncertain` with quarantine, then `needs_decision`, the exit kept in the reason; nothing is released. | `lease_lost_during_step_quarantines` (p18.rs: with heartbeats, and with only the final check). | Resolved |
| P18-C5 | Stop stranded an unstarted approval | `request_stop` ends an `approved` batch in the same transaction: `stopped`, pending items `not_started` (*stopped before the batch started*), freeing its records. If the executor already moved it to `running`, only the flag is set as before (the executor's `approved → running` compare-and-set fails after a Stop). | `stop_ends_an_unstarted_batch` (p18.rs), `stop_unstarted_batch_frees_its_records` (ud-web review.rs: Stop 200, Start 409, a new approval runs). | Resolved |
| P18-C6 | Review omitted probe stream and installed path | Probe lines show `reads stdout`/`reads stderr`; the installed line shows `at <path>` when one was observed. | `review_shows_probe_stream_and_installed_path`. | Resolved |

**Mutation checks.** Each fix was reverted on its own (10 mutations) and
its regression test re-run: all detected. The first run let one survive
(releasing holds at a failed unpinned exit), which led to
`failed_step_keeps_holds_through_the_collateral_check`.

**Verification.** `cargo test --workspace`: 445 passed, 2 ignored; clippy with
`-D warnings` and `cargo fmt --check` clean.
