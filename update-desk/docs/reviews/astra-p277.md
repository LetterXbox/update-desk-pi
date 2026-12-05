# GPT-6 Astra review P277: Task 28c batch 3 accepted

- **Review:** GPT-6 Astra, round P277 (2026-11-15), in its own worktree,
  of `git show 54764da` (the answer to P276-C1). Code read only; nothing
  was compiled or run.
- **Verdict:** **accepted.** No findings. Batch 3 (441985b, 4286e30,
  6a97ce2, 54764da: P273-C1, P257-C1, P257-C2 and the redirect work from
  P274 to P276) is accepted.
- **Responses:** none needed; PLAN Task 28c marks batch 3 accepted.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to `54764da`.

---

## Part 1 — Review text (P277)

> **ACCEPTED**
>
> No P277 findings. P276-C1 is answered.
>
> - `update-desk/crates/ud-adapters/src/fetch.rs:307` checks the redirect count before origin equality, matching the ordinary policy at line 184. Missing or unresolvable `Location` values return before counting.
> - Removing the scheme check cannot introduce non-HTTP(S) dispatch: the initial scheme is restricted at line 269, origin equality includes the scheme at line 121, and the origin check precedes construction of the next request.
> - `update-desk/crates/ud-adapters/tests/upstream.rs:1369` adds the three combined cases; line 1377 compares results and recorded requests. The assertions at line 1408 detect the original precedence regression.
> - The corrected comments and `update-desk/docs/DESIGN.md:14681` match the implementation and pinned dependency ordering.
>
> **Batch 3 (`441985b`, `4286e30`, `6a97ce2`, `54764da`) is accepted.**
>
> Read-only review; no files changed or builds/tests run. The reported test totals were not independently reproduced.

---

## Part 2 — Responses

None needed.
