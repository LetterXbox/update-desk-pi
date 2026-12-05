# GPT-6 Astra review P77: Task 20b Parts 2 and 3, P76 fix

- **Review:** GPT-6 Astra, round P77 (2026-10-28), of the P76 fix to Task
  20b Parts 2 and 3, commit `100bc98` (`git diff 79ac4ee..100bc98`), and
  of the whole scope (`cddd62b..100bc98`), in its own worktree.
- **Verdict:** changes requested: 1 Low (C1), blocking Part 3; no
  remaining finding for Part 2.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths and line breaks
are written as backslashes.

---

## Part 1 — Review text (P77)

> **CHANGES REQUESTED**
>
> 1. **P77-C1 — Low — `update-desk/crates/ud-web/static/discovery.js:163`, `:172`; `update-desk/crates/ud-web/static/app.js:720`, `:730` — A reconciliation read overlapping the next save can leave enabled and denylist fields stale indefinitely.**
>
>    Reproduced using the controller and actual renderer methods:
>    - Start S1 on host A, leave and return.
>    - Complete S1. Its reconciliation read R1 starts, but Save is already enabled.
>    - Change enabled and denylist, then submit S2.
>    - Deliver R1’s pre-S2 snapshot while S2 is pending. It restores the old enabled flag and denylist.
>    - Complete S2. `saved()` restores only roots. Since R1 has already drawn, `settingsSeq === settingsDrawn`, so no further read starts.
>
>    The persisted settings were disabled with denylist `new`; the form showed enabled with denylist `old`, alongside “Saved. Exploration is off for this host.” Save remained enabled, with no request pending. Another save could submit those stale values.
>
>    **Fix:** retain the per-host save guard through reconciliation, releasing it in an outer `finally` after reconciliation succeeds or fails. Alternatively, invalidate earlier settings reads when a save starts and reconcile all saved fields on completion. Add a regression covering this ordering with the renderer, including failed reconciliation. Correct the sweep’s completeness claim.
>
>    **Blocks Part 3 acceptance.** Backend authorization remains unaffected.
>
> Judgement on points 1–3:
>
> 1. **P76-C1’s reversed-save-response reproduction is resolved.** The guard prevents concurrent PUTs for the same host across navigation. The broader sweep found:
>    - Host selection rejects earlier-generation settings and invalidates session/list reads; initial loading failures keep Save and Start unavailable.
>    - Open and Refresh preserve intended-session checks and read ordering; failed opens suppress actions against the previous session.
>    - Start refreshes its host’s list by identity; navigation suppresses automatic opening.
>    - End refreshes list and session independently.
>    - Answer and address actions reconcile the intended session, including failures and leave-and-return navigation. Failed reconciliation retains the read floor.
>    - Save handles PUT overlap and failure button recovery, but releases its guard before reconciliation finishes: **P77-C1 remains**. Session controls reflect the rendered snapshot, including ended state.
>
> 2. **The accounting is internally consistent:** `132 + 4 = 136`, and `129 detected + 7 survivors = 136`. The seven survivor categories match P71; paired experiments remain separate. The three new tests match their descriptions and pass. Mutation execution, pair reruns, Rust and headed results remain author-reported. The extended sweep overlooks the read/save interaction above.
>
> 3. **Parts 2 and 3 cannot yet be accepted together.** Reviewing the broader scope against REQUIREMENTS and DESIGN 7.7/7.8 found no additional blocking issue in resource-ID authority, restricted fetching, session budgeting, untrusted-output handling, product procedures or the explicitly scoped router evaluation. **Part 2 has no remaining finding; P77-C1 blocks Part 3.**
>
> **Verification:** Reviewed HEAD `100bc98` and both requested diff ranges. Discovery **38**, panel **9**, and extension **6** tests passed; both JavaScript syntax checks and whole-scope `git diff --check` passed. Independently reproduced P77-C1 in memory. Rust, mutation and headed checks were not rerun. No files were modified, no network requests were made, and no prohibited directories were read.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P77-C1 | A read-back overlapping the next save restored old fields | The review's first fix. A save holds its host's guard from the request until its read-back completes or fails, releasing it in an outer `finally`, so Save stays disabled through the read-back. Every successful save on the selected host now reads back every field, not only when the owner came back or a read was pending, and keeps its message; so the next save starts from what is stored. The floor raised at completion keeps any older read from being drawn. A floor at the start of a save was considered and left out: no settings read can be pending then, because Save needs the settings loaded and no save in flight. | `discovery.test.js`, 38 tests. Rewritten or new: a save read back, with the next refused until it is and then reading back every field (enabled, roots, denylist); the review's ordering (save, leave and come back, complete, second save refused until the read-back, then stored fields shown); a failed read-back releasing the guard, with the load sent on returning not drawn after it. P75's two tests assumed a second save could overlap a pending re-read, which can no longer happen; they were replaced. The test helper now takes an answered call off the pending list however it is answered; before, a call answered directly stayed listed and could be answered again in place of the real one. | Resolved |

**Sweep.** Save's answer sets the roots; its read-back then sets every
field, before any further save can start. The other answers set
messages; lists and sessions come from ordered reads. `astra-p76.md` has
a "Corrected in P77" note on its sweep.

**Corrected in P78** ([astra-p78.md](astra-p78.md)). Two statements above
were wrong.
- *"No settings read can be pending then"* is false: reads for an earlier
  choice of host can be pending when a save starts, and so can a Reload
  sent just before it (P79-C1). What holds instead:
  - a save's successful completion makes every settings read sent before
    it out of date;
  - the per-host guard prevents another save until the read-back is done;
  - a failed read-back marks the settings not current.
- *The failed read-back* was not handled. When old settings had already
  been drawn, Save was re-enabled over them.

**Mutation checks.** Each was run against the changed code, one at a time.
- **Totals:** 136 mutations: P76's 136, less 4 whose anchors the change
  removed, plus 4.
  - **2 are re-anchored:** *same-generation save leaves reads* and *no
    settings floor after save*.
  - ***Save not read back*** replaces *save not reread after returning*
    and *pending read not re-read*, since the read-back is now
    unconditional.
  - **1 is new:** *guard released before read-back*.

  129 are detected.
- **The 7 survivors** are those P71 accounts for: two equivalents
  (P65-C4, P66-C2); the one-sided *cut ignores escaping*; and the two
  symmetric pairs. Both pairs' combined experiments were run again
  against this round's code; each was detected (the sessions pair fails
  2 Node tests, the lists pair 1).

**Verification.** `ud-web` tests on the build host: 205 passed; `git diff
--check` clean. Only JavaScript changed this round, so the Rust workspace
and clippy were not rerun. Node: the extension's 6 tests, the panel's 9
and Discovery's 38 pass. Headed: the delayed-settings check and the
Discovery walk-through, including a save whose message stays through the
read-back, with no page errors and no overflow at 390 px.
