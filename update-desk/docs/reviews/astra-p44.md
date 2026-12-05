# GPT-6 Astra review P44: findings and responses

- **Review:** GPT-6 Astra, round P44 (2026-10-28), of the P43 fixes to
  Task 15, range `adee29a..369e997`, in its own worktree.
- **Verdict:** changes required: 1 Important (C1, pre-existing), 1 Minor
  (C2, introduced by the P43 fix). P43-C1 to C4 and the design objection
  resolved; the three by-design probe changes accepted.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links to the
reviewer's scratch are reduced to their text.

---

## Part 1 — Review text (P44)

> P44: changes required — Critical: 0 / Important: 1 / Minor: 1.
>
> Reviewed `adee29a..369e997`. **The four P43 findings are resolved, but Task 15 remains blocked by P44-C1.**
>
> **P43 dispositions**
>
> | Item | Disposition and evidence |
> |---|---|
> | P43-C1 | **Resolved.** Admission and enqueueing have no intervening await. The adapted full-queue probe receives immediate Busy, then successfully sends after the Stops finish. |
> | P43-C2 | **Resolved.** The cut-off record returns Interrupted, and the child cannot execute it at EOF. The session reports “The last message may or may not have been processed.” |
> | P43-C3 | **Resolved.** The controlled in-flight reader probe passes. Syscall traces show killing before reaping and no subsequent signal. The inherited `kill_on_drop(true)` probe shows no direct-PID kill after `ECHILD`. |
> | P43-C4 | **Resolved.** Queued expiration cancels the record and bounds the caller’s wait. The isolated deadline test passes. The original cancellation-backlog probe returns Gone at approximately 97 ms. |
> | Design objection | **Resolved.** DESIGN distinguishes “not written” from interrupted-write uncertainty. |
>
> All three by-design changes are acceptable: immediate Busy reserves nothing; Interrupted correctly replaces the invalid WriteTimeout guarantee; Gone is appropriate when an earlier cancellation deadline terminates the child before the command’s deadline.
>
> **P44-C1 — Important — pre-existing**
>
> `update-desk/crates/ud-assistant/src/session.rs:441`
>
> **Protocol-error handling still blocks End behind an abort write.** The `Outcome::Protocol` branch directly awaits `client.send(Abort)`, bypassing `write_taking_cmds`.
>
> A child can emit a large dialog request, stall stdin, then answer the prompt with `disposition: "queued"`. The cancellation occupies the writer; the protocol-error abort waits behind it. End remains queued instead of starting shutdown.
>
> Evidence: `end_during_protocol_abort_write_is_prompt` exceeded its **2-second** bound with shutdown intervals of **100 ms + 100 ms**. It failed in all **three additional runs** and with the baseline RPC/session sources. The corresponding Stop and uncertain-abort paths completed End in approximately **112–114 ms**.
>
> Suggested fix: route this abort through `write_taking_cmds`, handle End immediately, and release its waiters through shutdown. Add the blocked protocol-abort case to the regression suite. PLAN’s claim that every write takes commands is currently inaccurate.
>
> **P44-C2 — Minor — introduced by the previous fix**
>
> `update-desk/crates/ud-assistant/src/rpc.rs:417`, with `Ticket::drop` at `:243`
>
> **Cancelling a queued RPC send retains its response-correlation entry.** Ticket cancels the record, so the writer correctly skips it. Dropping the outer `send` future also bypasses the explicit `pending.remove` error path. No response can arrive to remove that entry.
>
> Evidence: eight sends were polled into the queue and dropped before the writer ran. After a subsequent successful RPC proved the writer had progressed, **eight pending entries remained**. This reproduced in all **three additional runs**. The same probe passes against the baseline sources, where those queued records were written and answered.
>
> Suggested fix: guard correlation registration with cancellation-safe cleanup, disarming the guard when ownership passes successfully to the returned response receiver. This is retained bookkeeping until reader closure; it does not permit cancelled records to execute.
>
> **Design and satisfactory results**
>
> No additional architectural objection. The CAS ownership boundary prevents a queued caller cancellation and writer claim from both succeeding. Cancelled records are skipped, cancellation deadlines remain absolute, and interrupted prompt writes preserve uncertainty.
>
> Stop during a stalled prompt write releases multiple waiters for both started and handled responses. End during Stop’s abort and the uncertain path’s abort works. Framing, redaction, fairness, admission, descendant cleanup, and earlier deadline regressions passed.
>
> **Verification**
>
> All compilation ran offline on the build host, under managed jobs and outer timeouts.
>
> - `cargo test --offline --locked -j 8 --workspace --no-fail-fast`: **680 passed, 5 ignored**.
> - P40: **12/12**; P41: **8/8**; adapted P42: **8/8**.
> - Original P43 integration probes: **2 passed, 3 failed** on the documented changed expectations. Adapted probes: **5/5**, also passing three additional runs.
> - Controlled Drop probe and four syscall-trace checks: passed.
> - New P44 probes: **5 passed, 2 failed**, corresponding to C1 and C2.
> - RPC/session/JSONL concurrent repetition: **176 passes**, no failures.
> - `cargo fmt --check` and `git diff --check`: passed.
> - Real-Pi rebuilt with `cargo test --offline --locked -j 8 --no-run -p ud-assistant --test real_pi`; copied back and run only inside `unshare -rn`, with loopback enabled and `--ignored --test-threads 1`: **3/3 passed**. Synthetic credentials and isolated profiles only.
>
> Session probes, cancellation probes, and verification results remain in permitted scratch.
>
> I did not force PID reuse, exhaustively exercise CAS schedules or OS error paths, or test the new fault scenarios against real Pi. The real-Pi run covers its existing three scenarios. No owner Pi profile was read or used.
>
> **Final integrity:** branch `t3/review-p44-session-rpc`; HEAD `369e997c97f50933c209ea436a315b6935f632bf`; working tree clean. No tracked-file changes, commits, or pushes. The task’s build-host directory and copied executable were removed.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P44-C1 | The protocol-error `abort` blocks End behind a write | That `abort` now goes through `write_taking_cmds` like the other three, so End during it ends the wait at once and its waiters are released by shutdown. It was the last direct `client.send` in the session, so PLAN's statement that every write waiting for stdin takes commands now holds. | `end_not_held_up_by_protocol_abort` (the fake asks a 128 KiB dialog, answers `queued`, then reads no stdin for 3 s; End completes within 2 s). | Resolved |
| P44-C2 | A dropped queued send keeps its response entry | The entry is registered under a `Correlation` guard that removes it when dropped, and is disarmed only once the record is written (the response then removes it). So it goes on error and when the caller drops the future while the record is queued. | `dropped_sends_leave_no_pending_responses` (eight `get_state` sends dropped behind a blocked 16 KiB prompt; afterwards none is pending and only `prompt` and `get_session_stats` reached the fake), using the new `RpcClient::pending_responses()`. | Resolved |

**Mutation checks.** Both detected: the direct `abort` write
(`end_not_held_up_by_protocol_abort`); the entry not guarded
(`dropped_sends_leave_no_pending_responses`).

**Your probes, against these fixes:** the P44 session probes (5) and
CAS/correlation probes (2), the adapted P43 probes (5) and the Drop probe
all pass.

**Verification.** On the build host: `cargo test --workspace`: 682 passed,
5 ignored (the `ud-assistant` suite twice, 60 passed each time); clippy
with `-D warnings` clean; `cargo fmt --check` and `git diff --check`
clean. The real-Pi tests, rebuilt and run here in a loopback-only
namespace with a synthetic key: 3 passed.
