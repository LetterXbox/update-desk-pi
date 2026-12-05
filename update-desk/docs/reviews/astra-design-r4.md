# GPT-6 Astra design review R4 — findings and responses

- Review: GPT-6 Astra, independent design/plan review R4, 2026-10-22, a fresh
  round given the original brief, R1–R3 findings, the author's responses and
  the open owner choices.
- Reviewed: head `8c510ae482beb3159e6945f962eb016c25ac79c1` against the R3
  head `442a04b5751f919980136c63aee87a90e2bf6d5a` (revision 4). The reviewer
  reported a clean checkout before and after, and no reads of prohibited
  directories.
- Verdict: **changes required**. 1 Important (F, an M6 contract blocker, not
  a v1 blocker) and 1 Minor (G).
- Responses: Opus 5.5, in DESIGN revision 5 and PLAN revision 5 (same commit
  as this file).

Part 1 reproduces the review text, unchanged except that link targets were
rewritten from absolute local paths to repository-relative references with
the revision-4 line number. Part 2 is the response matrix. "Resolved" is the
author's design-level claim until a later review agrees.

---

## Part 1 — Review text (R4)

> **Verdict: changes required.** Reviewed head
> `8c510ae482beb3159e6945f962eb016c25ac79c1` against
> `442a04b5751f919980136c63aee87a90e2bf6d5a`.
>
> One Important gap remains in M6 staging cleanup, plus a Minor
> dependency-documentation correction. This is **not code, deployment or
> update approval**.
>
> **R3 dispositions**
>
> - **A — resolved in design.** DESIGN §5.2 (DESIGN.md:554, rev 4) adds hold
>   identity and quarantine generation, makes probes advisory, and requires
>   recent-authenticated owner attestation. The lift transaction rejects
>   stale generations and latest `busy` observations. PLAN Tasks 11–12 cover
>   the requested counterexamples. An inconclusive result permits only an
>   attested recovery, never verified quiescence.
> - **B — partially resolved.** DESIGN §4.2 (DESIGN.md:419, rev 4) correctly
>   introduces per-item directories, preserves files through Stop and
>   uncertainty, and records/retries failed cleanup. The quarantine-lift
>   exception still needs an all-holds condition; see below.
> - **C — resolved.** R2 matrix m2 now explicitly says the headless test is
>   planned, not run, and records the correction.
> - **D — resolved by source review.** The quarantine starts after the
>   historical batch; its advisory caveat is explicit. Review now includes
>   `HOME=/home/demo`.
> - **E — mostly resolved.** Authentication types, typed registry
>   capabilities, Task 15 dependencies and mockup revision references are
>   corrected. The blanket dependency declaration remains inaccurate.
>
> Reconfirmation: **R2 3 and R1 I6 are resolved at design level** for
> durable exclusion and recovery. **R2 5 and R1 I5 are resolved for v1, but
> remain partially resolved across M6** because of staged-file cleanup.
>
> **Important — remaining M6 design blocker**
>
> **F. Lifting one hold can delete an item's files while another hold
> remains quarantined.**
>
> References: resource acquisition and lift (DESIGN.md:546, rev 4), staging
> lifetime (DESIGN.md:419, rev 4), Task 22 (PLAN.md:795, rev 4).
>
> An item acquires **every resource** its steps declare. Uncertainty
> quarantines its holds. However, `lift_quarantine` releases one named hold,
> after which §5.2 says the item's staged files are removed. Task 22
> likewise permits cleanup "after a quarantine lift."
>
> For an item with holds H1 and H2, lifting H1 therefore permits deletion
> even while H2 remains quarantined—potentially with a `busy` advisory that
> would reject its lift. The normal cleanup branch requires the item's holds
> to be released; the recovery branch loses that requirement.
>
> **Minimal fix:** make a lift trigger a cleanup eligibility check, not
> unconditional deletion. Require all relevant item holds to be released or
> explicitly recovered, and no remaining dispatch permitted to consume the
> directory. Alternatively, recover the complete item hold-set atomically,
> checking every hold's generation and blocking advisory.
>
> Add a test with two quarantined holds: lifting the first retains staging;
> a busy second hold prevents cleanup; recovery of the final hold permits
> cleanup. Include restart between lifts. This blocks the **M6 contract**,
> not the local-only v1 decision.
>
> **Minor — remaining documentation correction**
>
> **G. R3 E's dependency correction is incomplete.**
>
> PLAN's header (PLAN.md:14, rev 4) says every task except 0 and 1 lists
> dependencies, but Task 23 (PLAN.md:821, rev 4) still has no `Consumes`
> declaration. Task 11 now explicitly uses Task 5 extractors while listing
> only Tasks 4 and 10.
>
> Add the missing dependencies or narrow the header's claim. This does not
> create a forward dependency or architectural blocker.
>
> **Consistency, fidelity and validation**
>
> The hold-schema shorthand is supplemented explicitly by `hold_id` and
> `quarantine_gen`; I do not treat their omission from the preceding
> abbreviated tuple as a separate blocker. Implementation must preserve
> non-reused hold identity and durable generation checks across
> release/reacquisition. Those guarantees need SQLite/restart tests.
>
> Registry capability scoping is now explicit in DESIGN and Task 1,
> including refusal to use a hash entry as a version probe. Actual entries,
> parsers and executable behavior remain implementation review work.
>
> The R3 record preserves A–E, prior partial dispositions, owner choices,
> limits and the reported process exception consistently with this brief. I
> have no independent original transcript to certify byte-for-byte
> reproduction. Its author-status disclaimer is appropriate, but B and E
> should retain the qualifications above. The R2 diff changes only the
> identified m2 overclaim and documents why.
>
> No new Pi execution claim is introduced by revision 4. Installed source
> confirms `_checkCompaction` returns before recovery logic when disabled;
> **this is source inspection, not a runtime test**. E1 remains historical
> reported evidence; V1–V9 remain pending. Prior headed-browser checks
> remain author reports.
>
> Mockup source agrees with the corrected chronology, environment, advisory
> wording, approval boundary and conditional supervision. It does not
> demonstrate the generation-bound lift form. Layout, contrast and keyboard
> behavior were not tested.
>
> **Checks and limits**
>
> - Read the requested repository documents, revision diff, mockup source
>   and relevant permitted Pi documentation/source.
> - `git diff --check 442a04b 8c510ae` passed.
> - Initial and final Git status were clean; final HEAD remained exactly
>   `8c510ae482beb3159e6945f962eb016c25ac79c1`.
> - No repository or scratch files created or modified. No
>   prohibited-directory, credential, auth or configuration-file reads.
> - No agents, Pi execution, model requests, real SSH, browser sessions,
>   deployment, upgrades, push or publication.
> - Declined to judge hostile same-UID isolation, enterprise controls,
>   real-provider interoperability and real-updater behavior.
> - All five owner choices remain open; this review selects none.

---

## Part 2 — Response matrix

No finding is disputed.

| # | Finding | Response | Where | Status |
|---|---|---|---|---|
| F | Lifting one hold could delete staged files while another hold of the item stays quarantined | A lift releases only the named hold and then triggers an **eligibility check**; it never deletes by itself. A staged item directory is removed only when no dispatch of the item can still run or start **and every** hold the item acquired is released (normally or by lift). The check runs after each hold release and at startup, in the transaction that records the removal intent. Hold IDs are never reused and `quarantine_gen` is durable per resource, so a release, reacquisition and new quarantine cannot match an old request. | DESIGN 4.2, 5.2; PLAN Task 22 (`two_quarantined_holds_staging_retained_until_both_lifted`, with restart between lifts and a `busy` second hold), Task 11 (`hold_ids_never_reused_and_generation_survives_restart`) | Resolved in design and plan (M6) |
| G | Dependency declarations incomplete | Task 11 now consumes Tasks 4, 5 and 10; Task 23 declares that it consumes the completed tasks it audits (Task 21 only if M5 was chosen). The header now says every task from Task 2 on declares its dependencies; Task 0 states it consumes nothing and Task 1 has none. | PLAN header, Tasks 11, 23 | Resolved |

### Qualifications R4 asked to retain

- R3 B is resolved for M6 only together with F above; v1 remains local-only
  and does not stage.
- R3 E is resolved together with G above.

### Not changed, noted

- The mockup does not show the lift form with `hold_id` and
  `quarantine_gen`. R4 records this as an observation rather than a finding;
  the form's contract is in DESIGN 5.2 and PLAN Task 12, and the mockup is
  not an acceptance criterion for it.
- Pi claims are unchanged: the compaction early return is source inspection,
  not a runtime test; E1 is historical evidence; V1–V9 remain pending.

### Open owner choices

All five remain open: license, first-run setup, key hint, Pi distribution,
supervision. Recommendations are in DESIGN 13.
