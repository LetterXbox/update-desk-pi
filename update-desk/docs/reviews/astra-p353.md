# GPT-6.2 Astra review P353: P352 follow-ups and the first Stage 1 VM acceptance attempt (follow-ups closed; VM acceptance open)

- **Review:** GPT-6.2 Astra, round P353 (2026-11-25), in its own checkout of
  HEAD `eae55c9`. It covers the P352 follow-ups (`e97082a..eae55c9`) and
  the trials record `docs/trials/vm-stage1-acceptance.md`. The code was
  written by Opus 5.5 through a helper session. Code read only; the checks
  and VM results are as the implementer reported them.
- **Verdict:** the P352 executor helper-selection finding is closed, and so
  are the setter retirement, the 0060 regression and the discovery copy.
  Batch 6 keeps its intermediate acceptance. Stage 1 VM acceptance stays
  open, and the first real-server update stays held.
- **New findings:**
  1. **Pre-start** (before VM acceptance): the account login reads
     `id -un` and the installed version before any fresh machine check,
     and can end an item *already up to date*. The designer's call to keep
     the store's binding there is rejected.
  2. **A40 tracked-account reads** (before A40, VM acceptance and the first
     real-server system-package update): a system run reads the account's
     user units and listeners through its login with no fresh machine
     decision.
  3. **Account-operation admission** (before the first real-server account
     update): the npm origin, candidate and `ud-xfer` backup reads must
     carry the accepted identity, and must refuse once the binding is lost
     or has changed.
  4. **Backup provenance** (before the first real-server account update):
     bind account backups to their source machine, and refuse automatic and
     owner Restore when the source differs or can't be established.
  5. **Configured Pi identity at enrolment** (before the first real-server
     account update): DESIGN 15.2.4 makes it an invalid enrolment, but the
     source checks it only when separation metadata is present.
- **VM evidence:**
  - **Credited:** A1, A3 to A9, A13 to A16 and A18 to A20, for the
    configurations exercised.
  - **Partial or open:** A2 (remaining rows), A10's re-signed legs, A11's
    Pi leg, A12 and A17 (cross-reference earlier evidence), A21, both A40
    variants, and C1 (row missing).
  - **Topology:** the apt cases run on a distinct target, unless the
    coordinator formally accepts the mixed setup. A17 stays on the desk VM.
  - **The trials record** is to be called an acceptance *attempt*, and
    PLAN is to say "desk VM" and "target VM" instead of VM numbers.
- **Gates:** as set out in the milestone list below. The P345 gates stand.

---

## Part 1 — Review text (P353)

> **P353 verdict — close P352's executor helper-selection finding and all three cleanup items at `eae55c9`. Retain Batch 6 acceptance for the intermediate build. Keep Stage 1 VM acceptance open and hold the first real-server update.** The corrected account Update and automatic Restore deserve credit. The pre-start account login and A40's tracked-account login still need a fresh machine check.
>
> I reviewed `e97082a..eae55c9` read-only. The two commits after the tested `c77a2c9` change only PLAN and the trials record. The 2,891 passes, clean lint and release checks, disabled-fix results, VM observations, rollback and shutdown are implementer-reported. I did not compile Rust, rerun the harness, or change files. (`docs/PLAN.md:18937`, `docs/trials/vm-stage1-acceptance.md:3`)
>
> **Executor and Restore**
>
> | Point | Ruling |
> |---|---|
> | **P352 helper selection** | **Closed.** After the first passing identity check, the executor retains the recorded machine digest that matched the fresh control-login read, plus the click's login key. Version samples pass that identity to the production reader. A single store transaction reads the current machine, enrolled key and staged helper. A mismatch refuses before transport. A missing helper on an otherwise matching binding remains distinguishable from a mismatched binding. The run's own Restore checks identity before reconciliation, and start confirmation now follows the identity check. (`crates/ud-exec/src/run.rs:4203`, `run.rs:3233`, `crates/ud-web/src/pi_runs.rs:335`, `crates/ud-store/src/read_helpers.rs:267`, `run.rs:4975`, `run.rs:6261`) |
> | **Regression beneath the store** | **Accept.** The test first asserts the real store refuses the replacement as unresolved. Only then does it change the fixture database and Stage B. It tests the executor's independent guarantee, including refusal of Restore and zero use of B's helper. A separate product-reader test counts zero transport calls. The SQL injection is appropriate for this purpose. It supplies no evidence that the normal store permits that interleaving. (`crates/ud-store/src/host_lock.rs:415`, `crates/ud-exec/tests/run_user.rs:3592`, `run_user.rs:3646`, `crates/ud-web/src/pi_runs.rs:1644`) |
> | **Anchor at the first passing check** | **Accept for a single running executor.** The anchor is set only after the machine and account checks pass. A later check cannot silently adopt B. This is an in-memory guarantee with a lifetime of one `Desk`; a newly created recovery executor starts with an empty anchor. (`crates/ud-exec/src/run.rs:4254`, `run.rs:8479`) |
> | **Pre-start using the store's current binding** | **Reject for account items.** Before the fresh machine check, `take_item` sends `id -un` through the account and reads the installed version. The destination/key check cannot distinguish a same-key re-image. The read can even end the item *already up to date* without entering `Desk::run`. Moving start confirmation fixed the later branch only. Check the machine through control before the **first** account request, carry that identity into the installed read and subsequent run, and test the normal batch entry point. A changed, unreadable or desk-local machine should produce zero account calls and no successful terminal result. Close before taking final credit for affected account cases. (`crates/ud-exec/src/prestart.rs:228`, `prestart.rs:299`, `prestart.rs:322`, `crates/ud-exec/src/run.rs:8660`, `docs/DESIGN.md:18108`) |
> | **npm origin, candidate and `ud-xfer` backup** | **Yes, carry the accepted identity at account-operation admission.** These paths need no staged `ud-read-helper`, but their observations determine what gets installed or kept for Restore. The second origin check is **after** backup. Inventory and other awaited work also intervene before backup. Moreover, a probe can invalidate a previously current machine during a run even though the store bars replacing its established digest. Refuse a lost or changed binding before using that account again. Exercise invalidation after the initial pass and before backup or the second origin read. This is a separate first-real-account-update gate. (`crates/ud-exec/src/run.rs:6274`, `run.rs:6317`, `run.rs:4697`, `run.rs:4813`, `crates/ud-store/src/host_lock.rs:437`) |
> | **Owner Restore of an earlier account run** | **A provenance gap with high potential impact. The claimed cross-machine overwrite is not established through a current owner route.** Recovery reconstructs the covered paths and checks the machine current *at recovery*. It has no durable backup-time machine anchor. However, takeover requires a current quarantined hold, which blocks recording a replacement machine. Row Restore checks the original enrolment revision, requires a kept backup, and its executor refuses a backup with no packages. Account backups are paths and the keep marker is root-only. These guards materially narrow the report. Bind account backups to their source machine before the **first real-server account update**. Refuse automatic and owner Restore when provenance differs or cannot be established for a legacy backup. Cover both owner routes, retaining a same-source success control. Independent apt VM work may proceed. (`crates/ud-store/src/recovery.rs:119`, `crates/ud-store/src/host_lock.rs:270`, `recovery.rs:829`, `crates/ud-exec/src/run.rs:2881`, `run.rs:5450`, `run.rs:6120`, `run.rs:6153`) |
> | **A40 tracked-account reads** | **Confirmed, safety-significant verification defect.** A system item bypasses the user-item identity check. `tracked_login` validates the destination and enrolled login key, then both user-unit status and listener ownership use that login without a fresh control-side machine decision. A response from the wrong machine could influence system-update verification. Fix before accepting **A40**, hence before VM acceptance and the first real-server system-package update. Require zero tracked-account transport on changed, unknown or desk-local identity. Refusal must keep required evidence unavailable. Then run both the healthy and wrong-listener variants with a distinct target. (`crates/ud-exec/src/run.rs:4176`, `run.rs:4131`, `run.rs:4155`, `run.rs:4605`, `docs/PLAN.md:17070`) |
>
> **Setter, 0060 and copy — closed.** The account-helper setter has no remaining in-tree declaration or caller. Tests now use checked Stage publication. The 0060 regression places an unreadable document between matching historical revisions, keeps the current catalog readable, and includes a readable control. "Enrol this host again before discovery" gives the one action the owner needs without claiming a known machine change. It fits the UI-copy rule on both surfaces. (`crates/ud-store/src/read_helpers.rs:134`, `crates/ud-store/tests/enrolments.rs:1723`, `crates/ud-web/src/routes/monitoring.rs:1983`, `crates/ud-assistant/src/tools.rs:1627`)
>
> **VM evidence and remaining runs**
>
> **Topology.** One VM managing itself over SSH gives meaningful functional evidence for apt, and A17 specifically needs the desk's own machine. I accept those observations. The current checkbox and P352 explicitly prescribe a desk VM managing a distinct target. For that checkbox, run the applicable apt cases on the distinct target unless the coordinator formally accepts and records the mixed topology. Keep A17 on the desk VM. Merely having two disposable VMs available does not satisfy the written topology. (`docs/DESIGN.md:19171`, `docs/PLAN.md:18996`, `docs/reviews/astra-p352.md:64`)
>
> | Cases | Credit at this review |
> |---|---|
> | **A1, A3–A9, A13–A16, A18–A20** | Credit the reported executions for their exercised configurations. A4/A16 give corrected-build two-machine evidence for the private home, owner approvals, transient unit, verification and transfer. The unrelated-link Restore is recorded separately. A15's correctly prepared second session counts. A20 includes a refresh refusal for the restricted fingerprint variant. Preserve that distinction in the result. For A1 and A5, retain the underlying evidence for the no-provider setup and exact installed package status when recording full-case credit. (`docs/trials/vm-stage1-acceptance.md:34`, `:46`, `:56`, `docs/DESIGN.md:19176`) |
> | **A2** | **Partial in this record.** It shows the approval-needing and command-check refusals. DESIGN also requires an out-of-stage method and a system-context program reader. Earlier evidence covers an unavailable root-prefix card. Identify matching VM evidence for the remaining rows, or run them and record both the absent Update control and refused POST with its reason. (`docs/trials/vm-stage1-acceptance.md:35`, `docs/DESIGN.md:19177`, `docs/PLAN.md:18193`) |
> | **A10, A21** | A10 gets the npm registry, archive, suite, keyring, candidate and unchanged-control legs. **Run** changed verified key set, changed stanza `SHA256`, and expiry between click and upgrade. For A21, renew with changed validity fields under the same verified keys, prove the renewal was recorded and the update proceeded, then prove the different-key renewal was refused. The unchanged control cannot establish the renewal behavior. (`docs/trials/vm-stage1-acceptance.md:69`, `docs/DESIGN.md:19196`) |
> | **A11** | Credit the UID-0 and control-identity refusals, plus the observed shared-UID and prefix-ownership defenses. **Pi remains open.** Exercise the item refusal with a Pi-named account, including the POST refusal and absence of a run. Also reconcile the reported acceptance at enrolment with §15.2.4, which explicitly makes a *configured* Pi identity an invalid enrolment. The source's explicit enrolled-Pi-name check is conditional on separation metadata. If the accepted fixture explicitly configured that identity as a per-user login, fix enrolment as well. An item refusal alone would satisfy the wording of the A11 table while leaving this contract discrepancy open. (`docs/trials/vm-stage1-acceptance.md:44`, `docs/DESIGN.md:18091`, `crates/ud-core/src/enrolment.rs:547`) |
> | **A12** | Credit duplicate refusal, serialization and the successful second overlap session. The new record states that no *Not working* appeared. For full credit, cross-reference the drain, *overlapped* disposition and discarded publication. Earlier PLAN evidence explicitly records those observations. Reuse it where the path is unchanged. (`docs/trials/vm-stage1-acceptance.md:45`, `docs/DESIGN.md:19187`, `docs/PLAN.md:15682`) |
> | **A17** | Credit the reported control-account refusal. It masks the desk-machine rule. Carry the earlier explicit desk-machine refusal, or exercise an otherwise eligible per-user account on the desk VM. The new row alone does not isolate A17. (`docs/trials/vm-stage1-acceptance.md:50`, `docs/PLAN.md:16940`) |
> | **A40 and C1** | **Run both A40 variants** after the identity fix. A successful HTTP response must still fail verification when another process owns the listener. C1 retains prior scoped credit and PLAN reports a rerun. The new trials table does not contain a C1 result. Cross-reference the earlier observation if claiming C1 in the summary. (`docs/trials/vm-stage1-acceptance.md:76`, `docs/PLAN.md:17070`, `docs/PLAN.md:18412`, `docs/PLAN.md:18980`) |
>
> The trials file uses synthetic names and public software identifiers. I found no private address, hostname, credential or owner path there. Its topology and omissions are disclosed. Its opening description of "cases A1 to A21, run" and its blanket **Passed** for A2 are broader than the evidence. Describe it as an acceptance **attempt**, identify partial rows, and distinguish observations inherited from earlier runs. Separately, the changed public PLAN uses internal VM numbers where "desk VM" and "target VM" would suffice. (`docs/trials/vm-stage1-acceptance.md:3`, `:25`, `docs/PLAN.md:18968`)
>
> **Milestone gates**
>
> 1. **Complete VM acceptance.** Close the pre-start and A40 admission gaps. Repeat the affected account paths on the corrected build. Complete A10, A11, A21 and both A40 variants. Account for the A2, A12 and A17 evidence above. Meet or formally revise the topology requirement, then record rollback and shutdown. Preserve earlier scoped evidence for Stage/re-check, four default-prefix refusals, actual `0022` mask, approved Update, queued lapse, per-link Restore and move/back through re-enrolment. (`docs/PLAN.md:18996`, `docs/reviews/astra-p352.md:64`)
> 2. **First real-server account update.** Complete VM acceptance, close backup-source provenance and the remaining account-operation identity admissions, resolve the configured-Pi enrolment discrepancy, and obtain the owner's go-ahead. P345's **C before first real-server rollout** still applies. Batch 6 intermediate acceptance grants no real-server authorization. (`docs/reviews/astra-p352.md:65`, `docs/reviews/astra-p345.md:12`)
> 3. **First real-server system-package update.** Complete the applicable VM and rollout gates, including corrected A40. Close **B** and the remaining clock/timing cases. Both **D** paths remain prerequisites for Stage 2 incident logins. The Compose 2.35.0 minimum-version and forward-clock cases precede first real-server container enrolment. (`docs/reviews/astra-p345.md:12`)
> 4. **First release.** Preserve the re-signed A10 and matching renewal-control gate, finish legacy trust/remedy presentation, and retain the decision-57 condition on ignored legacy execution tests. The signed container-item pre-start read gates the release that enables container-item Update. P352 closed the daily-health contract and approved-account prompt. Its other Batch 5/6 closures stand for their reviewed scope. (`docs/reviews/astra-p352.md:63`, `:66`)

---

## Part 2 — Coordinator's rulings

- **Topology:** the mixed setup is not accepted. The apt cases run again on
  the distinct target VM, managed from the desk VM. A17 stays on the desk
  VM, where it belongs.
- **Findings 1 to 5:** each goes to a fresh implementer session as fix
  attempt 1, findings 1 and 2 first. All five are closed in Stage 1 before
  the VM acceptance run is repeated, so that one corrected build carries
  the whole run.
- **The VM legs that need no code change** (A10's re-signed legs, A21, the
  A11 Pi item leg, the apt port, A2's remaining rows, and the A12, A17 and
  C1 records) continue in the harness session already running. Account and
  A40 legs are credited only on the corrected build.
