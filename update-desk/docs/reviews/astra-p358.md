# GPT-6.2 Astra review P358: the P357 follow-ups and the open search for the first real-server rollout (VM acceptance supported; C closed; no new rollout blocker)

- **Review:** GPT-6.2 Astra, round P358 (2026-11-26), in its own checkout of
  HEAD `0aab0d5`. It covers `0d48f1b..0aab0d5`: the P357 follow-ups, the
  trials record of the whole run on `65c4a18`'s build, and a test-only
  follow-up. Under the Roles line in `AGENTS.md`, this round is the open
  search for the first real-server rollout. The code was written by Opus
  5.5 through a helper session. Code read only; the checks, the without-fix
  runs, the binary hashes and the VM results are as the implementer
  reported them.
- **Verdict:** the first real-server account rollout can proceed on
  `65c4a18`'s build once the owner has the VM result and approves that
  build. The VM acceptance checkbox is supported, with A12's drain
  inherited from Batch 2.
- **Closed:** C (P337-7) on attempt 3; the root discard's "Cleanup was not
  confirmed" on attempt 2.
- **Accepted:** the wording sweep and its kept list, the `ud-root` fixture,
  PLAN's restart-deadline text, and all four designer's calls.
- **Open search:** no new rollout blocker. Two Copy findings go to the
  first release: a recovery message that says "nothing was sent" after
  read requests, and an `ItemReads::installed` doc that misstates
  pre-start's admission.

## Part 1 — Review text (P358)

> **P358 verdict. The first real-server account rollout can proceed on `65c4a18`’s build once the owner receives the VM result and explicitly approves that build.** An installation with a legacy Pi-per-user record still has the recovery prerequisite below. C is closed on attempt 3. The VM acceptance checkbox is supported, including its explicit inheritance of A12’s drain result. I found no new reason to hold the rollout. One recovery message overstates what the desk withheld, and one internal comment misstates pre-start admission. Both are Copy findings for first release. The first real-server system-package update still has separate gates.
>
> | Item | Ruling at `0aab0d5` |
> |---|---|
> | 1. C, completed wrapper refusal | **Closed.** The vector reader preserves the refusal on `exit-code` / `exited` / `1` and accepts a vector only on `success` / `exited` / `0`. The fake now defaults to the wrapper’s actual exit convention. I found no other instance of C in the surveyed callers. `crates/ud-adapters/src/checker_root.rs:161`, `:273`, `:655`, `:1656` |
> | 2. Root discard | **Closed on attempt 2.** “Cleanup was not confirmed” is accurate even when the wrapper removed a sibling before it failed. The desk records the cleanup error separately from the verified Restore. `crates/ud-exec/src/run.rs:5501`, `crates/ud-root/src/paths.rs:1489`, `crates/ud-exec/tests/run.rs:2690` |
> | 3. Wording sweep | **Accept the P357 corrections and the kept list in their local contexts.** The changed admission and return messages describe what the desk knows. `Ran::Unheld` and `run` now scope the no-send claim to refusal at admission. A broader claim that *every* recovery message is accurate still has the exception below. `crates/ud-exec/src/commands/bound.rs:89`, `:339`, `crates/ud-exec/src/run.rs:3402`, `:4874`, `:6444` |
> | 4. `ud-root` fixture | **Accept.** The retry changes how the harness identifies its child before killing the parent. The sweep and both live/gone assertions are unchanged. `crates/ud-root/tests/root_ns.rs:21286`, `:21310`, `:21520` |
> | 5. Restart deadline | **Accept.** PLAN names the asynchronous waits within the remaining budget and the synchronous operations that can delay the disposition. The deadline applies to the preliminary machine decision. The follower’s subsequent calls retain their timing gate. `docs/PLAN.md:19697`, `crates/ud-exec/src/dispatch.rs:600`, `docs/reviews/astra-p357.md:80` |
> | 6. Designer’s calls | **Accept all four.** Exit 0 is inconsistent with a completed wrapper refusal. Applying the wording correction across the run’s gate is appropriate. “The account’s login” identifies the login in a tracked-service read. Retrying until the token actually appears covers a short, nonempty read. `crates/ud-root/src/step.rs:2267`, `crates/ud-exec/src/run.rs:4324`, `:4874`, `crates/ud-root/tests/root_ns.rs:21291` |
> | 7. VM evidence | **Accept with the recorded qualifications.** The C leg joins the unit result, stored reason and missing Update form. The incomplete A40 session receives credit through its whole-session rerun on the same build. A12’s drain remains inherited. `docs/trials/vm-stage1-acceptance.md:19`, `:87`, `:181`, `:205` |
> | 8. Rollout open search | **No new rollout blocker found.** I traced enrolment, daily vector publication, click admission, account npm backup and Restore, and system-package Restore. The two Copy findings below do not change authorization, backup contents, Restore admission or host disposition. |
> | 9. Gates | **VM acceptance and C are satisfied.** Owner approval and the installation-specific legacy condition remain at rollout. B and the remaining clock/timing cases still precede the first real-server system-package update. `docs/reviews/astra-p357.md:67`, `:86`, `docs/PLAN.md:19946` |
>
> ### Review details
>
> **C closes the production failure identified in P339.** An ended reply must carry the requested verb, a complete and unchanged outcome, and the unit result appropriate to that outcome. A refusal on exit 0 or 2, a signal, or a missing unit result cannot supply the refusal as evidence. A vector on exit 1 cannot become usable. The ordinary query path extracts the refusal code before the success check. `verb_ok` likewise reports the code first, the two retained path-read refusal branches require `unit_exited(r, "1")`, and backup reconciliation and approval-refusal handling inspect the outcome directly. The regression tests cover the mismatched ends and both named vector refusals. This resolves the diagnostic deferral accepted by the resolver and P340. `docs/reviews/astra-p339.md:68`, `docs/reviews/resolver-p339.md:12`, `docs/reviews/astra-p340.md:37`, `crates/ud-adapters/src/checker_root.rs:273`, `:1205`, `:1229`, `crates/ud-exec/src/run.rs:769`, `:2430`, `:2606`, `crates/ud-adapters/src/root.rs:500`, `crates/ud-assistant/src/update_driver.rs:592`, `crates/ud-web/tests/pi_dispatch.rs:3625`
>
> **Admission and return now have the right scope in the cited paths.** A version or listener operation can make more than one request. Withholding the next one leaves earlier reads possible. Discarding an answer establishes only that the desk did not use it. That also makes the npm document message accurate if the loss is observed on return. In `bound.rs`, the `Ran::Unheld` branch precedes the transport call. The documentation explicitly permits P353(a), where an admitted request reaches the host after loss. The kept pre-start installed reader distinguishes refusal inside its admission callback from a failed check after the read. The first-request, helper-selection, handoff and command-admission statements hold for their respective requests, and the follower’s statement applies from its observed refusal forward. `crates/ud-exec/src/run.rs:266`, `:3336`, `:3402`, `:4874`, `:4975`, `:8977`, `:9007`, `crates/ud-exec/src/held.rs:181`, `crates/ud-exec/src/commands.rs:399`, `crates/ud-exec/src/commands/follow.rs:237`, `crates/ud-exec/src/dispatch.rs:596`
>
> **The fixture still tests the session sweep.** It opens the pidfd first, then requires an exact environment entry. A failed, empty or partial read without that entry consumes another attempt. Fifty 20 ms sleeps preserve the one-second sleep budget, subject to scheduling and read time. Only after acquiring the child does the harness drop the parent and require `(swept, live) == (0, 1)` with the lock present. After releasing the launcher it requires `(1, 1)` and the directory’s disappearance. Retrying token observation cannot turn a failed sweep assertion into a pass. The specific 32-byte read during `exec` and the before/after stress results are implementer observations. `crates/ud-root/tests/root_ns.rs:21286`, `:21310`, `:21433`, `:21520`, `docs/PLAN.md:19896`
>
> **VM acceptance has a clear evidence boundary.** The record reports four freshly built binaries, 21 sessions and one rerun. Git confirms that the later changes through review HEAD affect documentation, repository instructions and a test file outside the release binaries. In the C leg, an API re-check exercised the daily vector reader. The foreign-architecture installation produced `system_vector_multiarch` and exit 1, replaced a previously usable offer with the specific reason, and left no Update form or run. In A40, a dependency timeout prevented a card save in the first healthy session. The repeated session completed on the same build. A40 establishes process **end order** only. A12’s overlong drain, discarded publication and retry come from Batch 2. A2’s system-reader save refusal is distinct from the later POST for an absent record. A20’s `!` case is credited through apt’s refresh refusal. A13 exercised a package-step restart, while the account-command restart deadline rests on source and unit-test evidence. `docs/trials/vm-stage1-acceptance.md:19`, `:76`, `:87`, `:88`, `:95`, `:156`, `:181`, `:205`
>
> **Open-search findings**
>
> | Severity and gate | Concrete scenario and consequence |
> |---|---|
> | **Copy · first release** | On an owner-initiated recovery of a failed account update, `identity_refusal` can send the control machine read, the account’s `id -u`, and the control passwd read. If the UID check then refuses the account, the recovery records “nothing was sent.” An owner comparing the record with SSH activity would see legitimate requests that the message appears to deny. The recovery exits before sending a Restore operation and keeps the host quarantined. “No Restore request was sent” describes the disposition. `crates/ud-exec/src/run.rs:359`, `:4373`, `:4404`, `:6434`, `:6444` |
> | **Copy · first release** | The `ItemReads::installed` trait documentation says pre-start admits every request. If the account binding moves between reads, the actual pre-start callback refuses the next request and records why. A maintainer following the trait comment would infer the wrong admission behavior. The implementation performs the check. `crates/ud-exec/src/run.rs:223`, `:8973`, `:9002` |
>
> For the rollout decision, enrolment checks the pending confirmation and host generation before publishing the capability. The daily pass records an unusable vector, and the system-click transaction checks the offer. Account Restore checks provenance, identity, outstanding work and the desk manifest, then independently confirms the restored paths as root. Package Restore derives the admissible starting versions, includes excluded packages in its guard and checks the backed-up state even when no package change remains. I found no additional realistic wrong-host change, approval bypass, lost backup or wrong-state Restore in those paths. `crates/ud-web/src/routes/monitoring.rs:803`, `:872`, `crates/ud-web/src/scheduled.rs:285`, `crates/ud-store/src/clicks.rs:674`, `:872`, `crates/ud-exec/src/run.rs:4100`, `:4608`, `:5173`, `:5249`, `:5290`, `:6164`, `:7571`
>
> ### Milestones at review HEAD
>
> | Milestone | Gate |
> |---|---|
> | Stage 1 VM acceptance | **Satisfied** on `65c4a18`’s build with the stated evidence qualifications. Batch 6 retains intermediate acceptance. `docs/PLAN.md:19946`, `docs/reviews/astra-p357.md:68` |
> | First real-server account update / rollout | **C closed.** Report the VM result and obtain the owner’s explicit go-ahead for this build. Before upgrading an installation with a legacy Pi-per-user record, demonstrate supported recovery, withdrawal of old wrapper trust for other hosts, and re-enrolment without database editing. `docs/reviews/astra-p355.md:68`, `docs/reviews/astra-p357.md:102` |
> | First real-server system-package update | Meet the rollout gates and retain corrected A40 admission. Close **B**, where later sampling can erase evidence of excluded-package loss from the recovery record. Resolve the remaining clock/timing cases, including the common follower’s own calls after restart. `docs/reviews/resolver-p339.md:10`, `docs/reviews/astra-p357.md:70`, `:83` |
> | First Stage 2 incident login | Resolve both **D** paths, covering selection of the failed restart’s journal and delayed incident saving after transport loss. `docs/reviews/resolver-p339.md:14`, `docs/reviews/astra-p355.md:69` |
> | First real-server container enrolment | Settle presentation of the Compose **2.35.0** minimum and the forward-clock container case. C1 exercised **2.35.1**. `docs/reviews/astra-p355.md:69`, `docs/trials/vm-stage1-acceptance.md:64` |
> | First release | Close P353(a), submission after handoff during loss, and P353(b), loss and restoration of the same binding inside one await. Finish legacy trust/remedy presentation and tested Pi-per-user recovery. Retire the legacy executor under Decision 57 while preserving active coverage of reachable refusals and shared behavior. Carry the two Copy findings above. The signed container-item pre-start read gates the release enabling container-item Update. The ordinary release checklist remains. `docs/reviews/astra-p357.md:71`, `docs/reviews/resolver-p353-1-3.md:139` |
>
> I reviewed source and Git history read-only at `0aab0d5`. The reported clean checks, 2,906 passing tests, 137 ignored and four skipped, disabled-fix failures, fixture stress results, binary hashes and byte identity, and every VM observation are implementer-reported. The VM ruling relies on that record. I did not run a build or test, inspect a staged binary, or contact a host. `docs/PLAN.md:19910`, `docs/trials/vm-stage1-acceptance.md:19`

## Part 2 — Coordinator's rulings

- **Stage 1 VM acceptance:** supported on `65c4a18`'s build. The checkbox
  stays ticked. The acceptance rests on Astra's source read and on runs
  the implementer reported.
- **C:** closed on attempt 3, which ends its deferral before the first
  real-server rollout.
- **The cleanup wording:** closed on attempt 2, for both the account and
  the root discard.
- **The two Copy findings:** deferred to the first release, under the
  Roles line's rule for Copy findings, and recorded in PLAN under *P357
  follow-ups*.
- **The first real-server account rollout:** no review item holds it. It
  waits for the owner's explicit go-ahead for `65c4a18`'s build. The legacy
  Pi-per-user recovery condition applies only to an upgraded installation
  that holds such a record.
- **Gates:** as Astra's milestone table. The first real-server
  system-package update still needs B and the remaining clock and timing
  cases.
