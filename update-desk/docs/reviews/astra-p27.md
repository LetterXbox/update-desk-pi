# GPT-6 Astra review P27: findings and responses

- **Review:** GPT-6 Astra, round P27 (2026-10-27), of the P26 fixes to
  Task 13 (secret store and redactor), range `f76349a..51589c9`, in its
  own worktree.
- **Verdict:** changes required: 2 Important (C1, C2), 1 Minor (C3).
  P26-C1 resolved for correctness, C2, C3 and C5 resolved; C4 partially
  (the remainder is P27-C2).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text. Three links to the reviewer's scratch
are reduced to their link text; nothing else is changed.

---

## Part 1 — Review text (P27)

> P27: changes required — Critical: 0 / Important: 2 / Minor: 1.
>
> Reviewed `f76349a..51589c9`. Task 13 is not yet acceptable.
>
> **P26 dispositions**
>
> - **C1 — Resolved for correctness.** The adjacent-prefix reproduction passes. Exact stream/whole comparisons also pass across randomized encodings and partitions. A computational-cost issue remains below.
> - **C2 — Resolved.** Discovery and identity transport errors are redacted in actual owner-router responses.
> - **C3 — Resolved.** Tainted discovery versions are omitted, tainted suggestions withheld, and tainted identities refused without persistence.
> - **C4 — Partially resolved.** Missing roots, replacement stores during reconciliation, and substituted roots behind existing handles are handled correctly. Newly initiated operations can still lose the credential’s original store identity.
> - **C5 — Resolved.** Removing the percent-only view or verification path check now fails shipped tests.
>
> **P27-C1 — Important — Overlap chains cause quadratic scanning under the shared redactor lock**
>
> Location: `update-desk/crates/ud-core/src/redact.rs:511`; lock acquired at `:497`.
>
> Register synthetic keys `%61bcdefgh` and `bcdefgha`, then push `"%61bcdefgh".repeat(n)`. Raw and decoded matches form a continuous overlapping chain. The cut retreats through that chain, rescanning every escape and match on each iteration.
>
> Instrumentation counted source-span examinations:
>
> | Input bytes | Cut retreats | Span examinations |
> |---:|---:|---:|
> | 1,000 | 185 | 353,028 |
> | 2,000 | 385 | 1,466,028 |
> | 4,000 | 785 | 5,972,028 |
>
> The final cut is zero in each case. These are deterministic work counts, not timing estimates. Memory remains proportional to input, but one push performs quadratic work. Repeated fixed-size pushes along a growing chain can produce cubic cumulative work. Other redactor operations wait on the same mutex.
>
> Evidence: instrumented results.
>
> Suggested fix: compute the safe boundary without repeatedly scanning all spans, and bound cumulative processing of retained chains through incremental state or an explicit fail-closed limit. Preserve exact stream/whole agreement.
>
> **P27-C2 — Important — New delete and replace operations bind old slots to the supplied store**
>
> Locations: `update-desk/crates/ud-secrets/src/ops.rs:200`, `:239`, `:244`.
>
> Reproduction:
>
> 1. Save a credential in store A and retain its slot and store identity.
> 2. Move A away; create store B at the original path.
> 3. Open B and initiate deletion using the saved slot ID.
> 4. `delete` constructs a new `SlotRef` using **B’s** identity.
> 5. B returns `NotFound`; the journal becomes `Done`, while A still contains the credential.
>
> The equivalent replacement reports `old_removed = Ok(())` and becomes `Done` with the old credential still present. Reconciliation cannot repair either result because the original identity was discarded when constructing the operation.
>
> Both reviewer assertions fail against unchanged P27 code. This is a primitive/API finding; no future settings-route behavior is assumed.
>
> Evidence: delete and replacement reproductions.
>
> Suggested fix: accept the persisted `SlotRef` or equivalent identity-bearing credential reference for existing slots. Compare its backend and store identity with the supplied handle before cleanup, and preserve the original reference in the journal.
>
> **P27-C3 — Minor — Truncated file-store identities are accepted**
>
> Location: `update-desk/crates/ud-secrets/src/file.rs:140`.
>
> `read_marker` checks only the `store-` prefix followed by the generic identity parser. A private marker containing exactly `store-` successfully opens, despite the documented format requiring 32 hexadecimal digits.
>
> Evidence: `truncated_marker_is_corrupt` fails with successful opening instead of `Corrupt` in the store reproduction log.
>
> Suggested fix: validate the complete file-store identity grammar separately from generic backend identities; test truncated and nonhexadecimal suffixes.
>
> **Satisfactory findings**
>
> For a fixed matcher set, the backward-only correctness argument is sound: matches beginning before the initial cut are complete; retreating preserves that property; the final boundary crosses neither a selected match nor a decoding unit. Restarting each view there preserves its leftmost-longest scan. Marker continuation fixes adjacent-match output.
>
> Reviewer randomized coverage included 1,200 original cases, 3,150 extended encoding cases, and 2,000 cross-view cases strengthened to require exact agreement. The shipped 1,500-case overlap regression also passed.
>
> Existing-handle identity checks remain descriptor-relative after validation. Reconciliation correctly refuses replacement stores for both uncommitted and committed replacements. An interrupted creation leaving no marker fails closed: `open` returns `Unavailable`, and `create` refuses the existing directory.
>
> I found no additional demonstrated key-derived output bypass in the inspected current monitoring, check, executor and logging paths.
>
> **Verification**
>
> Cargo commands used `PATH=$HOME/.cargo/bin:$PATH`, `--offline --locked -j 4`, and P27 scratch target/temp directories.
>
> - `cargo test -p ud-core -p ud-secrets -p ud-exec -p ud-store`: **300 passed, 1 ignored**.
> - Adapted P24–P26 reproductions: **26 passed, 3 ignored**.
> - Targeted `ud-web` monitoring and reviewer tests: **9 passed**, using fake transports and suite loopback fixtures.
> - **15 safeguard-removal mutations detected**, including restoration of the old streaming implementation.
> - Restored-source focused tests: **56 passed**.
> - New store assertions: **2 passed, 3 failed**, demonstrating C2/C3.
> - `cargo check --workspace`, `cargo fmt --all --check`, and `git diff --check`: passed.
>
> Not verified: real OS keyrings, non-Linux behavior, power-loss durability, or future Task 14 integration. No external network access, real-host SSH, model inference, prohibited-directory reads, commits or pushes were used.
>
> Final integrity: branch `t3/review-redaction-store-identity`; HEAD `51589c9c110c3d1d9ded7d09ea5eebe220cce49c`; **clean**. Scratch source mutations were restored, and **3.21 GiB** of build output was removed.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P27-C1 | Overlap chains cause quadratic scanning under the shared redactor lock | The cut is found in one sorted sweep: the start of the group of strictly overlapping escapes and occurrences around it, which is the fixpoint the loop reached. A group reaching more than four times `L` before the cut is masked: one marker, the stream keeps only an escape-aligned context of `L` and an escape before the cut, and masking ends at the first point no occurrence or escape crosses. Holding and work per push are bounded by `L`, the limit and the chunk. Scanning uses an `Arc` copy of the automaton taken under the lock. While checking masking, a leftmost-longest scan proved to leave part of an overlapping key showing (`abcdefgh` + `efghijkl` in `abcdefghijkl` gave `[REDACTED]ijkl`); every path now redacts the union of all overlapping occurrences, which also makes masking independent of where a scan starts. | `long_chains_are_masked_with_bounded_holding` (the review's keys, a 40,000-byte chain in 1-, 7-, 64- and 1,000-byte chunks: holding bounded after every push, output equal to the whole text's; 0.11 s in a release build), `short_chains_are_exact`, `masking_never_shows_key_text` (1,500 random texts of ten overlapping keys and filler in disjoint alphabets, chain limits 0–63: only filler shows, never more than the whole text shows, and the trailing filler appears), `stream_finishing_while_masked_is_exact_for_match_chains`, `touching_escapes_do_not_form_chains`, `overlapping_occurrences_are_all_redacted`. The existing exact-agreement suites and the reviewer's P26 reproductions pass unchanged. | Resolved |
| P27-C2 | New delete and replace operations bind old slots to the supplied store | `delete` takes the slot as a `SlotRef` and `replace` takes `Option<(&SlotRef, &dyn SecretStore)>`; both journal the given reference unchanged and delete only through the store it names (`SlotRef::is_in`, shared with `reconcile`). Another store leaves `delete` failing with the op `deleting` and `replace` reporting `old_removed = Err(Unavailable)` with the op `committed`; reconciliation finishes either once the right store is back. `CredentialRef::slot_ref()` gives Task 14 the persisted reference (PLAN Task 14 updated). | `delete_through_another_store_stays_incomplete`, `replace_through_another_store_stays_incomplete` (the review's sequences: original identity journalled, state kept, key still in the moved store, then finished by reconciling with the original store restored). | Resolved |
| P27-C3 | Truncated file-store identities are accepted | The marker must be exactly `store-` and 32 lowercase hex digits. | `malformed_markers_are_corrupt` (`store-`, `store-0`, `store-not-hex`, upper case, one digit too many, a trailing newline, another backend's prefix). | Resolved |

The reviewer's `connected_overlap_chain` reproduction asserts that a
chain of 1,000 bytes or more shows nothing before `finish`; with the limit,
the stream now shows the marker early. Its total output still equals the
whole text's, as `long_chains_are_masked_with_bounded_holding` checks.
`chain_partitions_agree` passes.

**Mutation checks.** Twelve mutations, eleven detected: overlapping
occurrences replaced by a non-overlapping scan, no chain limit, masking
keeping all context, masking keeping too little, no marker when masking,
`finish` ignoring the mask, groups joined at a shared end point, the
identity check removed from slot deletion (shared by `delete`, `replace`
and `reconcile`), `delete` or `replace` journalling the supplied store's
reference (two), the marker parsed loosely. Removing escapes from the
masking end point survives: occurrences crossing that point are counted
either way, so it can change only how text after a masked run decodes,
never what masking hides. It is kept so the stream resumes on an escape
boundary.

**Correction (review P28-C3).** The explanation above is wrong. Leaving
masking inside a `\\` escape pairs the following backslashes differently
and can expose an encoded key the whole text redacts; the P28 response adds the
regression `masking_exit_keeps_escape_alignment`, which this mutation
fails.

**Verification.** `cargo test --workspace`: 536 passed, 2 ignored; clippy with
`-D warnings` and `cargo fmt --check` clean.
