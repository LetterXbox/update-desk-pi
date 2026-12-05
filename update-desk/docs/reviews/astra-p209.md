# GPT-6 Astra review P209: Task 28 Part B, fix for review P207

- **Review:** GPT-6 Astra, round P209 (2026-11-07), in its own worktree,
  of `git diff c63f351..8a795a2`: the answer to P207, made by Opus 5.5
  through a helper session. `RunTools` becomes a handle that passes each
  call to the desk over a channel; the desk's own future, polled beside
  the driver, runs the whole call and follows its command to the end;
  every driver exit waits for the desk's calls before the sweep and
  verification. Code read only; the reviewer did not compile or run the
  tests.
- **Verdict:** **changes required**, with two findings (P209-C1 and C2).
  Cancellation ownership was found fixed; scheduling starvation and
  unbounded buffering remained. No private operational material was
  found.
- **Responses:** Opus 5.5 made the fixes, through a helper session, in
  the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`8a795a2`.

---

## Part 1 — Review text (P209)

> **CHANGES REQUIRED**
>
> Reviewed `c63f351..8a795a2` and P207 Part 2. **P207-C1 is substantially addressed, but not fully closed:** cancellation ownership is fixed; scheduling starvation and unbounded buffering remain.
>
> 1. **P209-C1 — High: driver-first polling can still starve command supervision.**
>
>    References: update-desk/crates/ud-exec/src/run.rs:1605, update-desk/crates/ud-exec/src/run.rs:1607, update-desk/crates/ud-exec/src/run.rs:1609, update-desk/docs/DESIGN.md:10730.
>
>    **Failure scenario:** after a command launches, the driver processes a continuously ready stream of provider messages using Tokio operations. It consumes the task’s cooperative budget before returning `Pending`. The watcher, server and idle timer share that task and budget; their cooperative operations can then return `Pending` without progressing. On rescheduling, the driver is first again and can repeat this indefinitely. The follower therefore need not advance at Stop or its deadline, despite living outside the driver’s future.
>
>    A plain `yield_now()` loop allows later branches to be polled. A synchronous busy loop prevents them entirely: `select!` provides concurrency, not preemption. Consequently, “advances whatever the driver does” is too strong.
>
>    **Suggested fix:** give supervision guaranteed scheduling progress—for example, prioritize the watcher/server and explicitly bound processing per poll, or introduce an independent scheduling boundary. Preserve answer-delivery grace separately. Document the requirement that driver polls return promptly. Add a regression with a launched command and a continuously ready, cooperative driver loop, checking deadline and Stop completion.
>
> 2. **P209-C2 — Medium: cancelling answer futures permits an unbounded request backlog.**
>
>    References: update-desk/crates/ud-exec/src/run.rs:624, update-desk/crates/ud-exec/src/run.rs:655, update-desk/crates/ud-exec/src/run.rs:685, update-desk/crates/ud-exec/src/run.rs:847, update-desk/crates/ud-exec/src/run.rs:1580.
>
>    **Failure scenario:** while the desk follows one slow command, the driver repeatedly polls a new tool call once, drops its answer future, and yields. Each poll synchronously enqueues another owned request. Dropping the future releases the mutable borrow, so `&mut RunTools` does not bound outstanding requests. The queue retains command strings, effect sets and reply senders without a capacity or byte limit. It can exhaust memory while a command still needs supervision.
>
>    Queued calls **are refused after the step ends**, but draining them still takes work and accumulates refusal entries in `self.calls`. That does not prevent the earlier allocation failure.
>
>    **Suggested fix:** use bounded admission with synchronous `try_send` or equivalent desk-owned capacity, and bound request payloads before enqueueing. Cancellation must not release capacity for an outstanding desk-owned call. Refuse overload explicitly and prevent unbounded refusal-record accumulation. Test a cancellation burst during a slow command and verify bounded buffering, eventual supervision, and refusal of queued work after closure.
>
> Non-blocking notes:
>
> - **Handoff and shutdown ordering are sound under progressing polls.** The send has no suspension point. Once sent, dropping the answer future does not remove the request. Dropping the handle closes the channel while preserving buffered requests for draining. A request sent immediately before driver return is drained under the closed-step gate. Active work finishes before the unconditional sweep, and the sweep precedes either verification or propagation of the driver error. References: update-desk/crates/ud-exec/src/run.rs:685, update-desk/crates/ud-exec/src/run.rs:808, update-desk/crates/ud-exec/src/run.rs:1615, update-desk/crates/ud-exec/src/run.rs:1622, update-desk/crates/ud-exec/src/run.rs:1634. If the store itself remains unavailable, successful quarantine cannot be guaranteed; execution correctly returns an error instead of continuing.
>
> - **The two-check idle rule protects command completion, but is not a universal answer-receipt guarantee.** After the first idle check, the driver can enqueue a late call on the poll containing the second check. The server can refuse it and clear `busy`, then idle can complete before the driver consumes that refusal. No command escapes supervision, because the step is closed and draining remains mandatory. Narrow the wording or track answer generations if delivery before driver cancellation is required. References: update-desk/crates/ud-exec/src/run.rs:561, update-desk/crates/ud-exec/src/run.rs:869, update-desk/crates/ud-exec/src/run.rs:1607.
>
> - **The designer’s choices are otherwise reasonable.** A borrowed, desk-owned future can provide cancellation isolation with adequate scheduling. Waiting for an already-running command avoids unnecessarily interrupting an upgrade. Ending the step on a store failure is appropriate; retaining that failure prevents a driver from swallowing it. `open_until()` being always `Some` fits the handle’s lifetime. More precisely, `covered()` reflects the last answer **received by the handle**, not necessarily the last answer produced by the desk; cancellation can leave it stale. Authoritative coverage remains desk-owned. References: update-desk/crates/ud-exec/src/run.rs:631, update-desk/crates/ud-exec/src/run.rs:690, update-desk/crates/ud-exec/src/run.rs:860, update-desk/crates/ud-exec/src/run.rs:1643.
>
> - **Tests cover the original abandonment cases well by inspection:** report, error, and retained-but-unpolled calls, for both account and root commands. They do not cover the two findings, immediate abandonment before desk receipt, or injected store failure. Reported test totals remain author-reported evidence.
>
> - **Earlier fixes and documentation:** I found no additional regression to P205-C1, C2, C3, C5 or C6. The corrected command-bound and verification-cadence wording matches the implementation. DESIGN/PLAN agree with the intended architecture but overstate scheduling and answer-delivery guarantees as noted above. No private operational material was identified in the additions. Accepted decisions and the separately reviewed P206 fixes were not reopened.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5, through a helper session)

Both findings and the review's notes are accepted and addressed. DESIGN
14.5 *As built (Part B)* gains bullets on:
- scheduling and the driver rule;
- why there is no separate driver task;
- bounded admission;
- payload and record bounds;
- `covered()`.

The idle wording is narrowed. PLAN Task 28 has a *Review P209* entry.

| Finding | Response | Where |
|---|---|---|
| P209-C1 driver-first polling can still starve command supervision | The `select!` polls the watcher, then the desk's answering, then the idle check, and the driver last, and the idle future is pinned once per step. Tokio gives each poll of the task a fresh cooperative budget, and the driver is polled at most once per task poll and always last. So the desk's branches start every poll with a full budget, and a driver that spends its budget delays supervision by at most one poll. A driver whose poll never returns, from a synchronous busy loop or a blocking call, cannot be survived. The `UpdateDriver` docs and DESIGN now state that a driver's futures must return promptly from each poll; the Part C driver will honour it. The desk counts the answers it hands over, and idle finishes only after two quiet checks a poll apart, with no answer handed over between them and the driver polled since the last answer. This gives a waiting driver a poll in which to take its answer, not a guarantee that it does. | `ud-exec/src/run.rs`, `ud-exec/src/driver.rs`, tests |
| P209-C2 cancelling answer futures permits an unbounded request backlog | `RunTools` uses a bounded channel of one with `try_send`. The desk holds at most two calls, the one it is answering and one waiting; any further call is refused at once (`queue_full`) and only counted. A queue slot frees only when the desk takes the call, never when the driver drops its future. Before handing a call over, the handle refuses and counts a call over the ledger's and wrapper's own limits: id length, command size, effect count and message size. Every call that starts a command is recorded. Of the rest, the first 32 are kept and the others counted, and the step's end record carries those counts. | `ud-exec/src/run.rs`, tests |
| Notes (idle is not an answer-receipt guarantee; `covered()` can be stale; abandonment before receipt) | The idle wording is narrowed; `covered()`'s docs say it can be stale after a dropped call; a test covers a call dropped before the desk takes it. | `docs/DESIGN.md`, `ud-exec/src/run.rs`, tests |
| Other notes (handoff and shutdown ordering sound; designer's calls reasonable; earlier fixes intact) | No change. | — |

### Notes

- **Designer's calls:**
  - A queue of one and 32 kept records.
  - No separate task for the driver. It would need `'static` ownership, while the run borrows the driver and reuses it for fix attempts and later items. A step the desk ends would also have to abort that task. On a current-thread runtime a second task would still share the thread, so the prompt-return rule would remain.
  - No store-failure test, because the store's test faults do not reach the run record or the ledger's writes.
- **Behaviour changes:**
  - An oversized host command is now refused at the handle rather than returned invalid by the desk.
  - The calls given to fix attempts are the bounded list.
  - A driver reporting just as the window passes records the window as how the step ended.
- **Tests:** four tests were added:
  - a driver that loops forever on ready Tokio messages with its command launched, still ended at the deadline and on Stop, for an account command and a root verb. With the driver-first order restored, this test hangs until its timeout.
  - a burst of 500 calls, each polled once and dropped, during a slow command, with exactly one queued and the rest refused, and nothing reaching the ledger or the host;
  - a call dropped before the desk takes it;
  - oversized and repeated calls counted, not kept.

### Verification

The helper ran fmt, clippy and the privacy scan; all were clean. Opus 5.5 reran on the build host:
- fmt clean;
- `cargo test --locked --workspace --no-fail-fast`: 2082 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 310 root-ns tests passed.

A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
