# GPT-6 Astra review P157: Task 27 Part C1 accepted

- **Review:** GPT-6 Astra, round P157 (2026-11-02), in its own worktree,
  of `git diff 216bdf5..c931eaf`: the fixes for review P156 of PLAN M8
  Task 27 Part C1 (NUL-terminated statoverride paths, the constant-memory
  matcher and the `ud-store` test flake). The review checked the
  implementation against the merged-`/usr` rule stated in DESIGN 14.4
  "As built (Part C1)". Code read only; the reviewer did not compile or run
  the tests.
- **Verdict:** **accepted**, with no findings and non-blocking notes.
  Task 27 Part C1 closes; Part C2 follows. No private operational material
  was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`c931eaf`.

---

## Part 1 — Review text (P157)

> **ACCEPTED**
>
> No P157 findings in `git diff 216bdf5..c931eaf`. **P156-C1 is closed.**
>
> Non-blocking notes, with references at `c931eaf`:
>
> - **NUL handling:** `update-desk/crates/ud-root/src/units/layout.rs:419` splits at both newline and NUL, exposing `/lib\0ignored` as `/lib`. Unit coverage includes all three requested spellings at `update-desk/crates/ud-root/src/units/layout.rs:570`. Downloaded and installed link refusals are covered at `update-desk/crates/ud-root/tests/root_ns.rs:3395` and `update-desk/crates/ud-root/tests/root_ns.rs:3469`.
>
> - **Scan correctness:** `update-desk/crates/ud-root/src/units/layout.rs:378` correctly drops empty and `.` components, preserves any `..`, and retains up to three ordinary components. Three components prevent longer paths from matching `X` or `usr/X`. At each space, `update-desk/crates/ud-root/src/units/layout.rs:435` evaluates precisely the suffix after it. The fixed summary removes the previous per-slash allocation growth.
>
> - **Dropping line starts is sound:** a record dpkg applies must have owner, group and mode before its path. A bare line-start path lacks those fields. After a NUL inside a path, the remaining bytes cannot extend its C-string filename. The negative `/srv/x\0lib` case at `update-desk/crates/ud-root/src/units/layout.rs:591` agrees with the stated rule.
>
> - **Store test remains meaningful:** `update-desk/crates/ud-store/tests/revisions.rs:283` retries only `AlreadyRunning`; success or any other error returns immediately. The assertion at `update-desk/crates/ud-store/tests/revisions.rs:309` still requires the permission refusal. Lock acquisition precedes database inspection at `update-desk/crates/ud-store/src/lib.rs:460`, so retrying contention does not bypass that check. The final lock-file, evidence-directory and evidence-file mode assertions remain intact.
>
> - **Tests and regressions:** the added empty, space-only, root-only, line-start and deep-`..` cases cover the requested edges. Integration fixtures preserve embedded NUL bytes and assert the refusal code, path and source. Existing unrelated-malformed-record acceptance remains intact. No other functional regression or private operational material was found in the diff. Recorded test results were not independently rerun.
>
> The review was **read-only**. No files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5)

No findings. The notes confirm the fixes and need no change.

### Notes

- Task 27 Part C1 is complete as reviewed in P150 to P157. It covers the
  file-by-file unit check in `ud-root` (`unit_check` and `live_check`),
  with the bounded tar reader, the MD5 exemption, the link rule and the
  merged-`/usr` rule with its statoverride matcher. Its designer's calls
  in DESIGN 14.4 "As built (Part C1)" await the owner's confirmation, and
  so does the open question on systemd 257's own targets. Until the owner
  decides, a systemd update on Debian 13 is refused.
- No code changed in this commit.

### Verification

Unchanged since the P156 responses: fmt clean, clippy clean, 1531 passed,
0 failed, 13 ignored on the build host, with all 65 root-ns tests run. A
search of this file found no private host names, addresses, account names,
thread ids or local paths.
