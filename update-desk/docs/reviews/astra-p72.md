# GPT-6 Astra review P72: Task 20b Parts 2 and 3, P71 fixes

- **Review:** GPT-6 Astra, round P72 (2026-10-28), of the P71 fixes to
  Task 20b Parts 2 and 3, commit `88b97bd` (`git diff cdf1cdc..88b97bd`),
  and of the whole scope (`cddd62b..88b97bd`), in its own worktree.
- **Verdict:** changes requested: 1 Low (C1).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths and line breaks
are written as backslashes.

---

## Part 1 — Review text (P72)

> **CHANGES REQUESTED**
>
> 1. **P72-C1 — Low — `update-desk/crates/ud-web/static/discovery.js:151`, `:171` — Session navigation suppresses End’s host-list invalidation.**
>
>    `end()` invokes `relist` through `onSession`’s report callback, which is skipped if navigation changed while End was pending—even when the host remains unchanged.
>
>    Reproduced: session 1 is open; Start and End overlap; Start completes, requests a list and opens session 2; End(1) completes; the pending pre-End list arrives showing session 1 **Active**. End neither raises `listFloor` nor requests a replacement list. Manually opening another session while End is pending causes the same omission.
>
>    **Fix:** perform End’s host-scoped list invalidation and reload independently of the session-navigation guard. Retain that guard for session-detail updates and focus. Add deferred tests for same-host navigation and overlapping Start/End, including a pending pre-End list and a failed replacement.
>
> Judgement on points 1–3:
>
> 1. **C1 is resolved; C2 is incomplete; C3 is resolved as a documentation correction.** End reloads the unchanged session without awaiting its list. When raised, the list floor rejects earlier in-flight reads, including after a failed replacement. P72-C1 identifies a path where that floor is never raised.
>
> 2. **The revised accounting is internally consistent:** P70 has `106 − 1 + 7 = 112`, comprising 107 detected and five survivors. P71 has `112 + 5 = 117`, comprising 110 detected and seven survivors: two equivalents, one one-sided survivor and four members of symmetric pairs. The three combined experiments are counted separately. The escaping/refit explanation matches the code; actual mutation execution remains author-reported.
>
> 3. **Parts 2 and 3 should not yet be accepted together.** The broader review against REQUIREMENTS and DESIGN 7.7/7.8 found no additional blocking issue in documentation-resource authority, public-address fetching, redirect handling, session budgeting, product procedures or the scoped evaluation. Part 3 still needs the host-list continuation fix above.
>
> **Verification:** Reviewed HEAD `88b97bd` and both requested diff ranges. Discovery **20**, panel **9** and extension **6** tests passed; extension tests use local Unix-socket fixtures. `app.js` syntax and whole-scope `git diff --check` passed. Reproduced P72-C1 in memory. Cargo was unavailable; Rust, mutation and headed results were not independently rerun. No repository files were modified, no network requests were made, and no prohibited directories were read.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P72-C1 | Navigation suppressed End's list update | `end()` no longer goes through `onSession`. When the End request completes, `relist` runs whenever the host is still on screen, raising the list floor and re-reading the list. Only then is the navigation guard checked, and it covers just the session's own reload and focus. End, like the other actions, still runs only on the session shown when it is also the intended one. | `discovery.test.js`, 23 tests (3 new): End overlapping Start, with the pre-End list arriving after End's re-read; End while the owner opens another session, with a pending pre-End list and a failed re-read (neither drawn, session 1 not re-read); no End while another session is opening. | Resolved |

**Mutation checks.** Each was run against the changed code, one at a time.
- **Totals:** 120 mutations: P71's 117, with *end waits for the list*
  re-anchored to the new `end()`, and *action while another session
  opens* split in two (the check now appears in `onSession` and in
  `end`), plus 2 new: *end relist behind navigation* and *end reloads
  after leaving*. 113 are detected.
- **The 7 survivors** are those P71 accounts for:
  - two equivalents (P65-C4, P66-C2);
  - the one-sided *cut ignores escaping*;
  - the two symmetric pairs: *late sessions shown* with *no floor on
    host change*, and *late lists shown* with *no list floor on host
    change*.

  Their combined experiments are unchanged by this round, which touched
  neither half of any pair.

**Verification.** `ud-web` tests on the build host: 205 passed; `git diff
--check` clean. Only JavaScript changed this round, so the Rust workspace
and clippy were not rerun. Node: the extension's 6 tests, the panel's 9
and Discovery's 23 pass. Headed: the delayed-settings check and the
Discovery walk-through, with no page errors and no overflow at 390 px.
