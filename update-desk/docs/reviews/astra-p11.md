# GPT-6 Astra review P11: findings and responses

- **Review:** GPT-6 Astra, round P11 (2026-10-26). It reviewed Task 20a,
  record cards (`56bb973..e36af04`: `08825a4` card sections, `e36af04`
  proposed commands and pairs).
- **Reviewed:** through `e36af04`. The reviewer reported a clean checkout
  with HEAD unchanged.
- **Verdict:** changes required: 4 Important (C1–C4) and 1 Minor (C5). No
  Critical findings.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text. A link to the reviewer's scratch log is
removed; nothing else is changed.

---

## Part 1 — Review text (P11)

> **P11: changes required — Critical: 0 / Important: 4 / Minor: 1.**
>
> **P11-C1 — Important: acceptance can resurrect dismissed command trust.**
> Location: `update-desk/crates/ud-web/src/routes/monitoring.rs:1075` and `:1096`.
>
> Acceptance reads trust, commits the catalog, then separately marks the suggestion accepted; it ignores `decide_suggestion` returning `false`. A concurrent dismissal can remove the trust before the catalog commit.
>
> Reproduced through the unmodified acceptance router with a controlled SQLite writer interleaving using dismissal's UPDATE/DELETE operations. All four trusts were deleted before catalog commit, yet acceptance returned HTTP 200 and saved the custom installed command. The suggestion remained `dismissed`.
>
> **Fix:** atomically validate suggestion status and trust, save the catalog revision, mark acceptance, and consume trust. A failed decision must leave no catalog change.
>
> **P11-C2 — Important: owners cannot inspect the complete contract they trust or attest.**
> Location: `update-desk/crates/ud-web/src/view.rs:468` and `:812`.
>
> The proposed-command display omits effect resource keys and source repository/configuration files. The accepted pair display omits the entire source—including channel—and the collateral parser's end marker.
>
> Reproduced with distinctive synthetic values through suggestion storage, per-command trust, acceptance, and rendered Monitoring HTML. Those values were absent while the corresponding Trust or Attest controls were available. This prevents meaningful review of the source correspondence required by DESIGN 4.2.
>
> **Fix:** display every digest-bound contract field before its corresponding owner confirmation, including source, resources, and complete parser configuration.
>
> **P11-C3 — Important: a source-less pair can become attested.**
> Location: `update-desk/crates/ud-core/src/pair.rs:497`.
>
> `missing()` checks candidate, collateral listing, and effect set, but not source. DESIGN 4.2 requires the pair to declare the source/configuration its commands share.
>
> Reproduced a suggestion with all commands and an effect set but no `source`. After individual trust and acceptance, the attestation endpoint returned HTTP 200 and persisted `PairStatus::Attested` with `source == None`. The existing completeness test never removes source.
>
> **Fix:** permit incomplete drafts to parse, but require a valid source declaration before attestation. Custom steps remain non-runnable today; this finding concerns the persisted attestation contract.
>
> **P11-C4 — Important: restoring an edited ID silently deletes a trusted probe.**
> Location: `update-desk/crates/ud-web/static/app.js:141`.
>
> Changing the loaded record's ID permanently clears `keepInstalled`. Restoring the original ID does not restore that flag or its disabled fields. Save consequently sends `installed: null`.
>
> Reproduced in headed Chromium using the actual rendered page and `app.js`: Edit → change ID → restore original ID → Save. Submitting the captured payload through the real router returned HTTP 200 and deleted the custom installed probe. The custom update step remained.
>
> **Fix:** derive preservation from the loaded record and current ID at submission, or restore preservation when the original ID returns. Add a browser regression test.
>
> **P11-C5 — Minor: unchanged custom-command resubmission rewrites authorship.**
> Location: `update-desk/crates/ud-web/src/routes/monitoring.rs:905`.
>
> The trust endpoint unconditionally stamps `installed` provenance as owner-authored, including unchanged resubmissions.
>
> Reproduced accepting an assistant command and immediately submitting identical argv/parser through custom-command trust. The installed table remained identical, but provenance changed from `assistant` to `owner`. This contradicts the unchanged-section rule.
>
> **Fix:** preserve authorship and evidence when argv/parser are unchanged; record renewed trust separately.
>
> Checks satisfactory outside these findings:
>
> - Typed suggestion validation rejects forged authority fields, raw-command template smuggling, duplicate command IDs, and orphan pair members.
> - Trust and attestation digests cover their behavioral fields; changed execution context invalidates trust without making the catalog unparsable.
> - Custom steps remain blocked from approval and have no execution path in this range. CLI import refuses custom steps.
> - Descriptive API edits preserve probe revisions and published evidence. Ordinary Edit saves preserve custom commands and custom steps.
> - Descriptive validation, rendered escaping, link protections, CSRF, and recent authentication passed.
> - Migration 0006 preserved a schema-5 suggestion; empty installed text round-tripped as `None`. Sequential acceptance/dismissal removed trust.
>
> Verification:
>
> - `cargo test -j 4 --offline --locked --workspace`: **306 reported passes, 0 failures, 2 ignored**. Two browser-gated tests returned early.
> - `cargo clippy -j 4 --offline --locked --workspace --all-targets -- -D warnings`: passed.
> - `cargo fmt --all --check` and diff whitespace checks: passed.
> - **10 independent scratch checks passed**, including assertions reproducing the defects; headed-browser reproduction also passed.
>
> Coverage limits: existing descriptive-edit tests construct API payloads without exercising JavaScript. The existing attestation test checks "unpinned" display text rather than readiness; my independent readiness check passed. No live updates, remote-host behavior, or future M5 safeguards were exercised. Workspace tests use loopback fixtures; independent router tests used in-process requests.
>
> Final integrity: branch **`main`**, HEAD **`e36af04c29818ebe693d864e460020e7b8e66176`**, empty `git status --porcelain=v1 --untracked-files=all`, and no tracked changes. Removed **2.690 GiB** of build output.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P11-C1 | Acceptance not atomic with dismissal and trust | New `Store::accept_suggestion`, one immediate transaction: the suggestion must still be unsaved and its trust rows must equal exactly what the route validated; then the catalog revision is saved (shared `save_catalog_tx`), the suggestion marked accepted and its trust deleted. Any difference leaves nothing written. The route saves through it (`edit_catalog_with`). | `acceptance_is_atomic_with_dismissal_and_trust`: dismissal after validation; a dismissed suggestion with no proposed commands; trust renewed after validation. Each leaves the catalog revision unchanged; the unchanged case commits all three. Mutations: dropping the status check, dropping the trust comparison each fail it. | Resolved |
| P11-C2 | Contract not shown in full | Proposed rows show effect records and resources and the whole source (channel, repository, configuration files). The record card lists every step member: update, candidate with its pattern, listing with pattern, end marker and scope, effect set with resources, and source. | `trusted_and_attested_contract_is_shown_in_full`: distinctive resources, repository, configuration file, channel, end marker and scope appear in the suggestion before Trust and on the card before Attest. Mutation: hiding the source fails it. | Resolved |
| P11-C3 | Source-less pair attested | `missing()` includes `source`, so such a pair is *incomplete* and cannot be attested; drafts still parse. | `source_less_pair_cannot_be_attested` (web, 422 and "pair incomplete"); `pair_attestation_requires_complete_pair_and_trusted_members` now also drops `source`. Mutation: not requiring source fails it. | Resolved |
| P11-C4 | Restored ID dropped the custom probe | Whether the editor keeps the installed probe is now derived from the loaded record and the current ID (`keepInstalled(form)`), both on every ID change and at submission; restoring the original ID disables the probe fields again. | New browser test `browser_editor.rs` / `edit_keeps_custom.mjs` (gated by `UD_PLAYWRIGHT_NODE`, run here headless): Edit, change ID, restore ID, save; the payload omits `installed` and the custom command stays. Red against the previous `app.js` (`installed: null` sent). | Resolved |
| P11-C5 | Unchanged resubmission rewrote authorship | Custom-command trust keeps `installed` provenance when the existing probe is a custom command with the same argv and version pattern; otherwise it is the owner's. The renewed trust time is recorded on the command itself. | `renewing_trust_in_an_unchanged_command_keeps_its_author`: identical resubmission keeps `assistant`; a different argv becomes `owner`. Mutation: always stamping fails it. | Resolved |

DESIGN 3.6 now states: the source is a required pair member for
attestation; every digest-bound field is shown before trust or
attestation; acceptance is one transaction; renewing trust in an
unchanged command keeps provenance.
