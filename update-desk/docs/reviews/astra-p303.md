# GPT-6 Astra review P303: the answers to P300, accepted with a Low

- **Review:** GPT-6 Astra, round P303 (2026-11-16), in its own worktree,
  of `git show 525951b`. That commit answers P300 on the root-namespace
  tests' scratch space; it is test-only, written by Opus 5.5 through a
  helper session. Code read only, against the scope PLAN records: test
  hygiene among cooperating processes on a build host.
- **Verdict:** **accepted with Lows.** P300-C1 and C2 are answered within
  the stated scope, and the scope is accepted for test-only scratch
  cleanup. P300-C3 is improved but keeps an acquisition race.
  - **C1 (Low):** a numeric PID can go stale before `pidfd_open`, so the
    cleanup guard could still signal a recycled process.
- **Responses:** in Part 2.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to
`525951b`.

---

## Part 1 — Review text (P303)

> **Accepted with Lows.** P300-C1 and C2 are answered within the stated scope, which is acceptable for test-only scratch cleanup. P300-C3 is improved but retains an acquisition race.
>
> 1. **P303-C1 — Low — `update-desk/crates/ud-root/tests/root_ns.rs:21004` (also `:20991`, `:20811`).** The reported numeric PID can become stale **before** `pidfd_open`. The inner process exits after its 60-second sleep, and the FIFO-blocked launcher has a 120-second timeout; their supervisors can reap them while the reviewer process is descheduled. If the PID is reused before acquisition, `Proc` captures the replacement process and its destructor signals that unrelated process. A pidfd prevents reuse races only after acquisition. Consider transferring an already-acquired pidfd, or arranging for the owning parent to keep the child unreaped until acquisition is acknowledged.
>
> No other in-scope correctness defects found. Review was read-only; no builds or tests run. Diff whitespace check passed; worktree clean.

---

## Part 2 — Responses

- **P300 is closed.** The coordinator accepts the verdict; the scratch-space
  thread (P296, P300, P303) ends here.
- **P303-C1 (Low): accepted; fixed.** Each run carries a token of its own
  in its environment, inherited by the launcher and its child. The test
  takes the pidfd first and then requires the token in that number's
  `/proc/<pid>/environ`; a stale number's new owner lacks it, so it is
  refused and never signalled. New test
  `a_number_is_taken_only_with_its_token`; two mutations (the check
  removed, the refused handle built eagerly) each fail it. PLAN Task 28c
  Part D, *Review P303*, C1.
