# GPT-6 Astra review P57: Task 19

- **Review:** GPT-6 Astra, round P57 (2026-10-28), of Task 19 (assistant
  panel), commits `8fd83e9` and `630757d` (`git diff a6bdd38..630757d`),
  in its own worktree.
- **Verdict:** changes requested: 5 Major (C1–C5), 4 Minor (C6–C9).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths and line breaks
are written as backslashes.

---

## Part 1 — Review text (P57)

> **CHANGES REQUESTED**
>
> 1. **P57-C1 — Major — Configuration changes can be missed during startup.** [assistant.rs:379](update-desk/crates/ud-web/src/assistant.rs:379)\
>    `send` reads the revision and checks secrets before waiting for the session mutex and launching Pi. The watcher subscribes only after launch completes. If settings or the key change during startup, that broadcast is lost; the first prompt can then reach the old configuration, which remains active. The send-time comparison uses the earlier snapshot, not a fresh revision.\
>    **Fix:** subscribe before taking the configuration snapshot, revalidate after startup and before prompt admission, and coordinate admission with configuration changes. Acquire a required `KeyUse` alongside the selected key rather than allowing that association to disappear before guard acquisition. Add a test that changes settings during a held startup handshake.
>
> 2. **P57-C2 — Major — Messages wait through Stop instead of being refused.** [assistant.rs:307](update-desk/crates/ud-web/src/assistant.rs:307)\
>    `stop_run` holds `sessions.live` while awaiting `session.stop()`. A message submitted during that wait blocks on the same mutex, then sees Idle and is recorded and sent after Stop finishes. This recreates the queue explicitly prohibited by DESIGN 7.6. Similarly, holding this mutex while awaiting `session.send()` prevents End from reaching the session while stdin is stalled.\
>    **Fix:** separate prompt admission from long-running operations. Mark transitional states under the lock, reject messages immediately while busy, and release the manager lock before awaiting child operations. Test concurrent message/Stop and stalled-write/End through the HTTP routes.
>
> 3. **P57-C3 — Major — Reload/reconnect cannot restore authoritative panel state or guarantee transcript recovery.** [app.js:477](update-desk/crates/ud-web/static/app.js:477)\
>    A reset after `running` can discard the eventual `idle` event. Reload replaces rows but never updates `running`, and reconnect sends no initial state: Send stays disabled indefinitely. Opening another page during an active run has the opposite problem—Send enabled, Stop disabled. Rows emitted between the transcript snapshot and the new subscription are also lost; ordinary EventSource reconnections do not reload anything.\
>    **Fix:** provide a snapshot containing conversation, run state and an event cursor, with replay or a coordinated subscription/snapshot protocol. Restore controls and context-full state from that snapshot, deduplicate rows, and recover on ordinary disconnects and fetch failures. Offline Node assertions reproduced the control-state failures.
>
> 4. **P57-C4 — Major — Unattributed events can overwrite newer run/session state.** [assistant.rs:470](update-desk/crates/ud-web/src/assistant.rs:470)\
>    An old pump publishes `ended` even when its ID no longer matches the live session. A replacement session can therefore publish `running`, followed by the previous session’s `ended`, enabling Send and disabling Stop incorrectly. Within one session, the pump can publish `idle` before the sending task resumes and publishes `running`. Browser events carry neither conversation nor run identity.\
>    **Fix:** publish state through one ordered authority, include conversation/run identifiers, and reject stale events in the browser. Keep old conversation rows separate when a new session starts.
>
> 5. **P57-C5 — Major — Idle expiry can terminate a newly active run.** [assistant.rs:409](update-desk/crates/ud-web/src/assistant.rs:409)\
>    The watcher checks elapsed time and Idle before acquiring the manager lock in `end`. A concurrent send can update activity and start a run before that lock is obtained; `end` checks only the session ID and then terminates the active run as idle.\
>    **Fix:** recheck the activity deadline and session/admission state under the same synchronization used to admit messages. Test a send racing the idle deadline.
>
> 6. **P57-C6 — Minor — Self-stop attribution remains racy during shutdown.** [assistant.rs:353](update-desk/crates/ud-web/src/assistant.rs:353)\
>    The session driver sets `Stopped` only after child shutdown and cleanup. If Pi has already exited or triggered a protocol failure but cleanup is still running, End or a settings change can record its own reason first. The later pump cannot replace it because `end_conversation` is idempotent.\
>    **Fix:** latch the terminal cause when shutdown begins and make finish/pump use that decision. Test End during delayed cleanup following a spontaneous failure.
>
> 7. **P57-C7 — Minor — Reload hides every ended conversation.** [app.js:483](update-desk/crates/ud-web/static/app.js:483)\
>    `t.ended ? [] : t.rows` discards the completed reply and termination notice after an idle timeout, Pi exit, or explicit End. A reset followed by session termination can therefore recover an empty panel despite a complete stored transcript.\
>    **Fix:** display the latest conversation’s rows with its ended status; clear or switch them explicitly when a new conversation starts. An offline Node assertion reproduced this.
>
> 8. **P57-C8 — Minor — The stalled-client test does not isolate queue exhaustion.** [tests/assistant.rs:413](update-desk/crates/ud-web/tests/assistant.rs:413)\
>    The final completed-message row contains 3 MB, exceeding the test’s 16 KiB queue bound by itself. It resets every connection even if no delta backlog ever exceeded either bound. The 4 KiB receive buffer also does not establish the server’s total buffering capacity.\
>    **Fix:** keep every individual event below the byte bound, withhold the final oversized row, and assert reset before releasing completion. Include a concurrently draining subscriber that remains connected. The current test demonstrates reader progress and eventual reset, but not the claimed cause.
>
> 9. **P57-C9 — Minor — Settled runs omit the promised request count and usage.** [assistant.rs:438](update-desk/crates/ud-web/src/assistant.rs:438)\
>    DESIGN 7.3 says these are shown when a run settles. The pump discards usage metadata and only publishes Idle. After a multi-turn tool run, the owner sees the disclosure but no accounting.\
>    **Fix:** aggregate available per-run request/usage information and display it at settlement, explicitly identifying unavailable values.
>
> Judgement on points 1–8:
>
> 1. **Outbound guard:** `SecretJson`, fixed refusal/confirmation strings, synchronization before inspection, saved-key matching and key-shaped confirmation are correctly wired on the sequential path. Ordinary busy rejection records nothing. C1 and C2 prevent accepting the concurrency guarantees.
>
> 2. **Redaction:** The inspected output paths are sound: per-message `StreamRedactor`, completed-message transcript text, JSON-valued tool summaries redacted before truncation, and provider details through `conntest::scrub`. The pump owns the acquired `KeyUse` until event draining ends. Guard acquisition needs the synchronization correction in C1.
>
> 3. **SSE bounds:** Defaults are 256 events and 1 MiB of queued JSON payload. `try_send` avoids waiting for a consumer, and reset removes the subscription and replaces queued output with a terminal reset when the response is polled. This does not guarantee immediate delivery to a stalled TCP peer. The integration test is not sound proof of backlog exhaustion; see C8. Hub unit tests provide useful independent coverage.
>
> 4. **Lifecycle:** Startup is serialized, mutating routes detach their work into spawned tasks, and normal idle Stop revokes while preserving the session. However, startup revision handling, admission during Stop, idle expiry, event ordering and terminal attribution need C1–C6. Read-only transcript/stream routes appropriately are not detached work.
>
> 5. **Delegation:** Successful Stop/End transactions record the notice and revoke only the conversation’s launch before issuing the owner-requested child operation. Startup closes previous open conversations. Store tests cover launch isolation and idempotence. These establish the Task 19 database behavior; dispatch-stop guarantees remain Task 21 work.
>
> 6. **Tests:** All 14 PLAN-named tests and the stated extra tests exist. They exercise the basic sequential paths, with material limits:
>    - The stalled-client proof has C8.
>    - `disconnected_consumer_reloads_from_transcript` fetches the API; it does not execute browser recovery.
>    - Idle, settings-change and Stop tests do not exercise the reported races.
>    - Context-full checks the event and markup, not actual button behavior.
>    - Split-secret coverage uses one raw-key split pattern; tool-summary unit tests add escaped-value coverage.
>
>    The added real-Pi assertions do inspect the three advertised event shapes.
>
> 7. **Designer’s calls:** **Accept** concurrent connection tests, explicit/adjacent extension lookup, the 30-day default with pruning at session start, and disclosure before startup plus the first conversation row. **Accept** the disclosed absence of real-Pi panel end-to-end coverage for this stage. **Accept** releasing `KeyUse` before already-redacted browser queues drain. **Accept** oversized-event reset as a policy, but recovery requires C3. **Accept** the package `fake_pi` binary for testing, with its documented release-packaging obligation. None of these choices excuses the implementation findings.
>
> 8. **UI/accessibility:** The collapsible tinted panel, model heading, labelled composer, native buttons and `aria-live="polite"` are present. Send/Stop behavior works only while state events arrive in order; C3–C4 break it after navigation, reset or races. Reset → reload → reconnect exists syntactically but is not reliable recovery. Visual layout and assistive-technology behavior were not exercised.
>
> **Verification:** Reviewed `a6bdd38..630757d`, the requested requirements/design/plan sections, all named tests, and supporting session, settings and redaction code. `git diff --check` and `node --check` passed. Offline Node assertions against the panel code reproduced reset-state, initial-state and ended-transcript defects. Cargo is absent, so Rust tests, clippy, formatting, real-Pi results and mutation results were not independently rerun. No repository changes, network requests, real Pi execution or prohibited-directory reads were made.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P57-C1 | A revision saved during startup could be missed | A message subscribes to new revisions before it reads the configuration. A start rechecks after its launch, under the panel's lock and before admitting the message: any revision received, or a current revision that differs, refuses the message (409 *…settings changed…; nothing was sent*) and shuts the unused launch down. An idle session is checked the same way before a message is admitted to it. The key and its `KeyUse` guard are taken together under the key store's lock, and a key without a guard is not used. The watcher gets the same subscription, so nothing saved after the snapshot is missed. | `settings_change_during_startup_not_sent`: the fake holds its handshake (`FAKE_PI_HANDSHAKE_MS`) while a revision is saved. The result is 409, no prompt, no conversation, the launch torn down; the next message uses revision 2. | Resolved |
| P57-C2 | Messages waited through Stop; End waited behind a stalled write | The panel's state moved to one `std` lock that is never held across a wait. A message, Stop or End claims its phase under it (`starting`, `running`, `stopping`, `ending`), then waits on Pi outside it. A message during any claim is refused at once. End reaches a session whose prompt is still being written. | `message_during_stop_refused_at_once`: with a slow abort, the second message is refused within 300 ms and never written. `end_reaches_a_stalled_write`: with a 4 KiB stdin pipe that the fake stops reading (`FAKE_PI_STALL_PROMPT_MS`), End returns at once, and the message's request gets 503. | Resolved |
| P57-C3 | Reload and reconnect could not restore the panel | Every event carries a sequence number and its conversation. The transcript route is now a snapshot taken under the panel's lock: rows, phase, `context_full`, `ended`, and the last sequence number it reflects. The browser model (`static/panel.js`) holds events until a snapshot loads, then skips those already reflected. It reloads on a gap, a reset, every (re)connection and a failed load, retrying every 2 s. Controls follow the phase. | `tests/js/panel.test.js` (Node, 8 tests): controls from a snapshot; a gap leads to a new snapshot that restores the phase; held events applied once. `disconnected_consumer_reloads_from_transcript` checks the snapshot's phase and sequence number. | Resolved |
| P57-C4 | Stale events could overwrite newer state | Phase changes happen only under the lock, and only the live session's own pump changes them. An old pump records its rows, tagged with its conversation, and leaves the phase alone. A message claims `running` before the prompt is written, so the pump's `idle` can only follow it. The browser ignores an earlier conversation's events and starts a new list for a new conversation. | Node: an earlier conversation's events change nothing; a new conversation replaces the rows. | Resolved |
| P57-C5 | The idle end could cut off a new run | The watcher checks the phase, the session and the time since the last activity, and claims the end, all under the lock a message is admitted under. | `idle_deadline_never_cuts_an_admitted_message`: 20 messages around a 120 ms idle deadline. Each admitted one gets its reply; a refusal while the end is under way is allowed. | Resolved |
| P57-C6 | A self-stop's reason could be replaced | `Session::stopping` is latched when shutdown begins. End, a new revision, a message and Stop drop a stopping session without recording; the pump records its reason. | `self_stop_keeps_its_reason`: a non-empty queue stops the session, and Pi takes 300 ms to exit (`late_write`). End then returns `ended: false`, and the reason is `protocol_queue_not_empty`. `stopping_reason_latched` in `ud-assistant`. | Resolved |
| P57-C7 | Reload hid ended conversations | The snapshot gives the latest conversation's rows whether or not it ended. The panel shows them, marked as ended, until a new conversation's first event. | `snapshot_keeps_an_ended_conversation`; Node: an ended conversation stays shown; a session ending keeps its rows. | Resolved |
| P57-C8 | The stalled-client test did not isolate queue exhaustion | Measured on the build host: a stalled loopback connection with a 4 KiB receive buffer absorbs about 1.8 MB. The test now uses DESIGN's bounds, 8 MB of 4,000-character deltas about a millisecond apart, and a short final message, so no single event comes near the byte bound. A second browser reads throughout. | `blocked_sse_consumer_disconnected_reader_not_blocked`: the stalled browser is reset before the reply is complete. The reading browser gets all 8,000,000 characters without a reset. | Resolved |
| P57-C9 | No request count or usage at settlement | The pump counts each assistant `message_end` as one provider request and sums `usage.totalTokens`. At settlement it records *Reply took N provider requests, T tokens*, or says the provider did not report all token usage. | `settled_run_reports_requests_and_usage` and the unit test `usage_notice`. | Resolved |

*Corrected in P58* ([astra-p58.md](astra-p58.md)): "Resolved" was too
broad for four rows. C1 also needed admission serialized with saves
(P58-C3). C2 also needed the prompt queued at admission (P58-C2), and the
panel made idle only by the stopped run's own end (P58-C1). C4 also needed
that run match and new conversations announced, not inferred from
numbers (P58-C1, C4). C6 also needed decisions latched before awaited
abort work (P58-C5). The two untested mutants below are tested in P58
through test gates.

**Mutation checks.** Each was run against the changed code, one at a time.
- **All mutations:** the script has 31 single mutations (four of them on `panel.js`, run with Node) and two two-layer checks. In the final runs, 27 single mutations are detected and 4 survive: two are single layers of the two-layer checks, and two lack a test (both below). Mutations added for P57:
  - *startup not rechecked*: detected by `settings_change_during_startup_not_sent`.
  - *no usage notice*: detected by `settled_run_reports_requests_and_usage`.
  - *snapshot phase fixed*: detected by `snapshot_keeps_an_ended_conversation`.
  - *admitted while running*: detected by `stop_run_keeps_session_idle`.
- **Two layers, either alone survives.** Both are detected only with both removed:
  - *Stopped session kept*: the pump clearing it; Stop and a message dropping a stopping session.
  - *End records over a self-stop*: End dropping a stopping session; `claim_end`'s own check.
- **Not detected: a missing test.**
  - *Admission not rechecked* (idle path) needs a revision saved between a message's configuration read and its claim. Nothing short of a scheduling hook produces that order. The watcher then ends the session, but only after that one prompt.
  - *Any pump frees the panel* needs an ended session's `Stopped` to be handled after a new session has started. That cannot be ordered without a hook either.

  Neither is claimed as tested.
- **Node mutations:** of the four on `panel.js`, *ended conversation cleared* survived the first run. It is caught by a new test (*a session ending keeps its rows shown*), and counts among the 27.

**Verification.** On the build host: `cargo test --workspace`: 806
passed, 11 ignored; clippy with `-D warnings` clean; `cargo fmt --check` and
`git diff --check` clean. The panel model's 8 Node tests and the
extension's 6 pass. The 9 real-Pi tests passed again with Pi 1.4.0 in a
loopback-only namespace with a synthetic key.
