# GPT-6 Astra review P35: findings and responses

- **Review:** GPT-6 Astra, round P35 (2026-10-28), of the P34 fixes to
  Task 14, range `9590157..70e5ac3`, in its own worktree.
- **Verdict:** changes required: 3 Important (C1, C2, C3), 1 Minor (C4).
  P34-C2 resolved; P34-C1 partially (the remainder is C1-C3).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged.

---

## Part 1 — Review text (P35)

> P35: changes required — Critical: 0 / Important: 3 / Minor: 1.
>
> Reviewed `9590157..70e5ac3`. Task 14 is not yet acceptable.
>
> **P34 dispositions**
>
> - **P34-C1: partially resolved.** Original quote/backslash handler probes pass. The HTML-entity host-name case now receives the intended 422 before persistence. Other saved-key disclosures remain, detailed below.
> - **P34-C2: resolved for the reported failures.** Numeric revisions remain valid JSON, and saving `password` leaves the login form intact.
>
> **P35-C1 — Important — Rust Unicode Debug escaping still discloses saved keys.**
>
> Locations: `update-desk/crates/ud-web/src/errors.rs:161`; `update-desk/crates/ud-core/src/hosts.rs:10`.
>
> Save a synthetic key containing U+200B, then submit it as a host identifier. Key validation accepts it. Host validation formats it with Rust Debug escaping, which the redactor does not recognize.
>
> The decoded JSON error contains the complete recoverable representation:
>
> ```text
> invalid host id "synthetic\u{200b}Secret42"
> ```
>
> Evidence: `p35_unicode_debug_error_must_not_disclose_key` fails.
>
> Suggested fix: use fixed GUI messages for these validation failures, or redact the original values before Debug formatting. Add coverage for Rust’s `\u{…}` representation.
>
> The shipped escaped-key assertions also remain insufficient: they decode JSON, then search for the raw key, leaving Debug escapes undecoded. A mutation bypassing redaction whenever the message contains a backslash **passes** `handler_errors_never_show_saved_keys`; the independent host-error probe detects the disclosure.
>
> **P35-C2 — Important — Catalog validation uses an incomplete or stale key registry.**
>
> Location: `update-desk/crates/ud-web/src/routes/monitoring.rs:201`.
>
> Unlike settings validation, catalog editing neither refreshes saved-key registrations nor refuses new text while slots remain unresolved.
>
> Reproduced sequence:
>
> 1. Save a key.
> 2. Restart while its store refuses reads.
> 3. Submit that key as a new host’s name.
>
> The request returns **200**, advances the catalog revision, and Monitoring displays the complete key. Restoring store readability before submitting the edit still produces the same result: this path does not load the recovered key.
>
> Evidence: `p35_unresolved_key_must_not_enter_catalog` and `p35_recovered_key_is_checked_before_catalog_edit` fail.
>
> Suggested fix: synchronize saved-key knowledge before catalog validation, with appropriate synchronization against credential operations. Fail closed for new catalog text when necessary slots remain unresolved.
>
> This is new text saved **after** the key, so the documented pre-existing-text exception does not cover it.
>
> **P35-C3 — Important — CLI catalog import bypasses the source guard.**
>
> Locations: `update-desk/crates/update-desk/src/main.rs:153`; `update-desk/crates/ud-web/src/routes/monitoring.rs:170`.
>
> `import-catalog` calls `Store::save_catalog` directly, bypassing `edit_catalog_with`.
>
> With an existing private-file credential and configuration revision, importing a host whose name contains that saved key exits **0** and persists the name. Monitoring copies that name directly into its rendered page (`update-desk/crates/ud-web/src/view.rs:985`). Removing page redaction leaves this catalog-changing path unprotected.
>
> Evidence: `p35_cli_import_must_not_add_known_key_to_catalog` fails, reporting successful import and persistence.
>
> Suggested fix: apply the same saved-key validation to imports, preferably through a shared validation boundary covering every supported catalog writer.
>
> **P35-C4 — Minor — Catalog scanning mistakes fixed schema names for secret-bearing input.**
>
> Location: `update-desk/crates/ud-web/src/routes/monitoring.rs:201`.
>
> Save the accepted key `transport`, then add an ordinary local host with unrelated identifiers and display text. The request receives **422** because the serialized hosts document necessarily contains the fixed property name `transport`.
>
> Evidence: `p35_catalog_common_word_key_must_not_match_schema` fails.
>
> Suggested fix: check user-controlled values and identifiers before serialization, excluding fixed schema labels. Extend common-word tests beyond response structure to catalog editing.
>
> **Design objections**
>
> I have no objection to the stated exceptions for text saved before a matching key, or to leaving an unresolved-slot override for an owner decision. The indefinite recovery limitation remains reproducible. Those exceptions do not justify C2 or C3, which introduce new catalog text after the credential exists.
>
> **What was satisfactory**
>
> - Top-level error-string redaction handles ordinary, quote-containing, and backslash-containing keys while preserving JSON structure and unrelated numeric fields.
> - JSON-labeled empty, malformed, oversized, and failed-read bodies receive the fixed message with their original status. The 65,536-byte boundary behaves as specified; the HEAD probe remains bodyless.
> - Nested error objects, other detail fields, successful responses, plain text, HTML, and `application/problem+json` bypass this guard. I found no current dynamic GUI-error detail in an additional response field. Current `WebError`, CSRF, recent-auth, and login refusals expose fixed/class messages.
> - Web host/record edits, custom commands, suggestion acceptance, and attestation reach the catalog guard. Direct probes confirm rejection for the latter paths. I found no separate bypass through record-document membership comparison.
> - Removing the error guard or catalog guard causes shipped assertions to fail. Restoring the scope echo alone remains protected by the error guard.
>
> **Verification**
>
> All compilation and tests ran on the build host with offline Cargo. Web tests used only their own loopback fixtures; no provider requests or model inference occurred.
>
> - `cargo test --offline --locked -j 8 --workspace --no-fail-fast`: **604 passed, 0 failed, 2 ignored**.
> - Copied P34 probes, excluding obsolete layer probes: **22 passed**, with two expected failures—the obsolete P32 recovery expectation and the HTML probe’s old expectation that saving succeeds.
> - `cargo test --offline --locked -j 8 -p ud-web --test p35_probe --no-fail-fast p35_ -- --nocapture`: **7 passed, 5 failed**, supporting the four findings above.
> - Mutation checks detected complete guard removal and combined echo/guard regression. The escaped-message-only bypass survived the shipped assertion, as described under C1.
> - Local `cargo fmt --all --check` and `git diff --check`: passed.
> - All **385 tracked product files** in the staged build copy matched their original checksums after mutation restoration.
>
> I did not perform browser execution, load testing, or process-kill crash testing. CLI persistence was tested directly; its subsequent display follows the inspected rendering path.
>
> Final integrity: branch `t3/review-task14-security`; HEAD `70e5ac3d24b628c3b8f793e09f4b7e51d96c436a`; index and working tree clean. No tracked edits, commits, or pushes. The temporary build-host directory was removed, and its absence verified.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P35-C1 | Rust Debug `\u{…}` escaping discloses saved keys | The error-message guard now also looks for keys in the message with Rust's `{:?}` quoting decoded (`\u{..}`, `\n`, `\t`, `\r`, `\0`, `\'`, `\"`, `\\`). Keys written as is are replaced in place; a message whose key only the decoding reveals cannot be mapped back and is replaced whole with a fixed message. The shipped assertion now also decodes Debug quoting before searching. | `debug_escaped_host_id_is_not_shown`; `handler_errors_never_show_saved_keys` (adds a key with U+200B and checks the Debug-quoted form); unit `debug_unescaped_reverses_debug_quoting`. | Resolved |
| P35-C2 | Catalog edits use a stale key registry and ignore unresolved keys | `edit_catalog_with` takes the credential operations lock and runs the same `sync` as settings saves, so a key that became readable is known first. While any saved key is unresolved, an edit that adds a value is refused with 503 (the settings message pattern); an edit that adds no value still works. | `catalog_edits_wait_for_unresolved_keys` (503 while unreadable; once readable, 422 for the key and 200 for plain text). | Resolved |
| P35-C3 | CLI catalog import bypasses the guard | `import-catalog` runs the same check (`ud_web::check_catalog_import`) against the state directory's key store and current catalog before saving, on the file as written: the check runs before the import stamps its own provenance, so re-importing an unchanged catalog adds no value. The store's instance lock keeps a server from holding the state meanwhile. | `catalog_import_refuses_saved_keys` (ud-web); `import_waits_for_unreadable_saved_keys` (runs the binary: same catalog accepted, new text refused, nothing saved). | Resolved |
| P35-C4 | Schema names match a common-word key | The check compares parsed values, not serialized documents: every string value the edit adds (values only; table keys are fixed schema names, which `deny_unknown_fields` and the provenance section list alone admit, and a parser error naming an unknown key goes through the C1 guard). | `schema_word_key_does_not_block_catalog_edits` (key `transport`); unit `schema_names_are_not_catalog_values` (six schema names as keys, no catalog before, so every value is new). | Resolved |

The check is now value by value (new string values = after minus before),
which follows the documented exception more exactly than P34's
document-level rule: an edit that rewrites a document but adds no value
holding a key passes even if the document already held such a value from
before the key was saved. The reviewer's
`p35_catalog_suggestion_and_attestation_use_guard` (attestation half)
expects such a rewrite to be refused; it now passes (200), because the
matching text (`example-cli`) was in the record before the key was saved
and attestation adds no value holding it. Accepting the suggestion, which
adds the record's values, is still refused (422), the probe's other half.

System-stamped values (provenance and trust timestamps) count as added
values. An edit that changes a section adds one anyway, so the only effect
is that renewing trust in an unchanged custom command is refused while a
saved key is unresolved; fail-closed is kept.

The reviewer's P35 probes, run against these fixes: 34 pass, 3 fail. The
attestation half above is by design; `p34_html_entities_must_not_disclose_key`
(expects the save to succeed; refused with 422 at the source since P34)
and `p32_pending_b_must_not_retire_when_unrelated_a_is_removed` (P33
record) were expected failures in the P35 review too.

**Mutation checks.** All seven detected: skipping the key sync in catalog
edits and ignoring unresolved keys (`catalog_edits_wait_for_unresolved_keys`);
not decoding Debug quoting and dropping the whole-message fallback
(`debug_escaped_host_id_is_not_shown`, `handler_errors_never_show_saved_keys`);
scanning table keys, nested or top-level (`schema_names_are_not_catalog_values`;
the HTTP schema-word test alone did not catch these, since `transport` was
already in its catalog, hence the unit test); removing the CLI check
(`import_waits_for_unreadable_saved_keys`). Running the CLI check after
provenance stamping was also caught by that test during development.

**Verification.** On the build host: `cargo test --workspace`: 611 passed,
2 ignored; clippy with `-D warnings` clean; `cargo fmt --check` and
`git diff --check` clean.
