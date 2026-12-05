# GPT-6 Astra review P295: Task 28b Part 2's plan, accepted with changes

- **Review:** GPT-6 Astra, round P295 (2026-11-16), in its own worktree,
  of `git show 460fb17` (the author's answer to P294, on top of
  `4c69254`). Docs and code read only; nothing was built or run.
- **Verdict:** **accepted with changes.** P294-C1 to C3 are closed at
  plan level. Batch 1 may start once two Medium corrections are recorded:
  - **C1:** the completion marker can be visible before it is durable.
    That is acceptable, because the key and record are already durable,
    but the crash outcomes must say so and be tested.
  - **C2:** S2 must not require the marker, which only S3 checks.

  `Match User` stays conditional on VM-0 before Batch 2.
- **Responses:** in Part 2.

Part 1 reproduces the review text, except that links into the author's
worktree are written as repository paths. Line numbers refer to
`460fb17`.

---

## Part 1 — Review text (P295)

> **P295 verdict: ACCEPTED WITH CHANGES.** Batch 1 may start once the two plan corrections below are recorded. No redesign or additional VM evidence is required before that disabled-data-model batch.
>
> Reviewed `460fb17` against its parent and P294. All line references refer to `460fb17`. No edits, builds, tests, commits, pushes or real-host actions.
>
> 1. **P295-C1 — Medium: marker publication contradicts the promised crash and failure outcomes.**
>
>    References: PLAN.md:10980 (`update-desk/docs/PLAN.md:10980`), PLAN.md:11063 (`update-desk/docs/PLAN.md:11063`), PLAN.md:11101 (`update-desk/docs/PLAN.md:11101`).
>
>    **Failure route:** the key and complete record finish their syncs; the installer syncs and renames the marker, then dies before its directory sync. The lock releases and S3 sees a matching marker. It can pass, contrary to the assertion that every death before step 4 leaves no marker and refuses. A failed marker-directory sync similarly cannot satisfy “write no marker”: publication already happened.
>
>    **This does not recreate P294’s durability vulnerability.** The key and record were durable before marker publication. The marker itself can be visible without being durable; losing it causes conservative refusal.
>
>    **Required correction:** make that the explicit invariant. Permit admission after installer death following marker publication, subject to all other S3 checks. Distinguish failure of the key/record syncs from failure of the marker’s final directory sync. Add immediate-S3 cases after marker rename, on its directory-sync failure, and after marker sync but before explicit unlock. Align the blanket interruption/failure assertions with those outcomes. Another durability marker is unnecessary.
>
> 2. **P295-C2 — Medium: S2’s exhaustive exception list omits the new marker condition.**
>
>    References: PLAN.md:10939 (`update-desk/docs/PLAN.md:10939`), PLAN.md:10956 (`update-desk/docs/PLAN.md:10956`), PLAN.md:10995 (`update-desk/docs/PLAN.md:10995`).
>
>    **Failure route:** step 2 removes the marker. S2 then runs the full check with “two declared differences” and “Nothing else is excused.” If the new matching-marker requirement is inherited, S2 always refuses; the installer cannot reach marker publication.
>
>    **Required correction:** explicitly make completion-marker validation exclusive to S3. S2 validates the in-progress nonce and prospective state without requiring a completion marker. Include a positive S2 case with the marker absent, while S3 refuses that same state.
>
> **Disposition of P294:**
>
> - **C1 is closed at plan level.** PLAN.md:10300 (`update-desk/docs/PLAN.md:10300`) makes logind conditional on the captured form. A positively identified pre-authentication connection has neither an authenticated account nor a logind session; retirement follows its recognized pre-authentication state and old generation. Absence of logind alone must never establish that state. Unknown forms remain unresolved and unsignalled. Actual recognition remains a VM-0/E3 obligation.
> - **C2’s original unsafe admission window is closed by the proposed ordering**, subject to the consistency corrections above.
> - **C3 is closed at plan level.** The zero-process checkpoint precedes restart, and subsequent validation permits only the checked new manager process set.
>
> Before Batch 1, record these corrections and update the disposition. Keep Batch 1 non-deployable and unable to accept a passed result. `Match User` remains conditional on VM-0 before Batch 2.
>
> **Privacy:** no new private operational material found in this commit’s additions. Previously recorded release/history sanitization obligations remain; this was not a full history audit.

---

## Part 2 — Responses

Both corrections are recorded in `8e6eb5c` (PLAN Task 28b, *Answer to
review P295*). The plan is marked accepted at P295 (2026-11-16) with
these corrections, and was merged into `main`. Batch 1 starts
non-deployable and accepts no passed result, and `Match User` waits on
VM-0 before Batch 2.
