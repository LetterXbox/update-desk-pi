# GPT-6 Astra review P55: Task 18 re-review

- **Review:** GPT-6 Astra, round P55 (2026-10-28), of the P54 fix to
  Task 18 (`git diff 2e21da3..fd4d077`), in its own worktree.
- **Verdict:** changes requested: 1 Major (C1), 1 Minor (C2). P54-C1's
  scenario fixed.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths and line breaks
are written as backslashes.

---

## Part 1 — Review text (P55)

> **CHANGES REQUESTED**
>
> P54-C1’s specific scenario is fixed, but another deadline ordering still violates the missing-acknowledgement rule.
>
> 1. **P55-C1 — Major — the deadline discards other terminal acknowledgement failures.**\
>    [conntest.rs:295](update-desk/crates/ud-assistant/src/conntest.rs:295)
>
>    **Failure scenario, established by inspection:** the prompt is written, Pi exits without acknowledging it, and the session finishes shutdown with `Stopped(pi_exited)`. Before the connection-test task consumes that event, its deadline becomes ready. The biased deadline branch observes `Stopped`, so `unanswered` is false. `stop()` returns, and the drain discards `pi_exited` because it recognizes only `prompt_response_timeout`. The result is `timeout`, without the uncertainty/billing warning.
>
>    This ordering can also occur with an unacknowledged prompt terminated by a protocol failure. The ordinary event branch would correctly return `uncertain`.
>
>    **Suggested fix:** preserve authoritative prompt-acknowledgement information across terminal states and use it in deadline classification. Add a controlled scheduling regression where the session has already stopped without acknowledgement when the deadline branch runs. Preserve the acknowledged-settlement-followed-by-exit behavior.
>
> 2. **P55-C2 — Minor — the mutation record overstates the checks’ equivalence.**\
>    [astra-p54.md:57](update-desk/docs/reviews/astra-p54.md:57)
>
>    **Concrete counterexamples:** removing the event check fails when `Stopped(prompt_response_timeout)` is queued and the deadline wins: the state is already `Stopped`, so the state check cannot substitute.
>
>    Conversely, Stop from `Sending` enters `settle_after_abort`, which checks its abort deadline, **not `Sending.deadline`**. A prompt-response deadline passing during this wait does not itself invoke `uncertain()`. With no response or settlement, Stop ends with `stop_not_settled`; the initial `Sending` snapshot is what preserves uncertainty.
>
>    **Suggested fix:** describe the exact mutations, including whether “state-check removal” retains the original `Sending` check. Distinguish a surviving mutant caused by missing ordering coverage from equivalent behavior, and correct the blanket Stop/redundancy claim. The reported 21-run accounting is plausible, but I could not independently verify its script or results.
>
> The requested Stop ordering otherwise holds: once `uncertain()` owns shutdown, `stop_child` emits `Stopped(prompt_response_timeout)` before releasing waiters. A Stop still queued when the driver exits also completes only after that emission. An already-stopped timeout therefore remains discoverable by the drain.
>
> I found no path in these checks that marks a prompt acknowledged **before the deadline snapshot** as acknowledgement-uncertain. A response arriving afterward does not clear the snapshot, consistent with the deadline cutoff.
>
> Discarding assistant messages and settlement during the drain is consistent with the documented deadline-first policy. Discarding terminal failure information causes P55-C1. The new tests address the named P54 regression and normal settlement followed by exit, but do not force the already-stopped deadline ordering. PLAN’s narrow P54 completion statement is supported; the broader position-5 completion claim remains premature.
>
> **Verification:** inspected `git diff 2e21da3..HEAD`, the requested records, implementation and tests, plus RPC response handling and shutdown ordering. `git diff --check 2e21da3..HEAD` passed; the working tree remained clean. Cargo and rustc were absent from PATH, so tests, clippy and mutation results were not reproduced. No repository changes, real Pi execution, network requests or prohibited-directory reads occurred.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P55-C1 | The deadline discarded a stop that came without Pi's answer | The session now records whether Pi answered the prompt (`Session::answered`). The record is made when a response accepting or refusing the prompt is judged, in the main loop and while Stop waits, before anything that follows from it is reported. It is not made for a response that makes no sense, nor for one the session had already given up on. The test uses the record at a settlement, in place of P53's state-and-stop-reason check and its wait for the stop reason. It also uses it at the deadline, in place of both P54 checks. If the session has already stopped by itself when the deadline is seen, the deadline is set aside. Everything the session will report is then already queued, so it is read as if there were no deadline, and reading it cannot hold the deadline off. Pi exiting without answering is `uncertain` (*Pi stopped after the test message was sent*). A run that settled before Pi exited is still judged. | `deadline_after_the_session_stopped` and `deadline_before_the_session_stopped` go through `run_with_deadline_at` (doc-hidden). It holds the deadline until the session is in a given state, then makes the deadline ready at once. Held until `Stopped`: `exit_unanswered` (a new fake flag; `uncertain`), `exit_on_prompt` (`uncertain`), `settle_without_response` (*not acknowledged*), and settled then exited (success). Held until `Uncertain` (your P54 case), `Sending` (both *not acknowledged*) and `Running` (`timeout`). `answered_only_when_pi_answered_the_prompt` in `tests/session.rs` covers accepted, refused, answered during Stop, no response, `queued` and exit before any response. | Resolved |
| P55-C2 | The P54 record overstated the checks' equivalence | Agreed on both counterexamples. `astra-p54.md` now has a "Corrected in P55" note on its mutation checks. The "state check removed" mutation dropped only `Uncertain` and kept `Sending`; for `Uncertain` the stop-reason check is equivalent. The blanket claim was wrong for `Sending`, whose Stop ends with `stop_not_settled`. The "stop reason not read" mutant survived for lack of a test with the session already stopped at the deadline, not by equivalence. `astra-p53.md`'s note now says position 5 holds since this fix. | — | Resolved |

**Changed outcome.** If Pi exits during a run it accepted and the deadline
is seen only after that, the result was `timeout`. It is now `uncertain`,
as when the exit is read first.

**Left as is.** If Pi refuses the prompt and its refusal is still queued
when the deadline is seen, with Pi still running, the result is `timeout`
rather than `pi_start_failed`. The answer came, so the result is never
`uncertain`. This needs Pi to refuse at the moment the 60 s run out. A
refused prompt is otherwise `pi_start_failed`, now tested with the fake's
new `refuse_prompt` flag (`refused_prompt_is_pi_start_failed`).

*Corrected in P56* ([astra-p56.md](astra-p56.md)): two claims above were
too strong. The `Stopped` event is not always queued by the time the test
sees the state. It follows the state with nothing left to wait for, and
the channel then closes, which is what keeps the deadline from being held
off. And a refusal can lose to the deadline whenever the test is
scheduled late, not only at the moment the 60 s run out.

**Mutation checks.** Each mutation below was run against the changed
code, one at a time. A mutation that the named tests did not catch is
said to survive. The deadline and acknowledgement mutations are:
- *Deadline: unanswered is timeout* (`break if answered` → `break if
  true`): detected by `deadline_before_the_session_stopped`, `no_prompt_response_is_uncertain`.
- *Deadline: answered is uncertain* (`let answered = false`): detected by `deadline_before_the_session_stopped`, `deadline_not_held_off_by_events`, `timeout_aborts_then_shuts_down`.
- *Stopped session read as deadline* (the `Stopped` check disabled with
  `if false &&`): detected by `deadline_after_the_session_stopped`.
- *Stopped session always uncertain* (the `Stopped` check returns
  `uncertain` instead of reading what was queued): detected by `deadline_after_the_session_stopped`.
- *P55-C1 as reviewed* (the `Stopped` check removed, and `answered`
  replaced by P54's rule: answered unless `Sending` or `Uncertain`): detected by `deadline_after_the_session_stopped`.
- *P53-C2, released settlement judged* (`if !session.answered(run)` →
  `if false`): detected by `deadline_after_the_session_stopped`, `no_prompt_response_is_uncertain`.
- *Events before deadline* (the select's two arms swapped): detected by `deadline_not_held_off_by_events`.
- *Session: a response that makes no sense counts as answered*: detected by `answered_only_when_pi_answered_the_prompt`.
- *Session: answer not recorded* (main loop): detected by `answered_only_when_pi_answered_the_prompt`.
- *Session: answer during Stop not recorded*: detected by `answered_only_when_pi_answered_the_prompt`.

The first full run left three of these surviving: *Stopped session read
as deadline*, *Stopped session always uncertain* and *P55-C1 as
reviewed*. The held deadline had been set to the current time. A tokio
timer is rounded up to its next tick, so the events arm still went first,
and the tests did not produce the order they were written for. A held
deadline is now ready the first time it is looked at, and all three are
caught.

The script has 25 mutations. P54's 21 lose its four deadline mutations:
*unanswered at deadline is timeout*, the two single-check removals and
*both layers removed*. Eight are added: the first five and the last three
in the list above. *P53-C2* and *events before deadline* were rewritten
for the new code. In the final run, all 25 were detected.

**Verification.** On the build host: `cargo test --workspace`: 773
passed, 11 ignored; clippy with `-D warnings` clean; `cargo fmt --check` and
`git diff --check` clean. The 9 real-Pi tests passed again with Pi 1.4.0
in a loopback-only namespace with a synthetic key. The session change
reaches no TypeScript, so the Node tests were not rerun.
