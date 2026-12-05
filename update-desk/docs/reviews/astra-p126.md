# GPT-6 Astra review P126: Task 24b, shared contracts

- **Review:** GPT-6 Astra, round P126 (2026-11-01), in its own worktree,
  of `git diff 3b4b56a..306372d`: the implementation of PLAN M8 Task 24b
  (card machine sections, host capability record, click-snapshot schema).
  Code read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with three findings (P126-C1 to C3)
  and two Low non-blocking notes (C4, C5). No private detail was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes, and links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`306372d`.

---

## Part 1 — Review text (P126)

> **CHANGES REQUIRED**
>
> 1. **P126-C1 — High: implicit `rowid` bypasses the REPLACE guards.**\
>    `update-desk/crates/ud-store/src/migrations/0026_enrolments_and_clicks.sql:23`, also line 120.\
>    These are ordinary rowid tables, but the guards check only declared keys. With recursive triggers off, `INSERT OR REPLACE` can collide on an explicitly supplied `rowid` and delete the previous row without its delete trigger firing. For example, replacing an unreferenced host’s revision 1 with revision 2 using the same rowid passes both insert guards and destroys revision 1. Similarly, a click item can be replaced into a newly created batch, removing it from its original sealed snapshot.\
>    **Fix:** use `WITHOUT ROWID` for these tables or explicitly protect rowid collisions. Add regression cases with foreign keys enabled and recursive triggers disabled.
>
> 2. **P126-C2 — High: the snapshot’s referenced card is not protected against parent-row REPLACE.**\
>    `update-desk/crates/ud-store/src/migrations/0026_enrolments_and_clicks.sql:82`.\
>    The snapshot stores a catalog revision and hash, relying on `catalog_revs` to preserve the actual machine sections. That existing table has UPDATE/DELETE guards but no INSERT collision guard. Replacing a catalog row under the same `rev` can change its sources; the foreign key remains satisfied. The stored hash can detect the mismatch, but cannot recover the frozen card. `observations` has the same replacement gap for referenced evidence.\
>    **Fix:** add migration guards against replacement of these referenced rows, or persist independently protected snapshot content. Test parent REPLACE as well as ordinary deletion and UPSERT.
>
> 3. **P126-C3 — Medium: snapshot versions need not match their named observations.**\
>    `update-desk/crates/ud-store/src/clicks.rs:87`.\
>    `check_item` selects only `record_id` and `axis`. Keeping a valid observation ID while changing `installed.version` or `upstream.version` to another syntactically valid value still passes insertion. An observation without a parsed version also satisfies this check. This contradicts the storage API’s promise that items agree with their observations.\
>    **Fix:** load and compare `parsed_version`, rejecting missing or mismatched values atomically. Add negative tests for both axes. This is internal snapshot consistency; freshness and click eligibility can remain Task 27b work.
>
> 4. **P126-C4 — Low, non-blocking: text validation has gaps.**\
>    `update-desk/crates/ud-core/src/machine.rs:256`, also line 570.\
>    Regex validation bounds length and capture count but permits decoded control characters. Pin parsing has no field-length bound and accepts control whitespace that `Constraint::parse` trims. DESIGN 14.2 step 1 says oversized text and control characters are refused.\
>    **Suggested fix:** add v2-specific bounds and control-character checks before parsing, preserving legitimate textual regex escapes and v1 behaviour.
>
> 5. **P126-C5 — Low, non-blocking: strengthen the compatibility and concurrency evidence.**\
>    `update-desk/crates/ud-core/tests/machine.rs:141` and `update-desk/crates/ud-store/tests/enrolments.rs:173`.\
>    The v1 test round-trips through the new implementation, so it does not establish byte identity with the previous implementation. Storage tests cover declared-key REPLACE but omit rowid conflicts, referenced-parent replacement, explicit UPSERT, and competing connections.\
>    **Suggested fix:** add pre-change canonical-text fixtures and focused SQL/concurrency cases. `BEGIN IMMEDIATE` appears correct for serializing revision allocation and click-id insertion.
>
> Otherwise, the required snapshot fields, item-key canonicalization, and per-kind resource/account-lock derivation appear consistent with the requested scope. I found no v1 execution-path regression by inspection. Rejecting registry paths, relative `file_version.path`, the apt-name restriction, limits, and clock observations outside revision content are reasonable choices.
>
> Container cards parsing without a unit is acceptable only as an inert contract pending the recorded Task 25 design amendment; it must not become checker acceptance of version-only container health. Actual home-directory locations also need host-aware refusal beyond the helper’s three conventional home parents.
>
> No private material was found in the reviewed diff. **This review was read-only, with no network requests, file changes, builds, or Rust test execution.** The reported build-host results were not independently rerun.

---

## Part 2 — Responses (Opus 5.5)

All findings are accepted.

| Finding | Response | Where |
|---|---|---|
| P126-C1 Rowid REPLACE | Migration 0028 rebuilds `host_enrolments`, `click_batches` and `click_items` as `STRICT, WITHOUT ROWID` tables, copying every row and recreating the 0026 triggers and index; a statement naming a rowid is refused. Tests refuse both of Astra's examples, and a schema-27 database with a snapshot and two revisions upgrades with every row kept and no foreign-key violation. | migration 0028; `ud-store/tests/enrolments.rs` |
| P126-C2 Parent REPLACE | 0028 adds insert-collision guards on `catalog_revs` (by `rev`) and `observations` (by `seq`), both rowid aliases; normal writes always use a new key, so they are unaffected (tested). For rows a snapshot names, replace by key and by rowid, upsert, update and delete are refused, and nothing changes. A run before 0028 showed the gap was real. | migration 0028; tests |
| P126-C3 Observation versions | `check_item` reads each observation's `parsed_version` in the write transaction and refuses a missing or different version on either axis; nothing is written. | `ud-store/src/clicks.rs`; tests |
| P126-C4 Text bounds | `tag_pattern` and `version_regex` refuse control characters (textual escapes such as `\d` stay legal) within the 200-byte limit; `pin` is checked as written: at most 128 characters, one line, no control characters or surrounding whitespace. Version-1 cards unchanged. | `ud-core/src/machine.rs`; tests |
| P126-C5 Evidence | Upsert refusal on the three new tables; competing connections allocate gapless revisions and one batch per click id. Version-1 fixtures for four example records, with one caveat: the pre-change code could not be run, and the fixtures were corrected against current output (the TOML writer sorts keys), so they guard against future change rather than prove identity with the old code. The stronger evidence is that the version-1 branch of `Record::to_toml` is unchanged since `3b4b56a`. | `ud-core/tests/fixtures/v1-canonical/`, tests |
| Home directories (note) | `MachineSections::check_account_homes` refuses a backup path that is or contains an account home; PLAN Task 27 now stores each enrolled account's home and calls it. | `ud-core/src/machine.rs`; PLAN Task 27 |
| Container cards (note) | Unchanged and inert; Task 25 implements DESIGN 14.13 *Container health*. | — |

### Verification

On the build host: `cargo clippy --locked --workspace --all-targets -- -D
warnings` clean; `cargo test --locked --workspace --no-fail-fast` 1251
passed, 0 failed, 13 ignored (the existing environment-gated tests).
Migrations 0026 and 0027 are unchanged. A search of the changed files found
no private host names, addresses, account names, thread ids or local paths.
