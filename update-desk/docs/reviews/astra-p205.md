# GPT-6 Astra review P205: Task 28 Part B, first slice

- **Review:** GPT-6 Astra, round P205 (2026-11-07), in its own worktree,
  of `git diff 3de482e..2ce8867`: PLAN M8 Task 28 Part B's first slice,
  made by Opus 5.5 through a helper session. The run state machine
  (inventory, backup, update, verify, up to three fixes in 20 minutes,
  restore, report), the `UpdateDriver` interface Pi will plug into, the
  coverage gate before Pi's root verbs, verification, the append-only
  run record (migration 0037), and recovery of interrupted runs. Code
  read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with six findings (P205-C1 to C6)
  and non-blocking notes, including a recommendation for Part B2's
  account-side copies. No private operational material was found.
- **Responses:** Opus 5.5 made the fixes, through a helper session, in
  the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`2ce8867`.

---

## Part 1 — Review text (P205)

> **CHANGES REQUIRED**
>
> Reviewed `3de482e..2ce8867`. Part A findings below concern its use by Part B; this does not repeat P204.
>
> 1. **P205-C1 — High: backup-path deduplication can omit required restore material.**
>
>    References: update-desk/crates/ud-exec/src/run.rs:393, update-desk/crates/ud-exec/src/run.rs:408.
>
>    The overlap check discards a backup path whether it contains an existing path or is contained by it. For a pip item with venv `/opt/demo/venv` and `backup.paths = ["/opt/demo"]`, only the venv is saved. Changes to `/opt/demo/config.toml` survive restoration, yet version and health checks can produce `failed_restored`.
>
>    **Suggested fix:** normalize the union of kind-specific and explicit backup paths by retaining the outermost paths. When adding a parent, remove its contained entries rather than dropping the parent. Add coverage for both containment directions and confirm that sibling files are restored.
>
> 2. **P205-C2 — High: coverage acquisition can carry a root mutation past the driver’s deadline.**
>
>    References: update-desk/crates/ud-exec/src/run.rs:625, update-desk/crates/ud-exec/src/run.rs:643, update-desk/crates/ud-exec/src/run.rs:653, update-desk/crates/ud-exec/src/run.rs:1229.
>
>    `root_inner` checks `open_until` before awaiting backup, then admits the requested mutation without checking it again. A fix requests `apt-install` at minute 19:59; its coverage backup completes after minute 20. The install is still admitted because the ledger sees the longer run budget, including the desk’s extensions.
>
>    **Suggested fix:** enforce the driver deadline at actual command admission, after coverage acquisition and any admission-lock wait. Keep desk-command budgets separate. Extend `fix_attempts_are_bounded_by_count_and_window` with a backup that crosses the deadline and assert that the mutation is neither admitted nor sent.
>
> 3. **P205-C3 — High: Stop during final verification or inventory can release the lock as success.**
>
>    References: update-desk/crates/ud-exec/src/run.rs:892, update-desk/crates/ud-exec/src/run.rs:1260, update-desk/crates/ud-exec/src/run.rs:1318, update-desk/crates/ud-exec/src/run.rs:1349.
>
>    After the post-driver `check_run`, successful verification and final inventory can reach `end_run` without another Stop check. If the owner clicks Stop during the final HTTP fetch or inventory read, the item can end `updated` and release its lock despite the documented rule requiring quarantine after a possible change.
>
>    **Suggested fix:** check Stop at step boundaries and make terminal outcome selection atomic with the stored Stop state. A Stop accepted before finalization must take the stopped/quarantine path. Add tests injecting Stop during the final health fetch and final inventory read.
>
> 4. **P205-C4 — High: a driver that never returns blocks recovery and every remaining item.**
>
>    References: update-desk/crates/ud-exec/src/run.rs:1156, update-desk/crates/ud-exec/src/run.rs:1158, update-desk/crates/ud-exec/src/run.rs:1609.
>
>    The state machine directly awaits `driver.update` or `driver.fix`. `open_until` rejects subsequent tool calls but does not terminate a stalled driver. A provider that stops responding after a failed command can therefore prevent verification, restore, reporting, and updates on other hosts indefinitely. Stop also cannot complete while the driver remains idle in that await.
>
>    **Suggested fix:** give the desk ownership of driver cancellation on deadline and Stop. Preserve command supervision: do not simply drop an in-flight command future; cancel/reconcile it, quarantine uncertainty, and proceed only once completion is established. Test a non-returning driver and continuation to another host.
>
> 5. **P205-C5 — Medium: host skipping after a changed-and-stopped run is not durable.**
>
>    References: update-desk/crates/ud-exec/src/run.rs:1374, update-desk/crates/ud-exec/src/run.rs:1420, update-desk/crates/ud-exec/src/run.rs:1488.
>
>    A Stop after a possible change returns `host_unknown: true`, so the current batch skips subsequent host items. On a later invocation, `host_left_unknown` recognizes only uncertain runs and `failed_not_restored`. The stopped run is neither. Its remaining same-account items become `Waiting` instead of skipped; the in-memory host-level decision has been lost.
>
>    **Suggested fix:** persist or reconstruct the same host-unknown predicate used by the immediate result, distinguishing Stop before change from Stop after change. Add a second-pass/reopen test for a changed-and-stopped item followed by another item on that host.
>
> 6. **P205-C6 — Medium: verification can accept success outside its two-minute window.**
>
>    References: update-desk/crates/ud-exec/src/run.rs:885, update-desk/crates/ud-exec/src/run.rs:892, update-desk/crates/ud-exec/src/run.rs:909.
>
>    The deadline is checked only after a complete sample, and an empty failure list succeeds even when that sample finishes late. A slow `service status` can return healthy after two minutes and pass. Likewise, a failed sample just before expiry can sleep ten seconds and start another sample outside the window.
>
>    **Suggested fix:** check remaining time before sleeping and starting reads, bound sampling operations by that remaining time, and reject late success. Preserve ledger reconciliation if a wrapper command remains active. Add tests for both a slow successful sample and a polling sleep that crosses expiry.
>
> Non-blocking notes:
>
> - **Authorization and coverage:** the driver cannot select another run or destination through `RunTools`; desk-only verbs and the `desk:` prefix are refused. Reports are redacted and are not verification or restore inputs. Apt coverage includes upgrade/install effect sets and repair’s pending packages. npm mutations remain refused without npm evidence, and the deferred item kinds cannot reach the driver. The typed root interface introduces no reboot/removal approval route. Shell-command mistake catchers remain Part C’s responsibility, so this slice alone does not establish their end-to-end refusal.
>
> - **Verification:** version ordering, exact digest/opaque equality, pin/channel checks, exact restored-version checks, redirect refusal, the bounded HTTP body, and local `127.0.0.1` selection match the documented choices. **A flapping service can pass:** update-desk/crates/ud-exec/src/run.rs:894 returns on the first successful sample, while update-desk/crates/ud-exec/src/verify.rs:115 checks instantaneous state only. This matches the new designer’s call; document it as a readiness check, not proof of sustained stability.
>
> - **Store and recovery:** I found no additional blocker in migration 0037’s append-only guards, the forward-only budget API, transactional quarantine/skip operations, or recovery/adoption of running runs. Production startup must invoke recovery before dispatch when Part C wires this library into `serve`.
>
> - **Restore and tests:** package-before-path restoration, independent confirmation, and recording an ordinary discard failure without relabeling a confirmed restore match the stated choices. Existing tests do not cover the six scenarios above. Additional useful cases include failed discard, coverage-backup reconciliation, brew refusal, and failure continuation across different hosts. No private operational material was identified in the reviewed additions.
>
> - **B2 recommendation:** install a separate, versioned, root-owned transfer/restore helper during explicit host setup, but execute it as the item’s account without sudo. Give the desk a bounded binary streaming protocol for backup bytes and restore input; keep those bytes out of Pi’s tools and transcripts. Reuse descriptor-relative traversal, manifest validation, metadata handling, and single-rename replacement. Keep authoritative backups and the dispatch journal on the desk; reconcile interrupted renames through read-only status before any owner-authorized continuation. Probe the required atomic rename operations per filesystem/platform and refuse unsupported cases. Keep the existing structural read helper and root wrapper contracts unchanged.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5, through a helper session)

All six findings, and the review's notes, are accepted and fixed. DESIGN
14.5 *As built (PLAN Task 28 Part B)* records each change. It also
calls verification a readiness check, not proof of sustained stability,
and records the B2 direction below. PLAN Task 28 has a *Review P205*
entry.

| Finding | Response | Where |
|---|---|---|
| P205-C1 backup-path deduplication can omit restore material | The kind's paths and the card's `backup.paths` are combined and only the outermost are kept, in either direction. In the example, `/opt/demo` is backed up and restored whole. | `ud-exec/src/run.rs`, tests |
| P205-C2 coverage acquisition can carry a root mutation past the driver's deadline | The ledger enforces the driver's window when it admits a command: inside its transaction, after the write lock, it refuses at or after the window (`WindowPassed`). It never sets a deadline later than the window. The window is also checked again after the coverage backup. The desk's own commands pass no window. | `ud-store/src/runs.rs`, `ud-exec/src/commands.rs`, `ud-exec/src/run.rs`, tests |
| P205-C3 Stop during final verification or inventory can release the lock as success | The report row and the run's end are one transaction (`conclude_run`), and an end that would release the lock gives way to a stored Stop, taking the stopped path. Stop is also checked before each verification sample, after each verification, before the restore and before the final inventory. | `ud-store/src/run_record.rs`, `ud-exec/src/run.rs`, tests |
| P205-C4 a driver that never returns blocks recovery and every remaining item | The desk owns the driver step: a `select!` against the window, Stop and an uncertain run. From then on every further call is refused, and the driver is dropped only when no call is in flight. A command in flight already has the step's end as its deadline, so Part A's follower stops it and establishes how it ended. Any ledger command still running after the drop is made uncertain. The step record keeps how the step ended. | `ud-exec/src/run.rs`, `ud-exec/src/driver.rs`, tests |
| P205-C5 host skipping after a changed-and-stopped run is not durable | A new outcome, `stopped_after_change`, is used; plain `stopped` now means a Stop before any change. The host-unknown check reads it, so a later pass skips the host's other items. | `ud-exec/src/run.rs`, tests |
| P205-C6 verification can accept success outside its two-minute window | A sample starts only inside the window, and the version read and HTTP fetch are each cut to the time left. `service status` is admitted with the window's end as its deadline, so it is cancelled and reconciled rather than dropped. A success finishing after the window fails, and no poll sleep ends at or past it. | `ud-exec/src/run.rs`, tests |
| Notes (a flapping service can pass; extra tests) | DESIGN calls verification a readiness check. Tests were added for a failed discard, coverage-backup reconciliation, brew refusal, and failure on one host not stopping another. | `docs/DESIGN.md`, tests |

### Notes

- **Designer's calls:**
  - an end that keeps the lock quarantined (`failed_not_restored`, `backup_failed_service_not_restarted`) keeps its outcome rather than giving way to Stop;
  - verification takes at most 12 samples, at 0 to 110 seconds, so every sample has a poll's time left;
  - the read-only reads are cut with a timeout, while `service status` is bounded through the ledger.
- **Part B2 direction (designer's call, the coordinator's, from the review's recommendation):**
  - account-side copies use a separate, versioned, root-owned transfer and restore helper, installed during explicit host setup but run as the item's account, without sudo;
  - the desk uses a bounded binary streaming protocol for backup bytes and restore input, kept out of Pi's tools and transcripts;
  - descriptor-relative traversal, manifest validation and single-rename replacement are reused;
  - authoritative backups and the dispatch journal stay on the desk;
  - interrupted renames are reconciled through a read-only status;
  - atomic renames are probed per filesystem, and unsupported cases are refused;
  - the read helper and root wrapper contracts are unchanged.

  It is recorded in PLAN's B2 list and DESIGN; no code yet.
- **Changes to Part A:** a command call may carry the driver's window (`not_after`), with the `WindowPassed` admission check and the deadline cap.
- **Tests:** 13 tests were added:
  - outermost backup paths with siblings restored;
  - the window enforced at admission and capping the deadline;
  - the conclusion yielding to a stored Stop;
  - a stalled driver ending at its window with the batch continuing, reconciling a command in flight, and ending on Stop;
  - Stop during the final verification or inventory;
  - a changed-and-stopped item skipping its host on a later pass;
  - late verification success, and no sleep past the window;
  - the extra cases above.

  The fix-window test now also has a coverage backup crossing the window, and neither admits nor sends the install.

### Verification

The helper ran fmt, clippy and the privacy scan; all were clean. Opus 5.5 reran on the build host:
- fmt clean;
- `cargo test --locked --workspace --no-fail-fast`: 2059 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 310 root-ns tests passed.

A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
