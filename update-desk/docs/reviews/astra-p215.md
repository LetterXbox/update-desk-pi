# GPT-6 Astra review P215: Task 28 Part C, first slice

- **Review:** GPT-6 Astra, round P215 (2026-11-07), in its own worktree,
  of `git diff e8b083c..204e948`: PLAN M8 Task 28 Part C's first slice,
  made by Opus 5.5 through a helper session. Pi's update launch mode
  with exactly three tools, the update tool socket, `PiDriver`, the
  desk's screen of host commands, and the short update and fix
  procedures, with Pi tests through a scripted loopback provider. Code
  read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with five findings (P215-C1 to C5)
  and non-blocking notes. The exact tool list, token and item checks
  were found sound, and no new removal or reboot route through the
  wrapper was found. No private operational material was found.
- **Responses:** Opus 5.5 made the fixes, through a helper session, in
  the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes. Line numbers
refer to `204e948`.

---

## Part 1 — Review text (P215)

> **CHANGES REQUIRED**
>
> Reviewed `e8b083c..204e948`. Paths below are relative to `update-desk/`.
>
> 1. **P215-C1 — Medium: saved-key checking excludes the tool-call ID.**\
>    References: crates/ud-assistant/src/update_tools.rs:361, crates/ud-assistant/src/update_tools.rs:366, crates/ud-exec/src/run.rs:1028, crates/ud-store/src/runs.rs:931.\
>    A request containing a saved key in `request_id`, with otherwise harmless arguments, passes the check. That ID reaches the command ledger and step record unchanged. Checking decoded `args` alone therefore does not uphold the stated “saved key never reaches the ledger or the record” guarantee.\
>    **Fix:** check the decoded request ID before enqueueing, alongside arguments. Add cases for literal and JSON-escaped keys in the ID, asserting that neither reaches the driver or storage.
>
> 2. **P215-C2 — Medium: cancellation during prompt submission misses the abort.**\
>    References: crates/ud-assistant/src/update_driver.rs:250, crates/ud-assistant/src/update_driver.rs:256, crates/ud-assistant/src/update_driver.rs:139, crates/ud-assistant/src/session.rs:202.\
>    `Session::send` queues the prompt before awaiting its write acknowledgement. Until that await finishes, `StepGuard.run` remains `None`. If Stop or the deadline drops the step during this interval, the gate closes but no abort is sent. The queued prompt can still start provider work after the desk has ended the step; cleanup waits for a later step or `finish`.\
>    **Fix:** use `Session::submit`, immediately arm the guard with `Submitted.run`, then await `written()`. Add a cancellation test covering this interval.
>
> 3. **P215-C3 — Medium: closing a step leaves queued socket calls waiting.**\
>    References: crates/ud-assistant/src/update_tools.rs:74, crates/ud-assistant/src/update_tools.rs:380, crates/ud-assistant/src/update_tools.rs:394, crates/ud-assistant/src/update_driver.rs:103.\
>    Closing `StepGate` changes only its stored number. Calls still queued in `Active.calls` retain their reply senders, so their HTTP handlers remain at `rx.await`. Unlike the call currently being answered, these calls are not dropped with the step future. They wait until another step drains them or the session is destroyed. A Pi run awaiting such a result can consequently require the abort timeout before settling.\
>    **Fix:** notify waiting handlers when their specific step closes and return `STEP_ENDED`; also drain or invalidate queued calls without executing them. Test closing a gate with queued calls while retaining the receiver—the existing test explicitly drops the call instead.
>
> 4. **P215-C4 — Medium: the prescribed approval-needed report does not suppress fixes.**\
>    References: assistant/prompts/update.md:16, crates/ud-assistant/src/update_driver.rs:502, crates/ud-assistant/src/update_driver.rs:533, crates/ud-assistant/src/update_driver.rs:566.\
>    Pi can follow the procedure exactly: recognize that a reboot is needed, avoid attempting it, and report `needs_approval`. That report never sets `needs_approval`, so failed verification prompts Pi for fixes again. Likewise, typed wrapper refusals returned through an ordinary verb do not set this state. Only screened host commands and the three explicitly named approval verbs do.\
>    **Fix:** make the report-only path suppress further fix prompts, and handle applicable typed removal/reboot refusals consistently. This must grant no authority and leave verification and restore decisions with the desk. Test report-only and wrapper-refusal cases separately.
>
> 5. **P215-C5 — Medium: a replacement Pi session receives an incomplete fix prompt.**\
>    References: crates/ud-assistant/src/update_driver.rs:219, crates/ud-assistant/src/update_driver.rs:228, crates/ud-assistant/src/update_driver.rs:359, assistant/prompts/fix-step.md:1.\
>    If startup fails or Pi exits, a later fix launches a fresh conversation. Its first prompt contains failures and previous call summaries, but no card, account, target, or installation method. Those details existed only in the lost update conversation; none of the three tools retrieves the card. The replacement Pi therefore lacks the information required to perform the intended fix.\
>    **Fix:** include the item context and card when a fix starts a fresh session, while retaining the short continuation prompt for an existing conversation. Add a restart-between-update-and-fix case.
>
> Non-blocking notes:
>
> - The exact tool-list comparison rejects missing, duplicate, and extra tools. Environment clearing and explicit mode assignment prevent inherited mode spoofing. Token authentication, item matching, and queued-call step tags appear sound apart from the lifecycle findings above.
> - DESIGN correctly describes the screen as a mistake-catcher. Account permissions and the wrapper remain the boundaries. I found no new removal/reboot bypass through the wrapper integration.
> - `effects`, one conversation per item, the 16 KiB output tail, and four queued calls are reasonable choices; the queue needs the closure fix above.
> - Static inspection found no additional regression in existing launch modes. Cargo.lock adds only existing workspace dependencies, and the fixture extraction retains the previous test functions. The two real-Pi tests remain explicitly ignored and deferred to C2.
> - I found no private operational material in the additions. C2’s declared deferrals and P214’s `commands/audit.rs` were not treated as findings.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5, through a helper session)

All five findings are accepted and fixed. DESIGN 14.5 *As built (Part
C)* records each change. PLAN Task 28 has a *Review P215* entry. The
procedures `update.md`, `update-step.md` and `fix-step.md` are unchanged;
a new `fix-context.md` is added.

| Finding | Response | Where |
|---|---|---|
| P215-C1 saved-key checking excludes the tool-call ID | The update socket checks the decoded `request_id` alongside the arguments, before anything is queued. The assistant-mode socket, whose `ud_step_next` consumes the id the same way, now applies the same check. | `ud-assistant/src/update_tools.rs`, `ud-assistant/src/tools.rs`, tests |
| P215-C2 cancellation during prompt submission misses the abort | The step uses `Session::submit`, arms the guard with `Submitted.run` at once, then awaits `written()`; a failed write disarms it. | `ud-assistant/src/update_driver.rs`, tests |
| P215-C3 closing a step leaves queued socket calls waiting | The step gate is a watch channel, and each waiting call races its answer against its step ending. Closing a step therefore answers its queued calls `STEP_ENDED` at once. Leftover calls are discarded before the next step opens, and none of them runs. | `ud-assistant/src/update_tools.rs`, `ud-assistant/src/update_driver.rs`, tests |
| P215-C4 the prescribed approval-needed report does not suppress fixes | A `needs_approval` report sets the approval-needed state, and so does a wrapper refusal of an ordinary root verb whose code is a removal or reboot refusal, in both refusal shapes. Fix attempts then return at once; nothing is granted, and the desk still verifies and restores. | `ud-assistant/src/update_driver.rs`, tests |
| P215-C5 a replacement Pi session receives an incomplete fix prompt | A fix that must launch Pi again sends the fix text followed by `fix-context.md`, with the account, the versions, the root note and the card. A fix in the same conversation keeps the short prompt. A session that is stopping, because its socket closed first, counts as stopped and is relaunched. | `ud-assistant/src/update_driver.rs`, `assistant/prompts/fix-context.md`, tests |
| Other notes (tool list, tokens and item checks sound; the screen as mistake-catcher; designer's calls; Cargo.lock) | No change. | — |

### Notes

- **Designer's calls:**
  - the removal and reboot refusals that stop fixes are `apt_removal`, `unit_reboot_action` and `unit_reboot_dependency`; other refusals are left to the fix attempts;
  - the context is appended after the fix text, so every prompt still starts with the item;
  - queued calls are answered when the step closes and discarded when the next one opens.
- **Tests:** ten were added:
  - a saved key in the tool-call id, at the router and through the socket, for both modes;
  - closing a step with its queued calls;
  - a waiting call seeing its step end;
  - recognising removal and reboot refusals;
  - a Stop while the prompt is written aborting the run;
  - a `needs_approval` report, and a wrapper removal refusal, each stopping the fix prompts;
  - a fix after Pi restarted receiving the item and its card.

  The two timing-dependent tests passed in five extra runs on their own.

### Verification

The helper ran fmt, clippy and the privacy scan; all were clean. Opus 5.5 reran on the build host:
- fmt clean;
- `cargo test --locked --workspace --no-fail-fast`: 2137 passed, 0 failed, 15 ignored (13 environment-gated tests and the two real-Pi tests deferred to the VM stage);
- all 310 root-ns tests passed.

A search of the changed and new files found no private host names, addresses, account names, thread ids or local paths.
