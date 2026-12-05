# GPT-6 Astra review P31: findings and responses

- **Review:** GPT-6 Astra, round P31 (2026-10-27), of PLAN Task 14
  (configuration revisions and Settings → Assistant), range
  `18ded0f..ed58af5`, in its own worktree.
- **Verdict:** changes required: 6 Important (C1–C6), 3 Minor (C7–C9).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text. Links to the reviewer's scratch are
reduced to their link text, and the build host's name and paths are
replaced by "the build host"; nothing else is changed.

---

## Part 1 — Review text (P31)

> P31: changes required — Critical: 0 / Important: 6 / Minor: 3.
>
> Reviewed `18ded0f..ed58af5`. All findings below have synthetic reproductions.
>
> **P31-C1 — Important — JSON rejection responses and tracing disclose submitted secrets.**  
> Location: `update-desk/crates/ud-web/src/routes/settings.rs:426`, `:438`.
>
> The default `Json` extractor echoes offending strings and unknown field names. Sending a synthetic credential as `expected_rev`, or as an unknown field name, returns it verbatim in the 422 response. A separate TRACE capture also contains the malformed request’s credential. These failures occur before key registration.
>
> Fix: use sanitized JSON rejection handling that never includes submitted values or field names, and prevent underlying deserialization diagnostics from logging them. Cover both previously saved and unknown credentials.
>
> **P31-C2 — Important — Settings fields can disclose and persist a saved key.**  
> Location: `update-desk/crates/ud-web/src/routes/settings.rs:185`, `:204`; `update-desk/crates/ud-web/templates/settings_assistant.html:16`.
>
> A saved synthetic key satisfies the model-ID grammar. Pasting it into Model succeeds, stores it in the immutable configuration revision, and reflects it in the API response and Settings page. `models_json` would also copy that model value.
>
> Fix: refuse credential matches in non-secret settings fields before persistence, including the newly submitted key during configure. Redact displayed historical values as well.
>
> **P31-C3 — Important — Failed cleanup prematurely retires a still-stored key.**  
> Location: `update-desk/crates/ud-web/src/routes/settings.rs:409`.
>
> When `put` writes and then fails, and abandonment cannot delete the slot, the journal correctly remains `writing`. However, the web handler unconditionally retires the key’s generation. Advancing the test clock 601 seconds removes its matcher while the plaintext slot still exists.
>
> Fix: retain the generation and its slot association until deletion is confirmed. Operation errors must distinguish “key removed” from “key still present or outcome uncertain.”
>
> **P31-C4 — Important — A committed revision can lose its settings-change notification.**  
> Location: `update-desk/crates/ud-web/src/routes/settings.rs:398`, `:495`.
>
> Injecting a failure only when the journal transitions to `done` produces a committed configuration revision and a 500 response, but no settings event. Existing subscribers therefore receive no instruction to stop using the previous revision. The replace error branch also retires the newly committed key’s generation.
>
> Evidence: a SQLite trigger rejecting `state = 'done'` left revision 1 committed while `subscribe_settings().try_recv()` returned no event.
>
> Fix: preserve and act on the successful revision commit independently of subsequent cleanup/journal errors. Announce every committed revision and retain its active key generation.
>
> **P31-C5 — Important — A key recovered after startup remains outside the redactor.**  
> Location: `update-desk/crates/ud-web/src/secrets.rs:177`; `update-desk/crates/ud-web/src/routes/settings.rs:507`.
>
> Startup skips unreadable keys. If permissions are subsequently repaired, reconciliation does not load them, and the status probe reads and drops them without registering a matcher.
>
> Evidence: start with a synthetic slot at mode 0644, call `load_saved_keys()`, restore 0600, reconcile, then GET settings. Status becomes `configured`, but the new process’s redactor does not recognize the key.
>
> Fix: register recovered keys before reporting them usable or reconciling them away. Retry and successful reads need a consistent registration path.
>
> **P31-C6 — Important — Rebinding bypasses OpenAI’s credential-prefix restriction.**  
> Location: `update-desk/crates/ud-web/src/routes/settings.rs:285`.
>
> Save a non-`sk-` synthetic credential for an OpenAI-compatible endpoint, then change to built-in OpenAI with `"key_on_destination_change": "use"`. The request returns 200 and `configured`. Only typed-key paths enforce the prefix; `Rebind` does not.
>
> Fix: validate an existing credential against the destination provider’s restrictions before rebinding, or require re-entry when that validation cannot be performed safely.
>
> **P31-C7 — Minor — Reconciliation never retires deleted generations.**  
> Location: `update-desk/crates/ud-web/src/routes/settings.rs:514`; `update-desk/crates/ud-web/src/lib.rs:137`.
>
> After an initially failed delete, successful Retry removes the slot and finishes the journal entry, but its matcher remains permanently active. The reproduction still finds it after 601 seconds.
>
> Fix: use reconciliation outcomes to retire generations for confirmed removed slots, preserving generations still referenced by live credentials.
>
> **P31-C8 — Minor — A detached key cannot be attached to the current destination.**  
> Location: `update-desk/crates/ud-web/src/routes/settings.rs:273`.
>
> Save destination A, change to B with `detach`, then submit unchanged B with `use`. The server returns 422, “Nothing to answer,” because it compares configuration destinations rather than recognizing the detached credential. The GUI offers no direct recovery action.
>
> Fix: permit an explicit, recently authenticated attachment of a detached credential to the current destination, and expose that action in Settings.
>
> **P31-C9 — Minor — Trailing empty URL segments are accepted.**  
> Location: `update-desk/crates/ud-assistant/src/providers.rs:235`.
>
> `trim_end_matches('/')` removes the evidence before checking empty segments. Both `https://api.example/v1//` and `https://api.example///` are accepted, contrary to the documented refusal.
>
> Fix: detect adjacent path slashes before stripping the permitted trailing slash.
>
> What I found satisfactory:
>
> - Revision CAS, transactional revision/journal movement, and immutable records held in the shipped tests. I found no mixed revision in the tested concurrent saves.
> - Store identity checks preserve incomplete operations when the recorded store is unavailable or substituted.
> - The two documented crash windows behave consistently with the stated design.
> - Provider enablement checks both provider ID and API mode. Most URL restrictions and canonicalization cases are covered.
> - Targeted PUT/DELETE tests rejected missing CSRF, missing Origin, and foreign Origin. HTML hint escaping passed.
> - Check settings explicitly reports Pi and model as not checked and makes no provider request.
>
> Verification:
>
> - On the build host:  
>   `cargo test --offline --locked -j 8 --workspace --no-fail-fast`  
>   **578 passed, 0 failed, 2 ignored.**
> - Added review probes:  
>   `cargo test --offline --locked -j 8 -p ud-web --test p31_probe --test p31_logs --no-fail-fast`  
>   **2 passed; 11 expected failures reproducing the nine findings.**
> - Local `cargo fmt --all --check`: **passed**.
> - Six mutation checks: removing CAS, provider gate matching, recent-auth enforcement, escape rejection, or correct rebinding each failed shipped tests. **Moving redactor registration until after `put` survived all 19 settings/logging tests.** Add a store spy that asserts registration during `put`.
>
> Evidence: probe source, logging probe, probe results, verification record.
>
> I did not perform browser execution, real-provider requests, model inference, or physical crash/power-loss testing at every step. Tests used synthetic credentials and their own loopback fixtures; other network access was limited to the authorized build-host workflow.
>
> Final integrity: branch `t3/review-task-14-config`; HEAD `ed58af5307bd143bb9e39e878bda5b5ef6efec88`; working tree and index clean. No commits or pushes. The reviewer's build-host directory was removed and its absence verified.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P31-C1 | JSON rejection responses and tracing disclose submitted secrets | New `ud-web/src/body.rs`: `SecretJson` and `SecretForm` read the body and parse it themselves; every failure is a fixed 422 (or 400) message and nothing about it is traced. Used for every settings body and for setup, re-authentication and login. | `refused_bodies_never_echo_secrets` (a key as a wrongly typed value and as an unknown field name, on the key, configure and reauth routes), `refused_key_request_not_logged` (TRACE capture). | Resolved |
| P31-C2 | Settings fields can disclose and persist a saved key | Provider, model and address are refused when they contain a saved or retired key or the key being typed (checked with a one-off redactor before anything is registered). Model, address and origin are shown through the redactor in the API and on the page. Revisions that reach `models_json` have passed these checks. | `settings_fields_refuse_keys` (the typed key in the model; a saved key in the model and in the address; neither in any response or the page). | Resolved |
| P31-C3 | Failed cleanup prematurely retires a still-stored key | Handlers no longer retire generations. `KeyStore::sync` runs after every credential operation (and at start, after reconciliation and on every status read): it retires a slot's generation only once no revision or unfinished op names the slot, reads and adds any named slot it does not know, and gives the generation of the key just used to a named slot it cannot read. | `failed_write_stays_redacted_until_deleted` (still redacted after 601 s; retires once Retry removes the slot), `unreadable_left_over_slot_keeps_the_typed_key`. | Resolved |
| P31-C4 | A committed revision can lose its settings-change notification | After every operation the handler compares the revision before and after: a revision that committed is announced and counts as saved even if finishing the op failed (the status shows what is left; the response is the settings view, not an error). Its key keeps its generation through `sync`. | `committed_revision_announced_when_finishing_fails` (the review's trigger on `done`: 200, event 1, key still redacted after 601 s). The review's probe expected a 500 here; the response is now the saved state instead. | Resolved |
| P31-C5 | A key recovered after startup remains outside the redactor | Covered by `sync`: reconciliation and every status read add any named slot that has become readable before the status can say *Configured*. | `key_readable_after_start_joins_the_redactor` (through `reconcile_keys`, and through a status read in a second fresh process). | Resolved |
| P31-C6 | Rebinding bypasses OpenAI's credential-prefix restriction | A key is not moved to a provider with a key prefix rule: checking the saved key would need its plaintext outside the audited paths, so the owner types it again (*Save settings and key*). | `rebind_to_openai_needs_the_key_typed`. | Resolved |
| P31-C7 | Reconciliation never retires deleted generations | Covered by `sync` after Retry and start-up reconciliation. | `retry_retires_deleted_key` (redacted while the delete is incomplete, retired after Retry and 601 s). | Resolved |
| P31-C8 | A detached key cannot be attached to the current destination | `use` is accepted when the destination is unchanged but the key is detached (recent authentication, same prefix rule). Saving detached settings without an answer keeps the key detached. The page shows **Use saved key here…** in that state. | `detached_key_attaches_to_current_destination`; headed browser check of the button. | Resolved |
| P31-C9 | Trailing empty URL segments are accepted | Two slashes in a row anywhere in the path, the end included, are refused before the trailing slash is dropped. | `base_url_canonicalization_cases` (`/v1//`, `///`). | Resolved |

On the review's surviving mutation (registering the key after `put`):
`key_is_redacted_before_it_is_stored` uses a store that records, at
`put`, whether the redactor already knows the key.

**Mutation checks.** Ten mutations, all detected (one after
`unreadable_left_over_slot_keeps_the_typed_key` was added): plain `Json`
for key bodies, keys allowed in fields, the pending generation always
retired, retired slots never retiring, committed revisions not announced,
status reads not loading keys, rebinding ignoring the prefix rule,
detached keys not attachable, registration after `put`, and a trailing
empty segment allowed.

The reviewer's P31 probes pass, except
`p31_committed_revision_announced_when_done_journal_write_fails`, which
asserts the 500 the review observed; the response is now 200 with the
saved state (C4).

**Verification.** On the build host: `cargo test --workspace`: 589 passed,
2 ignored; clippy with `-D warnings` clean; `cargo fmt --check` clean.
Headed browser check of attach, detach, check settings and sign-in on a
scratch instance.
