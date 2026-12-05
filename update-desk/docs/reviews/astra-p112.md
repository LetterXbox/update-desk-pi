# GPT-6 Astra review P112: the P111 fixes

- **Review:** GPT-6 Astra, round P112 (2026-10-30), in its own worktree,
  of `git diff d3c6811..9ad3281`: the answers to P111, covering the
  audit-counted installer runs and the dispatch-hook cleanup guard.
- **Verdict:** **changes required**: one Medium finding. P111-C2 was
  judged resolved. No private detail was found. The owner choices Q1 to
  Q6 were not judged.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged.

---

## Part 1 — Review text (P112)

> **CHANGES REQUIRED**
>
> | P111 item | Judgment | Reason |
> |---|---|---|
> | **C1** | **Not fully resolved** | Audit is a suitable independent counter, and the disclosed loss of pre-reset records is honest. However, the record does not establish uninterrupted audit coverage from before recovery starts through the observation window. `flush = SYNC` alone does not establish that coverage. |
> | **C2** | **Resolved** | `Cleared` is declared after the fixture and inside the scope holding `STEPS`. Normal completion explicitly drops it before assertions; unwinding drops it before the fixture and lock. A worker panic propagated by `join().unwrap()` therefore clears both hooks. Hook invocation occurs outside the registry mutex, and cleanup handles mutex poisoning. |
>
> 1. **P112-C1 — Medium — `update-desk/docs/PLAN.md:2854–2873`; `update-desk/docs/trials/vm-stage-a.md:58–73`: Post-recovery audit completeness is asserted rather than established.**
>
>    An installer can execute on a running system without a retained audit record if the relevant rule is absent, not yet restored after reboot, excludes that execution, or audit events are dropped. Synchronous audit-log writes concern records delivered to auditd; they do not make execution conditional on successful recording.
>
>    The documented shebang argument sequence plausibly covers the desk’s direct npm-script execution: the renderer constructs `[npm_exe, "install", "--global", artifact]`, which the interpreter expands. Counting that initial execution avoids depending on npm reaching its own logging code. However, the record supplies neither the effective rule nor the event-selection method demonstrating this coverage after reboot. The subsequent node execution is another event in the same invocation, not a second installer run.
>
>    **Fix:** Record sanitized evidence of:
>    - The effective audit rule and matching event fields, covering the actual execution path and architecture.
>    - Audit coverage being established **before the desk restarts or begins recovery**, and retained throughout the 40-second observation window.
>    - Audit health and absence of dropped events, plus completed log collection before counting.
>    - A positive control demonstrating that the selector detects the relevant step execution.
>
>    Existing evidence may suffice if these checks were recorded; otherwise rerun the affected cases. Until then, report “zero matching audit events observed” and leave the no-replay criterion open.
>
> The lost pre-reset records are disclosed clearly and should remain disclosed. They do not invalidate a separately verified post-reboot observation window, but neither `sync` nor that disclosure establishes the completeness of that window. The “each count was taken while paused” wording should also distinguish the watcher-triggered during-step reset from the two paused runs.
>
> I read the whole PLAN VM stage A section and trial record. **Stage A cannot yet be reported as fully passed:** the no-replay evidence gap above remains. The disclosed APT branch limitation and powered-host guest-reset limitation remain acceptable. The owner report is still outstanding; servers-stage authorization belongs to the owner. I did not choose or endorse Q1–Q6.
>
> No other new code defect or private material was found in the diff. Its names, paths and counts describe synthetic trials or generic software locations.
>
> This review was **read-only, with no network requests**. No files were created, edited or committed; no builds or tests were run. `git diff --check d3c6811..9ad3281` passed. The 1177 passing tests, 13 ignored tests, clean clippy result and VM outcomes remain author claims.

## Part 2 — Response matrix

| # | Finding | Response | Status |
|---|---|---|---|
| P112-C1 | Audit coverage of the recovery boot was asserted, not shown | Agreed. The three reset points were run again on fresh state, under a stated protocol. **The rule** now covers `execve` and `execveat` for both `b64` and `b32`. **A settled count:** each count first starts a uniquely named sentinel program and waits for its record in the log. An immediate count had missed a start that a recount showed. **The recovery boot:** before the desk started, audit was enabled with both rules loaded, `lost 0`, and no kernel audit-loss message. The count was taken, and then the desk's own start was recorded in the same log. 40 seconds later, `lost` was still 0 with no loss message, and the count was taken again. **A positive control** then ran the exact command shape against a missing `control-absent.tgz` with `--dry-run`. Each count rose by exactly one. **Counts** (before reset / recovery boot before the desk / after the window): after the commit, 0/0/0; during the step, lost/0/0; before the exit record, 1/1/1. The run count is now the desk's start of the step alone. npm's start of node and npm's logs are consistency checks on the same run. The record now separates the watcher-triggered during-step reset from the two paused runs. Its lost pre-reset record stays disclosed. One dispatch with no exit, and a quarantined resource, were read from each state database. Older npm-log-only claims, from the backup-before-update trial, are labelled as log counts. | Resolved |

**Mutation notes.** PLAN VM stage A; `docs/trials/vm-stage-a.md`. No
code changed.

**Verification.** `git diff --check` passes. The new text was searched
for private hostnames, addresses, paths, account names, batch and
catalog identifiers, and none was found. The code and its test results
are unchanged since P111: 1177 Rust tests pass, 13 are ignored, and
clippy is clean.
