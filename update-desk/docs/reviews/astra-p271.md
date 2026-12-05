# GPT-6 Astra review P271: Task 28c Part B batch 2

- **Review:** GPT-6 Astra, round P271 (2026-11-15), in its own worktree,
  of `git show f179522` (audit findings A-M6, A-M7 and P246-C4). Code read
  only; nothing was compiled or run.
- **Verdict:** **changes required.** One Medium finding (P271-C1, Stop
  between the listener commands of the A-M6 read); no findings in A-M7
  or P246-C4.
- **Responses:** answered in 3b7a760, completed in a2aa5ff (P272-C1); confirmed at P273.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to `f179522`.

---

## Part 1 — Review text (P271)

> **CHANGES REQUIRED**
>
> 1. **P271-C1 — Medium — Stop is not enforced between listener commands.**
>
>    **Evidence:** `update-desk/crates/ud-exec/src/run.rs:3176` checks Stop once before calling the shared reader. `update-desk/crates/ud-adapters/src/checker.rs:2633` runs `ss`, then `update-desk/crates/ud-adapters/src/checker.rs:2644` starts up to 32 separate cgroup reads without another Stop check.
>
>    **Failure scenario:** The owner clicks Stop while `ss` or an early cgroup read is pending. After that command returns, the reader continues issuing host commands. The outer timeout bounds the sequence by the verification window, but does not make it stop when authorization is withdrawn. This contradicts the stated A-M6 Stop behavior.
>
>    **Required change:** Every subsequent command in the listener acquisition must remain conditional on the run being unstopped; observing Stop must propagate the stopped outcome. Preserve the shared checker/run reader and predicate. Add regression coverage for Stop arriving during `ss` and between cgroup reads, asserting that no subsequent command starts. The three added A-M6 tests do not exercise this case.
>
> No additional findings in A-M7 or P246-C4. The session reservation, signer/wrapper agreement, shared denylist matcher, descriptor-based traversal, and refusal-versus-labelled-fallback handling appear consistent with the documented design.
>
> Review was read-only. Builds and tests were not rerun; the reported test totals were not independently verified.

---

## Part 2 — Responses

- **C1 (Medium), answered in 3b7a760.** The shared listener reader takes
  an admission check, asked before `ss` and before each control-group
  read; the run passes its Stop check and the checker one that always
  admits. Tests `p271_c1_a_stop_during_ss_starts_no_further_listener_read`,
  `p271_c1_a_stop_between_cgroup_reads_starts_no_further_read` and
  `p271_c1_without_a_stop_both_cgroups_are_read`. Review P272 found the
  answer partial (a Stop during the last command); completed in a2aa5ff
  and confirmed at P273.
