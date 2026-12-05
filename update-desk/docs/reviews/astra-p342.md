# GPT-6.2 Astra review P342: DESIGN 2.1's revision (item 11 to revise; one present finding)

- **Review:** GPT-6.2 Astra, round P342 (2026-11-22), in its own checkout,
  of HEAD `04d1077`: the designer's revision of DESIGN 2.1 for P341.
  Written by Opus 5.5 through a helper session. Code read only.
- **Verdict:** revise item 11. P341's amendments to items 1 to 10 and the
  browser-session wording are resolved; the gates of items 1 to 10 are
  confirmed.
  - **Finding 1 (medium, present):** discovery permission can follow a host
    id to a different machine after a transport change. A code fix,
    assigned before the VM gate (Batch 6, with P341 findings 1 and 2).
  - **Finding 2 (low):** two item 11 descriptions need qualifying
    (retirement's screening; Re-check's one-check-at-a-time rule), at the
    after-VM gate.
  - **Open:** Batch 6's PLAN entry must carry command approval's full
    criteria, including atomic storage and resumed work.

---

## Part 1 — Review text (P342)

> **Revise item 11 before accepting §2.1 for the intermediate build. The P341 amendments to items 1–10 and browser sessions are resolved, but local discovery roots have a present website gap.**
>
> Reviewed HEAD `04d1077aa85b983f71f9737a7108539b56d87973` by source inspection only. References are relative to `update-desk/`. `routes/` means `crates/ud-web/src/routes/`.
>
> | Item | Status | Reason, with file:line |
> |---|---|---|
> | Core and click examples | Resolved | The design includes `ud-assistant` where it enforces a decision and identifies the unfinished-run exception to system-click revalidation. `docs/DESIGN.md:158`, `crates/ud-store/src/clicks.rs:870,1069`, `crates/ud-assistant/src/launch.rs:261` |
> | 1 and 6. Account Restore and local opt-in | Batch 5 correct | Both owner Restore paths check eligibility in the route. The local opt-in refusal governs saving the setting. Core admission already handles local identity. `routes/batches.rs:392,527`, `routes/install.rs:618`, `crates/ud-core/src/admission.rs:766` |
> | 3 and 7. System click and scope save | Batch 6 correct | P341 findings 1 and 2 remain open. The prescribed transaction checks cover an outstanding system click awaiting its first run and a record deleted before scope commit. `docs/DESIGN.md:220,239`, `crates/ud-store/src/clicks.rs:1069`, `crates/ud-store/src/scope.rs:126` |
> | 2, 4, 5 and 8. Attestation, enrolment, key reuse and discovery start | After VM correct | The revision captures the affirmative answer, host-bound single-use token, generation checks, key-reuse restrictions and independent discovery-tool checks. `routes/batches.rs:279`, `routes/monitoring.rs:713,826,866`, `routes/settings.rs:366`, `routes/discovery.rs:187`, `crates/ud-assistant/src/tools.rs:1420` |
> | 9 and 10. Unpinned steps and URLs | Resolved | Keep both unpinned-step refusals through executor retirement. Both URL callers already canonicalise. A future writer must do so before passing the string to the store. `routes/review.rs:187`, `crates/ud-exec/src/supervised.rs:422`, `routes/discovery.rs:307`, `crates/ud-assistant/src/tools.rs:1344`, `crates/ud-store/src/discovery.rs:431` |
> | 11. Editor, acknowledgements and catalog screening | Trust gates confirmed. Qualify screening claim | The editor checks fields and installed custom probes. All three trust handlers require recent authentication and acknowledgement. Retirement is an exception to “every catalog writer” running the catalog screen. `routes/monitoring.rs:285,1473,1764,1804,1979,2174` |
> | 11. Local roots and manual Re-check | Amend | Root approval can survive a transport change. Re-check also rejects a concurrent check before spawning work. Published observation lookup checks current scope. `routes/discovery.rs:93`, `routes/inventory.rs:167,175,187`, `crates/ud-store/src/observations.rs:386` |
> | Browser sessions and native access | Resolved | The revised issuance and optional Fetch Metadata wording matches the guards. Native sign-in and transport remain owner decisions. `crates/ud-web/src/auth.rs:217,244,453,481`, `crates/ud-web/src/csrf.rs:35,94`, `docs/DESIGN.md:269` |
> | Batch 6 command approval | Design specified. PLAN follow-up open | DESIGN specifies approval identity, lapse and per-use validation. PLAN still describes binding to argv. Carry the full criteria, including atomic storage and resumed work, into Batch 6. `docs/DESIGN.md:17935,17944`, `docs/PLAN.md:15405`, `docs/reviews/astra-p341.md:60` |
>
> ### Findings
>
> 1. **Medium — Discovery permission can follow a host ID to a different machine.** When an owner changes an enabled SSH host to local transport, its saved discovery settings can still supply roots approved for the SSH destination. Host cleanup clears identity and keys, while discovery looks up enablement and roots by host ID. Local file access independently refuses symlinks, but an ordinary directory at the same path on the desk can become eligible without local approval. Invalidate discovery permission on destination change and require a fresh root save against the current host identity. Assign this correction before the VM gate. `routes/monitoring.rs:537,551`, `crates/ud-store/src/auth.rs:519`, `crates/ud-store/src/discovery.rs:156`, `crates/ud-assistant/src/tools.rs:1425,1467`, `crates/ud-adapters/src/explore.rs:211`
> 2. **Low — Two item 11 descriptions need qualification.** Retirement removes catalog text and screens its reason separately. A manual Re-check also refuses when another check is running, even when scope and host-lock checks pass. Describe screening for writers that introduce catalog text and include the one-check-at-a-time rule in the shared Re-check operation. Both clarifications fit the existing after-VM gate. `docs/DESIGN.md:261,265`, `routes/monitoring.rs:1764`, `routes/inventory.rs:187`

---

## Part 2 — Responses

- **The designer's revision (Opus 5.5, `1099cf5`):**
  - item 11 is qualified (screening for writers that introduce catalog
    text; Re-check's one-check-at-a-time rule in the shared operation);
  - finding 1 is item 12, a present defect for Batch 6;
  - item 13 is new, found by reading: the enrolment record survives a
    destination change, so a row can be offered whose dispatch targets
    the old destination. It is a present defect for Batch 6, to be
    confirmed by a test;
  - command approval's acceptance criteria are stated in 2.1, with a
    pointer from 15.2.3.
- **PLAN:** Batch 6 carries items 3, 7, 12 and 13 and command approval's
  criteria. The next Astra round checks this revision.
