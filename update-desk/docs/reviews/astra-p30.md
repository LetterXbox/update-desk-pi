# GPT-6 Astra review P30: findings and responses

- **Review:** GPT-6 Astra, round P30 (2026-10-27), of the P29 fixes to
  Task 13 (secret store and redactor), range `412a94e..15d90d6`, in its
  own worktree.
- **Verdict:** **accepted**: 1 Minor (C1). P29-C1 to C3 resolved. Task 13
  is acceptable.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text. A link to the reviewer's scratch is
reduced to its link text; nothing else is changed.

---

## Part 1 — Review text (P30)

> P30: accepted — Critical: 0 / Important: 0 / Minor: 1.
>
> Task 13 is acceptable. Reviewed `412a94e..15d90d6`.
>
> P29 dispositions:
>
> - **P29-C1 — Resolved.** All four original disclosure variants pass, including registration followed directly by `finish()`. Additional checks cover empty pushes, registration before first push, retirement/pruning, masking entry, and marker bookkeeping.
> - **P29-C2 — Resolved.** Nested-key reproductions through `N=1024` perform **zero match-list reads during scanning**. Construction now bears that work. The documented `O(B log B)` bound accounts for sorting.
> - **P29-C3 — Resolved.** The shipped Unicode regression detects removal of either rounding call independently; both mutations panic inside an emoji.
>
> **P30-C1 — Minor — Direct-finish registration protection lacks a shipped regression**
>
> Location: `update-desk/crates/ud-core/tests/redact.rs:937`; protected production call: `update-desk/crates/ud-core/src/redact.rs:854`.
>
> The `"buffered"` variant calls `push("")` after registering the key. Consequently, it exercises registration detection in `step()`, not independently in `finish()`.
>
> Evidence: replacing `finish()`’s `note_new_keys(&m)` call with an empty string passes **all 42 shipped core unit/redactor tests**. The original P29 reproduction then fails:
>
> ```text
> Stream:     [REDACTED]SYNTHETIC_PRIVATE_TAIL
> Whole text: [REDACTED]
> ```
>
> Suggested fix: add a variant that buffers the tail, registers the longer key, then calls `finish()` **without any intervening push**. Also assert marker emission when previously emitted output ends in plaintext. Unmodified production code passes both cases.
>
> Mutation evidence.
>
> Satisfactory findings:
>
> - The constructor starts at the scanner’s unanchored start state and explores all 256 outgoing byte transitions from every discovered state. By reachability, every state scanning can visit is covered. The pinned DFA implementation makes every match state special.
> - Independent checks passed across **1,000 suffix-match cases, 2,000 source-view cases, and 300 generated pattern sets**, preserving both coverage unions and strict-overlap groups.
> - A **216-sequence registration matrix** found no newly exposed tail text or duplicate adjacent markers. Direct-finish marker checks also passed.
> - Five mutations were detected: masking-only registration handling, missing start marker, either missing rounding call, and scanning match lists.
> - Construction cost is finite but substantial at maximum Unicode lengths. Four synthetic 512-character keys produced approximately **8.6 MB of DFA storage for ASCII** and **75.1 MB for four-byte Unicode**, with **4.3 million / 18.8 million** walk transitions respectively. These are deterministic size/work counts, not latency measurements. The DFA storage predates this change; I found no new blocking construction-cost defect.
>
> Verification used the permitted scratch copy, `$HOME/.cargo/bin`, and `--offline --locked -j 4`:
>
> - `cargo test -p ud-core -p ud-secrets -p ud-exec -p ud-store`: **318 passed, 1 ignored**.
> - P29 reproductions: **3 passed**.
> - Supplemental invariant run: **7 passed**, including five review-specific tests.
> - Final restored-source run, `-p ud-core --lib --test redact --test reviewer_p29 --test reviewer_p30`: **49 passed**.
> - `cargo fmt --all -- --check` and `git diff --check`: passed.
>
> Not verified: exhaustive concurrent interleavings, release-build save latency, real OS keyrings, non-Linux behavior, or power-loss durability. No `ud-web` tests, external network access, SSH, inference, prohibited-path reads, commits, or pushes.
>
> Final integrity: branch **`t3/review-stream-redaction`**, HEAD **`15d90d67944dddc6c8aa58a69f93833290bdfab8`**, **clean**. Tracked files remained untouched. Scratch production source was restored byte-for-byte; approximately **1.71 GiB** of build output was removed.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P30-C1 | Direct-finish registration protection lacks a shipped regression | Added both cases the review asks for: the tail buffered, the longer key saved, then `finish()` with no push between, after output ending in a marker (no second marker, no tail) and after output ending in plain text (a marker is added, no tail). | `key_added_just_before_finish`; replacing `finish()`'s `note_new_keys` call with an empty string now fails it. | Resolved |

On the construction-cost note: saving a key rebuilds the automaton and
walks its states. A release-build check of four keys (64, 128, 512 and
512 ASCII characters) took 0.4, 1.3, 4.5 and 7.9 ms to add. Keys are saved
by the owner in Settings, not by remote input; the cost is noted in DESIGN
9.4.

**Verification.** `cargo test --workspace`: 546 passed, 2 ignored; clippy with
`-D warnings` and `cargo fmt --check` clean.
