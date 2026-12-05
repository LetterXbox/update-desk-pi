# Issue resolver: P329-11 (not critical; deferred with Astra's confirmation)

- **Why escalated:** P329-11 was raised in P329. The fixes reviewed in P330
  (finding 6) and P331 (finding 4, "Escalate P329-11") both left it
  partial, which is the owner's two-attempt line (2026-11-21).
- **What was judged:** HEAD `8c924a4`, the code as reviewed in P331.
- **The bar:** as in `resolver-p325-2.md`.
- **Judges:** Claude Fable 5.2 (high) and Gemini 4 Carbon (high), each in
  its own checkout. Both were read-only and neither saw the other's answer.
- **Verdicts:** both **not critical**. Both confirm that P331 finding 4's
  two paths are reachable:
  - a baseline spanning more than 64 packages, interrupted between
    chunks;
  - `read_covered`'s all-or-error read after an incomplete package
    operation.

  Both end with the host quarantined. A later Restore proceeds only if an
  outside tool returns every covered package to exactly an expected
  settled state and the owner clicks Restore. Even then, every mutation
  meets the lock-held comparison of the signed vector. Both judges place
  this in the same class as P331 finding 3, which Astra let wait past VM
  acceptance.
- **Decision:** not critical, confirmed by GPT-6.2 Astra in P332, and
  deferred.

---

## Part 1 — Claude Fable 5.2

> VERDICT: not critical
>
> BAR CLAUSE: none
>
> FAILURE SCENARIO: Both of Astra's paths exist at HEAD (code read only, no tests run; paths relative to `update-desk/`). Neither ends in a restore from a package state that differs from the signed one.
> - **Path A (baseline):** an item covers more than 64 packages. Baseline chunk one returns version 3 where the ledger expects 2. Chunk two halts on Stop or uncertainty, so `.await?` leaves before `record_baseline` compares anything and no `different` step is written. The run ends quarantined (stopped after change, or uncertain).
> - **Path B (after an incomplete package operation):** `read_covered` calls the all-or-error `read_dpkg`. When chunk two fails, a chunk-one package at neither admissible version is dropped; the restore is refused as "could not be read" and the item stays held, but no terminal step is written.
> - **What follows:**
>   - If the difference persists, the next Restore is refused `host_changed` before any change, and that refusal is terminal.
>   - Only if the outside tool returns the package to exactly the expected version does Restore proceed, on the owner's click and from the signed state.
>
> REACHABLE AT HEAD: yes
> - Path A: `crates/ud-exec/src/run.rs:2696`, `:4903-4905`; the query reads only derived steps, `crates/ud-store/src/recovery.rs:486-497`.
> - Path B: `crates/ud-exec/src/run.rs:4880-4883`, `:4940`, `:4986-4993`.
> - Multi-chunk sets are real: chunks hold 64 names and a backup may cover 1024 (`crates/ud-root-proto/src/verb.rs:25`, `message.rs:52`).
>
> REASONING FOR ASTRA: This is the class Astra ruled on for P331 finding 3: evidence obtained, then dropped, the version returns, and Restore is not barred. Astra let that wait because the next mutation still faces a fresh locked comparison, and the same guards cover finding 4.
> - **Signed start state:** a hold Restore takes its start from the ledger (`run.rs:4981-4984`) or, in path B, from the exact selection it read (`:5013`), and signs it as the vector.
> - **Unit stop:** compared under dpkg's frontend lock before acting (`crates/ud-root/src/service.rs:355-365`).
> - **Non-empty `restore apt`:** `vector_holds_now` runs before `plan_restore` or `with_reload` (`crates/ud-root/src/step.rs:1788-1793`), so a persisting difference is refused before any reload; the empty form checks under the lock (`:1772-1780`).
> - **Path restore and unit start:** both carry the backup vector (`run.rs:4266`, `:4312`).
> - **Refusal code:** a mismatch is `host_changed` (`crates/ud-root/src/verify.rs:124`), which the store treats as terminal (`recovery.rs:425-430`).
> - **Row Restore:** refused, since no whole baseline was recorded (`run.rs:2778-2794`).
>
> Finding 4 does not widen findings 1 and 2. Those are a job outside the package vector and a reload inside the millisecond window between the check and planning; they are open in their own right and have their own fix. A returned version is DESIGN 15.2.8's disclosed "identical compared state". The raw chunk-one result stays in the ledger, so evidence is preserved and only the derived decision ignores it.
>
> RESIDUAL RISK: A Restore can run after an outside excursion the desk once read, if all of these hold:
> - the item covers more than 64 packages;
> - an outside change lands in the seconds before the baseline read, or during a partial state;
> - a Stop, uncertainty or read failure hits exactly between chunks;
> - the package is later downgraded or reinstalled to the exact expected version;
> - the owner clicks Restore.
>
> The restore then starts from the signed package state. Anything the excursion changed outside the vector is not detected, as with any unobserved round trip. On visibility: the item is quarantined and the raw read is in the ledger, but the page does not say an excursion was seen.
>
> CAN IT WAIT PAST THE NEXT GATE: yes. Record the deferral explicitly, as Astra required for finding 3. The later fix is to compare each chunk before issuing the next, or to rebuild differences from committed read results at recovery, for both the baseline and `read_covered`.

## Part 2 — Gemini 4 Carbon

> VERDICT: not critical
>
> BAR CLAUSE: none
>
> FAILURE SCENARIO: P329-11 and P330-6's false-`UPDATED` paths are closed (`update-desk/crates/ud-exec/src/run.rs:2696-2728,5426-5438`), but both P331-4 paths that drop permanent `different` evidence across a multi-chunk `deb-installed` read (>64 covered packages, `MAX_LIST = 64` at `update-desk/crates/ud-root-proto/src/verb.rs:25`) remain:
> 1. **Interrupted post-update baseline:** After update `1 -> 2` verifies, an outside updater installs version `3` of covered package `P` in chunk 1. `read_dpkg_partial` stores chunk 1's `CommandResult` in `run_commands` (`update-desk/crates/ud-exec/src/run.rs:4903-4921`), then chunk 2 hits owner `Stop` or `Uncertain` (`run.rs:1936-1937,4905`). `.await?` exits `record_baseline` (`run.rs:2696`) before comparing `read` or writing the `baseline` `different` step (`run.rs:2697-2726`). The run never marks the backup kept or ends `UPDATED`; it quarantines as `stopped_after_change` or `uncertain` (`run.rs:5341,6031-6037,6194-6206`), and row Restore is unavailable (`update-desk/crates/ud-store/src/recovery.rs:561,575`). However, `terminal_evidence_in` finds no `different` step (`recovery.rs:486-498`), so hold `Restore` stays offered (`recovery.rs:139`). If `P` later reverts externally from `3` back to `2`, an owner-clicked hold `Restore` runs `2 -> 1` instead of offering `Accept` only.
> 2. **Partial-restore fresh read:** After an incomplete package operation (`Expectation::Partial`, `run.rs:4857-4864`), `restore_start` calls `read_covered` -> `read_dpkg` (`run.rs:4880-4883,4940,4986`). Chunk 1 reads `P` at inadmissible version `3`, and chunk 2 fails (even with an ordinary error via `(_, Some(why)) => Err(why)` at `run.rs:4882`, or `Stop`/`Uncertain`, or an earlier-sorted package is unsettled at `run.rs:4958`). `restore()` aborts before any mutation and quarantines (`run.rs:4181-4185,5268-5275,5472-5479`), without writing `restore-read` `different` (`run.rs:5006-5009`). If `P` later returns to `before` or `after`, a subsequent owner hold `Restore` can proceed.
>
> REACHABLE AT HEAD: yes, both P331-4 residual paths are reachable at `update-desk/crates/ud-exec/src/run.rs:2696,4880-4883,4905,4940-4962,4986-5012` and `update-desk/crates/ud-store/src/recovery.rs:486-498` (while P329-11/P330-6's `UPDATED` paths are closed).
>
> REASONING FOR ASTRA: Neither path can report false `UPDATED`, run an automatic mutation over drift, damage the backup, or overwrite a live outside package change. Both abort before any post-read mutation and quarantine the host hold. On any later owner-initiated hold `Restore`, every mutating apt-workflow verb (`service`, `restore apt`, `restore path`) must be signed with the full covered vector (`update-desk/crates/ud-adapters/src/root.rs:1896-1951`), which `ud-root` validates as settled with consistent trigger lists under `dpkg`'s frontend lock before acting (`update-desk/crates/ud-root/src/service.rs:355-365`; `update-desk/crates/ud-root/src/step.rs:1775-1780,1788,1932-1945`; `update-desk/crates/ud-root/src/verify.rs:653-654`), and `Expectation::Partial` additionally repeats a full `read_covered` first (`update-desk/crates/ud-exec/src/run.rs:4986-5013`). While `P` stays at `3` (or unsettled), the next `Restore` refuses before mutating. Hold `Restore` can proceed only if an outside actor reverted every covered package back to an expected settled state and the owner explicitly clicked `Restore` (`recovery.rs:49-50,84`). That matches `update-desk/docs/DESIGN.md:18061-18070`'s accepted identical-state round-trip boundary and sits in the exact same safety class as P331 finding 3 (lost `host_changed` in `close_requests`), which P331 (`update-desk/docs/reviews/astra-p331.md:77`) already ruled may wait past the VM gate because the next mutation still faces a fresh locked comparison.
>
> RESIDUAL RISK: On an item covering >64 packages, a `Stop`/`Uncertain` mid-baseline or any second-chunk failure/halt (or earlier unsettled package) during `restore-read` leaves chunk 1's observed drift in `run_commands` (`deb-installed` output) without projecting `different` into `run_steps`. The run still stops safely and quarantines visibly; only an external version round-trip back to an expected settled state followed by the owner's explicit hold `Restore` click can bypass the permanent `Accept`-only bar.
>
> CAN IT WAIT PAST THE NEXT GATE: yes

## Part 3 — Astra's confirmation (P332)

- **Outcome:** deferred past VM acceptance, recorded in PLAN's Batch 3
  limits. This does not clear P331 findings 1 and 2, which must close
  before A1–A21 is declared passed.

> **(a) Yes.** P329-11 (P331 finding 4) is non-critical in isolation. Both paths are reachable and leave the host quarantined. If the mismatch persists, it bars Restore. If every covered package returns to an admissible settled state, the owner can click Restore and the package, path, and service operations check the signed vector under lock. Finding 4 alone supplies no path to a wrong-state restore or an unauthorized action. `crates/ud-exec/src/run.rs:4995`, `crates/ud-root/src/verify.rs:654`, `crates/ud-root/src/step.rs:1940`, `crates/ud-root/src/service.rs:357`
>
> **(b) Yes.** Finding 4 may remain open past A1–A21 on the same basis as finding 3. I set no additional closure deadline for finding 4. Findings 1 and 2 must still close before A1–A21 can be declared passed. `docs/reviews/astra-p331.md:77`
>
> **(c) Record the deferral explicitly.** An interrupted baseline or a failed later chunk during partial-restore selection can leave an observed mismatch in the raw command result without recording the `different` step that permanently bars Restore. After an external version round trip, the owner can therefore be offered Restore where only Accept should be available. This deferral does not clear the propagated-job or pre-comparison reload paths. `crates/ud-exec/src/run.rs:2696`, `:4905`, `:4882`, `:4986`, `crates/ud-store/src/recovery.rs:486`
