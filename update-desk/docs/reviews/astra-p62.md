# GPT-6 Astra review P62: Task 20 acceptance

- **Review:** GPT-6 Astra, round P62 (2026-10-28), of the P61 fixes to
  Task 20 (`git diff 7390014..6c48dc9`), in its own worktree.
- **Verdict:** accepted. One non-blocking Low finding (C1).
- **Responses:** Opus 5.5, in the commit that adds this file. C1 was
  fixed without another round.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths.

---

## Part 1 — Review text (P62)

> **ACCEPTED** — P61-C1, C2 and C3 are resolved. No blocking implementation finding in `7390014..6c48dc9`.
>
> - **P62-C1 — Low, nonblocking: migration response incorrectly claims no rows are lost.** [astra-p61.md:49](update-desk/docs/reviews/astra-p61.md:49). A database at 0016 that ran commit `7390014` can contain Task 20 notes. Opening it with this change deletes every cached note; offline or failed subsequent checks cannot restore them. I reproduced this using synthetic rows in an in-memory database. **Suggested fix:** describe this as intentional invalidation of a reconstructible cache whose old rows lack trustworthy source identity, and add a populated-0016 migration test. “Unreleased” does not establish that existing databases are empty. Invalidating these unattributable notes is nevertheless a reasonable migration policy.
>
> Judgement on points 1–5:
>
> 1. **Whole-text redaction and bounds:** Correct. GitHub parsing retains complete decoded bodies; `cache_notes` redacts before applying the 65,536-byte, UTF-8-boundary cut. Versions requiring redaction are omitted; URLs are redacted. A cut can split `[REDACTED]`, but that exposes only a marker fragment, not secret bytes.
>
>    Memory is bounded, but substantially larger than the persisted cache: each page remains capped at 5 MiB, with ten pages maximum. The 30 retained bodies can collectively approach 50 MiB per fetch, rather than 30 × 64 KiB. Accumulated raw pages, parsing copies, projections and redactor allocations add overhead; eight concurrent fetches multiply the exposure. These are payload bounds, not an RSS ceiling. Persisted body text is capped at 1.875 MiB per source, or 3.75 MiB for two sources.
>
> 2. **Source reconciliation and migration:** Correct for the intended cache semantics.
>    - Two different repositories coexist, including matching version strings. The same repository on both axes shares one source; the later successful fetch replaces that source, while failure preserves its last successful contents. The response’s “axes no longer overwrite each other” needs that qualification.
>    - Only selected, saved-in-scope, checkable records reach reconciliation. Other records remain untouched. Early refusals/errors can also prevent reconciliation; the tool’s current-source filter still prevents serving incompatible notes.
>    - Removed records’ rows remain stored but are inaccessible through the tool’s catalog lookup. This leaves retention growth across catalog churn; there is no global cache bound.
>    - Source membership and version-range checks are conjunctive. Ranges still use the record’s upstream scheme; without an upstream scheme, only unbounded requests return notes. This change introduces no range bypass.
>    - Migration 0017 is transactional through the existing migrator, preserves `STRICT`, and has no incoming foreign-key references to break. It is structurally safe, but intentionally destructive as described in P62-C1. Assigning old notes to the current source without evidence would be less safe.
>
> 3. **Draft recovery and accessibility:** Both actions now catch rejected requests, report HTTP failures and restore controls. Successful dismissal announces removal and moves focus to the next draft, otherwise the previous draft, otherwise the heading. The persistent section status and focusable heading are appropriate. This is a static assessment; browser and assistive-technology behavior remain unverified.
>
> 4. **Tests:** The new runner tests exercise persisted raw and percent-encoded cutoff-secret handling through the real redactor, cleared text, fetch failure and repository changes. Store tests establish source coexistence and replacement; tool tests establish current-source filtering. The gates test now actually approves `a`.
>
>    They do **not** establish populated-database migration behavior, two-axis runner reconciliation, out-of-scope preservation, removed-record handling, browser recovery/focus, or a multibyte cutoff after redaction. The cutoff test checks selected secret prefixes rather than literally proving “no piece” remains. These limitations do not contradict the inspected implementation.
>
> 5. **Other changes and acceptance:** Direct draft lookup fixes the unrelated-row loading issue. Inventory renders only 20 drafts, but still loads and deserializes **all** drafts before truncating; SQL-level bounded listing and a separate count remain worthwhile. No new approval bypass or model-authority expansion was found. Task 20 can be accepted.
>
> **Verification:** Read-only review at HEAD `6c48dc9`; working tree clean. `git diff --check` and `node --check` passed. An in-memory SQLite migration exercise confirmed cache deletion, retained `STRICT`, clean foreign-key checks and database integrity. Cargo is absent from PATH; the reported 827 passes, clippy result and mutation results were not independently verified. No network requests, real Pi execution, repository changes or prohibited-directory reads were performed.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P62-C1 | The migration response claimed no rows are lost | Agreed. Migration 0017 drops notes cached before they had a source, on purpose: their source cannot be trusted, and the next successful check fetches them again. The migration's comment says so, and `astra-p61.md` has a "Corrected in P62" note. That note also qualifies "the axes no longer overwrite each other": one repository on both axes is one source. | `migration_0017_invalidates_unattributed_notes`: a database built to 0016 with a cached note and a draft. After opening, the note is gone, the draft is kept, and a note with a source can be stored. | Resolved |

On the remaining limits Astra lists:
- *Memory:* fetch memory is bounded by the page cap (5 MiB, ten pages), not by the 64 KiB stored per note; that was already so before Task 20.
- *Notes of removed records* stay, unreachable through the tool, until a record with that id is checked again.
- *Inventory* still reads every draft before showing 20.

None of these is a correctness problem; they are noted for the release review of storage growth.

**Verification.** On the build host: `cargo test --workspace`: 828
passed, 11 ignored; clippy with `-D warnings` clean; `cargo fmt --check` and
`git diff --check` clean.
