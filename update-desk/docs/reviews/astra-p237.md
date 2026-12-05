# GPT-6 Astra review P237: Task 28 Part B2d, fixes for review P236

- **Review:** GPT-6 Astra, round P237 (2026-11-09), in its own worktree,
  of `git diff 82b8163..470f8e0`: the answer to P236, made by Opus 5.5
  through a helper session. The fallback, and a confirmation, rest on
  the main step's sealed result. A later failure of the result record to
  become durable is not a failure of the read. Code read only; the
  reviewer did not compile or run the tests.
- **Verdict:** **accepted**, with no findings and one non-blocking note.
  No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged; its links are already
repository paths. Line numbers refer to `470f8e0`.

---

## Part 1 — Review text (P237)

> **ACCEPTED**
>
> Reviewed `82b8163..470f8e0` under the stated threat model. **P236-C1 is closed by the stated rule.** No blocking findings, regressions or private operational material were found.
>
> The reasoning is sound:
>
> - **The served result remains true.** `record-result` captures systemd’s three variables, accepts only a launching or started request, and writes the result under its lock ([lib.rs:727](update-desk/crates/ud-root/src/lib.rs:727)). Replacement syncs the temporary file before renaming it; a subsequent directory-sync failure does not change its contents ([state.rs:441](update-desk/crates/ud-root/src/state.rs:441)). The main step writes its outcome durably before returning exit 0 or 1 ([step.rs:1546](update-desk/crates/ud-root/src/step.rs:1546)). I found no route here that substitutes a false result or outcome.
> - **Reversion cannot authorize a conclusion.** A reverted launching/started record has no result; an unloaded unit makes it interrupted. Invalid or inconsistent state also fails closed ([lib.rs:485](update-desk/crates/ud-root/src/lib.rs:485), [state.rs:225](update-desk/crates/ud-root/src/state.rs:225)). The follower returns uncertainty immediately for `Interrupted`, regardless of an attached outcome ([follow.rs:618](update-desk/crates/ud-exec/src/commands/follow.rs:618)).
> - **The host setting still controls fallback.** Only a ticked host accepts an allowed refusal with the ordinary exit 1. Confirmation requires exit 0 and matching root-read evidence ([run.rs:1629](update-desk/crates/ud-exec/src/run.rs:1629)). A later failure to make the result record durable does not invalidate that completed read.
>
> The new fault is gated by `test-hooks`; without that feature, `state_fault` always returns false and uses the same replacement operations as before ([state.rs:245](update-desk/crates/ud-root/src/state.rs:245)). `/hook/fail-state-write` is included in the release scan ([release.rs:64](update-desk/crates/ud-root/tests/release.rs:64)). Release behaviour is unchanged by inspection; I did not rerun the reported builds or scans.
>
> **Non-blocking note**
>
> The fake reverted reply discards its outcome ([fixture.rs:773](update-desk/crates/ud-exec/tests/run_host/fixture.rs:773)), whereas real `status` can attach the surviving outcome. Retaining it would strengthen the uncertainty test. This is a coverage improvement, not a correctness defect: the follower rejects `Interrupted` before consuming that outcome.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5)

No findings. P236-C1 is closed by the stated rule. With this review, **Part B2d's first slice is closed**: root-read confirmation of user-level backups and restores, built to owner decisions 49 and 50 (reviews P233 to P237).

| Note | Response |
|---|---|
| The fake host's reverted reply discards its outcome, whereas the real `status` can attach the surviving one | Taken for the next slice and recorded in PLAN Task 28 *Review P237*. The follower rejects *interrupted* before it reads an outcome, so this improves coverage and no behaviour changes. |

PLAN Task 28 has a *Review P237* entry. Only documentation changes in this commit.
