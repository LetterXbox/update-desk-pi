# GPT-6 Astra review P217: Task 28 Part C, fixes for review P215

- **Review:** GPT-6 Astra, round P217 (2026-11-08), in its own worktree,
  of `git diff 75fd23c..2849a57`: the answers to P215, made by Opus 5.5
  through a helper session: saved keys refused in tool-call ids in both
  sockets, the step guard armed at submission, queued calls answered
  when their step closes, a `needs_approval` report or a removal or
  reboot refusal stopping the fix prompts, and a fresh Pi session given
  the item's context. Code read only; the reviewer did not compile or
  run the tests.
- **Verdict:** **accepted**, with no findings and non-blocking notes.
  P215-C1 to C5 were found closed. This closes Task 28 Part C's first
  slice. No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes. Line numbers
refer to `2849a57`.

---

## Part 1 — Review text (P217)

> **ACCEPTED**
>
> Reviewed `git diff 75fd23c..2849a57` and P215 Part 2. All five P215 findings are closed. No new blocking defects or P217-C findings. References below are relative to `update-desk/`, at `2849a57`.
>
> 1. **P215-C1 — Closed.** Both sockets check the decoded request ID before dispatch or enqueueing. JSON-escaped keys are covered. Ordinary IDs retain their original value and behavior; `contains_secret` matches saved keys, not merely key-shaped strings.\
>    References: crates/ud-assistant/src/update_tools.rs:411; crates/ud-assistant/src/tools.rs:436; crates/ud-assistant/tests/step_next.rs:359.
>
> 2. **P215-C2 — Closed.** Submission and guard arming have no intervening await. Cancellation during `written()` therefore schedules the targeted abort. The session preserves prompt-before-abort ordering, and a delayed abort cannot stop a newer run.\
>    References: crates/ud-assistant/src/update_driver.rs:301; crates/ud-assistant/src/update_driver.rs:165; crates/ud-assistant/src/session.rs:243; crates/ud-assistant/src/session.rs:440.
>
> 3. **P215-C3 — Closed.** The watch checks the current value before waiting, so closure between admission and subscription is observed. Discarded calls cannot execute. A handler can retain an old step number and enqueue after the discard pass, but `answer` rejects that number before any `RunTools` operation. Calls arriving while the gate is closed are refused immediately. A completed answer may win the biased select; that does not execute additional work.\
>    References: crates/ud-assistant/src/update_tools.rs:108; crates/ud-assistant/src/update_tools.rs:421; crates/ud-assistant/src/update_tools.rs:443; crates/ud-assistant/src/update_driver.rs:285; crates/ud-assistant/src/update_driver.rs:606.
>
> 4. **P215-C4 — Closed.** Reports and both wrapper-refusal shapes set the item-specific suppression state. Pi can deliberately suppress fixes, potentially leading to restore **if independent verification continues to fail**. It cannot force restoration of an item that verifies, authorize a reboot/removal, choose restore commands, or bypass restoration verification and quarantine. The current step retains its existing permissions; the flag grants nothing.\
>    References: crates/ud-assistant/src/update_driver.rs:559; crates/ud-assistant/src/update_driver.rs:620; crates/ud-assistant/src/update_driver.rs:663; crates/ud-assistant/src/update_driver.rs:710; crates/ud-exec/src/run.rs:2074; crates/ud-exec/src/run.rs:2086.
>
> 5. **P215-C5 — Closed.** A replacement conversation receives the same item context and machine card sections already supplied to the original update conversation. No credential configuration, signing material, other-item history or additional operational context is introduced. The stopping-session check addresses the stated race: `stop_child` records its stopping reason before teardown can close the tool socket. Replacement waits for the old session to end.\
>    References: crates/ud-assistant/src/update_driver.rs:251; crates/ud-assistant/src/update_driver.rs:367; crates/ud-assistant/src/update_driver.rs:455; crates/ud-assistant/src/session.rs:834.
>
> Non-blocking notes:
>
> - **Designer’s calls are sound.** The three refusal codes specifically identify removal/reboot conditions, while other refusals remain available for repair. Appending context preserves the item-first prompt format. Answering on closure and draining before reopening is safe because step-number validation handles late enqueueing.
> - **Tests provide relevant coverage on inspection.** The cancellation test checks abort ordering before `finish`, preventing cleanup from masking the original bug. Its fixed 1.5-second/5-second timing remains scheduler-sensitive; explicit submission/release synchronization would strengthen it. The restart test checks replacement context and successful recovery, but does not deterministically force the socket-closed/`Stopped`-not-yet-published interval. References: crates/ud-assistant/tests/pi_update.rs:1420; crates/ud-assistant/tests/pi_update.rs:788.
> - **Bound the queue-test setup wait.** At crates/ud-assistant/tests/update_tools.rs:356, a future regression that prevents one request from enqueueing could hang before the existing response timeouts apply. An outer timeout would improve failure reporting.
> - No additional regression was found in existing assistant modes or Parts A and B. The fixture’s new refusal map defaults empty. DESIGN and PLAN agree with these fixes. No private operational material was found in the additions. P216’s dispatch, startup and batch-page findings remain outside this verdict; reported test passes were not independently reproduced.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5)

The review is accepted as written.

| Note | Response | Where |
|---|---|---|
| The cancellation test's fixed timings are scheduler-sensitive; the restart test does not force the socket-closed interval | Noted for the next change to those tests. | — |
| Bound the queue test's setup wait with an outer timeout | Noted for the next change to that test. | — |
| Designer's calls; no regression | No change. | — |

### Notes

- **Task 28 Part C's first slice is closed**, after rounds P215 and P217. Part C2's fixes for P216 and the Stop batch control of owner decision 47 are in progress, and Part B2 remains.
- This change touches documentation only, so the P215 verification stands: 2137 passed, 0 failed, 15 ignored; all 310 root-ns tests passed.
