# GPT-6 Astra review P283: Part D batch 1 against the P282 contract, one Low

- **Review:** GPT-6 Astra, round P283 (2026-11-16), in its own worktree,
  of `git show 81179b0` (the answer to P281 under the P282 contract) and
  of Part D batch 1 as a whole (981756f, 397bb75, f6abbe3, 81179b0). Code
  read only; nothing was built or run.
- **Verdict:** **changes required (one Low).** P282's requirements 1 to
  5 and 8 are met: the release check's success-only promise, exact
  decoded artifacts, withdrawn isolation claims, errno-attributed noexec
  results and the skip rules. The source guard can silently leave out a
  subtree whose entries it cannot inspect (P283-C1, Low), which also
  keeps requirements 6 and 7 open.
- **Responses:** answered in 09fd983; confirmed at P284.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to `81179b0`.

---

## Part 1 — Review text (P283)

> CHANGES REQUIRED
>
> One low-severity contract defect remains. `81179b0` otherwise satisfies the release-check and noexec requirements. Part D batch 1 is not yet fully acceptable.
>
> 1. **P283-C1 — Low: the source guard can silently omit an unreadable subtree.**
>
>    **Evidence:** `update-desk/crates/ud-core/tests/skip_rule.rs:86`, particularly `p.is_dir()` at line 89. That API returns `false` when metadata lookup fails.
>
>    **Failure scenario:** For an unprivileged test runner, a crate directory is readable but lacks directory-search permission. `read_dir` can enumerate its `src` and `tests` entries, but metadata lookup on those entries fails. `is_dir()` returns false; neither entry ends in `.rs`, so both subtrees disappear from the scan without an error. Other crates can satisfy the “more than 100 sources” assertion, allowing the guard to pass without inspecting the omitted sources.
>
>    **Required structural change:** Make source traversal fail when it cannot determine whether an entry requires traversal or scanning. An inspection failure must not be indistinguishable from an entry legitimately outside the scanned set. Verify this boundary alongside the existing enumeration-failure fixture.
>
> P282’s eight requirements:
>
> | Requirement | Result | Evidence |
> |---|---|---|
> | **1. Success-only release guarantee** | **Met** | `update-desk/crates/ud-root/tests/release_check.rs:304` finishes all builds before marker checks and both final scans. `update-desk/scripts/release-check.sh:34` requires successful execution and completion evidence before printing success. Cache reuse and unspecified failure states are documented. |
> | **2. JSON, exact artifacts and path preservation** | **Met** | Selection checks workspace package ID, target name/kind, test status, feature state and matching profiles. Both binary invocations explicitly use `--release`. `update-desk/crates/ud-root/tests/release_check.rs:284` passes the decoded path directly through `UD_RELEASE_ARTIFACT`, overriding stale values. Ambiguous or unusable results fail. |
> | **3. Remove unconditional isolation/preservation claims** | **Met** | Current script, release-test comments, README and DESIGN use hygiene-only separation and unspecified failure-state wording. |
> | **4. Attributable noexec results** | **Met** | `update-desk/crates/ud-exec/tests/helper_probe.rs:309` records results after the actual syscalls. Classification requires the ordered protocol and consistent process status. Only remount `EPERM`/`EACCES` permits automatic reporting. The real launcher’s marker follows both successful mounts. |
> | **5. Preserve skip rules** | **Met** | `update-desk/tests/support/skip.rs:65` retains exact-`1` permission, uncaptured reporting and conservative attribute-error handling. Stand-in assertions execute before noexec classification. Accepted root-account exceptions remain bounded. |
> | **6. Literal guard and bounded notice lint** | **Not met** | The exact-path exception, inclusion of the guard’s own source, literal detection and best-effort lint labeling are correct. Traversal error handling remains defective: P283-C1. |
> | **7. Documentation and completion status** | **Not fully met** | Historical responses are marked superseded; batch 1 correctly awaits review; renderer deferral and keyring decision remain narrow and unresolved respectively. The claim that every source is scanned or the guard fails is still stronger than the implementation because of P283-C1. |
> | **8. Focused verification evidence** | **Met on the supplied evidence** | The reported real runs and inspected fixtures cover the requested boundaries. Remount-refusal coverage is honestly identified as fixture-only; the real bind failure requires explicit permission. I did not reproduce these runs. |
>
> For the release check, I found no path to successful completion with the final `release-check: ok` while A1 is false under its stated assumptions. The scanners read the selected paths directly. No subsequent operation in the reviewed flow modifies those artifacts.
>
> The Cargo-inside-test arrangement is sound within that scope. The outer test uses the test profile; child release invocations explicitly select release independently. Package/test metadata inherited through `CARGO_*` does not enable child features or select their profile. Caller build configuration and flags remain common to the hook/plain invocations. The reported build-lock experiment supports this arrangement; unsupported execution configurations fail rather than produce success.
>
> I found no private operational details in the new changes. P281-C1 is superseded by the accepted contract, and C2/C3 are answered. Full closure of C4 and batch 1 awaits P283-C1.
>
> Review was read-only: no edits, builds, tests or commits.

---

## Part 2 — Responses

- **C1 (Low), answered in 09fd983.** The guard inspects each entry
  without following links, and an entry it cannot inspect is the
  guard's failure, never one outside the scanned set. A symbolic link
  is refused (designer's call: the trees have none; following one could
  leave the tree or loop, skipping one could hide sources), as is a
  non-regular file named `*.rs`. The new test
  `the_literal_guard_fails_on_an_entry_it_cannot_inspect` covers a
  listable but unsearchable crate directory and a link to a directory
  and to a source; DESIGN's completeness claim now holds. Confirmed at
  P284, which closes P282's requirements 6 and 7.
