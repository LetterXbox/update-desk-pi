# GPT-6 Astra review P204: Task 28 Part A, fixes for review P202

- **Review:** GPT-6 Astra, round P204 (2026-11-07), in its own worktree,
  of `git diff 33ae495..430ac85`: the answers to P202, made by Opus 5.5
  through a helper session: the ledger's running-row guard, the
  destination check, completion by control group and established
  process counts, ordered and confirmed reads, a bound on unresolved
  branches, drained and capped root output, and redaction before the
  cut. Code read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with three findings (P204-C1 to C3).
  P202-C1, C3, C4, C5 and C8 were found closed; C2, C6 and C7 remained
  incomplete. No private operational material was found.
- **Responses:** Opus 5.5 made the fixes, through a helper session, in
  the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`430ac85`.

---

## Part 1 — Review text (P204)

> **CHANGES REQUIRED**
>
> Reviewed `33ae495..430ac85` and P202 Part 2. P202-C1, C3, C4, C5 and C8 are closed on inspection; C2, C6 and C7 remain incomplete.
>
> 1. **P204-C1 — High: an empty output file can disappear without making root completion uncertain.**
>
>    References: update-desk/crates/ud-adapters/src/root_output.rs:269, update-desk/crates/ud-adapters/src/root_output.rs:304, update-desk/crates/ud-exec/src/commands.rs:1105, update-desk/crates/ud-exec/src/commands.rs:1126.
>
>    A running reply reports an existing, empty output file. This sets `reported` to `Some(0)` but leaves `received` empty. If the file subsequently disappears, the terminal reply’s missing output takes the “received is empty” branch without marking discontinuity or clearing the historical report. Draining finds nothing outstanding, and the missing-file check accepts `Some(0)`. The command finishes despite its required output file being missing.
>
>    **Suggested fix:** distinguish “no file observed yet” from “previously observed empty file,” and retain whether the latest requested observation found it. Require valid terminal output evidence for a started request. Add a running-empty-file → terminal-missing-file regression case. This leaves **P202-C7 open**.
>
> 2. **P204-C2 — Medium: the actual SSH identity remains outside destination validation.**
>
>    References: update-desk/crates/ud-exec/src/commands.rs:307, update-desk/crates/ud-exec/src/commands.rs:490, update-desk/crates/ud-store/src/runs.rs:483, update-desk/crates/ud-adapters/src/capability.rs:188.
>
>    Change only the identity file in `RunTarget.host`, keeping the clicked address, port, account and host id. `login_for` retains that identity, while validation compares the snapshot’s key id only with the enrolment record’s key id. Neither comparison establishes which credential dispatch will use. A different authorized key can therefore execute the command; SSH keys for one account can carry different restrictions or forced commands.
>
>    The documented “honest limit” identifies the gap but does not bind execution to the snapshotted login key.
>
>    **Suggested fix:** derive the selected login’s key id using the existing capability helper, include it in the validated destination, and compare it with the snapshot before command admission and pre-start sends. Test an identity-only substitution with synthetic keys. **P202-C2 is partially closed.**
>
> 3. **P204-C3 — Medium: the five-minute bound does not cover awaited transport calls or draining.**
>
>    References: update-desk/crates/ud-exec/src/commands.rs:1189, update-desk/crates/ud-exec/src/commands.rs:1213, update-desk/crates/ud-exec/src/commands.rs:1257, update-desk/crates/ud-exec/src/commands.rs:1116, update-desk/crates/ud-adapters/src/root.rs:1610.
>
>    `past` is calculated before awaiting the send. Root cancellation permits a **420-second** transport call. A cancellation that stalls until that timeout already exceeds five minutes; its error is then evaluated using the old `past=false`, allowing another cancellation attempt before uncertainty. Terminal draining likewise has a finite call-count bound but no shared elapsed-time bound.
>
>    **Suggested fix:** establish one absolute recovery deadline and apply its remaining time to sleeps, sends and output draining. Re-read time after awaits; do not start another operation after expiry. Add delayed-transport tests, including a stalled root cancellation. The original endless-poll scenarios are addressed, but **P202-C6’s stated five-minute guarantee is not closed**.
>
> Non-blocking notes:
>
> - **C1:** all unique keys of the five append-only tables in migration 0036 are guarded, including the partial indexes and integer primary keys. Editing the migration in place is acceptable under the stated condition that no released database has schema 36. The genuine schema-35 upgrade fixture checks elevated counters for all three rebuilt tables.
> - **C2:** address, port and SSH user are checked against the click. Recorded host-key consistency is checked; actual connection pinning remains the documented transport-caller contract. Part B must also bind the supplied installed-version future to the same validated login.
> - **C3–C5:** the new shell constructs are compatible with POSIX `/bin/sh`. Failed or unsupported `ps` enumeration remains inconclusive rather than becoming zero. The cgroup completion predicate matches the wrapper for loaded inactive/failed units; other load states are treated more conservatively. State-before-files ordering and the confirming read address C5.
> - **C6 after restart:** this diff does not establish the guarantee across restart. Recovery timestamps are local variables, and repeated admission returns `StillRunning` without restarting a follower. Crash handling is explicitly deferred to Part B, so this is an integration requirement rather than a separate scope-expanding blocker. Preserve persisted deadlines and Stop timestamps during that work.
> - **C7:** the drain cannot retry indefinitely under ordinary settings: successful rounds and cumulative failures are bounded separately. Its memory cap is 256 KiB. The empty-file case above remains uncovered.
> - **C8:** matching spans before cutting, character-boundary cuts and character-counted holdback protect saved secrets crossing the cut. I found no UTF-8 slicing defect. The new tests are ASCII-only; add multibyte secrets, encoded forms and cuts inside multibyte characters.
> - **API/design/tests:** deriving `claim_run`’s lock centrally and sharing the redactor are coherent. `SendTo` needs the credential binding above. DESIGN/PLAN otherwise describe the changes consistently, and the designer’s calls are reasonable. The real-script tests improve coverage, but stub `systemctl`; they do not establish actual systemd or BusyBox behavior. Reported test totals were not independently verified. I found no newly introduced private operational material.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5, through a helper session)

All three findings and the review's notes are accepted and fixed. DESIGN
14.5 *As built (PLAN Task 28 Part A)* records each change, and the
"honest limit" text there is removed. PLAN Task 28 has a *Review P204*
entry. Migration 0036 is still unreleased and is edited in place again.

| Finding | Response | Where |
|---|---|---|
| P204-C1 an empty output file can disappear without making root completion uncertain | The output log tells "no file seen yet" apart from "an empty file was seen". If a file was ever seen and a later answer has none, the output is marked discontinuous. The log also keeps whether the latest answer that asked for output found the file. A started root command is recorded as finished only if that answer found the file. | `ud-adapters/src/root_output.rs`, `ud-exec/src/commands.rs`, tests |
| P204-C2 the actual SSH identity is outside destination validation | The destination now includes the login's key id, derived by the existing capability helper. If it cannot be derived, the command is refused with no path in the message. The store compares it with the click snapshot at admission and before the pre-start checks send anything. | `ud-exec/src/commands.rs`, `ud-store/src/runs.rs`, `ud-exec/src/prestart.rs`, tests |
| P204-C3 the 5-minute bound does not cover awaited transport calls or draining | One absolute recovery deadline per command governs following, draining and root following. Every sleep, transport call and output read gets only the time left; root calls' 120 s and 420 s timeouts are cut to it. The clock is read again after every await, and nothing new starts after expiry. | `ud-exec/src/commands.rs`, `ud-adapters/src/root.rs`, tests |
| Note: multibyte secrets, encoded forms, cuts inside characters | Covered at the account output cut, the root output's chunk boundary and its limit. | tests |
| Note: bind Part B's installed-version read to the validated login | The pre-start read and verification's version reads use the checked login. | `ud-exec/src/prestart.rs`, `ud-exec/src/run.rs` |
| Note: the bound after a restart | The ledger keeps a recovery deadline that can only move earlier, enforced by trigger; a Stop counts from the run's stored time. Restarting followers after a desk restart is Part C's wiring. | `ud-store/src/migrations/0036_item_runs.sql`, `ud-store/src/runs.rs`, tests |
| Other notes (C1, C3–C5 closed; shell portability; the drain's bounds) | No change. | — |

### Notes

- **Designer's calls:**
  - a finished reading or terminal reply starts the recovery clock, so draining output gets at most the 5-minute grace;
  - a command first seen finished after its deadline plus grace is uncertain;
  - at the 256 KiB limit the log asks for no more output;
  - a Stop's stored time starts the bound;
  - a key id that cannot be derived refuses.
- **P203's low note** is also done here: the gate test's held commands get a 120 s probe timeout, above the gate's 10 s wait, and the gate checks up front that `/bin/sleep` accepts fractional durations.
- **Tests:** 11 tests were added:
  - the empty-then-missing output file, at both the unit and command level;
  - an identity-only substitution refused before anything is sent, with synthetic keys;
  - a stalled root cancellation, a slow drain and a stalled account stop, each cut to the bound, through a test transport that advances the desk's clock;
  - the recovery bound kept in the ledger;
  - the store's key check and forward-only bound;
  - multibyte and encoded secrets across cuts.

  One Part B test now exhausts its fix window with two shorter commands, since a single command seen finished long after admission is past its bound.

### Verification

The helper ran fmt, clippy and the privacy scan; all were clean. Opus 5.5 reran on the build host:
- fmt clean;
- `cargo test --locked --workspace --no-fail-fast`: 2046 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 310 root-ns tests passed.

A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
