# GPT-6 Astra review P224: Task 28 Part B2b, fixes for review P223

- **Review:** GPT-6 Astra, round P224 (2026-11-08), in its own worktree,
  of `git diff 5926994..7f7a10e`: the answer to P223, made by Opus 5.5
  through a helper session. After the hash check and before a health
  unit is stopped, the desk runs the verified account helper once as the
  account with an empty request and accepts only its exact answer. Code
  read only; the reviewer did not compile or run the tests.
- **Verdict:** **accepted**, with no findings and non-blocking notes.
  P223-C1 was found closed. This closes Part B2b's first slice. No
  private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`7f7a10e`.

---

## Part 1 — Review text (P224)

> **ACCEPTED**
>
> Reviewed `5926994..7f7a10e`. **P223-C1 is closed.** No blocking findings under the stated threat model. References below are into `7f7a10e`.
>
> - **Execution gates host changes.** All supported user-level backup routes pass through `desk_release` before the unit stop. Hash verification precedes the execution probe; either failure returns *not started* before backup or unit actions. See [run.rs:1747](update-desk/crates/ud-exec/src/run.rs:1747) and [run.rs:1942](update-desk/crates/ud-exec/src/run.rs:1942).
> - **The empty request makes no filesystem changes.** The real helper emits `ready`, encounters EOF while reading the initial message, emits `bad_message`, and exits 1. This returns before lock acquisition or path operations. Configuration only constructs the runtime-directory name; it does not create or open it. See [host.rs:189](update-desk/crates/ud-xfer/src/host.rs:189), [host.rs:1387](update-desk/crates/ud-xfer/src/host.rs:1387), and [host.rs:1581](update-desk/crates/ud-xfer/src/host.rs:1581).
> - **Bounds and parsing fail closed.** Acceptance requires exactly two frames in order, the expected protocol and refusal code, and exit status 1. Missing frames, a third frame, trailing partial data, malformed output, or another exit status fail. Stdout is capped at 64 KiB; stderr is separately capped. The production transport enforces the 60-second bound, including waiting for process exit, and closes the reader on failure. See [account_copy.rs:123](update-desk/crates/ud-exec/src/account_copy.rs:123), [account_copy.rs:355](update-desk/crates/ud-exec/src/account_copy.rs:355), and [process.rs:141](update-desk/crates/ud-adapters/src/transport/process.rs:141).
> - **Stop handling is sound.** Stop is checked between hash verification and probing, and after a successful probe. A failed probe also cannot override a stored Stop: finalization checks it transactionally. An in-flight probe may finish or reach its timeout, but no subsequent mutation is admitted. See [run.rs:1949](update-desk/crates/ud-exec/src/run.rs:1949) and [run.rs:2552](update-desk/crates/ud-exec/src/run.rs:2552).
>
> Non-blocking notes:
>
> - **The `noexec` stand-in is adequate evidence for accepting this fix, but is not validation of a real `noexec` mount.** It exercises the equivalent execution-denied result through `sh`; the state-machine test separately verifies no unit action, backup request, or update command follows. The actual bind-mount branch remains unexecuted, as documented. See [helper_probe.rs:192](update-desk/crates/ud-exec/tests/helper_probe.rs:192) and [run_user.rs:1283](update-desk/crates/ud-exec/tests/run_user.rs:1283).
> - Focused regression tests for extra/missing frames, output overflow, timeout, and Stop during the probe would strengthen coverage. Their handling is supported by source inspection, rather than dedicated tests added here.
> - No regression in accepted behavior or private operational material was identified in the diff.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5)

The review is accepted as written.

### Notes

- **The `noexec` stand-in:** agreed. It is evidence for this fix, not validation of a real `noexec` mount; the bind-mount branch stays documented as not yet run.
- **Focused probe tests** (extra and missing frames, output past the limit, the timeout, a Stop during the probe) are added to PLAN's Part B2c box.
- **Part B2b's first slice is closed**, after rounds P223 and P224. Part B2c follows: Homebrew and macOS, the npm root kind, containers and the *compose* check, the inventories, and the shared entry and manifest module.
- This change touches documentation only, so the P223 verification stands: 2225 passed, 0 failed, 19 ignored; all 310 root-ns tests passed.
