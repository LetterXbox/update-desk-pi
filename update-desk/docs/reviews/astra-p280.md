# GPT-6 Astra review P280: the answer to P279, changes required

- **Review:** GPT-6 Astra, round P280 (2026-11-15), in its own worktree,
  of `git show 397bb75` (the answer to P279). Code read only; nothing was
  built or run.
- **Verdict:** **changes required.** P279's findings are partly answered:
  every variable-gated skip now needs exactly `1` and notices are
  uncaptured. Two root-ns tests can still skip whole without permission
  (P280-C1, Medium); the release script's cleanup can still miss a
  hook-enabled build after an interruption (C2, Medium) or a failed or
  unparsed build (C3, Medium); the source check is narrower than claimed
  (C4, Low).
- **Responses:** answered in f6abbe3; superseded in part by the P282
  contract (built in 81179b0 and 09fd983); confirmed at P284.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to `397bb75`.

---

## Part 1 — Review text (P280)

> **CHANGES REQUIRED**
>
> 1. **P280-C1 — Medium: two whole-test skips bypass the documented rule.**  
>    Evidence: `update-desk/crates/ud-root/tests/root_ns.rs:10880` reports “the whole test” and returns when both attribute probes fail. `update-desk/crates/ud-root/tests/root_ns.rs:20331` returns before its sole behavior check when setting the ACL fails. Neither requires explicit skip permission, contrary to `update-desk/docs/DESIGN.md:5237`.
>
>    **Failure scenario:** on a filesystem without those attributes, both tests pass without exercising their subject, even with all skip variables unset. Moreover, the probes treat every error as capability absence; a broken fixture or malformed ACL can receive the same treatment.
>
>    **Required change:** apply a consistent distinction between partial coverage and an entirely unexecuted test. Whole-test exceptions must satisfy the declared policy, and capability exceptions must distinguish unsupported operations from unexpected setup failures. Align the documentation with that behavior.
>
> 2. **P280-C2 — Medium: interruption can leave the hook release in place.**  
>    Evidence: `update-desk/scripts/release-check.sh:49` conditions cleanup on `$? != 0`; `update-desk/scripts/release-check.sh:70` installs only an `EXIT` trap, while the hook build occupies the release destination from `update-desk/scripts/release-check.sh:126`.
>
>    **Failure scenario:** TERM/HUP between successful commands after the hook build can enter Bash’s exit trap with the previous command’s status still zero. Cleanup then does nothing despite `unchecked` being populated. An uncatchable termination likewise leaves the hook-enabled release at the advertised destination.
>
>    **Required change:** make incomplete verification state authoritative for cleanup and release eligibility. An interrupted run must not leave a hook-enabled artifact eligible for release; account for outstanding writers and explicitly delimit guarantees for uncatchable termination. The documentation’s unconditional removal claim is currently too strong.
>
> 3. **P280-C3 — Medium: failed builds or rejected reports can lose the actual cleanup destination.**  
>    Evidence: `update-desk/scripts/release-check.sh:79` discards artifact information when Cargo returns nonzero; lines 85–95 can also reject the report. A different hook destination joins `unchecked` only after `build` succeeds, at `update-desk/scripts/release-check.sh:128`.
>
>    **Failure scenario:** a Cargo wrapper or changed configuration writes the hook build to another destination, then returns nonzero or produces a report the parser rejects. `set -e` exits at the assignment, before that destination is registered. Cleanup removes only the original plain-release path, leaving the hook binary behind.
>
>    **Required change:** cover outputs of an attempted hook build even when its command fails or its artifact report is rejected. Unsupported destinations must be excluded before hook output is produced; successful parsing cannot be a prerequisite for cleanup ownership.
>
> 4. **P280-C4 — Low: the source check does not enforce its advertised invariant.**  
>    Evidence: `update-desk/crates/ud-core/tests/skip_rule.rs:91` checks exact, single-line substrings.
>
>    **Failure scenario:** an ordinary refactor to `let key = "UD_SKIP_ROOT_NS";` followed by `std::env::var_os(key).is_some()` escapes detection. Multiline calls also escape. A capability-dependent early return without a notice is inherently invisible to this check.
>
>    **Required change:** make the enforcement and its documented claims agree. Cover routine syntax variations for protected environment reads, and do not present this check as proof that every capability-dependent skip was audited.
>
> The remaining conclusions are positive:
>
> - Every current variable-gated skip I found enforces exactly `1`. Direct writes through `stderr().lock()` bypass ordinary libtest capture.
> - Genuine partial-case reporting is reasonable, including the noexec case whose stand-in runs. The four root-user exclusions are explicit and reasonable.
> - Including the helper by path is sound for this unpublished workspace.
> - I found no additional active capability-dependent silent skips beyond the declared renderer assertion. Its deferral is acceptable under decision 56’s explicit Task 31 exclusion.
> - Forced Cargo configuration overrides a stale `UD_RELEASE_ARTIFACT`. Relative `CARGO_TARGET_DIR` is correct by inspection because tests receive an absolute artifact path.
> - The JSON extraction supports a restricted serialization/path subset. Initial rejection happens before hooks; later rejection has the cleanup defect above. Ordinary Cargo cache/test binaries containing hooks also remain outside the script’s cleanup scope.
> - No private operational details were found in the reviewed changes. Keyring retention remains correctly documented as awaiting the owner’s decision.
>
> Review was read-only. No builds, tests, edits, or commits were performed.

---

## Part 2 — Responses

- **C1 (Medium), answered in f6abbe3.** The two root-ns tests whose
  subject would not run at all now fail unless their variable is exactly
  `1`; attribute probes count only `ENOTSUP` as lack of support. This
  stands, reworded under the P282 contract (B4: other errors fail
  conservatively because they are not classified as unsupported), in
  81179b0.
- **C2 and C3 (Medium), answered in f6abbe3; superseded by the P282
  contract.** Hook builds went to their own target directory and the
  clean-up was dropped. P281-C1 showed that separation was lexical; the
  contract withdrew the isolation and preservation promises (A2, A3) and
  made the check success-only (A1), built in 81179b0.
- **C4 (Low), answered in f6abbe3; superseded by the P282 contract.** The
  source check refused skip names outside `skip::or_fail`'s argument.
  P281-C4 showed its gaps; the literal guard (C1: no scanned source but the
  shared module contains `UD_SKIP_`) replaced it in 81179b0, and 09fd983
  makes its traversal fail on any entry it cannot inspect.
