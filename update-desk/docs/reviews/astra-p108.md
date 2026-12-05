# GPT-6 Astra review P108: re-review of the P107 fixes

- **Review:** GPT-6 Astra, round P108 (2026-10-29), in its own worktree,
  of `git diff 308ca99..6e155b7`, the responses to P107
  ([astra-p107.md](astra-p107.md)).
- **Verdict:** **changes required**: two Low findings, both about tests.
  P107-C1 and C3 were judged resolved; C2 partly. No production-code
  defect was found, and no private detail. The reviewer did not build or
  run the tests. The owner choices Q1 to Q6 were not judged.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths and line breaks
are written as backslashes.

---

## Part 1 — Review text (P108)

> **CHANGES REQUIRED** — P107-C1 and C3 are resolved. P107-C2 is partly resolved, but two test gaps remain. No new production-code defect was identified.
>
> | Finding | Judgment | Reason |
> |---|---|---|
> | P107-C1 | Resolved | The registry now distinguishes fixed `ls` behavior from host-configured sudo policy, network, logging and session effects, and acknowledges broader permissions. |
> | P107-C2 | Not fully resolved | Root-independent tests now exercise two scans, changing output, failures, host ID and exact argv; the fingerprint assertion covers the whole argv. However, the successful empty-result assertion stops before the emptiness gate, and the unrelated-listing-problem test bypasses the fallback entirely. The routing assertion checks host ID, not SSH account/destination fields. |
> | P107-C3 | Resolved | DESIGN specifies successful exit, complete stdout capture, conditional invocation and failure handling. Its revision history correctly distinguishes revision 7 introducing the command from revision 8 restating the contract; `probes.toml` has `rev = 8`. |
>
> 1. **P108-C1 — Low — `update-desk/crates/ud-adapters/tests/apt.rs:1436`: settings rejection masks the final partial-directory check.**\
>    `judge()` checks `SETTINGS` before rejecting `partial_nonempty`. Thus empty/empty reaching `SETTINGS` proves that no scan problem or stability mismatch blocked it, but does **not** prove that empty stdout permits `NoNewer`. Inverting the stdout-to-boolean assignment would still satisfy this assertion and both transition tests. The earlier tests that distinguish empty from nonempty still skip under root.
>
>    **Fix:** Give the simulated helper deterministic, sufficiently old settings metadata, then assert empty/empty → `NoNewer` and nonempty/nonempty → `LISTS`, retaining both transition cases. Also assert the SSH destination and account in the fake handler to complete the requested routing coverage.
>
> 2. **P108-C2 — Low — `update-desk/crates/ud-adapters/tests/apt.rs:1491`: unrelated-problem test does not exercise sudo fallback.**\
>    This test directly inserts a string into `AptReads.problems` and calls `judge()`. It would pass even if `scan()` incorrectly discarded every listing problem whenever the sudo fallback succeeded.
>
>    **Fix:** Inject both `partial/Unreadable` and an unrelated listing problem into the simulated helper response, return successful empty sudo output, and assert that the whole pass remains incomplete specifically because of the unrelated problem.
>
> The simulated helper’s existing mutation otherwise looks appropriate: it removes descendants of `partial/`, preserves the directory entry and metadata, and injects the unreadable marker consistently. It does not itself create a before/after identity change that could spuriously satisfy the `CHANGED` assertions.
>
> The `partial/` sudo-rule implementation across `d9395fa..6e155b7` is **not yet accepted**, pending these test corrections. This does not judge or endorse owner choices Q1–Q6.
>
> No private material was found in the reviewed diff. Review was **read-only, with no network requests**; no files were created or changed, and no builds or tests were run. The reported 1175 passing tests, 13 ignored tests and clean clippy remain author claims.

---

## Part 2 — Response matrix

| # | Finding | Response | Status |
|---|---|---|---|
| P108-C1 | The empty case stopped at the settings check, so it did not prove empty allows *No newer*; routing checked only the host ID | Agreed. The simulated helper now reports `/etc/apt` three hours older than the stamp, as on a settled host, so every other condition holds. `sudo_listing_runs_in_both_scans_on_the_rows_host` asserts that empty in both scans gives *No newer*, and that not empty in both gives *lists changed after the last recorded refresh*. Swapping the two would fail both. Each sudo call's destination is asserted as account, host and port (`deploy@remote.example.test:2222`), not only the host ID. The transition cases are kept. | Resolved |
| P108-C2 | The other-problem test bypassed the sudo fallback | Agreed. `other_listing_problems_still_block_with_sudo` now runs a whole pass. The simulated helper marks both `partial/` and an index entry unreadable, and the sudo listing succeeds empty in both scans. The pass stays incomplete, naming the index entry. | Resolved |

**Mutation notes.** Tests in `ud-adapters/tests/apt.rs` only.

**Verification.** `cargo fmt` is clean. Clippy passes with
`--workspace --all-targets --locked -- -D warnings`. 1175 Rust tests
pass, and 13 are ignored. `git diff --check` passes. The new text was
searched for private hostnames, addresses, paths, account names and
catalog identifiers, and none was found.
