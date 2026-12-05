# GPT-6 Astra review P220: Task 28 Part C2, fixes for review P218

- **Review:** GPT-6 Astra, round P220 (2026-11-08), in its own worktree,
  of `git diff 7f6bc85..1380856`: the answers to P218, made by Opus 5.5
  through a helper session. `--state` is resolved once to an absolute
  path and used for the store and every state-derived SSH path; the
  restarted follower retries failed ledger reads; expired claims and
  skipped items return the run id they ended. Code read only; the
  reviewer did not compile or run the tests.
- **Verdict:** **accepted**, with no findings and non-blocking notes.
  P218-C1 to C3 were found closed. This closes Task 28 Part C2. No
  private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`1380856`.

---

## Part 1 — Review text (P220)

> **ACCEPTED**
>
> Reviewed `git diff 7f6bc85..1380856` and P218 Part 2. No concrete defects found; P218-C1, C2 and C3 are closed. Part B2’s account helper was excluded.
>
> Non-blocking notes:
>
> - **C1:** Resolution, validation, store opening and SSH construction use the same absolute state path. Avoiding canonicalization correctly preserves symlink rejection. Enrolment, capability probes and pinned runs derive their paths from that checked directory; no relative or unchecked state-derived SSH path remains in the reviewed production flow. References: update-desk/crates/update-desk/src/main.rs:213, update-desk/crates/update-desk/src/main.rs:430, update-desk/crates/update-desk/src/main.rs:494, update-desk/crates/ud-web/src/routes/monitoring.rs:631, update-desk/crates/ud-web/src/pi_runs.rs:215.
> - **C2:** Failed reads consume the same five-attempt budget, with waits of 1, 2, 4 and 8 seconds. A successful “not running” read stops retries; exhaustion after failed reads still attempts uncertainty recording and logs persistence failure. The stored command bound remains unchanged. References: update-desk/crates/ud-web/src/pi_runs.rs:396, update-desk/crates/ud-web/src/pi_runs.rs:428.
> - **C3:** Expiry and skipping return the persisted run ID, and every affected production caller uses it consistently. References: update-desk/crates/ud-store/src/runs.rs:698, update-desk/crates/ud-store/src/run_record.rs:663, update-desk/crates/ud-exec/src/prestart.rs:158, update-desk/crates/ud-exec/src/dispatch.rs:296, update-desk/crates/ud-exec/src/run.rs:2781.
> - **Tests:** The fake-SSH test checks actual transport arguments. The retry seam exercises the production loop and is appropriate because the existing fault layer cannot inject read failures. Recovery, exhaustion, failed uncertainty writes and terminal-state reads are covered. Store and execution tests verify resumed IDs. These tests were inspected, not executed.
> - DESIGN and PLAN agree with the changes. No regression or private operational material was found in the additions.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5)

The review is accepted as written; its notes need no change.

### Notes

- **Task 28 Part C2 is closed**, after rounds P216, P218 and P220, together with owner decision 47's Stop batch and decision 46's resume of items caught while claimed. Pi-performed updates now run from `serve --pi-updates` for apt items and, once Part B2b installs the account helper, for user-level items. Part B2's fixes for P219 are in progress.
- This change touches documentation only, so the P218 verification stands: 2178 passed, 0 failed, 16 ignored; all 310 root-ns tests passed.
