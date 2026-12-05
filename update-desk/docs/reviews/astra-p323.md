# GPT-6 Astra review P323: the P322 fixes to Stage 1 Batch 2 (accepted)

- **Review:** GPT-6 Astra, round P323 (2026-11-17), in its own checkout,
  of `git show 0e9c9a7`, the answers to P322, written by Opus 5.5
  through a helper session. Code read only.
- **Verdict:** **Batch 2 accepted** at `0e9c9a7`, as a non-deployable
  intermediate build. P322-C1 and C2 are closed, and C2 also closes the
  rest of P321-C3. There are no new findings.
- **Responses:** in Part 2.

---

## Part 1 — Review text (P323)

> **P323 verdict: ACCEPTED** for Batch 2 at `0e9c9a7`, as a non-deployable intermediate build.
>
> - **P322-C1 — Closed.** Both unreadable-state paths now require affirmative unit-quiescence evidence before returning `Interrupted`. A present or uncheckable unit cannot establish termination. `cancel` follows the same rule; maintenance foreground handling, recovery following, and run-command handling leave `Uncertain` unresolved. The request therefore retains its lock.
>
> - **P322-C2 — Closed.** Scheduled checks and individual Re-checks supply the catalog snapshot actually used for dispatch. Transactional admission validates its connection digest against both the recorded and current revisions, and checks enrolment/machine-key consistency before sending anything. Recovery uses the recorded revision and refuses a changed enrolment key. This also closes the remaining snapshot defect from P321-C3.
>
> **No new P323 correctness or safety findings.**
>
> The C2 store tests cover the reported edit-before-lock and re-key cases. They do not establish scheduler-level timing coverage, but inspection confirms the snapshot is passed through both entry points to admission and dispatch. That evidence limitation does not block this intermediate acceptance.
>
> I read the reported checks and VM results without rerunning them. This review performed no edits, commits, builds, tests, privileged operations, or network operations.

---

## Part 2 — Responses

- **Batch 2 is accepted** (f6f8986, with the fixes 7187e36, 3c5af6a and
  0e9c9a7, over P320 to P323). PLAN Task 33 marks it with Batch 3's
  commit. No response is needed.
