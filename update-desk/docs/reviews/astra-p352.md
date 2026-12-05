# GPT-6.2 Astra review P352: fix attempt 2 for P350 findings 4 and 6 (Batch 6 accepted for the intermediate build)

- **Review:** GPT-6.2 Astra, round P352 (2026-11-24), in its own checkout of
  HEAD `d0db972`: fix attempt 2 for P350 findings 4 and 6 and the P351
  items (`b1a47fe..d0db972`, migration 0060). Written by Opus 5.5 through a
  helper session. Code read only, plus one run of 0060's query and insert
  against an in-memory SQLite database. Test counts and VM results are as
  the implementer reported them.
- **Verdict:** confirmed. Batch 6 is accepted for the intermediate build.
  P350 findings 4 (all three parts) and 6 are closed, with no escalation.
  All eight gates carried from Batch 5 are closed for their reviewed scope.
  The approved-card prompt and the 0059 reopen test are closed.
- **Before the full VM acceptance run:** the executor's helper selection.
  A run's installed read takes the store's current helper binding, not the
  identity the run accepted, so a re-image and a fresh Stage inside one run
  could hand it the new machine's helper.
- **Low:** retire the old setter `set_account_read_helper` or limit it to
  tests; a direct test of 0060's unreadable-history branch.
- **Copy:** the discovery refusal says "changed since it was enrolled", but
  the desk may know only that continuity is unproven. "Enrol this host
  again before discovery" fits both.
- **Gates:** the full VM acceptance run is A1 to A21 on two disposable VMs.
  The real-server account update, first release and P345 gates are as set
  out below. The daily-health contract and the approved-account prompt come
  off the release list.

---

## Part 1 — Review text (P352)

> **P352 verdict — accept Batch 6 for the intermediate build at `d0db972`. P350 finding 4 is closed in all three parts. P350 finding 6 is closed. Neither requires outside escalation.** The carried Batch 5 re-image gate closes for Stage and card re-checks. The executor has a separate identity race that must close before taking full two-VM acceptance credit for the account path.
>
> I reviewed `b1a47fe..d0db972` read-only and exercised 0060's observation query and withdrawal insert against in-memory SQLite. I changed no files and did not compile Rust. The 2,889 passes, 137 ignores, four skips, clean fmt and clippy, release checks, disabled-fix failures and two-VM outcomes are implementer-reported. I confirmed that the changes after the tested `c220980` are documentation only.
>
> **P350 finding 4 — closed**
>
> | Part | Ruling and regression at `d0db972` |
> |---|---|
> | **4(a), Stage publication** | Stage captures the binding before remote work. After the host-edit guard, the store opens an immediate transaction and compares the current machine ID and enrolled per-user account keys with the captured values **before its first write**. A mismatch returns 409. The control-helper row, account-helper rows and removals are all covered. I accept this decision. "Nothing was saved" accurately describes the desk transaction even though a remote staging operation already ran. The web regression holds Stage open across publication of B, exercises owner and scheduled re-checks, and then stages successfully on B. The store regression also changes the enrolled key. Stage route `crates/ud-web/src/routes/monitoring.rs:1363` · publication transaction `crates/ud-store/src/read_helpers.rs:127` · concurrent Stage regression `crates/ud-web/tests/capability.rs:1542` · store regression `crates/ud-store/tests/host_lock.rs:1460` |
> | **4(b), preparation and key replacement** | `prepare` gets the enrolment, filtered helpers, bound keys and recorded machine from one transaction. The account route compares the configured login's public-key fingerprint with the staged key and reads the machine ID through control before using the account. `account_login_key` is an appropriate separate refusal because correction requires re-enrolment and Stage. The failpoint regression publishes B after the snapshot for both owner and scheduled re-checks, covers replacement of the configured public key, and retains roots-only success. Binding snapshot `crates/ud-store/src/read_helpers.rs:105` · preparation `crates/ud-adapters/src/checker.rs:3348` · use-site checks `crates/ud-adapters/src/checker/account.rs:179` · regression `crates/ud-adapters/tests/checker_acquire.rs:4531` |
> | **4(c), fixed account readers** | The first prospective account login requires a fresh machine decision. A settled account route has already made that decision. Only a login that passes admission and reports the expected account enters `own_logins`, which supplies the downstream user-manager and listener reads. I accept lazy evaluation and its availability cost. When the machine is changed, unreadable or the desk's own, user services remain uninspected. System and apt cards that require that evidence also fail their service step until a successful re-check. The regression counts **zero account-transport calls** in each refused case and observes calls on the matching machine. Login admission `crates/ud-adapters/src/checker.rs:2618` · cached machine decision `crates/ud-adapters/src/checker.rs:2892` · transport regression `crates/ud-adapters/tests/checker_acquire.rs:2329` |
>
> **P350 finding 6 — closed**
>
> 0060 accepts either of two proofs. The host's transport can be traced unchanged from its first appearance, with no intervening disappearance, or the immediate successor of its highest withdrawn revision has a first observation strictly later than its predecessor's last observation. A wrapper-release copy carries forward the old observation and fails the second test. Undecodable historical host data fails the continuity test. The independent successor proof can still stand. I accept the one-time re-enrolment cost for an ambiguous history, including a transport change that actually preceded enrolment. Migration decision `crates/ud-store/src/enrolments.rs:598` · continuity test `crates/ud-store/src/enrolments.rs:645` · upgrade regressions `crates/ud-store/tests/enrolments.rs:1693`
>
> The migration step and schema-version advance share a transaction. It inserts withdrawal markers while preserving numbered enrolments and existing withdrawal timestamps. In SQLite, the query distinguished a copied successor from a freshly observed one. Repeating the withdrawal step over unchanged data preserved both the rows and their original timestamps. The Rust regression also retrieves the withdrawn historical revision by number. The unreadable-history branch lacks a direct regression. I rate that a **low-priority coverage gap**. A malformed historical hosts document between two matching revisions would exercise it without corrupting the current catalog. Migration runner `crates/ud-store/src/lib.rs:452` · marker insert `crates/ud-store/src/enrolments.rs:634` · copied-successor regression `crates/ud-store/tests/enrolments.rs:1763`
>
> The withdrawal-only fixtures address the specific P351 objection. They restore the other prerequisites, exercise both the current-build move/back and schema-56 upgrade, count outgoing requests while withdrawn, and require traffic to resume after fresh enrolment. This covers maintenance, daily health, Stage, owner discovery and assistant discovery. Wrapper replacement now skips a withdrawn latest revision before making a copy. Maintenance, health and discovery fixture `crates/ud-web/tests/pi_dispatch.rs:3794` · Stage fixture `crates/ud-web/tests/capability.rs:1643` · assistant fixture `crates/ud-assistant/tests/explore_tool.rs:1333` · owner guard `crates/ud-web/src/routes/monitoring.rs:1981` · assistant guard `crates/ud-assistant/src/tools.rs:1624` · wrapper guard `crates/ud-store/src/enrolments.rs:397`
>
> **P351 should-fixes and remaining issues**
>
> - **Approved-card prompt — closed.** "You approved" requires a live approval for the exact observed account, argv, card, host and enrolment. An established different account gets its own approval offer. An unread account gets `COMMAND_ACCOUNT_UNREAD` and "Re-check required" without a promise to run the command. The regression tests all three outcomes. The revised DESIGN also distinguishes scheduled card re-checks from the Stage 1 daily apt service/process pass. Row decision `crates/ud-core/src/update_row.rs:825` · regression `crates/ud-core/tests/update_row.rs:927` · command approval `docs/DESIGN.md:325` · daily health `docs/DESIGN.md:18413`
> - **0059 normal reopen — closed.** The regression issues a live approval between opens, then verifies that approval and the earlier migration lapse reason after the second open. P351's raw-SQL replay caveat still applies. Reopen assertions `crates/ud-store/tests/clicks.rs:1860`
> - **Executor helper selection — open, safety-significant.** The executor's fresh identity check reads the recorded machine ID. Later, `DeskReads::installed` looks up the helper using the store's *then-current* binding. A same-key re-image followed by successful Stage in that interval lets the old run obtain B's helper. Without fresh Stage, the account file read loses its helper. This is outside the corrected Stage/checker paths and permits intermediate acceptance. **Close it before the full VM account-identity acceptance run.** Carry the identity accepted by the run to the installed read and require the selected helper to match it. The regression should hold the run between those operations, publish and stage B, and assert zero use of B's helper by the old run. Executor identity check `crates/ud-exec/src/run.rs:4123` · helper selection `crates/ud-web/src/pi_runs.rs:297` · installed read `crates/ud-web/src/pi_runs.rs:355`
> - **Old setter — low-priority API cleanup.** `set_account_read_helper` still binds at write time. Its in-tree callers are tests. Retire it or restrict it to test support so a later production caller cannot silently reintroduce 4(a). Setter `crates/ud-store/src/read_helpers.rs:240`
> - **One minor copy defect.** The new discovery refusal says the destination "changed since it was enrolled." With 0060, the desk may know only that continuity is unproven. "Enrol this host again before discovery" is accurate in both cases. The new Stage and approval messages otherwise convey an owner action or consequence and fit the UI-copy rule. Owner refusal `crates/ud-web/src/routes/monitoring.rs:1981` · pre-enrolment-change fixture `crates/ud-store/tests/enrolments.rs:1721`
>
> **Milestone gates**
>
> | Milestone | P352 ruling |
> |---|---|
> | **Intermediate build** | **Accept Batch 6.** All six P350 findings and all eight carried Batch 5 gates now have closure for their reviewed scope. P351's closures for version-1 npm, writable parents, failed-probe generation and approval lifetime stand, as do step-8 ordering and offer validation. The additional ignored legacy execution tests retain the decision-57 condition. |
> | **Full VM acceptance** | Close the executor race and its regression, then run **A1–A21 on two disposable VMs**. The corrected checklist calls for rollback and shutdown. Retain the targeted evidence for Stage/re-check, the four default-prefix refusals, actual `0022` mask, approved Update, queued lapse, unrelated-link Restore, and move/back through re-enrolment. The targeted session supplies credit only for the cases it exercised. VM checklist `docs/PLAN.md:18875` |
> | **First real-server account update** | Complete VM acceptance, every A11 identity leg and both A40 tracked-account-service variants on distinct machines, then obtain the owner's go-ahead. Retain P346/P347 credit for A4, A16, private-home operation, real approval, the transient user unit, independent verification and per-link Restore. Repeat affected executor legs on the corrected build. Carried account gate `docs/reviews/astra-p351.md:88` |
> | **First release** | Complete re-signed A10 for changed verified keys, stanza digest and expiry with the matching renewal control. Finish legacy trust/remedy presentation. Retain A5, A8, C1 and A20 credit for their exercised cases. The signed container-item pre-start read remains a gate for the release enabling container-item Update. The daily-health contract and approved-account prompt can come off the release list. Carried release gate `docs/reviews/astra-p351.md:89` |
> | **Other P345 gates** | B and the remaining timing cases precede the first real-server system-package update. C precedes the first real-server rollout. Both D paths precede Stage 2 incident logins. Compose 2.35.0 minimum-version and forward-clock cases precede the first real-server container enrolment. P345 carry-forward `docs/reviews/astra-p351.md:90` |
