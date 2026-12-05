# GPT-6 Astra review P19: findings and responses

- **Review:** GPT-6 Astra, round P19 (2026-10-26), of the P18 fixes,
  range `c100e47..c68984a`, in its own worktree.
- **Verdict:** changes required: 2 Important (C1, C2) and 1 Minor (C3).
  P18-C1, C2, C5 and C6 resolved; C3 and C4 partially resolved (the
  remainders are P19-C1 and C2).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text. Links to the reviewer's scratch are
removed; nothing else is changed.

---

## Part 1 — Review text (P19)

> **P19: changes required — Critical: 0 / Important: 2 / Minor: 1.**
>
> Reviewed `c100e47..c68984a`, at `c68984acab861f05e1803bffa7adc6ff5a559eef`.
>
> P18 dispositions:
>
> - **C1 — Resolved.** Active-resource replacement is rejected; released history and claims after a lift still work.
> - **C2 — Resolved.** Trailing rows, duplicate markers and trailing errors are rejected.
> - **C3 — Partially resolved.** Failed exits receive collateral checks during uninterrupted execution. Recovery can silently discard an unfinished check: P19-C1.
> - **C4 — Partially resolved.** Both original lease-loss cases quarantine correctly. Final renewal still accepts stale time across lock contention: P19-C2.
> - **C5 — Resolved.** Stop ends unstarted approvals and frees their records. Concurrent Start/Stop checks passed.
> - **C6 — Resolved.** Review displays probe streams and observed installed paths.
>
> **P19-C1 — Important — Recovery silently drops an unfinished failed-step collateral check.**
>
> `update-desk/crates/ud-exec/src/lib.rs:590`  
> Direct interactions: `ud-store/src/exec.rs:654`, `:607`, `:807`.
>
> `finish_dispatch(..., false, ...)` persists terminal state `step_failed` before awaiting the collateral check. If the executor stops during that await, startup recovery excludes the item from `interrupted_items`, releases its holds and finalizes the batch without reporting incomplete verification.
>
> **Evidence:** `p19_failed_collateral_check_survives_restart` changed an unrelated component to `9.0.0`, exited 1, then suspended the post-step listing. After dropping the executor and running recovery, the batch was `failed`, the item remained `step_failed`, holds were empty, and history contained only `exit 1`. No collateral result or unavailable-verification warning appeared.
>
> **Suggested fix:** Persist a recoverable pending-verification state. Recovery must either complete the comparison using durable baseline evidence or explicitly report unavailable verification/require a decision before finalization.
>
> **P19-C2 — Important — Final renewal can accept a lease that expires while waiting for SQLite.**
>
> `update-desk/crates/ud-exec/src/lib.rs:390`  
> Direct interaction: `ud-store/src/exec.rs:406`.
>
> The renewal closure samples `now` before acquiring the database write lock. `renew_lease` compares the stored expiry against that stale timestamp. A lock wait crossing expiry can therefore return success; completion then releases holds despite the persisted lease already being expired.
>
> **Evidence:** Both reproductions returned `completed` / `verified_installed` with no active holds:
>
> - Real clock: 150 ms lease, approximately 400 ms write-lock contention.
> - Controlled clock with the web’s 120-second lease: final renewal sampled `10:00`, the clock advanced under the lock to `10:03`, and the accepted lease remained `10:02`.
>
> **Suggested fix:** Acquire an immediate transaction, then sample the clock and validate/extend ownership inside it—the same ordering already used for dispatch authorization.
>
> **P19-C3 — Minor — The new lease regression does not detect removal of heartbeat renewal.**
>
> `update-desk/crates/ud-exec/tests/p18.rs:84`
>
> Replacing the heartbeat branch with an empty body still passes `lease_lost_during_step_quarantines`: final renewal detects the deliberately expired lease in both variants.
>
> **Evidence:** Ten targeted mutations were detected; heartbeat removal survived. An independent positive test—a normal two-second step with a 600 ms lease—passed unchanged and failed with heartbeat renewal removed.
>
> **Suggested fix:** Add a normal step lasting longer than its lease that must complete successfully through renewals.
>
> Other satisfactory results:
>
> - Real-clock 125-second steps with 120-second leases completed normally. Stop near completion allowed the current item to verify and left the next item `not_started`.
> - Fifty executor Start/Stop races and twelve concurrent web Start/Stop trials left no stranded active items or holds.
> - Lease expiry during preflight, candidate checking or pre-dispatch listing produced `not_started`, zero dispatches and released holds.
> - A failed installer followed by a listing error produced `verify_unavailable`, preserved the exit detail and released holds.
> - All original P18 reproductions now pass.
>
> Verification used `PATH=$HOME/.cargo/bin:$PATH`, scratch-local build/state directories, and `--offline --locked -j 4` for builds/tests:
>
> - `cargo test -p ud-core -p ud-store -p ud-exec -p ud-sched`: **264 passed, 1 ignored**, including 20 copied reviewer-fixture tests.
> - `cargo test -p ud-web --test review --test csrf --test auth --test reviewer_p18`: **45 passed**.
> - Independent P19 tests: **7 passed; 3 failed**, reproducing the two Important findings.
> - Scoped library/binary Clippy with `-D warnings`, workspace formatting and `git diff --check`: **passed**.
>
> The 2.7 GiB build output was removed; test processes and servers ended.
>
> I did not run the entire workspace suite or certify browser interaction, production SSH or real installers. No external network/model calls, real package-manager execution, prohibited-path reads, commits or pushes were performed.
>
> Final integrity: branch `t3/review-p19-update-desk`; HEAD `c68984acab861f05e1803bffa7adc6ff5a559eef`; **clean**, with empty staged and unstaged diffs.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P19-C1 | Recovery dropped an unfinished post-failure collateral check | A failed unpinned step now waits in the non-final state `checking_collateral` (holds kept) instead of `step_failed`; the check settles it. Recovery lists `checking_collateral` items and makes them `verify_unavailable` with a reason naming the unknown collateral changes; the baseline listing is not durable, so the check cannot be completed later. Holds are then released: the installer had exited. The batch is finalized only after that. | `interrupted_collateral_check_after_failure_is_reported` (the reviewer's reproduction), `failed_step_with_failed_listing_is_verify_unavailable`, `lease_lapse_before_dispatch_starts_nothing` (unpinned.rs). | Resolved |
| P19-C2 | Final renewal used a stale time across lock contention | `renew_lease` takes the lease length and the clock and reads the clock inside its `IMMEDIATE` transaction, as dispatch does. | `renewal_reads_the_clock_inside_its_transaction` (p19.rs). | Resolved |
| P19-C3 | Heartbeat removal undetected | Added a real-clock step of 1.5 s with a 500 ms lease that must complete through renewals. | `long_step_completes_through_renewals` (p19.rs). | Resolved |

**Mutation checks.** Each fix was reverted on its own (4 mutations:
failure made final at once, recovery skipping the new state, clock read
before the transaction, heartbeat removed) and its test re-run: all
detected.

**Verification.** `cargo test --workspace`: 450 passed, 2 ignored;
clippy with `-D warnings` and `cargo fmt --check` clean.
