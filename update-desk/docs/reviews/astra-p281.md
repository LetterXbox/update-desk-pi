# GPT-6 Astra review P281: the answer to P280, changes required

- **Review:** GPT-6 Astra, round P281 (2026-11-15), in its own worktree,
  of `git show f6abbe3` (the answer to P280) and of Part D batch 1 as a
  whole (981756f, 397bb75, f6abbe3). Code read only; nothing was built
  or run.
- **Verdict:** **changes required.** P280-C1's two whole-test skips are
  fixed. The release script's hook directory is separated by name, not
  physically (P281-C1, Medium); the noexec probe classifies by message
  text (C2, Medium); the failure-state promises are stronger than the
  script enforces (C3, Low); the source guard's exception is too loose
  (C4, Low).
- **Responses:** answered under the P282 contract in 81179b0 and
  09fd983; confirmed at P284.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to `f6abbe3`.

---

## Part 1 — Review text (P281)

> **CHANGES REQUIRED.** Batch 1 (`981756f`, `397bb75`, `f6abbe3`) is not yet acceptable.
>
> 1. **P281-C1 — Medium: hook isolation is lexical, not physical.**
>
>    **Evidence:** `update-desk/scripts/release-check.sh:87`, `update-desk/scripts/release-check.sh:134`.
>
>    **Failure scenario:** `<target>/ud-release-check-hooks/release` is a symlink to `<target>/release`. Real Cargo honors `--target-dir` but writes the hook binary into the plain release directory. The reported pathname can pass the string-prefix check. If Cargo canonicalizes the report instead, rejection still happens **after the write**. Interruption or failure then leaves the hook binary at the release destination. Paths containing `..` likewise are not containment-checked semantically.
>
>    **Required change:** establish physical separation of hook outputs and release destinations before permitting hook writes, accounting for aliases within the output trees. A successful artifact report must not be the prerequisite for isolation.
>
> 2. **P281-C2 — Medium: the noexec probe can classify broken setup as an unavailable capability.**
>
>    **Evidence:** `update-desk/crates/ud-exec/tests/helper_probe.rs:298`, `update-desk/crates/ud-exec/tests/helper_probe.rs:336`.
>
>    **Failure scenario:** `mount` exists but cannot be executed. The shell prints `/usr/bin/mount: Permission denied`; the probe treats that as a refused namespace mount and passes the test with partial coverage. The substring could also come from another setup operation. Conversely, a legitimate mount refusal translated by the inherited locale fails because only English phrases match.
>
>    **Required change:** distinguish failure to prepare or execute the probe from refusal of the capability being probed. Capability classification must have attributable, locale-stable evidence; unrelated subprocess diagnostics must not authorize a skip.
>
> 3. **P281-C3 — Low: the post-interruption artifact guarantees are stronger than the implementation.**
>
>    **Evidence:** `update-desk/scripts/release-check.sh:28`, `update-desk/scripts/release-check.sh:146`, `update-desk/docs/DESIGN.md:5311`, `update-desk/README.md:160`.
>
>    **Failure scenario:** even with physically separate directories, interruption during Cargo’s replacement of the plain artifact can leave it absent or, on a copy path, incomplete. That is neither its previous content nor a completed plain build. Also, failure before the plain build preserves any previously existing hook binary, contradicting README’s claim that nothing left at the release destination has hooks.
>
>    **Required change:** make the failure-state contract match the states actually enforced, including absent, incomplete and preexisting artifacts. State the assumptions about compiler configuration and wrappers. Keep successful verification distinct from preservation or validity after failure.
>
> 4. **P281-C4 — Low: the source guard still does not enforce its narrowed claims.**
>
>    **Evidence:** `update-desk/crates/ud-core/tests/skip_rule.rs:119`, `update-desk/crates/ud-core/tests/skip_rule.rs:87`, `update-desk/docs/DESIGN.md:5273`.
>
>    **Failure scenario:** `read_or_fail("UD_SKIP_ROOT_NS")` is accepted because the guard checks only the suffix `or_fail(`, without identifying the shared helper. Ordinary Rust syntax such as `eprintln! { "skipping unavailable case" }` also escapes notice detection. Inline and block comments are not recognized consistently with the documented comment exception.
>
>    **Required change:** make the guarded syntax and documented invariant agree. The allowed variable-use exception must identify the shared rule, and notice enforcement must either cover the claimed syntax or explicitly describe its limitations.
>
> P280-C1’s **two whole-test defects are fixed**: both now require exactly `UD_SKIP_XATTR=1`. The remaining audited partial branches exercise meaningful assertions; I found no additional unauthorized whole-test pass beyond the documented root-account exceptions.
>
> `ENOTSUP`/`EOPNOTSUPP` is an appropriate unsupported signal for these Linux attribute probes, including ordinary tmpfs without `user.*` support. It is not a universal classification across every kernel and filesystem. Failing on other errors is an acceptable conservative policy; those errors do not necessarily prove a defective fixture.
>
> The separate target directory correctly defeats ordinary `CARGO_TARGET_DIR` and `build.target-dir` overrides. A single target triple preserves that separation. Multiple configured targets produce multiple artifacts and are rejected rather than supported. Wrappers that change build semantics remain outside any unconditional guarantee.
>
> I found no private operational details in the reviewed changes. The dead-code removals and test migrations remain acceptable; keyring retention is still an explicitly unresolved owner decision.
>
> Review was read-only. No builds, tests, edits or commits were performed.

---

## Part 2 — Responses

- **C1 (Medium), superseded by the P282 contract.** Physical isolation is
  no longer promised: hook builds use a separate target-directory setting
  as hygiene (A3), and the check promises only success (A1), with every
  build finished before the final scans of both programs; built in
  81179b0.
- **C2 (Medium), answered in 81179b0.** The noexec probe's child records
  entering the namespace, the bind mount and the remount, each with
  `mount(2)`'s own result; a pure classifier allows an automatic report
  only for `EPERM` or `EACCES` from the remount, and a failure to run the
  tool, enter the namespace or bind needs `UD_SKIP_NOEXEC` set to exactly
  `1`. The real case's status 126 must follow an after-mount marker.
- **C3 (Low), answered in 81179b0.** After any failure or interruption the
  release paths are unspecified and must not be shipped on that run's
  authority (A2); the scope and its assumptions (A4) are stated in the
  script, README and DESIGN.
- **C4 (Low), answered in 81179b0 and 09fd983.** The literal guard
  has one exact-path exception, scans its own file, and takes every name
  from the shared module; the notice lint is labelled best effort.
  09fd983 makes the traversal fail on any entry it cannot inspect.
