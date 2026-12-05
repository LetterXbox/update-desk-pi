# GPT-6 Astra review P76: Task 20b Parts 2 and 3, P75 fix

- **Review:** GPT-6 Astra, round P76 (2026-10-28), of the P75 fix to Task
  20b Parts 2 and 3, commit `79ac4ee` (`git diff 7915cfa..79ac4ee`), and
  of the whole scope (`cddd62b..79ac4ee`), in its own worktree.
- **Verdict:** changes requested: 1 Low (C1), blocking Part 3; no
  remaining finding for Part 2.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths and line breaks
are written as backslashes.

---

## Part 1 — Review text (P76)

> **CHANGES REQUESTED**
>
> 1. **P76-C1 — Low — `update-desk/crates/ud-web/static/discovery.js:149`, `:156`; `update-desk/crates/ud-web/static/app.js:729` — Overlapping save responses can leave stale settings displayed indefinitely.**
>
>    Save remains enabled during requests. Without navigating:
>    - Send S1 with roots `/first`, then S2 with roots `/second`.
>    - The server commits S1, then S2, but S1’s response is delayed.
>    - Deliver S2’s response, then S1’s response.
>
>    `view.saved()` replaces the displayed roots with each response. Neither completion starts a settings read because `settingsSeq === settingsDrawn`. Independently reproduced: the server’s final roots are `/second`, the displayed roots become `/first`, and no reconciliation read is pending. Raising the settings floor does not protect against stale **save responses**.
>
>    **Fix:** reconcile successful overlapping saves through ordered authoritative settings reads, and prevent delayed save responses from overwriting reconciled fields. Alternatively, serialize saves per host, including across navigation. Add deferred regressions for reversed response delivery and failed reconciliation; update the sweep’s completeness claim.
>
>    **Blocks Part 3 acceptance.** Backend authorization remains unaffected.
>
> Judgement on points 1–3:
>
> 1. **P75-C1’s specific reproduction is resolved.** Every successful save on the selected host raises the floor; the replacement read preserves the save message, and its failure does not revive older reads. The broader sweep found:
>    - Host selection rejects previous-generation settings and invalidates earlier session/list reads.
>    - Open distinguishes intended and displayed sessions; failed opens suppress actions against the previous session. Refresh does not navigate.
>    - Start refreshes its host’s list by identity; navigation suppresses automatic opening.
>    - End refreshes the list independently and the intended session by identity.
>    - Answer and address actions refresh the intended session, including after leaving and returning. Failed action responses also reconcile; failed reconciliation retains the floor.
>    - Actions completing on another selected host do not redraw their original host.
>  \
>    These paths satisfy the reviewed read-ordering and navigation rules. **Save still has the overlapping-response gap above**, so the overall freshness guarantee is incomplete.
>
> 2. **The accounting is internally consistent:** `129 − 2 + 5 = 132`, comprising two replacements and three additions; `125 detected + 7 survivors = 132`. The seven survivor categories match P71, and combined experiments remain separate. The three added tests match their descriptions. Actual mutation execution and pair reruns remain author-reported, not independently verified.
>
> 3. **Parts 2 and 3 cannot yet be accepted together.** Reviewing the broader scope against REQUIREMENTS and DESIGN 7.7/7.8 found no additional blocking issue in resource-ID authority, restricted fetching, session budgeting, untrusted-output handling, product procedures or the explicitly scoped router evaluation. **Part 2 has no remaining finding; P76-C1 blocks Part 3.**
>
> **Verification:** Reviewed HEAD `79ac4ee` and both requested diff ranges. Discovery **35**, panel **9**, and extension **6** tests passed; both JavaScript syntax checks and whole-scope `git diff --check` passed. Reproduced P76-C1 with deferred responses in memory. Rust, mutation and headed checks were not rerun. No files were modified, no network requests were made, and no prohibited directories were read.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P76-C1 | Overlapping save answers could leave stale settings | Saves of one host are serialized, as the review's alternative suggests. The controller keeps the hosts with a save in flight (`saving`). `save()` refuses while the selected host is among them, the host is removed when the answer arrives (in `finally`), and the view's Save follows `canSave()`, through the new `view.saveEnabled`. Choosing the host again after leaving keeps Save disabled until that host's save completes. With one save at a time, answers arrive in the order sent, and P75's invalidation applies to each. | `discovery.test.js`, 38 tests (3 new): a second save refused while the first is in flight, then allowed; a save in flight blocking the same host after leaving and coming back, with the settings re-read on completion; a failed save enabling Save again and reading nothing. | Resolved |

**Sweep, extended to answers that set data.** Of the actions' answers,
only Save's sets data on screen, the roots. Answer, address and Start set
a message; the session list and the session come from ordered reads. So
serializing saves closes this class. `astra-p75.md` has a "Corrected in
P76" note on its sweep.

**Corrected in P77** ([astra-p77.md](astra-p77.md)). Serializing the save
requests was not enough. The guard was released before the save's
read-back, so the next save could overlap it, and the read-back from
before that save could restore the enabled flag and the denylist.

**Mutation checks.** Each was run against the changed code, one at a time.
- **Totals:** 136 mutations: P75's 132, none removed, plus 4 new:
  - *saves not serialized*;
  - *saving never cleared*;
  - *save enabled while saving*;
  - *save state not restored on load*.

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
Discovery walk-through, including a save, with no page errors and no
overflow at 390 px.
