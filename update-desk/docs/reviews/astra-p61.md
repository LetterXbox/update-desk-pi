# GPT-6 Astra review P61: Task 20

- **Review:** GPT-6 Astra, round P61 (2026-10-28), of Task 20 (assistant
  proposals), commit `7390014` (`git diff 625908d..7390014`), in its own
  worktree.
- **Verdict:** changes requested: 1 High (C1), 1 Medium (C2), 1 Low (C3).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths and line breaks
are written as backslashes.

---

## Part 1 — Review text (P61)

> **CHANGES REQUESTED**
>
> - **P61-C1 — High: release text is truncated before redaction.** [github.rs:63](update-desk/crates/ud-adapters/src/upstream/github.rs:63)\
>   A saved secret spanning byte 65,536 is cut into a prefix before `cache_notes` sees it. The redactor can no longer recognize the full secret, so that prefix is persisted. Later tool-response redaction cannot repair this. This contradicts DESIGN 7.4’s explicit redact-before-cut requirement. Redact the complete decoded body before truncating it, while retaining fetch-size bounds. Add regression tests for raw and encoded secrets crossing the cutoff, checking persisted data.
>
> - **P61-C2 — Medium: cached notes survive changes to their source.** [runner.rs:137](update-desk/crates/ud-adapters/src/runner.rs:137)\
>   If a record changes from repository A to B, existing A notes remain under the same record ID. Checking B only replaces matching versions; `ud_release_notes_get` can consequently return A’s release text for the current B record. Likewise, a successfully fetched release whose body was removed retains its previous text. Bind cache entries to source/probe identity and invalidate incompatible entries; define reconciliation for successfully observed empty/deleted notes without treating fetch failures as deletion. Test source changes and cleared bodies.
>
> - **P61-C3 — Low: network failures leave draft controls without recovery or feedback.** [app.js:582](update-desk/crates/ud-web/static/app.js:582)\
>   If Open’s `fetch` rejects, its button stays disabled and the live status remains “Rendering the plan…”. Dismiss silently ignores HTTP failures and has no rejection handling. Use `try/catch/finally`, restore controls, and announce failures through the existing status region.
>
> Judgement on the requested points:
>
> 1. **Authority boundary:** No approval bypass found. Open uses only draft record IDs and the current catalog revision. Proposed versions and notes do not enter rendering or approval. Empty/over-200 selections are rejected; removed records produce an invalid-request error; revision/input races map to conflict. Both endpoints require an owner session and pass through CSRF/Origin middleware. The tool router exposes neither endpoint. Draft text is redacted and Askama-escaped, with no raw HTML insertion.
>
> 2. **Release-notes cache:** C1 and C2 need correction. Version redaction causes omission; URLs and bodies otherwise pass through redaction before storage. Notes use the same `v` normalization as releases. Drafts are excluded; prereleases are retained appropriately as informational notes. Each successful fetch retains at most 30 bodies of 64 KiB **before redaction**; two GitHub axes can supply 60 bodies per record/check. Redaction can expand stored size, and accumulated cache size is unbounded. Pagination failure discards collected notes, so an unsuccessful later page does not partially populate the cache. Notes can survive subsequent evidence sanitization/publication failure; this is coherent only as independently fetched, untrusted information. The existing tool wrapping preserves that distinction but cannot fix C1 or source mismatch. Upserts replace the entire `(record_id, version)` row: the notes axis wins collisions after the upstream axis, rather than preserving both sources.
>
> 3. **Tests:** The end-to-end test genuinely crosses the fake subprocess/tool socket, owner HTTP approval, fake installation, and independent verification path. It does not exercise the real TypeScript extension or browser JavaScript. The gates test establishes evidence-derived target selection and rejection of an unknown-installed-version record; it does not comprehensively test every gate, changed catalogs, or evidence changes after proposal creation. Its comment says “a can” be approved, but never asserts that. The fixture extraction appears behavior-preserving for existing review tests: the original entry point passes `None` for the new assistant option. Cache tests miss cutoff-secret redaction and source invalidation.
>
> 4. **UI/accessibility:** Clear assistant attribution, unverified-note labeling, semantic headings/lists, native buttons, and a live status region are good. C3 affects recovery and announcements. Successful dismissal should also move focus deliberately and announce removal. No browser-based accessibility or visual verification was performed.
>
> 5. **Other:** `draft(id)` loads and deserializes every draft, and Inventory renders all drafts without pagination. This is an avoidable scaling weakness; use a direct lookup and bounded listing. No additional authority escalation was found in the scoped changes.
>
> **Verification:** Read-only static review of `625908d..7390014`, the requested requirements/design/plan sections, and relevant renderer, authentication, CSRF, tool-router, and store code. HEAD is `7390014`; the working tree is clean. Cargo is absent from PATH, so I could not independently confirm the reported tests, clippy, or mutation results. No network requests, real Pi execution, repository changes, or prohibited-directory reads were performed.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P61-C1 | Release text was cut before redaction | `github::parse` keeps each text whole. `cache_notes` redacts the whole text, then cuts it to 64 KiB on a character boundary, so what is stored is never larger than the bound, even when redaction lengthens it. The page-size bound on fetches is unchanged. | `release_text_redacted_before_it_is_cut`: a saved key starts 10 bytes before the cut, once as written and once percent-encoded, through the real `Redactor`. No piece of it is stored. `github_release_text_becomes_notes` now checks the text is kept whole. | Resolved |
| P61-C2 | Cached notes outlived their source | Notes are kept per source. `UpstreamAdapter::notes_source` gives `github:<repo>`, and migration 0017 rebuilds `release_notes` with `source` and the key `(record_id, source, version)`; the table had no writers before Task 20, so no rows are lost. A successful fetch replaces its source's notes in one transaction, so a release whose text was removed loses its note, and a failed fetch changes nothing. Each checked record drops the notes of sources it no longer uses (`Record::notes_sources`). `ud_release_notes_get` serves only notes from the record's current sources. The upstream and notes axes no longer overwrite each other. | `release_notes_follow_their_source` (runner): a cleared text, a failed fetch, and a move to another repository. `release_notes_kept_per_source` (store). `release_notes_only_from_the_records_sources` (tool). The tool tests now use `example-cli`, whose notes come from GitHub. | Resolved |
| P61-C3 | Draft controls had no recovery or feedback | Open and Dismiss catch failures, restore their buttons and say what happened in the draft's status. A dismissal is announced in a section-level live region, and focus moves to the next draft's Open button, or to the section heading. | Not run in a browser; `node --check`. | Resolved |

*Corrected in P62* ([astra-p62.md](astra-p62.md)): "no rows are lost"
was wrong. A database that ran `7390014` can hold cached notes, and 0017
drops them. That is intended: their source cannot be known, and the next
successful check fetches them again. The migration's comment and a test
(`migration_0017_invalidates_unattributed_notes`) now say so. "The upstream
and notes axes no longer overwrite each other" holds for two different
repositories. When both axes use the same repository, they share one
source, and the later successful fetch replaces it.

**Other remarks.
- *`draft(id)`* is now a direct query.
- *Inventory* shows the 20 newest drafts and says how many older ones are hidden.
- *The gates test* now approves `a`, as its comment said.
- *Cache size:* per record, at most 30 notes of 64 KiB for each GitHub source it uses (at most two), all after redaction. Notes of a record removed from the catalog stay until a record with that id is checked again; the tool cannot reach them meanwhile, since it serves only catalog records.

**Mutation checks.** Each was run against the changed code, one at a time.
- **Totals:** 12 mutations, all detected.
- **Added for P61:**
  - *cut before redaction*: `release_text_redacted_before_it_is_cut`.
  - *old sources kept*: `release_notes_follow_their_source`.
  - *failed fetch clears*: `release_notes_follow_their_source`.
  - *tool serves any source*: `release_notes_only_from_the_records_sources`.
  - *store does not replace*: `release_notes_kept_per_source`.

**Verification.** On the build host: `cargo test --workspace`: 827
passed, 11 ignored; clippy with `-D warnings` clean; `cargo fmt --check` and
`git diff --check` clean.
