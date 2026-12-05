# GPT-6 Astra review P73: Task 20b Parts 2 and 3, P72 fix

- **Review:** GPT-6 Astra, round P73 (2026-10-28), of the P72 fix to Task
  20b Parts 2 and 3, commit `74876c8` (`git diff 88b97bd..74876c8`), and
  of the whole scope (`cddd62b..74876c8`), in its own worktree.
- **Verdict:** changes requested: 1 Low (C1).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths and line breaks
are written as backslashes.

---

## Part 1 — Review text (P73)

> **CHANGES REQUESTED**
>
> 1. **P73-C1 — Low — `update-desk/crates/ud-web/static/discovery.js:176`, `:151` — Reopening the affected session suppresses its post-action invalidation.**
>
>    Reproduced in memory: open session 1, send End, click session 1’s still-enabled **Open** button, complete End, then deliver the active snapshot captured by that Open request. `open()` incremented `nav`, so End returns before raising `floorSeq` or requesting fresh details. The old snapshot is drawn after End succeeds, leaving active controls displayed even though the refreshed list can say **Ended**.
>
>    Navigating to another session and back has the same underlying problem. `onSession` also suppresses invalidation for pending consent/resource actions when the affected session is reopened.
>
>    **Fix:** separate mutation invalidation from navigation-dependent reporting and focus. When the affected host/session is currently intended, invalidate its outstanding reads and reload under the current navigation, even if navigation changed since the action began. Keep stale reporting/focus suppressed and do not reopen a different session. Add deferred tests for reopening the same session and navigating away/back, including a failed replacement read.
>
> Judgement on points 1–3:
>
> 1. **P72-C1 is resolved.** End now raises the host-list floor and requests its replacement independently of same-host session navigation. The three added tests match the response matrix. However, P73-C1 identifies a remaining session-detail interleaving; backend enforcement still prevents this display defect from granting authority.
>
> 2. **The accounting is internally consistent:** `117 + 1` from splitting one mutation into two, plus two new mutations, equals **120**. Re-anchoring adds none. **113 detected + 7 survivors = 120**. The survivor categories match P71: two equivalents, one one-sided survivor and four members of symmetric pairs. Actual mutation execution remains author-reported.
>
> 3. **Parts 2 and 3 should not yet be accepted together.** Review of the broader scope against REQUIREMENTS and DESIGN 7.7/7.8 found no additional blocking issue in documentation-resource authority, fetching restrictions, session budgeting, product procedures or the documented evaluation scope. Part 3 still needs the session-detail correction above.
>
> **Verification:** Reviewed HEAD `74876c8` and both requested diff ranges. Discovery **23** and panel **9** tests passed; `app.js` syntax and whole-scope `git diff --check` passed. Independently reproduced the remaining controller issue in memory for End, consent and resource actions. Rust, extension, mutation and headed checks were not rerun. No files were modified, no network requests were made, and no prohibited directories were read.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P73-C1 | Reopening the affected session suppressed invalidation | When an action (a consent answer, an address, End) completes on the same host, `changed(id)` raises the read floor and reads the session again whenever it is the session the owner is on now, under the current navigation, however the owner got there. A different session is not touched. Reporting the result, and focus, still need the owner never to have left. End re-reads the list as before (P72). | `discovery.test.js`, 26 tests (3 new): End, then Open on the same session, where the snapshot from before End is not drawn and End's reload is; an answer completing after leaving and coming back, which reloads without reporting; a failed reload after reopening, where the older snapshot is not drawn. | Resolved |

**Mutation checks.** Each was run against the changed code, one at a time.
- **Totals:** 122 mutations: P72's 120, less 6 whose anchors the change
  removed, plus 8.
  - **Five are those 6 re-anchored:** *no floor after an action*, *end
    waits for the list*, *end relist behind navigation* and *action
    while another session opens*, and *answer continues after leaving*,
    renamed *answer reported after leaving* because only the report now
    depends on staying.
  - ***End reloads after leaving* was dropped:** End now reloads the
    session after leaving if the owner is back on it.
  - **Three are new:** *action no reload after returning*, *end no reload
    after returning* and *another session reloaded*.

  115 are detected.
- **The 7 survivors** are those P71 accounts for: two equivalents
  (P65-C4, P66-C2); the one-sided *cut ignores escaping*; and the two
  symmetric pairs. Both pairs' combined experiments were run again
  against this round's code; each was detected (the sessions pair fails
  2 Node tests, the lists pair 1).

**Verification.** `ud-web` tests on the build host: 205 passed; `git diff
--check` clean. Only JavaScript changed this round, so the Rust workspace
and clippy were not rerun. Node: the extension's 6 tests, the panel's 9
and Discovery's 26 pass. Headed: the delayed-settings check and the
Discovery walk-through, with no page errors and no overflow at 390 px.
