# GPT-6 Astra review P71: Task 20b Parts 2 and 3, P70 fixes

- **Review:** GPT-6 Astra, round P71 (2026-10-28), of the P70 fixes to
  Task 20b Parts 2 and 3, commit `cdf1cdc` (`git diff af19d8a..cdf1cdc`),
  and of the whole scope (`cddd62b..cdf1cdc`), in its own worktree.
- **Verdict:** changes requested: 2 Low (C1, C2), 1 Minor (C3).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths and line breaks
are written as backslashes.

---

## Part 1 — Review text (P71)

> **CHANGES REQUESTED**
>
> 1. **P71-C1 — Low — `update-desk/crates/ud-web/static/discovery.js:152` — End delays snapshot invalidation until the list reload finishes.**
>
>    After `api.end` succeeds, `end()` awaits `listSessions` before `onSession` raises the floor and reloads the session. Reproduced: start Refresh, complete End, leave the list request pending, then deliver the pre-End refresh. It draws an active session after End succeeded. If the list request stalls, the automatic session reload never starts.
>
>    **Fix:** raise the floor and initiate the session reload immediately after End completes. Reload the list independently. Add a deferred test that holds the list response pending while delivering a pre-End snapshot.
>
> 2. **P71-C2 — Low — `update-desk/crates/ud-web/static/discovery.js:65` — Same-host session lists can regress.**
>
>    `listSessions` checks host identity but has no request ordering. An earlier list can overwrite a newer post-Start or post-End list, hiding a newly created session or restoring an “Active” row for an ended session. I reproduced the newer ended list being replaced by an older active list. The session-detail sequencing does not protect this view.
>
>    **Fix:** give list requests their own ordering and mutation floor. Add overlapping initial-load/Start/End list tests, including a failed newer reload.
>
> 3. **P71-C3 — Minor — `update-desk/docs/reviews/astra-p70.md:70`, `:85` — Mutation accounting remains inconsistent.**
>
>    - 106 existing mutations plus seven additions is **113**, not 112; no removal is documented.
>    - 107 detected plus two equivalents plus four individual survivors is also **113**.
>    - Calling *no refit after redaction* an independently surviving layer contradicts the response matrix’s statement that the new expansion regression fails without refitting. Pre-redaction escaping-aware sizing cannot compensate for subsequent redaction expansion.
>
>    **Fix:** reconcile the actual mutation inventory and individual results. Separate single-mutant counts from the two combined-mutant experiments, and correct the claimed escaping/refit redundancy. Do not resolve this by changing only the total.
>
> Judgement on points 1–3:
>
> 1. **P70-C1 is substantially but incompletely resolved.** Navigation, intended-session tracking, failed-open action suppression, concurrent action reloads and the refresh floor work as described; End and list ordering retain the issues above. Ended-session controls are disabled by the renderer, and backend activity checks preserve the authorization boundary.
>
>    **P70-C2’s reported expansion defect is resolved.** The refit removes an existing trailing `[cut]` before adding one, preserves the closing delimiter and sibling fields, and decreases the UTF-8-safe prefix until it fits. The first newline is a valid opening-tag boundary for the current fixed exploration origins and canonical URL origins. No additional redaction pass is needed merely to shorten already-redacted body text. My translated expansion reproduction shrank from **36,321 to 32,768 bytes**, retaining the closing tag.
>
>    **P70-C3’s historical P69 correction is resolved**, including the equivalent references, but the new P70 accounting needs correction. The hash qualification is accurate.
>
> 2. **The response matrix mostly matches the implementation and tests.** Its End-completion guarantee is premature, and its mutation narrative is internally contradictory. Rust, clippy, mutation execution and headed checks remain author-reported evidence.
>
> 3. **Task 20b Parts 2 and 3 should not yet be accepted together.** The broader scope review found no additional blocking issue in resource-ID authority, public-address fetching, redirects, session budgeting, product procedures or the explicitly scoped router evaluation. Complete the remaining UI ordering fixes and reconcile the verification record.
>
> **Verification:** Reviewed HEAD `cdf1cdc` and both requested diff ranges against REQUIREMENTS and DESIGN 7.7/7.8. Node tests passed: extension **6**, panel **9**, Discovery **17**. `app.js` syntax and whole-scope `git diff --check` passed. Ran in-memory controller reproductions and a translated serialization/refit reproduction. Cargo was unavailable. No files were modified, no network requests were made, and no prohibited directories were read.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P71-C1 | End waited for the list | End's continuation now reports and reloads straight away: when End completes on the session still on screen, the read floor is raised and the session is read again at once. The list is re-read separately and not awaited (`relist`). | `discovery.test.js`: after End, a refresh from before it is not drawn while the list is still pending, and the session is reloaded without waiting for the list. The earlier End test now checks that the reload sent before a host change is not drawn. | Resolved |
| P71-C2 | Lists could regress | Lists have their own ordering: `listSeq`, `listDrawn` and `listFloor`. A list is drawn only if it is the newest, it is not below the floor, and the read succeeded; a failed read leaves the list shown. `relist`, after a Start or an End, raises the floor before reading, and so does choosing a host. | An older list not drawn over the one after Start. A failed list after Start, followed by the older list from before it: neither drawn. | Resolved |
| P71-C3 | P70's accounting was inconsistent | `astra-p70.md` has a "Corrected in P71" note. It covers the 112 (one dropped mutation, now named), the 5 individual survivors, the separate combined experiments, and that *no refit after redaction* is detected alone, so its pair is one-sided. | — | Resolved |

**Mutation checks.** Each was run against the changed code, one at a time.
- **Totals:** 117 mutations: P70's 112, none removed or re-anchored, plus 5
  new:
  - *end waits for the list*;
  - *lists unordered*;
  - *no list floor*;
  - *failed list drawn*;
  - *no list floor on host change*.

  110 are detected and 7 survive alone.
- **The 7 survivors:**
  - two equivalents: *bound not checked before a line* (P65-C4,
    [astra-p65.md](astra-p65.md)) and *deferred reservation* (P66-C2,
    [astra-p66.md](astra-p66.md));
  - *cut ignores escaping*, covered by the refit after redaction, which
    also fits escaped text; the refit's own mutation is detected alone;
  - two symmetric pairs, each half covering the other:
    - *late sessions shown* with *no floor on host change*;
    - *late lists shown* with *no list floor on host change*. The list
      floor raised on choosing a host blocks an earlier host's list on its
      own; it was added by this round.
- **Combined experiments,** separate from the counts above; each was
  detected:
  - *cut ignores escaping* with *no refit after redaction*:
    `untrusted_block_keeps_its_closing_tag` and
    `untrusted_block_fits_after_the_final_redaction` fail;
  - the sessions pair: a Node test fails;
  - the lists pair: a Node test fails.

**Verification.** On the build host: `cargo test --workspace`: 901
passed, 12 ignored; `cargo fmt --check` and `git diff --check` clean.
Clippy was not rerun, because no Rust changed this round. Node: the
extension's 6 tests, the panel's 9 and Discovery's 20 pass. Headed: the
delayed-settings check and the Discovery walk-through, with no page
errors and no overflow at 390 px.
