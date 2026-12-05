# GPT-6 Astra review P29: findings and responses

- **Review:** GPT-6 Astra, round P29 (2026-10-27), of the P28 fixes to
  Task 13 (secret store and redactor), range `10ddb64..412a94e`, in its
  own worktree.
- **Verdict:** changes required: 2 Important (C1, C2), 1 Minor (C3).
  P28-C3 resolved; C1 and C2 partially (the remainders are P29-C1, C2).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text. Three links to the reviewer's scratch
are reduced to their link text; nothing else is changed.

---

## Part 1 — Review text (P29)

> P29: changes required — Critical: 0 / Important: 2 / Minor: 1.
>
> **Task 13 is not yet acceptable.** Reviewed `10ddb64..412a94e`.
>
> P28 dispositions:
>
> - **P28-C1 — Partially resolved.** Both original masking reproductions pass with the intended fail-closed assertion. Registration after an exact redacted flush still exposes key text: P29-C1.
> - **P28-C2 — Partially resolved.** Duplicate forms and occurrence-vector amplification are fixed. Pattern-list processing still defeats the claimed linear work bound: P29-C2.
> - **P28-C3 — Resolved.** Both escape regressions pass and detect removal of the respective escape checks. The P27 correction accurately retracts the earlier explanation.
>
> **P29-C1 — Important — Registration protection misses discarded context outside masking mode**
>
> Location: `update-desk/crates/ud-core/src/redact.rs:717`.
>
> Reproduction:
>
> 1. Register `abcdefgh`.
> 2. Push `"abcdefgh".repeat(200)`. Output is `[REDACTED]`; 64 bytes remain held. Adjacent matches permit an exact flush without entering masking.
> 3. Register `"abcdefgh".repeat(30) + "SYNTHETIC_PRIVATE_TAIL"`.
> 4. Push the tail and finish.
>
> Results:
>
> ```text
> Stream:     [REDACTED]SYNTHETIC_PRIVATE_TAIL
> Whole text: [REDACTED]
> ```
>
> The discarded prefix was redacted; none of this key’s text had been shown before registration. The documented inability to recall published text therefore does not explain this leak.
>
> All four tested variants fail: immediate finish, flushing with filler, entering masking after registration, and registration immediately before `finish` with the tail already buffered. `note_new_keys` updates `seen_added` but protects discarded context only when `masked_until` is present.
>
> **Suggested fix:** account for discarded protected context across exact flushes and masking exits, extending protection on registration wherever a new occurrence could cross that context. Add all four regressions.
>
> Reproduction and output.
>
> **P29-C2 — Important — Per-scan memoization still permits quadratic pattern processing**
>
> Location: `update-desk/crates/ud-core/src/redact.rs:435`.
>
> Each newly encountered match state enumerates its entire pattern list. Memoization bounds repeated visits to that state, but not the total list lengths.
>
> Instrumented production scanning, using keys `"a".repeat(8..=N)` and `B = 16N` input bytes, performed:
>
> - `N=256`, `B=4,096`: **31,125 pattern evaluations**.
> - `N=512`, `B=8,192`: **127,765 evaluations**.
> - `N=1,024`, `B=16,384`: **517,653 evaluations**.
>
> These are deterministic operation counts, excluding construction and sorting. The cache is recreated for every scan. Scan work includes `Σ match_len(state)` over visited states, which is quadratic for this family.
>
> Temporary interval storage and cache entries are bounded by input bytes. Duplicate generations now produce identical counts. However, bounded output does not establish bounded processing work. Existing comparison sorts also need accounting in any strict linearity claim.
>
> **Suggested fix:** move longest-pattern computation into matcher construction, or enforce a fail-closed processing budget. Add operation-count tests; removing memoization currently passes all 38 shipped core unit/redactor integration tests.
>
> Instrumented results.
>
> **P29-C3 — Minor — Character-boundary rounding lacks a shipped regression**
>
> Locations: `update-desk/crates/ud-core/tests/redact.rs:778`; production rounding at `update-desk/crates/ud-core/src/redact.rs:755` and `:812`.
>
> Removing both rounding calls passes all 38 shipped core unit/redactor integration tests. Reviewer cases using an ASCII match chain, a newly registered longer key, and unescaped emoji detect either call’s removal independently:
>
> ```text
> start byte index 414 is not a char boundary;
> it is inside '😀' (bytes 413..417)
> ```
>
> Unmodified code passes. **Suggested fix:** add unescaped multibyte filler cases covering masking exit and masked finish. Escaped-chain fixtures can conceal this issue because their decoded views also supply character-boundary intervals.
>
> Reviewer tests.
>
> **Satisfactory findings**
>
> The pinned aho-corasick 1.1.5 implementation copies failure-state matches into the NFA states and preserves those lists in the DFA. Standard unanchored traversal exposes the required suffix matches.
>
> At any shared end position, the longest interval contains every shorter interval. Consequently, both union and strict-interior coverage are preserved. Monotone decoded-to-source span mapping preserves that containment. Checks passed across 1,000 DFA cases and 2,000 generated source-view cases.
>
> The original chain retained its bounded behavior: 1,000/2,000/4,000/8,000 input bytes required 10,280/19,841/38,533/75,915 scanned bytes in 64-byte chunks; maximum holding stayed at 384 bytes.
>
> Multiple additions during masking, retirement, mask extension through re-trimming, and Unicode rounding passed the exercised cases. Six shipped mutations were detected, including both escape-check removals.
>
> **Verification**
>
> All Cargo runs used `$HOME/.cargo/bin`, `--offline --locked -j 4`, and P29 scratch build/temp directories.
>
> - `cargo test -p ud-core -p ud-secrets -p ud-exec -p ud-store`: **314 passed, 1 ignored**.
> - Adapted `reviewer_p24` through `reviewer_p28`: **34 passed, 3 ignored**.
> - Instrumented invariant/work tests: **6 passed**.
> - P29 tests: **2 passed, 1 failed**, demonstrating four disclosure variants.
> - Restored-source unit/redactor, P28, growth and passing P29 checks: **46 passed**; the known disclosure test was explicitly excluded and separately reconfirmed failing.
> - `cargo fmt --all -- --check` and `git diff --check`: passed.
>
> Not verified: exhaustive concurrent interleavings, real OS keyrings, non-Linux behavior, power-loss durability, or future integration. No `ud-web` tests, external network access, SSH, inference, prohibited-directory reads, commits or pushes were used.
>
> Final integrity: branch **`t3/redactor-stream-safety`**, HEAD **`412a94e44cd78cb1d58aaf217d4b9588a32a308a`**, **clean**. Tracked files were untouched; scratch production source was restored byte-for-byte. **1.91 GiB** of build output was removed.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P29-C1 | Registration protection misses discarded context outside masking mode | A stream records whether any text has left its buffer. When it sees a key added and has dropped text, it masks at least the new longest encoding past the start of what it holds, whether it was masking or not; if it was not, it starts a mask and shows a marker (unless its output already ended in one). This fails closed and may hide text after the key. A stream that has dropped nothing still holds everything, so it needs no mask. | `key_added_after_a_redacted_flush_stays_hidden` (the review's four variants: finish at once, flush filler, masking afterwards, tail already buffered), `several_keys_added_while_masking` (the review's multiple-addition case with `Z`, `界` and `😀` filler in 1-, 5- and 1,000-character chunks). `holdback_grows_when_key_saved` now expects the space before the key to be hidden with it. | Resolved |
| P29-C2 | Per-scan memoization still permits quadratic pattern processing | The longest form at each match state is computed once, when the keys change: a walk over the automaton's reachable states reads each state's match list once. A scan does one transition and at most one map lookup per byte and reads no match list. Construction costs grow with the automaton (states × 256 transitions plus the match lists it already stores); adding a 512-character key took 4.5–7.9 ms in a release build. DESIGN 9.4 now states the per-push cost as `O(B log B)` for the interval sort rather than linear. | `scanning_does_not_walk_match_lists` (unit test: counts match-list reads; the nested `a`×8..128 family reads lists during construction and none while scanning 2,048 bytes), `coverage_is_bounded_by_the_text`, `many_overlapping_keys_stay_bounded`. | Resolved |
| P29-C3 | Character-boundary rounding lacks a shipped regression | Added the review's unescaped multi-byte cases. | `mask_ends_round_to_character_boundaries` (`界` and `😀` filler, finishing at once and leaving masking first, new keys of 30–35 characters). | Resolved |

**Mutation checks.** Five mutations, all detected: new keys handled only
while masking, no marker when a new key starts a mask, no rounding when
leaving masking, no rounding at a masked `finish`, and match lists read
while scanning.

**Verification.** `cargo test --workspace`: 545 passed, 2 ignored; clippy with
`-D warnings` and `cargo fmt --check` clean. The reviewer's three P29
reproductions pass.
