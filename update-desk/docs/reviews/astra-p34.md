# GPT-6 Astra review P34: findings and responses

- **Review:** GPT-6 Astra, round P34 (2026-10-27), of the P33 fixes to
  Task 14, range `e55823f..9590157`, in its own worktree.
- **Verdict:** changes required: 2 Important (C1, C2). P33-C2 and C3
  resolved; C1 partially (the remainder is P34-C1).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text. Links to the reviewer's scratch are
reduced to their link text; nothing else is changed.

---

## Part 1 — Review text (P34)

> P34: changes required — Critical: 0 / Important: 2 / Minor: 0.
>
> Reviewed `e55823f..9590157`. Task 14 is not yet acceptable.
>
> **P33 dispositions**
>
> - **P33-C1: partially resolved.** The original four handler-error probes pass. Escaped keys still escape redaction; see P34-C1.
> - **P33-C2: resolved for the reported failures.** Original recovery probes pass, including real-file permission refusal, transient status reads, and temporary-only copies after restart. The unresolved rule has the recovery limitation described below.
> - **P33-C3: resolved.** The original extension-method, header, and cookie logging probe passes. Removing method normalization makes the shipped test fail.
>
> **P34-C1 — Important — Serialized representations still disclose saved keys.**
>
> Locations: `update-desk/crates/ud-web/src/errors.rs:155`, `update-desk/crates/ud-web/src/routes/monitoring.rs:296`, `update-desk/crates/ud-web/src/view.rs:985`.
>
> Two reproduced paths bypass the new response guard:
>
> - Save a synthetic key containing `"` or `\`, then submit it as an unknown scope record identifier. The handler’s Debug formatting escapes it; JSON serialization escapes it again. The response contains the complete, recoverable key. The matcher handles ordinary JSON escaping, but this additional formatting layer defeats it.
> - Save `synthetic&HtmlSecret42`, then use it as a host’s display name. Monitoring returns the complete key with an HTML entity replacing `&`. A browser displays the original key.
>
> Evidence: `p34_debug_escaped_key_in_handler_error`, `p34_backslash_key_handler_error`, and `p34_html_entities_must_not_disclose_key` fail.
>
> Suggested fix: redact dynamic values before Debug formatting, JSON serialization, or HTML escaping. Prefer fixed validation errors where identifiers are unnecessary. Test decoded/rendered content, rather than only checking whether raw response bytes contain an alphanumeric key.
>
> **P34-C2 — Important — Whole-response replacement corrupts JSON and functional HTML.**
>
> Location: `update-desk/crates/ud-web/src/errors.rs:158`.
>
> The replacement has no knowledge of document structure:
>
> - Save the accepted key `12345678`, then submit a scope update with that stale revision. The 409 response contains `"expected_rev":[REDACTED]`, which is invalid JSON.
> - Save the accepted key `password`. The login page rewrites its input’s `name`, `id`, `type`, and autocomplete value. Normal form submission no longer supplies the required password field, and the input loses password masking.
>
> Evidence: `p34_numeric_key_keeps_json_valid` and `p34_key_must_not_rewrite_html_form_structure` fail.
>
> Suggested fix: preserve protocol fields and template structure; redact only intended dynamic content before serialization/rendering. Where a required typed value cannot safely be returned, produce a valid, fixed error response instead of replacing serialized tokens.
>
> The shipped handler test checks status and raw key absence, so it misses both invalid JSON and broken HTML.
>
> **Other requested checks**
>
> The unresolved comparison correctly covers normalized provider, model, base URL, and origin. Additional probes confirm:
>
> - First save and configure are refused when an unfinished write remains unknown.
> - Equivalent normalized settings permit attachment and configure.
> - `use` and `detach` do not bypass the restriction when destination text changes.
> - Delete, Retry, and same-text replacement remain callable.
>
> **The owner can nevertheless remain blocked indefinitely.** After restart, an old slot that cannot be read or deleted continues blocking new settings text, even after Delete, Retry, and replacement. There is no in-app escape hatch when restoring or cleaning up that store is impossible. This follows the documented fail-closed policy; it is a recovery limitation, not a remaining field-validation bypass. Retry returning 200 does not establish successful cleanup.
>
> The response-layer probes also establish:
>
> - Ordinary JSON-escaped keys are redacted while preserving valid JSON.
> - Content-Length is correctly recalculated by Axum.
> - HEAD has no body and reports the corresponding redacted length.
> - Oversized bodies and body-read errors return 500 without returning the original body.
> - Unsupported media types, including `application/problem+json` and event streams, bypass this guard. Invalid UTF-8 also passes through unchanged. Compression is not decoded. I found no current dynamic owner route using these bypasses.
> - Response headers are not scanned. Outer CSRF refusals and the layer’s own error response bypass redaction.
> - One diagnostic assertion fails because the fixed text `internal error` contains the accepted key `internal`. This is a literal collision, not evidence of reflected secret data.
>
> The 32 MiB limit bounds collected body bytes, **not total memory or processing time**. Decoded matching views allocate additional full-size buffers; matching responses are scanned twice. There is no buffering deadline or concurrency limit here. I did not benchmark resource consumption.
>
> **What was satisfactory**
>
> Slot tracking, recovery registration, normalized-field validation, authentication/CAS checks, and request-log sanitization pass their relevant tests. No additional request-header or cookie disclosure appeared in the original logging probe.
>
> All five mutations were detected by shipped assertion failures: disabling response redaction, permitting unresolved text, discarding recovered status keys, treating missing unfinished writes as resolved, and logging raw methods.
>
> **Verification**
>
> All builds ran on the build host with offline Cargo. Web tests used only their own loopback fixtures.
>
> - `cargo test --offline --locked -j 8 --workspace --no-fail-fast`: shipped tests **602 passed, 0 failed, 2 ignored**. With copied P33 probes included, the command exited 101 solely because the superseded P32 second-write probe failed as expected.
> - Original copied P33 probe files: **16 passed, 1 expected obsolete failure**.
> - `cargo test --offline --locked -j 8 -p ud-web --test p34_probe --no-fail-fast p34_ -- --nocapture`: **9 passed, 6 failed**—five failures support the two findings; one is the fixed-message collision described above.
> - Five mutation checks: **all detected**.
> - Local `cargo fmt --all --check` and `git diff --check`: passed.
> - All **384 tracked product files** matched their checksums after mutation restoration.
>
> Evidence: probe source, probe results, mutation results, verification record.
>
> I did not perform browser execution, provider requests, model inference, process-kill crash tests, or resource-load testing. HTML findings were verified from rendered response markup.
>
> Final integrity: branch `t3/redact-owner-responses`; HEAD `9590157c02aab302400bb0d38276f4aa86fb488c`; index and working tree clean. No tracked edits, commits, or pushes. The build-host review directory was removed and its absence verified.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P34-C2 | Whole-response replacement corrupts JSON and functional HTML | The P33 response layer was the defect and is removed: a key may be any word or number of 8 or more characters, so replacing it in a whole page or JSON body cannot avoid the document's own text. Templates and JSON are no longer rewritten. | `common_word_keys_leave_structure_alone` (keys `password`, `12345678`, `internal`: the login form keeps its password field; a stale-revision 409 stays valid JSON). | Resolved |
| P34-C1 | Serialized representations still disclose saved keys | At the value instead: (1) handlers no longer echo submitted identifiers (18 messages in the monitoring and review routes are fixed text); (2) the `error` string of every JSON error response is parsed out and passed through `redact_keys`, which also finds keys escaped by a handler's Debug quoting or by JSON (library errors such as catalog validation can quote submitted text); the JSON stays valid and nothing else is touched; (3) catalog text that changes in an edit is refused if it holds a saved key, so the host-name case never reaches a page. | `handler_errors_never_show_saved_keys` (keys with `"`, `\` and `&` as well as plain; each response must parse as JSON and no decoded string may contain the key), `catalog_text_refuses_saved_keys` (entity-decoded page checked). | Resolved |

Scope, stated for the next review: DESIGN 9.4 lists the exits as logs,
SSE events, transcript rows, evidence and step output, tool-socket
responses and GUI error messages. Error messages are covered as above.
Pages rendering the owner's own stored text are not an exit in that list;
new text holding a key is refused at the source, and text saved *before* a
matching key was saved is not rewritten on pages (the log still redacts
it). Closing that residual would be a design change for the owner.

On the recovery limitation the review notes (an old slot that can be
neither read nor deleted keeps blocking new settings text, with no in-app
override): this is the documented fail-closed rule. An override that
gives up such a slot without deleting it is a safety trade-off left to the
owner.

The reviewer's P34 probes, run without its copy of the removed layer:
22 pass. `p34_html_entities_must_not_disclose_key` expects the host-name
save to succeed; it is now refused (422) at the source.
`p32_pending_b_must_not_retire_when_unrelated_a_is_removed` fails by
design as noted in the P33 record.

**Mutation checks.** Restoring an `{id:?}` echo in the scope handler with
the error guard removed is detected (`handler_errors_never_show_saved_keys`);
with the guard in place the echo is still redacted, so each measure covers
the other. Disabling the catalog-text check is detected
(`catalog_text_refuses_saved_keys`).

**Verification.** On the build host: `cargo test --workspace`: 604 passed,
2 ignored; clippy with `-D warnings` clean; `cargo fmt --check` clean.
