# GPT-6 Astra review P59: Task 19 re-review

- **Review:** GPT-6 Astra, round P59 (2026-10-28), of the P58 fixes to
  Task 19 (`git diff 55c2c6b..a00ced9`), in its own worktree.
- **Verdict:** changes requested: 2 Major (C1, C2).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths and line breaks
are written as backslashes.

---

## Part 1 — Review text (P59)

> **CHANGES REQUESTED**
>
> 1. **P59-C1 — Major — A delayed Stop can abort the next run.**\
>    [assistant.rs:759](update-desk/crates/ud-web/src/assistant.rs:759)
>
>    `stop_run` marks the panel Stopping, releases its lock, then queues `session.stop()`. Between those steps, run 1 can settle naturally. The pump restores Idle, another request submits run 2, and the delayed Stop then reaches the driver and aborts run 2. Matching settlement to the admitted run does not prevent this.
>
>    **Fix:** synchronously enqueue Stop under the panel lock, or carry the intended run number in Stop and ignore it once that run has ended. Add a deterministic test that pauses Stop after its panel claim, settles run 1, and attempts run 2 before releasing Stop.
>
> 2. **P59-C2 — Major — Reused conversation IDs let an old pump end the new conversation.**\
>    [assistant.rs:953](update-desk/crates/ud-web/src/assistant.rs:953)
>
>    Hold an old session at `PUMP_STOPPED`, after owner End has recorded its conversation’s end. Let that conversation become retention-eligible, then start another session. Pruning can delete the old row and reuse its ID. Releasing the old pump calls `end_conversation` on the **new** conversation, records the old shutdown notice, and revokes the new launch’s delegations. The subsequent `live_is(id)` check protects only panel phase; it occurs after the database mutation. Other delayed old events can likewise contaminate the transcript, and browser equality accepts them.
>
>    This can be forced with short configured retention or an advanced test clock.
>
>    **Fix:** preserve a non-reused conversation identity across persistence and events, or validate the launch/generation on every pump write and exclude conversations with outstanding pumps from pruning. Extend the old-session test to force pruning and ID reuse.
>
> Judgement on points 1–8:
>
> 1. **Lock order:** I found no ops-to-panel acquisition path. Settings handlers release ops before their response view; `current_key` releases it before claiming the panel; conntest `test_key` releases it before launch; the watcher takes no ops guard. However, admission now holds the panel mutex while waiting for ops. Ops encompasses synchronous credential reads/writes, reconciliation and database work, so slow storage can delay Stop, End, snapshots and pumping. There is no bounded lock-wait guarantee.
>
> 2. **Revision serialization:** The production web revision-writing paths inspected—including settings saves, configure, replacement, deletion and retry settlement—hold `exclusive()`. Admission’s final check and submission therefore serialize with those commits. This is a caller-enforced convention, not an invariant enforced by `Store::save_config` itself.
>
> 3. **Submission and numbering:** The original P58-C2 admission-to-submission window is closed. Busy/full/closed refusals occur before number allocation; accepted commands carry their allocated number into the driver. An accepted command lost during shutdown can leave a number unused without confusing subsequent attribution. Stop ordering remains incomplete in the opposite direction: P59-C1.
>
> 4. **Stopping completion:** I found no ordinary new permanent Stopping path. Stop during prompt writing proceeds to abort/settlement, or write failure produces `Stopped`. While awaiting the prompt response, rejection produces `NotStarted`; accepted work produces `Settled`; protocol errors, disconnects and abort timeouts produce `Stopped`. Uncertainty eventually stops the session; End interrupts the relevant waits. A naturally completed run also supplies its end event, but can reopen admission before the pending Stop is queued.
>
> 5. **Announcement/browser:** Announcement precedes disclosure and admission under the snapshot lock. Snapshot cursor deduplication correctly handles announcements already reflected in a snapshot; subsequent announcements reset rows even for equal or lower IDs. The schema is unchanged. These changes fix ordinary reuse, but do not distinguish delayed events from a previous incarnation: P59-C2.
>
> 6. **Gates:** All five gate waits occur outside the panel and ops locks. Default operation costs one atomic load. After any gate is closed, `any` remains true, so later passes use the mutex/watch path even after reopening. Cancellation while waiting also leaves the waiter count incremented; the current tests do not exercise that case.
>
> 7. **Tests:** Revision-before-claim/install and held-settlement tests force their central orders. The submit-before-Stop test establishes command order directly. The old-pump test forces delayed delivery, but its final 200 ms sleep does not prove consumption. Protocol-abort tests likewise depend on 300 ms timing. Neither finding above is covered; use explicit post-consumption acknowledgement and the additional interleavings described above.
>
> 8. **Claims and documentation:** P58-C3 and C5 are substantively addressed; C6’s defensive restoration now precedes the fallible notice, and Busy-after-submit appears unreachable through normal admission. The “second layer” explanation for the three surviving mutants is plausible from inspection, but does not establish complete lifecycle correctness. The P57 correction is useful; P58’s resolution claims and PLAN completion need qualification for the remaining findings.
>
> **Verification:** Reviewed `55c2c6b..a00ced9`, the P58 response/mutation accounting, requirements, documentation changes, and supporting session/settings/store code. All **9 panel Node tests and 6 extension tests passed**; both JavaScript syntax checks and scoped `git diff --check` passed. **Cargo is absent**, so Rust tests, clippy, formatting, mutation totals and the author’s real-Pi results were not independently verified. Findings are code-derived interleavings. No repository changes, network requests, real Pi execution or prohibited-directory reads were made.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P59-C1 | A delayed Stop could abort the next run | Stop names the run it was claimed for. `Session::stop_run(run)` sends `Cmd::Stop(Some(run))`. If the driver takes it after that run ended, nothing is aborted and the Stop is answered: in the main loop, when the active run differs or none is active, and while another run's prompt is being written. Untargeted `stop()` behaves as before. The panel's Stop passes the admitted run's number. | `late_stop_does_not_abort_the_next_run` (web): a gate holds Stop after its claim while run 1 ends by itself and run 2 is admitted. Released, the Stop aborts nothing and run 2 replies. `late_stop_for_an_ended_run_stops_nothing` and `stop_for_another_run_during_a_prompt_write_stops_nothing` (session). | Resolved |
| P59-C2 | Reused conversation ids let an old pump end the new conversation | Retention never removes the newest conversation. SQLite numbers a new row one past the largest it holds, so while the largest stays, ids only grow and are never reused. A late writer holding an old id can only reach that conversation, possibly already removed, and never a newer one; the browser's equality check then holds too. The schema is unchanged. | `pruning_never_reuses_ids` (store): with everything prunable, each new conversation's id is above the last. `old_session_stop_leaves_the_new_one` now prunes everything ended (retention −1 s) as the new session starts. The new id is above the old one, and once the old pump is done (a `PUMP_DONE` gate acknowledges it) the new conversation is open and has no end notice. | Resolved |

**Other remarks.**
- *Lock order and waiting:* admission holds the panel's lock while it waits for the key store's. That is now stated in DESIGN as a brief wait, not a bounded one.
- *Gates:* `any` staying set after a gate opens costs only tests. A cancelled wait now counts itself out (a drop guard).
- *The old-pump test* no longer sleeps; it waits for `PUMP_DONE`.
- *The protocol-abort tests* still rely on the fake's 3 s stall outlasting a 300 ms pause.
- *Records:* P58's matrix has a "Corrected in P59" note for C1 and C4.

**Mutation checks.** Each was run against the changed code, one at a time.
- **Totals:** 42 single mutations (six on `panel.js`, run with Node) and two two-layer checks. 39 single mutations are detected, and both two-layer checks are.
- **Added for P59, all detected:**
  - *stop not targeted*: `late_stop_does_not_abort_the_next_run`.
  - *session ignores the target*: `late_stop_for_an_ended_run_stops_nothing`.
  - *stale Stop during a prompt write*: `stop_for_another_run_during_a_prompt_write_stops_nothing`.
  - *newest conversation pruned*, in the store: `pruning_never_reuses_ids`.
  - *newest conversation pruned*, in the web tests: `old_session_stop_leaves_the_new_one`.
- **Surviving, the same three as in P58, each a second layer:**
  - *run not matched*;
  - *end records over a self-stop*;
  - *stopped session kept*.

**Verification.** On the build host: `cargo test --workspace`: 817
passed, 11 ignored; clippy with `-D warnings` clean; `cargo fmt --check` and
`git diff --check` clean. The panel model's 9 Node tests and the
extension's 6 pass. The 9 real-Pi tests passed again with Pi 1.4.0 in a
loopback-only namespace with a synthetic key.
