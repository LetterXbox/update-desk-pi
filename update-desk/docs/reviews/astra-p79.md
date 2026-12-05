# GPT-6 Astra review P79: Task 20b Parts 2 and 3 acceptance

- **Review:** GPT-6 Astra, round P79 (2026-10-28), of the P78 fix to Task
  20b Parts 2 and 3 (`git diff 51dd64a..1d60123`) and of their whole scope
  (`git diff cddd62b..1d60123`), in its own worktree.
- **Verdict:** accepted. One non-blocking Minor finding (C1), on
  documentation.
- **Responses:** Opus 5.5, in the commit that adds this file. C1 was
  fixed without another round.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths and line breaks
are written as backslashes.

---

## Part 1 — Review text (P79)

> **ACCEPTED**
>
> 1. **P79-C1 — Minor — `update-desk/crates/ud-web/static/discovery.js:169`; `update-desk/docs/reviews/astra-p78.md:62` — Reload invalidates the corrected pending-read claim.**
>
>    With settings loaded, click Reload, then Save before Reload answers. Save starts, and that pending reload remains eligible to draw until the successful PUT raises `settingsFloor`. Independently reproduced using the controller and actual renderer methods.
>
>    **Fix:** replace the claim with the actual guarantee: successful Save completion invalidates earlier settings reads, and the per-host guard prevents another save until reconciliation finishes; failed reconciliation invalidates readiness. Correct the corresponding P77 annotation and P78 response text.
>
>    **Does not block acceptance:** the guard, completion floor and failed-read-back invalidation protect the required behavior despite this inaccurate explanation.
>
> Judgement on points 1–3:
>
> 1. **P78-C1 is resolved.** The reported leave-and-return sequence now disables Save and Start, invalidates `target()`, reports the failure and permits recovery through Reload.
>
>    The handler sweep found no additional blocker:
>    - **Host selection/settings/Reload:** navigation rejects abandoned responses; overlapping successful reads cannot regress a newer displayed snapshot. Initial-load failure and failed recovery retain disabled controls. Successful recovery restores readiness.
>    - **Save/Reload overlap:** pre-completion reads cannot draw after the save’s completion floor. Reload cannot release the save guard. A newer successful reload can supersede the automatic read-back, including its subsequent failure.
>    - **Open/Refresh:** navigation, intended-session identity, host checks and ordering remain effective; failed opens suppress actions against the previously displayed session.
>    - **Start:** reconciles its host’s list; navigation suppresses automatic opening.
>    - **Answer/Add address:** reconcile the intended session across navigation and failures; response messages and input clearing remain navigation-bound.
>    - **End:** list and session reconciliation remain independent.
>    - **Rendering:** settings reads reconcile every field; Save’s response changes roots. Failed reconciliation now disables both relevant buttons; ended-session controls remain enforced by the renderer.
>
> 2. **Accounting is internally consistent:** `136 − 6 + 8 = 138`; `131 + 7 = 138`. Six re-anchors and two additions explain the inventory change. The seven survivor categories match P71, with paired experiments counted separately. The test file retains the previous 38 tests and adds two. The historical file-emptying incident, full mutation rerun and pair reruns remain author-reported; the checked-in code cannot independently establish that execution history.
>
> 3. **Task 20b Parts 2 and 3 can now be accepted.** Review of the broader scope against REQUIREMENTS and DESIGN 7.7/7.8 found no additional blocking issue in resource-ID authority, restricted fetching, session budgeting, untrusted-output handling, product procedures or the explicitly scoped router evaluation. P79-C1 is documentation-only.
>
> **Verification:** Reviewed HEAD `1d60123` and both requested diff ranges. Discovery **40**, panel **9**, and extension **6** tests passed. Nine additional in-memory controller/actual-renderer scenarios passed after correcting a missing DOM stub in the review harness. Both JavaScript syntax checks and whole-scope `git diff --check` passed. Rust, mutation and headed checks were not rerun. No files were modified, no network requests were made, and no prohibited directories were read.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P79-C1 | The corrected pending-read claim was still wrong | Agreed: a Reload sent just before a save can still draw while the save is in flight. The claim is replaced by the actual guarantee in `save()`'s comment, in `astra-p77.md`'s "Corrected in P78" note and in `astra-p78.md`'s response. That guarantee: the save's successful completion makes every earlier settings read out of date, the per-host guard prevents another save until the read-back is done, and a failed read-back marks the settings not current. | No code change; the 40 Discovery tests pass. | Resolved |

**Verification.** Only a comment and documents changed; `node --check`,
the Discovery tests (40) and `git diff --check` pass.
