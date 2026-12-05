# GPT-6 Astra review P110: the pause hook and the stage A record

- **Review:** GPT-6 Astra, round P110 (2026-10-30), in its own worktree,
  of `git diff bbcc2d6..c13fbd6`: the test-only pause hook and dispatch
  fault points used for VM stage A's guest resets, and PLAN's record of
  the stage.
- **Verdict:** **changes required**: one Medium and four Low findings.
  The hook's placement and its exclusion from ordinary builds were judged
  sound. Stage A was judged incomplete. No private detail was found. The
  owner choices Q1 to Q6 were not judged.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that line breaks are
written as backslashes.

---

## Part 1 — Review text (P110)

> **CHANGES REQUIRED** — the hook placement is sound, but the new crash-results record overstates the evidence it describes.
>
> 1. **P110-C1 — Medium — `update-desk/docs/PLAN.md:2836`**
>    “npm unchanged/updated” and one dispatch row do not establish how many times the installer executed. Repeating an install can leave the same version and dispatch count. The planned append-only marker evidence (line 2773) is not recorded.
>    **Fix:** state the independent execution-count evidence before and after recovery for each reset point. If unavailable, qualify the observations and explicitly leave the marker/no-replay criterion open. Record the reached-point acknowledgement and cache configuration for these runs too.
>
> 2. **P110-C2 — Low — `update-desk/crates/ud-store/src/durable_tests.rs:912`**
>    File existence can become visible before `std::fs::write` finishes, so the immediate content assertion can race with an empty report. An assertion failure before `kill` also leaves the deliberately permanent child alive; dropping `Child` does not terminate it.
>    **Fix:** poll for the complete expected report with a deadline and early-child-exit detection; use cleanup that kills and reaps the child on failure. Clear inherited `UD_TEST_FAILPOINT` and `UD_TEST_KILL_FILE` so the pause test is isolated.
>
> 3. **P110-C3 — Low — `update-desk/crates/ud-exec/src/lib.rs:840,865`**
>    The new automated test exercises a backup point, not either dispatch point. Removing or moving these calls would leave it passing.
>    **Fix:** add focused ordinary and supervised dispatch tests asserting a committed dispatch and zero transport calls at `after_commit`, and a completed transport result with no recorded exit at `before_exit_record`. Cover the intentional bypass when `kept == false`.
>
> 4. **P110-C4 — Low — `update-desk/crates/update-desk/Cargo.toml:27`; `update-desk/docs/DESIGN.md:2992`**
>    “Never in a release build” is a policy, not a compiler guarantee. Explicit `test-faults`, including through feature unification or `--all-features`, enables the machinery regardless of profile. DESIGN’s statement that only `ud-exec` dev-dependencies enable it is now stale.
>    **Fix:** document the new explicit CLI feature and distinguish an ordinary production build from a fault-enabled build. Preserve the production-artifact exclusion check.
>
> 5. **P110-C5 — Low — `update-desk/docs/PLAN.md:2712,2867`**
>    The stage requires a synthetic record under `docs/trials/`, but that directory is absent. The results also retain an unresolved-sounding `partial/` owner-decision paragraph despite the completed decision at line 2751.
>    **Fix:** provide the required sanitized trial record or explicitly mark it outstanding; label the `partial/` paragraph as historical and reference its resolution.
>
> The implementation otherwise checks out on inspection:
>
> - `pub` does not bypass the conditional compilation. No non-dev dependency enables `ud-store/test-faults` by default. Resolver 3 keeps the `ud-exec` dev-only activation out of an ordinary build.
> - `after_commit` follows the successful transaction commit and supervised hook, before transport invocation. A supervised hook can intercept execution first, but does not move this point past dispatch.
> - `before_exit_record` precedes evidence storage and `finish_dispatch` for a numeric exit with a retained lease. Lost-lease, signal and transport-error paths intentionally bypass it; it is not a universal process-exit hook.
> - Blocking a runtime worker indefinitely is acceptable for this disposable crash-injection purpose. It suspends this execution path, not necessarily every runtime worker, and does not maintain the lease.
> - A registered hook runs first; matching `UD_TEST_FAILPOINT` kills before pause handling. Setting both names identically therefore selects killing.
> - The test establishes report contents, short-term survival, withheld publication and external SIGKILL termination. It does not automate a guest reset or establish dispatch placement.
>
> **Stage A remains incomplete.** Outstanding work includes real `iH` coverage, the specified backup-before-dispatch restore trials, execution-count evidence for crash recovery, and the sanitized trial record. The APT record should explicitly reconcile cleanup/later-hook coverage with the reviewed `auxfiles/` exception. Proxy, SSH, helper, ownership and other durability results are stated; unsupported `update-success-stamp` is correctly disclosed. Report completion to the owner before requesting servers A authorization.
>
> No private material was found in the diff. I did not choose or endorse Q1–Q6.
>
> This review was **read-only, with no network requests**. No files were created, edited or committed; no builds or tests were run. The reported 1176 passing tests, 13 ignored tests, clippy results and binary-string checks remain author claims. `git diff --check` passed.

---

## Part 2 — Response matrix

| # | Finding | Response | Status |
|---|---|---|---|
| P110-C1 | Version and dispatch count did not prove how many times the installer ran | Agreed. The two resets were run again with fresh state and independent counts. The plan's appended marker could not be used: a wrapper around npm is refused by the desk's own check that npm runs on the registry's node. So the installer's runs were counted from npm's own per-run debug logs, with its log limit raised. Each reset was counted before the reset, after a `sync`, and again 40 seconds after recovery. After the commit: 0 and 0. Before the exit record: 1 and 1. PLAN and the trial record also give the reached-point report written before each reset, and the writeback cache mode. | Resolved |
| P110-C2 | The pause test could race the report, leave its child running, or inherit other fault variables | Agreed. The test now waits for the whole expected report, with a deadline, and fails if the child exits first. A guard kills and reaps the child however the test ends. `UD_TEST_FAILPOINT` and `UD_TEST_KILL_FILE` are cleared for the child. | Resolved |
| P110-C3 | No test showed where the two dispatch points sit | Agreed. A process-wide test hook, `on_failpoint_any`, works on multi-threaded runtimes. `dispatch_fault_points_sit_where_claimed` checks both points, for the ordinary executor and a supervised claim. At `dispatch.after_commit` the dispatch is committed, with no exit and 0 step runs. At `dispatch.before_exit_record` there is 1 step run and no exit recorded. Afterwards the exit is recorded. `lease_lost_during_step_quarantines` asserts that a lapsed lease never reaches `dispatch.before_exit_record`. Tests in that binary that run a step take a lock, so the process-wide hook sees only its own test. | Resolved |
| P110-C4 | "Never in a release build" overstated a build choice, and DESIGN was stale | Agreed. DESIGN 5.7 now names both ways the feature is enabled: `ud-exec`'s dev-dependencies, and `update-desk --features test-faults`. It says an ordinary build has none of it, which is checked by a search of the release binary. Any build with the feature, by flag or `--all-features`, is a test build, never shipped. It also lists the pause hook and the process-wide hook. | Resolved |
| P110-C5 | No trial record, and the `partial/` paragraph read as unresolved | Agreed. [trials/vm-stage-a.md](../trials/vm-stage-a.md) records the stage with synthetic names only. The `partial/` paragraph is marked historical and resolved, and points to the decision and to P109. | Resolved |
| Open items | `iH`, the backup-before-dispatch trial, run counts, the trial record, and APT cleanup against `auxfiles/` | Done on the VM. A half-installed package (`iHR`) read as unhealthy. A backup taken before an update that then ran was restored, in place and moved: each was refused until adopted, the old plan was refused, and the installer ran once in all. Run counts and the trial record are as above. After the stamp, the only lists writes were the `auxfiles/` links. One limit is recorded: in the failing-refresh run, the row's *Can't verify* came from the settings check, because a source file had been edited minutes before. The lists reason is unit-tested. | Resolved |

**Mutation notes.** `ud-store` `faults.rs` (`on_failpoint_any`,
`clear_failpoint_any`); tests in `ud-store/src/durable_tests.rs`,
`ud-exec/tests/durable.rs` and `ud-exec/tests/p18.rs`; DESIGN 5.7;
PLAN VM stage A; the new `docs/trials/vm-stage-a.md`.

**Verification.** `cargo fmt` is clean. Clippy passes with
`--workspace --all-targets --locked -- -D warnings`. 1177 Rust tests
pass, and 13 are ignored, in two full runs. `git diff --check` passes.
The new text was searched for private hostnames, addresses, paths,
account names and catalog identifiers, and none was found.
