# GPT-6 Astra review P26: findings and responses

- **Review:** GPT-6 Astra, round P26 (2026-10-27), of the P25 fixes to
  Task 13 (secret store and redactor), range `d173bf8..f76349a`, in its
  own worktree.
- **Verdict:** changes required: 4 Important (C1–C4), 1 Minor (C5).
  P25-C1 to C4 resolved; C5 partially (the remainder is P26-C4).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text. A sentence pointing to the reviewer's
scratch is removed; nothing else is changed.

---

## Part 1 — Review text (P26)

> P26: changes required — Critical: 0 / Important: 4 / Minor: 1.
>
> Reviewed `d173bf8..f76349a`. **Task 13 is not yet acceptable.**
>
> **P25 dispositions**
>
> - **C1 — Resolved for escaped-base64 holdback.** The bound now includes every matcher form; the original reproduction passes. A separate streaming defect remains below.
> - **C2 — Resolved.** JSON-only, percent-only and mixed interpretations work, including literal escape-looking sequences.
> - **C3 — Resolved.** Executor and HTTP tests confirm quiescence returns the same redacted detail it stores.
> - **C4 — Resolved.** Tainted verification versions and paths produce `verify_unavailable` without publishing an observation. Both were tested.
> - **C5 — Partially resolved.** Missing-directory operations now return `Unavailable`; reopening the store can still incorrectly complete deletion.
>
> **P26-C1 — Important — Merged matches let streaming flush beyond its safe boundary**
>
> Locations: `update-desk/crates/ud-core/src/redact.rs:274`, `:504`.
>
> Adjacent matches are merged into arbitrarily long spans. `split_stream` then treats that merged span as though its length were bounded by `L`, extending the flush through potentially incomplete matches.
>
> Reproduction with two valid synthetic keys:
>
> ```text
> Saved: abcdefgh
> Saved: abcdefghSYNTHETIC_PRIVATE_TAIL
>
> push 1: "abcdefgh" repeated 31 times
> push 2: "SYNTHETIC_PRIVATE_TAIL"
> finish
> ```
>
> Holdback is 239 characters. Streaming produces:
>
> ```text
> [REDACTED]SYNTHETIC_PRIVATE_TAIL
> ```
>
> Whole-text redaction produces only `[REDACTED]`.
>
> Evidence: `adjacent_matches_must_not_flush_prefix_of_longer_key` fails. Randomized cross-view cases also expose escape fragments after flush extension. Adjacent matches alone can produce different marker counts.
>
> Suggested fix: preserve the uncertain original suffix or maintain explicit masking state across flushes. Do not apply an individual-match length argument to merged spans; preserve escape boundaries after any boundary adjustment. Add overlapping-key and adjacent-match tests across chunk partitions.
>
> **P26-C2 — Important — Monitoring errors bypass HTTP redaction**
>
> Locations: `update-desk/crates/ud-web/src/routes/monitoring.rs:139`, `:986`, `:105`.
>
> Discovery and identity checks convert transport errors directly to response messages. With the synthetic key registered in the shared redactor, both endpoints return:
>
> ```json
> {"error":"could not connect: synthetic-private-secret","error_class":"connect"}
> ```
>
> Evidence: `discovery_error_must_be_redacted` and `identity_error_must_be_redacted` fail against the actual owner router.
>
> Suggested fix: pass dynamic error messages through the shared redactor before serialization, including enrollment’s shared error-conversion path.
>
> **P26-C3 — Important — Successful monitoring results persist and display secrets**
>
> Locations: `update-desk/crates/ud-web/src/routes/monitoring.rs:1010`, `:725`, `:727`.
>
> Two existing ingestion paths bypass redaction:
>
> - Discovery accepts version `1.2.3+synthetic-private-secret`, stores it in `suggestions.observed_version`, and renders it on Monitoring.
> - An identity probe returning username `synthetic-private-secret` stores it in `host_identity` and returns it unchanged in HTTP JSON.
>
> Both reproductions register the key before invoking the routes.
>
> Evidence: `discovery_suggestion_must_not_persist_secret` and `identity_result_must_not_persist_secret` fail, confirming persistence and presentation.
>
> Suggested fix: inspect externally derived fields before persistence. Reject tainted identity or executable configuration fields; omit or reject contaminated version evidence. Scrub display-only text.
>
> **P26-C4 — Important — Reopening a missing store makes incomplete deletion appear finished**
>
> Locations: `update-desk/crates/ud-secrets/src/file.rs:65`; `update-desk/crates/ud-secrets/src/ops.rs:254`.
>
> Reproduction:
>
> 1. Save a key, then rename its store directory.
> 2. Attempt journalled deletion: correctly remains `Deleting`.
> 3. Drop the store handle and reopen the original path.
> 4. `FileStore::open` creates an empty replacement directory.
> 5. Reconciliation receives `NotFound` and marks the operation `Done`, while the original credential remains in the renamed directory.
>
> Evidence: `reopening_missing_directory_must_not_complete_delete` fails with `Done` instead of `Deleting`; the original credential file still exists.
>
> Suggested fix: distinguish first-time initialization from opening an existing credential store. Preserve enough store identity to refuse cleanup against a newly created or substituted root.
>
> **P26-C5 — Minor — Two new safeguards lack effective regression coverage**
>
> Locations: `update-desk/crates/ud-core/tests/redact.rs:450`; `update-desk/crates/ud-exec/tests/redaction.rs:153`.
>
> Mutation results:
>
> - Removing the percent-only view leaves all shipped `redact` tests passing. Their URL example also works through mixed decoding.
> - Removing verification’s path check leaves the shipped tainted-verification regression passing; it supplies `program_path: None`.
>
> Suggested fix: add a percent-only example containing literal `\u0061` alongside `%2F`, and a successful verification version paired with a tainted path. My added tests pass normally and fail under those respective mutations.
>
> **Satisfactory findings**
>
> The revised length calculation covers the longest supported encoding of every individual matcher form, including base64 fragments and Unicode. The compact span lengths accommodate all decoder outputs.
>
> The fast-path skip is sound: without that view’s escape introducers, decoding contributes no different matches. Disabling the skip preserved the tested results.
>
> Original randomized tests—1,200 cases—and another **3,150 deterministic encoding/partition cases** passed. These cover both base64 alphabets, alignments, Unicode, mixed escapes and escape-looking keys. They do not establish universal stream agreement; P26-C1 disproves it.
>
> **Verification**
>
> Cargo commands used `PATH=$HOME/.cargo/bin:$PATH`, `--offline --locked -j 4`, and scratch build/temp directories.
>
> - `cargo test -p ud-core -p ud-secrets -p ud-exec -p ud-store`: **292 passed, 1 ignored**.
> - P25 reproductions: **10 passed, 3 ignored**. Updated the observation assertion to expect absence, matching the intended fix.
> - P24 reproductions: **10 passed**.
> - Targeted `ud-web` tests: quiescence HTTP/storage regression passed; four monitoring assertions reproduced C2/C3. **These used the suite’s loopback HTTP fixtures and fake transports.**
> - Eight safeguard-removal mutations: six caught by shipped regressions; two survived as described in C5 and were caught by added reviewer tests.
> - Restored-source focused tests: **42 passed**.
> - `cargo check --workspace`, `cargo fmt --all --check`, and `git diff --check`: passed.
>
> Removed **3.1 GiB** of build output.
>
> I did not verify real OS keyrings, non-Linux behavior, power-loss durability, or future Task 14 integration. No external network access, real-host SSH, model inference, prohibited-directory reads, commits or pushes were used.
>
> Final integrity: branch `t3/review-redaction-holdback`; HEAD `f76349a4ef197ba19697f7887410620fd867657c`; **clean**, with no tracked-file changes.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P26-C1 | Merged matches let streaming flush beyond its safe boundary | `split_stream` works on single, unmerged matches and the cut only moves back, to the start of any escape or match it would split; merged spans never move it forward. Every match starting before the cut is complete and found as in the whole text. The stream remembers whether its output ended in a redacted match, so an adjacent match adds no second marker and stream output equals whole-text output exactly. | `adjacent_matches_never_flush_a_prefix_of_a_longer_key` (the review's two pushes and four chunkings), `adjacent_matches_one_marker_in_streams`, `overlapping_cross_view_matches_stream_exactly` (1,500 random texts of eight overlapping keys in JSON, percent and mixed encodings, random chunking, exact agreement). The reviewer's five P26 reproductions, including 3,150 extended cases, pass. | Resolved |
| P26-C2 | Monitoring errors bypass HTTP redaction | Enrollment's shared error conversion (`remote`) and discovery's error mapping pass host and transport text through the shared redactor. | `discovery_and_identity_errors_are_redacted` (owner router, fake transport). | Resolved |
| P26-C3 | Successful monitoring results persist and display secrets | Discovery drops a discovered version holding a saved key; a name, record ID or probe table holding one withholds the suggestion, counted in a new `withheld` field of the response, which the Monitoring page's discovery message reports (`static/app.js`). An identity whose user name or uid holds a saved key is refused with an `identity` error and not stored. | `tainted_discovered_version_is_dropped` (stored suggestion and page), `tainted_discovered_name_is_withheld`, `tainted_identity_is_refused_not_stored`, `clean_identity_is_recorded`. | Resolved |
| P26-C4 | Reopening a missing store makes incomplete deletion appear finished | `FileStore::create` makes a store once (an existing directory is refused) and writes a random identity to a `store-id` marker; `FileStore::open` never creates and needs the marker. Every call checks the marker against the handle's identity. Journalled slots record the store identity (`SlotRef`), and `reconcile` leaves an op pending when the store for its backend has another identity. `CredentialRef` carries the identity for Task 14 to persist; PLAN Task 14 records the create/open rule. | `a_new_store_at_the_old_path_does_not_finish_a_delete` (the review's sequence: reopening fails, an empty directory is not a store, a newly created store leaves the op `deleting` with the key in the moved directory, the original store back in place finishes it), `create_once_open_many`, `substituted_store_is_unavailable_to_a_live_handle`. | Resolved |
| P26-C5 | Two new safeguards lack effective regression coverage | Added the review's percent-only example and a verification with a clean version from a tainted path. | `percent_only_view_keeps_backslash_escapes_literal`, `tainted_verification_path_is_not_evidence`. | Resolved |

A consequence of C1, now stated in DESIGN 9.4: a chain of matches
overlapping across views is held back until the chain ends, however long
it is.

**Mutation checks.** Sixteen mutations detected: the old `split_stream`
(three new tests fail), the cut moving forward to a crossing match's end,
the cut ignoring matches, marker state ignored, percent-only view removed,
verification path check removed, enrollment and discovery errors
unredacted (two), identity taint unchecked, tainted version kept, tainted
name kept, reconcile ignoring the store identity, a handle ignoring the
marker, `open` creating the directory, `create` adopting an existing
directory (detected once the test also tried an empty existing directory).

**Verification.** `cargo test --workspace`: 527 passed, 2 ignored; clippy with
`-D warnings` and `cargo fmt --check` clean.
