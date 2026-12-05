# GPT-6.2 Astra review P332: confirm-only, P329-11 (confirmed not critical)

- **Review:** GPT-6.2 Astra, round P332 (2026-11-21), in its own
  checkout, read-only. It asked whether the issue resolver's "not
  critical" on P329-11 (P331 finding 4) holds. No new code was reviewed.
- **Verdict:**
  - **Confirmed** not critical in isolation.
  - It may stay open past A1–A21, with no further deadline set.
  - The deferral must be recorded explicitly.
  - It does not clear P331 findings 1 and 2.
- **Records:** `resolver-p329-11.md` (the judges and the outcome); PLAN's
  Batch 3 limits (the deferral).

---

## Part 1 — Review text (P332)

> **(a) Yes.** P329-11 (P331 finding 4) is non-critical in isolation. Both paths are reachable and leave the host quarantined. If the mismatch persists, it bars Restore. If every covered package returns to an admissible settled state, the owner can click Restore and the package, path, and service operations check the signed vector under lock. Finding 4 alone supplies no path to a wrong-state restore or an unauthorized action. `crates/ud-exec/src/run.rs:4995`, `crates/ud-root/src/verify.rs:654`, `crates/ud-root/src/step.rs:1940`, `crates/ud-root/src/service.rs:357`
>
> **(b) Yes.** Finding 4 may remain open past A1–A21 on the same basis as finding 3. I set no additional closure deadline for finding 4. Findings 1 and 2 must still close before A1–A21 can be declared passed. `docs/reviews/astra-p331.md:77`
>
> **(c) Record the deferral explicitly.** An interrupted baseline or a failed later chunk during partial-restore selection can leave an observed mismatch in the raw command result without recording the `different` step that permanently bars Restore. After an external version round trip, the owner can therefore be offered Restore where only Accept should be available. This deferral does not clear the propagated-job or pre-comparison reload paths. `crates/ud-exec/src/run.rs:2696`, `:4905`, `:4882`, `:4986`, `crates/ud-store/src/recovery.rs:486`
