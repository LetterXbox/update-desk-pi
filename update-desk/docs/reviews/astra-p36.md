# GPT-6 Astra review P36: findings and responses

- **Review:** GPT-6 Astra, round P36 (2026-10-28), of the P35 fixes to
  Task 14, range `70e5ac3..8f81a9e`, in its own worktree.
- **Verdict:** changes required: 3 Important (C1, C2, C3). P35-C1, C3 and
  C4 resolved; C2 partially (the remainder is P36-C1).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged.

---

## Part 1 — Review text (P36)

> P36: changes required — Critical: 0 / Important: 3 / Minor: 0.
>
> Reviewed `70e5ac3..8f81a9e`. Task 14 is not yet acceptable.
>
> **P35 dispositions**
>
> - **P35-C1: resolved for the reported case.** The Unicode Debug host-ID probe passes. Removing either Debug decoding or the whole-message fallback makes the shipped regression test fail. The strengthened handler test now detects the escaped-message bypass.
> - **P35-C2: partially resolved.** Both unresolved-key and recovered-key probes pass. However, the credential lock does not cover catalog commit; see P36-C1.
> - **P35-C3: resolved for the reported bypass.** Known-key imports are refused with explicit and default state directories. Unreadable-key imports fail closed, and an open server store prevents CLI import through the instance lock.
> - **P35-C4: resolved.** Schema-word probes pass. Restoring table-key scanning makes the unit regression test fail.
>
> **P36-C1 — Important — Credential lock ends before catalog commit**
>
> Location: `update-desk/crates/ud-web/src/routes/monitoring.rs:212`.
>
> `edit_catalog_with` releases `_ops`, then parses and saves the catalog. Another thread can save a matching key during that interval. Configuration and catalog revisions have separate concurrency checks, so both writes succeed.
>
> Evidence: `p36_catalog_and_real_configure_ordering` pauses at the existing save callback and invokes the real settings `configure` handler on another thread. It reports:
>
> ```text
> key_before_catalog=true; catalog_saved=true; persisted=true
> ```
>
> The new host name therefore contains a key saved before the catalog commit. Monitoring renders that name directly. Temporarily extending the operations lock through commit makes the ordering probe pass.
>
> Suggested fix: hold the credential operations lock continuously across synchronization, final catalog validation and save.
>
> **P36-C2 — Important — Record normalization creates a secret after validation**
>
> Locations: `update-desk/crates/ud-web/src/routes/monitoring.rs:202`, `:213`; `update-desk/crates/ud-core/src/templates.rs:815`.
>
> Save the synthetic key `syntheticnormalizedsecret42`, then edit a record’s HTTP-JSON upstream URL to:
>
> ```text
> https://SYNTHETICNORMALIZEDSECRET42.example/version
> ```
>
> The source guard accepts the uppercase value. Subsequent URL parsing lowercases the hostname, producing and persisting the saved key.
>
> Evidence: `p36_normalized_record_url_must_not_show_saved_key` fails with **200**, `persisted=true`, and `page_leak=true` on Monitoring.
>
> Suggested fix: validate the canonical catalog representation that will actually be stored, after normalization, while retaining appropriate handling of invalid-input errors.
>
> **P36-C3 — Important — Separate catalog values assemble into a displayed secret**
>
> Locations: `update-desk/crates/ud-web/src/secrets.rs:327`; `update-desk/crates/ud-web/src/view.rs:988`.
>
> Save `synthetic@split.example` as the key. Add an SSH host with user `synthetic` and hostname `split.example`. Neither individual value contains the key, so validation succeeds. Monitoring joins them into `ssh synthetic@split.example:22`, exposing the complete key.
>
> Evidence: `p36_split_destination_must_not_show_saved_key` fails with **200** and `page_leak=true`.
>
> Suggested fix: include composed, user-visible catalog values—such as SSH destinations—in validation. Compare their previous and resulting forms to preserve the pre-existing-text exception without scanning fixed HTML or schema labels.
>
> **Design assessment**
>
> I accept the pre-existing-text exception and the attestation result of 200: that operation adds no matching value. I also accept fail-closed trust renewal; the direct unresolved-key renewal probe passes.
>
> I object to treating individual input-string comparison as sufficient to guarantee that pages cannot newly display a saved key. Normalization and display composition require additional checks, as C2 and C3 demonstrate.
>
> The table-key rationale needs qualification: `effect.listing_names` permits record-ID keys. Its validation requires those IDs in the scanned `effect.records` values, so I found no bypass through that map.
>
> **What was satisfactory**
>
> - All production catalog writers were accounted for: host and record edits/deletions, custom commands, suggestion acceptance, attestation, and CLI import.
> - Arrays, inline tables, multiline strings, TOML Unicode escapes and unparsable-document fallback passed focused scanning probes.
> - Ordinary Debug, `escape_default`, `escape_debug`, and JSON-in-Debug cases passed.
> - Byte-list Debug and doubly Debug-quoted Unicode remain unrecognized. I found no current GUI error producer using those forms, so these are coverage limitations rather than additional findings.
> - I found no consequential new false replacement of harmless error text.
>
> **Verification**
>
> All compilation and tests ran on the build host using offline Cargo. `ud-web` tests used only their loopback fixtures; no provider requests or inference occurred.
>
> - `cargo test --offline --locked -j 8 --workspace --no-fail-fast`: **611 passed, 0 failed, 2 ignored**, including the restored final run.
> - Copied P35 probes: **34 passed, 3 expected failures**, matching the three exceptions in the brief.
> - Final focused P36 integration probes: **5 passed, 2 failed**, reproducing C2 and C3.
> - Deterministic concurrency probe: failed on the reviewed implementation; passed with the temporary lock-scope change.
> - Eight regression mutations: **all detected**.
> - Local `cargo fmt --all --check` and `git diff --check`: passed.
>
> The copied P35 record-path probe used a nonexistent record ID. I also reran it with a valid fixture ID; it passed. One intermediate CLI probe used a stale mutation-built binary; after rebuilding the restored workspace, the default-state probe passed.
>
> I did not perform browser execution, load testing or process-kill testing. Concurrency evidence uses a controlled interleaving, not stress testing.
>
> Final integrity: branch `t3/secure-catalog-guards`; HEAD `8f81a9ea241d864603639ad965f78ed477e110d1`; index and working tree clean. All **386 tracked product files** matched HEAD after restoring instrumentation and mutations. No tracked edits, commits or pushes. The task’s build-host directory was removed, and its absence verified.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P36-C1 | The operations lock ends before the catalog commit | `edit_catalog_with` now parses first, then takes the operations lock, syncs, checks and saves, holding the lock until the save returns. Every save callback only writes the store, so nothing re-enters the lock. | `key_saves_wait_for_catalog_saves` (unit, after your probe: the real `configure` handler runs on another thread while the save callback waits; it must not finish before the catalog is saved). | Resolved |
| P36-C2 | Normalization creates a key after validation | The check compares the parsed catalogs as stored (`Catalog`, not sources), before and after, so a URL host lowercased by parsing is what is checked. The stored form is a fixed point, so an unchanged catalog changes no text. | `normalized_values_are_checked` (unit), `normalized_catalog_text_is_checked` (HTTP: 422, nothing saved, page clean), `canonical_form_is_a_fixed_point`. | Resolved |
| P36-C3 | Separate values assemble into a displayed key | The unit of comparison is now each text shown, per place: every string value (labelled `host:<id>`/`record:<id>` and its path, array elements by their `id`), plus every text a page builds from catalog values alone, produced by the same helper functions the pages call (`view::catalog_texts`; the Review page's catalog-only lines through shared helpers in `view_batches.rs`). An edit is refused if any such text shows more saved-key places (`Redactor::count_keys`, also after undoing `{:?}` quoting) than the same text did before. | `composed_texts_are_checked` (SSH `user@host`, an argv list as shown), `editor_json_is_checked`, `composed_catalog_text_is_checked` (HTTP: 422 and page clean; another user saves), `existing_text_keeps_its_place`. | Resolved |

The invariant now stated in DESIGN 6.8: for every host and record, no text
a page builds only from catalog values shows a saved key at more places
after an edit than before. Counting per place keeps your accepted
exception: text saved before a matching key stays where it is (removing
another host, or editing around it in the same field, is accepted), but
it cannot be repeated or moved to another field, host or record.

Boundary, stated for the next review: text that joins catalog values with
observed or configured data (installed and upstream versions, an argv
whose program is resolved to a path on the host, the fixed step
environment, the account a host reports) is not catalog text; only its
catalog part is checked. One template line joined two catalog values in
one run of text (the custom-command record picker's `name (id)`); it is
now built in Rust and checked. Elsewhere templates put each value in its
own element, or fixed text around a single value.

Consequences: page labels inside built texts count where that text is
new, so a key equal to such a label (`pointer`, as in a probe's
`pointer=/version`) refuses a record that would newly show it; schema
names as table keys still never count. Composites count as changed text,
so while a key is unresolved, changing an SSH host's port is refused with
503.

On the table-key note: agreed. `effect.listing_names` keys are record
IDs that must also appear in `effect.records`, which are values.

Your P36 probes, run against these fixes: 40 pass, 3 fail, the same three as
in the brief for P36 (`p32_pending_b_must_not_retire_when_unrelated_a_is_removed`,
`p34_html_entities_must_not_disclose_key`, and the attestation half of
`p35_catalog_suggestion_and_attestation_use_guard`; its accept half is
still refused). The P36 normalized-URL, split-destination, renewal and CLI
probes pass. Two were not run: `p36_key_saved_between_catalog_check_and_commit`
waits on a barrier file that only your instrumented copy wrote (the unit
test above takes its place), and `p36_catalog_nested_and_escaped_values`
mounts `secrets.rs` with the old source-level signature; arrays, inline
tables and multi-line strings are still walked as values, and TOML escapes
are decoded by parsing.

**Mutation checks.** All eight detected: releasing the lock before
the save (`key_saves_wait_for_catalog_saves`); counting existence instead
of places (`existing_text_keeps_its_place`, after adding its edit-around
assertion, which the first run showed was missing); dropping all page
texts, the editor JSON, the probe text, or the host texts
(`composed_texts_are_checked`, `editor_json_is_checked`,
`composed_catalog_text_is_checked`); labelling hosts by position
(`existing_text_keeps_its_place`); ignoring unresolved keys
(`schema_names_are_not_catalog_values`, `catalog_edits_wait_for_unresolved_keys`).

**Verification.** On the build host: `cargo test --workspace`: 619 passed,
2 ignored; clippy with `-D warnings` clean; `cargo fmt --check` and
`git diff --check` clean. The record picker's option text has the same
form as before (`name (id)`), now built in Rust; no browser pass was run.
