# GPT-6 Astra review P300: the answers to P296, changes required

- **Review:** GPT-6 Astra, round P300 (2026-11-16), in its own worktree,
  of `git show 3dc58ad`. That commit answers P296 on the root-namespace
  tests' scratch space; it is test-only, written by Opus 5.5 through a
  helper session. Code read only.
- **Verdict:** **changes required.** P296-C1, C2 and C4 are closed; C3
  remains open.
  - **C1 (Medium):** the root/cwd census is incomplete. Processes in
    another procfs view, denied inspections and fd holders are not
    counted, yet an empty census is taken as proof that removal is safe.
  - **C2 (Medium):** a launcher stopped between exec and its `chroot` is
    unprotected, and the test waits past that interval.
  - **C3 (Low):** the cleanup guard can signal a recycled PID.
- **Responses:** in Part 2.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to
`3dc58ad`.

---

## Part 1 — Review text (P300)

> **CHANGES REQUIRED** at `3dc58ad`. **P296-C1, C2, and C4 are closed; C3 remains open.**
>
> 1. **P300-C1 — Medium: an incomplete census is treated as proof that deletion is safe.**
>
>    References: scratch.rs:128 (`update-desk/tests/support/scratch.rs:128`), scratch.rs:83 (`update-desk/tests/support/scratch.rs:83`).
>
>    `users()` examines only root/cwd and silently ignores enumeration and metadata errors. Concrete failure routes:
>
>    - Two runners share the target directory but run in sibling PID namespaces. After one parent dies, its surviving child is invisible through the other runner’s `/proc`; the other runner deletes its session.
>    - If procfs access restrictions deny inspection of a consumer, failed metadata calls become “not inside.” Ordinary `hidepid=1/2` does **not automatically hide same-UID children**, but the code neither establishes visibility nor distinguishes denied access from absence.
>    - A process holding a session file or directory fd, with root/cwd elsewhere, is never counted. Deletion can break subsequent pathname operations and leave unlinked storage allocated.
>
>    A descendant PID namespace alone does **not** hide children from an ancestor’s procfs; the visibility problem requires an incompatible/restricted procfs view.
>
>    Reclamation needs ownership covering every consumer, independent of census visibility. Treat inspection failures conservatively; adding an fd scan alone would still leave visibility and race problems.
>
> 2. **P300-C2 — Medium: the launch interval remains unprotected, and the regression test waits past it.**
>
>    References: root_ns.rs:304 (`update-desk/crates/ud-root/tests/root_ns.rs:304`), root_ns.rs:20871 (`update-desk/crates/ud-root/tests/root_ns.rs:20871`), scratch.rs:96 (`update-desk/tests/support/scratch.rs:96`).
>
>    Stop the launcher after exec closes the inherited session lock but before `chroot` or root binding. Kill the test parent. The launcher’s root/cwd still point outside the session, so a new run’s census returns empty and removes its tree. Resuming the launcher then fails setup. Scheduling alone can produce this ordering.
>
>    The base lock coordinates sweepers, not children. A child can also enter the root between census and removal. The new test explicitly waits until `users()` sees the rooted child before sweeping, excluding this vulnerable interval.
>
>    Establish lifetime protection before exec and preserve it through consumers’ lifetimes, or enforce supervised termination before reclamation. Add a deterministic pre-root launch test and correct PLAN.md:13939 (`update-desk/docs/PLAN.md:13939`).
>
> 3. **P300-C3 — Low: the new cleanup guard can signal a recycled PID.**
>
>    Reference: root_ns.rs:20795 (`update-desk/crates/ud-root/tests/root_ns.rs:20795`).
>
>    `KillUsers` collects numeric PIDs, then sends `SIGKILL`. An orphan can exit and be reaped between those operations; if its PID is reused by another same-account process, the guard kills that unrelated process. Retain stable process identity through a pidfd or a supervised, unreaped child instead.
>
> The other P296 fixes pass inspection:
>
> - **C1:** bind_socket (`update-desk/tests/support/scratch.rs:166`) uses established Linux procfs directory-fd traversal. The kernel receives a short socket pathname, and the directory fd remains open throughout binding. This is suitable for the Linux namespace tests, though it requires accessible procfs. Directory-open or bind failure **panics and fails the test**, without silently skipping. The reported build-host run supports compatibility there; I did not independently rerun it.
> - **C2:** The reporting test now asserts only its own held lock; concurrent-session counts are informational.
> - **C4:** Scratch fixtures reside inside the managed session and use permission-aware removal. Guard documentation correctly limits cleanup to return/unwinding. Session reclamation remains subject to the C3 findings above.
>
> **Privacy:** No private operational material found in the commit’s additions. PLAN’s scratch-log labels contain no host paths or credentials.
>
> Review was read-only; no tests or real-host operations were run. `git diff --check` passed, and the worktree remains clean.

---

## Part 2 — Responses

_To be added with the fix._
