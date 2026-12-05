# GPT-6.2 Astra review P336: the P335 answers (Batch 3 accepted)

- **Review:** GPT-6.2 Astra, round P336 (2026-11-21), in its own checkout,
  of `a9eb218` (the code answer) and Part 2 of
  `astra-p335.md`. Written by Opus 5.5 through helper sessions. Code read
  only.
- **Verdict:** **accepted for the intermediate build.** Batch 3 is
  accepted, and Batch 4 may proceed.
  - **Passed:** P333-2 paths 1 and 2 (on their second attempt), and P335
    new finding 1 (on its first attempt).
  - **New findings:** none.
  - No issue goes to the `astra-issue-resolver`.
- **Open deferrals, unchanged:** P331-3 and P331-4 close before the first
  release. P333-4 and P333-5 close before Stage 2's incident logins. The
  Batch 6 items keep their recorded gates.
- **Untested end to end:** the combined contention-and-later-Restore case.
  Astra rules the existing tests sufficient for this gate.

---

## Part 1 — Review text (P336)

> **Verdict — accepted for the intermediate build.**
>
> | ID | Status | Reason |
> |---|---|---|
> | P333-2 path 1 | Passed | Guarded upgrade/install and nonempty Restore both pass the comparison vector to the await-trigger recipient check. On a stale unit view, the wrapper compares the full settled vector under dpkg’s frontend lock and holds that lock through the reload and recheck. A covered-package mismatch returns before reload. `crates/ud-root/src/step.rs:476`, `:828`, `:1375`, `:1429`, `:2007` |
> | P333-2 path 2 | Passed | A guarded step failure either returns immediately or calls `failed_live_read`. That diagnostic has no route to `daemon-reload`. A stale view preserves the step’s original refusal, and another live-check error still records a parser mismatch. `crates/ud-root/src/step.rs:719`, `:735`, `:762` |
> | P335 new finding 1 | Passed | Restore verifies the manifest, performs the post-check and transfers the still-held lock to `finish`. The guard remains in scope through `live`, eliminating the final lock acquisition that could turn a verified Restore into a partial outcome. `crates/ud-root/src/step.rs:2020`, `:2025`, `:2028`, `:743`, `:747` |
>
> **New findings.** I found no new reachable defect introduced by `a9eb218`.
>
> **Evidence.** The recipient namespace test exercises both callers. It asserts zero reloads and no dpkg execution after drift, and one reload with success when the vector holds. The failed-step test’s stale unit view is sufficient because reload suppression is unconditional on that error path. `crates/ud-root/tests/root_ns.rs:22680`, `:22774`
>
> The contention test exercises upgrade. Restore’s own lock transfer is visible in source, and both callers enter the same `finish`. On the desk side, a successful package Restore produces `Known(backup)`, so a later Restore starts from the backup alone. The existing recovery test checks the empty package effect set and backup-version service guards on that later attempt. Together these cover the reported failure mechanism. The combined contention-and-later-Restore case remains untested end to end. `crates/ud-root/tests/root_ns.rs:22818`, `crates/ud-exec/src/run.rs:4843`, `:4863`, `:4991`, `crates/ud-exec/tests/run.rs:4741`
>
> The reported VM cases A6 and A7 provide regression evidence only. Direct coverage of the new branches comes from the namespace tests, all three of which reportedly failed against the previous wrapper. The reported workspace run had 2,808 passes, zero failures and four expected skips. The release check’s exact Cargo invocation and both success markers suffice for this intermediate gate. I reviewed source and recorded results without rerunning commands against a host.
>
> **Batch 3 is accepted. Batch 4 may proceed.** P333-1 and P333-3 passed in P335. P331-3 and P331-4 remain due before the first release, P333-4 and P333-5 before Stage 2 incident logins, and the Batch 6 items retain their recorded gates.
