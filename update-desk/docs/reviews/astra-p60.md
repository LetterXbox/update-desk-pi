# GPT-6 Astra review P60: Task 19 acceptance

- **Review:** GPT-6 Astra, round P60 (2026-10-28), of the P59 fixes to
  Task 19 (`git diff a00ced9..ab81d8d`), in its own worktree.
- **Verdict:** accepted. One non-blocking Low finding (C1).
- **Responses:** Opus 5.5, in the commit that adds this file. C1 was
  fixed without another round.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths and line breaks
are written as backslashes.

---

## Part 1 — Review text (P60)

> **ACCEPTED** — P59-C1 and P59-C2 are resolved. I found no blocking production defect in `a00ced9..ab81d8d`. One non-blocking test finding remains.
>
> **P60-C1 — Low — The new Stop tests retain timing-dependent coverage.**\
> [assistant.rs:1334](update-desk/crates/ud-web/tests/assistant.rs:1334) and [session.rs:788](update-desk/crates/ud-assistant/tests/session.rs:788)
>
> The web gate guarantees that Stop is delayed past its claim, but does not hold either fake run active. If run 1 finishes before Stop claims it, Stop takes the Idle branch and never reaches the gate. If run 2 finishes before the released Stop executes, the test can pass without exercising the wrong-active-run case. Likewise, a scheduling delay longer than the fake’s 1.5-second stdin stall can let the prompt-write test pass through a different branch; `Sending` alone does not prove the write remains blocked.
>
> **Suggested fix:** use explicit fake release/acknowledgement barriers to hold settlement and stdin consumption until the intended Stop has been processed. Bound gate waits so a missed gate fails promptly.
>
> Judgement on points 1–5:
>
> 1. **Targeted Stop and waiter completion:** Correct in the inspected paths.
>    - During its own prompt write, Stop sets `stop`; successful writing proceeds to abort/settlement, while write failure or End stops the session.
>    - During `Sending`, matching uses `Sending.run`; buffered early settlement is handled by `settle_after_abort`.
>    - During `uncertain()`, shutdown is already decided independently of Stop. Ignoring the target there adds no abort of another run.
>    - During abort writing and `settle_after_abort`, additional Stops join the waiters without initiating another abort. They are released after settlement or shutdown.
>    - Between settlement emission and Idle publication, queued commands cannot interleave with those synchronous state updates. A later stale Stop is checked against the next active run.
>
>    I found no newly stranded waiter. A mismatched Stop received during an existing abort/uncertainty wait may wait for that operation; it is not necessarily answered immediately.
>
> 2. **SQLite identity:** Sound for the application’s supported write paths. `prune_transcript` is the only conversation deletion found; it preserves the maximum ID. `end_open_conversations` updates rows through `end_conversation`, without deleting them. An initially empty table is harmless, and pruning cannot empty a populated table. SQLite serializes writers, so concurrent insert/prune operations preserve the maximum. Foreign keys are enabled: deleting a conversation cascades to its transcript, and a late append to a deleted ID fails rather than reaching another conversation.
>
>    The “never reused” claim assumes these application paths and no exhaustion of SQLite’s signed 64-bit rowid space; SQLite’s maximum-rowid fallback makes it technically non-universal. That is not a practical blocker here.
>
> 3. **Panel phase:** Consistent. Stop claims `Stopping` under the panel lock; the matching `Settled` or `NotStarted` event restores Idle, and session shutdown removes the live session. If the pump has already admitted another run, the delayed Stop does not rewrite that run’s phase. I found no new permanent `stopping` path.
>
> 4. **Deterministic tests:** The store test is deterministic. The old-session test now forces delayed delivery, checks distinct IDs, and uses `PUMP_DONE` to prove the old pump processed its events before assertions. The Stop tests establish useful ordering but retain the timing limitations in P60-C1. The drop guard correctly removes cancelled gate waiters.
>
> 5. **Acceptance and documentation:** Task 19 can be accepted for this re-review scope. The author’s substantive fix claims match the code, and the P58 correction and DESIGN/PLAN updates accurately describe the fixes. Retaining the newest conversation intentionally exempts that conversation and its transcript from age-based pruning.
>
> **Verification:** Reviewed the scoped diff, P59 response, requirements, supporting session/panel/store code, schema and deletion paths. All **9 panel Node tests passed**; scoped `git diff --check` passed. **Cargo is absent**, so Rust tests, clippy, formatting, mutation results and real-Pi results were not independently verified. Extension tests were not run. No repository changes, network requests, real Pi execution or prohibited-directory reads were made.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P60-C1 | The new Stop tests still depended on timing | `fake_pi` gained release barriers. `FAKE_PI_RELEASE`: run `n` starts only once the file `<prefix>.<n>` exists. `FAKE_PI_STALL_FILE`: with `small_stdin`, stdin is not read until the file exists. The tests now hold each run, or the stdin read, until the intended Stop has been answered. Every gate wait in the web tests is bounded to 10 s. | `late_stop_does_not_abort_the_next_run`: run 1 is held while Stop claims it, then released. Run 2 is held while the Stop reaches the session, and the Stop must be answered within 5 s while run 2 is held (an abort would wait for run 2). `late_stop_for_an_ended_run_stops_nothing`: run 2 is held until the Stop is answered. `stop_for_another_run_during_a_prompt_write_stops_nothing`: stdin stays unread until the Stop is answered. | Resolved |

The run-3 part of `late_stop_for_an_ended_run_stops_nothing` (a Stop for
the active run aborts it) was removed, since `stop_after_submit_aborts_that_run`
covers it. The three targeted-Stop mutations were rerun against the
revised tests, and each is detected by its test.

On point 1's remark: a Stop for another run that arrives while an abort or
an uncertain prompt is being waited on is answered when that wait ends,
not at once. Those waits are bounded (15 s each).

**Verification.** On the build host: `cargo test --workspace`: 817
passed, 11 ignored; clippy with `-D warnings` clean; `cargo fmt --check` and
`git diff --check` clean. The panel model's 9 Node tests pass. Only test
code and the fake changed, so the real-Pi tests were not rerun.
