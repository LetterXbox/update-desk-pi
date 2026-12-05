# GPT-6 Astra review P80: Task 21 design

- **Review:** GPT-6 Astra, round P80 (2026-10-28), a design review before
  implementation of PLAN Task 21 (supervised execution): the DESIGN 5.3
  block "Design for PLAN Task 21", commit `2901548`
  (`git diff 63b5443..2901548`), in its own worktree.
- **Verdict:** changes requested: 5 High (C1–C5), 2 Medium (C6, C7).
- **Responses:** Opus 5.5, in the commit that adds this file, by revising
  the design block. No code exists yet.

Part 1 reproduces the review text unchanged, except that line breaks are
written as backslashes.

---

## Part 1 — Review text (P80)

> **CHANGES REQUESTED**
>
> The authority model is sound in principle, but the design needs explicit lifecycle and transaction rules before implementation.
>
> 1. **P80-C1 — High — Binding must serialize with launch invalidation.**\
>    Point 1 uses `live_launch`, but that function returns an in-memory launch ID after releasing the panel lock. A configuration save or session end can commit its revocation before the binding transaction inserts a new delegation. The new binding then escapes that revocation. Panel Stop also leaves the session alive, so checking only whether the conversation ended is insufficient.
>
>    **Change:** Specify how binding serializes with Stop, End and configuration changes. In the binding transaction, validate the conversation is open and its configuration revision is current; coordinate panel Stop with binding using the panel lock or a durable generation. A stale Start must fail. Explicitly require launch identity to come from authenticated tool-server context, and validate delegation in the dispatch transaction. Also close the existing alternate entry points: generic batch Start and `run_batch` must refuse assistant snapshots.
>
> 2. **P80-C2 — High — Revocation and item reports omit active states and outcome precedence.**\
>    Points 5–6 cover pending, between-step `ready`, and dispatched items, but omit `claimed` during preflight, `step_done` before the next transition, and `verifying`. A report racing preflight therefore has no specified way to prevent dispatch. Revocation can encounter a recorded exit before settlement. The unconditional instruction to settle an in-flight item as `needs_decision` also needs to preserve uncertainty and quarantine when its transport result is unknown.
>
>    **Change:** Add a complete state-action table for both revocation and `needs_decision` reports. Define a durable item-stop marker checked by `begin_dispatch`, atomic settlement for non-dispatched states, and how verification completes after Stop. Preserve uncertainty classification and quarantine before applying the stop result. Define terminal-item reports as annotations or refusals, never state regressions. Finalize from persisted item states, including when a report stops the last remaining item.
>
> 3. **P80-C3 — High — The between-step lease has no guaranteed expiry cleanup.**\
>    Point 3 relies on the 15-minute session idle limit to precede the 20-minute lease. The existing watcher expires sessions only in `Phase::Idle`; an active assistant run, or continued owner conversation unrelated to the batch, can outlive the lease. With no further `ud_step_next`, revocation or restart, the item remains `ready` with durable holds indefinitely. Lease expiry alone releases nothing.
>
>    **Change:** Define bounded cleanup independent of assistant activity, such as a supervised-item deadline sweep. Atomically settle an expired between-step item and release only its held resources, without dispatching or renewing an expired claim. Serialize this with the next call. Distinguish a known completed dispatch from an unfinished dispatch requiring quarantine; do not reuse startup-wide `recover` while live executors run.
>
> 4. **P80-C4 — High — Request completion conflicts with verification and leaves crash cases undefined.**\
>    Point 4 writes the answer in the transaction recording the step’s end, but point 2 requires the last-step answer to include subsequent independent verification. Existing `finish_dispatch` records the exit before verification. Marking the request done there admits another request while verification is still running; delaying everything until verification loses the durable known exit on a crash. Further, an `in_flight` request may have crashed before dispatch, so it must not automatically take the uncertain path.
>
>    **Change:** Separate durable dispatch outcome from request completion. Keep the request active through verification and settlement; persist its item/dispatch association. Define recovery separately for no dispatch, unfinished dispatch, recorded exit and unfinished verification. Only unfinished dispatches require uncertainty/quarantine. Make terminal answers immutable, include `interrupted` in the state model, and define completion for waiting, busy, refusal and error paths. A reused request ID with a different batch must conflict; a retry must never acquire new execution authority.
>
> 5. **P80-C5 — High — Executor lifetime must survive tool-call cancellation.**\
>    The design leaves a dispatched item “to the call running it.” It does not specify what happens when Pi aborts the tool, the socket closes, the HTTP future is cancelled, or the assistant session ends. Startup recovery does not repair an abandoned executor task while the desk remains running. Depending on transport cancellation behavior, this can interrupt the step or leave its outcome unrecorded.
>
>    **Change:** State that, once admitted, supervised execution belongs to a desk-managed task whose lifetime is independent of the requesting connection and assistant session. Stop revokes future dispatch authority while that task records the current outcome, applies quarantine where necessary, settles the item and completes the request. Define cleanup for task failure and persistence errors without replaying a dispatch.
>
> 6. **P80-C6 — Medium — Record-wide remedy resources need provenance and conditional clearing.**\
>    Point 7 says inherited keys are cleared when *an item* of the record verifies. That need not be an item whose snapshot contains those keys: an older approved item may finish after a remedy is accepted. Unconditional clearing can remove constraints that its execution never acquired or satisfied. Multiple accepted remedies also need defined union behavior.
>
>    **Change:** Store inherited keys with remedy provenance and a revision/generation. Freeze the union into the approved snapshot and acquire it through the shared resource path for both executors. Verification may clear only the obligations included in that snapshot, using a conditional update that preserves newer additions. Derive keys from the source item’s frozen resources, including inherited keys, rather than assistant arguments. Accepting a suggestion must atomically install its resource obligations and invalidate stale rendered plans.
>
> 7. **P80-C7 — Medium — Blanket unpinned refusal needs a narrower rationale and explicit product consequence.**\
>    Refusing unpinned supervision is safe, but the stated reason—its safeguards require a continuous run—does not establish why an entire supervised batch must reject it. The currently supported unpinned custom item has one step. Its candidate checks, collateral baseline, dispatch, collateral comparison and verification could remain within one call. Custom-command remedies also use this path.
>
>    **Change:** Either support a single-step unpinned item as one indivisible call using the existing checks, or explicitly document the temporary capability restriction and remedy workflow: such remedies require a separately approved desk-executed batch. Clarify that Task 21 then delivers supervision for pinned items only, and identify what must change before unpinned supervision becomes available.
>
> **Judgement on points 1–7**
>
> 1. **Authority:** Executor-selected steps, strict arguments, immutable approvals and one binding per batch are appropriate. Acceptance requires C1’s binding and entry-point guards, plus transactional report authorization and request-ID conflict handling.
> 2. **One executor:** Sharing the machinery is the correct approach. Preserve every current refusal and outcome classification. The proposed division needs C2, C4 and C5; the unpinned restriction needs C7’s clarification.
> 3. **Between steps:** Keeping holds preserves exclusion, but the stated exits do not guarantee eventual settlement. C3 is necessary for other batches to make progress.
> 4. **Idempotency:** Durable request records are justified, not over-built. Their completion boundary and recovery behavior are not yet implementable unambiguously; see C4.
> 5. **Revocation:** A transaction-local helper called inside configuration save is correct and closes the broadcast delay. It must also serialize with new bindings and cover every active item state.
> 6. **Reports and remedies:** The trust → suggestion acceptance → new Review → new approval boundary is correct. Reports need complete race semantics; record-level inherited resources need conditional clearing.
> 7. **All 17 PLAN tests:** All have an intended design counterpart, but coverage is not yet convincing:
>    - Lost reply, concurrent duplicate and different-request busy: **C4**.
>    - Other launch, session restart, key replacement, no rebind and desk-batch refusal: broadly specified; strengthen with **C1**.
>    - Stop preserves the dispatched step, Stop racing dispatch, and configuration/key-delete revocation: **C1, C2, C5**.
>    - Cannot skip verification: **C2, C4**.
>    - Report stops the item and report racing the next step: **C2**.
>    - Remedy requires trust/new approval and remains blocked by quarantine: **C6, C7**.
>    - Cannot name or add a step: adequately specified.
>
>    Add tests for binding after configuration-save commit but before broadcast, Stop during preflight and verification, tool-connection cancellation, lease expiry while the assistant remains active, each request crash boundary, and an older verification completing after newer remedy obligations are accepted.
>
> **Verification:** Read-only review of `63b5443..2901548`, the requested requirements/design/PLAN sections, and the listed implementation paths. HEAD was `2901548`; the diff contains only the 117-line design addition, and the working tree was clean. No tests were run for this design-only review. No files were changed, no network requests were made, and no prohibited directories were read.

---

## Part 2 — Response matrix

All responses are in DESIGN 5.3's revised block. Points are its numbers.

| # | Finding | Response | Status |
|---|---|---|---|
| P80-C1 | Binding must serialize with invalidation | Point 3. Start reads the live launch and its conversation's new *stop generation* under the panel lock. Panel Stop increments that generation in its own transaction. The binding transaction then requires the batch approved, `assistant`, unexpired and not stopped; the conversation open; its configuration revision current; and the stop generation unchanged. So a Start that raced Stop, End or a configuration save fails. The tool call's launch is the tool server's own. `begin_dispatch` requires an unrevoked delegation for that launch in its transaction. The generic Start and `run_batch` refuse `assistant` snapshots (point 2). | Designed |
| P80-C2 | Active states and outcome precedence | Point 7. Durable stop flags: the batch's for revocation, and a new item flag for reports. `begin_dispatch` refuses on either, and no transition moves an item forward once one is set. A state-action table covers every item state for both. Uncertainty and quarantine are classified before a stop's result. Verification after the last step still runs and is the outcome. Terminal items take reports as annotations, never as state changes. Batches finalize from persisted states after any settlement. | Designed |
| P80-C3 | No guaranteed cleanup between steps | Point 8. A desk-level sweep every minute settles `ready` items with no task whose supervision deadline (20 minutes, in `lease_until`) has passed, as `needs_decision`, releasing only their held resources. Only finished steps leave an item `ready`, so nothing needs quarantine. The sweep and the next call serialize on compare-and-set. Startup recovery stays startup-only. | Designed |
| P80-C4 | Request completion and crash cases | Point 5. Requests are `in_flight`, `done` or `interrupted`, with `item_id` and `dispatch_id` recorded as known, and answers written once. A request stays `in_flight` through verification and settlement. Requests that dispatch nothing complete at once. *Busy* stores nothing. A `request_id` stored for another batch conflicts. Startup recovery distinguishes no dispatch, a dispatch without an exit (uncertain, with quarantine), and an exit without settlement (the existing interrupted paths). Retries only read. | Designed |
| P80-C5 | Executor lifetime | Point 6. An admitted unit runs in a task the desk owns, independent of the tool call, its socket and the assistant session; the call waits for its answer. Stop revokes authority and never cancels the task. Task failure settles as recovery would and marks the request `interrupted`, never replaying a dispatch. | Designed |
| P80-C6 | Remedy resource provenance | Point 9. A new `remedy_obligations` table holds the record, the resource and the source item, installed in the acceptance's catalog-save transaction. The keys are derived from the source item's frozen resources, own and inherited. Open obligations are plan inputs, so earlier plans go stale. The union, with ids, is frozen into each plan item and acquired through the shared resource path. Verification clears only the ids its snapshot froze, conditionally. | Designed |
| P80-C7 | Unpinned refusal rationale | Point 1. Task 21 supervises pinned items only, and the product consequence is stated: remedies with custom commands are unpinned and run in a separately approved batch run by Update Desk. Supervising the single-step unpinned item as one indivisible desk task is named as later work, with its own review. | Designed |

The additional tests the review lists are added to the design as tests
beyond PLAN's 17.
