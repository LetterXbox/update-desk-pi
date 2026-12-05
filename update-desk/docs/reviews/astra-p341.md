# GPT-6.2 Astra review P341: DESIGN 2.1, clients of the desk (revise; two present findings)

- **Review:** GPT-6.2 Astra, round P341 (2026-11-22), in its own checkout,
  of HEAD `ffe7802`: DESIGN 2.1 *Clients of the desk* (the owner's decision
  of 2026-11-22 in REQUIREMENTS) and the designer's audit of checks that
  live only in the page layer. Written by Opus 5.5 through a helper
  session. Code read only.
- **Verdict:** revise 2.1. The shared-core rule is sound.
  - **Present findings (medium):** 1, a stale tab can enqueue a second
    system update (audit item 3); 2, a scope save can commit a deleted
    record (audit item 7). Both close in Batch 6.
  - **Audit corrections:** finding 3 (command-trust gates omitted),
    finding 4 (browser session issuance misdescribed), and the table's
    amendments to items 4, 5, 6, 9 and 10.
  - **Timing:** items 1 and 6 in Batch 5; items 3 and 7 in Batch 6, with
    command approval's full identity, lapse and per-use checks as Batch 6
    acceptance criteria; items 2, 4, 5, 8 and 10 after the VM gate, before
    another client reaches the action; item 9's two refusals kept until the
    executor is retired.
  - **Open for the owner:** the native client's sign-in and transport.

---

## Part 1 — Review text (P341)

> **Revise §2.1 before accepting P341. The shared-core rule is sound, but two checks can already be bypassed through the website, and two audit entries overstate what lives only in the page layer.**
>
> Reviewed HEAD `ffe780257c72e8dd95ab20dd8025b2e555a0c488`, by source inspection only. References are relative to `update-desk/`. In the table, `routes/` means `crates/ud-web/src/routes/`.
>
> | Item | Status | Reason, with file:line |
> |---|---|---|
> | §2.1 accuracy | Amend | The item click re-evaluates the row inside the write transaction. The system click checks the vector, enrolment, tracked digest, restarts, freshness, origins, account and wrapper. Qualify the claim that it rechecks the offer with the exception in item 3. The template views do carry presentation fields rather than a reusable data contract. `crates/ud-store/src/clicks.rs:740,789,870,1085,1122,1150`, `crates/ud-web/src/view_updates.rs:298,395` |
> | 1. Account Restore | Confirmed for owner-initiated Restore | Both recovery entry points check `uses_wrapper()` before entering the store. Batch 5 should have one eligibility decision for displaying and accepting an account Restore against its supported backup. `routes/batches.rs:392,527`, `crates/ud-store/src/recovery.rs:651` |
> | 2. Attestation | Confirmed | The handlers require an affirmative answer. The store accepts the action and records prescribed wording without receiving that answer. `routes/batches.rs:279,370,495`, `crates/ud-store/src/recovery.rs:163`, `crates/ud-store/src/exec.rs:1141` |
> | 3. Unfinished system run | **Present bypass** | The view suppresses the offer. The POST calls `click_system` directly, and a fresh click ID can create another batch. `crates/ud-web/src/view_updates.rs:434`, `routes/updates.rs:378`, `crates/ud-store/src/clicks.rs:1069,1197` |
> | 4. Host enrolment | Confirmed, broader than listed | The route also owns the expiring, single-use confirmation token bound to the host. Keep it together with expected-key matching and generation checks across probing and publication. `routes/monitoring.rs:650,713,813,826,866` |
> | 5. Key rebinding | Confirmed for rebinding | The route requires a destination-change answer, recent authentication for reuse, and re-entry for a prefix-constrained provider. Launch independently checks the binding in `ud-assistant`, outside §2.1’s three named crates. `routes/settings.rs:366`, `crates/ud-assistant/src/launch.rs:261` |
> | 6. Local wrapperless work | Narrow the claim | The route refuses to **save the opt-in** for local transport. Core admission already branches on local identity before considering the wrapperless exception. `routes/install.rs:618`, `crates/ud-core/src/admission.rs:766` |
> | 7. Scope membership | **Present race** | The route reads the catalog before the scope write. The write transaction compares only the scope revision. `routes/monitoring.rs:392,402`, `crates/ud-store/src/scope.rs:126` |
> | 8. Discovery start | Confirmed | The route checks host existence, enablement, request length and a live launch. Tool use independently checks launch ownership, session lifetime and host enablement. `routes/discovery.rs:187,201,206`, `crates/ud-assistant/src/tools.rs:986,1197,1420` |
> | 9. Supervised unpinned step | Approval only | The route refuses approval and the executor independently refuses execution. Retire the approval path with the executor under decision 57. `routes/review.rs:187`, `crates/ud-exec/src/supervised.rs:422` |
> | 10. Discovery URL | Partly refuted | The HTTP handler and assistant both use the adapter’s canonicalizer. The store takes a raw string, so a new writer could omit validation. The cited line 345 concerns path consent. `routes/discovery.rs:307,345`, `crates/ud-adapters/src/docs.rs:42`, `crates/ud-assistant/src/tools.rs:1344`, `crates/ud-store/src/discovery.rs:431` |
> | Batch 6 command approval | Strengthen PLAN | PLAN binds the command check to argv. DESIGN already specifies the fuller approval identity, lapse and per-invocation checks. Make those Batch 6 acceptance criteria. `docs/PLAN.md:15398`, `docs/DESIGN.md:17890,17900` |
> | Native sign-in and transport | Open | Both lists are explicitly options for the owner. Plain HTTP is the website decision. Correct the browser description separately. `docs/DESIGN.md:225,4974,5139,17040` |
>
> ### Findings
>
> 1. **Medium — A stale tab can enqueue a second system update.** Open two tabs before clicking. While the first run is active and its vector still current, submit the other tab’s independently generated click ID. The host lock serializes work but the second authorization is recorded. After same-ID replay handling, reject another outstanding system click for that host inside the snapshot transaction, including one awaiting its first run. Test both distinct-ID refusal and same-ID replay.
> 2. **Medium — A scope save can commit a deleted record.** A concurrent record deletion can commit between the route’s membership check and `save_scope`, without advancing the scope revision. Validate submitted IDs against the current catalog inside the scope write transaction. `routes/monitoring.rs:395,1748`, `crates/ud-store/src/revisions.rs:185`, `crates/ud-store/src/scope.rs:134`.
> 3. **Medium — The audit omits command-trust gates.** A new catalog editor could skip the editable-field restrictions and custom-probe trust flow. Explicit acknowledgements for custom probes, proposed commands and paired steps also live in handlers. Inventory those with catalog secret screening, local discovery-root canonicalization and manual Re-check admission. Reuse shared operations for surviving paths. `routes/monitoring.rs:283,1473,1804,1979,2174`, `routes/discovery.rs:88`, `routes/inventory.rs:155,167,175`.
> 4. **Low — §2.1 misdescribes browser session issuance.** An eligible GET or HEAD without Fetch Metadata can receive a view-only session. The top-level restriction applies to cross-site requests. `Sec-Fetch-Site` is optional outside exact-rewrite proxy mode and cannot authenticate a native client. Correct the wording and retain server-side view-only and recent-auth gates. `crates/ud-web/src/auth.rs:217,244,453,481`, `crates/ud-web/src/csrf.rs:35,94`.
>
> ### Rulings
>
> **Batch 5:** items **1 and 6**. Implement account Restore eligibility and the local-account refusal with account npm. Retire the obsolete opt-in.
>
> **Batch 6:** items **3 and 7**. Both affect current web requests. Require an owner-authenticated, recently authenticated approval bound to the displayed record, card revision, enrolment, account and exact approved inputs. Store it atomically. A new card revision, enrolment change or withdrawal invalidates it. Check before acceptance probes, daily checks, update steps, verification and Restore confirmation, including resumed work. Test stale approval directly through the shared operation and executor. The Update click remains separately required.
>
> **After the VM gate, before another client reaches the action:** items **2, 4, 5, 8 and 10**. For **9**, preserve both refusals until executor retirement. No native API, sign-in choice or transport choice is needed for the VM gate.

---

## Part 2 — Responses

- **The designer's revision (Opus 5.5, `04d1077`):** DESIGN 2.1 now has
  every table amendment and findings 3 and 4, with each page-layer check's
  gate; items 3 and 7 are marked present defects for Batch 6. Astra
  reviewed it in P342 (`astra-p342.md`).
- **PLAN:** Batch 5 takes items 1 and 6; Batch 6 takes items 3 and 7 and
  command approval's full criteria.
