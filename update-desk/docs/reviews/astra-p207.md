# GPT-6 Astra review P207: Task 28 Part B, fixes for review P205

- **Review:** GPT-6 Astra, round P207 (2026-11-07), in its own worktree,
  of `git diff dcc90c0..6aea9af`: the answers to P205, made by Opus 5.5
  through a helper session: outermost backup paths, the driver's window
  enforced at admission, the run's end atomic with a stored Stop, the
  desk ending a stalled driver, a durable host skip after a changed and
  stopped run, and verification bounded by its window. Code read only;
  the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with one finding (P207-C1).
  P205-C1, C2, C3, C5 and C6 were found closed; C4 remained incomplete.
  The recorded Part B2 direction was found to match P205's
  recommendation. No private operational material was found.
- **Responses:** Opus 5.5 made the fix, through a helper session, in the
  commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`6aea9af`.

---

## Part 1 — Review text (P207)

> **CHANGES REQUIRED**
>
> Reviewed `dcc90c0..6aea9af` and P205 Part 2. P205-C1, C2, C3, C5 and C6 are closed for this slice. C4 remains incomplete.
>
> 1. **P207-C1 — High: command supervision still depends on the driver retaining and polling its tool future.**
>
>    References: update-desk/crates/ud-exec/src/run.rs:512, update-desk/crates/ud-exec/src/run.rs:708, update-desk/crates/ud-exec/src/run.rs:1405, update-desk/crates/ud-exec/src/run.rs:1424, update-desk/crates/ud-exec/src/commands.rs:795, update-desk/crates/ud-exec/src/commands.rs:831.
>
>    **Failure scenario:** an `UpdateDriver` uses `select!` between `tools.host_run(...)` and a provider disconnect or completion signal. The tool admits and launches a command, then awaits its follower. The provider branch wins, dropping the tool future and clearing `Busy`; the driver returns a report or error. `driver_step` receives `Some(...)`, so it skips the residual-command check guarded by `returned.is_none()`. The remote command can remain running without a follower. With a report, verification can begin while that command still runs; eventual finalization refuses to end the run. With an error, the batch returns immediately without resolving the command.
>
>    A related stall remains possible when the driver retains a partially polled tool future but stops polling it while awaiting the provider. `busy` stays true, so `idle` never completes—even after Stop or the deadline. The follower’s deadline cannot help while its future is unpolled.
>
>    **Suggested fix:** make admitted command execution and following independently owned and polled by the desk; cancellation of the driver’s response future must not cancel supervision. Check for unresolved ledger commands on **every** driver exit, including reports and errors, before verification or further dispatch. Add tests for cancellation followed by both return forms, and for a retained but unpolled call.
>
>    The ordinary desk-driven drop is otherwise race-free: the tool methods require `&mut RunTools`, set `Busy` before their first suspension, and run within the same polled driver future. I found no interleaving where the watcher observes idle and then that same future admits a command before being dropped. The problem is ownership and cancellation, rather than atomic ordering.
>
> Non-blocking notes:
>
> - **P205-C1 — Closed.** `outermost` correctly removes contained entries when a parent arrives and ignores children of retained parents. Both orders, siblings and added-file removal are covered by the fake-host test. References: update-desk/crates/ud-exec/src/run.rs:427, update-desk/crates/ud-exec/tests/run.rs:1916.
>
> - **P205-C2 — Closed.** Admission samples time after acquiring the write transaction, refuses at the window boundary and caps the deadline. Coverage acquisition is followed by another window check. Desk commands with `None` remain bounded: the run budget gates admission, and `call.limit` bounds execution. Their deadline is **not** capped to `budget_until`; the new comments should distinguish those two bounds. References: update-desk/crates/ud-store/src/runs.rs:823, update-desk/crates/ud-store/src/runs.rs:865, update-desk/crates/ud-store/src/runs.rs:886, update-desk/crates/ud-exec/src/run.rs:784.
>
> - **P205-C3 — Closed for the reported lock-release race.** Part B’s successful, restored, ordinary backup-failed and stopped endings use `conclude_run`. Its immediate transaction makes the report and end atomic with the stored Stop. Claimed-run pre-start/recovery endings remain separate and precede mutation. Keeping an already-quarantining failure outcome is reasonable: it preserves the more specific diagnosis without releasing the lock. References: update-desk/crates/ud-store/src/run_record.rs:351, update-desk/crates/ud-exec/src/run.rs:1635, update-desk/crates/ud-exec/src/run.rs:1699.
>
> - **P205-C5 — Closed.** The new outcome is persisted in both the report and run, and `host_left_unknown` recognizes it. Recovery leaves ended runs intact. The current web reliability verdict consumes `StoredCardCheck`, not these item-run outcomes; there is no missed outcome branch there. This establishes consistency for the library slice, not completed web integration. References: update-desk/crates/ud-exec/src/run.rs:1694, update-desk/crates/ud-exec/src/run.rs:1797, update-desk/crates/ud-store/src/run_record.rs:451, update-desk/crates/ud-web/src/view.rs:793.
>
> - **P205-C6 — Closed.** Remaining-time checks, read timeouts, ledger-bounded status and rejection of late success address the original failures. Twelve rounds is a reasonable cap, and distinguishing cancellable reads from reconciled commands is sound. However, “at 0 to 110 seconds” and “every sample has a poll’s time left” overstate the implementation: it sleeps ten seconds **after** each failed sample. A sample finishing at second 109 can permit another at second 119. Describe the actual cadence and remaining-time bound. References: update-desk/crates/ud-exec/src/run.rs:1044, update-desk/crates/ud-exec/src/run.rs:1055, update-desk/docs/reviews/astra-p205.md:113.
>
> - **B2 direction — Matches P205.** DESIGN and PLAN retain all recommended components, including metadata handling, desk-owned authoritative backups and journal, read-only reconciliation before owner-authorized continuation, and filesystem/platform probing. No essential component of that recommendation is missing. References: update-desk/docs/DESIGN.md:10855, update-desk/docs/PLAN.md:6640.
>
> - **Tests and evidence.** Three material limits remain: sibling restoration is simulated; other-host continuation reaches `BACKUP_FAILED`, rather than demonstrating a successful second update; and the late-read fixtures advance the injected clock rather than exercising genuinely pending read timeouts. The C4 tests also miss the cancellation cases above. Reported build/test totals remain author-reported evidence.
>
> - **Documentation and privacy.** DESIGN/PLAN agree with the implementation apart from the C4 guarantee and sampling wording noted above. I found no additional regression or private operational material in the reviewed additions. Accepted owner decisions and unrelated Part A fixes were not reopened.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5, through a helper session)

The finding and both wording notes are accepted and addressed. DESIGN
14.5 *As built (PLAN Task 28 Part B)* gains a supervision bullet, the
two bounds on desk commands, and the corrected verification cadence.
PLAN Task 28 has a *Review P207* entry. Part A is unchanged.

| Finding | Response | Where |
|---|---|---|
| P207-C1 command supervision still depends on the driver keeping and polling its tool future | The desk now runs every driver call itself. `RunTools` is only a handle: it passes the call to the desk over a channel, with a send that does not wait, and waits for the answer on a one-shot channel. The desk's own future, polled in the same `select!` as the driver and the watcher, runs the whole call: the refusals, any coverage backup, admission, launch, Part A's follower, and the record line. Dropping the handle's future, or never polling it again, loses only the answer; the command is still followed to its end and recorded. A call is busy from when the desk takes it until its answer is handed over. On every exit (report, error, or a drop at the window or on Stop), the desk refuses further calls and waits until every call it took is answered. Only then does it make any command still *running* in the ledger uncertain; that sweep is now unconditional. After that the step's record ends, the error returns, or verification starts. Launching inside the desk's future makes admission and launch cancellation-safe: a call is either fully with the desk or was never made. | `ud-exec/src/run.rs`, `ud-exec/src/driver.rs`, tests |
| Note: desk commands without a window have two bounds | Documented: admission is gated by the run budget, execution by the call's limit; the deadline is not capped to the budget. | `docs/DESIGN.md`, `ud-exec/src/run.rs` |
| Note: the verification cadence is overstated | Corrected: the sample count is a cap, and the 10-second sleep follows each failed sample, so a sample failing at 109 s is followed by one at 119 s within the remaining-time bound. | `docs/DESIGN.md`, `ud-exec/src/run.rs` |
| Other notes (C1, C2, C3, C5, C6 closed; the B2 direction matches; test limits) | No change. | — |

### Notes

- **Designer's calls:**
  - "Desk-owned" is a future the desk polls itself, not a spawned task, because the run's data is borrowed for the run.
  - A driver that returns while its command runs waits for that command; the desk does not stop it early, since it may be an upgrade in progress, and its deadline and Stop already bound it.
  - A store failure while answering a call ends the step and is returned after the sweep.
  - Idle needs two checks a poll apart, so a waiting driver takes its last answer before it is dropped.
- **Meaning changes, signatures unchanged:** `RunTools::covered()` returns the covered set as of the last answered call, and `open_until()` always has a value.
- **Tests:** three tests were added, each for an account command and a root command:
  - a driver that selects away after launch and reports;
  - the same, but returning an error;
  - a driver that stalls holding a partly polled call, ended by its window and by Stop.

  All three fail against the previous code: the command is left running, the run cannot end, or the stall hangs.

### Verification

The helper ran fmt, clippy and the privacy scan; all were clean. Opus 5.5 reran on the build host:
- fmt clean;
- `cargo test --locked --workspace --no-fail-fast`: 2069 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 310 root-ns tests passed.

A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
