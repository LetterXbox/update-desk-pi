# GPT-6 Astra review P272: the P271-C1 fix

- **Review:** GPT-6 Astra, round P272 (2026-11-15), in its own worktree,
  of `git show 3b7a760` (the answer to P271-C1) and of Task 28c Part B
  batch 2 as a whole (f179522 plus 3b7a760). Code read only; nothing was
  compiled or run.
- **Verdict:** **changes required.** P271-C1 is partly answered: Stop
  during the last listener command still lets the health fetch start
  (P272-C1, Medium). No findings in A-M7 or P246-C4.
- **Responses:** answered in a2aa5ff; confirmed at P273.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to `3b7a760`.

---

## Part 1 — Review text (P272)

> **CHANGES REQUIRED**
>
> 1. **P272-C1 — Medium — Stop during the final listener command still permits the HTTP fetch.**
>
>    **Evidence:** `update-desk/crates/ud-adapters/src/checker.rs:2661` checks admission before each cgroup read, but returns at line 2669 without checking after the final read. `update-desk/crates/ud-exec/src/run.rs:3197` accepts that result, and `update-desk/crates/ud-exec/src/run.rs:2662` starts `http_get` without another Stop check.
>
>    **Failure scenario:** Using the existing two-process fixture, set `stop_on_cgroup_read = Some(2)`. Stop is stored during the last cgroup read; there is no next iteration to observe it, so the HTTP request starts afterward. Stop during `ss` also escapes when `ss` fails or returns no matching PIDs. This contradicts `update-desk/docs/DESIGN.md:14541`, which promises no subsequent fetch.
>
>    **Required change:** Gate the HTTP fetch with the run’s Stop check after listener acquisition, propagating `Halt::Stopped` before any request starts, including when acquisition returns missing or failed evidence. Preserve the shared reader and predicate. Add regression coverage for Stop during the final cgroup read and during `ss` with no subsequent cgroup read; assert no HTTP request, `STOPPED_AFTER_CHANGE`, `host_unknown`, and a quarantined lock. Align the documentation with the completed behavior.
>
> The existing fix correctly prevents commands after Stop **when another listener command remains**. Its `Halt` propagation reaches `stopped()`, which correctly records `STOPPED_AFTER_CHANGE` and quarantines the lock (`update-desk/crates/ud-exec/src/run.rs:3954`, line 3993). The remaining gap permits an extra request before that outcome; it does not falsely report success.
>
> The checker’s always-admit callback preserves its behavior, and the reader and predicate remain shared. By code inspection, both new Stop tests would fail without the callback because additional cgroup reads would occur. However, both deliberately leave another read pending, so they miss the final-command boundary; they also do not assert lock quarantine.
>
> **Batch 2 (`f179522` plus `3b7a760`) is not yet acceptable as a whole.** P271-C1 is only partially resolved. No additional findings in A-M7 or P246-C4.
>
> Review was read-only. No files changed; builds, tests, and reported mutation-test results were not independently rerun.

---

## Part 2 — Responses

- **C1 (Medium), answered in a2aa5ff.** The sample asks the run's Stop
  check once more after the listener's evidence (read, missing or failed)
  and before the `http` fetch. Tests
  `p272_c1_a_stop_during_the_last_cgroup_read_starts_no_fetch`,
  `p272_c1_a_stop_during_a_failed_ss_starts_no_fetch` and
  `p272_c1_a_stop_during_ss_with_no_matching_pid_starts_no_fetch`; the
  P271-C1 Stop tests also assert the host unknown and the lock
  quarantined. Confirmed at P273, which recorded an older gap in the
  account's version readers as P273-C1.
