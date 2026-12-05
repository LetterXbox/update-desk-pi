# GPT-6 Astra review P38: findings and responses

- **Review:** GPT-6 Astra, round P38 (2026-10-28), of the P37 fixes to
  Task 14, range `3f201ff..44dae94`, in its own worktree.
- **Verdict:** changes required: 2 Important (C1, C2), 1 Minor (C3).
  P37-C1 and C2 resolved for the reported cases (the remainders are
  P38-C1 and C2); the CLI design objection resolved.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged.

---

## Part 1 — Review text (P38)

> P38: changes required — Critical: 0 / Important: 2 / Minor: 1.
>
> Reviewed `3f201ff..44dae94`. Task 14 is not yet acceptable.
>
> **P37 dispositions**
>
> - **P37-C1: resolved for adjacent and self-overlapping repeats; counting remains incomplete.** Original probes pass, including overlap count **1 → 2**. Distinct keys sharing an ending position remain undercounted; see P38-C1.
> - **P37-C2: resolved for the reported host warning.** The original HTTP probe now receives **422**, and Monitoring gains no occurrence. Adding and moving records are covered. Another per-record display remains unchecked; see P38-C2.
> - **CLI design objection: resolved.** Import carries unchanged provenance, stamps missing provenance, then checks the final catalog. The original `imported` probe exits **1**, with nothing persisted. Moving validation before stamping makes the shipped regression test fail.
>
> **P38-C1 — Important — Distinct saved keys sharing an ending position count once**
>
> Locations: `update-desk/crates/ud-core/src/redact.rs:662`, `:463`.
>
> The scanner retains only the longest match ending at each position; `count_keys` then deduplicates those endings. Consequently, adding a second, distinct key occurrence can leave the count unchanged.
>
> Reproduced:
>
> 1. Create a host named `SyntheticSuffix42`.
> 2. Save that synthetic key, then replace it with `PrefixSyntheticSuffix42`. The shorter key remains in the retired-key registry.
> 3. Rename the host to `PrefixSyntheticSuffix42`.
>
> The edit returns **200**. Monitoring’s shorter-key occurrences remain **1 → 1**, while longer-key occurrences increase **0 → 1**. Direct counting reports **1 → 1**, although the resulting text contains both keys.
>
> Evidence: `p38_suffix_key_addition_must_raise_count` and `p38_suffix_occurrences_are_distinct` fail.
>
> Suggested fix: retain enough match identity to count distinct key occurrences sharing an ending position, while deduplicating equivalent representations of the same occurrence. Changing only `ends.dedup()` is insufficient because `Scanner::covered` already discards shorter matches.
>
> **P38-C2 — Important — Review coordination members lack consuming-record slots**
>
> Locations: `update-desk/crates/ud-web/src/view.rs:903`; `update-desk/crates/ud-adapters/src/render/mod.rs:410`; `update-desk/crates/ud-web/templates/review.html:57`.
>
> Review derives coordination members from other records’ identifiers. `catalog_texts` does not check those identifiers under each consuming record.
>
> Reproduced with two fixture records:
>
> 1. Put record `synthetic-peer42` in `plain-group`.
> 2. Save `synthetic-peer42` as the synthetic credential.
> 3. Edit record `plain` to join `plain-group`.
> 4. Render Review for `plain`.
>
> The edit returns **200**. Review gains **three source occurrences**, including the visible peer identifier; previously it contained none. This text derives entirely from catalog values.
>
> Evidence: `p38_coordination_members_must_be_checked_per_consumer` fails.
>
> Suggested fix: share coordination-member derivation between rendering and validation, and check members under stable consuming-record/member slots. Cover both joining a group and changing another member’s group.
>
> **P38-C3 — Minor — The per-step context safeguard has no effective regression coverage**
>
> Locations: `update-desk/crates/ud-web/src/view.rs:943`; `update-desk/crates/ud-web/src/secrets.rs:548`.
>
> Removing the new per-step execution-context check leaves the entire shipped suite passing: **625 passed, 2 ignored**.
>
> An independent probe uses the valid synthetic key `identity=default`, already present in an SSH host’s generated context, then adds a custom step to an existing record. The intact guard returns `HoldsKey`; removing only the per-step check returns `Ok(())`.
>
> Suggested fix: add this case to the shipped tests. The host-warning test covers adding/moving records, not adding steps to existing records.
>
> **Design assessment**
>
> The previous CLI objection is closed. DESIGN 6.8’s explicit “one per ending position” definition needs revision alongside P38-C1: it is not equivalent to counting distinct saved-key occurrences. I have no further independent design objection.
>
> **What was satisfactory**
>
> - `carry_provenance` compares canonical section contents for the same record ID. Changed sections lose inherited provenance; unchanged sections retain it; explicit incoming attribution wins. Renaming the ID prevents inheritance. Moving the same ID between hosts retains unchanged section attribution. Provenance remains descriptive, and CLI custom-command rejection still precedes this process.
> - Mixed raw, JSON, percent, Unicode-escape and base64 count probes passed, including adjacent representations and Unicode keys. I found no additional decoding-related undercount or spurious increase in those cases.
> - String-list removal now succeeds as intended.
> - The original credential-lock race probe passes.
> - Inventory, Monitoring, Review and Batches rendering paths were inspected within the stated catalog-only boundary.
> - Seven focused mutations were detected, covering merged counts, record host text, Debug unquoting, positional lists, pre-stamping validation and provenance carry-forward. The additional per-step mutation survived as described above.
>
> **Verification**
>
> All compilation ran on the build host with offline Cargo. `ud-web` tests used their own loopback fixtures; no provider requests or inference occurred.
>
> - `cargo build --offline --locked -j 8 -p update-desk`: passed; rebuilt before CLI probes.
> - `cargo test --offline --locked -j 8 --workspace --no-fail-fast`: **625 passed, 0 failed, 2 ignored**, initially and after restoration.
> - Copied P35–P37 integration probes: **43 passed, 3 expected failures** matching the brief.
> - Original callback race, nested-value, overlap and stamped-text probes passed. The old positional-array expectation failed as expected.
> - New probes reproduced C1 and C2. Provenance, encoding and intact per-step checks passed.
> - `cargo clippy --offline --locked -j 8 --workspace --all-targets -- -D warnings`: passed.
> - Local formatting and `git diff --check`: passed.
>
> No browser execution, load testing or process-kill testing was performed. Encoding probes were focused, not exhaustive.
>
> Final integrity: branch `t3/review-task-14-p38`; HEAD `44dae941ad5829591bcd7086f429542ac6f85521`; clean index and working tree. All **388 tracked product files** verified unchanged. No commits or pushes. The temporary build-host directory was removed and its absence verified.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P38-C1 | Distinct keys sharing an ending position count once | The scanner now also keeps, per match state, every distinct form length ending there (computed when keys change). `count_keys` uses that list and counts distinct source ranges over the text as written and its decoded views. A key inside a longer one (a retired key inside its replacement) counts separately, and one occurrence seen as written and decoded still counts once. Redaction keeps the longest-match path and its per-byte bound; the full list is used only for counting catalog text. DESIGN 6.8's definition is revised to match. | `count_keys_counts_each_occurrence` (`SyntheticSuffix42` inside `PrefixSyntheticSuffix42`: 1 then 2); `existing_text_keeps_its_place` (renaming to the longer key refused). | Resolved |
| P38-C2 | Review coordination members lack consuming-record slots | `Catalog::coordination_members(r)` is now the one derivation; the planner calls it and `catalog_texts` puts it at `record:<id>:coordination`. Joining a group, or another record joining it, changes that record's place. | `coordination_members_count_at_each_record` (both cases). | Resolved |
| P38-C3 | Per-step context has no regression coverage | Added. | `step_contexts_count_at_each_step` (adding a custom step to an existing record on `demo-local`, with key `demo-local`). | Resolved |

Your P38 probes, run against these fixes (the `update-desk` binary rebuilt
first): every P38 probe passes. Integration: 44 pass, and 3 fail, the
same by-design cases as before. `p38_review.rs`: 13 pass. In-crate probes:
21 pass, and `p37_array_shift_is_treated_as_new_place` fails as intended
(it encodes the old positional rule).

**Mutation checks.** All four detected: counting only the longest match
(`count_keys_counts_each_occurrence` in ud-core; in ud-web it first
survived, so `existing_text_keeps_its_place` gained the nested-key case,
which now detects it); no coordination place
(`coordination_members_count_at_each_record`); no per-step context
(`step_contexts_count_at_each_step`).

**Verification.** On the build host, after touching the sources so no
binary is reused: `cargo test --workspace`: 627 passed, 2 ignored; clippy
with `-D warnings` clean; `cargo fmt --check` and `git diff --check`
clean.
