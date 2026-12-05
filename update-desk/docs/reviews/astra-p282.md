# GPT-6 Astra review P282: the contract for Part D batch 1's release check and skips

- **Review:** GPT-6 Astra, round P282 (2026-11-15), in its own worktree,
  at `44d2f84`: a contract round on the coordinator's proposal, after
  P279 to P281 kept finding the next layer of the release script and
  the skip rules. Code read only; nothing was built or run.
- **Verdict:** **direction accepted with amendments.** The release check
  promises only success (a two-part success signal, exact artifacts from
  a real JSON decoder, both final scans last); after a failure the
  release paths are unspecified, and hook isolation is hygiene, not a
  guarantee. An automatic noexec skip needs an attributable `EPERM` or
  `EACCES` from the mount itself. The source guard makes a literal claim
  with one exact exception. Eight acceptance requirements are listed at
  the end; met, they answer P281-C1 to C4.
- **Responses:** built in 81179b0 and 09fd983; confirmed at P284.

Part 1 reproduces the review text.

---

## Part 1 — Review text (P282)

> **P282 verdict: Amend and accept the direction.** The contract can be bounded and testable without requiring physical hook isolation. Automatic noexec skipping needs stronger evidence than a failed command, and the source guard must make a literal-source claim only.
>
> This is a contract review, not acceptance of the implementation. I read the specified files and P279–P281; I made no edits, builds, tests or commits.
>
> - **A1 — Amend.** Use this positive promise:
>
>   > Exit status 0 **and** the final line `release-check: ok` mean that, for each named program, a successful plain-release Cargo invocation in this run selected the reported artifact; that exact artifact passed the defined static and hook-signature checks; and no subsequent script-controlled operation modified it before exit. A corresponding hook-enabled artifact passed its marker check in this run.
>
>   Three qualifications belong in the contract:
>
>   1. **Cargo may reuse its cache.** “Built in this run” must mean a successful build invocation, not necessarily a new compiler execution. If new compilation is intended, it needs separate enforcement; I do not require it.
>   2. **“Last step that touched it” means last potentially modifying operation.** Reads and reporting are harmless. Writes from later builds, including builds of the scanner tests or the other program, are not.
>   3. **The positive control establishes marker detectability for the selected build configuration.** It does not prove detection of arbitrary unmarked hooks. “Static/hook-free” should refer to the established ELF checks, known signatures and trusted source/feature configuration.
>
>   Hook and plain builds must use the same effective target and release configuration, apart from the intended hook feature and output-directory difference.
>
> - **A2 — Accept.** After any unsuccessful or interrupted run, the release paths are unspecified and must not be shipped on that run’s authority. This includes a pre-existing hook artifact, an absent file and an incomplete replacement. No preservation or cleanup guarantee is required.
>
>   A printed success line without successful process completion is insufficient. A later failed run can invalidate files checked by an earlier successful run.
>
> - **A3 — Accept, with precise wording.** **Physical separation is not required under A1/A2.** Its earlier necessity followed from the promise that failure could never leave hooks at a release destination. With that promise withdrawn, even sequential hook/plain builds at the same destination can satisfy the contract.
>
>   A separate target-directory argument is reasonable hygiene. Say:
>
>   > Hook builds use a separate target-directory setting as hygiene; physical isolation is not guaranteed.
>
>   Avoid saying they are physically “somewhere separate” unless that is established. A fresh directory and pre-write realpath comparison are optional, not acceptance requirements. There is no required cold-build cost.
>
>   The remaining obligation is ordering: finish every potentially overlapping write before the final scans. Lexically different directories cannot justify assuming that a later operation cannot modify an already-scanned artifact.
>
>   I would remove the containment check if its only purpose was the abandoned isolation guarantee. If retained as a diagnostic, it must not be described as proof of physical containment.
>
> - **A4 — Amend.** Accept the non-adversarial scope, with an explicit distinction between outside writers and the script’s own work:
>
>   > The check assumes trusted Cargo, compiler, linker, build scripts and test execution; stable source/configuration during the run; and no independent process modifying its inputs or output trees. It does not defend against maliciously prepared trees or tools that falsify build or check results.
>
>   Ordinary writes performed by the script’s Cargo children remain its responsibility. Calling them “build-script writes” cannot exclude normal behavior that invalidates A1.
>
>   Default output paths, relative target directories, `CARGO_TARGET_DIR`, `build.target-dir`, and a supported single target triple must resolve correctly or produce an explicit failure. Multiple targets must be refused. Under A2, that refusal need not occur before the first hook write.
>
> - **A5 — Amend: the following are required.**
>
>   **Use a real JSON decoder.** `cargo metadata` provides configuration/package information; its output still requires JSON parsing. Actual executable paths must come from each build’s `compiler-artifact` messages, not a path reconstructed from metadata.
>
>   Select exactly one artifact for the expected workspace package and binary target, with the expected build configuration. A basename match alone is insufficient. Build failure, malformed JSON, missing/ambiguous artifacts and unusable paths must prevent success. Keep diagnostics separate from the JSON stream.
>
>   Carry the decoded absolute path unchanged to the scanner, overriding a stale `UD_RELEASE_ARTIFACT`. Correct quoting/encoding is required; explicitly rejecting unsupported path characters is acceptable if documented. Adding JSON tooling also requires documenting and checking that prerequisite.
>
>   Each required scanner must actually execute and pass; a zero-test filtered run is insufficient. Complete all potentially modifying operations before the final scans of **both** programs. Print success only after both are verified.
>
>   Under A4, no descriptor pinning, filesystem locks, atomic publication, hash manifest or zero-duration scan-to-exit interval is required. The promise concerns the checked files at successful completion, not their permanence afterward.
>
> - **B1 — Amend.** Stage attribution is the right structure, but it must distinguish:
>
>   - tool discovery **and actual execution**;
>   - successful namespace entry;
>   - successful preparation of the bind mount;
>   - the noexec remount attempt and result.
>
>   An executable permission bit or `command -v` is not proof that execution succeeded. Namespace entry is not proof that the initial bind succeeded. Markers must identify the operation and its result; a marker printed immediately before launching `mount` does not prove that `mount` ran.
>
>   Parse an explicit probe protocol and process status. Keep ordinary diagnostics out of that classification. `LC_ALL=C` is useful for readable diagnostics but is not classification evidence.
>
> - **B2 — Amend.** Accept automatic report-and-pass only for the narrowly established remount refusal, with the stand-in assertions still executed.
>
>   Tool and namespace failures require the named skip variable to be exactly `1`; otherwise they fail. Specify that variable and document the noexec test’s use of it. Values such as unset, empty, `0` and `true` do not authorize skipping.
>
>   Under the proposed remount-only contract, **initial bind failure is a preparation failure**, not automatically a remount refusal. It must fail or use the explicit skip permission. Do not silently expand stage 3 to include every failure inside the namespace.
>
>   Also apply attribution to the **real test execution**, not only its preliminary capability probe. The current real case expects shell status 126. That status must be attributable to executing the helper **after successful mount setup**, rather than to a failure to execute `mount` or another setup command. A successful preliminary probe alone does not establish that.
>
> - **B3 — Reject “any non-zero mount exit is enough”; require attributable errno evidence.** An ordinary `mount` exit status can represent malformed arguments, missing paths, preparation failures, internal errors or capability denial. Staging alone does not distinguish them.
>
>   For automatic capability refusal, require a structured result showing that the intended mount syscall, with the controlled fixture and intended flags, returned **`EPERM` or `EACCES`**. A small Rust probe or a mode of an existing test executable is sufficient; a new standalone package is unnecessary.
>
>   Other errors fail conservatively. Failure to execute the probe, abnormal termination, missing/malformed results or contradictory status must not become automatic capability skips. Human-readable stderr remains diagnostic only.
>
>   This establishes an operationally defined permission refusal. It does not identify every policy responsible for that refusal or classify every unsupported kernel/filesystem.
>
> - **B4 — Accept, with a wording correction.** Keep `ENOTSUP`/`EOPNOTSUPP` as the accepted unsupported result for the existing Linux xattr/ACL probes.
>
>   Say other errors **fail conservatively because they are not classified as unsupported**. Do not claim they necessarily prove defective test setup. That qualification was already part of P281’s acceptance.
>
> - **C1 — Amend, then accept.** The literal substring rule is preferable to another Rust parser. The shared module owns the names; named functions or constants are both acceptable.
>
>   Define the scanned file set explicitly. Scanning all `.rs` files under the workspace’s `crates/` and `tests/` source trees is a simple way to include integration tests, support modules and inline unit tests. Read/enumeration failures must fail the guard.
>
>   **There must be only one exact-path exception: the shared module.** In particular, the existing blanket exemption for `skip_rule.rs` must go. Its detector needle, example variable names and fixtures need to use shared definitions or reside in the shared module. Another file merely ending in `tests/support/skip.rs` must not inherit the exemption.
>
>   Comments are included; no comment parser is needed. Describe the result accurately:
>
>   > No scanned source outside the shared module contains the literal substring `UD_SKIP_`.
>
>   That does not prove that a name cannot be assembled dynamically, escaped or supplied from elsewhere. Ordinary call sites must use the shared API; the guard is not a semantic proof of every environment read.
>
> - **C2 — Accept.** A best-effort notice lint is acceptable. It need not become a Rust parser and need not be removed.
>
>   Describe its supported forms and limitations, including other macro delimiters, indirect/computed messages, custom logging, and silent early returns. Its test name and comments must not claim that it proves all skips use the shared rule. Manual review establishes the current skip inventory.
>
> - **D — Amend.** Synchronize the script’s comments and failure messages, README, DESIGN, PLAN, shared-helper documentation, guard documentation, and both release-test module comments. The latter also currently promise that hook builds never occupy release destinations.
>
>   Historical review findings should remain historical. Mark superseded response claims as superseded and record why the new contract answers them. Do not present “implemented, awaiting review” as accepted.
>
>   The renderer exception stays limited to **the root-only omitted negative assertion in `executable_means_executable_by_this_user`**, with its positive assertion still running. It is not an exemption for all of `render.rs`, all renderer tests, or the source guard. The broad “never a silent ok” wording must acknowledge this Task 31 deferral.
>
>   Keyring retention remains the documented unresolved owner decision. It must not be reported as completed decision-56 removal; resolving it is not a new prerequisite for accepting these batch-1 fixes. The accepted removals and migrations remain accepted. Batch-2 gaps, weak assertions and table merges remain outside this round.
>
> **The complete batch-1 acceptance requirements are:**
>
> 1. Implement A1/A2’s success-only guarantee, including cache wording, exact artifact selection, both-program final-scan ordering and the two-part success signal.
> 2. Use proper JSON decoding and preserve the decoded artifact path through scanner invocation. Support or explicitly refuse the stated Cargo configurations.
> 3. Remove unconditional isolation, preservation and failure-cleanup claims. Physical isolation itself is optional.
> 4. Implement attributable noexec stages, errno-based automatic refusal, explicit permission for tool/namespace/preparation skips, and setup-versus-helper-execution attribution in the real case.
> 5. Preserve the accepted whole-test/partial-test rules, exact-`1` permission, uncaptured reporting, root-account exceptions and conservative attribute-error policy.
> 6. Implement the literal source guard with one exact exception, including the guard’s own source; label notice detection as best effort.
> 7. Align all current documentation and completion status, retaining the narrowly identified renderer deferral and unresolved keyring decision.
> 8. Supply focused verification evidence for these boundaries: successful release checks and cache reuse; supported nondefault paths/target configuration; refusal of multiple or ambiguous artifacts and malformed reports; build/scan failure and zero-test selection; no false success after interruption; noexec execution/preparation failures versus qualifying errno results; exact-`1` behavior; and literal detection in comments, multiline uses and the guard’s own source. Parser/control-flow fixtures can cover unavailable environments; report real capability coverage honestly. No artifact-preservation test after failure is required.
>
> **Would this fully answer P281 C1–C4? Yes, once implemented and verified against these amendments.** C1 is superseded by withdrawing the isolation guarantee; C2 is answered by attributable operation/error evidence; C3 by the explicit unspecified failure state; and C4 by the literal guard and accurately bounded notice lint. Agreement on this contract alone does not close the findings against HEAD.

---

## Part 2 — Responses

- **The eight acceptance requirements were built in 81179b0.** The
  release check is the ignored `release_check` in
  `ud-root/tests/release_check.rs`, run by `scripts/release-check.sh`: all
  builds first, `serde_json` decoding with exact artifact selection, the
  scanners run directly on the decoded paths, and success printed only
  after both final scans (1 to 3). The noexec probe records `mount(2)`'s
  results with a new `UD_SKIP_NOEXEC` (4); the skip rules are kept (5);
  the literal guard and the best-effort notice lint (6); the documents and
  status (7); the evidence was reported with the round (8). On the build
  host the namespace's bind mount is refused with `EPERM`, a preparation
  failure, so the automatic remount refusal is covered by fixtures only.
- **Requirement 6 and 7's remaining defect (P283-C1), answered in
  09fd983.** The guard's traversal fails on any entry it cannot inspect and
  refuses symbolic links, so every source under its trees is scanned or
  the guard fails.
