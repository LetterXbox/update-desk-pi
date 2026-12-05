# GPT-6 Astra review P328: DESIGN 15.2.8 outside-change rule, revised (accepted)

- **Review:** GPT-6 Astra, round P328 (2026-11-17), a design re-review,
  in its own checkout, of `git show 0600081`: the 15.2.8 block "Outside
  package changes between a check and an action", revised by Opus 5.5
  through a helper session for P327. Read only.
- **Verdict:** **accepted as a design contract** at `0600081`.
  - **P327:** all five findings are closed, and there are no new
    findings.
  - **Implementation still open:** P324-C1, P325-2 and P326-C1 to C3
    stay open in code until the implementation is reviewed with the
    block's required evidence.
- **Responses:** in Part 2.

---

## Part 1 — Review text (P328)

> **P328 verdict: accepted as a design contract** at `0600081`.
>
> All five P327 findings are **Closed**. Line references below refer to the revised §15.2.8 block.
>
> | P327 finding | Status | Reason |
> |---|---|---|
> | **1 — Comparison vector** | **Closed** | Lines 17924–17931 include unchanged and absent covered packages, frozen exclusions, and tracked packages whose units are operated. Guard membership grants neither mutation authority nor restore coverage. |
> | **2 — Intermediate state** | **Closed** | Lines 17932–17952 distinguish signed authority from observations, require otherwise unknowable fields to be bound under the lock, and refuse missing evidence. They preserve §14.4’s checks and legitimate unpacked/deferred-trigger states without accepting unrelated pending work on a version match. |
> | **3 — Next Restore** | **Closed** | Lines 17987–17999 use the latest established package-operation outcome. Successful package restoration permanently excludes the earlier post-update baseline from that recovery. Partial restoration permits only an exact, signed selection among previously permitted states, revalidated under exclusion. Unresolved commands still bar recovery. |
> | **4 — Detection claim** | **Closed** | Lines 17969–17986 limit detection to differences in the comparison vector, disclose same-state and out-of-vector changes, and retain package-script and hook limitations. Hook refusal cannot imply that nothing changed. |
> | **5 — Capture after mismatch** | **Closed** | Lines 17958–17963 prohibit subsequent mutations, including stages inside the current request, while permitting bounded read-only capture and reconciliation. Automatic restore and best-effort service start cannot follow a mismatch. |
>
> **New findings: none.** No additional required wording.
>
> I found no new conflict with section 15 or accepted Batches 1 and 2:
>
> - Batch 1’s unpack/configure sequence remains legitimate. A comparison mismatch is now an explicit quarantine path; ordinary failures retain capture-before-restore behavior where restoration remains admissible.
> - Batch 2’s command uncertainty, lock retention and recovery rules remain intact. **Accept** releases quarantine without repairing packages, clearing failed-state evidence or establishing health.
> - The comparison vector does not widen package effects, backup coverage or owner authorization. Account and npm methods remain outside this dpkg-lock rule.
>
> The block is **sufficient to implement against** and addresses the design class behind **P324-C1, P325-2 and P326-C1–C3**. Those implementation findings are **not closed by this documentation commit**. Closure requires implementation review and the evidence at lines 18007–18017: real hook contention and continuous exclusion, drift before later mutations, complete-vector and repeated-recovery cases, assertions that no later mutation executes, and affected Batch 1/2 regressions.
>
> Read-only review only. No edits, commits, builds, tests or host access.

---

## Part 2 — Responses

- **Accepted.** The implementer builds the block into Batch 3's restore
  path and the wrapper, with the required evidence listed in the block.
  Astra reviews that as P329.
