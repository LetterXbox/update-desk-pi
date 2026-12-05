# GPT-6 Astra review P56: Task 18 acceptance

- **Review:** GPT-6 Astra, round P56 (2026-10-28), of the P55 fix to
  Task 18 (`git diff fd4d077..afcb75a`), in its own worktree.
- **Verdict:** accepted. Two non-blocking Minors (C1, C2).
- **Responses:** Opus 5.5, in the commit that adds this file. Both Minors
  were fixed without another round.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths and line breaks
are written as backslashes.

---

## Part 1 — Review text (P56)

> **ACCEPTED.** P55-C1’s functional defect is fixed, and P55-C2’s correction is supported. Two non-blocking minor findings remain.
>
> 1. **P56-C1 — Minor — “everything is already queued” overstates the ordering.**\
>    [DESIGN.md:1628](update-desk/docs/DESIGN.md:1628)
>
>    On a multithread runtime, the connection test can observe `Stopped` after `stop_child` publishes that state but before it emits `SessionEvent::Stopped`. With an empty queue, `recv()` can therefore temporarily return Pending.
>
>    This does **not** establish a hang: cleanup has finished, the remaining publication path contains no await, and the driver subsequently exits and drops its sole event sender.
>
>    **Suggested fix:** correct DESIGN, the matching code comment and P55 response matrix to explain this actual guarantee rather than claiming every event is already queued.
>
> 2. **P56-C2 — Minor — the scheduling helper silently accepts a missed target state.**\
>    [conntest.rs:298](update-desk/crates/ud-assistant/src/conntest.rs:298)
>
>    If the observer misses transient `Uncertain` and resumes after the driver closes its watch channel in `Stopped`, `wait_for` returns an error. The helper ignores it and enables the deadline anyway. The uncertainty assertion can then pass through the already-stopped path without exercising the intended before-stop ordering.
>
>    **Suggested fix:** require `wait_for` to succeed, with an explicit failure message. This does not undermine the main P55 regression: `Stopped` is terminal and remains observable.
>
> Judgement on points 1–6:
>
> 1. **Acknowledgement authority:** sound for this connection test. Both response-judgement paths store before publishing their resulting run, settlement or refusal events. Channel synchronization and the atomic load preserve that ordering. `Protocol` does not store; `uncertain()` discards late responses without storing; Stop from `Sending` records valid responses in `settle_after_abort`. The deadline snapshot correctly remains unchanged by answers processed during Stop. This guarantees the session’s judged acknowledgement, not merely bytes already received by RPC.
>
> 2. **Stopped handling:** safe by inspection, with the publication-gap qualification in P56-C1. All `stop_child` callers terminate the driver after shutdown; no continuing producer can replenish the session-event queue indefinitely.
>
> 3. **Regression ordering:** the immediately-ready future plus biased selection forces the deadline arm before queued events in the stopped-session regressions. It removes the timer-rounding loophole. The transient-state coverage has the minor weakness in P56-C2.
>
> 4. **Position 5:** holds. `judge()` is reached only after a non-aborted settlement and a positive acknowledgement check. Released settlements without acknowledgement produce `uncertain`; acknowledged settlement followed by exit remains judgeable.
>
> 5. **Outcome choices:** acceptable. Accepted-but-unsettled exit becoming `uncertain` matches ordinary exit handling. A queued refusal losing to the deadline while the session remains alive is consistent with the retained deadline-first policy. However, this does not require refusal precisely at 60 seconds: delayed scheduling can also leave an earlier refusal queued.
>
> 6. **Records:** the P54 correction accurately distinguishes retaining `Sending` from removing `Uncertain`, and missing ordering coverage from equivalence. The P53 completion correction is now supported. Mutation accounting reconciles as **21 − 4 + 8 = 25**, with two existing mutations rewritten. The named assertions plausibly detect the described changes, but **“all 25 detected” remains author-reported**, not independently reproduced.
>
> **Verification:** inspected `git diff fd4d077..afcb75a`, REQUIREMENTS, the complete session driver, connection-test classification, relevant RPC shutdown/response handling, fake flags, regression tests and P53–P55 records. `git diff --check fd4d077..afcb75a` passed; the working tree remained clean. Cargo and rustc were absent from PATH, so tests, clippy and mutation runs could not be reproduced. No repository changes, real Pi execution, network requests or prohibited-directory reads occurred.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P56-C1 | "Everything is already queued" overstated the ordering | Agreed. DESIGN 6.7 and the comment in `drive` now state the actual guarantee. Once the state is `Stopped`, shutdown is over, the `Stopped` event follows with nothing left to wait for, and the channel then closes. `astra-p55.md` has a "Corrected in P56" note. | — (wording) | Resolved |
| P56-C2 | The held deadline accepted a missed state | `run_with_deadline_at` now asserts that the session reached the state, naming it if not. | The conntest suite passes with the assertion. | Resolved |
| Position 5 | A refusal can lose to the deadline whenever the test is scheduled late | Agreed. The "Corrected in P56" note in `astra-p55.md` says so. The outcome is unchanged: `timeout`, never `uncertain`, since the answer came. | — | Noted |

On "all 25 detected": the mutation runs were made on the build host by the
author's own script, which is kept outside the repository, so they remain
author-reported.

**Verification.** On the build host: `cargo test --workspace`: 773
passed, 11 ignored; clippy with `-D warnings` clean; `cargo fmt --check` and
`git diff --check` clean. Only `drive`'s test-only hold changed in code, so
the real-Pi tests and the mutation script were not rerun.
