# GPT-6.2 Astra review P344: issue A's second further fix (partial; to the owner)

- **Review:** GPT-6.2 Astra, round P344 (2026-11-23), a short round in its
  own checkout of HEAD `4763261`: the owner's second further fix for issue
  A's two P343 timing paths (`dd06cef`, with DESIGN, PLAN and P343 Part 2 in
  `38159ad`). Written by Opus 5.5 through helper sessions. Code read only.
- **Verdict:** issue A partial; Batch 4 held for the package deadline fix.
  - **P343 findings 1 and 2:** both closed while the desk clock advances
    normally. The C5 case supports closure of the early last look.
  - **Remaining path 1 (medium, a container-timing edge case):** a forward
    step of the desk's wall clock can move a look past the stored boundary
    early. It falls under the owner's stop rule.
  - **Remaining path 2 (medium, outside the stop rule):** a backward step of
    the wall clock during the final package read lets a late reply count.
    It applies to system runs with no containers too, and on Restore. The
    smallest fix is to measure elapsed time with the clock's monotonic
    reading as well, before evidence is accepted.
- **Unchanged:** B, C, D and the Compose 2.35.0 minimum keep their P340
  gates.

---

## Part 1 — Review text (P344)

> **Verdict — Issue A is partial.** The fix closes both P343 reproductions when the desk clock advances normally. A clock adjustment can still shorten the observation window or let late evidence count. The latter also affects system runs with no containers.
>
> | P343 finding | Result | Reason and evidence |
> |---|---|---|
> | 1. Final Compose look starts too early | **Partial** | Update and Restore pass the original window end to the same loop. Each look checks the saved identities, health and configured HTTP binding and response. A passing look repeats unless its **start** reached the boundary, and the package read follows. Both the boundary and the start use UTC wall time. `crates/ud-exec/src/run.rs:6148`, `:6193`, `:6200`, `:6388`, `:6426`, `:6487`, `:6501`, `:6537`, `:6544`, `:6607`, `:6624` |
> | 2. Reply after the deadline counts as evidence | **Partial** | The verdict now checks the time **after** awaiting each Compose look, Update’s entire chunked package read, and Restore’s covered-package read. Restore gets its own 20-second budget. These checks preserve command settlement and reject late replies unless the wall clock moves back during the read. `crates/ud-exec/src/run.rs:5094`, `:6544`, `:6571`, `:6608`, `:6620`, `:6644`, `:6648` |
>
> **Remaining paths**
>
> - **Medium — container-timing edge case under the stop rule.** At 95 elapsed seconds, after two passing samples, the desk clock steps forward 30 seconds. The next healthy look starts past the stored UTC boundary. With fast package reads, the run can pass before a restart at elapsed second 110. The desk obtains its timestamps from `now_utc()`. `crates/ud-exec/src/run.rs:1647`, `:6607`, `:6624`
> - **Medium — package evidence, outside the container stop rule.** On a system run with no Compose items, the final package query observes the expected state. Its successful reply arrives 25 elapsed seconds after the read started. If the desk clock stepped back 10 seconds during that wait, the verdict sees only 15 seconds and accepts the reply. Restore can likewise release quarantine. The smallest fix is to keep the UTC deadline for command admission and settlement, and also check elapsed time against the clock’s existing `monotonic()` value before accepting evidence. The same clock can enforce the 120-second minimum. A regression can advance elapsed time and independently adjust wall time using `TestClock::set_wall`. `crates/ud-core/src/clock.rs:9`, `:17`, `:47`, `crates/ud-exec/src/run.rs:6572`, `:6648`
>
> **Batch 4 acceptance — hold for the package deadline fix.** The implementer-reported C5 result supports closure of the original early-look scenario. The new late-reply tests advance both clocks together. This review was source-only at `4763261`. B retains its gate before the first real-server system-package update, C before the first real-server rollout, and both D paths before Stage 2 incident logins. The Compose 2.35.0 minimum and the forward-clock container case can stay at the first real-server container-enrolment gate. `crates/ud-exec/tests/run.rs:7449`, `:7470`, `docs/PLAN.md:16464`, `:16531`, `docs/reviews/astra-p343.md:63`

---

## Part 2 — The owner's decision

The owner chose **"Fix both, no new round"** (2026-11-23):

- One fix closes both remaining paths. The timing checks measure elapsed time
  with the clock's monotonic reading. That covers the two-minute boundary,
  each look's 20-second bound, and the deadline for accepting package
  evidence on Update and Restore. The UTC deadline stays for command
  admission and settlement.
- A regression test steps the wall clock independently of elapsed time, both
  forward and back, during the window and during the final package read.
- Astra then confirms only this fix, without an open search. Any further clock
  or timing edge case is deferred to before the first real-server
  system-package update, and Batch 4 is accepted.

---

## Part 3 — The implementer's response

- **Fix (Opus 5.5, `f2be3e0`):** remaining paths 1 and 2 are closed with
  one measure. On Update and Restore, the window's two minutes before the
  last compose look are monotonic elapsed time from the window's start.
  Each last look, the last chunk of Update's package re-read and Restore's
  covered re-read count as late if either clock says so: past the UTC
  deadline, or more than 20 seconds of monotonic elapsed time after the
  read started. Command admission, settlement and the ledger's records
  keep the UTC deadline. DESIGN 14.13 and 15.2.6 name the monotonic
  measure (`docs` commit after `f2be3e0`).
- **Tests:** four regressions move `TestClock` wall time apart from
  elapsed time. A forward wall step mid-window still needs 120 seconds of
  elapsed time before the last look counts, on Update and on Restore. A
  backward wall step during the final package read, with the reply taking
  25 seconds of elapsed time, leaves the run unconfirmed, on Update with
  no compose items and on Restore. Each fails on the code before the fix.
  The workspace on `f2be3e0`: 164 results, 2908 passed, 0 failed,
  24 ignored, 4 skipped; clippy and fmt clean; `release-check: ok`.
- **VM (test VM 1, on `f2be3e0`):** C1 updated, C5 failed at the boundary
  look and quarantined the host, A8 (system packages only) failed, then
  its Restore was confirmed, and A5 (system packages only) updated through
  Update's last package re-read. Each session rolled back before and
  after.
- **Not covered by a new test:** the compose look's own 20-second
  monotonic bound (a backward wall step during a last look). It uses the
  same check as the two package re-reads, which the backward-step tests
  cover; the brief's test list did not include it.
- **For Astra:** confirm this fix only. Further clock or timing edge cases
  are deferred to before the first real-server system-package update
  (Part 2).
