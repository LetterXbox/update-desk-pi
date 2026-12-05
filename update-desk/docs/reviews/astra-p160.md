# GPT-6 Astra review P160: Task 27 Part C2a accepted

- **Review:** GPT-6 Astra, round P160 (2026-11-02), in its own worktree,
  of `git diff 38af7b7..92a2348`: the fixes for review P159 of PLAN M8
  Task 27 Part C2a (the pending-work recheck inside `apt-verify`, under
  apt's lock). The review checked the implementation against DESIGN 14.4
  "As built (Part C2a)". Code read only; the reviewer did not compile or
  run the tests.
- **Verdict:** **accepted**, with no findings and non-blocking notes.
  Task 27 Part C2a closes; Part C2b follows. No private operational
  material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`92a2348`.

---

## Part 1 — Review text (P160)

> **ACCEPTED**
>
> No P160 findings in `git diff 38af7b7..92a2348`.
>
> Non-blocking notes:
>
> - **P159-C1 is closed, therefore P158-C2 is closed.** The only acceptance path runs transaction validation followed by `pending_work()` before writing an accepted verdict. Both executables are ownership-checked. Pending-work refusals persist while preserving `changed=true`. References: update-desk/crates/ud-root/src/verify.rs:399, update-desk/crates/ud-root/src/verify.rs:422, update-desk/crates/ud-root/src/apt.rs:215.
> - **The widened gate does not introduce an acceptance bypass.** Unit membership, phase, cancellation, verb, step claim and checked-record requirements remain. A completed outcome enters only with an existing refusal, which returns the standing refusal without running transaction validation or subprocesses. References: update-desk/crates/ud-root/src/verify.rs:349, update-desk/crates/ud-root/src/verify.rs:360, update-desk/crates/ud-root/src/verify.rs:370, update-desk/crates/ud-root/src/verify.rs:382.
> - **The regression tests target the reported gap.** They inject pending status or audit output after the second preflight check, assert refusal before simulated dpkg execution, and check the third status read. The repeated-hook test distinguishes the standing refusal from a gate failure. References: update-desk/crates/ud-root/tests/root_ns.rs:4629, update-desk/crates/ud-root/tests/root_ns.rs:4676.
> - **The SIGKILL test covers durable outcome recovery.** It checks an ended request with a changed, incomplete outcome and subsequent cancellation preserving that outcome. The stub kills the step process; it does not establish real systemd control-group termination. References: update-desk/crates/ud-root/tests/root_ns.rs:4700, update-desk/crates/ud-root/src/bin/stub.rs:399.
> - I found no regressions to Parts B/C1 or earlier C2a fixes, and no private operational material in the diff. Real dpkg query/audit behavior under apt’s locks remains a VM-stage confirmation. Excluded owner decisions and accepted designs were not reopened.
>
> The review was read-only. No files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5)

No findings. The notes confirm the fixes and need no change.

### Notes

- Task 27 Part C2a is complete as reviewed in P158 to P160. It covers the
  wrapper's `apt-refresh`, `apt-plan` and `apt-upgrade`, run as
  transient-unit steps and wired to Part C1's unit check and live check.
  Their transaction is bound at apt's pre-dpkg boundary by the
  `apt-verify` hook, and pending dpkg work is refused three times.
- The desk signs `apt-refresh` and `apt-plan`. It refuses `apt-upgrade`
  until Part D provides the run's covered set.
- Its designer's calls in DESIGN 14.4 "As built (Part C2a)" await the
  owner's confirmation. Its VM-stage confirmations are listed there: the
  hook protocol and its `Version` key, hook order, pins under
  `--only-upgrade`, real `dpkg --audit` output, read-only dpkg queries
  under apt's lock, and real control-group termination.
- No code changed in this commit.

### Verification

Unchanged since the P159 responses: fmt clean, clippy clean, 1566 passed,
0 failed, 13 ignored on the build host, with all 86 root-ns tests run. A
search of this file found no private host names, addresses, account names,
thread ids or local paths.
