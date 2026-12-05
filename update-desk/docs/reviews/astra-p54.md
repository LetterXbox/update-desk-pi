# GPT-6 Astra review P54: Task 18 re-review

- **Review:** GPT-6 Astra, round P54 (2026-10-28), of the P53 fixes to
  Task 18 (`git diff 04f6126..2e21da3`), in its own worktree.
- **Verdict:** changes requested: 1 Major (C1). P53-C1 and C3 resolved;
  P53-C2's buffered-settlement case fixed.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths.

---

## Part 1 — Review text (P54)

> **CHANGES REQUESTED**
>
> P53-C1 and C3 are resolved. P53-C2’s buffered-settlement failure is fixed, but a separate deadline path still violates position 5.
>
> 1. **P54-C1 — Major — the deadline can overwrite known acknowledgement uncertainty.**\
>    [conntest.rs:288](update-desk/crates/ud-assistant/src/conntest.rs:288)
>
>    The deadline branch recognizes an unanswered prompt only while the session is `Sending`. Once the prompt-response timeout changes it to `Uncertain`, that same branch reports `timeout`.
>
>    **Concrete scenario, established by inspection:** run the existing fake with `no_prompt_response,ignore_abort`, `response_timeout = 300 ms`, and the existing `short()` connection deadline of 400 ms. Around 300 ms, the session enters `Uncertain` and begins its bounded abort wait. At 400 ms, `unanswered` becomes false. `session.stop().await` eventually completes with `Stopped(prompt_response_timeout)`, but the connection test ignores that reason and returns `timeout`, without the missing-acknowledgement/billing warning.
>
>    **Suggested fix:** preserve uncertainty in the deadline branch, including `Uncertain` and a terminal `prompt_response_timeout` reason. Add a regression where the connection deadline falls during uncertainty handling. The P53 record’s assertion that position 5 now holds needs qualification until this passes.
>
> The new settlement check itself is sound for this single-prompt session. `set(Uncertain)` precedes every settlement emitted by `uncertain()`, and that path can subsequently become only `Stopped`. Consequently, an unacknowledged buffered settlement cannot bypass the check as success or `provider_error`. Conversely, after a genuinely acknowledged normal settlement, Pi exiting produces a different stop reason; the code still judges the completed run normally. It does not mistake `Stopped` alone for acknowledgement failure.
>
> The extra wait inherits the session’s bounded abort-write/response handling and subsequent shutdown. `stopped()` has no independent timeout, however: completion still depends on the existing process-reaping and cleanup path. It is not a separate hard wall-clock guarantee.
>
> The added tests directly cover the original defects: malformed field names and values, unacknowledged settlement with and without assistant text, timely acknowledgement after early events, and mixed-case URL schemes. They miss the deadline ordering above and do not explicitly exercise normal settlement followed immediately by exit. No log capture was added, but inspection supports the author’s explanation: `SecretJson` discards parsing errors without logging their contents, and request logging excludes bodies.
>
> The reported mutation accounting is consistent: 18 scripted mutations plus one manual C1 check explains PLAN’s 19. These checks target the original fixes, but do not establish the missing deadline case. DESIGN’s required uncertainty behavior remains appropriate; the implementation and P53 completion claim are not yet fully aligned.
>
> **Verification:** inspected `git diff 04f6126..HEAD`, the requested implementation, documentation and tests, and the RPC shutdown and logging paths. `git diff --check 04f6126..HEAD` passed; the working tree remained clean. Cargo and rustc were absent from PATH, so Rust tests, clippy and mutation results were not independently reproduced. No repository changes, real Pi execution, external network requests or prohibited-directory reads occurred.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P54-C1 | The deadline overwrote known acknowledgement uncertainty | The deadline branch has two checks. Before Stop, the prompt counts as unanswered while the session is `Sending` or `Uncertain`. After Stop returns, the session's queued events are read. Stop returns only once the session has stopped and reported why, so a `prompt_response_timeout` stop reason is always there to be read. It also makes the result `uncertain`, with the *not acknowledged in time* message. | `no_prompt_response_is_uncertain` adds your scenario: `no_prompt_response,ignore_abort`, a 300 ms response timeout and a 400 ms deadline. The result is `uncertain`, not acknowledged, torn down. | Resolved |
| Tests | A normal settlement followed at once by exit was not exercised | The fake gained `FAKE_PI_EXIT_AFTER_SETTLE`. | `success_requires_final_text_message`: a normal settlement and then exit is still a success. | Resolved |
| Records | P53 said position 5 held | `astra-p53.md` has a "Corrected in P54" note after that sentence. DESIGN 6.7's outcome table now says that a deadline reached while the session is giving up on the response is `uncertain`. | — | Resolved |

On the wait in `stopped()`: as you note, it is bounded by the session's
own deadlines and its shutdown ladder, not by a separate clock.
`launch` and the session's shutdown work the same way (Task 17).

**Mutation checks.** These ran against the changed code, and each
result is as stated:
- Deadline never unanswered: detected by `no_prompt_response_is_uncertain`.
- P54-C1, both checks removed: detected by `no_prompt_response_is_uncertain`.
- P54-C1, either check removed alone: survives, because the other still
  catches the case. The stop-reason check covers everything the state
  check does, since Stop returns only after the stop reason has been
  sent. The state check is kept anyway, as the case you named.

The script now has 21 mutations. All are detected except those two
single-check removals.

*Corrected in P55* ([astra-p55.md](astra-p55.md)): the two checks were
not equivalent. The "state check removed" mutation dropped only
`Uncertain` and kept `Sending`. For `Uncertain` the stop-reason check is
equivalent, since a session that is giving up always stops with
`prompt_response_timeout`. The claim was wrong for `Sending`: a Stop from
`Sending` waits on its own abort deadline and ends with
`stop_not_settled`, so only the state check caught that case. The "stop
reason not read" mutation survived because no test had the session
already stopped when the deadline was seen, not because the other check
covered it. Both checks were replaced in P55.

**Verification.** On the build host: `cargo test --workspace`: 769
passed, 11 ignored; clippy with `-D warnings` clean; `cargo fmt --check` and
`git diff --check` clean. The 9 real-Pi tests passed again with Pi 1.4.0
in a loopback-only namespace with a synthetic key.
