# GPT-6 Astra review P285: Task 28c Part D batch 2, changes required

- **Review:** GPT-6 Astra, round P285 (2026-11-16), in its own worktree,
  of `git show 760aa3c` (Part D batch 2: the audit's gap tests, stronger
  assertions, the declined table merges). Code read only; nothing was
  built or run.
- **Verdict:** **changes required.** The seven new tests reach the real
  paths and the unreachable-reason arguments hold. A reboot action on
  the requested unit is refused with a code Pi's approval stop does not
  recognise (P285-C1, Medium, production); one compose assertion passes
  on an empty list (C2, Low); the hold check fails on a click hold (C3,
  Low, queued with Task 31); PLAN's scope statements need correcting
  (C4, Low).
- **Responses:** in Part 2; confirmed at P287.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to `760aa3c`.

---

## Part 1 — Review text (P285)

> CHANGES REQUIRED
>
> 1. **P285-C1 — Medium: flag (a) is a production behavior defect, not just a documentation mismatch.**  
>    Evidence: the new expectation at `update-desk/crates/ud-root/tests/root_ns.rs:13651`, `update-desk/crates/ud-root/src/service.rs:84`, and `update-desk/crates/ud-assistant/src/update_driver.rs:96`.  
>    **Failure scenario:** Pi requests a service action whose unit has a reboot action. The wrapper returns `unit_unsafe_dependency`; Pi’s approval-refusal classifier does not recognize it. If verification fails, further fix prompts remain possible instead of the documented approval stop. The wrapper still prevents the reboot.  
>    **Required change:** align the service refusal’s meaning with the driver’s approval handling, and cover that producer-to-consumer behavior. Fix now in a separately reviewed production change; the new assertion must not establish the observed mismatch as the intended contract.
>
> 2. **P285-C2 — Low: the compose quarantine assertion passes vacuously.**  
>    Evidence: `update-desk/crates/ud-exec/tests/run_compose.rs:390`.  
>    **Failure scenario:** restore fails correctly, but finalization releases every hold. `holds(&fx).iter().all(...)` still passes on the empty list; `host_unknown` does not prove a durable quarantine exists.  
>    **Required change:** assert the expected held resources and their quarantined state. Fix in this test batch.
>
> 3. **P285-C3 — Low: flag (c) is an endpoint defect.**  
>    Evidence: `update-desk/crates/ud-exec/src/resources.rs:46` and `update-desk/crates/ud-web/src/routes/batches.rs:253`.  
>    **Failure scenario:** an authenticated client submits a click hold to `/api/holds/{hold}/check`; the legacy snapshot lookup becomes an internal error. It fails before probing or recording an advisory, and leaves the hold unchanged.  
>    **Required change:** give click holds an intentional, tested endpoint outcome. Queue in Part C alongside Task 31 and document the current limitation; no immediate production fix is needed for this batch.
>
> 4. **P285-C4 — Low: PLAN’s scope statements need correction.**  
>    Evidence: `update-desk/docs/PLAN.md:10937`, `update-desk/docs/PLAN.md:11082`, and `update-desk/docs/PLAN.md:11085`.  
>    **Failure scenario:** later maintainers read an inferred audit mapping as definitive, assume table consolidation necessarily loses assertions, or overlook the new tests’ platform requirements.  
>    **Required change:** describe reconciliation as a known deferred coverage gap—the audit does not identify its two routes precisely enough to prove exclusion. Explain that consolidation offers insufficient benefit, rather than necessarily dropping checks. State that new tests inherit existing capability gates, rather than claiming no new capability-dependent tests.
>
> The remaining review conclusions are favorable:
>
> - All seven new tests reach the relevant production paths and assert specific failures. Apart from C2, I found no vacuous substitute for their principal behavior. The dependency-fixture correction is sound.
> - The six `item_setup` exclusions hold for valid snapshots within one build. Parser/canonicalization changes across builds remain the documented exception. The “no backup” argument is sound.
> - Deferring reconciliation coverage is acceptable for this bounded batch, with the qualification in C4.
> - The fourth-code mapping is reasonable. I independently reproduced exactly three absent codes at `0aec21e`; no current refusal code is absent by name from wrapper tests. That search supports the mapping, not exhaustive behavioral coverage.
> - Other strengthened assertions are appropriate. **Flag (b)** needs no production fix: missing-tag `docker_failed` matches the failed Docker operation; reserved-alias `docker_output_unparsed` follows report grammar validation. The latter exposes overlapping documentation descriptions, worth clarifying as error precedence.
> - No blanket sweep of all roughly 560 remaining predicates is required. Retaining route-specific tests and declining further table merges is justified.
> - All four source-file edits are inside test modules. Production code is unchanged; no release-byte change is indicated by this diff.
> - No private operational details were found in the additions.
>
> Read-only review completed. I did not build, run tests, reproduce mutations, edit, or commit anything; the working tree remains clean.

---

## Part 2 — Responses

- **C1:** answered in `e0f1b97` (a non-`none` action refused as
  `unit_reboot_action`; one approval list shared with the wrapper), and
  completed for the apt and queued-job cases in `11b9a99` (review P286-C1).
- **C2 and C4, and flag (b):** answered in `6af250a`.
- **C3:** queued with Task 31 (the click-hold check), as the review allows.
- **Confirmed at P287** (accepted, no findings).
