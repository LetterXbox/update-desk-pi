# GPT-6 Astra review P40: findings and responses

- **Review:** GPT-6 Astra, round P40 (2026-10-28), of PLAN Task 15 (JSONL
  framing, RPC client and session), range `0634fb3..67fdd0b`, in its own
  worktree.
- **Verdict:** changes required: 5 Important (C1–C5), 3 Minor (C6–C8).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged.

---

## Part 1 — Review text (P40)

> P40: changes required — Critical: 0 / Important: 5 / Minor: 3.
>
> Reviewed `0634fb3..67fdd0b`. Task 15 is not acceptable yet.
>
> 1. **P40-C1 — Important — `update-desk/crates/ud-assistant/src/rpc.rs:473`**  
>    **Stderr truncation exposes saved-key prefixes.** Raw bytes are capped before redaction. If a key crosses that boundary, `stream.finish()` receives an incomplete key and emits it unchanged. Reproduced with the default 256 KiB cap: the diagnostic contained all but the final byte of the synthetic key; `dropped` was 1.  
>    **Fix:** preserve redaction context across the capture boundary, then bound retained redacted output. Add a key-straddling-cap regression test.
>
> 2. **P40-C2 — Important — `update-desk/crates/ud-assistant/src/rpc.rs:412`**  
>    **The stdout reader blocks on the writer.** Dialog cancellation awaits admission into the bounded writer channel. When stdin stalls and that channel fills, stdout reading stops until writing progresses or its deadline expires. This violates continuous reading and can delay responses into false timeouts.  
>    **Evidence:** a fixture emitting 40 dialogs with large IDs stalled the reader before a following marker event.  
>    **Fix:** make cancellation dispatch nonblocking for the reader, with an explicit bounded overflow policy. Test simultaneous stdin and stdout backpressure.
>
> 3. **P40-C3 — Important — `update-desk/crates/ud-assistant/src/session.rs:388`**  
>    **Stop while Sending bypasses disposition validation.** `abort_and_wait()` treats every response other than successful `started` as `NotStarted`, returning the session to Idle. A successful `queued` or unknown disposition therefore escapes the mandatory protocol-error shutdown.  
>    **Evidence:** delaying the prompt response until Stop, then returning `queued`, produced `Idle`, not `Stopped`.  
>    **Fix:** share disposition validation between normal response handling and Stop handling; queued/unknown dispositions must stop the session.
>
> 4. **P40-C4 — Important — `update-desk/crates/ud-assistant/src/session.rs:247`**  
>    **Messages submitted during Stop can become a hidden queue.** While the actor awaits settlement inside `abort_and_wait()`, it does not consume commands. A concurrent `send()` remains queued, then gets accepted after Stop sets Idle.  
>    **Evidence:** submitting a second message during a delayed abort returned `Ok(2)` instead of `Busy`, starting another run.  
>    **Fix:** reject messages submitted while busy, including throughout Stop. Continue processing admission decisions during lifecycle waits rather than reconsidering queued messages after returning to Idle.
>
> 5. **P40-C5 — Important — `update-desk/crates/ud-assistant/src/rpc.rs:329` and `:341`**  
>    **Shutdown and Drop can leave descendants running.** Shutdown returns when the direct child exits, skipping further process-group cleanup. Drop aborts the I/O tasks; Tokio’s child `kill_on_drop` kills the direct child only.  
>    **Evidence:** both teardown paths left a same-group descendant alive in sleeping state, verified as non-zombie. The probes explicitly killed those survivors.  
>    **Fix:** maintain process-group ownership through teardown, including early leader exit and Drop. Complete group cleanup and direct-child reaping before reporting shutdown complete.
>
> 6. **P40-C6 — Minor — `update-desk/crates/ud-assistant/src/session.rs:447`**  
>    **Uncertainty forgets buffered settlement.** `uncertain()` initializes `settled` to false and discards `p.early`. When completion arrived before the missing prompt response, it waits another full timeout despite already having settlement and subsequently receiving the abort response. Buffered output also disappears.  
>    **Evidence:** a fixture emitted output and settlement before withholding the prompt response; the session reported only `Stopped(prompt_response_timeout)`.  
>    **Fix:** account for previously buffered settlement and preserve buffered evidence while retaining the required uncertainty outcome.
>
> 7. **P40-C7 — Minor — `update-desk/crates/ud-assistant/src/rpc.rs:463`**  
>    **The retained stderr log can exceed its configured cap.** The limit counts input bytes, while lossy UTF-8 conversion and redaction can expand stored text.  
>    **Evidence:** a 32-byte cap retained 96 bytes from invalid UTF-8 input.  
>    **Fix:** enforce a byte limit on stored redacted text at UTF-8 boundaries, with clearly defined dropped-byte accounting.
>
> 8. **P40-C8 — Minor — `update-desk/crates/ud-assistant/src/jsonl.rs:73`**  
>    **EOF strips a CR without a following LF.** The framing contract permits stripping one CR immediately before LF only.  
>    **Evidence:** `abc\r` at EOF became `abc`. This also affects exact record-size accounting.  
>    **Fix:** preserve trailing CR in the unterminated-record branch; add an EOF regression test.
>
> **Design objections:** None blocking. Scripted fake-Pi scenarios reasonably replace fixture files. Deferring the idle-session timer to Task 18 is acceptable as documented.
>
> **Satisfactory findings:** The outgoing enum and private dialog token enforce the current six-record interface. Pending responses are registered before writing; out-of-order correlation works. Ordinary early-event attribution, no-resend uncertainty, queue rejection, dialog deduplication, and the single-child shutdown ladder pass their existing tests. Real Pi confirms normal completion, abort settlement, and second-prompt rejection. An additional byte-at-a-time Unicode-key test passed redaction.
>
> **Verification:**
>
> - Build host: `cargo test --offline --locked -j 8 --workspace --no-fail-fast` — **653 passed, 0 failed, 5 ignored**.
> - Local formatting: `cargo fmt --manifest-path update-desk/Cargo.toml --all --check` — **passed**.
> - Build-host scratch regression suite: `cargo test --offline --locked -j 8 -p ud-assistant --test p40_review --no-fail-fast` — **2 passed, 10 failed**, covering the eight findings above. Channel waits were bounded.
> - Installed Pi package verified as **1.4.0**. The build-host-produced real-Pi binary ran locally with synthetic credentials under `unshare -rn`, loopback enabled, and `--ignored --test-threads 1` — **all three tests passed**.
> - A 100-iteration completion-at-exit probe passed; no additional EOF race finding is asserted.
>
> The existing named tests are present, but omit the failing combinations above. I did not independently repeat the claimed 14 mutations or conduct sustained load testing. Passing runs do not establish load-related timing stability.
>
> **Final integrity:** Branch `t3/review-jsonl-rpc-client`; HEAD `67fdd0b396d835552238745718e049649d4701c0`; working tree clean. No commits, pushes, or tracked-file modifications. The isolated build-host directory was removed. Scratch probes and sanitized verification logs were retained; the copied executable was removed.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P40-C1 | Stderr truncation exposes saved-key prefixes | Every stderr byte now goes through the stream redactor; the cap applies to the redacted text kept, so a key across it is recognized whole. | `stderr_key_across_cap_never_shown` (cap 1,024, key starting at byte 1,000: no prefix of 8 or more characters kept). | Resolved |
| P40-C2 | The stdout reader blocks on the writer | Cancellations go to their own queue with `try_send`; the reader never waits. The writer takes cancellations first. More than `MAX_QUEUED_CANCELS` (64) waiting means the child is flooding: it is killed with `protocol_dialog_flood`. Pi waits for each dialog's answer, so a normal child has very few outstanding. | `reader_not_blocked_by_stalled_stdin` (40 dialogs with 16 KiB ids, stdin unread for 3 s: the next event arrives at once), `dialog_flood_kills_child` (100). | Resolved |
| P40-C3 | Stop while Sending bypasses disposition validation | One `outcome()` judges every prompt response; during Stop, `queued` or unknown stops the session as it does otherwise. | `stop_while_sending_still_refuses_queued`; `stop_while_sending_aborts_started_run`. | Resolved |
| P40-C4 | Messages during Stop become a hidden queue | Every wait (Stop, uncertain prompt) also takes commands: a message is answered `Busy` at once, Stop and End wait for the wait to end, End ends the session. | `send_during_stop_is_busy`. | Resolved |
| P40-C5 | Shutdown and Drop leave descendants | After the ladder reaps the child, the rest of its process group is killed. Drop kills the group too, since `kill_on_drop` reaches only the direct child. A group with members left keeps its ID from being reused, and an empty group is simply gone. | `process_group_ends_with_shutdown_and_drop` (the fake leaves `/bin/sleep 60` in its group; it must not be running after either path). | Resolved |
| P40-C6 | Uncertainty forgets buffered settlement | Buffered events are passed on, and a settlement among them counts, so the stop does not wait another timeout. The outcome is still *may or may not have been processed*. | `uncertain_keeps_buffered_settlement`. | Resolved |
| P40-C7 | Retained stderr can exceed the cap | Covered by C1's change: the cap bounds the kept text in bytes, cut at a character boundary, and `dropped` counts the redacted bytes not kept. | `stderr_cap_bounds_kept_text` (cap 32, 64 invalid bytes). | Resolved |
| P40-C8 | EOF strips a CR without LF | A last record without LF keeps a final CR, which counts toward the limit. | `cr_at_eof_kept`. | Resolved |

DESIGN 7.5 and 7.6 now state the stderr cap on redacted text, the dialog
flood limit, refusal of messages during Stop, and process-group cleanup.

**Mutation checks.** All nine detected: capping raw stderr bytes before
redaction, as before (`stderr_key_across_cap_never_shown`); not capping the
kept text (`stderr_cap_bounds_kept_text`); the reader awaiting the writer
(`dialog_flood_kills_child`); accepting `queued` during Stop
(`stop_while_sending_still_refuses_queued`); accepting a message during
Stop (`send_during_stop_is_busy`); no group kill on shutdown, or on drop
(`process_group_ends_with_shutdown_and_drop`); dropping buffered events
when uncertain (`uncertain_keeps_buffered_settlement`); stripping a CR at
EOF (`cr_at_eof_kept`). My first C1 mutation (stop feeding once the kept
text was full) survived because it was not the defect. The run above
used the faithful one.

**Verification.** On the build host: `cargo test --workspace`: 663 passed,
5 ignored; clippy with `-D warnings` clean; `cargo fmt --check` and
`git diff --check` clean. The real-Pi tests, rebuilt and run here in a
loopback-only namespace with a synthetic key: 3 passed.
