# GPT-6 Astra review P75: Task 20b Parts 2 and 3, P74 fix

- **Review:** GPT-6 Astra, round P75 (2026-10-28), of the P74 fix to Task
  20b Parts 2 and 3, commit `7915cfa` (`git diff 6825258..7915cfa`), and
  of the whole scope (`cddd62b..7915cfa`), in its own worktree.
- **Verdict:** changes requested: 1 Low (C1), blocking Part 3; no
  remaining finding for Part 2.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths and line breaks
are written as backslashes.

---

## Part 1 — Review text (P75)

> **CHANGES REQUESTED**
>
> 1. **P75-C1 — Low — `update-desk/crates/ud-web/static/discovery.js:147` — A same-generation save does not invalidate an outstanding settings read.**
>
>    Independently reproduced in memory:
>    - On A, send save S1; navigate A→B→A and finish loading A’s settings.
>    - Complete S1, which starts settings reload R1. Hold R1’s response.
>    - Send and complete save S2 without navigating.
>    - Deliver R1’s snapshot from before S2.
>
>    S2 returns through lines 147–149 without raising `settingsFloor`. R1 consequently overwrites the settings after S2 succeeded. My reproduction displayed roots `/first` after successfully saving `/second`, with no replacement settings read pending. The UI permits this because Save remains enabled.
>
>    **Fix:** separate save reporting from invalidation. Every successful save affecting the selected host must invalidate earlier settings reads, including saves completed under the original generation. Reconcile through an ordered authoritative settings reload. Add a deferred regression covering this overlap and a failed replacement read. Update the response matrix’s completeness claim accordingly.
>
>    **Blocks Part 3 acceptance:** the stated post-change freshness guarantee remains violated. Backend authorization is unaffected.
>
> Judgement on points 1–3:
>
> 1. **P74-C1’s reported End, consent and resource-action defect is resolved.** Identity-based follow-up now survives A→B→A; End refreshes its list independently of session navigation, and session reloads respect the intended session. Start also refreshes after returning without opening its new session. However, the two rules are **not completely applied**: P75-C1 leaves settings vulnerable when saves and return-triggered reloads overlap.
>
> 2. **The accounting is internally consistent:** `122 − 7 + 14 = 129`, comprising seven replacements and seven additions; `122 detected + 7 survivors = 129`. The survivor categories match P71, and combined experiments are counted separately. Actual mutation execution and the reported reruns remain author-reported. The six added tests match their descriptions but omit the overlap above.
>
> 3. **Parts 2 and 3 cannot yet be accepted together.** Reviewing the broader scope against REQUIREMENTS and DESIGN 7.7/7.8 found no additional blocking issue in resource authority, restricted fetching, budgeting, product procedures or the explicitly scoped evaluation. Part 2 has no remaining finding from this review; **P75-C1 blocks Part 3**.
>
> **Verification:** Reviewed HEAD `7915cfa` and both requested diff ranges. Discovery **32** and panel **9** tests passed; both JavaScript syntax checks and whole-scope `git diff --check` passed. Independently reproduced P75-C1 using deferred responses in memory. Rust, extension, mutation and headed checks were not rerun. No files were modified, no network requests were made, and no prohibited directories were read.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P75-C1 | A save without leaving left an earlier settings read live | Reporting and invalidation are separate in `save()`. The result is reported if the owner stayed. Every successful save on the selected host then raises the settings floor, so no read sent before it is drawn. The settings are read again if the owner left and came back, or if a read was still pending (`settingsSeq > settingsDrawn`). That re-read keeps the save's message (`hostSettings(data, keepMessage)`). A save with nothing pending is reported, not re-read. `astra-p74.md` has a "Corrected in P75" note on its completeness claim. | `discovery.test.js`, 35 tests (3 new): the reproduction, where a save made after a held re-read means the held one is not drawn, its own re-read is, and the message is kept; the same with the second re-read failing, where the older read is still not drawn and the save's own result stays shown; a save with nothing pending, reported and not re-read. | Resolved |

**Sweep.** Every handler was checked against the two rules for every
navigation:
- **Choosing a host:** drops older reads by generation, and raises the
  session and list floors.
- **Save:** as above.
- **Start:** re-reads the list by identity.
- **End:** re-reads the list and the session.
- **Answer and address:** re-read the session; they do not change the
  list.
- **Refresh:** does not navigate.

No other path was found where a completed action leaves an earlier read
of what it changed live.

**Corrected in P76** ([astra-p76.md](astra-p76.md)). The sweep above
missed that two saves sent together could be answered in reverse order.
The older answer then set its roots on screen after the newer one, and
no read reconciled them.

**Mutation checks.** Each was run against the changed code, one at a time.
- **Totals:** 132 mutations: P74's 129, less 2 whose anchors the change
  removed, plus 5.
  - **2 are those 2 re-anchored:** *save not reread after returning* and
    *no settings floor after save*.
  - **3 are new:**
    - *same-generation save leaves reads*;
    - *pending read not re-read*;
    - *message replaced by re-read*.

  125 are detected.
- **The 7 survivors** are those P71 accounts for: two equivalents
  (P65-C4, P66-C2); the one-sided *cut ignores escaping*; and the two
  symmetric pairs. Both pairs' combined experiments were run again
  against this round's code; each was detected (the sessions pair fails
  2 Node tests, the lists pair 1).

**Verification.** `ud-web` tests on the build host: 205 passed; `git diff
--check` clean. Only JavaScript changed this round, so the Rust workspace
and clippy were not rerun. Node: the extension's 6 tests, the panel's 9
and Discovery's 35 pass. Headed: the delayed-settings check and the
Discovery walk-through, including saving settings, with no page errors
and no overflow at 390 px.
