# GPT-6 Astra review P37: findings and responses

- **Review:** GPT-6 Astra, round P37 (2026-10-28), of the P36 fixes to
  Task 14, range `8f81a9e..3f201ff`, in its own worktree.
- **Verdict:** changes required: 2 Important (C1, C2), and one design
  objection (CLI ordering). P36-C1 and C2 resolved; C3 resolved for the
  reported case (the remainder is P37-C2).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged.

---

## Part 1 — Review text (P37)

> P37: changes required — Critical: 0 / Important: 2 / Minor: 0; one separate design objection.
>
> Task 14 is not yet acceptable.
>
> **P36 dispositions**
>
> - **P36-C1: resolved.** The operations lock now covers synchronization, validation and catalog save. The original save-callback race probe passes: `key_before_catalog=false; catalog_saved=true`. Releasing the lock before saving makes the shipped regression test fail.
> - **P36-C2: resolved.** Validation checks the parsed catalog. The normalized-URL probe returns **422**, with nothing persisted and no Monitoring leak.
> - **P36-C3: resolved for the reported SSH destination.** The split-destination probe returns **422**. The broader per-display-place guarantee remains incomplete; see P37-C2.
>
> **P37-C1 — Important — Merged spans conceal additional key occurrences**
>
> Locations: `update-desk/crates/ud-core/src/redact.rs:660`, `update-desk/crates/ud-core/src/redact.rs:294`, `update-desk/crates/ud-web/src/secrets.rs:369`.
>
> `count_keys` counts merged redaction regions. Adjacent matches merge because the condition is `s <= last.1`; overlapping matches also count once.
>
> Failure scenario: save a host name containing `SyntheticAdjacentKey42`, then save that synthetic credential. Edit the name to contain the key twice consecutively.
>
> Evidence: the edit returns **200**, and Monitoring’s occurrences increase **1 → 2**. A separate self-overlapping-key probe also reports **count 1 → 1** despite adding another occurrence.
>
> Suggested fix: separate occurrence counting from redaction-span merging. Deduplicate equivalent representations of the same occurrence while preserving distinct adjacent and overlapping occurrences. Add both cases to the regression tests.
>
> **P37-C2 — Important — Host slots overlook new record-specific displays**
>
> Locations: `update-desk/crates/ud-web/src/view.rs:873`, `update-desk/crates/ud-web/src/view.rs:1177`.
>
> `catalog_texts` checks an SSH warning once under its host ID. Monitoring generates that warning separately for every record’s custom-command picker entry. Adding a record creates a new display location without changing the checked host slot.
>
> Failure scenario:
>
> 1. Create an SSH host with hostname `syntheticwarning.example`, without a record referencing it.
> 2. Save the synthetic key `syntheticwarning.example.`.
> 3. Add a record referencing that host.
>
> The warning joins the hostname with sentence punctuation, producing the complete key.
>
> Evidence: the record edit returns **200**; Monitoring occurrences increase **0 → 2**, including the displayed warning. Sharing `warning_text` preserves formatting but does not preserve display-location accounting.
>
> Suggested fix: check host-derived text under each consuming record or step’s stable display slot. Cover adding records and changing their host references, including warnings and execution contexts.
>
> **Separate design objection — CLI validates before adding provenance**
>
> Locations: `update-desk/docs/DESIGN.md:1694`, `update-desk/crates/update-desk/src/main.rs:150`, `update-desk/crates/update-desk/src/main.rs:157`.
>
> The documented pre-stamping exception contradicts the new final-catalog invariant and its stated treatment of generated labels.
>
> With synthetic key `imported`, importing a plain record with an unattributed About section exits **0** and saves provenance whose page text begins `imported · …`. The unstamped catalog passes validation; the stamped catalog fails the same check.
>
> This follows the documented ordering, so I classify it separately from implementation findings. Validate the final stamped catalog, preserving existing provenance where appropriate, or explicitly narrow the invariant and explain this additional exception.
>
> **What was satisfactory**
>
> - All production catalog writers remain accounted for. Web saves use the guarded path; CLI import has the state-directory instance lock.
> - Save callbacks perform synchronous store operations. I found no lock re-entry, inverse lock ordering, or `.await` while holding the credential operations guard.
> - Canonicalization, nested values, TOML escapes, editor JSON and the original composed-destination cases passed.
> - Host and custom-step IDs provide stable slots. String arrays remain positional: deleting a harmless preceding docs entry rejects a later key-containing entry when its index shifts. This follows the current per-path definition, but is a conservative usability consequence.
> - I retain acceptance of the pre-existing-text exception, attestation returning 200, and fail-closed trust renewal.
>
> **Verification**
>
> All compilation and tests ran on the build host with offline Cargo. `ud-web` tests used only loopback fixtures; no provider requests or inference occurred.
>
> - `cargo test --offline --locked -j 8 --workspace --no-fail-fast`: **619 passed, 0 failed, 2 ignored**, initially and in the final restored run.
> - Copied P35 probes: **34 passed, 3 expected failures**, matching the brief.
> - P36 probes: **8 passed**, including the adapted nested-value test and original save-callback race test. The instrumentation-dependent barrier test was replaced by that callback probe.
> - P37 probes reproduced both findings and the CLI design objection; the overlapping-count probe also failed as described.
> - Nine focused mutations: **eight detected**. Removing catalog Debug-unescaping left all six shipped catalog unit tests passing.
> - Local `cargo fmt --all --check` and `git diff --check`: passed.
>
> An intermediate restored run reused an instrumented test binary after rsync preserved older timestamps. Cleaning the affected packages and rebuilding produced the final **619/0/2** result.
>
> No browser execution, load testing or process-kill testing was performed. Concurrency verification used controlled interleaving.
>
> Final integrity: branch `t3/catalog-text-guard`; HEAD `3f201ff8a7b7b4005314e8b9e4b18e1282cc57dd`; clean index and working tree. All **387 tracked product files** matched HEAD. No tracked edits, commits or pushes. The task’s build-host directory was removed, and its absence verified.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P37-C1 | Merged spans conceal additional occurrences | `Redactor::count_keys` no longer counts merged redaction spans. It counts occurrences: the distinct source positions where an occurrence ends, across the text as written and its decoded views. Adjacent and self-overlapping occurrences end at different positions and each count; one occurrence seen as written and decoded ends at the same source position and counts once. Redaction itself still merges. | `count_keys_counts_each_occurrence` (adjacent, self-overlapping `abcab` in `abcabcab`, JSON-escaped); `existing_text_keeps_its_place` (adjacent repeat refused). | Resolved |
| P37-C2 | Host slots miss new record-specific displays | Each record now also carries its host's texts in its own slots (`record:<id>:host:*`: warning, execution context, transport, Review destination, inventory heading), and each custom step carries the execution context it shows. Adding a record to a host, or moving one onto it, adds or changes those places. | `host_texts_count_at_each_record` (your scenario: adding a record, and moving an existing record onto the host). | Resolved |
| Design | CLI validates before adding provenance | Agreed; the exception is removed. Import now keeps the stored provenance of each section the file carries unchanged and unattributed (`Catalog::carry_provenance`), stamps the rest *imported*, and checks that final catalog. Re-importing the same file therefore changes no text (and still passes while a key is unresolved). | `import_checks_the_stamped_catalog` (key `imported`: the same file passes, a new record's stamped section is refused, nothing saved); `reimport_keeps_unchanged_provenance` (ud-core); `import_waits_for_unreadable_saved_keys`. | Resolved |

Your other notes:

- *String arrays are positional.* A list of strings is now one place, its
  entries joined by newlines (a saved key cannot contain whitespace), so removing or
  reordering entries moves nothing; a new matching entry still raises the
  count (`string_lists_are_one_place`).
- *Removing the catalog's Debug unescaping left the unit tests passing.*
  `debug_quoted_argv_is_checked` now pins it: a key containing U+200B that
  spans two argv entries appears only in Monitoring's `{:?}` list, after
  unquoting. That key contains a space, which `normalize_key_input`
  refuses, so the test uses the redactor directly; for keys that can be
  saved, the raw values and the JSON forms of the same lists (the editor
  JSON, the Review argv) already show anything the `{:?}` form would, and
  the unquoting is kept as a second view.

Your P37 probes, run against these fixes: 43 pass and 3 fail, the same
three by-design cases as before (`p32_pending_b_must_not_retire_when_unrelated_a_is_removed`,
`p34_html_entities_must_not_disclose_key`, the attestation half of
`p35_catalog_suggestion_and_attestation_use_guard`). The adjacent-key,
host-warning and stamped-provenance probes pass. Of your in-crate
probes, `p37_overlapping_occurrences_must_be_counted`,
`p37_stamp_changes_checked_page_text` and the adapted
`p36_catalog_nested_and_escaped_values` pass;
`p37_array_shift_is_treated_as_new_place` characterizes the old
positional behaviour and now fails as intended (the removal is
accepted). As you found, a CLI probe can run a stale binary: the first
run used one left by a mutation, and the results above are after
rebuilding `update-desk`.

**Mutation checks.** All seven detected: counting merged spans
(`count_keys_counts_each_occurrence`, `existing_text_keeps_its_place`);
dropping host texts at records (`host_texts_count_at_each_record`);
dropping the catalog's `{:?}` unquoting (`debug_quoted_argv_is_checked`);
positional string lists (`string_lists_are_one_place`); checking the CLI
catalog before stamping (`import_checks_the_stamped_catalog`); not
carrying provenance (`reimport_keeps_unchanged_provenance`; deterministic,
since a CLI re-import within the same second would not show it).

**Verification.** On the build host: `cargo test --workspace`: 625 passed,
2 ignored (after touching the sources so no binary is reused); clippy with
`-D warnings` clean; `cargo fmt --check` and `git diff --check` clean.
