# GPT-6 Astra review P296: the tests' scratch space and the P292 follow-ups, changes required

- **Review:** GPT-6 Astra, round P296 (2026-11-16), in its own worktree,
  at `edaceb5`, of `git show d14569d` (the root-namespace tests' bounded
  scratch space) and `git show 2e7437e` (the P292 follow-ups and the
  closed-directory guards). Both are test-only and were written by
  Opus 5.5 through a helper session. Code read only.
- **Verdict:** **changes required**, with four findings:
  - **C1 (Medium):** Unix-socket fixtures bound outside the namespace can
    exceed the path limit under a long target directory.
  - **C2 (Medium):** the sweep test races with concurrent runs.
  - **C3 (Medium):** the session lock does not cover namespace children
    that outlive the test process.
  - **C4 (Low):** the cleanup tests' own fixtures leave unswept scratch,
    and PLAN overstates the guards.

  The base-wide algorithm is sound for cooperating live parents, and
  the P292 follow-ups and guards pass.
- **Responses:** in Part 2.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to
`edaceb5`.

---

## Part 1 — Review text (P296)

> **CHANGES REQUIRED** at `edaceb5`. Reviewed both commits read-only; I did not rerun tests or access real hosts.
>
> 1. **P296-C1 — Medium: longer host paths break Unix-socket fixtures.**
>
>    References: root_ns.rs:231 (`update-desk/crates/ud-root/tests/root_ns.rs:231`), root_ns.rs:10471 (`update-desk/crates/ud-root/tests/root_ns.rs:10471`), root_ns.rs:18092 (`update-desk/crates/ud-root/tests/root_ns.rs:18092`).
>
>    Both sockets bind **outside** the namespace using the complete host path. An 80-byte `CARGO_TARGET_TMPDIR`, plus session/root components, exceeds Linux’s 107-byte pathname limit. The tests panic before exercising the intended refusal. The second socket, `/home/demo/app/lib/socket`, is also longer than PLAN’s claimed longest path, `/opt/sock/s`.
>
>    Create these sockets through a short, fixture-relative path in an isolated child, or inside the namespace. Avoid changing the multithreaded test process’s working directory. Correct PLAN.md:13241 (`update-desk/docs/PLAN.md:13241`) and cover a long target path.
>
> 2. **P296-C2 — Medium: the sweep-verification test is racy under concurrent runs.**
>
>    Reference: root_ns.rs:20782 (`update-desk/crates/ud-root/tests/root_ns.rs:20782`).
>
>    Concrete routes:
>    - Another process creates its session directory; this test observes it before its `lock` file exists and panics at `File::open`.
>    - Another session was live during this process’s startup sweep, then exits before this test checks it. `try_lock()` succeeds and the assertion incorrectly fails.
>    - A concurrent sweep removes an enumerated stale directory before this test opens its lock.
>
>    This reader does not take the base lock. Taking that lock would prevent creation/removal races, but would **not** prevent another process exiting. Test the invariant against controlled fixtures or observations made during the sweep; do not assert that all sessions remain live afterwards.
>
> 3. **P296-C3 — Medium: the lock protects the test parent, not surviving namespace children.**
>
>    References: scratch.rs:86 (`update-desk/tests/support/scratch.rs:86`), root_ns.rs:356 (`update-desk/crates/ud-root/tests/root_ns.rs:356`), root_ns.rs:1298 (`update-desk/crates/ud-root/tests/root_ns.rs:1298`).
>
>    Rust-created file descriptors are close-on-exec. A fork temporarily inherits the `flock` reference, but exec into `unshare`/`bwrap` closes it. Neither launch path establishes parent-death termination here.
>
>    Kill the test parent after `hook/paused` appears in `cancel_between_claim_and_launch_prevents_launch`. The wrapper can remain alive for its 60-second pause, while a new test process takes the now-unheld session lock and removes its working tree. Unlinked open files can also retain storage until descendants exit.
>
>    Make session ownership cover surviving consumers, or enforce descendant termination before reclamation. Add a subprocess test covering parent death with a live child; the current same-process lock fixture cannot establish this property.
>
> 4. **P296-C4 — Low: the new cleanup tests themselves leave unswept scratch.**
>
>    Reference: root_ns.rs:20704 (`update-desk/crates/ud-root/tests/root_ns.rs:20704`).
>
>    `udpi-scratch-test*` directories sit beside the managed base. Aborting or killing either fixture leaves directories no subsequent session sweeps. An assertion failure before line 20737 can also leave `kept/f` beneath a mode-0500 directory, defeating ordinary `TempDir` cleanup.
>
>    Put these fixtures beneath the managed session and guard their restrictive modes. Separately, describe the plain reopen guards as covering normal return and unwinding: they cannot run on abort/SIGKILL, so “however it ends” overstates PLAN.md:13269 (`update-desk/docs/PLAN.md:13269`).
>
> The **base-wide algorithm itself is sound for cooperating live parent processes on local Linux filesystems**: creation and sweeping share one persistent lock inode; truncating `.lock` does not replace that inode; PID reuse is irrelevant. Linux `flock` uses open-file-description semantics, unlike process-associated POSIX `fcntl` record locks. Releasing `_held` before deletion is safe within this protocol because the base lock still excludes competing session creation/sweeps. Completed sessions deliberately remain until another startup; this is reclamation, not an immediate zero-leftovers or fixed-byte guarantee.
>
> The other requested checks pass inspection:
>
> - Namespace execution sees `/`, so host ancestor ownership/modes do not enter the tested path-security checks. Socket creation is the exception above.
> - The reopen guards drop before fixture cleanup, including both possible locations after the xfer exchange. Shared inclusion preserves the skip guard’s sole exact-path exception; the new support modules remain scanned.
> - The `Region` conversion preserves the previous predicates. The new closure fixture isolates the shape rule, and the power-name fixture covers the stated gap.
> - Keeping explicit `Verbatim` refusals is acceptable, including the explicit literal refusal. The proposed hook was optional.
>
> **Privacy:** No credentials, private host identifiers, SSH identities, thread IDs, or production configuration found in these two commits. PLAN contains a generic build-host quota incident and approximate scratch size.

---

## Part 2 — Responses

Answered in `3dc58ad`. P300 judged C1, C2 and C4 closed; C3 continues
as P300-C1 to C3.
