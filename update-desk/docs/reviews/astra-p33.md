# GPT-6 Astra review P33: findings and responses

- **Review:** GPT-6 Astra, round P33 (2026-10-27), of the P32 fixes to
  Task 14, range `c2236b6..e55823f`, in its own worktree.
- **Verdict:** changes required: 2 Important (C1, C2), 1 Minor (C3).
  P32-C1, C3, C6 and C7 resolved; C2, C4 and C5 partially (the remainders
  are P33-C1 and C2).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text. Links to the reviewer's scratch are
reduced to their link text; nothing else is changed.

---

## Part 1 — Review text (P33)

> P33: changes required — Critical: 0 / Important: 2 / Minor: 1.
>
> Reviewed `c2236b6..e55823f`. Task 14 is not yet acceptable.
>
> **P32 dispositions**
>
> | Finding | Disposition and evidence |
> |---|---|
> | C1 — wrong slot association | Resolved. Both original probes pass; adoption follows the slot recorded by `put`. |
> | C2 — temporary copies | Original retention failure resolved. The original probe passes; restart handling remains incomplete under P33-C2. |
> | C3 — normalization, replacement and display | Resolved. Original normalization and provider-replacement probes pass. Persisted fields are checked after normalization; destination displays are redacted. |
> | C4 — recovery before validation | Original ordering failure resolved. Its probe passes. Failed synchronization still permits unsafe validation; see P33-C2. |
> | C5 — JSON extractor disclosure | Extractor failure resolved; original response and TRACE probes pass. Handler-generated errors remain exposed under P33-C1. |
> | C6 — raw paths in logs | Resolved. Original logging probe passes; matched templates and a fixed unmatched label replace raw paths. |
> | C7 — orphaned pending generation | Resolved. Original journal-query failure probe passes; adoption precedes reconciliation. |
>
> **P33-C1 — Important — Handler-generated errors still disclose saved keys.**
>
> Locations: `update-desk/crates/ud-web/src/routes/monitoring.rs:296`, `:431`, `:805`; `update-desk/crates/ud-web/src/routes/review.rs:54`.
>
> `SecretJson` protects deserialization failures, but correctly typed input reaches handlers that interpolate submitted identifiers into unredacted errors.
>
> After saving a synthetic key, the probe submits it as:
>
> - A scope record identifier.
> - A review record identifier.
> - A host identifier in the delete route.
> - An unsupported record field name.
>
> All four requests return 422 with the saved key verbatim. `SafePath<String>` likewise permits the value to reach the handler.
>
> Evidence: `p33_valid_json_handler_errors_must_redact_saved_keys` fails for all four surfaces.
>
> Suggested fix: use fixed validation messages where practical, and consistently redact dynamic API error messages before responding. Cover validly parsed input and downstream validation errors, not just extractor rejections.
>
> **P33-C2 — Important — Incomplete key recovery does not prevent unsafe validation or “configured” status.**
>
> Locations: `update-desk/crates/ud-web/src/routes/settings.rs:325`, `:152`, `:168`; `update-desk/crates/ud-web/src/secrets.rs:212`.
>
> Three related recovery gaps remain:
>
> 1. **Failed synchronization is ignored.** Save a key, restart while its file fails the permission check, then submit that key as Model. The save returns 200, persists the key in an immutable revision, and exposes it in both the response and Settings HTML. This reproduces with the real private-file store, not only a fault store.
> 2. **A successful status read discards the recovered key.** If startup synchronization and the next synchronization encounter transient read failures, but the subsequent status probe succeeds, status becomes `configured` while the key still has no matcher. The successful read ends with `.map(drop)`.
> 3. **Temporary-only copies lose coverage across restart.** With an unfinished write retaining a temporary copy, startup sees `NotFound`, reports zero unreadable keys, and installs no matcher. Failed reconciliation leaves the copy present.
>
> Evidence: four failing recovery assertions in the final probe batch, including `p33_real_file_denied_at_restart_must_fail_closed` and `p33_successful_status_read_must_register_recovered_key`.
>
> Suggested fix: make synchronization completeness explicit and authoritative. Refuse field persistence when relevant keys remain unknown; register every successfully recovered key before reporting it usable; treat an unfinished write’s missing final slot as unresolved until cleanup is confirmed. Keep safe cleanup actions available.
>
> **P33-C3 — Minor — Arbitrary HTTP method text reaches the request log.**
>
> Location: `update-desk/crates/ud-web/src/errors.rs:86`, `:93`.
>
> An extension HTTP method containing an unknown synthetic credential is logged verbatim at INFO, even when CSRF rejects the request with 403. Route-template logging fixes paths but leaves this other arbitrary request string.
>
> Evidence: `p33_headers_cookies_and_method_logging` passes its header/cookie checks, then fails on the extension-method assertion.
>
> Suggested fix: log standard methods by their fixed names and use a fixed label for other methods.
>
> **What was satisfactory**
>
> - Exact slot adoption, failed-write retention, reconciliation retirement, and journal-query recovery pass the original probes.
> - Replacement with unrelated keys survives pruning and restart without losing the new matcher.
> - Existing CAS, recent-authentication, attachment, notification, and concurrency tests pass.
> - Setup/login malformed-input, query-string, header and cookie probes found no disclosure.
> - All seven targeted mutations caused shipped assertion failures, with no compilation-error substitutes.
> - `WebError` exposes a fixed response class. Its Debug logging relies on the executable’s redacting writer; that protection depends on successful key registration.
>
> Extractor behavior currently returns 422 for malformed JSON, 400 for oversized bodies, 415 for incorrect media types, and 400 for invalid numeric paths. Malformed/oversized JSON statuses differ from the previous native extractor behavior. I found no shipped test or GUI dependency broken by those changes.
>
> **Verification**
>
> All builds and tests ran on the build host using offline Cargo. `ud-web` tests used only their own loopback fixtures.
>
> - `cargo test --offline --locked -j 8 --workspace --no-fail-fast`: **597 passed, 0 failed, 2 ignored**.
> - Adapted P31 probes and logging check: **13 passed**.
> - Original P32 probes and logging check, unchanged: **10 passed**.
> - New P33 checks: **2 passed, 6 failed**, supporting the findings above.
> - Seven mutations: **all detected**.
> - Local `cargo fmt --all --check`: **passed**.
> - Checksums verified all **383 tracked product files** in the staged copy after mutation restoration.
>
> Evidence: probe source, logging probe, results, mutation results, verification record.
>
> I did not perform browser execution, provider requests, model inference, process-kill crash testing, or physical partial-write injection. Temporary-copy and transient-read failures were simulated; file-permission refusal was tested against the real store. This review does not establish exhaustive concurrency or crash safety.
>
> Final integrity: branch `t3/review-update-desk-p33`; HEAD `e55823f7b61c3ee68fdd5736c84e810c8db90db9`; index and working tree clean. No tracked edits, commits, or pushes. The build-host review directory was removed and its absence verified.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P33-C1 | Handler-generated errors still disclose saved keys | One guard for every exit of the owner web layer instead of per-handler fixes: a response layer passes every JSON, HTML and plain-text body through the shared redactor's saved keys (`Redactor::redact_keys`, new in `ud-core`: saved and retired keys only, so key-shaped but legitimate text such as `ssh://user@host` is left alone). Event streams and static assets are not buffered. | `handler_errors_never_show_saved_keys` (scope record, review record, host path and record field name, each with a saved key: 422 without it), `redact_keys_leaves_patterns` (unit). | Resolved |
| P33-C2 | Incomplete key recovery does not prevent unsafe validation or "configured" status | `sync` now reports *unresolved* slots: unreadable ones, and an unfinished write's slot that reads as missing (a temporary copy may remain). While any is unresolved, save and configure refuse new settings text (503, *restore access or use Retry*); saves keeping the stored text, Replace, Delete and Retry still work. A status read that reads a key registers it before reporting *Configured*. | `unreadable_key_after_restart_blocks_new_text` (the real file store refused for its mode: 503, nothing stored; unchanged text still saves; readable again, the key is refused as text), `status_read_registers_the_key` (two transient read failures), `temporary_copy_counts_as_unresolved_after_restart`, `generation_follows_its_own_slot` (now also: a configure after a restart that cannot read a slot is refused). | Resolved |
| P33-C3 | Arbitrary HTTP method text reaches the request log | Standard methods are logged by name; any other as `OTHER`. | `log_names_routes_not_paths` (an extension method carrying a credential). | Resolved |

The reviewer's P33 probes pass except
`p32_pending_b_must_not_retire_when_unrelated_a_is_removed`: after the
restart its slot A is unreadable, so the second save is now refused before
anything is written (C2), and the probe finds no second slot.
`generation_follows_its_own_slot` covers the two-write association within
one process.

**Mutation checks.** Five mutations, all detected: responses not
redacted, new text saved while a key is unresolved, a status read not
registering its key, a missing write slot counted as resolved, and the
raw method logged.

**Verification.** On the build host: `cargo test --workspace`: 602 passed,
2 ignored; clippy with `-D warnings` clean; `cargo fmt --check` clean.
Headed browser check of the Settings flow and sign-in through the new
response layer on a scratch instance.
