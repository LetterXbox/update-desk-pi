# GPT-6 Astra review P78: Task 20b Parts 2 and 3, P77 fix

- **Review:** GPT-6 Astra, round P78 (2026-10-28), of the P77 fix to Task
  20b Parts 2 and 3, commit `51dd64a` (`git diff 100bc98..51dd64a`), and
  of the whole scope (`cddd62b..51dd64a`), in its own worktree.
- **Verdict:** changes requested: 1 Low (C1), blocking Part 3. Part 2 can
  be accepted.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths and line breaks
are written as backslashes.

---

## Part 1 — Review text (P78)

> **CHANGES REQUESTED**
>
> 1. **P78-C1 — Low — `update-desk/crates/ud-web/static/discovery.js:91`, `:171–174` — Failed read-back can re-enable Save with obsolete settings.**
>
>    Reproduced with the controller and actual renderer methods:
>
>    - Start saving A with `enabled=false`, roots `/new`, denylist `new`.
>    - Leave for B and return to A.
>    - Let the return load display A’s old settings before the PUT completes.
>    - Complete the PUT successfully, then fail its read-back.
>
>    Save becomes enabled with `enabled=true`, roots `/old`, denylist `old`, no pending request and no error message. Submitting again sends all those obsolete values. `loaded` still identifies A, so releasing the guard makes `canSave()` true despite unsuccessful reconciliation.
>
>    The new failure test leaves the return load pending; it therefore misses the case where obsolete settings have **already drawn**.
>
>    **Fix:** release the in-flight guard on failure, but invalidate settings readiness and disable Save until a successful reload, with a visible error and recovery path. Alternatively, reconcile every field from an authoritative successful PUT response before enabling Save. Add the above regression using the renderer and correct the DESIGN/P77 sweep guarantees. **Blocks Part 3 acceptance.**
>
> Judgement on points 1–3:
>
> 1. **The exact P77 overlap is resolved; failure recovery remains incomplete.** The proposed outer `finally` was implemented correctly, but my earlier suggested fix was insufficient for failed reconciliation.
>
>    The sweep found:
>
>    - **Host selection/settings:** generation checks reject earlier navigation results; initial failures keep Save and Start unavailable. Successful read-back reconciles every field. Failed read-back retains the floor but can leave already-rendered obsolete settings actionable, as above.
>    - **Open/Refresh:** navigation, intended-session identity, host checks and read ordering reject stale responses. Failed opens suppress actions against the previously displayed session.
>    - **Start:** completion refreshes its host’s list by identity; navigation suppresses automatic opening. Failures report only in the original host generation.
>    - **Answer/Add address:** completion reconciles the intended session across leave-and-return navigation; failures also reconcile. Floors survive failed reloads.
>    - **End:** list and session reconciliation start independently; host/session navigation checks remain effective.
>    - **Rendering/buttons:** Save’s response changes roots; settings reads change every field. Other action responses primarily change messages or clear input fields. Session controls follow the rendered ended state. Save’s failure-recovery readiness is the remaining defect.
>
>    “No settings read can be pending” is **literally false**: abandoned-generation requests can remain pending when a subsequent host load completes and Save starts. The relevant narrower invariant holds through the UI handlers: no earlier settings read still **eligible to draw** is pending then. Generation, floor and drawn-sequence checks exclude those abandoned reads; this does not establish that already-displayed settings are current.
>
> 2. **Mutation accounting is internally consistent:** `136 − 4 + 4 = 136`; `129 + 7 = 136`. Two re-anchors, one replacement for two removed mutations, and one new mutation explain the inventory change. The seven survivor categories match P71; paired experiments remain separate. The helper correction and 38-test count check out. Mutation execution and pair reruns remain author-reported. The sweep’s completeness claim is contradicted by P78-C1.
>
> 3. **Part 2 can be accepted; Part 3 cannot yet.** The broader-scope review against REQUIREMENTS and DESIGN 7.7/7.8 found no additional blocking issue in resource-ID authority, restricted fetching, session budgeting, untrusted-output handling, product procedures or the explicitly scoped router evaluation. P78-C1 blocks joint acceptance.
>
> **Verification:** Reviewed HEAD `51dd64a` and both requested diff ranges. Discovery **38**, panel **9**, and extension **6** tests passed; both JavaScript syntax checks and whole-scope `git diff --check` passed. Independently reproduced P78-C1 in memory. Rust, mutations and headed checks were not rerun. Repository files remained unchanged; no network requests or prohibited-directory reads were made.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P78-C1 | A failed read-back re-enabled Save over obsolete settings | The review's first fix. The guard is still released in `finally`. When a save's read-back fails while its host is still on screen (`loadSettings` now answers `drawn`, `failed` or `stale`), the settings are marked not current (`loaded = null`), so `canSave()` and Start refuse. The view disables both and says why (`settingsUnavailable`). A new **Reload settings** button (`reloadSettings()`) reads them again and, once they draw, enables both. The P77 claim is corrected in `astra-p77.md`'s "Corrected in P78" note. That note was itself corrected after P79-C1: a Reload sent just before a save can still draw while the save is in flight. The guarantee is that the save's completion makes earlier reads out of date, the guard holds until the read-back is done, and a failed read-back marks the settings not current. | `discovery.test.js`, 40 tests (2 new): the review's ordering, where old settings are drawn on returning and the read-back fails, so nothing is saved or started until Reload succeeds; a failed read-back without leaving, which also stops Save. | Resolved |

**Mutation checks.** Each was run against the changed code, one at a time.
- **Totals:** 138 mutations: P77's 136, less 6 whose anchors the change
  removed, plus 8.
  - **6 are those 6 re-anchored:** *late host answers shown*, *failed load
    counts as loaded*, *settings unordered*, *no settings floor after
    save*, *save not read back* and *guard released before read-back*.
  - **2 are new:** *settings kept usable after a failed read-back* and
    *failed read-back not shown*.
  - **A third new mutation was dropped:** *reload without a floor*
    survived because the floor was redundant. Any older read is already
    kept from drawing by the floor the save raised or by drawing only the
    newest, so the floor was removed from `reloadSettings`.

  131 are detected.
- **The 7 survivors** are those P71 accounts for: two equivalents
  (P65-C4, P66-C2); the one-sided *cut ignores escaping*; and the two
  symmetric pairs. Both pairs' combined experiments were run again
  against this round's code; each was detected (the sessions pair fails
  2 of 40 Node tests, the lists pair 1).
- **A slip, recorded:** a one-line fix for a trailing blank line opened
  the Discovery test file for writing before reading it, and emptied it.
  The first P78 mutation runs therefore "survived" against no tests. The
  file was restored from Git, this round's two tests added again, and
  every P78 mutation rerun against the 40 tests. The totals above come
  from that rerun.

**Verification.** `ud-web` tests on the build host: 205 passed; `git diff
--check` clean. Only JavaScript and the Monitoring template changed this
round, so the Rust workspace and clippy were not rerun. Node: the
extension's 6 tests, the panel's 9 and Discovery's 40 pass. Headed:
- the delayed-settings check;
- the Discovery walk-through, with no page errors and no overflow at
  390 px;
- **Reload settings** shown and working, with Save enabled afterwards.
