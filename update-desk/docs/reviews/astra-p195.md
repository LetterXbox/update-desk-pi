# GPT-6 Astra review P195: Task 27b part 1, the click and its snapshot

- **Review:** GPT-6 Astra, round P195 (2026-11-07), in its own worktree,
  of `git diff a7408b4..6d71465`: PLAN M8 Task 27b part 1, made by Opus
  5.5 through a helper session. With `--pi-updates`, Inventory rows show
  DESIGN 14.1 item 2's facts and one control; `POST /updates` compares
  the card, enrolment and observations in one transaction and writes
  the snapshot, idempotent on the click id; version-2 checker runs
  record observations; items stay pending. Code read only; the reviewer
  did not compile or run the tests.
- **Verdict:** **changes required**, with three findings (P195-C1 to C3)
  and non-blocking notes. No path other than the owner's guarded POST
  was found to create a snapshot. No private operational material was
  found.
- **Responses:** Opus 5.5 made the fixes, through a helper session, in
  the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`6d71465`.

---

## Part 1 — Review text (P195)

> **CHANGES REQUIRED**
>
> 1. **P195-C1 — Medium: idempotence does not bind the click id to its items.**
>
>    References: update-desk/crates/ud-store/src/clicks.rs:454; update-desk/crates/ud-store/tests/clicks.rs:326; update-desk/docs/DESIGN.md:5358.
>
>    Once click id X creates a batch for item A, submitting X with item B—or different observations, card or enrolment revisions—returns A’s batch successfully. The new store test explicitly expects this even for `no-such-record`. This creates no additional authorization, but falsely acknowledges a different request as the same click.
>
>    Compare the submitted items and their frozen fields against the existing snapshot before returning `AlreadyClicked`. Reject mismatches without writing. An identical retry should still succeed after the live state changes. Replace the current test with identical-retry and mismatched-payload cases, including concurrent submissions.
>
> 2. **P195-C2 — Medium: freshness uses a clock reading taken before lock waits.**
>
>    References: update-desk/crates/ud-web/src/routes/updates.rs:89; update-desk/crates/ud-store/src/clicks.rs:452; update-desk/crates/ud-store/src/clicks.rs:464; update-desk/crates/ud-core/src/update_row.rs:354; update-desk/docs/DESIGN.md:433.
>
>    A request arrives with evidence just under 24 hours old, then waits for the store mutex or SQLite write lock. The transaction subsequently accepts it using the earlier timestamp, although the evidence has expired. A backwards clock adjustment during that interval similarly escapes the future-evidence check. The snapshot also receives the earlier timestamp.
>
>    Pass an injectable clock into the transaction and read it after lock acquisition and blocking reads, immediately before the freshness decision. Use that decision time for the snapshot. Add controlled lock-wait tests crossing the freshness boundary and moving the clock backwards.
>
> 3. **P195-C3 — Medium: real failed reads do not offer the documented Re-check control.**
>
>    References: update-desk/crates/ud-core/src/update_row.rs:346; update-desk/crates/ud-core/src/checker.rs:1615; update-desk/crates/ud-core/src/checker.rs:1894; update-desk/crates/ud-core/tests/update_row.rs:312; update-desk/docs/DESIGN.md:5247.
>
>    After an accepted card’s scheduled re-check encounters an upstream timeout, the checker produces a valid Failed verdict. `evaluate` immediately returns `Nothing` for its reliability No, before reaching the failed/missing-evidence branches. The row therefore has no Re-check button and describes an inability to perform the update, despite the immediate problem being unreadable evidence.
>
>    The unit tests miss this because they replace observations while retaining an Accepted checker result. Preserve Task 26’s reliability verdict, but distinguish evidence failures when selecting the row control: offer Re-check for those failures while retaining no control for monitor-only capability/restore failures. Test actual checker-produced failures and reconcile the new *As built* precedence with 14.1 item 2.
>
> Non-blocking notes:
>
> - The production snapshot path is the guarded owner POST. I found no new Pi/tool or GET path that creates a snapshot. Missing/wrong Origin or CSRF fails the existing guard; another session cannot reuse the original session’s token. A click id alone grants no authority.
> - Apart from C1/C2, the immediate transaction correctly encloses comparisons and writes. Card hashes cover pin/channel changes; enrolment and checker-context comparisons bind host/account settings; observation ids reject newer answers; current scope and adoption eligibility are checked. SQLite serializes competing writers.
> - Row facts and restore summaries match the requested categories. Moving `of_stored` into `ud-core` preserves the existing reliability validation.
> - Observation insertion and run completion share one transaction. Probe revision 0 cannot match normally allocated publication revisions. Migration 0034 has source tests for upgrading existing rows, immutability, subsequent observations and foreign keys. Skipping these rows in `last_check` preserves its inventory-check meaning. The `scheduled` label for manual re-checks is explicitly documented.
> - All five named tests exist, but their presence does not resolve the findings above. The row/control and click boxes need corrections before acceptance; item keys, observations and pending display appear implemented. Multi-selection and individual re-check deferrals are documented.
> - I found no private operational material in the scoped diff. Task 27 Part E was excluded.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5, through a helper session)

All three findings are accepted and fixed. DESIGN 14.1 *As built (PLAN
Task 27b)* is updated: the "One decision" precedence now follows item 2,
and the transaction text covers click-id binding and the decision time.
PLAN Task 27b has a *Review P195* entry.

| Finding | Response | Where |
|---|---|---|
| P195-C1 idempotence does not bind the click id to its items | A known click id is compared with its stored snapshot, never with the live state. Every item must match, in order: record, catalog revision, card SHA-256, enrolment revision and both observation ids. The same request returns its batch, even after the state has changed. Any other request is refused with 409 *This click id was already used for a different request*, and nothing is written. | `ud-store/src/clicks.rs`, `ud-web/src/routes/updates.rs`, tests |
| P195-C2 freshness uses a clock reading taken before lock waits | `click_update` takes the desk's clock. It reads every item's facts first, then reads the clock once, after the store mutex, the SQLite write lock and those reads. Every item is decided at that time, and the snapshot and batch id are dated by it. | `ud-store/src/clicks.rs`, `ud-web/src/routes/updates.rs`, tests |
| P195-C3 real failed reads do not offer the documented Re-check control | When choosing the control, the row tells evidence failures from capability and restore failures. It does so by the checker's own classes (`upstream_unreadable`, `installed_unreadable`, `evidence_not_acquired`) and only for a well-formed result. Evidence failures offer Re-check; every other No, monitor only included, keeps no control. Task 26's verdict is unchanged. | `ud-core/src/update_row.rs`, tests |
| Other notes (no unauthorized snapshot path; transaction scope; row facts; observations; migration) | No change. | — |

### Notes

- **Designer's calls:**
  - Only the three read failures offer Re-check. Classes such as `installed_unparsed`, `upstream_no_version` and `not_comparable` keep no control. That narrows item 2's "not comparable" wording to the review's "read failed" scope, and is left for review.
  - Item order counts when comparing a reused click id.
  - Task 24b's test-only `insert_click_snapshot` keeps its accepted behaviour.
- **Left for review:** Monitoring still shows Task 26's "cannot perform" text for a read failure, while Inventory now offers Re-check.
- **Tests added:**
  - the real checker on a timed-out upstream read, a failed installed reader and missing reads (Re-check), against a reboot-capable unit, unpreparable restore material and an unenrolled host (no control);
  - a reused click id with each field changed, another item and one more item;
  - an identical retry after a state change;
  - concurrent submissions of one id, same and different;
  - the clock read once inside the transaction, a lock wait across the 24-hour window, and a clock stepped back;
  - web tests for a reused id and for a failed upstream read.

  Each original bug, put back, makes the new tests fail.

### Verification

The helper ran fmt, clippy and the privacy scan; all were clean. Opus 5.5 reran on the build host:
- fmt clean;
- `cargo test --locked --workspace --no-fail-fast`: 1936 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 310 root-ns tests passed.

A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
