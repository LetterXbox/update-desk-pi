# GPT-6 Astra review P111: the P110 fixes

- **Review:** GPT-6 Astra, round P111 (2026-10-30), in its own worktree,
  of `git diff c13fbd6..d3c6811`: the answers to P110, covering the
  stage A run counts, the dispatch-point tests and the trial record.
- **Verdict:** **changes required**: one Medium and one Low finding.
  P110-C2, C4 and C5 were judged resolved, and C3 resolved apart from
  its cleanup. No private detail was found. The owner choices Q1 to Q6
  were not judged.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that line breaks are
written as backslashes and links into the reviewer's worktree are
written as repository paths.

---

## Part 1 — Review text (P111)

> **CHANGES REQUIRED**
>
> The implementation addresses most P110 findings. The remaining blocker is the strength of the execution-count claim; there is also a test cleanup defect.
>
> | P110 item | Judgment | Reason |
> |---|---|---|
> | C1 | **Not fully resolved** | Counts, reached-point acknowledgements, cache mode and observation interval are now recorded. However, the record does not establish that every installer execution necessarily produces a counted npm log. See P111-C1. |
> | C2 | **Resolved** | The pause test polls complete contents with a deadline, detects early termination, clears competing fault variables, and kills/reaps the child during unwinding. |
> | C3 | **Resolved, with cleanup defect** | Both execution modes exercise both dispatch points; the current-thread lease test covers the intentional bypass. The measurements are sound for the current placement. P111-C2 concerns failure isolation. |
> | C4 | **Resolved** | DESIGN correctly distinguishes ordinary builds from feature-enabled builds, independently of profile, and retains the production-artifact exclusion check. |
> | C5 | **Resolved** | The sanitized trial record exists, and the `partial/` paragraph explicitly identifies its historical status and resolution. |
> | Open items | **Partially resolved** | `iHR`, both backup-before-dispatch restore variants, the trial record, and APT cleanup reconciliation are documented. Execution-count assurance remains incomplete. |
>
> 1. **P111-C1 — Medium — `update-desk/docs/trials/vm-stage-a.md:52`: Log counts are presented as exact execution counts without establishing coverage.**
>
>    npm logs are evidence independent of the desk’s dispatch table, and substantially improve the record. Raising retention addresses rotation; flushing an already observed log before resetting addresses its persistence. Neither establishes when a log becomes visible relative to installer effects, or whether execution can proceed without a usable log.
>
>    The record also omits how installer logs were distinguished from other npm commands and whether the same logging configuration and destination applied after npm updated and after recovery. Thus “0/0” and “1/1” establish observed matching-log counts, but the unconditional “no second run” conclusion needs additional support. The during-step reset is particularly sensitive to log creation and flush timing.
>
>    **Fix:** Document the tested npm versions, effective logging configuration, installer-log selection, and evidence that logging covers installer execution in the relevant contexts—including recovery and the interrupted run. A verified execution counter outside the desk is another option. If that evidence is unavailable, qualify the counts and leave the no-replay criterion open.
>
>    The wrapper refusal is an acceptable, honest explanation for changing the measurement method. It does not itself validate the substitute.
>
> 2. **P111-C2 — Low — `update-desk/crates/ud-exec/tests/durable.rs:629`: A worker panic bypasses process-wide hook cleanup.**
>
>    `start(&r).join().unwrap()` precedes both clearing calls. If the ordinary worker panics—including inside a hook’s SQLite assertions—the test unwinds with its hooks still registered. Its temporary database is then removed. Later dispatch tests acquire the recovered `STEPS` mutex and invoke stale hooks against that removed state, causing cascading failures.
>
>    **Fix:** Use a scoped cleanup guard that unregisters both hooks on every exit, before releasing `steps_alone` and deleting the fixture.
>
> The process-wide design does **not** leak across other `ud-exec` integration-test binaries: each has its own process and static hook map. The lock covers the successful dispatching tests in this binary; the adoption-refusal test never reaches these points. The outstanding leak is the panic path above.
>
> The separate SQLite connection is appropriate here. `begin_dispatch_linked` commits and returns before `after_commit`; `before_exit_record` runs before `finish_dispatch` begins its transaction. Neither hook currently runs inside that dispatch transaction. WAL readers can observe committed state without taking the store’s Rust mutex. An uncommitted exit update would remain invisible to this reader, so the query alone is not proof against every possible future relocation; inspection confirms the current placement is correct.
>
> **Stage A cannot yet be reported as fully passed.** Resolve the execution-count evidence gap first. The disclosed APT limitation is acceptable: the real stamp/index observations are recorded, while the specific lists-reason branch is explicitly identified as unit-tested rather than demonstrated on the VM. Guest resets with powered host caches remain distinct from host power-loss testing. The final owner report remains outstanding; servers stage authorization belongs to the owner.
>
> I found **no private material in the diff**, including the trial record: no private hostnames, mirror hosts, addresses, infrastructure identifiers, credentials or nonsynthetic account names. Reported machine dimensions and counts describe the disposable synthetic trial, not the owner’s setup. I did not choose or endorse Q1–Q6.
>
> This review was **read-only, with no network requests**. No files were created, edited or committed; no builds or tests were run. `git diff --check c13fbd6..d3c6811` passed. The 1177 passing tests, 13 ignored tests, clippy results and VM outcomes remain author claims.

## Part 2 — Response matrix

| # | Finding | Response | Status |
|---|---|---|---|
| P111-C1 | npm's log counts were presented as exact run counts without showing that every run leaves a log | Agreed. The resets were run again with an execution counter outside the desk and npm, as the review suggests. Linux audit recorded every program start (`execve`) with its arguments, before the program ran, and auditd wrote with `flush = SYNC`. Two kinds of start were counted: the desk's start of the step, recorded as `/usr/bin/env node /usr/local/bin/npm install --global <state>/artifacts/<tarball>`, and npm's start of node. npm's logs remain a cross-check. The record now gives the npm versions (11.20.0 before, 11.21.1 after), the log limit (1,000 files) and folder, and the same `HOME` for every step. After the commit: 0 starts before the reset and 0 after recovery. Before the exit record: 1 before (after `sync`) and 1 after recovery. During the step: the reset was triggered once npm's node was running the install. The start and the last 15 seconds of records before the reset were lost despite `flush = SYNC`, and there were 0 new starts after recovery. So PLAN and the trial record now rest "no second run" on the count after recovery, when audit records dependably. A count before a reset is supporting evidence only, and only after an explicit `sync`. | Resolved |
| P111-C2 | A panicking worker left the process-wide hooks registered | Agreed. `dispatch_fault_points_sit_where_claimed` registers its hooks under a guard, `Cleared`, which removes both on every exit, including a panic. It is declared after the fixture and the `STEPS` lock, so it is dropped before either. | Resolved |

**Mutation notes.** `ud-exec/tests/durable.rs`; PLAN VM stage A;
`docs/trials/vm-stage-a.md`.

**Verification.** `cargo fmt` is clean. Clippy passes with
`--workspace --all-targets --locked -- -D warnings`. 1177 Rust tests
pass, and 13 are ignored. `git diff --check` passes. The new text was
searched for private hostnames, addresses, paths, account names and
catalog identifiers, and none was found.
