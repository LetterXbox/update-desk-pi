# GPT-6 Astra review P130: the Task 24b fixes

- **Review:** GPT-6 Astra, round P130 (2026-11-01), in its own worktree,
  of `git diff b50b5af..9860dfb`: the answers to P126 on Task 24b
  (migration 0028, observation version checks, text bounds, tests). Code
  read only; the reviewer did not compile or run the tests.
- **Verdict:** **accepted**, with two Low non-blocking notes (P130-C1,
  C2). P126-C1 to C4 resolved; C5 partly resolved, non-blocking. No private
  detail was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`9860dfb`.

---

## Part 1 — Review text (P130)

> **ACCEPTED** — no blocking findings in `b50b5af..9860dfb`.
>
> P126 disposition:
>
> - **C1 resolved:** all three snapshot tables become `WITHOUT ROWID`, closing the implicit-rowid REPLACE bypass.
> - **C2 resolved:** insert-collision guards protect catalog revisions and observations, including their rowid aliases.
> - **C3 resolved:** both observation versions must be present and match exactly, checked inside the snapshot’s write transaction.
> - **C4 resolved:** v2 patterns reject decoded control characters; pins are bounded and validated before parsing. V1 validation is unaffected.
> - **C5 partially resolved, non-blocking:** SQL and competing-connection coverage is substantially stronger. The fixtures protect future serialization stability but do not independently establish pre-change byte identity.
>
> Migration 0028 appears correct by inspection. It copies every declared column before dropping the old tables, drops children before parents, and recreates all 12 original triggers and the explicit index. SQLite removes a table’s triggers before its implicit DROP deletion, so the delete guards do not obstruct this rebuild. No surviving project table or trigger references the dropped tables.
>
> With the store’s `foreign_keys=ON`, renaming the replacement parents updates their foreign-key references, including with `legacy_alter_table=ON`. Triggers are recreated afterward using final names. The original tables were already STRICT with the same column types and constraints, so this introduces no incompatible type conversion for valid existing data. Schema 26 runs the session-index migration before this rebuild; schema 27 runs the rebuild directly. The migration transaction preserves atomicity.
>
> I found no conflict with existing writes: catalog saves, imports and reconciliation allocate new revisions; observations use automatic sequence allocation; backups copy the database through SQLite’s backup API; adoption/restore changes metadata and the evidence floor without replacing these parents. Existing transcript pruning does not touch either protected table.
>
> The new tests meaningfully cover REPLACE, UPSERT, both version axes, competing connections, and preservation of a populated schema-27 database.
>
> Non-blocking notes:
>
> 1. **P130-C1 — Low: fixture documentation overstates historical evidence.**\
>    `update-desk/crates/ud-core/tests/machine.rs:1151` says these are exactly the pre-v2 serializer’s bytes, although Part 2 correctly records that they were corrected against current output.\
>    **Suggested fix:** describe them as current canonical regression fixtures. Historical byte identity remains unverified; the unchanged v1 serialization branch provides supporting code evidence.
>
> 2. **P130-C2 — Low: clarify home-directory coverage before Task 27 integration.**\
>    `update-desk/docs/PLAN.md:2987` supplies only enrolled accounts’ homes. A non-enrolled account’s home outside the conventional home parents would consequently escape this helper—for example, `/srv/other-user` inside an allowed backup tree.\
>    **Suggested fix:** require all relevant host account homes, with normalized paths, and test a non-enrolled account. The helper correctly checks the supplied list; integration remains deferred.
>
> No private material was found in the reviewed diff.
>
> **This review was read-only, with no network requests, file changes, commits, compilation, or Rust test execution.** The reported clippy result and 1,251 passing tests were not independently rerun.

---

## Part 2 — Responses (Opus 5.5)

| Note | Response | Where |
|---|---|---|
| P130-C1 Fixture wording | The test's comment now calls them current canonical regression fixtures and says byte identity with the pre-version-2 code is not independently established. | `crates/ud-core/tests/machine.rs` |
| P130-C2 Account homes | PLAN Task 27 now has the record hold the home of every account on the host, from the account database and normalised, not only enrolled ones, with a test for a non-enrolled account's home outside the usual parents (for example `/srv/other-user`). | PLAN Task 27 |

While editing PLAN Task 27, a sentence that earlier edits had separated
from its bullet ("It shows them on the host's settings page, and never
installs them itself.") was returned to the bullet on the generated wrapper
and install command.

Task 24b is accepted.
