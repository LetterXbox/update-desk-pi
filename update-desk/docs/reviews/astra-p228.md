# GPT-6 Astra review P228: Task 28, fixes for review P227

- **Review:** GPT-6 Astra, round P228 (2026-11-08), in its own worktree,
  of `git diff 171ac58..64fbaf2`: the answer to P227, made by Opus 5.5
  through a helper session. No sealed refusal of an `act` counts as "not
  run"; the follower asks `status`, and only a `cancel` answered
  *cancelled before start* proves the request never ran. Code read only;
  the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with one finding (P228-C1, high) and
  non-blocking notes. The direct P227-C1 route was found fixed. No
  private operational material was found.
- **Responses:** Opus 5.5, through a helper session, in the commit that
  adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`64fbaf2`.

---

## Part 1 — Review text (P228)

> **CHANGES REQUIRED**
>
> The direct P227-C1 double-submit route is fixed. One related recovery gap remains.
>
> 1. **P228-C1 — High: quarantine can be released while a withheld signed `act` remains executable.**
>
>    **Concrete route:** an account interceptor retains a valid `act`, forwards `status` to obtain genuine *unknown*, then withholds the desk’s `cancel` and returns an unverifiable answer. The follower correctly becomes *uncertain* and quarantines the run (update-desk/crates/ud-exec/src/commands/follow.rs:686, update-desk/crates/ud-exec/src/commands/follow.rs:717). No request file has been created.
>
>    Before the frame’s 15-minute expiry, the owner checks the host, sees no installer running, and lifts quarantine. The release endpoint requires an attestation, but performs no root-request reconciliation (update-desk/crates/ud-web/src/routes/batches.rs:260). The store checks the quarantine generation and advisory, then releases the hold without checking outstanding signed requests or their expiry (update-desk/crates/ud-store/src/exec.rs:1134, update-desk/crates/ud-store/src/exec.rs:1157).
>
>    The interceptor can now submit the retained `act`. It passes the wrapper’s time check and claims the unused ID, starting the root command after quarantine was released, potentially alongside a new item (update-desk/crates/ud-root/src/lib.rs:297, update-desk/crates/ud-root/src/lib.rs:364). The original follower has ended. This requires owner recovery, but neither a forged root reply nor a timing race. Checking current processes cannot establish that a retained authorization will never start.
>
>    **Required change:** before releasing a root run’s quarantine, reconcile outstanding request IDs through authenticated terminal evidence, using `cancel` to close unclaimed IDs. Keep quarantine when that cannot be established. Add a regression covering withheld `act` and `cancel`, an early owner lift, and subsequent submission of the retained frame.
>
> Non-blocking notes:
>
> - Cancel-before-start is sound against an in-flight `act`: creation and the shared request lock prevent launch after cancellation wins.
> - Replayed `status` or `cancel` replies do not independently establish false completion: terminal states cannot reopen the ID; stale nonterminal replies lead to cancellation or uncertainty.
> - Each reconciliation message is freshly signed. The added calls use the existing bounded-call path; answers arriving beyond its bound become *uncertain*.
> - I found no additional regression or private operational material in the diff. Test implementations were inspected, not executed.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5, through a helper session)

| Finding | Response | Where |
|---|---|---|
| P228-C1 quarantine can be released while a withheld signed `act` remains executable | **A signed `act` is recorded before it is sent, and a lift waits until every one is closed or dead.** The run gate records each signed `act` and its expiry in the same transaction that signs it (`signed_acts`, migration 0039). If the write fails, nothing is sent. An `act` is *outstanding* while it has no sealed terminal evidence and its expiry has not passed by the margin. Before the store's lift, the release sends a freshly signed `status` for each outstanding id over the pinned transport, holding no database lock. A terminal answer closes the id (`request_closures`, append-only). *Unknown* or *claimed* gets a fresh `cancel`, whose sealed *cancelled before start* closes it, so a kept frame submitted later gets `reused`. *Running*, or no sealed answer, stays outstanding; a lift never stops a running request. The store's lift checks again, in the same transaction as its generation and advisory checks, and refuses with `LiftError::OutstandingRequests`, naming the ids and when the last becomes dead. | `ud-store/src/runs.rs`, `ud-store/src/exec.rs`, `ud-adapters/src/root.rs`, `ud-exec/src/dispatch.rs`, `ud-web/src/routes/batches.rs`, DESIGN 14.4 *As built (PLAN Task 28 review P228-C1)*, DESIGN 5.2, DESIGN 14.5 Part A *Uncertainty* |

### Designer's calls

- **Expiry fallback.** An id counts as dead 20 minutes after its expiry (`ACT_DEAD_AFTER_EXPIRY`). An `act` can claim its id only before its expiry, and its unit is killed at `RuntimeMaxSec` (900 seconds). The other 300 seconds cover the host's clock running behind the desk's (the signer's 2-minute limit plus drift) and systemd's stop timeout. The fallback relies on the wrapper's expiry check against the host's clock, which root keeps. A host that is never reachable again can therefore be released at most 35 minutes after its last signing, so no force-release decision is needed. The `cancel` route is tried first because it also closes the id on the host.
- **Ledgers from before the migration** count as signed, with an expiry that never passes, so only a sealed answer closes them.
- **The run gate signs `status` and `cancel` in any run state.** A quarantined run may have ended, and these two messages start nothing.

### Other unlock paths

`runs::release` is the only place a run's held lock is let go. While the run has an outstanding `act`, it now quarantines instead, with `OUTSTANDING_REASON`. Uncertainty, a failed restore, a Stop after the change, restart recovery and adoption only ever quarantine. The 6-hour expiry ends items that never had an `act` signed.

### Known limits (documented)

- **The checker's read-only wrapper `act`s** run outside any run or lock and are not recorded. A kept one could still run within its 15 minutes, outside every quarantine; these verbs only read.
- **An adopted state copy** cannot know about `act`s the other copy signed after its snapshot.
- **A host whose clock jumps back past an expiry** would accept a kept frame again; root, which keeps the clock, is trusted.

### Tests

- `a_withheld_act_cannot_start_after_the_quarantine_is_lifted` (`ud-web/tests/pi_dispatch.rs`), the reported route:
  - The store alone refuses the lift.
  - With the release's `cancel` also withheld, the hold stays until expiry plus the margin.
  - With the `cancel` passed on, the id closes, the lift succeeds, and the kept frame submitted afterwards gets `reused`.
- `a_release_waits_for_a_running_request_and_takes_an_ended_one`: a running request keeps the quarantine and is not stopped; one that has ended is closed by its `status`.
- Store tests:
  - `a_signed_act_keeps_the_quarantine_until_closed_or_dead`: closure, the exact margin, a second signing refused, append-only rows.
  - `only_a_signed_act_without_terminal_evidence_is_outstanding`.
- The fake host gains `Model::intercept`, answers a repeated `act` with `reused`, and answers a `cancel` of an unknown id with *cancelled before start*, as the wrapper does.

### Notes

- **Visible change:** a lift now waits while a signed `act` of the run could still start or run. That is at most 35 minutes after the last signing if the host never answers, and indefinitely while a request is running on the host.
- **Astra's non-blocking notes** needed no change: cancel-before-start against an in-flight `act`, replayed `status`/`cancel`, and the bounds of the added calls.
- **Verification**, rerun by the coordinator on the build host:
  - `cargo test --locked --workspace --no-fail-fast`: 2267 passed, 0 failed, 19 ignored; all 315 root-ns tests passed.
  - fmt, workspace clippy (all targets) and `ud-root` clippy with and without hooks pass.
  - `ud-root`, `ud-xfer` and `ud-root-proto` are unchanged.
