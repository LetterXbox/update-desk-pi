# GPT-6 Astra review P81: Task 21 design, revision 1

- **Review:** GPT-6 Astra, round P81 (2026-10-28), of the Task 21 design
  as revised after P80, commit `8a78a37` (`git diff 2901548..8a78a37`), in
  its own worktree.
- **Verdict:** changes requested: 3 High (C1–C3), 1 Medium (C4). P80-C1,
  C6 and C7 judged resolved.
- **Responses:** Opus 5.5, in the commit that adds this file, by revising
  the design block. No code exists yet.

Part 1 reproduces the review text unchanged, except that line breaks are
written as backslashes.

---

## Part 1 — Review text (P81)

> **CHANGES REQUESTED**
>
> 1. **P81-C1 — High — Point 7: stop precedence still conflicts with final-step verification.**\
>    The `dispatched` row says every known exit after Stop settles `needs_decision`. The `step_done` row instead requires verification after the last step, with verification determining the outcome. Thus Stop immediately before versus immediately after recording the same successful final exit can produce different outcomes—and the former path skips verification. The blanket prohibition on forward transitions also contradicts continuing into verification.
>
>    **Concrete change:** Define one precedence rule independent of that timing: classify and persist the transport outcome first; preserve uncertainty and quarantine; specify how known failures retain their classification; for a successful final step, run verification despite Stop; for a successful non-final step, settle `needs_decision`. Explicitly exempt outcome recording, verification and settlement from the prohibition on forward progress. Include `resolved` among terminal states; identify unpinned-only states as outside this table’s scope.
>
> 2. **P81-C2 — High — Point 5: request recovery needs atomic associations and the post-settlement case.**\
>    Recording `item_id` and `dispatch_id` “as soon as they are known” does not establish atomicity. Existing `begin_dispatch` commits the dispatch before returning its ID. Linking the request afterwards creates a crash window where recovery sees no `dispatch_id` although a dispatch exists. The recovery list also omits a settled item whose request answer was not committed, and a non-final step returned to `ready` before request completion.
>
>    **Concrete change:** Persist the request–item association atomically with claiming/resuming ownership, and the request–dispatch association in `begin_dispatch`’s transaction. Specify recovery for every persisted combination, including already-settled items and between-step `ready`. Preserve terminal item outcomes and quarantine; complete the interrupted request without replay. Add crash tests immediately after dispatch commit and immediately after item settlement/between-step handback but before answer commit.
>
> 3. **P81-C3 — High — Point 6: failure handling assumes its recovery writes succeed.**\
>    Separating the executor task from the tool future resolves connection cancellation. However, “the wrapper settles … then marks the request interrupted” does not resolve persistence failure when those cleanup writes also fail. The desk can remain alive with an abandoned `in_flight` request, active item and durable holds; the sweep excludes several such states.
>
>    **Concrete change:** Define who retains responsibility until cleanup commits. For example, retain a failed-unit recovery entry, block further execution for the affected batch, and retry item-scoped recovery; alternatively enter a defined fail-closed service state requiring startup recovery. Never release holds or acknowledge durable completion without successful persistence. Also make admission-to-task-registration cancellation-safe, so an admitted request cannot lose its owner before the task starts. Test admission cancellation, task panic, and repeated cleanup-write failure.
>
> 4. **P81-C4 — Medium — Points 6–8: task ownership is not part of the specified serialization.**\
>    The sweep must distinguish two items with the same persisted `ready` state: one between calls and one owned by a task about to dispatch. A compare-and-set on item state alone does not distinguish them. The design names a desk task registry but does not specify how ownership acquisition, release and the sweep’s “no task owns” check serialize.
>
>    **Concrete change:** Specify an ownership token or a shared locking protocol covering task registration, item selection, sweep eligibility and handback. Check expiry before taking over a between-step item, without renewing an already-lapsed lease. State how a losing next call completes its request and how a refusal settles the item it owns. Test both race orders at the deadline and during handback. This is a design clarification needed before implementation.
>
> **Judgement on points 1–3**
>
> 1. **P80 resolution:**\
>    - **C1:** Resolved for the identified stale-binding race: the captured stop generation, open-conversation/current-revision checks and transactional dispatch guard provide the required ordering. Alternate executor entry points are closed.
>    - **C2:** Partially resolved; the expanded table helps, but P81-C1 remains.
>    - **C3:** The independent sweep resolves missing cleanup in principle; P81-C4 remains.
>    - **C4:** Partially resolved; completion now includes verification, but P81-C2 remains.
>    - **C5:** Connection cancellation is resolved; failure cleanup remains incomplete under P81-C3.
>    - **C6:** Resolved at design level. Snapshot-derived provenance, unioned obligation IDs, approval staleness checks and conditional clearing preserve newer obligations.
>    - **C7:** Resolved. Pinned-only supervision and separately approved desk execution of custom-command remedies are explicit.
>
> 2. **Revision-specific concerns:** The main remaining problems are contradictory stop outcomes and unspecified persistence/ownership boundaries. The remedy lifecycle and pinned-only scope introduce no additional blocker identified here. Implementation should interpret successful verification as `verified_installed`; failed verification and owner acceptance of an observation must not clear obligations.
>
> 3. **Implementability and tests:** All 17 PLAN tests have intended design counterparts, and the added P80 tests are relevant. They are not yet sufficient to disambiguate the cases above. Add final-step Stop timing, dispatch-association and post-settlement crash windows, admission cancellation, failed recovery writes, and sweep/ownership races. **The design cannot yet be accepted; P81-C1–C3 block implementation, and C4 should be specified in the same revision.**
>
> **Verification:** Read-only review of `2901548..8a78a37`, the requested requirements/design/PLAN sections, and relevant implementation paths. HEAD was `8a78a37`; the diff changes only the two specified documentation files, and the working tree was clean. No tests were run for this design-only review. No files were modified, no network requests were made, and no prohibited directories were read.

---

## Part 2 — Response matrix

All responses are in DESIGN 5.3's revised block. Points are its numbers.

| # | Finding | Response | Status |
|---|---|---|---|
| P81-C1 | Stop precedence conflicted with final-step verification | Point 7. A stop blocks only forward motion: claiming, takeover, preflight to `ready`, and dispatch. Outcome recording, verification and settlement are never blocked. One precedence rule applies after any step, whenever the stop arrived: the outcome is classified and persisted first (`uncertain` with quarantine kept, `step_failed` kept, success `step_done`). Then, under a stop, a successful final step is still verified and that is the outcome, while a successful non-final step settles `needs_decision`. The table's terminal list is completed. There is no `resolved` item state (owner claims are events), and unpinned-only states are out of scope. | Designed |
| P81-C2 | Atomic associations and the post-settlement case | Point 5. The request's `item_id` is written in the ownership transaction, and its `dispatch_id` inside `begin_dispatch`'s transaction. The recovery table covers every persisted combination, including an already-settled item and an item handed back between steps, keeping terminal outcomes and quarantine and never replaying a dispatch. | Designed |
| P81-C3 | Failure handling assumed its writes succeed | Point 6. A failed unit's registry entry stays responsible until cleanup commits. The batch is blocked, answering *busy*, and cleanup (the unit-scoped recovery) is retried by the sweep. Nothing is released or answered without a committed write. Admission and the task's spawn have no `await` between them. | Designed |
| P81-C4 | Ownership not part of the serialization | Point 8. A `task_owner` column on `batch_items`, with every ownership transition a compare-and-set on state and owner together. Takeover checks the deadline and never renews a lapsed lease; a lapsed item is settled in that transaction and the request answered. Handback clears the owner and sets the deadline in one transaction. The sweep only settles unowned `ready` items past their deadline. Both race orders, call against sweep and handback against stop, are spelled out. | Designed |

The review's added tests are added to the design's list.

**Corrected in P82** ([astra-p82.md](astra-p82.md)). The P81-C1 response
above says there is no `resolved` item state. That is wrong: the owner's
acceptance (`accept_item`) moves `needs_decision` to `resolved` (DESIGN
5.2). The design now lists it as terminal and keeps it in recovery.
