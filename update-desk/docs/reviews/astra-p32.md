# GPT-6 Astra review P32: findings and responses

- **Review:** GPT-6 Astra, round P32 (2026-10-27), of the P31 fixes to
  Task 14, range `ed58af5..c2236b6`, in its own worktree.
- **Verdict:** changes required: 5 Important (C1–C5), 2 Minor (C6, C7).
  P31-C4, C6, C8 and C9 resolved; C1, C2, C3, C5 and C7 partially (the
  remainders are P32-C1 to C7).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text. Links to the reviewer's scratch are
reduced to their link text; nothing else is changed.

---

## Part 1 — Review text (P32)

> P32: changes required — Critical: 0 / Important: 5 / Minor: 2.
>
> Reviewed `ed58af5..c2236b6`. Task 14 is not yet acceptable.
>
> **P31 dispositions**
>
> | Finding | Disposition and evidence |
> |---|---|
> | C1 — body rejection leaks | Resolved for Settings/auth routes. Original response and tracing probes pass. Other HTTP boundaries remain exposed; see P32-C5/C6. |
> | C2 — keys in settings text | Partially resolved. Original Model probe passes; normalization, replacement-field coverage, and recovery ordering still fail. See P32-C3/C4. |
> | C3 — premature retirement | Partially resolved. Original failed-write probe passes; multiple unreadable slots and temporary-only writes fail. See P32-C1/C2. |
> | C4 — missing commit notification | Resolved. Changing only the probe’s expected status from 500 to 200 passes, including its revision/event assertions. Returning the saved state after a committed revision is appropriate. |
> | C5 — recovered key unregistered | Partially resolved. Original recovery probe passes, but incorrect pending-generation assignment can permanently suppress recovery. See P32-C1. |
> | C6 — OpenAI prefix bypass | Resolved. Original probe and prefix-rule mutation check pass. |
> | C7 — deleted generations retained | Normal Retry case resolved; original probe passes. A slot-list failure still leaves an orphan generation indefinitely. See P32-C7. |
> | C8 — detached-key attachment | Resolved. Attachment, recent-auth, and stale-revision probes pass. |
> | C9 — trailing empty segments | Resolved. Original probe passes; removing the restriction fails shipped tests. |
>
> **P32-C1 — Important — Pending generations can attach to the wrong slot.**  
> Location: `update-desk/crates/ud-web/src/secrets.rs:212`; related skip at `:196`.
>
> `pending` belongs to the latest write, but `sync` assigns it to the first unreadable slot. With two unfinished writes, restarting while their keys are unreadable lets slot A acquire key B’s generation. Retry removes A but cannot remove B; after 601 seconds, B remains stored without a matcher.
>
> A second probe demonstrates the converse: an unreadable current slot acquires the replacement key’s generation, so subsequent status reads skip registering its original key even after access recovers.
>
> Evidence: `p32_pending_b_must_not_retire_when_unrelated_a_is_removed` and `p32_pending_must_not_prevent_old_key_recovery` fail.
>
> Fix: carry the exact operation/slot identity with each pending generation and associate it only with that slot.
>
> **P32-C2 — Important — `NotFound` does not prove a failed write left no secret.**  
> Location: `update-desk/crates/ud-web/src/secrets.rs:209`; retirement at `:218`.
>
> A file write can leave a temporary copy while its final slot is absent. If cleanup also fails, the journal remains unfinished, but `get(slot)` returns `NotFound`. `sync` then retires the typed key’s generation despite the remaining plaintext.
>
> Evidence: a fault store modeling this temporary-only state retains the key while its matcher disappears after 601 seconds; `p32_notfound_does_not_prove_failed_write_left_no_temporary_key` fails.
>
> Fix: retain the pending generation for its unfinished operation until cleanup is confirmed. A missing final slot is insufficient evidence.
>
> **P32-C3 — Important — Validation and display do not cover the final persisted fields.**  
> Locations: `update-desk/crates/ud-web/src/routes/settings.rs:228`, `:244`, `:527`; unredacted output at `:176`, `:192`, `:625`.
>
> The address is checked before canonicalization. An uppercase hostname containing the uppercase form of a lowercase synthetic key passes validation; normalization produces the exact key. The request returns 200, persists it in the origin, and discloses it through the response’s binding, the Settings page, and Check settings.
>
> Replacement also checks only Model and base URL. Replacing a compatible-provider key with the valid synthetic value `openai-compatible` succeeds and exposes it through `provider` and `bound_provider`.
>
> Evidence: `p32_normalized_address_must_not_persist_or_display_key` and `p32_replace_must_check_provider_id` fail.
>
> Fix: validate every final `ConfigFields` value after normalization/default resolution, including replacement paths. Redact provider/binding metadata and Check settings output as well.
>
> **P32-C4 — Important — Field validation runs before recovered keys are registered.**  
> Location: `update-desk/crates/ud-web/src/routes/settings.rs:306`.
>
> Start with an unreadable saved key, restore access, then submit that key as Model before any status read. `fields()` checks the stale redactor and accepts it. The response’s later `sync` registers the key, but the immutable revision already contains it.
>
> Evidence: `p32_recovered_key_must_be_loaded_before_field_validation` returns 200 and finds the key in revision 2’s Model.
>
> Fix: synchronize recoverable credentials and validate fields under the operations lock before persistence. Apply the ordering consistently to configure, replacement, and ordinary saves.
>
> **P32-C5 — Important — Other JSON extractors still disclose submitted credentials.**  
> Location: `update-desk/crates/ud-web/src/routes/monitoring.rs:288`.
>
> Posting a saved synthetic key as `/api/scope`’s `expected_rev` returns it verbatim in the 422 response. An unknown synthetic credential also appears in axum TRACE diagnostics. This is a pre-existing surface identified by the requested broader audit; normal Settings/auth submissions now avoid it.
>
> Evidence: `p32_other_json_rejections_must_not_echo_saved_key` and the JSON portion of `p32_secret_routes_forms_queries_and_remaining_paths` fail.
>
> Fix: use fixed rejection handling across owner API extractors and audit value-bearing error responses. The executable’s saved-key log redactor does not sanitize HTTP responses or recognize arbitrary unsaved credentials.
>
> **P32-C6 — Minor — Request logging records arbitrary path text.**  
> Location: `update-desk/crates/ud-web/src/errors.rs:67`.
>
> An unmatched request containing an unknown synthetic credential in its path logs that credential at INFO. Query strings were successfully excluded. This requires misplaced secret-bearing URL input; ordinary credential forms do not generate it.
>
> Evidence: the logging probe reports `unmatched raw path: INFO leak=true`.
>
> Fix: log matched route templates, with a fixed label for unmatched routes, rather than the raw path.
>
> **P32-C7 — Minor — Slot-list failure permanently orphans a pending generation.**  
> Location: `update-desk/crates/ud-web/src/secrets.rs:179`.
>
> When `credential_slots_in_use()` fails, `sync` leaves `pending` active but loses its identifier. Later recovery and successful Retry cannot retire it because it never entered `generations`.
>
> Evidence: an injected journal-query failure followed by restoration and cleanup leaves no referenced/stored key, but its matcher remains after 601 seconds. `p32_transient_list_failure_must_not_orphan_generation_forever` fails.
>
> Fix: retain pending generation/operation associations across query failures and reconcile them after recovery.
>
> **What was satisfactory**
>
> - No lock-order cycle or recursive operations-lock acquisition was found in the reviewed handlers. Views/status calls occur after mutation guards are released.
> - Commit notification, CAS, recent authentication, prefix enforcement, and detached-key attachment passed their targeted checks.
> - Settings/auth malformed bodies, duplicate login-form fields, and query-string probes did not expose their submitted secrets.
> - All ten mutations caused shipped test failures, with no compilation-error substitutes. The previous registration-after-`put` gap is now covered. Remaining gaps concern combinations and recovery states.
>
> **Verification**
>
> All builds/tests ran on the build host using offline Cargo. `ud-web` tests used their own loopback fixtures.
>
> - `cargo test --offline --locked -j 8 --workspace --no-fail-fast` — **589 passed, 0 failed, 2 ignored**.
> - Original P31 probes — **12 passed; 1 failed solely on 500 versus 200**.
> - P31 probes with only that expectation adapted — **13 passed**.
> - Final P32 probes — **1 passed; 9 failing regression assertions**, supporting the findings above.
> - Ten targeted mutations — **all detected**.
> - Local `cargo fmt --all --check` — **passed**.
> - Checksums confirmed all **382 tracked product files** in the staged copy were restored after mutations.
>
> Evidence: probe source, logging probe, probe results, mutation results, verification record.
>
> I did not perform browser execution, real-provider requests, model inference, or physical filesystem/crash fault injection. Temporary-copy and journal-query failures were simulated. Lock inspection and tests do not establish exhaustive deadlock freedom.
>
> Final integrity: branch `t3/review-p32-update-desk`; HEAD `c2236b66c30e2f3f729eff73102d7e882517af38`; index and working tree clean. No tracked edits, commits, or pushes. The review directory on the build host was removed and its absence verified.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P32-C1 | Pending generations can attach to the wrong slot | `sync` no longer takes a pending generation. The save wraps the store in `Recording`, which notes the slot `put` was asked to write; after the operation the typed key's generation is adopted for exactly that slot, or retired if nothing was written. | `generation_follows_its_own_slot` (the review's two-write restart case), `failed_replacement_does_not_hide_the_old_key`. | Resolved |
| P32-C2 | `NotFound` does not prove a failed write left no secret | An adopted generation stays with its slot until no revision or unfinished op names the slot; a slot that reads as missing retires nothing. | `missing_slot_of_an_unfinished_write_stays_redacted` (the review's temporary-copy store). | Resolved |
| P32-C3 | Validation and display do not cover the final persisted fields | `no_key_in_fields` checks provider, model, base URL and origin as the revision would store them, after normalization; replacement checks the current fields, provider included, against the new key. Provider, bound provider and origin, and every *Check settings* line, are shown through the redactor. | `stored_fields_are_checked_after_normalization` (the review's upper-case host and the `openai-compatible` key). | Resolved |
| P32-C4 | Field validation runs before recovered keys are registered | Save, configure and replace take the operations lock and run `sync` first, then check the fields. | `recovered_key_is_known_before_fields_are_checked`. | Resolved |
| P32-C5 | Other JSON extractors still disclose submitted credentials | Every owner route now parses JSON bodies with `SecretJson` and path parameters with the new `SafePath` (axum's `Path` rejection also quotes the value, for example a hold ID); refusals are a fixed message and are not traced. | `no_route_quotes_refused_input` (scope, hosts, review and a hold path with a saved key). | Resolved |
| P32-C6 | Request logging records arbitrary path text | A route layer notes the matched route template; the request log prints it, or `(not routed)`, never the path as sent. | `log_names_routes_not_paths` (unmatched path, a hold route and a batch page with a credential in the path). | Resolved |
| P32-C7 | Slot-list failure permanently orphans a pending generation | Adoption happens before any list query, so the slot association survives a failed list and retires once Retry removes the slot. | `generation_survives_a_failed_slot_list` (the review's renamed-journal case). | Resolved |

**Mutation checks.** Six mutations, all detected: the written slot not
adopted, stored fields unchecked, no `sync` before checking fields, plain
`Path` for holds, plain `Json` for scope, and the raw path logged.

**Verification.** On the build host: `cargo test --workspace`: 597 passed,
2 ignored; clippy with `-D warnings` clean; `cargo fmt --check` clean.
