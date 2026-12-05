# GPT-6 Astra review P85: Task 21 remedies and the P84 fixes

- **Review:** GPT-6 Astra, round P85 (2026-10-28), in its own worktree, of:
  - the P84 fixes (`git show de13b0c`);
  - PLAN Task 21 part 2, remedies (`git diff de13b0c..e930e02`).
- **Verdict:** changes required: three Medium findings in part 2. The P84
  fixes address their findings.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths and line breaks
are written as backslashes.

---

## Part 1 — Review text (P85)

> **CHANGES REQUIRED**
>
> The P84-C1, C2 and C3 fixes address the reported defects. Three blocking findings remain in Task 21 part 2.
>
> 1. **P85-C1 — Medium — Remedies: stale rendering**\
>    **Location:** `update-desk/crates/ud-adapters/src/render/mod.rs:511`, `update-desk/crates/ud-store/src/plans.rs:80`.
>
>    **Failure scenario:** Rendering reads an open remedy, then a verifying batch clears its obligations before the render is saved. Clearing supersedes existing plans but changes no catalog revision. The render can subsequently read current evidence and empty obligations, then save a new current plan containing the now-inactive remedy’s commands. `save_plan_checked` does not check obligation state, so that stale plan remains approvable.
>
>    **Suggested fix:** Read remedy selection and obligations consistently, and include their revision or exact state in the transactional plan-input check. Test clearing between remedy selection and plan save.
>
> 2. **P85-C2 — Medium — Remedies: crash recovery**\
>    **Location:** `update-desk/crates/ud-exec/src/lib.rs:975–984`; recovery selection at `update-desk/crates/ud-store/src/exec.rs:899`.
>
>    **Failure scenario:** Settlement commits `verified_installed`, then the process crashes—or clearing fails—before `clear_obligations` commits. Recovery excludes terminal verified items, so it never retries this clearing. The remedy remains active indefinitely: subsequent reviews continue selecting its commands, including for later updates, despite its successful completion. This preserves more than resource holds.
>
>    **Suggested fix:** Commit successful settlement, frozen-ID clearing and plan supersession atomically, or persist a recoverable clearing obligation and reconcile it for terminal verified items. Test the boundary after settlement and before clearing, including recovery’s verification path.
>
> 3. **P85-C3 — Medium — Remedies: pair attestation identity**\
>    **Location:** `update-desk/crates/ud-web/src/routes/monitoring.rs:1278–1292`.
>
>    **Failure scenario:** A record contains an update-plan custom step and a remedy step with the same ID, which catalog validation permits. This can arise after editing the original update plan. Both Monitoring buttons address the same endpoint, which always chooses the update-plan step first. Clicking the remedy’s button therefore attests the wrong pair and leaves the remedy unattested.
>
>    **Suggested fix:** Include the section—and preferably remedy identity—in the attestation request and validate that exact target. Alternatively, enforce record-wide step-ID uniqueness. Test colliding IDs with different commands and pairs.
>
> **Blocking findings remain.** Verification was read-only; `git diff --check de13b0c^..e930e02` passed. Tests were not run because host policy requires remote Rust builds, conflicting with the no-network constraint. No files were modified, network requests made, or prohibited directories read.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P85-C1 | A render could select a remedy, then save after its obligations were cleared, leaving an approvable plan with the inactive remedy | Agreed. A render reads each basket record's open obligations, with their remedy ids, once (`Store::open_remedy_obligations`). They decide both the remedy overlay and what the item inherits. They become plan inputs (`PlanInputs.obligations`), and `save_plan_checked` compares them in its transaction with the record's open obligation ids. | `plan_save_refused_when_obligations_changed`: obligations cleared, or added, between the read and the save refuse it; current ones save | Resolved |
| P85-C2 | Settlement and clearing were separate, so a crash or failure between them left the remedy active | Agreed. `Store::settle_item_clearing` clears the frozen ids in the transaction that settles `verified_installed`, superseding open plans if any was open. Both the executor's verification and recovery's re-verification use it. A failure to clear leaves the item unsettled, in `verifying`, which recovery verifies again. | `verified_settlement_and_clearing_commit_together`: a failing clear rolls the settlement back; recovery then settles and clears | Resolved |
| P85-C3 | An update-plan step and a remedy step could share an id, so attesting one could attest the other | Agreed. Catalog validation now requires custom step ids to be unique across the record, update plan and remedy together. Accepting a remedy whose step id the plan uses is refused when the catalog is parsed. | `remedy_section_round_trips_and_step_ids_are_unique_in_the_record` (ud-core): a colliding id is refused; distinct ids round-trip, and the record renders from the remedy only while it is open | Resolved |

**Mutation notes.** Four mutations were run, and each was detected:
- the obligation input check ignored;
- a clearing failure ignored;
- clearing never done;
- step ids checked only within the remedy.

**Verification.** The workspace has 947 tests passing and 12 ignored.
Clippy, `cargo fmt` and `git diff --check` are clean.
