# GPT-6 Astra review P20: findings and responses

- **Review:** GPT-6 Astra, round P20 (2026-10-26), of the P19 fixes,
  range `c68984a..0368a29`, in its own worktree.
- **Verdict:** accepted, with 1 Minor finding (C1). P19-C1 to C3
  resolved. The reviewer considers M2 Tasks 9–12 (reviewed P15–P20)
  acceptable to proceed to a real-installer trial on a disposable VM.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text. A link to the reviewer's worktree is
reduced to its path text and a scratch location is removed; nothing else
is changed.

---

## Part 1 — Review text (P20)

> **P20: accepted — Critical: 0 / Important: 0 / Minor: 1.**
>
> Reviewed `c68984a..0368a29`.
>
> P19 dispositions:
>
> - **P19-C1 — Resolved.** Interrupted failed-step collateral checks recover as `verify_unavailable`, explicitly name the unknown collateral changes, release holds and finalize the batch.
> - **P19-C2 — Resolved.** Renewal samples the clock inside its immediate transaction. Both original contention reproductions now retain quarantine and return `needs_decision`. A separate bounded controlled-clock variant also passed.
> - **P19-C3 — Resolved.** Removing heartbeat renewal now fails the new positive test. The unchanged test passed 20 consecutive runs; no flakiness observed, though its 500 ms lease remains sensitive to scheduling stalls.
>
> **P20-C1 — Minor — Successful-step recovery incorrectly reports “interrupted before dispatch.”**
>
> Location: `update-desk/crates/ud-exec/src/lib.rs:873`. Related paths: `ud-exec/src/lib.rs:657` and `ud-store/src/exec.rs:857`.
>
> A successful unpinned installer performs its collateral check while the item is `step_done`. Interrupting that check sends recovery through `InterruptedBeforeDispatch`, producing a misleading explanation and omitting the unfinished collateral check.
>
> **Evidence:** `p20_successful_pending_check_is_not_before_dispatch` installed the target, changed an unrelated component to `9.0.0`, exited 0 and suspended the listing. Recovery produced:
>
> - Item: `needs_decision`, detail: `interrupted before dispatch`.
> - History: `step_done: exit 0`, followed by that contradictory detail.
> - Batch: `failed`; holds released; installer ran exactly once.
>
> **Suggested fix:** Distinguish recovery after a completed step from recovery before dispatch. Explicitly report that the installer exited but verification—including collateral comparison—is incomplete.
>
> This behavior predates this range and was examined under the requested regression focus. It remains Minor because recovery requires a decision, performs no retry and never claims verified installation.
>
> Other satisfactory results:
>
> - `checking_collateral` remains active through hold cleanup, Stop and expiry handling.
> - Gate 6 blocks another approval while the batch is running.
> - Web pages display the pending state and failed-exit evidence; Accept observation, Start and quarantine actions reject inappropriate requests.
> - Recovery settles and finalizes correctly, including after Stop, and is idempotent.
> - The successful path’s `step_done` is also non-final; its problem is recovery reporting, not premature success.
>
> Verification used scratch copies, `PATH=$HOME/.cargo/bin:$PATH`, scratch-local build/state directories, and `--offline --locked -j 4`:
>
> - Core/store/executor/scheduler tests: **277 passed, 1 ignored**. The original controlled-clock reproduction ran separately: **1 passed**.
> - Web `review`, `csrf`, `auth`, and copied reviewer tests: **46 passed**.
> - **All ten copied P19 checks passed**, including 125-second lease/Stop runs.
> - Additional P20 checks: **3 passed, 1 failed**, reproducing the Minor finding.
> - **Five mutations detected:** premature final state, omitted recovery state, stale clock sampling, removed heartbeat, premature hold release.
> - Workspace library/binary Clippy with `-D warnings`, formatting and `git diff --check`: **passed**.
>
> I consider **M2 Tasks 9–12 acceptable to proceed to a real-installer trial on a disposable VM**. I did not run real installers, production SSH, browser interaction tests or the entire workspace suite. No external network/model calls, prohibited-path reads, commits or pushes were performed.
>
> Final integrity: branch `t3/review-p20-update-state`; HEAD `0368a29193b30ee615648a476040ba7b7d70eaca`; **clean**, with empty staged and unstaged diffs. All test processes ended. Removed **2.73 GiB** of build output.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P20-C1 | Recovery after a step that exited 0 said "interrupted before dispatch" | `step_done` now recovers as `InterruptedAfterStep`: `needs_decision` with *interrupted after a step exited 0: nothing further was dispatched, and verification (with any check for changes outside the approved set) did not finish*. `claimed`/`ready` keep *interrupted before dispatch*. | `interrupted_check_after_success_is_not_before_dispatch` (unpinned.rs; detected when the new mapping is removed). | Resolved |

**Verification.** `cargo test --workspace`: 451 passed, 2 ignored;
clippy with `-D warnings` and `cargo fmt --check` clean.
