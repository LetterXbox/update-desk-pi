# GPT-6 Astra review P286: the answers to P285, changes required

- **Review:** GPT-6 Astra, round P286 (2026-11-16), in its own worktree,
  of `git show 6af250a` (P285-C2 to C4 and flag (b)) and `git show
  e0f1b97` (the production fix for P285-C1). Code read only; nothing
  was built or run.
- **Verdict:** **changes required.** C2 to C4 and the service half of
  C1 are answered, and the shared approval list is a sound binding. The
  same refusal meaning is still lost for an apt request's outside-set or
  deeper reboot dependencies and for a queued job's timeout action
  (P286-C1, Medium, production); DESIGN's action wording (C2, Low) and
  Docker precedence (C3, Low) claim too much.
- **Responses:** in Part 2; confirmed at P287.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to `e0f1b97`.

---

## Part 1 — Review text (P286)

> CHANGES REQUIRED
>
> 1. **P286-C1 — Medium: the approval-stop correction remains incomplete.**  
>    **Evidence:** `update-desk/crates/ud-root/src/units/show.rs:402` returns `unit_unsafe_dependency` for deeper forbidden targets and outside-set actions; the live-check dependency branch does likewise at line 584. `update-desk/crates/ud-root/src/units/show.rs:305` returns `unit_queued_job_unsafe` for a queued job’s non-`none` timeout action. Neither is recognized by `update-desk/crates/ud-assistant/src/update_driver.rs:591`.
>
>    **Failure scenario:** an apt request reaches an outside-set service with `FailureAction=reboot`, or a deeper reboot target; alternatively, a service request encounters another queued job with `JobTimeoutAction=reboot`. The wrapper refuses, but failed verification can still lead to further fix prompts instead of the approval stop. The wrapper continues to prevent the dangerous operation.
>
>    **Required change:** preserve the reboot/shutdown meaning through producer-to-consumer classification regardless of dependency depth, affected-set membership or queued-job origin. Cover those distinctions with real producer tests and driver approval-stop tests, while preserving ordinary fix handling for non-reboot refusals. **`unit_queued_job_unsafe`, with its current sole producer and meaning, belongs in the approval set.** This does not justify indiscriminately classifying hook-mode refusals as approval requirements.
>
>    This is the same defect class as P285-C1. Its original service-closure case is fixed, but the identified equivalent cases must be resolved before closing the approval inconsistency and accepting batch 2. Queueing them or asking the owner is unnecessary.
>
> 2. **P286-C2 — Low: the new action documentation overstates what the grammar establishes.**  
>    **Evidence:** `update-desk/docs/DESIGN.md:11501` groups the action suffixes ambiguously and says an unknown value cannot enter a current view. `update-desk/crates/ud-root/src/units/show.rs:196` retains action strings without an enum whitelist; completeness does not validate their values.
>
>    **Failure scenario:** a future systemd action reaches a complete, current view. The code correctly refuses it, but maintainers relying on DESIGN would consider that route unreachable. The suffix wording also suggests nonexistent `kexec-immediate` and `soft-reboot-immediate` variants.
>
>    **Required change:** describe unknown-value refusal as conservative handling, without claiming parser exclusion, and state the supported variants precisely in DESIGN and PLAN. The production classification itself is sound.
>
> 3. **P286-C3 — Low: flag (b)’s examples are correct, but the documented precedence is too broad.**  
>    **Evidence:** `update-desk/docs/DESIGN.md:11247` says support is judged only after report grammar. However, `update-desk/crates/ud-root/src/docker.rs:176` checks requested-service presence before validating the project name or constructing the report.
>
>    **Failure scenario:** effective configuration lacks both the requested service and a valid project name. It returns `compose_unsupported` before the later grammar check, contrary to the stated universal ordering.
>
>    **Required change:** scope the precedence description to the relevant processing stages and overlapping cases. Keep the correct missing-kept-tag and reserved-reference explanations; do not describe them as a global ordering across all validation.
>
> The other requested conclusions are favorable:
>
> - **C2, C3 and C4 are answered.** Both compose tests require exactly the quarantined account lock. The click-hold limitation is documented and queued alongside Task 31. PLAN now accurately describes inference, deferred coverage, consolidation and capability gates.
> - **The service portion of C1 is answered.** All fifteen listed non-`none` values warrant the conservative approval stop, including `exit`/`exit-force` and userspace reboot. Unknown values appropriately fail closed.
> - **The shared list is a sound contract binding.** The driver test uses a fake host response but exercises the real classifier and fix loop. Separate wrapper tests exercise the real producer and assert membership in that same list.
> - **The changed expectations do not newly bypass their intended routes.** Only the refusal label changed; the action check’s condition and position did not. Hook-mode refusal correctly remains `unit_unsafe_dependency`.
> - No private operational details were identified in the reviewed additions. Wrapper reinstallation is correctly documented; account-helper byte identity remains unverified.
>
> Read-only review completed. No builds, tests, mutations, edits or commits were performed; the working tree remains clean.

---

## Part 2 — Responses

- **C1:** answered in `11b9a99`. The apt check's outside-set and live
  dependency branches refuse a reboot or shutdown action as
  `unit_reboot_action`, and a reboot target or shutdown unit at any depth
  as `unit_reboot_dependency`; `unit_queued_job_unsafe` joins the shared
  approval list. `unit_unsafe_dependency` keeps only the hook-mode
  meaning and its ordinary fix handling. Producer and driver tests were
  added and shown to fail under mutation.
- **C2 and C3:** the exact action values and the scoped compose
  precedence are in DESIGN 14.4, PLAN and the protocol comments
  (`11b9a99`).
- **Confirmed at P287** (accepted, no findings).
