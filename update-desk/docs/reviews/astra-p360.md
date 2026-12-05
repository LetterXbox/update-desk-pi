# GPT-6.2 Astra review P360: B attempt 4 and the closing inventory confirmed (both closed; the system-package gate's review items met on fb399ae's build)

- **Review:** GPT-6.2 Astra, round P360 (2026-11-30), in its own checkout of
  HEAD `97d5f05`. A confirmation round over `6ea1c89..7605794`: B
  (P337-5) attempt 4, the closing inventory attempt 1, and the trials
  record of the whole run on `fb399ae`'s build. The code was written by
  Opus 5.5 through two helper sessions. Code read only; the checks, the
  without-fix runs, the binary hashes and the VM results are as the
  implementer reported them.
- **Verdict:** both closed, no critical regression, and the VM acceptance
  checkbox is supported on `fb399ae`'s build. Every review item before the
  first real-server system-package update is met; the owner's go-ahead
  remains, and the legacy Pi-per-user condition on an installation that
  holds such a record.
- **Accepted:** all six designer's calls.

## Part 1 — Review text (P360)

> **P360 verdict at `97d5f05`. B is closed on attempt 4 for all four P359 remainders. The closing-inventory finding is closed on attempt 1. The VM acceptance checkbox is supported on the reported `fb399ae` build.** For an installation without the legacy Pi-per-user prerequisite, every technical gate assigned to the first real-server system-package update is met. Report the VM result and obtain the owner’s explicit go-ahead for this build. An installation carrying that legacy state still has its separate recovery prerequisite. I found no critical regression in the reviewed range. The qualifications below concern what particular records prove and what the owner is told.
>
> | Item | Ruling |
> |---|---|
> | 1.1 B — earlier named chunk | **Closed.** A valid chunk’s loss is durable before the next request. Both a refused second chunk and a window ending before it are covered through verification. |
> | 1.2 B — whole-set loss before a halt | **Closed.** The inventory write precedes the named await. Stop and *uncertain* each preserve it. |
> | 1.3 B — owner Restore detail | **Closed for the durable run detail.** A refused, failed, stopped, unreachable, unstarted, interrupted, or uncertain Restore retains the uncovered-loss note. Restart and adoption share the interruption writer. The separate per-user fixture is unnecessary for this loss. |
> | 1.4 B — verification and card agree | **Closed as raised.** A loss first seen in the last package look now appears on both. An earlier passing verification remains a point-in-time record if a later step discovers a different loss. |
> | 2. Closing inventory | **Closed for the otherwise-successful Update on both row types.** Neither path can mark the backup kept, commit *updated*, or release the lock over an unresolved closing loss. A timely signed read can rebut the account’s report. |
> | 3. Designer’s calls | **Accept all six for this gate.** The apt-item availability cost is real and visible. It needs no separate later safety gate. The failure text has a causal qualification below. |
> | 4. Regressions | **No critical regression found.** Capture, Stop, uncertainty, quarantine, owner Restore and adoption retain their relevant behavior. The apt incident card describes the method’s ordinary restore policy, which differs from this particular outcome. |
> | 5. Docs | **Substantially accurate.** The clock correction and both first-release deferrals are present. The `beyond_backup` promise has an exception, and PLAN overstates what a forged starting inventory can never do. |
> | 6. VM evidence | **Checkbox supported**, with the recorded same-build reruns, inherited A12 drain, measurement limits, and harness reconstruction. |
> | 7. Gates | **Clear for the owner’s build decision**, subject to the installation-specific legacy condition. Stage 2, container, and release gates remain as listed below. |
>
> All file references are relative to `update-desk/`.
>
> ### B and Restore
>
> The named reader checks that the answer names exactly the requested chunk, then records newly observed removals before continuing. The sample separately writes any whole-set loss before calling that reader. The last look uses the same chunk writer. Verification and the incident card read the sorted union of durable removals. Thus a later refusal, expired window, or external reinstall cannot erase the earlier observation. The baseline still compares observed state against the accepted update and backup, gives an observed mismatch precedence over an unavailable remainder, and quarantines on mismatch. `crates/ud-exec/src/run.rs:3052`, `:3079`, `:6085`, `:6113`, `:7076`, `:7290`, `:7340`, `:7779`, `:7976`. The direct regressions are in `crates/ud-exec/tests/run.rs:6860`, `:6915`, `:7000`, `:7009`, `:7088`. This resolves the diagnostic loss identified in `docs/reviews/resolver-p339.md:81` and `docs/reviews/astra-p359.md`, Part 2.
>
> The store derives the coverage note from recorded `after.removed` names and the latest saved coverage. An unsigned `reported_gone` alone contributes nothing. A covered package stays out of `not_restorable`. A package reinstalled by someone else can still accurately be described as beyond this backup’s ability to restore. Recovery loads the note before its first Stop check. Dispatch handles snapshot, setup, and host failures before executor entry. The web fallback makes a recovery that could not run uncertain. Restart and adoption both reach `interrupt_in`. The durable detail writers guard against appending the same note twice. Tests count exactly one occurrence in stored detail across seven endings. Adoption has shared-writer evidence rather than a separate new end-to-end case. `crates/ud-store/src/run_record.rs:191`, `:219`, `:528`, `:615`, `:1011`, `:1084`; `crates/ud-exec/src/dispatch.rs:480`; `crates/ud-exec/src/run.rs:6407`, `:6530`, `:8834`, `:8862`; `crates/ud-web/src/routes/batches.rs:440`; `crates/ud-exec/tests/run.rs:7157`.
>
> Two distinctions matter to that ruling. Provenance and identity refusals are per-user only. A quarantine Restore reaches the common `end`; a Restore from the row can instead return the prior outcome through `unchanged`. Those per-user items have no package-removal record to annotate. Also, the transient `ItemRun::Uncertain` return appends the note without checking the incoming string. If `check_run` supplied an already-labelled stored detail, the returned reason could repeat it in the completion log. That is not a duplicate in the owner’s stored detail. The test counts occurrences in stored detail and checks only containment in the returned value. `crates/ud-exec/src/run.rs:1804`, `:4388`, `:4466`, `:6451`, `:9095`; `crates/ud-store/src/recovery.rs:965`; `crates/ud-web/src/routes/batches.rs:447`; `crates/ud-exec/tests/run.rs:7252`.
>
> The equality of verification and card applies to observations available when verification is written. A *covered* package first lost during the subsequent baseline check produces mismatch evidence and a later incident card. The earlier passing verification can still have `removed: []`. A completed failed closing, by contrast, writes a second verification with the current union. Neither case reopens P359’s missing **last-look** removal. `crates/ud-exec/src/run.rs:3082`, `:6867`, `:7290`, `:7824`, `:7976`, `:8660`.
>
> ### Closing inventory and the designer’s calls
>
> | Closing observation | System row | Apt item |
> |---|---|---|
> | Signed read confirms loss | Compares the **entire** starting set. Even a different missing package from the one the account reported fails the run. | Records an absent or configuration-files-only in-scope package. Earlier chunks survive a later halt. |
> | Timely signed read finds the reported package on disk | May finish *updated* if the whole starting set is present. | May finish *updated* if all reported losses were answered and rebutted. |
> | Signed read fails or is refused | *Failed, not restored*, quarantine, no keep mark. | Same. An out-of-scope name also takes this outcome without expanding signing authority. |
> | Signed read is late | Fails verification. A loss actually observed is retained. | Same. The apt path records each answered chunk before applying the common lateness decision. |
> | Confirmation is uncertain or stopped | The account report is already durable. Outcome is *uncertain* or *stopped after change*, with quarantine. | Same. A signed loss in an earlier chunk also remains durable. |
> | Closing inventory shows no loss | No extra signed read. Other inventory differences remain reportable. | Same. |
>
> Both success callers place `keep_backup` **after** this decision and pass the consumed closing result to `finish_closed`. The successful end does not take another account inventory that could contradict the decision. The system tests observe the held lock at closing. The apt tests check keep, Restore, and quarantine outcomes. A late **loss** has a direct system test; apt has separate tests for late evidence, confirmed loss, and immediate persistence before a later uncertain chunk. That combination and the common deadline branch suffice for this gate. `crates/ud-exec/src/run.rs:6712`, `:6867`, `:8538`, `:8607`, `:8623`, `:8730`, `:8805`; `crates/ud-exec/tests/run.rs:7423`, `:7487`, `:7516`, `:7536`, `:7607`, `:7702`, `:7765`, `:7790`, `:7877`, `:7919`.
>
> There is an important scope limit to the lock conclusion. An apt update that **already failed ordinary verification** and then completed an automatic Restore still takes its existing informational final inventory and may release the lock as *failed, restored*. That path cannot commit *updated* or mark this backup kept. P359 concerned the otherwise-passing update; DESIGN 14.5 explicitly makes that distinction. `crates/ud-exec/src/run.rs:6752`, `:6762`, `:8495`, `:8714`; `docs/DESIGN.md:13641`.
>
> 1. **System whole-set confirmation — accept.** The signer permits the empty-name whole-set request for a system click. A named request is restricted to selected, excluded, tracked, and covered packages. The whole-set read can therefore confirm an arbitrary starting package and detect another loss in the same answer. `crates/ud-adapters/src/root.rs:1702`; `crates/ud-exec/src/run.rs:8576`.
> 2. **Unrelated apt-item loss — accept the coordinator’s disposition.** An unattended autoremove can remove an unrelated package while the item reaches its target. The detail names the package, attributes the report to the account, and explains why this run cannot read it as root. The item stays at its new version, capture runs, and quarantine skips subsequent items on that host. This is a visible availability cost and needs no separate later gate. The final phrase “a change outside the run” is more certain than the evidence: a false account report can take the same path without any change. The preceding diagnostic correctly identifies that uncertainty. This is a Copy qualification for release. `crates/ud-exec/src/run.rs:8589`, `:8651`, `:8682`, `:9117`; `crates/ud-exec/tests/run.rs:7919`; `docs/PLAN.md:20234`.
> 3. **Apt starting set — accept.** The account’s first inventory is the available comparison set. A forged omission can hide a loss that honest inventories would have exposed. PLAN acknowledges this, so its additional claim that forgery can *never* make an item updated that would otherwise fail needs a narrower comparison. DESIGN states the limit accurately. `crates/ud-exec/src/run.rs:6583`, `:8549`; `docs/PLAN.md:20252`; `docs/DESIGN.md:13676`.
> 4. **No automatic Restore on failed closing — accept.** The item’s ordinary checks have passed. A second mutation would not resolve an unconfirmed report about an unrelated package. The revised detail correctly says no Restore occurred and leaves the decision with the owner. The incident card still carries `automatic_restore: true` for an apt item. That field describes the method’s ordinary policy; the incident outcome and `restore/not_sent` step establish what happened here. `crates/ud-exec/src/run.rs:8016`, `:8682`, `:8710`.
> 5. **Unreadable inventory — accept.** An unavailable account inventory contributes no observation. For a system row, the independently recorded signed starting set remains available even if the account’s initial inventory failed. `crates/ud-exec/src/run.rs:4074`, `:6800`, `:7003`, `:8543`.
> 6. **Two verification lines — accept.** The first records the checks that passed. The second records why closing failed. The batch view reads verification steps in sequence. A Stop or uncertain command interrupts the operation and retains its own disposition. `crates/ud-exec/src/run.rs:7283`, `:8660`; `crates/ud-web/src/view_updates.rs:813`.
>
> ### Documentation and VM evidence
>
> DESIGN 14.5 and 15.2.6 describe the implemented order and signing scopes. One narrow exception affects the promised record. If the **account’s initial system inventory failed**, its signed starting set still permits closing confirmation. If a timely signed read rebuts the closing account report, run detail and the closing inventory step say so, but `beyond_of` writes only “the inventory before the run was not read” in `beyond_backup`. The documented promise that this particular row also contains the rebuttal is too broad. The successful verdict remains supported by the signed read. PLAN’s corrected clock statement is right: `Recovery::call` refreshes the bound and checks UTC on return, and the elapsed timeout independently makes a cut call `Past`. Both the follower’s synchronous steps and withdrawn-window in-flight reads are explicitly assigned to first release. `docs/DESIGN.md:13651`, `:18392`; `crates/ud-exec/src/run.rs:8509`, `:8623`, `:8739`; `crates/ud-exec/src/commands/bound.rs:318`, `:358`; `docs/PLAN.md:20060`, `:20268`.
>
> **Credit the second chunked-B run.** It places the removal in the first 64-name answer, the refusal in the second request, and reinstallation before incident capture finished. The first attempt established the refusal but missed that reinstallation timing. The new closing leg places loss after the baseline and before closing; the signed read, failed verification, incident fields, absent keep mark, quarantine, and later owner Restore agree. The complete same-build A2 `pip` rerun supplies the missing card check. The A17 rerun supplies individual login times. The withdrawn interval recorded zero control or per-user logins; that observation does not establish cancellation of every previously admitted read. `docs/trials/vm-stage1-acceptance.md:240`, `:260`, `:271`, `:296`, `:316`.
>
> The previously accepted qualifications still apply. A12’s overlong drain, discarded result, and retry are inherited from Batch 2. A40 established process **end order**. A2’s system-reader refusal happened at card save. A20’s `!` case passed through apt’s refresh refusal. A13 restarted during a package step; the account follower deadline rests on source and unit-test evidence. The record discloses that archived scripts were recovered, four controller scripts were reconstructed from recorded commands, and session sections and outcomes were compared. That supports the recorded scenarios without establishing exact harness identity. `docs/trials/vm-stage1-acceptance.md:53`, `:57`, `:89`, `:99`, `:107`, `:173`; `docs/PLAN.md:20286`, `:20319`.
>
> The source and gate rulings above come from read-only inspection. Git shows only documentation and the excluded `AGENTS.md` change after `fb399ae`. The clean checks, **2,945 passed, 0 failed, 137 ignored, four skipped**, disabled-fix failures, four fresh binaries, hashes, byte comparisons, and **all VM observations** are implementer-reported. My acceptance of the checkbox relies on those reports. I ran no tests or builds, edited no files, and contacted no host. `docs/PLAN.md:20142`, `:20280`; `docs/trials/vm-stage1-acceptance.md:24`.
>
> ### Milestones at `97d5f05`
>
> | Milestone | Gate |
> |---|---|
> | Stage 1 VM acceptance | **Satisfied** on the reported `fb399ae` build with the qualifications above. Batch 6 retains intermediate acceptance. |
> | First real-server account update / rollout | **C closed.** Report the result and obtain explicit owner approval for this build. An installation carrying a legacy Pi-per-user record also needs demonstrated supported recovery, withdrawal of old wrapper trust for other hosts, and re-enrolment without database editing. |
> | First real-server system-package update | **B and closing inventory closed.** Corrected A40 admission and the follower’s asynchronous waits remain satisfied. Applicable rollout conditions and the owner’s explicit go-ahead govern the next step on representative test machines. |
> | First Stage 2 incident login | Resolve both D paths: failed-restart journal selection and delayed incident saving after transport loss. |
> | First real-server container enrolment | Settle Compose 2.35.0 minimum-version presentation and the forward-clock container case. Retain the backward-clock last-look test gap here. C1 exercised 2.35.1. |
> | First release | Close P353(a), submission after handoff during binding loss, and P353(b), loss and restoration of the binding within one await. Address synchronous restart/follower timing and in-flight reads after withdrawal. Complete legacy trust/remedy presentation and tested Pi-per-user recovery. Retire the legacy executor under Decision 57 while preserving coverage of reachable refusals and shared behavior. The signed container-item pre-start read gates the release enabling container-item Update. The ordinary release checklist remains. Both P358 Copy findings are closed. |
>
> Milestone basis: `docs/reviews/astra-p359.md:77` and its Part 2 coordinator rulings; `docs/PLAN.md:20268`, `:20319`.

## Part 2 — Coordinator's rulings

- **B** (P337-5): closed on attempt 4, all four remainders.
- **The closing inventory:** closed on attempt 1, for the system row and an
  apt item.
- **Stage 1 VM acceptance:** supported on `fb399ae`'s build. The checkbox
  stays ticked, on runs the implementer reported.
- **An apt item ended by an unrelated package's removal** (*failed, not
  restored*, the host quarantined): stands, with no later gate.
- **Deferred to the first release** (Copy and record accuracy, none
  critical):
  - *a change outside the run* in an apt item's failed closing is more
    certain than the account's report allows;
  - an apt incident card says `automatic_restore: true` after a failed
    closing that restored nothing;
  - an *uncertain* Restore can repeat its coverage note in the completion
    log, not in the stored detail;
  - the `beyond_backup` row omits the root read's rebuttal when the
    account's first system inventory could not be read, where DESIGN
    promises it.
- **PLAN's forged-inventory sentence:** removed with this record.
- **Gates:** as Astra's milestone table. The next step is the owner's, on
  representative test machines.
