# GPT-6 Astra review P42: findings and responses

- **Review:** GPT-6 Astra, round P42 (2026-10-28), of the P41 fixes to
  Task 15, range `a494378..2cf630f`, in its own worktree.
- **Verdict:** changes required: 4 Important (C1–C4), 1 Minor (C5).
  P41-C2 and C4 resolved; C1, C3 and C5 partially (the remainders are
  P42-C1, C2 and C3).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged.

---

## Part 1 — Review text (P42)

> P42: changes required — Critical: 0 / Important: 4 / Minor: 1.
>
> Reviewed `a494378..2cf630f`. **Task 15 is not acceptable yet.**
>
> **P41 dispositions**
>
> - **C1 — Partially resolved.** The original blocked-abort probe passes, but admission still races with the transition to Idle; see P42-C1.
> - **C2 — Resolved.** Invalid bytes followed by a split Unicode key redact correctly. Restoring whole-buffer lossy decoding fails the regression test.
> - **C3 — Starvation resolved; deadline handling incomplete.** The four-cancellation limit works. Expired queued commands can still execute; see P42-C2.
> - **C4 — Resolved.** Both previously ineffective regression checks now detect their mutations. The default-cap, decoding, fairness and stderr-drain mutations were also detected.
> - **C5 — Partially resolved.** The shutdown ladder signals before reaping, but other signaling paths retain stale IDs; see P42-C3.
>
> **Findings**
>
> 1. **P42-C1 — Important — `update-desk/crates/ud-assistant/src/session.rs:245`, `:313`, `:452`**
>
>    **Send can still enter between the final drain and publication of Idle.** `refuse_queued()` returning empty does not prevent another thread from enqueueing a message before `set(Idle)`. That message is subsequently accepted.
>
>    **Evidence:** using the public watch receiver to hold the state read lock widened this interval without modifying application code. While the state remained Running and Stop remained unfinished, the probe enqueued Send. It returned **`Ok(2)`**, not Busy. Reproduced in all three repeat runs.
>
>    **Suggested fix:** make admission and the lifecycle transition share a synchronization boundary or admission generation. Judge eligibility at submission; another queue drain cannot close this race.
>
> 2. **P42-C2 — Important — `update-desk/crates/ud-assistant/src/rpc.rs:320`, `:576`**
>
>    **The caller’s write deadline does not expire the queued record.** Timeout removes response correlation, but the writer still owns and later writes the record with a fresh per-record deadline.
>
>    **Evidence:** four progressing cancellations delayed Abort. `send(Abort)` returned `WriteTimeout` after approximately **300 ms**, but the child received Abort at approximately **801 ms**. All three repeat runs reproduced this. The same mechanism applies to Prompt.
>
>    **Suggested fix:** carry an absolute deadline and cancellation state in `Write`; discard expired records before starting them and use the remaining deadline during writing. If a record was partially written, terminate the stream safely and preserve execution uncertainty.
>
> 3. **P42-C3 — Important — `update-desk/crates/ud-assistant/src/rpc.rs:256`, `:408`, `:510`**
>
>    **Retiring `group_done` does not retire every signaling capability.**
>
>    The stdout reader retains its own PID and can signal after shutdown reaps the leader. A separate problem affects `Exit::Unknown`: Tokio’s enabled `kill_on_drop` can still signal the direct PID after `child.wait()` returns `ECHILD`.
>
>    **Evidence:**
>    - A child exited with malformed stdout buffered. Syscall tracing showed: `waitid(WNOWAIT)` → group SIGKILL → successful reap → **another group SIGKILL**, returning `ESRCH`.
>    - After deliberately reaping the owned test child externally, tracing showed `waitid = ECHILD`, `wait4 = ECHILD`, then **`kill(pid, SIGKILL)` on Drop**.
>
>    These establish signaling after ownership retirement; PID reuse itself was not forced.
>
>    **Suggested fix:** synchronize all signaling paths with ownership retirement, including in-flight stdout error handling. Join or otherwise quiesce signal-capable tasks before reaping, and eliminate the automatic direct-PID kill after ownership becomes unknown. An unchecked atomic flag alone would leave a check/use race.
>
> 4. **P42-C4 — Important — `update-desk/crates/ud-assistant/src/session.rs:468`, `:475`**
>
>    **The biased settlement select can starve its deadline.** Commands and inbound events precede the timer. Continuously ready events therefore prevent Stop from reaching its timeout; while Sending, they also precede the prompt response.
>
>    **Evidence:** a child emitted events continuously without settlement. A **100 ms** Stop timeout took approximately **1.18 seconds**, following the end of the one-second event stream. All three repeat runs reproduced it.
>
>    **Suggested fix:** check the absolute deadline before consuming another batch, or prioritize expiration and bound higher-priority work. Preserve submission-time admission independently of select ordering.
>
> 5. **P42-C5 — Minor — `update-desk/crates/ud-assistant/src/rpc.rs:410`**
>
>    **The bounded stderr wait detaches the reader on timeout.** Passing the owned `JoinHandle` to `timeout` drops the handle on expiration; it does not cancel the task. Because `stderr_task` was taken, Drop cannot abort it afterward.
>
>    **Evidence:** a self-exiting descendant outside the original process group retained stderr. Shutdown returned an empty log; the same log later became `"late-tail"`. All three repeat runs reproduced this, contradicting the documented final-snapshot guarantee.
>
>    **Suggested fix:** retain the handle, abort and join it after timeout, and represent an incomplete drain explicitly.
>
> **Design objections and satisfactory results**
>
> P41-C5’s ownership-safety objection remains through P42-C3. I have no additional architectural objection to the 64-cancellation flood limit or four-record fairness policy.
>
> Inspection of locked Tokio **1.54.1**, covering both signal and pidfd reapers, found no autonomous reaping of this still-owned, unpolled child. The orphan queue handles dropped children. A probe generating unrelated child exits confirmed that the leader remained waitable until explicit shutdown.
>
> The 10 ms polling interval implies roughly 100 `waitid` calls per second during shutdown waits, rather than a busy loop. CPU cost was not benchmarked. The genuine `ECHILD` path was exercised; other `waitid` errors were not injected.
>
> End during Stop, Stop during uncertainty, and concurrent Stop/End/Send during an abort-write failure released their waiters. P42-C4 prevents claiming bounded release under continuous events. UTF-8 redaction, cap accounting, framing, buffered settlement and ordinary descendant cleanup passed their probes.
>
> **Verification**
>
> - Build host: `cargo test --offline --locked -j 8 --workspace --no-fail-fast` — **668 project tests passed, 5 ignored**, plus **12/12 P40 probes** and **8/8 P41 probes**.
> - New P42 suite — **4 passed, 4 failed**; the passing observation probe additionally exposed P42-C3 through syscall tracing. Each assertion-based failure reproduced **3/3** additional runs.
> - RPC/session/JSONL repetition — **432 passes**, 12 batches with four concurrent workers; no failures.
> - Five targeted mutations — **all detected**. Restored-source unit/RPC/session/JSONL verification — **39 passed**.
> - Local formatting and `git diff --check` — passed.
> - Real-Pi executable rebuilt on the build host using `cargo test --offline --locked -j 8 --no-run -p ud-assistant --test real_pi`. Run locally **only inside `unshare -rn`**, with loopback enabled, synthetic credentials, isolated profiles and `--ignored --test-threads 1` — **3/3 passed**.
>
> Repeated passes do not establish stability under arbitrary scheduler load; several existing tests still depend on sleeps and elapsed-time thresholds. I did not force PID reuse, verify every OS/error path, or measure sustained CPU/RSS behavior. No owner Pi profile was read or used.
>
> **Final integrity:** branch `t3/review-task-15-rpc-session`; HEAD `2cf630fc4894d11b96b1d6a2a0a459f2ad802c32`; working tree clean. No commits, pushes or tracked-file changes. The task’s build-host directory and copied executable were removed. Probes and evidence remain in the permitted local scratch directory.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P42-C1 | Send can enter between the drain and Idle | Admission is now decided in `Session::send`, at submission, against a state shared with the session's task under one lock: a message is admitted (and the state reserved as Sending) only if that state is Idle. The task makes it Idle last, after publishing the state, so a message sent before a run or Stop has fully ended is refused however the task is scheduled. The P41 queue drain (`refuse_queued`) is removed: it could not close the race, and refusing an already-admitted message would have left the state reserved. | `admission_decided_at_submission` (your technique: another thread holds the state's watch lock while the run settles, stalling the task as it publishes Idle; messages sent meanwhile are refused at once; only `first` and `fourth` are ever written). | Resolved |
| P42-C2 | The caller's deadline does not expire the queued record | Each record carries one absolute deadline for queueing and writing. The writer drops a record whose deadline has passed without writing it, and writes the rest within the time left. A write cut off mid-record closes stdin, so the child stops rather than reading half a line. `WriteTimeout` therefore means *not written*. | `expired_write_is_dropped` (unit: an `abort` whose 100 ms deadline passes behind a cancellation waiting for the pipe is never written, though the pipe has room by then). | Resolved |
| P42-C3 | Retiring `group_done` does not retire every signal path | All signalling goes through `Group`, an `Arc<Mutex<Option<pid>>>`. `signal` takes the lock and signals only while not retired; `retire` takes the same lock. Shutdown retires before reaping, so the stdout reader, `kill` and `Drop` all check under the lock and cannot signal a stale ID (no check/use race). `kill_on_drop` is removed, and `Drop` signals the group through `Group`, which is a no-op once retired or after `Exit::Unknown`. | `retired_group_signals_nothing` (unit), `stdin_close_then_term_then_kill` (after shutdown, `kill()` reports that nothing was signalled), `process_group_ends_with_shutdown_and_drop`. | Resolved |
| P42-C4 | The biased select starves the deadline | Deadlines come before commands and events in every wait (the prompt's response first, then its deadline). Each wait loop also checks its deadline before taking another event, so a backlog cannot hold it off whatever the select order. Stop's wait has its own `stop_timeout` in `RpcOptions` (15 s by default, as before), which a test can shorten without touching the prompt timeout. | `stop_deadline_holds_with_events_waiting` (300,000 events build up while `abort` waits for stdin; with a 20 ms Stop deadline the session stops partway through them); `prompt_deadline_holds_under_event_stream`. | Resolved |
| P42-C5 | The bounded stderr wait detaches the reader | Shutdown keeps the handle. On timeout it aborts and joins the reader, so nothing is appended afterwards. `StderrLog.complete` says whether stderr was read to its end. | `stderr_reader_stopped_when_held_open` (a shell outside the group holds stderr and writes `late-tail` after 1 s: the log is marked incomplete and never changes), `stderr_complete_after_shutdown`. | Resolved |

**Mutation checks.** All five detected:
- Leaving admission to the session's task: `admission_decided_at_submission`.
- Writing expired records: `expired_write_is_dropped`.
- Not retiring the ID: `stdin_close_then_term_then_kill`.
- Events before the Stop deadline, with the per-event check removed: `stop_deadline_holds_with_events_waiting`.
- Leaving the stderr reader running: `stderr_reader_stopped_when_held_open`.

Three needed reworked tests first:
- The admission test's first version waited with tokio's timer, which stalls while a worker is blocked, so it hung under the mutation. It now waits on the thread.
- The expired-write test's 64-byte pipe was still full when the record's turn came. It now uses 100 bytes.
- The first deadline test used a live event stream that the session drained faster than it arrived. It now uses a backlog.

**Verification.** On the build host: `cargo test --workspace`: 675 passed,
5 ignored (the `ud-assistant` suite twice, 53 passed each time); clippy
with `-D warnings` clean; `cargo fmt --check` and `git diff --check`
clean. The real-Pi tests, rebuilt and run here in a loopback-only
namespace with a synthetic key: 3 passed.
