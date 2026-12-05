# GPT-6 Astra review P82: Task 21 design, revision 2

- **Review:** GPT-6 Astra, round P82 (2026-10-28), of the Task 21 design
  as revised after P81, commit `661a98c` (`git diff 8a78a37..661a98c`), in
  its own worktree.
- **Verdict:** changes requested: 1 Medium (C1, blocking), 1 Low (C2).
  P81-C1 to C4 judged resolved in substance.
- **Responses:** Opus 5.5, in the commit that adds this file, by revising
  the design block. No code exists yet.

Part 1 reproduces the review text unchanged, except that line breaks are
written as backslashes.

---

## Part 1 — Review text (P82)

> **CHANGES REQUESTED**
>
> 1. **P82-C1 — Medium — Point 7: `resolved` is an existing item state.**\
>    The new assertion that owner claims leave item state unchanged contradicts both DESIGN 5.2 and `routes/batches.rs:133–153`: `accept_item` explicitly transitions `needs_decision` to `resolved`. The response matrix repeats this incorrect assertion. Consequently, the supposedly completed stop table still omits a reachable terminal state.
>
>    **Concrete change:** Include `resolved` in the terminal row: revocation leaves it unchanged; reports only annotate it. Preserve it during request recovery, without lifting quarantine or clearing remedy obligations. Correct the response matrix. Add a test covering owner acceptance followed by Stop/report and recovery of an unfinished request associated with that settled item. Removing `resolved` would require a separately specified behavior change, including existing persisted rows.
>
> 2. **P82-C2 — Low — Points 5 and 8, added crash tests: handback’s crash boundary contradicts its transaction.**\
>    Point 8 commits `ready`, cleared ownership, the supervision deadline and the request answer together. Therefore, “handback but before the answer” is not a committed crash window, and an `in_flight` request with its item already handed back should be unreachable under this protocol.
>
>    **Concrete change:** Test crashes immediately before and after the atomic handback commit. After commit, retry must return the stored answer without advancing. Keep the separate settlement-before-answer test where those writes are separate. Label the recovery table’s handed-back/`in_flight` combination as defensive handling of an otherwise unreachable combination, or remove it. This is not independently blocking.
>
> **Judgement on points 1–3**
>
> 1. **P81 resolution**
>    - **C1:** The substantive stop-precedence defect is resolved: outcome classification precedes stop handling, known failures retain their classification, uncertainty retains quarantine, and successful final steps still verify. The terminal-table correction remains outstanding under P82-C1.
>    - **C2:** Atomic request–item and request–dispatch links resolve the identified crash windows. Recovery preserves settled outcomes and prohibits replay. P82-C2 concerns consistency of the handback specification and tests.
>    - **C3:** Resolved at design level. The retained failed-unit registry entry, blocked batch, sweep retries and committed-write requirement establish continuing responsibility. Admission followed by task creation without an intervening `await` addresses call cancellation.
>    - **C4:** Resolved at design level. Persisted ownership, transactional takeover, expiry checks, atomic handback and sweep eligibility define both race orders. The stated stop-first handback behavior requires checking both stop flags inside the handback transaction; state/owner comparison alone would not establish it.
>
> 2. **Revision-specific concerns:** The incorrect denial of `resolved` introduces a concrete contradiction with existing behavior. The handback recovery/test wording also needs reconciliation. No further implementation blocker identified.
>
> 3. **Implementability and tests:** All 17 PLAN tests have design counterparts, and the added tests cover the principal P80/P81 failure boundaries. The design is otherwise sufficiently specific to implement. **P82-C1 blocks acceptance until corrected; P82-C2 is a nonblocking clarification.**
>
> **Verification:** Read-only review of `8a78a37..661a98c`, the requested background sections and relevant paths in all named source files. The diff contains only the two specified documentation files; `git diff --check` passed and the working tree was clean. No tests were run for this design-only review. No files were modified, no network requests were made, and no prohibited directories were read.

---

## Part 2 — Response matrix

| # | Finding | Response | Status |
|---|---|---|---|
| P82-C1 | `resolved` is an existing item state | Agreed: `accept_item` moves `needs_decision` to `resolved`. Point 7's terminal row now lists `resolved`: revocation leaves it unchanged, and a report only annotates it. Request recovery keeps it, lifting no quarantine and clearing no remedy obligation. A test covers the owner's acceptance followed by a Stop or a report, and the recovery of an unfinished request whose item is `resolved`. `astra-p81.md` has a "Corrected in P82" note. | Designed |
| P82-C2 | Handback's crash boundary contradicted its transaction | The added crash tests now crash right before and right after the atomic handback; after it, a retry returns the stored answer and advances nothing. The settlement-before-answer test stays where those writes are separate. The recovery table's handed-back row is marked defensive, for a combination that should not occur. Point 8's handback transaction also checks both stop flags first, as the review's judgement notes, settling per point 7 if either is set. | Designed |
