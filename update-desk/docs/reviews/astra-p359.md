# GPT-6.2 Astra review P359: the P358 follow-ups and the open search for the first real-server system-package update (VM acceptance supported; B partial; one new gate finding)

- **Review:** GPT-6.2 Astra, round P359 (2026-11-26), in its own checkout of
  HEAD `ef18769`. It covers `f552a5c..ef18769`: the P358 follow-ups (B, the
  follower's own calls after a restart, the two Copy findings) and the
  trials record of the whole run on `16cd9c4`'s build. Under the Roles line
  in `AGENTS.md`, this round is the open search for the first real-server
  system-package update. The code was written by Opus 5.5 through a helper
  session. Code read only; the checks, the without-fix runs, the binary
  hashes and the VM results are as the implementer reported them.
- **Verdict:** the VM acceptance checkbox is supported on `16cd9c4`'s
  build. The first real-server system-package update is held on two
  findings: B is partial on attempt 3, and the closing inventory can report
  an excluded package's loss alongside an *updated* outcome.
- **Closed:** the follower's own calls after a restart, for the named
  asynchronous waits; both P358 Copy findings.
- **Accepted:** the baseline read's removal recording, the early
  *uncertain* after a backward clock step, and both other designer's calls.
- **Open search:** one new gate finding, the closing inventory. The
  withdrawn-window login is unattributed: the whole-second window and an
  in-flight read admitted before the move both explain it.
- **Edit:** square brackets in Part 1 mark where the coordinator
  generalised a passage that named the first targets' software.

## Part 1 — Review text (P359)

> **P359 verdict at `ef18769`: the VM acceptance checkbox is supported on `16cd9c4`’s build. I would hold the first real-server system-package update for an explicit owner decision on two findings.** B is partial on attempt 3. A later failed package-read chunk can suppress an excluded package’s already-observed removal from the recovery record. Separately, the desk can mark a system run *updated* even when its own closing inventory reports that an excluded package disappeared. Neither finding establishes an unauthorized package change or an unsafe Restore, but both affect what the owner is told about a real server. The reported VM run demonstrates the ordinary B case. The unexplained login does not invalidate the same-build rerun, and the available evidence cannot attribute that login.
>
> | Item | Ruling |
> |---|---|
> | 1. B, attempt 3 | **Partial.** A complete, timely named read closes the original later-sample failure. A loss observed in a successful earlier chunk can still disappear from the incident card, `not_restorable`, and run detail. A whole-set loss is also persisted later than DESIGN specifies. |
> | 2. Baseline removal | **Correct. No separate pre-gate test required.** The baseline uses the partial-read API directly, records observed removals, and retains its existing mismatch and quarantine behavior. A covered loss belongs in `removed` and is excluded from `not_restorable`. |
> | 3. Follower calls after restart | **Closed for the named asynchronous waits.** Both host calls and signed root sends have an aggregate timeout. Cancellation kills the local process group. A remote wrapper or a descendant that left the group can continue. The follower records uncertainty. |
> | 4. Synchronous overrun | **Accept the first-release deferral.** The two-second reap is real, and store contention has no demonstrated short upper bound. The remaining delay can postpone publication of *uncertain*. The preliminary restart finding remains closed as raised. Keep the separate Compose backward-clock test gap at the container milestone. |
> | 5. Early uncertainty | **Safe.** A backward wall-clock adjustment can cause an early conservative stop. It gives the follower no successful answer and authorizes no retry. One correction to PLAN: the common primitive does re-read the clock on return. |
> | 6. Copy | **Both closed.** The provenance and identity refusal branches precede the Restore operation for that recovery. Identity probes may already have run. The `ItemReads::installed` documentation now describes pre-start’s conditional admission. |
> | 7. Other designer’s calls | **Accept both.** “Cannot bring back X” describes the backup’s coverage even if someone else reinstalls X. Putting the timeout in the transport closures preserves the common before-and-after ledger checks. |
> | 8. Unexplained login | **Unattributed.** The whole-second boundary is a plausible explanation. An already-admitted read can also reach SSH across the move. The three refused API requests do not account for every background or in-flight read. |
> | 9. VM evidence | **Accept with the recorded qualifications.** Credit the B and C legs, the two complete same-build reruns, and the explicitly inherited A12 drain. The first account session alone does not establish zero logins. |
> | 10. Gate open search | **One additional owner-facing gate finding.** A closing inventory can positively report an outside-backup loss alongside an *updated* outcome. I found no separate critical path in the reviewed click, wrapper, backup, Restore, quarantine, or incident flow. |
> | 11. Gates | **VM acceptance, C, corrected A40 admission, and the follower’s asynchronous timing item are satisfied.** A routine build go-ahead alone leaves B and the closing-inventory finding unresolved. The legacy-upgrade prerequisite remains installation-specific. |
>
> All references below are relative to `update-desk/`.
>
> ### Package evidence and the system-package gate
>
> **B — non-critical, first real-server system-package update; owner decision.** On a complete named read, the fix works. It compares only packages present in the starting on-disk set, recognizes both absence and configuration-files-only, and takes the union of durable removal steps. Package, dpkg-read, and audit failures make the sample decisive before health failures are added. Health collection can finish the current sample, but a later passing sample cannot turn the package failure into *updated*. Restore’s first covered-state failure also survives its health watch. Its successful completion reads the durable union to explain uncovered losses. `crates/ud-core/src/system.rs:31`, `crates/ud-exec/src/run.rs:5476`, `:7034`, `:7062`, `:7238`, `:7329`, `:7395`, `:7618`, `:7667`.
>
> The remaining case needs only **64 pending packages and one new dependency**. The vector fits the 64-name limit. The union of selected, excluded, and effect packages can then require a second named request. Suppose the whole-set read sees excluded X installed. The first named chunk sees X absent. The second chunk receives a sealed read refusal, or the sample window ends before it starts. `read_dpkg_partial` returns the valid first chunk and the reason the rest is unavailable. `read_dpkg_until` discards the map, so neither the sample nor the last package look records X. If X is put back, the run still fails on the read error, but its card and recovery detail can omit that Restore could never have put X back. This is the diagnostic consequence the resolver left to this gate. The three added tests exercise complete reads. `crates/ud-root-proto/src/verb.rs:25`, `crates/ud-core/src/system.rs:64`, `:245`, `crates/ud-exec/src/run.rs:6052`, `:6081`, `:7329`, `:7768`, `:7966`, `crates/ud-exec/tests/run.rs:6783`, `docs/reviews/resolver-p339.md:10`, `docs/reviews/astra-p340.md:36`.
>
> There are two related limits on what the record promises. First, the sample holds a whole-set loss in memory until **after** the named await. If the latter returns `Halt::Stopped` or `Halt::Uncertain`, the inventory step is skipped. Before `c4d9247`, the whole-set step preceded that await. Second, after a removal has been persisted, the incident card and inventory history retain it, but a subsequently refused or failed owner Restore can replace the **current run detail** with its refusal or failure reason alone. The successful Restore path carries the coverage note. Also, the verification step’s `removed` field comes from the sample, so a loss first observed in the last look can be present on the card and absent from that step’s list. `crates/ud-exec/src/run.rs:2297`, `:6442`, `:6522`, `:7270`, `:7309`, `:7330`, `:7340`, `:7779`, `crates/ud-store/src/recovery.rs:896`, `:913`, `docs/DESIGN.md:18352`.
>
> The baseline is materially different. It processes the partial map **before** considering the unavailable remainder. Missing chunks contribute no invented removals. Its expected state still comes from the accepted operation and backup. Existing regressions cover drift, unavailable evidence, and an observed difference followed by an unavailable chunk. The new baseline inventory field lacks a direct assertion, as the implementer reported. The higher-value gate regression is an excluded loss in chunk one followed by failure in chunk two through the normal verification entry point. `crates/ud-exec/src/run.rs:3041`, `:3068`, `:3101`, `:6853`, `crates/ud-exec/tests/run.rs:4233`, `:4276`, `:5211`.
>
> **Additional finding — major owner-facing result, first real-server system-package update.** Suppose every signed verification read passes. Between the last package look and the closing inventory, outside package maintenance removes excluded X. The baseline checks covered packages, so it can pass. The desk marks the backup kept and calls `finish(UPDATED, …)`. For a system row, `finish` then obtains a fresh `dpkg-query` inventory. It can read X’s disappearance, record “changed beyond the backup,” append the change to the detail, and still commit *updated* and release the lock. This is stronger than the ordinary limitation that a host can change after its last observation. **The desk has the contrary observation before it commits the verdict.** The closing inventory comes through the control login and has a different evidence basis from the signed wrapper read. A signed confirmation of the discrepancy before declaring success would preserve that distinction. `crates/ud-core/src/system.rs:508`, `crates/ud-web/src/pi_runs.rs:429`, `crates/ud-exec/src/run.rs:395`, `:954`, `:4063`, `:6853`, `:8486`, `:8510`, `:8745`.
>
> For the rest of the open search, the daily pass requires current actionable enrolment for the system vector. The system click freezes the selected and excluded packages, tracked checks, restart list, destination, key, and origins. The driver rejects removals, excluded effects, and changed selected candidates. The desk extends backup coverage before admitting the package operation. The wrapper rechecks the transaction, and Restore compares the admissible starting state and verifies covered packages afterwards. An unsupported or ambiguous third-party apt source can make [an update] unavailable on [the first real targets]. That is a visible refusal. The synthetic apt repository and C1’s `docker.io` run provide no direct evidence that [a particular third-party repository or service configuration] will pass. `crates/ud-web/src/scheduled.rs:285`, `crates/ud-store/src/clicks.rs:674`, `:872`, `:975`, `crates/ud-exec/src/driver.rs:436`, `:486`, `crates/ud-exec/src/run.rs:2149`, `:6164`, `:7615`, `crates/ud-root/src/origin.rs:10`, `crates/ud-root/src/step.rs:798`, `:1999`, `:2035`.
>
> ### Follower deadline, cleanup, and wording
>
> The outer timeout spans the master lock, asynchronous setup loop, attach, and direct fallback for each host call and root send. A timeout result maps to `Past`. On every ordinary return, `Recovery::call` refreshes the stored bound and Stop and checks UTC before the caller can consume the answer. Even if a backward step makes that check pass, the closure’s elapsed-time error still maps to `Past`. Thus a **cut call** supplies no answer. The deadline is not a hard limit on synchronous execution or on when the database records *uncertain*. In particular, the socket probe and stale-master reap can hold the polling thread, and signing can wait for the store. I found no reason to make that remaining publication-timing case a system-package blocker. `crates/ud-exec/src/commands/bound.rs:317`, `:358`, `:391`, `:406`, `crates/ud-exec/src/commands/follow.rs:222`, `:289`, `:805`, `crates/ud-adapters/src/transport/ssh.rs:653`, `:690`, `:738`, `:867`, `:901`, `:917`.
>
> `process::run` and `run_stream` create a new process group, save its leader’s PID, drain the pipes, and await the child. On abandonment the guard targets that group. The leader remains owned while the operation is pending, and there is no await between completed work and disarming the guard. I found no normal path that signals a recycled group, the desk’s own group, or another transport’s group. The guarantee extends to local descendants **still in that group**. It cannot reach a descendant that creates a new session or group, a separately managed unit, or a wrapper already running remotely. For a submitted root operation, the ledger and uncertain disposition remain necessary. Killing the local SSH process supplies no evidence that the remote mutation stopped. The broader application of the guard is sound on that basis. `crates/ud-adapters/src/transport/process.rs:35`, `:49`, `:72`, `:95`, `:108`, `:143`, `:178`, `:190`, `crates/ud-exec/src/run.rs:2297`.
>
> The four paused-clock cases cover both follower call types and both simulated delays. They establish an aggregate budget through the restart entry point. The fallback fake spends the supplied timeout per attempt, so a cut during its first wait suffices to pass the test. It does not demonstrate a live second SSH process being killed. The local test separately checks a real same-group background child after outer cancellation. Its assertion allows an exited zombie and does not exercise detached descendants or remote wrappers. `crates/ud-exec/tests/run_user.rs:5148`, `:5280`, `:5295`, `crates/ud-adapters/tests/local.rs:324`, `docs/PLAN.md:20036`.
>
> The Restore sentence applies to the **current recovery attempt**. Provenance refusal and identity refusal both return before the Restore operation. Earlier control or account probes are compatible with that statement. The trait documentation also correctly describes the pre-start callback’s refusal of the next request once identity loss is observed. `crates/ud-exec/src/run.rs:223`, `:4373`, `:4408`, `:6438`, `:6453`, `:6491`.
>
> ### Withdrawn enrolment and VM acceptance
>
> **The login has two plausible explanations, and the record cannot choose between them.** The original journal window included the whole second containing its start. A login from A11’s preceding re-check would count if it occurred earlier in that second. There is also a source-level path across the move. A background card re-check can finish `prepare` while the enrolment is current, then enter `run_prepared` using the captured host and account facts. Its ordinary host-facts path issues successive control-login reads, including `id -un` and `getent passwd`. Withdrawal between preparation and one of those reads does not cancel the checker. The ordinary daily runner also uses the catalog revision captured at check start. A host probe waiting for a per-host slot can proceed against that revision after the edit. `crates/ud-web/src/scheduled.rs:42`, `:729`, `:754`, `crates/ud-adapters/src/checker.rs:2585`, `:2597`, `:3350`, `:3438`, `crates/ud-adapters/src/runner.rs:286`, `:403`.
>
> Starting an SSH attempt and recording an authenticated login are different observations. A normal move deletes the host’s recorded key and removes its unshared `known_hosts` entry. A fresh connection will ordinarily fail strict host-key checking. A connection that already passed that check can finish authentication across the move. Another catalog host using the same SSH endpoint can also keep the trust entry in place. Fresh card preparation, Stage, and discovery check withdrawal. The capability re-check needs the recorded host key before it probes. An open exclusive run or unresolved maintenance request normally prevents the move itself. These facts explain why the three API refusals and the zero-login rerun are credible without proving a universal zero-login property. **Severity and gate:** non-critical evidence qualification for VM acceptance. I found no evidence that the counted login submitted an update or bypassed its click. `crates/ud-store/src/revisions.rs:174`, `crates/ud-store/src/host_lock.rs:265`, `crates/ud-web/src/routes/monitoring.rs:550`, `:1205`, `:1363`, `:1981`, `docs/trials/vm-stage1-acceptance.md:233`.
>
> **VM acceptance passes for the recorded cases.** The B watcher placed removal between the whole-set and named reads and reinstalled the excluded package about two seconds later. The one-sample failure, quarantine, absence of a keep mark, and named incident fields demonstrate that specific sequence. C joins the wrapper’s sealed exit-1 refusal to the unusable vector, specific UI reason, and absent Update form. Credit the complete padded account-session rerun and the complete A2 `pip` rerun after PyPI became available. A12’s overlong drain, discarded publication, and retry remain inherited from Batch 2. A40 establishes process end order only. A2’s system-reader save refusal is distinct from the later POST for an absent record. A20’s `!` case is credited through apt’s refresh refusal. A13 exercised a package-step restart; the account follower deadline rests on source and unit-test evidence. `docs/trials/vm-stage1-acceptance.md:24`, `:76`, `:87`, `:88`, `:95`, `:161`, `:182`, `:201`, `:228`, `docs/PLAN.md:20135`.
>
> ### Milestones at `ef18769`
>
> | Milestone | Gate |
> |---|---|
> | Stage 1 VM acceptance | **Satisfied** on the reported `16cd9c4` build with the qualifications above. Batch 6 retains intermediate acceptance. |
> | First real-server account update / rollout | **C closed.** Report the VM result and obtain explicit owner approval for this build. An upgrade carrying a legacy Pi-per-user record also requires demonstrated supported recovery, withdrawal of old wrapper trust for other hosts, and re-enrolment without database editing. |
> | First real-server system-package update | Meet applicable rollout conditions and retain corrected A40 admission. The follower’s asynchronous waits are closed. **Owner disposition remains on partial B and on the closing inventory reporting loss alongside an *updated* outcome.** |
> | First Stage 2 incident login | Resolve both D paths, covering failed-restart journal selection and delayed incident saving after transport loss. |
> | First real-server container enrolment | Settle Compose **2.35.0** minimum-version presentation and the forward-clock container case. Keep the backward-clock last-look test gap here. C1 exercised **2.35.1**. |
> | First release | Close P353(a), submission after handoff during binding loss, and P353(b), loss and restoration of the same binding within one await. Carry the follower’s synchronous deadline limitation. Complete legacy trust/remedy presentation and tested Pi-per-user recovery. Retire the legacy executor under Decision 57 while retaining active coverage of reachable refusals and shared behavior. The signed container-item pre-start read gates the release enabling container-item Update. The ordinary release checklist remains. Both P358 Copy findings are closed. |
>
> The milestone baseline is `docs/reviews/astra-p358.md:61` and its coordinator rulings, with the timing disposition in `docs/PLAN.md:20064`. Git confirms that only DESIGN, PLAN, and the trials record changed between `16cd9c4` and review HEAD. The clean checks, **2,914 passed, 0 failed, 137 ignored, four skipped**, disabled-fix failures, four fresh binary builds, hashes and byte identity, and all VM observations are **implementer-reported**. The VM verdict relies on those reports. The partial-B ruling, closing-inventory finding, SSH path analysis, and deadline rulings come from read-only source inspection. I ran no builds or tests and contacted no host.

## Part 2 — Coordinator's rulings

- **Stage 1 VM acceptance:** supported on `16cd9c4`'s build. The checkbox
  stays ticked. The first account session alone does not show zero logins
  while the enrolment was withdrawn; the padded rerun on the same build
  does.
- **B** (P337-5): partial on attempt 3. A further attempt is ordered,
  covering every remainder Astra names: a removal seen in one named-read
  chunk and lost when a later chunk is refused or the window ends; a
  whole-set removal now saved only after the named read, and skipped when
  that read stops or ends *uncertain*; a refused or failed owner Restore
  that replaces the run detail without the coverage note; and a removal
  first seen by the last package look that is missing from the
  verification step's `removed`. The owner's disposition stays open. If
  that attempt is partial too, the owner decides before the gate.
- **The closing inventory** (new, attempt 1): a run must not end *updated*
  while the desk's own closing inventory reports an excluded package's
  loss. Fixed in the same round, before the gate.
- **The follower's own calls after a restart:** closed for the named
  asynchronous waits. The synchronous steps inside a call (the socket
  probe, the stale master's reap, signing while it waits for the store,
  the store writes) are deferred to the first release, with the restart
  deadline's synchronous steps.
- **The early *uncertain* after a backward clock step:** safe. PLAN's
  statement that the cut does not re-read the clock is corrected in the
  next round: the common primitive re-reads it on return.
- **The baseline read's removals:** accepted; no separate test before the
  gate. The higher-value test is the chunked case under B.
- **The two Copy findings:** closed.
- **The withdrawn-window login:** non-critical. A card re-check or daily
  probe admitted before a destination move can still issue control-login
  reads to the same, already-trusted host after the move. Tagged to the
  first release: a move or withdrawal should end or refuse such in-flight
  reads. VM runs from here on keep each counted login's timestamp.
- **Gates:** as Astra's milestone table, with the withdrawn-window reads
  added to the first release. The first real-server system-package update
  waits for B and the closing inventory, then the owner's go-ahead.
