# GPT-6 Astra design review R5 — closing round

- Review: GPT-6 Astra, independent design/plan review R5, 2026-10-22, a fresh
  round given the original brief, R1–R4 findings and the author's responses.
- Reviewed: head `ba29e769e82b127b877e634a73a057e5898376ea` against the R4
  head `8c510ae482beb3159e6945f962eb016c25ac79c1` (DESIGN and PLAN revision 5,
  mockup revision 4). The reviewer reported a clean checkout before and after
  and no reads under `~/.codex` or `~/.pi`.
- Verdict: **ready for owner design decisions / plan execution after owner
  choices.** Design approval only — not code, deployment, update or
  publication approval.
- New findings: 0 Critical, 0 Important, 0 Minor. No response revision was
  needed.

The text below is reproduced unchanged except that link targets were
rewritten from absolute local paths to repository-relative references with
the revision-5 line number.

---

> **Verdict: ready for owner design decisions / plan execution after owner
> choices.** This is design approval only—not code, deployment, update or
> publication approval.
>
> Reviewed head `ba29e769e82b127b877e634a73a057e5898376ea` against
> `8c510ae482beb3159e6945f962eb016c25ac79c1`.
>
> - **R4 F — resolved in design and plan.** DESIGN §4.2 (DESIGN.md:420,
>   rev 5) requires both no dispatch able to run or start and release of
>   **every** hold the item acquired. §5.2 releases only the named hold and
>   triggers eligibility checking. Task 22 specifies two quarantined holds, a
>   busy second hold, and restart between lifts. Task 11 adds non-reused
>   hold IDs and durable-generation coverage.
> - **R4 G — resolved.** Task 11 (PLAN.md:485, rev 5) includes Task 5; Task
>   23 declares its audited-task dependencies; the header accurately exempts
>   Tasks 0–1.
> - **R3 B and E — resolved at design level**, including M6 staging lifetime
>   and the remaining dependency corrections.
> - **R2-5 and R1-I5 — resolved at design level across M6**, retaining v1's
>   local-only artifact restriction. Actual transfer, byte enforcement and
>   cleanup correctness remain implementation validation.
>
> **New findings: 0 Critical, 0 Important, 0 Minor.** No additional design
> blocker identified. Implementation must enforce the complete cleanup
> predicate transactionally; recorded exits alone must not permit deletion
> while another step can still start. Crash recovery, removal retries,
> multi-hold recovery and stale-lift rejection remain tests to execute, not
> demonstrated behavior.
>
> The whole-design sanity pass found no remaining material contradiction
> requiring another design revision. Owner authorization remains separate
> from assistant proposals; exact snapshots, expiry and independent
> verification remain authoritative. GUI credential lifecycle, offline
> usefulness, unset scheduling and conditional M5 remain consistent. The
> unchanged mockup remains illustrative and omits the generation-bound lift
> form; its contract is specified in DESIGN §5.2 and Task 12.
>
> The R4 record (reviews/astra-design-r4.md) faithfully preserves the
> findings, qualifications and limits supplied in this brief. Its response
> matrix matches R5. I cannot certify byte-for-byte reproduction without an
> independent original R4 transcript.
>
> All five owner choices remain open: license, first-run authentication,
> key hint, Pi distribution and supervision. This review selects none.
> Dependent tasks require a choice or explicit deferral permitting a
> provisional default.
>
> Checks and limits:
>
> - Read the requested instructions, requirements, design, plan,
>   compatibility record, mockup source and R1–R4 records; inspected the
>   complete R5 diff.
> - Installed Pi source confirms the compaction early return; **source
>   inspection only**. E1 remains historical reported evidence; V1–V9
>   remain pending.
> - `git diff --check 8c510ae… ba29e76…` passed. Initial and final Git
>   status were clean; final branch was `main`, HEAD unchanged.
> - No repository or scratch files created or modified. No agents, Pi
>   executions, inference requests, real SSH, browser sessions, deployments,
>   upgrades, push or publication.
> - Read nothing under `~/.codex` or `~/.pi`; no credential, key, auth or
>   configuration files inspected.
> - Declined to judge hostile same-UID isolation, enterprise controls,
>   real-provider interoperability or real-updater behavior. Mockup layout,
>   contrast and keyboard behavior were not tested.

---

## State after R5

- Design and plan: ready for owner decisions. No application code exists.
- Owner choices open (DESIGN 13): license; first-run authentication; key
  hint; Pi distribution; assistant supervision (PLAN M5).
- Validation still to perform, none claimed: Pi gate Task 0b V1–V9; every
  planned contract test; actual probe registry entries; staging transfer,
  byte enforcement and cleanup; crash recovery and redaction behaviour.
- Publication blockers (DESIGN 12): license and notices, private provenance
  and account-routing text in REQUIREMENTS/AGENTS, personal author email in
  commit metadata, full-history and package audit.
