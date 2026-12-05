# GPT-6 Astra review P28: findings and responses

- **Review:** GPT-6 Astra, round P28 (2026-10-27), of the P27 fixes to
  Task 13 (secret store and redactor), range `51589c9..10ddb64`, in its
  own worktree.
- **Verdict:** changes required: 2 Important (C1, C2), 1 Minor (C3).
  P27-C2 and C3 resolved; C1 partially (the remainder is P28-C2).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text. Four links to the reviewer's scratch
are reduced to their link text; nothing else is changed.

---

## Part 1 — Review text (P28)

> P28: changes required — Critical: 0 / Important: 2 / Minor: 1.
>
> Reviewed `51589c9..10ddb64`. **Task 13 is not yet acceptable.**
>
> **P27 dispositions**
>
> - **P27-C1 — Partially resolved.** The backward rescanning loop is gone, scanning occurs outside the mutex, and the original chain now has bounded holding and linear cumulative work for fixed-size chunks. The broader work-bound claim still fails for many overlapping occurrences: P28-C2.
> - **P27-C2 — Resolved.** Adapted delete/replace reproductions pass. The original `SlotRef` survives journalling; substituted stores leave operations pending. Restoration and reconciliation tests pass.
> - **P27-C3 — Resolved.** Truncated markers are rejected. Shipped tests also cover nonhexadecimal, uppercase, oversized and newline-terminated markers.
>
> **P28-C1 — Important — Growing the matcher set during masking can expose a newly registered key’s tail**
>
> Locations: `update-desk/crates/ud-core/src/redact.rs:648`, `:670`, `:731`.
>
> Reproduction using the default chain limit:
>
> 1. Register `%61bcdefgh` and `bcdefgha`.
> 2. Push `"%61bcdefgh".repeat(200)`. Output is `[REDACTED]`; only **167 bytes** remain buffered.
> 3. Register `"%61bcdefgh".repeat(30) + "SYNTHETIC_PRIVATE_TAIL"`.
> 4. Push `SYNTHETIC_PRIVATE_TAIL`, then finish.
>
> Stream output:
>
> ```text
> [REDACTED]SYNTHETIC_PRIVATE_TAIL
> ```
>
> Whole-text output:
>
> ```text
> [REDACTED]
> ```
>
> The same failure occurs when additional filler forces masking exit before `finish`. Both cases pass against P27’s implementation and fail against P28.
>
> The key’s prefix precedes registration, but no prefix was published—it was already masked. Increasing `L` cannot recover discarded context, so the claim that every occurrence crossing the mask remains visible no longer holds. A control supplying the entire new key after registration passes.
>
> **Suggested fix:** track matcher changes and fail closed when previously discarded context is insufficient, or retain lookbehind based on the maximum supported key encoding. Cover both masking exit and masked finish.
>
> Evidence: reproduction results, P27 comparison.
>
> **P28-C2 — Important — Occurrence materialization defeats the stated work and memory bound**
>
> Locations: `update-desk/crates/ud-core/src/redact.rs:357`, `:401`, `:700`.
>
> Forms are not deduplicated across generations. Every overlapping occurrence is collected, copied into grouping inputs and sorted before the chain limit is applied.
>
> For the same **4,096-byte** input of repeated `a`, with **`L = 60`**:
>
> - One generation of `aaaaaaaa`: **4,089 occurrences**.
> - 32 identical generations: **130,848 occurrences**.
> - 256 identical generations: **1,046,784 occurrences**.
>
> The last case needs approximately **16.75 MB for the occurrence tuples alone**, before additional vectors. Yet `held()` remains **131 bytes** in every case.
>
> This also occurs with distinct nested keys: lengths 8 through 128 produce **487,509 occurrences** for the same input. Deduplicating generations alone therefore does not establish the advertised bound.
>
> For buffered input size `B` and occurrence count `M`, the implementation has worst-case work **O(B + M log M)** and temporary storage **O(B + M)**. Neither the holding test nor the chain limit bounds `M`.
>
> **Suggested fix:** deduplicate identical forms across generations, then bound occurrence processing through a union-oriented matcher or an explicit fail-closed work budget. Test temporary processing costs as well as retained text.
>
> Evidence: deterministic work counts. These are operation counts, not timing estimates.
>
> **P28-C3 — Minor — The surviving escape-exit mutation is safety-relevant and lacks regression coverage**
>
> Locations: `update-desk/crates/ud-core/tests/redact.rs:638`; incorrect explanation at `update-desk/docs/reviews/astra-p27.md:129`.
>
> Removing escapes from masking-exit groups passes the shipped tests. It can nevertheless split a `\\` escape, change subsequent backslash pairing, and expose an encoded key that the whole-text scan redacts.
>
> A reproduction uses the P27 chain, bridge key `r"bcdefghabcdefg\"`, key `abcdefgh`, and tail:
>
> ```rust
> r"abcdefg\\abcdefgh"
> ```
>
> With appropriate filler, the mutation exposes the encoded `abcdefgh` tail. This reproduces with the **default chain limit**, both when removing escapes from exit and when removing them from finish. Unmodified code passes.
>
> **Suggested fix:** add both regressions and correct the claim that the mutation cannot expose secret text. Keep the current escape checks.
>
> Evidence: default-limit mutation failure.
>
> **Satisfactory findings**
>
> For a fixed matcher set, the context argument is sound: distinct escape units do not strictly overlap across these three single-layer decoders; repeated representations of the same unit are harmless. Starting at an escape-aligned boundary preserves suffix decoding, and retained context covers occurrences crossing the mask.
>
> The strict-group sweep matched backward and forward fixpoints across 5,000 generated interval sets. Another 2,000 generated texts passed escape compatibility and aligned-suffix checks. Existing exact-agreement reproductions pass, and the shrinking-`L` masking test passes.
>
> For the original P27 chain in 64-byte chunks, cumulative scanned bytes were **10,280 / 19,841 / 38,533** for inputs of **1,000 / 2,000 / 4,000 bytes**; maximum held text remained **384 bytes**. The original cumulative rescanning problem is resolved for that chain.
>
> I found no remaining demonstrated substituted-store completion path in the inspected file-store operations and reconciliation.
>
> **Verification**
>
> Cargo used `PATH=$HOME/.cargo/bin:$PATH`, `--offline --locked -j 4`, and P28 scratch target/temp directories.
>
> - `cargo test -p ud-core -p ud-secrets -p ud-exec -p ud-store`: **309 passed, 1 ignored**.
> - Adapted `reviewer_p24` through `reviewer_p27` tests: **30 passed, 3 ignored**.
> - Restored-source `redact`, `ops`, and `stores` tests: **49 passed**.
> - P28 targeted tests: **3 passed, 1 failed**, demonstrating C1 in both exit paths.
> - Internal sweep/decoder invariant tests: **2 passed**.
> - Mutation checks detected overlap, masking, context, marker, store-identity and marker-grammar removals. New tests detect the shipped escape-exit survivor.
> - `cargo check --workspace`, `cargo fmt --all -- --check`, and `git diff --check`: passed.
>
> Not verified: real OS keyrings, non-Linux behavior, power-loss durability or future Task 14 integration. No `ud-web` tests were run. No external network access, real-host SSH, inference, prohibited-directory reads, commits or pushes were used.
>
> Final integrity: branch **`t3/review-p28`**, HEAD **`10ddb640142b6370cb11fba9584af76a301e4b0d`**, **clean**. Scratch production-source mutations were restored byte-for-byte; **2.17 GiB** of build output was removed.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P28-C1 | Growing the matcher set during masking can expose a newly registered key's tail | The redactor counts added keys. A stream that is masking and sees the count change extends its mask to at least the new longest encoding past the start of what it holds: an occurrence of the new key that began in dropped text ends within that. Re-trimming the context keeps the extended mask. This fails closed and may hide filler after the key; the output never shows key text. Text a stream already showed before a key was saved cannot be recalled (DESIGN 9.4). | `key_added_while_masking_stays_hidden` (the review's sequence, finishing at once and leaving masking first, with the suffix in 1-, 5- and 1,000-byte chunks so the context is re-trimmed before the tail arrives), `key_retired_while_masking` (the review's shrinking-`L` case). | Resolved |
| P28-C2 | Occurrence materialization defeats the stated work and memory bound | Identical forms across generations are compiled once. Occurrences are no longer listed: one scan over an `aho_corasick` DFA (standard semantics) records, at each end position where a form ends, only the longest form ending there, from a per-scan cache of each match state's longest pattern. That is at most one interval per byte per view, and its union, as well as the set of points strictly inside an interval, equals that of every occurrence, so redaction, cuts and masking are unchanged. Work and memory per push are linear in the bytes held, independent of how many keys or generations overlap. | `coverage_is_bounded_by_the_text` (unit test: the review's 4,096-byte run with 256 identical generations and with nested keys of 8 to 128 characters gives at most one interval per byte per view and the full span), `many_overlapping_keys_stay_bounded` (121 nested keys and 64 extra generations over 20,000 bytes: exact result, bounded holding; 0.12 s with the long-chain test in a release build), `overlapping_occurrences_are_all_redacted` (now with two forms ending at the same place). | Resolved |
| P28-C3 | The surviving escape-exit mutation is safety-relevant and lacks regression coverage | Added the review's two cases (zero limit, default limit; finishing at once and leaving masking first). The P27 record's explanation is corrected in place, marked as a correction. Escape checks are kept at masking exit and at a masked `finish`. | `masking_exit_keeps_escape_alignment`. | Resolved |

The review's `longer_key_added_while_masked` reproduction asserts exact
equality with the whole text; with the fail-closed mask the stream hides
some filler the whole text shows, so that assertion fails by design. The
shipped test asserts that only filler is shown, never more than the whole
text shows.

**Mutation checks.** Six mutations, all detected: new keys ignored while
masking, re-trimming forgetting the extended mask, the shortest instead of
the longest form per end position, every pattern per position reported
(the unit test's bound), and escapes left out at masking exit and at a
masked `finish`. Compiling identical forms once is not tested separately:
with one interval per byte it changes only the automaton's size.

**Verification.** `cargo test --workspace`: 541 passed, 2 ignored; clippy with
`-D warnings` and `cargo fmt --check` clean.
