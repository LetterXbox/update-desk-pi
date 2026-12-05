# GPT-6 Astra review P201: the follow-up to P198 and P199

- **Review:** GPT-6 Astra, round P201 (2026-11-07), in its own worktree,
  of `git diff 8a76b1f..9708e25`: the follow-up that P198's and P199's
  responses promised, made by Opus 5.5 through a helper session. A
  verified absence needs a consistent stored read; checker and tests
  share one producer of the upstream read; the registry timeout test
  records transport errors and writes its scripts through a child; the
  lock and signer tests are strengthened. Code read only; the reviewer
  did not compile or run the tests.
- **Verdict:** **accepted**, with no findings and non-blocking notes. No
  private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`9708e25`.

---

## Part 1 — Review text (P201)

> **ACCEPTED**
>
> No P201-C findings requiring changes in `git diff 8a76b1f..9708e25`. The scoped follow-ups are correct. Task 27b part 2 was excluded.
>
> Non-blocking notes:
>
> - **P199-C1 is addressed.** Absence requires `version: None`, `eligible: None`, and `unparsed: 0`; digest reads additionally require fewer than two listed releases. Contradictory fields and ambiguous digest results therefore offer Re-check. The entire No-verdict branch returns Re-check or Nothing, never Update. References: update-desk/crates/ud-core/src/update_row.rs:442; update-desk/crates/ud-core/src/update_row.rs:474.
>
> - **The predicate has the appropriate limits.** Multiple out-of-channel digests also produce Re-check because the stored summary cannot distinguish them from ambiguity. A deliberately fabricated, internally consistent absence summary remains indistinguishable from a real one; this is a consistency check, not evidence authentication. Neither limitation introduces Update authority. References: update-desk/crates/ud-core/src/version/mod.rs:320; update-desk/crates/ud-core/src/update_row.rs:433.
>
> - **The producer extraction preserves evidence and checker results.** `UpstreamOutcome::fetched` calls the same selector with the same scheme, channel and pin, and assigns exactly the previous four fields. Serialization, acquisition metadata and evaluation remain unchanged. Keeping `CHECKER_VERSION` at `checker-9` is correct: no stored input evaluates differently. The new tests exercise the actual selector, including channel exclusions, pins, malformed versions and digest ambiguity. References: update-desk/crates/ud-adapters/src/checker.rs:447; update-desk/crates/ud-core/src/checker.rs:298; update-desk/crates/ud-core/src/checker.rs:320; update-desk/crates/ud-core/src/checker.rs:43; update-desk/crates/ud-core/tests/checker.rs:3304.
>
> - **P199-C2 is addressed.** The recording transport preserves results and captures underlying errors. The timeout assertion requires exactly one `Timeout: timed out`, alongside the timeout outcome and elapsed-time bounds. The `ETXTBSY` mechanism is sound: close-on-exec does not prevent a forked child from temporarily retaining a writable descriptor before exec. Opening the script only in the writer child, then waiting for that child to exit, eliminates this specific inheritance race. It does not establish that this caused the historical flake; “probable” remains a hypothesis. References: update-desk/crates/ud-adapters/tests/checker_acquire.rs:39; update-desk/crates/ud-adapters/tests/checker_acquire.rs:75; update-desk/crates/ud-adapters/tests/checker_acquire.rs:703; update-desk/crates/ud-adapters/src/transport/process.rs:60.
>
> - **Both P198 additions are meaningful.** The lock test now requires SQLite’s `DatabaseBusy` code. The signer test retains revision 1 and the original scope while updating the stored offset, checks refusal beyond both limits for act and status, then verifies recovery at −120,000 ms. References: update-desk/crates/ud-store/tests/enrolments.rs:1266; update-desk/crates/ud-web/tests/request_keys.rs:166; update-desk/crates/ud-web/tests/request_keys.rs:198.
>
> No additional regression or newly introduced private operational material was found in the scoped diff.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5)

The review is accepted as written; its notes need no change.

### Notes

- The follow-up to P198 and P199 is closed. The `ETXTBSY` explanation of the earlier flake stays a hypothesis, as the review says; if the test fails again, its failure output now shows the transport error.
- This change touches documentation only, so the follow-up's verification stands: 1958 passed, 0 failed, 13 ignored; all 310 root-ns tests passed.
