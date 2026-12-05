# GPT-6 Astra review P58: Task 19 re-review

- **Review:** GPT-6 Astra, round P58 (2026-10-28), of the P57 fixes to
  Task 19 (`git diff 630757d..55c2c6b`), in its own worktree.
- **Verdict:** changes requested: 4 Major (C1–C4), 2 Minor (C5, C6).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths and line breaks
are written as backslashes.

---

## Part 1 — Review text (P58)

> **CHANGES REQUESTED**
>
> 1. **P58-C1 — Major — A previous run’s settlement can mark a newer run idle.**\
>    [assistant.rs:790](update-desk/crates/ud-web/src/assistant.rs:790)
>
>    `stop_run` restores Idle when `session.stop()` returns, independently of the pump consuming that run’s `Settled`. A second message can then claim Running before the pump handles the old settlement. Because the pump checks only session identity and ignores `run`, it marks the second run Idle. Send becomes enabled, Stop disabled, and idle expiry can eventually terminate the active run.
>
>    **Fix:** retain the admitted run’s identity and match settlement/NotStarted events against it, or prevent readmission until the pump consumes the corresponding settlement. Add a deterministic delayed-settlement test.
>
> 2. **P58-C2 — Major — Stop can overtake an admitted message before it reaches the session.**\
>    [assistant.rs:432](update-desk/crates/ud-web/src/assistant.rs:432)
>
>    Admission records the user row and sets Running, but queues the session command only after releasing the panel lock. On another runtime thread, Stop can claim Stopping, reach an otherwise idle session, finish, and restore Idle before the sender calls `session.send()`. The admitted prompt then runs after Stop has completed, while the panel says Idle. The slow-abort test starts after a prompt has already reached Pi and does not cover this ordering.
>
>    **Fix:** reserve and enqueue the prompt synchronously as part of panel admission, then await its result outside the lock. Order Stop against that reservation. Test Stop between panel admission and command submission.
>
> 3. **P58-C3 — Major — Configuration saves are not serialized with admission.**\
>    [assistant.rs:520](update-desk/crates/ud-web/src/assistant.rs:520)
>
>    The final revision read occurs under the panel lock, but settings mutations use the key-store lock and their own database operations. A save can commit after `revision_changed` returns and before `install` records/adopts the message. Its watcher cannot claim the panel until installation releases the lock; the sender can then reach Pi first. The idle admission path has the same check-to-admission window. Subscription prevents losing the notification, but does not ensure refusal before admission.
>
>    **Fix:** coordinate the final revision check and admission with every settings/key mutation through a shared gate or atomic compare-and-admit operation. Preserve the current subscription and required `KeyUse`. Add controlled tests on both admission paths.
>
> 4. **P58-C4 — Major — Retention can reuse conversation IDs and break browser recovery.**\
>    [panel.js:58](update-desk/crates/ud-web/static/panel.js:58)
>
>    The browser assumes conversation IDs increase permanently. The schema uses `INTEGER PRIMARY KEY` without `AUTOINCREMENT`, and installation prunes before inserting. If retention deletes all conversations, the next ID becomes 1. A connected browser displaying conversation 8 accepts the untagged Starting event, then ignores every event for conversation 1. Sequence numbers remain contiguous, so no resnapshot occurs: Send stays disabled. Reusing the same ID instead mixes old and new rows and retains the ended flag. Both cases reproduced offline.
>
>    **Fix:** use a conversation identity/generation that cannot be reused, or explicitly announce replacement without relying on numeric database-ID ordering. Test pruning followed by a new conversation in an already connected panel.
>
> 5. **P58-C5 — Minor — Some terminal causes are determined before the stopping latch is set.**\
>    [session.rs:774](update-desk/crates/ud-assistant/src/session.rs:774)
>
>    On a `queued`/unknown prompt disposition, the driver detects the protocol failure, then awaits `write_taking_cmds(Abort)` before calling `stop_child`. During a stalled abort write, `stopping()` still returns `None`. End or a settings change therefore records its own reason; the eventual `protocol_queued` reason loses to the idempotent database end. The new queue-update test exercises a path that calls `stop_child` immediately and misses this case.
>
>    **Fix:** latch the terminal cause when it is selected, before any awaited abort/recovery work, and use that cause throughout shutdown. Test End during the protocol-failure abort write.
>
> 6. **P58-C6 — Minor — A failed busy-notice write can permanently leave Running set.**\
>    [assistant.rs:439](update-desk/crates/ud-web/src/assistant.rs:439)
>
>    When `session.send()` returns Busy, `p.row(...)?` executes before restoring Idle. A transient store failure exits with Running still set although no new run exists. For example, the pump can consume a normal settlement before the driver updates session admission to Idle; an immediate send encounters Busy. If its notice write fails, no later settlement repairs the panel, and the idle watcher excludes Running.
>
>    **Fix:** restore the phase regardless of notice persistence, while still returning/reporting the store error. Add fault injection for this recovery branch.
>
> Judgement on points 1–9:
>
> 1. **Lock and lifecycle:** I found no panel mutex guard held across an await, including temporary guards in `watch`, early returns in `start`, and the pump loop. Launch failures and installation errors release their claims. Stop and End during Starting return false; they do not cancel startup. Phase correctness nevertheless fails through P58-C1/C2, and P58-C6 can wedge Running. I found no ordinary error path permanently stranding Starting, Stopping, or Ending.
>
> 2. **C1:** Subscribe-before-read, post-launch recheck, the store read under the panel lock, unused-launch shutdown, subscription transfer to the watcher, and required key-plus-`KeyUse` acquisition are present. Coordination with configuration mutation remains incomplete: P58-C3.
>
> 3. **C2:** Messages during an established Stopping phase are refused without awaiting child shutdown. End can reach a stalled prompt write. The tests target those cases, although the End test establishes completion within ten seconds, not “at once.” They do not cover P58-C2’s admission/submission race.
>
> 4. **C3/C4/C7 protocol:** Publication and snapshot reads share the panel lock; completed rows and the cursor are consistent. The model handles ordinary gaps, held-event deduplication, older conversations, and ended transcripts correctly when IDs are strictly increasing. The offline `app.js` harness confirmed fetch retry, snapshot loading on every open, and reset/reconnect recovery. P58-C1 and P58-C4 prevent accepting the complete protocol guarantee.
>
> 5. **C5:** The idle predicate and end claim now share admission’s lock. That original race is fixed. The 20-try test provides useful invariant coverage, but cannot compensate for an incorrectly restored Idle phase such as P58-C1.
>
> 6. **C6:** The latch correctly covers shutdown already inside `stop_child`; `drop_stopped` and `claim_end` consult it. It does not cover terminal decisions followed by awaited work before `stop_child`: P58-C5. The session-level test checks the latch after shutdown, rather than during that interval.
>
> 7. **C8:** The revised test removes the oversized-final-row confound. A passing run demonstrates backlog-driven reset before completion and an unaffected draining subscriber. It remains scheduling- and host-buffer-dependent: one-millisecond producer pacing does not guarantee that the draining connection gets scheduled before its queue fills. Deterministic drain coordination would improve reliability; the existing hub unit test supplies useful deterministic coverage.
>
> 8. **C9:** Counting assistant `message_end` events, summing available `usage.totalTokens`, resetting at settlement, and explicitly reporting missing usage match the documented convention. The integration test covers one request with and without usage; multi-request aggregation is inspected rather than exercised by that test.
>
> 9. **New issues and mutation evidence:** P58-C4 is a newly introduced protocol assumption; P58-C1/C2 expose incomplete coordination between panel and session state. **Scheduling hooks are warranted** for the two disclosed surviving mutants and the interleavings above. Transparent disclosure is good, but these are central correctness boundaries. The response matrix’s “Resolved” claims for C1, C2, C4, and C6 are too broad. I could inspect the accounting narrative, but did not independently reproduce its mutation totals.
>
> **Verification:** Reviewed `630757d..55c2c6b`, P57 Parts 1–2, requirements, updated design/plan sections, and supporting session, settings, store, and SSE code. All eight Node tests, both JavaScript syntax checks, and `git diff --check` passed. Additional in-memory SQLite/Node checks reproduced conversation-ID reuse failures; an offline mocked `app.js` harness verified ordinary retry/reconnect/reset behavior. Cargo is absent, so Rust tests, clippy, formatting, and mutation results were not independently rerun. Rust concurrency findings are code-derived interleavings. No repository changes, network requests, real Pi execution, or prohibited-directory reads were made.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P58-C1 | A previous run's settlement could mark a newer run idle | Stop no longer restores idle. Only the pump does, when it passes on the end of the run the panel is waiting on: `Settled` or `NotStarted` for that run number, or the session stopping. Until then the phase stays `stopping` and a message is refused. A running phase always has its prompt queued ahead of the Stop (C2), so one of those ends comes. The panel keeps the admitted run's number, and the pump's end must match it. | `stopped_run_ends_before_the_next_is_admitted`: a gate holds the pump's settlement. Stop returns, the phase is `stopping` and a message gets 409. Once the gate opens the phase is `idle`; the next held run stays `running`. | Resolved |
| P58-C2 | Stop could overtake an admitted message | `Session::submit` admits and queues the prompt synchronously and gives the run its number. `send` is `submit`, then waiting for the write. The panel calls `submit` inside admission, under its lock, so a Stop claimed afterwards is behind the prompt in the session's commands. No window remains between admission and submission, so there is nothing to place a Stop in; the order is shown at the session. | `stop_after_submit_aborts_that_run` (`ud-assistant`): `submit`, then Stop at once. The fake sees `prompt` then `abort`, and run 1 settles aborted. | Closed by construction |
| P58-C3 | Saves were not serialized with admission | Every revision is committed under the key store's lock (`save_settings`, `configure`, `replace_key`, `delete_key`, `retry`). Admission now takes that lock inside the panel's, in that order everywhere, then rechecks the subscription and the store, queues the prompt and records the message. A start holds both locks from its recheck through admission, and the watcher gets the original subscription. Nothing else takes the panel's lock under the key store's. | `revision_before_admission_refused`: gates hold the message after its configuration read and hold the watcher while a revision is saved; the result is 409 *…settings changed…*, the prompt never sent, then the watcher ends the session. `revision_before_install_refused`: a gate holds a start after its launch; the result is 409, no conversation, the launch torn down. | Resolved |
| P58-C4 | Reused conversation ids broke recovery | A new conversation is announced with a `conversation` event, under the panel's lock, before its first row. The browser starts a new list on that event whatever the number. It ignores any other conversation's events by equality, not by order. The schema is unchanged. | Node: `conversation numbers reused after removal are still a new conversation`, from 8 to 1 and from 1 to 1. `sse_redacts_split_secret` checks that the announcement precedes the first row and that sequence numbers are consecutive. | Resolved |
| P58-C5 | Some stop decisions were latched late | `decide` latches the reason where it is chosen: before the abort a protocol failure calls for, and at the start of giving up on a prompt's response. `stop_child` keeps the first reason. | `end_not_held_up_by_protocol_abort` asserts `protocol_queued` while the abort is stuck. `giving_up_decides_the_stop`. `end_during_protocol_abort_keeps_its_reason` (web): End returns `ended: false`, and the reason is `protocol_queued`. | Resolved |
| P58-C6 | A failed busy notice could leave `running` set | The branch is gone in practice: `submit` refuses a busy session synchronously, before any row or phase change. In the defensive branch left for a busy reply after submission, the phase is restored first; the notice's failure is logged. | No fault-injection hook was added; the remaining branch is not reachable through `submit`. | Resolved |

*Corrected in P59* ([astra-p59.md](astra-p59.md)): C1 and C4 were not
fully resolved here. A Stop claimed before its run ended by itself could
still reach the session after the next run started (P59-C1). An ended
session's late output could reach a newer conversation once old ones were
removed, because ids could be reused (P59-C2).

**Scheduling hooks.** As P58 asked, the panel has test gates (`Gates`,
hidden from the API): before a message's claim, before a start keeps its
launch, before the watcher ends a session for a revision, and before the
pump passes on a settlement or a stop. An open gate costs one atomic load.
The two mutants P57 could not test are now detected:
- *admission not rechecked*: `revision_before_admission_refused`.
- *any pump frees the panel*: `old_session_stop_leaves_the_new_one`.

**Mutation checks.** Each was run against the changed code, one at a time.
- **Totals:** 37 single mutations (six on `panel.js`, run with Node) and two two-layer checks. 34 single mutations are detected; 3 survive, and all are second layers.
- **Added for P58, detected:**
  - *stop restores idle*: `stopped_run_ends_before_the_next_is_admitted`.
  - *conversation not announced*: `sse_redacts_split_secret`.
  - *protocol stop decided late*: `end_not_held_up_by_protocol_abort`.
  - *giving up decided late*: `giving_up_decides_the_stop`.
  - *conversation not announced* (Node).
- **Surviving, second layers:**
  - *Run not matched.* Readmission waits for the pump to pass on the old run's end, so no old settlement can reach a newer run. The match is the second layer, and that order can no longer be produced.
  - *End records over a self-stop* and *stopped session kept.* Each is one of two layers; removing both is detected.

**Verification.** On the build host: `cargo test --workspace`: 813
passed, 11 ignored; clippy with `-D warnings` clean; `cargo fmt --check` and
`git diff --check` clean. The panel model's 9 Node tests and the
extension's 6 pass. The 9 real-Pi tests passed again with Pi 1.4.0 in a
loopback-only namespace with a synthetic key.
