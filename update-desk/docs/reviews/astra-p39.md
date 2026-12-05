# GPT-6 Astra review P39: findings and responses

- **Review:** GPT-6 Astra, round P39 (2026-10-28), of the P38 fixes to
  Task 14, range `44dae94..36d9f25`, in its own worktree.
- **Verdict:** accepted: 1 Minor (C1). P38-C1, C2 and C3 resolved. Task
  14 is acceptable.
- **Responses:** Opus 5.5, in the commit that adds this file. The Minor
  was answered without a further review round.

Part 1 reproduces the review text unchanged.

---

## Part 1 — Review text (P39)

> P39: accepted — Critical: 0 / Important: 0 / Minor: 1.
>
> Reviewed `44dae94..36d9f25`. Task 14 is acceptable.
>
> **P38 dispositions**
>
> - **P38-C1: resolved.** `count_keys` now distinguishes nested ranges: the original probe reports **1 → 2**. The HTTP edit returns **422**, and Monitoring gains no occurrence. Restoring longest-only counting makes both `count_keys_counts_each_occurrence` and `existing_text_keeps_its_place` fail.
> - **P38-C2: resolved.** `Catalog::coordination_members` supplies both rendering and `record:<id>:coordination`. The original HTTP probe returns **422**, with Review occurrences remaining **0 → 0**. Shipped tests cover both group-joining directions; removing the consuming-record check makes the regression test fail.
> - **P38-C3: resolved.** `step_contexts_count_at_each_step` fails when the per-step context check is removed. The independent `identity=default` probe also returns `HoldsKey`.
>
> **P39-C1 — Minor — Counting materializes every matching range**
>
> Locations: `update-desk/crates/ud-core/src/redact.rs:493`, `:513`, `:711`.
>
> With many nested current or retained keys, a modest catalog string causes substantial temporary allocation before validation can reject it.
>
> Evidence: a scanner containing the valid synthetic keys `"a".repeat(8)` through `"a".repeat(512)` produces **8,143,125 ranges** for **16 KiB** of repeated `a`, allocating a **128 MiB match vector**. Its cached length vectors occupy another **4,088,480 bytes**, excluding the DFA and map overhead.
>
> `matches` costs O(text bytes + emitted matches); `count_keys` additionally sorts those matches. Nested forms can make the cached length lists grow quadratically. Duplicate generations of the same key are deduplicated: the 128-generation probe confirms no scanner expansion.
>
> Suggested improvement: count distinct ranges incrementally, merging decoded-view matches by source position, without retaining the complete occurrence list. Preserve exact counting and fail closed if introducing a resource limit. This is nonblocking resource hardening; no exhaustion failure was tested.
>
> **Design and satisfactory results**
>
> No remaining design objection. DESIGN 6.8 now states the implemented distinct-source-range definition.
>
> An exhaustive form-search oracle agreed with the scanner across **724 synthetic texts**, including nested and overlapping keys, JSON/percent/Unicode encodings, base64, and mixed representations. No additional undercount or spurious count was found under that definition.
>
> Redaction retains `covered`: one transition and at most one lookup/output per byte per view. The shipped bounded-coverage tests and independent nested-key probe pass.
>
> I inspected Inventory, Monitoring, Review, and Batches, including host contexts, coordination peers, and effect-member listing names. I found no further missing consuming-record check within the stated catalog-only boundary.
>
> **Verification**
>
> All compilation ran on the build host using offline, locked Cargo with `-j 8`. `ud-web` tests used their own loopback fixtures; no provider requests or inference occurred.
>
> - `cargo build --offline --locked -j 8 -p update-desk`: passed; rebuilt before CLI probes.
> - `cargo test --offline --locked -j 8 --workspace --no-fail-fast`: **627 passed, 0 failed, 2 ignored**, both initially and after restoring mutations.
> - Copied P35–P38 integration probes: **44 passed, 3 expected failures**.
> - In-crate probes plus shipped unit tests: **21 passed, 1 expected failure**.
> - Review integration tests: **13 passed**.
> - New scanner probes: **3 passed**; all **4 targeted mutations detected**.
> - `cargo clippy --offline --locked -j 8 --workspace --all-targets -- -D warnings`: passed.
> - Local `cargo fmt --check` and `git diff --check`: passed.
>
> The four expected failures are exactly those identified in the brief: pending-slot retirement, HTML entities, the attestation case, and positional-array shifting.
>
> No browser execution, process-kill testing, peak-RSS measurement, or exhaustion testing was performed. Encoding coverage is focused, not exhaustive.
>
> Final integrity: branch `t3/review-counted-key-occurrences`; HEAD `36d9f2558020438caf6c2a7ade607bc40022e4c5`; clean index and working tree. All **392 tracked files**, including **389 product files**, remain unchanged. No commits or pushes. The temporary build-host directory was removed and its absence verified.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P39-C1 | Counting materializes every matching range | `count_keys` now returns `Option<usize>` and stops at `COUNT_LIMIT` (65,536 matches, 1 MiB of ranges) across the text and its decoded views, before storing more. Below the limit it is exact as before. Past it, it returns `None`, and the catalog check treats that as more occurrences than any count, so a changed text that cannot be counted is refused (fail closed). The cached per-state length lists are kept: they are built once when keys change, and the keys are the owner's current key and keys retired within the retention window, so the quadratic case needs the owner to save hundreds of nested keys. | `count_keys_gives_up_at_the_limit` (keys `a`×8 to `a`×64, 4 KiB of `a`: `None`; 9 bytes: exactly 3); `uncountable_text_is_refused` (3,000 `a` in a record's notes: `HoldsKey`). | Resolved |

The limit trades exactness for a bound only on text that holds more than
65,536 key matches. Such text is refused, never accepted.

**Mutation check.** Treating "cannot count" as zero instead is detected
(`uncountable_text_is_refused`).

**Verification.** On the build host: `cargo test --workspace`: 629 passed,
2 ignored; clippy with `-D warnings` clean; `cargo fmt --check` and
`git diff --check` clean.

Task 14 is accepted with this change.
