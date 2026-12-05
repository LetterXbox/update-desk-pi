# GPT-6 Astra review P273: Task 28c Part B batch 2 accepted

- **Review:** GPT-6 Astra, round P273 (2026-11-15), in its own worktree,
  of `git show a2aa5ff` (the answer to P272-C1) and of batch 2 as a whole
  (f179522, 3b7a760, a2aa5ff). Code read only; nothing was compiled or
  run.
- **Verdict:** **accepted with changes.** Batch 2 is accepted in code;
  P272-C1 is fully answered. One documentation Low (C2) and one older
  Medium, recorded as its own follow-up (C1).
- **Responses:** C2 corrected in DESIGN 14.5 *As built (audit A-M6)*; C1
  queued in PLAN Task 28c Part B.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to `a2aa5ff`.

---

## Part 1 — Review text (P273)

> **ACCEPTED WITH CHANGES**
>
> 1. **P273-C1 — Medium — Pre-existing account-version readers can start additional requests after Stop. Separate follow-up; not a batch 2 blocker.**
>
>    **Evidence:** `update-desk/crates/ud-exec/src/run.rs:2497` awaits one `ItemReads::installed` call. Its production implementation delegates without a Stop callback at `update-desk/crates/ud-web/src/pi_runs.rs:364`. Within that call, `pip_metadata` sends successive requests at `update-desk/crates/ud-adapters/src/checker.rs:996`, `:1028` and `:1065`. Registry readers search at `:787`, then dispatch the version program at `:918`.
>
>    **Failure scenario:** Stop arrives during the first listing or executable search. Subsequent listings, the metadata read, or the version program still start. The outer verification deadline bounds this work but does not enforce Stop between requests.
>
>    **Required change:** Track a separate fix that carries run admission through the installed-reader stack and checks it before each transport/request dispatch, including helper batches. Propagate cancellation as `Halt::Stopped`, rather than ordinary missing evidence. Preserve ordinary checker behavior through unconditional admission. Cover both metadata and registry readers, asserting no subsequent dispatch, `STOPPED_AFTER_CHANGE`, `host_unknown` and quarantine.
>
>    These paths predate all three batch 2 commits and were not introduced or expanded by A-M6. They prevent a blanket claim that the **entire verification path** starts nothing after Stop, but do not invalidate the completed listener fix.
>
> 2. **P273-C2 — Low — The new documentation overstates where Stop is observed and the nature of registry reads.**
>
>    **Evidence:** `update-desk/docs/DESIGN.md:14566` says Stop is observed “at the root version read,” followed by “They only read.” However, `update-desk/crates/ud-exec/src/run.rs:1959` and `:1965` can skip that root check. Registry readers execute a program through `update-desk/crates/ud-adapters/src/checker.rs:918`.
>
>    **Failure scenario:** An account-only registry reader finishes after Stop; the root-version function returns without checking Stop. The next applicable guarded operation observes it. Calling this filesystem-only reading also understates the program execution involved.
>
>    **Required change:** Describe detection as occurring at the next applicable run admission check. Distinguish metadata file reads from registered version-program execution as the account. Keep the limitation explicitly recorded as P273-C1, separate from A-M6 completion.
>
> **P272-C1 is fully answered.** The unconditional check at `update-desk/crates/ud-exec/src/run.rs:2657` gates the fetch after successful, missing, failed or timed-out listener acquisition. Earlier listener checks propagate Stop unchanged. The stopped handler produces the required outcome and quarantine (`:3960`, `:3999`, `:4031`). The shared reader, predicate and checker’s always-admit behavior remain intact.
>
> The three new tests exercise the requested boundaries and assert all required outcomes. By inspection, removing the new check would reach the fake HTTP reader, which records every invocation, and fail their no-fetch assertions. The two earlier Stop tests now also assert host uncertainty and quarantine.
>
> **Batch 2 (`f179522`, `3b7a760`, `a2aa5ff`) is acceptable in code**, with the documentation correction above and the separate Medium follow-up recorded. No further blocker in the A-M6 listener path; no new finding against A-M7 or P246-C4.
>
> Review only: no files changed, builds or tests run. Reported test and mutation-test results were not independently rerun.

---

## Part 2 — Responses

- **C1 (Medium), queued.** A separate follow-up in PLAN Task 28c Part B:
  carry the run's admission through the account's version readers and
  check it before each request, with tests for both reader kinds.
- **C2 (Low), corrected.** The DESIGN note now says a Stop is seen at the
  run's next applicable Stop check, distinguishes the metadata file read
  from running the registered version program as the account, and points
  to C1 as a limitation outside A-M6.
