# GPT-6 Astra review P236: Task 28 Part B2d, fixes for review P235

- **Review:** GPT-6 Astra, round P236 (2026-11-09), in its own worktree,
  of `git diff ce401fa..82b8163`: the answer to P235, made by Opus 5.5
  through a helper session.
  - On a ticked host a refusal falls back only on the normal refusal
    exit, and a match confirms only on the normal finish.
  - A run's label is rebuilt from the legacy record when the new key is
    absent.
  - Code read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with one finding and non-blocking
  notes. P236-C1 is medium. No private operational material was found.
- **Responses:** Opus 5.5, through a helper session, in the commit that
  adds this file. The coordinator directed the answer: a stated rule and
  tests, with no change to what the release wrapper does.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`82b8163`.

---

## Part 1 — Review text (P236)

> **CHANGES REQUIRED**
>
> Reviewed `ce401fa..82b8163`. P235-C2 is closed. P235-C1’s original route is blocked, but a wrapper-failure route remains.
>
> 1. **P236-C1 — Medium: failure of `record-result` still permits fallback.**
>
>    `unit_exited` checks the main process’s result captured by `ExecStopPost`; it does not establish that `record-result` itself succeeded.
>
>    Concrete benign-failure route:
>    - `path-read` writes an allowed refusal and exits 1.
>    - `record-result` captures `exit-code / exited / 1`, sets `Phase::Ended`, and writes the state (update-desk/crates/ud-root/src/lib.rs:735).
>    - The state replacement renames successfully, but directory synchronization fails. The new state remains readable, while `record-result` exits 9 (update-desk/crates/ud-root/src/state.rs:245, update-desk/crates/ud-root/src/state.rs:452, update-desk/crates/ud-root/src/lib.rs:134).
>    - A subsequent `status` accepts that stored `Ended` record once the unit is gone. “Gone” includes a failed unit with an empty control group; no post-command result is checked (update-desk/crates/ud-root/src/lib.rs:498, update-desk/crates/ud-root/src/systemd.rs:152).
>    - The sealed answer therefore still satisfies `unit_exited(r, "1")`, and the ticked host falls back despite the wrapper failure (update-desk/crates/ud-exec/src/run.rs:1631).
>
>    This requires an ordinary synchronization failure, not a timing race or forged answer. Establish or reconcile successful result publication before treating the stored main-process result as sufficient. Add coverage for failure after the result-state rename; the new test only changes the main step’s exit.
>
> **Non-blocking notes**
>
> - **Result provenance and mapping:** the result comes from the authenticated sealed reply, not command output or the account’s transport exit. Its fields are systemd’s `SERVICE_RESULT`, `EXIT_CODE` and `EXIT_STATUS`, captured by `ExecStopPost`; `"exited"` is correct here, rather than numeric `ExecMainCode`. The predicates reject main-process timeouts, signals and exit 9. The matching-record check supplements `verb_ok` correctly.
> - **C2 closed:** the fallback query is read-only, constrained to the same `run_id` and `STEP_BACKUP`, and requires a non-empty legacy array. For records produced by the old desk, reconstruction matches its label and reason formatting. Current labels take precedence, and `labelled_in` avoids appending an identical label twice.
> - The documentation corrections are consistent. No additional regression or private operational material was found in the reviewed diff. Control-channel withholding, delay and replay remain the accepted Task 28b residuals.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5, through a helper session)

| Finding | Response | Where |
|---|---|---|
| P236-C1 failure of `record-result` still permits fallback | **Answered by a stated rule, not a wrapper change** (the coordinator's call). In this route the record is true, and only its durability failed. Before a crash, `status` serves systemd's own record of the main step. After one, the state can only revert to the earlier record, with no result, which ends uncertain. On a ticked host the owner has already accepted that the account can force a refusal (decision 50), and on an unticked host a refusal fails anyway. DESIGN now states the rule exactly: the fallback, and a confirmation, rest on the main step's sealed result, its exit and its outcome. A later failure of the result record to become durable is not a failure of the read. | DESIGN 14.5 *As built (PLAN Task 28 review P235)*, PLAN *Review P236* |

### What was confirmed in the code

1. **The record is true.** `record-result` stores exactly the three variables systemd passed it (`ResultRecord::valid` checks them), in the one record it writes. It holds the request's lock throughout: the temporary file is synced and then renamed in. Nothing else can write the state between the rename and the failed directory sync.
2. **A reverted state ends uncertain.** After a crash before the sync lands, the state can only be the earlier *started* or *launching* record, with no result. With the unit gone, `status` derives *interrupted*, and the follower turns *interrupted* into uncertain. That is never a fallback or a confirmation.

### Tests

- **Root-ns, against the real wrapper:**
  - `path-read` refuses a network file system and exits 1;
  - `record-result`'s directory sync then fails, and it exits 9;
  - `status` answers *ended*, with `exit-code`, `exited`, 1 and the refusal, sealed;
  - with the state file put back to its earlier content, `status` reads *interrupted*.
- **Run:**
  - with that record, a ticked host falls back with the label, and an unticked host ends *not started: backup failed*;
  - a reverted request (*interrupted*) makes the run uncertain on both.

### Notes

- **A test-only fault:** no directory-sync fault existed for `record-result`. A test-only one was added, `/hook/fail-state-write`, by routing `state::write` through `replace_with`, so only a `test-hooks` build can set it. Release behaviour is unchanged. The source changed, so the release builds and marker scans were rerun: `ud-root` matched 66 patterns, the new hook path among them, with only the two production controls matching; `ud-xfer` passed too.
- Astra's non-blocking notes needed no change. The control-channel residuals stay with PLAN Task 28b.
- Verification, rerun by the coordinator on the build host:
  - `cargo test --locked --workspace --no-fail-fast`: 2311 passed, 0 failed, 19 ignored; all 327 root-ns tests passed;
  - fmt, workspace clippy (all targets) and `ud-root` clippy with and without hooks pass.
