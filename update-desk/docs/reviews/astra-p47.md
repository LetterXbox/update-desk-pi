# GPT-6 Astra review P47: acceptance of Task 16

- **Review:** GPT-6 Astra, round P47 (2026-10-28), of the P46 fixes to
  Task 16, range `7434b98..c34335d`, in its own worktree.
- **Verdict:** accepted: 3 Minor (C1–C3, each introduced by the P46 fix).
  P46-C1 to C5 and the design objection resolved. Task 16 is acceptable.
- **Responses:** Opus 5.5, in the commit that adds this file. The Minor
  findings were answered without a further review round.

Part 1 reproduces the review text unchanged.

---

## Part 1 — Review text (P47)

> P47: accepted — Critical: 0 / Important: 0 / Minor: 3.
>
> Task 16 is acceptable at `c34335d1f67604bd5f97e6ed49b4dc360487b82c`. The P46 blockers are resolved. Three minor issues remain.
>
> **P46 dispositions**
>
> | Finding | Disposition and evidence |
> |---|---|
> | P46-C1 | **Resolved.** Complete release-note bodies are redacted before truncation. The original boundary-leak probe passes. |
> | P46-C2 | **Resolved.** `holds_secret` recursively checks decoded strings and object keys. Both original encoded-secret storage probes pass. |
> | P46-C3 | **Resolved.** The spawned check owns `GateGuard`; caller cancellation does not cancel it. My updated probe confirms the check finishes normally before releasing the gate. The socket-disconnect probe also passes. |
> | P46-C4 | **Resolved under the stated drain semantics.** In-flight discovery cannot persist suggestions after retirement. Registered re-checks may persist their results during draining; an actual server-shutdown probe confirms shutdown waits for completion. |
> | P46-C5 | **Resolved for busy refusals.** The original busy/retry probe passes. A separate retirement race still consumes budget, described below. |
> | P46 design objection | **Resolved.** Shutdown now has explicit admission, mutation and drain semantics. Allowing accepted read-only discovery to finish without storing its results is acceptable. |
>
> The original P46 suite produces **8 passes and 1 failure**. The failing assertion requires the gate to be free immediately after aborting the caller, while its probe is still running. That expectation is incompatible with the accepted ownership model; it is not an unresolved C3 defect.
>
> **P47-C1 — Minor — introduced-by-previous-fix**  
> `update-desk/crates/ud-assistant/src/tools.rs:730`
>
> A request retired before re-check registration still consumes the process budget.
>
> - **Scenario:** A request passes initial authorization and acquires the gate. Retirement occurs before it reaches the `alive` check at line 742. Budget admission has already happened, so the request returns 410 without running a check.
> - **Evidence:** `p47_retire_before_registration_blocks_start_but_charges_budget` confirms no check was created and the gate was released. A new launch sharing that budget then receives **429 instead of 200**.
> - **Suggested fix:** Check `alive` and charge the budget within the same read-lock interval used for spawning and registration, preserving gate-before-budget ordering.
>
> **P47-C2 — Minor — introduced-by-previous-fix**  
> `update-desk/crates/ud-assistant/src/tools.rs:1056`, `:1067`
>
> Shutdown can remove a replacement server’s socket.
>
> - **Scenario:** Shutdown unlinks its socket, then awaits an active re-check. Another server successfully binds the same launch ID during that interval. When the old shutdown completes, its `Drop` unlinks the path again.
> - **Evidence:** `p47_shutdown_must_preserve_rebound_socket` fails because the replacement socket disappears.
> - **Suggested fix:** Make socket cleanup occur once, recording that shutdown already performed it. Ownership-aware unlinking would provide additional protection.
> - **Severity:** Minor because DESIGN requires fresh random launch IDs. The duplicate unlink existed previously; the new asynchronous drain introduces the demonstrated replacement window.
>
> **P47-C3 — Minor — introduced-by-previous-fix**  
> `update-desk/docs/DESIGN.md:1936`
>
> The documented retirement guarantee is stronger than the implementation and intended behavior.
>
> - **Scenario:** A registered re-check remains active when `retire()` returns. Its runner subsequently writes evidence, observations and the finished-check record outside `mutate()`.
> - **Evidence:** `p47_server_shutdown_drains_result_writes_after_retire` confirms those writes occur and shutdown waits for them. The same overstatement appears in `tools.rs:154` and the P46 response matrix at `update-desk/docs/reviews/astra-p46.md:76`.
> - **Suggested fix:** State that retirement prevents new re-check admission and ordinary tool mutations, while previously admitted re-checks may write their results until draining completes.
>
> **Design assessment and satisfactory behavior**
>
> There are no remaining blocking design objections.
>
> I found no lock-order inversion in the reviewed paths. Ordinary mutations acquire `alive` before the store mutex; store methods do not acquire `alive`. Registration acquires `alive` before `rechecks`, and `drain()` releases the registry mutex before awaiting tasks. These guards do not span an asynchronous suspension.
>
> Retirement is synchronous and can wait for an admitted write, store-mutex contention and database work. The paused-write probe confirms that it waits for the admitted mutation. It should not be described as having an immediate or fixed latency guarantee.
>
> The `alive` write-lock section only assigns `false`; recovery preserves that retired state. Read-side panics do not poison an `RwLock`. A deliberately poisoned budget mutex was also recovered without leaving the gate held.
>
> The shutdown sequence correctly prevents registration after retirement returns. Public `drain()` alone is a snapshot operation: concurrent callers do not share a completion barrier, and calling it before retirement cannot exclude later registration. The current single-owner `ToolServer::shutdown` sequence satisfies those requirements.
>
> Dropping `ToolServer` leaves an active check owning its gate until completion, as documented. The server-drop probe verifies both finished bookkeeping and eventual gate release. All four ordinary tool-write paths use `mutate()`; the runner’s writes are the intentional drain exception.
>
> **Residuals for Task 17+**
>
> - Wire the actual owner gate and process-wide budget into launches.
> - Await shutdown from child-exit handling with one cleanup owner; do not treat a cancelled drain as completed cleanup.
> - Validate startup handshakes, fresh launch IDs and isolated real-Pi startup.
> - Preserve Task 20 cache population and owner draft review, and Task 21 delegation/revocation enforcement.
> - Crash recovery remains separate: an injected probe panic releases the gate but leaves an unfinished check row, a pre-existing runner limitation.
>
> **Verification**
>
> Rust tests ran only through the managed build-host launcher.
>
> | Command | Result |
> |---|---|
> | `timeout -k 10 900 cargo test --offline --locked -j 8 --workspace --no-fail-fast` | **711 passed, 5 ignored** |
> | `timeout -k 10 180 cargo test --offline --locked -j 8 -p ud-assistant --test p46_probes --test p47_probes --no-fail-fast` | P46: **8 passed, 1 obsolete-expectation failure**; initial P47 probes: **5 passed, 1 failure** reproducing C2 |
> | `timeout -k 10 180 cargo test --offline --locked -j 8 -p ud-assistant --test p47_probes --no-fail-fast` | Expanded P47 suite: **7 passed, 2 failures**, reproducing C1 and C2 |
> | `node --test test/*.test.ts` | **6 passed** |
> | `cargo fmt --check`; `git diff --check` | Passed |
>
> The P46 probe copy changed only `server.shutdown()` to `server.shutdown().await`. New channel waits have timeouts. Real Pi, Task 17 integration and optimized constant-time behavior were not verified; clippy was not rerun.
>
> **Final integrity:** branch `t3/review-task-16-fixes`; HEAD `c34335d1f67604bd5f97e6ed49b4dc360487b82c`; working tree clean. No tracked-file modifications, commits or pushes. The task directory on the build host was removed. Probes and evidence logs remain in the permitted local scratch directory.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P47-C1 | Retirement before registration charges the budget | The budget is now charged inside the same `alive` read-lock section that starts and registers the re-check, after the flag (still flag first). The clock is read before the lock, so a slow clock cannot hold off `retire`. | `p47_retire_before_registration_starts_and_charges_nothing` (your probe, renamed for what it now asserts). | Resolved |
| P47-C2 | Shutdown can remove a replacement socket | `ToolServer` records the device and inode of the socket file it bound. It removes the file only if the path still names that file, and only once (shutdown takes the record, so `Drop` does nothing more). | `p47_shutdown_must_preserve_rebound_socket`. | Resolved |
| P47-C3 | The retirement guarantee was overstated | Reworded in DESIGN 7.4, in the comment on `alive`, and in the P46 response (marked as corrected): retirement stops tool writes and new re-checks; a re-check already started writes its results until it ends, and shutdown waits for it. Retiring can wait for a write in progress. | — | Resolved |

Your P47 probe file is adopted as `crates/ud-assistant/tests/tools_lifecycle.rs`
(nine lifecycle tests), credited in its header.

**Mutation checks.** Both code fixes detected:
- Charging the budget before the lock: `p47_retire_before_registration_starts_and_charges_nothing`.
- Removing whatever file is at the path: `p47_shutdown_must_preserve_rebound_socket`.

**Verification.** On the build host: `cargo test --workspace`: 720 passed,
5 ignored (the `ud-assistant` suite twice, 95 passed each time); clippy
with `-D warnings` clean; `cargo fmt --check` and `git diff --check`
clean. Node tests: 6 passed.

**Carried into Task 17 and later** (from the review):
- Task 17:
  - Wire the owner's check flag and the process-wide re-check budget into launches.
  - Await `shutdown` from child-exit handling, with one cleanup owner; a cancelled drain is not a completed cleanup.
  - Check startup handshakes, fresh launch ids and isolated real-Pi startup.
- Task 20: fill the release-notes cache and let the owner review drafts.
- Task 21: delegation and its revocation.
- Separately: an injected probe panic leaves an unfinished check row. That is an existing limitation of the check runner.
