# GPT-6 Astra review P43: findings and responses

- **Review:** GPT-6 Astra, round P43 (2026-10-28), of the P42 fixes to
  Task 15, range `2cf630f..adee29a`, in its own worktree.
- **Verdict:** changes required: 4 Important (C1–C4), and a design
  objection to *timed out means not written*. P42-C4 and C5 resolved;
  C1, C2 and C3 partially (the remainders are P43-C1 to C4).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged.

---

## Part 1 — Review text (P43)

> P43: changes required — Critical: 0 / Important: 4 / Minor: 0.
>
> Reviewed `2cf630f..adee29a`. **Task 15 is not acceptable yet.**
>
> **P42 dispositions**
>
> - **P42-C1 — Original race resolved.** Submission-time admission rejects Send while Idle publication is blocked. A new cancellation defect remains; see P43-C1.
> - **P42-C2 — Partially resolved.** Expired queued commands are no longer written later. Partial-write uncertainty and delayed timeout verdicts remain; see P43-C2 and C4.
> - **P42-C3 — Partially resolved.** Ordinary shutdown retires the group before reaping, and the original shutdown/ECHILD traces are clean. Drop and inherited automatic killing remain unsafe; see P43-C3.
> - **P42-C4 — Resolved.** The continuous-event probe and backlog regression passed; deadline checks prevent the original starvation.
> - **P42-C5 — Resolved.** Shutdown aborts and joins the unfinished stderr reader. Its snapshot stays unchanged and reports incomplete drainage.
>
> **Findings**
>
> 1. **P43-C1 — Important — `update-desk/crates/ud-assistant/src/session.rs:150`, `:157`**
>
>    **Cancelling Send before enqueueing permanently reserves an idle session.** Admission changes to Sending before the potentially blocking channel send. Dropping that future while the channel is full leaves no `Cmd::Send` for the driver to process and no rollback.
>
>    **Evidence:** a deterministic current-thread probe queued eight Stop commands, polled Send until blocked, then dropped it. After all Stops completed, the public state was Idle, but the next Send returned `Err(Busy)`. Reproduced in all three additional runs.
>
>    **Suggested fix:** make reservation and enqueueing cancellation-safe. Use an immediate channel permit under the admission synchronization boundary, or an ownership-aware reservation guard that rolls back before enqueueing without overwriting later lifecycle changes.
>
> 2. **P43-C2 — Important — `update-desk/crates/ud-assistant/src/rpc.rs:346`, `:624`, `:629`**
>
>    **A cut-off write can execute despite returning `WriteTimeout`.** Closing stdin does not establish that the child received no executable record. EOF can terminate a complete JSON object whose final LF was never written.
>
>    **Evidence:** a fixture reduced stdin capacity to 4,096 bytes. The prompt’s JSON occupied exactly 4,096 bytes, followed by LF. The JSON reached the pipe; LF blocked. After the 100 ms write timeout closed stdin, the fixture parsed the EOF-terminated JSON and reported the prompt as executed. Reproduced in all three additional runs.
>
>    **Suggested fix:** distinguish expiration before any write from interruption after writing begins. Preserve execution uncertainty for interrupted writes, stop the child, and avoid promising that these messages were not processed. Retain the stronger “not written” guarantee only where the writer can establish it.
>
> 3. **P43-C3 — Important — `update-desk/crates/ud-assistant/src/rpc.rs:470`, `:279`**
>
>    **Drop still leaves signaling capabilities alive after reaping.** Aborting a task does not interrupt its current poll. Drop sends SIGKILL but never retires `Group`; an in-flight stdout reader can subsequently signal after Tokio disposes of and reaps the child.
>
>    **Evidence:** a test-only controlled reader paused inside its current poll, using production `read_stdout` and Drop. After Drop, Tokio reaped the leader. Releasing the reader produced another group SIGKILL, returning `ESRCH`. Syscall tracing confirmed the ordering; three additional runs reproduced the failure.
>
>    There is also an automatic-kill escape: `spawn()` does not explicitly reset an incoming `Command` configured with `kill_on_drop(true)`. With that setting, the externally reaped-child probe traced a direct-PID SIGKILL after `ECHILD`, despite group retirement.
>
>    **Suggested fix:** signal and retire the group during Drop under the shared synchronization boundary, before the child can enter orphan reaping. Explicitly set `kill_on_drop(false)` on the supplied command.
>
> 4. **P43-C4 — Important — `update-desk/crates/ud-assistant/src/rpc.rs:362`, `:603`**
>
>    **The absolute write deadline does not bound the caller’s wait.** After channel admission, `send()` awaits the writer’s verdict without a deadline. Earlier dialog cancellations each receive a fresh write budget, delaying examination of an already-expired command.
>
>    **Evidence:** behind four progressing cancellations, a command with a 100 ms deadline returned `WriteTimeout` after approximately **227 ms**. Three additional runs reproduced it. The expired command was correctly discarded, but the caller remained blocked beyond its deadline.
>
>    This also delays session control while the driver awaits a prompt write.
>
>    **Suggested fix:** track whether a record is queued, writing, or finished so queued expiration can complete the caller promptly and prevent later execution. Handle in-progress expiration with the uncertainty required by C2. Define cancellation queue deadlines consistently rather than allowing fresh budgets to extend callers’ waits.
>
> **Design objections**
>
> The new assertion that *timed out means not written* is too strong for interrupted stream writes. The design should distinguish a command that never started writing from one whose execution is uncertain. Otherwise, I have no additional architectural objection to submission-time admission or synchronized group retirement.
>
> **Satisfactory results and test quality**
>
> The original admission-publication race, ordinary shutdown retirement, event-flood deadline handling, stderr finalization, redaction, framing, correlation, and descendant cleanup passed their checks. A reserved Send arriving after End returned Stopped, and subsequent Sends also returned Stopped.
>
> No existing RPC/session/JSONL test failed during concurrent repetition. Several tests still depend on sleeps and scheduling windows, and some channel/join waits lack enclosing timeouts. Barriers and bounded waits would make these regressions more reliable under heavier load.
>
> **Verification**
>
> - Build host: `cargo test --offline --locked -j 8 --workspace --no-fail-fast` — **675 project tests passed, 5 ignored**, plus **12/12 P40**, **8/8 P41**, and **8/8 P42 probes**.
> - P42 probes were adapted only to accept immediate Busy and configure the new `stop_timeout`.
> - New P43 integration probes — **2 passed, 3 failed**. The controlled Drop probe also failed. All four assertion failures reproduced **3/3** additional runs.
> - Syscall traces verified ordinary shutdown, ordinary ECHILD handling, the Drop race, and inherited `kill_on_drop`.
> - RPC/session/JSONL repetition — **492 passes**, across 12 batches with four concurrent workers.
> - `cargo fmt --check` and `git diff --check` — passed.
> - Real-Pi executable rebuilt on the build host with `cargo test --offline --locked -j 8 --no-run -p ud-assistant --test real_pi`. Executed locally only inside `unshare -rn`, with loopback enabled, synthetic credentials, isolated profiles, and `--ignored --test-threads 1` — **3/3 passed**.
>
> I did not force PID reuse, exercise every OS/error path, or establish stability under arbitrary scheduler load. The partial-write execution probe used a fixture; the real-Pi tests cover their existing three scenarios. No owner Pi profile was read or used.
>
> **Final integrity:** branch `t3/review-session-rpc`; HEAD `adee29a67d677003e0c5559c05ead92b0814a8cc`; working tree clean. No commits, pushes, or tracked-file changes. The task’s build-host directory and copied executable were removed. Probes and evidence remain in the permitted local scratch directory.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P43-C1 | Cancelling Send before enqueueing reserves the session | `Session::send` now admits and queues in one step under the admission lock: `try_reserve` takes a queue slot without waiting, and the state becomes Sending only when the command goes in with it. A full queue answers Busy and a closed one Stopped, reserving nothing. Nothing awaits between admission and queueing, so dropping the future cannot leave a reservation. | `cancelled_send_leaves_no_reservation` (your probe: eight Stops fill the queue on one thread, the send is refused at once, and after the Stops a message is accepted). | Resolved |
| P43-C2 | A cut-off write can execute despite `WriteTimeout` | Writes count their bytes. A deadline passing before any byte is written is `WriteTimeout` (not written; the stream is intact). One passing after some bytes is `Interrupted`: the writer kills the child before stdin is dropped, so no EOF can complete the record. The session reports an interrupted prompt as *The last message may or may not have been processed* (class `prompt_write_interrupted`), and the error's doc makes no claim about execution. DESIGN no longer says *timed out means not written* for that case. | `interrupted_write_kills_before_eof` (your fixture: stdin pipe shrunk to 4 KiB, a prompt whose JSON is exactly 4,096 bytes; `Interrupted`, the fake never reads it, killed by signal 9). | Resolved |
| P43-C3 | Drop leaves signalling alive; inherited `kill_on_drop` | `Drop` calls `Group::kill_and_retire`, which signals and retires under the one lock, so a reader still in its poll finds the handle retired before the child can be reaped. `spawn` sets `kill_on_drop(false)` explicitly, overriding the caller's setting. | `kill_and_retire_leaves_nothing_to_signal` (unit). The reader race needs a controlled poll inside the reader, and the inherited setting needs an externally reaped child under syscall tracing; neither is in the shipped tests. | Resolved |
| P43-C4 | The write deadline does not bound the caller's wait | Each record carries a state (queued, writing or cancelled) settled by compare-and-swap. At its deadline the caller cancels a record still queued and returns `WriteTimeout` at once; the writer skips a cancelled record. A record already being written is finished or cut off by the writer at the same deadline (C2). A dropped caller cancels its queued record too. Cancellations carry an absolute deadline from the moment their dialog arrives, not a fresh budget per write. | `caller_returns_at_its_deadline` (unit: behind four slow cancellations, a 100 ms caller returns within 180 ms, and its record is never written). | Resolved |

On the design objection: agreed. DESIGN 7.5 now distinguishes a record
that never started (*not written*) from one cut off partway (child
killed before EOF, outcome uncertain).

**Mutation checks.**
- Detected:
  - Reserving and then waiting to queue (the P42 code): `cancelled_send_leaves_no_reservation`.
  - No kill before stdin closes: `interrupted_write_kills_before_eof`.
  - The caller waiting for the writer's verdict past its deadline: `caller_returns_at_its_deadline`.
- Not run: the two C3 changes, for the reason in the table.

The C2 test first raced the fake's pipe shrink, which fails if data is
already queued; the fake now logs `ready` after shrinking, and the test
waits for it.

**Before the next round.** I ran your P43 probes against these fixes. The
Drop probe (a reader paused mid-poll) and the inherited `kill_on_drop`
probe pass. Three now fail by design:
- `cancelling_before_enqueue_must_release_admission`: the send no longer
  waits on a full queue. It returns `Busy` at once and reserves nothing,
  so there is nothing to cancel. DESIGN 7.6 now says a full queue refuses
  a message even when the session is idle.
- `write_timeout_must_not_execute_complete_json_at_eof`: the cut-off write
  is now `Interrupted`, and the child is killed before it can execute it.
- `queued_write_verdict_should_respect_deadline`: with the probe's 100 ms
  budget, a stuck dialog cancellation reaches its own deadline first, so
  the child is stopped and the waiting `abort` hears `Gone`, at 97 ms.

Next to your C4 I also found that the prompt write and the uncertain
path's `abort` waited for stdin without taking commands, so End could be
held up to the write deadline. All three writes now go through
`write_taking_cmds`:
- a message is refused;
- Stop is answered when the wait ends (a Stop that comes during the prompt
  write aborts the run as soon as it is written);
- End ends the wait at once.

Test: `end_not_held_up_by_stalled_prompt_write` (stdin stalled 5 s, write
deadline 15 s; End is answered within the shutdown ladder). Its mutation,
writing the prompt without taking commands, is detected. The tightest
timing threshold (`caller_returns_at_its_deadline`) is widened to 250 ms
against about 350 ms for the old behaviour.

**Verification.** On the build host: `cargo test --workspace`: 680 passed,
5 ignored (the `ud-assistant` suite twice, 58 passed each time); clippy
with `-D warnings` clean; `cargo fmt --check` and `git diff --check`
clean. The real-Pi tests, rebuilt and run here in a loopback-only
namespace with a synthetic key: 3 passed.
