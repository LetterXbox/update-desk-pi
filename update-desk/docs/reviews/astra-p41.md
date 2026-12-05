# GPT-6 Astra review P41: findings and responses

- **Review:** GPT-6 Astra, round P41 (2026-10-28), of the P40 fixes to
  Task 15, range `67fdd0b..a494378`, in its own worktree. (The first
  attempt did not run: the model was at capacity; this is the retry.)
- **Verdict:** changes required: 4 Important (C1–C3, and C5 as a design
  objection), 1 Minor (C4). P40-C1, C2, C3, C6, C7, C8 resolved; C4
  partially (the remainder is P41-C1); C5's leak resolved (the ordering is
  P41-C5).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged.

---

## Part 1 — Review text (P41)

> P41: changes required — Critical: 0 / Important: 4 / Minor: 1.
>
> Reviewed `67fdd0b..a494378`. Task 15 is not acceptable yet.
>
> **P40 dispositions**
>
> - **C1 — Resolved:** stderr is redacted before retention is capped. Both original cap-leak probes pass. A separate decoding defect remains below.
> - **C2 — Resolved:** cancellation dispatch uses `try_send`; the original blocked-reader probe passes. Writer starvation remains below.
> - **C3 — Resolved:** normal and Stop paths share `outcome()`. The queued-during-Stop probe passes.
> - **C4 — Partially resolved:** commands are rejected during settlement waits, but commands arriving during the abort write can still become accepted afterward.
> - **C5 — Original leak resolved:** shutdown and Drop terminate the descendants in both original probes. Process-group identity safety remains a design objection below.
> - **C6 — Resolved:** uncertainty preserves buffered events and settlement; the original probe passes.
> - **C7 — Resolved:** retained text respects the byte cap. Independent accounting checks passed: 100 invalid bytes produced 30 retained bytes and 270 dropped redacted bytes.
> - **C8 — Resolved:** an unterminated record preserves its trailing CR; the original probe passes.
>
> **Findings**
>
> 1. **P41-C1 — Important — `update-desk/crates/ud-assistant/src/session.rs:410`**
>
>    **Send during a blocked abort write can still become a hidden queue.** `abort_and_wait()` awaits `client.send(Abort)` before processing commands. If stdin is blocked, concurrent Send commands accumulate. Once writing resumes, settlement and commands compete in the unbiased select; settlement can win, returning to Idle before those commands are judged.
>
>    **Evidence:** a fixture blocked stdin with a large dialog cancellation and settled before draining it. A message submitted during Stop returned success in **9/20 attempts**, and **7/20** in the final rerun.
>
>    **Suggested fix:** process admission throughout the abort-write phase and ensure commands submitted while stopping cannot be reconsidered as idle submissions. Apply the same discipline to other blocking write phases.
>
> 2. **P41-C2 — Important — `update-desk/crates/ud-assistant/src/rpc.rs:549`**
>
>    **Invalid UTF-8 before a split Unicode key defeats redaction.** When decoding encounters a definite invalid byte, the code converts the entire buffer lossily, including any incomplete character at its end. This damages a valid key spanning the next read before the redactor sees it.
>
>    **Evidence:** emitting an invalid byte followed by the synthetic key `synthetic钥匙Secret42`, split inside its first Chinese character, retained:
>    ```
>    �synthetic���匙Secret42
>    ```
>    Expected: `�[REDACTED]`.
>
>    This decoding defect predates P41, but remains within the stderr correctness review.
>
>    **Suggested fix:** decode incrementally through invalid sequences while preserving an incomplete trailing UTF-8 sequence. Test invalid bytes and split valid characters together.
>
> 3. **P41-C3 — Important — `update-desk/crates/ud-assistant/src/rpc.rs:496`**
>
>    **Cancellation priority can indefinitely starve commands.** The biased select always chooses a ready cancellation. A child can replenish cancellations while keeping fewer than 64 queued. Individual writes succeed, so neither the flood policy nor the write deadline bounds command waiting.
>
>    **Evidence:** a fixture maintained approximately 32 outstanding dialogs. `GetState` remained pending beyond a two-second outer timeout despite a 200 ms write deadline. The probe failed again on the final rerun.
>
>    **Suggested fix:** bound consecutive cancellation writes or otherwise guarantee command service. Bound queue waiting as well as individual writes, particularly for Abort.
>
> 4. **P41-C4 — Minor — `update-desk/crates/ud-assistant/tests/rpc.rs:176`, `:211`, `:236`**
>
>    **Two regression checks can pass with the protected rule removed.**
>
>    - Restoring the complete P40 stderr reader left `stderr_key_across_cap_never_shown` passing **5/5 runs**. `dropped > 0` became visible before the final redactor flush exposed the prefix. Delaying the snapshot made it fail; the independent P40 default-cap probe also failed.
>    - Replacing `try_send` with awaited cancellation admission passed both dialog tests. Forty dialogs did not fill the 64-slot queue. The flood test passed after approximately five seconds because writer timeout closed the queue and the mutation reported `DialogFlood`.
>
>    **Suggested fix:** synchronize stderr assertions with reader completion. Make the reader test exceed the cancellation capacity and distinguish immediate overflow handling from writer timeout. Use bounded waits and explicit fixture synchronization.
>
> **Design objections**
>
> 5. **P41-C5 — Important — `update-desk/crates/ud-assistant/src/rpc.rs:349`, `:365`**
>
>    **Reaping before the final group signal does not preserve group ownership.** Remaining group members reserve the ID, but an empty group does not. After `child.wait()` reaps the leader, that ID can be reused before `killpg`. Scheduler preemption means “the next syscall” is not a bounded safety window.
>
>    **Suggested fix:** preserve identity through the final group signal—for example, observe exit without reaping, signal while the leader still reserves the identity, then reap. Retire stale signaling capability afterward.
>
>    This is a code-level race objection; I did not force PID reuse experimentally.
>
> The **64-waiting-cancellation flood policy itself is reasonable**. The objection is to unlimited writer priority below that threshold.
>
> **Satisfactory results**
>
> End during Stop and Stop during uncertainty released their waiters. A dialog arriving after shutdown began did not keep stdin open. Buffered settlement, disposition validation, descendant cleanup, and EOF framing passed their probes.
>
> The 16 MiB stderr probe drained successfully, retained exactly 256 KiB, and reported the expected dropped count. Inspection found bounded stderr buffering relative to chunk size and redactor context; processing necessarily continues beyond the retention cap.
>
> **Verification**
>
> - Build host: `cargo test --offline --locked -j 8 --workspace --no-fail-fast` — **663 project tests passed, 5 ignored**, plus **12/12 copied P40 probes passed**.
> - Independent P41 probes — **5 passed, 3 failed**, reproducing C1–C3.
> - Repeated baseline RPC/session/JSONL tests — **396 passes**, 12 batches, four concurrent workers; no failures. This corrects the earlier progress-update count of 432.
> - Mutation checks — seven initial variants detected; two survived, with follow-up evidence described in C4.
> - Final restored-source baseline — **33 passed**; final P41 probes reproduced all three failures.
> - Local `cargo fmt --manifest-path update-desk/Cargo.toml --all --check` and `git diff --check` — passed.
> - Real-Pi binary rebuilt on the build host with `cargo test --no-run -p ud-assistant --test real_pi` and offline/locked settings. Executed locally only inside `unshare -rn`, with loopback enabled, synthetic credentials, isolated profile directories, and `--ignored --test-threads 1` — **3/3 passed**.
>
> I did not measure sustained CPU/RSS behavior, prove stability under arbitrary scheduler load, or reproduce PID reuse. No owner Pi profile was read or used.
>
> **Final integrity:** branch `t3/review-p41-update-desk`; HEAD `a4943789d12be9c8923a4146131df51ac6f952ab`; working tree clean. No commits, pushes, or tracked-file modifications. The isolated build-host directory and copied executable were removed. Review probes and verification evidence remain in the permitted local scratch directory.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P41-C1 | Send during a blocked abort write becomes a hidden queue | Three layers: commands are judged while `abort` is being written (it may wait for stdin); while waiting for settlement, commands are taken before events (`biased`), so one sent before the run settles is refused; and when Stop completes, anything still queued is refused (`refuse_queued`). | `send_during_blocked_abort_write_is_busy`, run eight times per test (the fixture settles the run while `abort` is blocked behind a 128 KiB cancellation, which is your scenario). | Resolved |
| P41-C2 | Invalid UTF-8 before a split key defeats redaction | `decode()` walks the buffer: each invalid sequence becomes U+FFFD, and an incomplete character at the end is kept for the next read. | `decode_keeps_split_character` (unit); `stderr_invalid_byte_then_split_key` (`synthetic钥匙Secret42` split inside 钥 after an invalid byte: exactly `\u{fffd}[REDACTED]`). | Resolved |
| P41-C3 | Cancellation priority starves commands | After `CANCEL_STREAK` (4) cancellations in a row, a waiting command is written next. `send`'s write deadline now covers waiting for the writer as well as the write. | `commands_not_starved_by_cancellations` (unit: 40 cancellations and one command queued; the command is among the first five records written). | Resolved |
| P41-C4 | Two regression checks pass with the rule removed | Shutdown now waits for the stderr reader to finish, and the stderr tests read the log after shutdown with exact expectations; `stderr_invalid_byte_then_split_key` keeps a descendant holding stderr open, so only that drain completes the text. `dialog_flood_kills_child` now requires the flood to be detected within 1.5 s (the fake does not read stdin for 3 s, and the write deadline is 5 s), so a reader that waited for the writer fails it. | `stderr_key_across_cap_never_shown`, `stderr_key_across_default_cap` (default 256 KiB cap), `stderr_invalid_byte_then_split_key`, `dialog_flood_kills_child`. | Resolved |
| P41-C5 | Reaping before the group signal | Agreed. The leader's exit is observed with `waitid(WEXITED \| WNOWAIT \| WNOHANG)`, which leaves it a zombie, so its ID still names the group. The group is killed then, and only after that is the child reaped. If `waitid` fails (the child is no longer ours to wait for), nothing is signalled. Once reaped, `group_done` retires the ID, and `kill` and `Drop` no longer use it. | `process_group_ends_with_shutdown_and_drop` (descendant ended on both paths). The ordering itself is not observable without forcing PID reuse. | Resolved |

**Mutation checks.**
- Detected:
  - Reverting to P40's Stop admission (no command handling during the `abort` write, no `biased`, no final drain): `send_during_blocked_abort_write_is_busy`.
  - The old whole-buffer lossy decode: `stderr_invalid_byte_then_split_key`.
  - Cancellations always first: `commands_not_starved_by_cancellations`.
  - Shutdown not draining stderr: `stderr_invalid_byte_then_split_key`.
  - The reader awaiting the writer: `dialog_flood_kills_child`.
- Survived, by design: disabling only the final drain. It is the third layer for C1, and the other two cover every case a test can make. It remains for a message that arrives after the last select and before the session is idle again.

**Verification.** On the build host: `cargo test --workspace`: 668 passed,
5 ignored; clippy with `-D warnings` clean; `cargo fmt --check` and
`git diff --check` clean. The real-Pi tests, rebuilt and run here in a
loopback-only namespace with a synthetic key: 3 passed.
