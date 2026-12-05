# GPT-6 Astra review P304: the answers to P301 and P302 (Part 2 Batch 1), changes required

- **Review:** GPT-6 Astra, round P304 (2026-11-16), in its own worktree,
  of `git show 74595ac`. That commit answers P301 and reworks 1b to
  P302's shape (c), and was written by Opus 5.5 through a helper
  session. Code read only, plus an in-memory SQLite check of the
  migrations.
- **Verdict:** **changes required** for both parts; Batch 2 may not start
  yet. P301-C3 is answered. P301-C1 is answered under P302's contract.
  Five findings remain:
  - **C1 (Medium, latent; 1a):** with the gate open, a Part 1 failure
    still loses the result and account evidence (P301-C2 incomplete).
  - **C2 (Medium; 1b):** an observation and its classification are
    committed separately.
  - **C3 (Medium; 1b):** a policy change during a reading can erase or
    rewrite its classification.
  - **C4 (Medium; 1b):** checker readings are never classified.
  - **C5 (Low; 1b):** desk-side HTTP readings are classified as transport
    readings.
  - Identity-report wiring, route integration and display-only work may
    stay in Batch 4; durable provenance of readings already produced may
    not.
- **Responses:** in Part 2.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to
`74595ac`.

---

## Part 1 — Review text (P304)

> **1a — CHANGES REQUIRED.** P301-C3 is answered; P301-C2 remains incomplete for activation. Batch 2’s prerequisite is therefore not yet met.
>
> **1b — CHANGES REQUIRED.** P301-C1 is answered under P302’s revised contract: wrapperless reports remain unverified, transport-login equality is permitted, and reports cannot obtain checked admission. The durable evidence classification does not yet satisfy P302.
>
> 1. **P304-C1 — Medium, latent; 1a: Part 1 failure still loses evidence when the gate opens.**
>    `update-desk/crates/ud-adapters/src/capability.rs:570`, `:946`; `update-desk/crates/ud-core/src/enrolment.rs:641`.
>
>    **Failure scenario:** root supplies a valid separation check, but Part 1’s Pi login check fails. The existing probe fixture already produces this combination. With routes enabled, `record_result` produces `Passed`; validation then rejects the enrolment because Part 1’s record is absent. The probe returns an error before returning or persisting the diagnostic and independently valid account evidence. The current test succeeds because the disabled gate converts everything to a fact-free refusal.
>
>    **Suggested direction:** incorporate Part 1 failure into the recorded system outcome while retaining independently valid account facts when activation permits them. Exercise that conversion and round-trip persistence without opening the production gate.
>
> 2. **P304-C2 — Medium; 1b: observation and classification are committed separately.**
>    `update-desk/crates/ud-adapters/src/runner.rs:329`; `update-desk/crates/ud-store/src/observations.rs:225`.
>
>    **Failure scenario:** the process stops—or classification storage fails—after `store_obs` commits but before `classify_transport_evidence` succeeds. The installed observation survives without its required classification. Publication does not wait for classification or check completion, and there is no recovery step that supplies the missing label.
>
>    **Suggested direction:** commit the observation and its required provenance together, so an affected observation cannot become durable or visible without its classification.
>
> 3. **P304-C3 — Medium; 1b: a policy change during acquisition can erase the reading’s classification.**
>    `update-desk/crates/ud-adapters/src/runner.rs:338`.
>
>    **Failure scenario:** start an SSH reading on a declared wrapperless host, then clear the declaration while that reading is awaiting its reply. The runner consults policy only after acquisition and observation storage. It now sees `Expected` and records no classification, although the reading came through the wrapperless account channel. Changing only the allowance similarly substitutes the later policy revision for the acquisition’s revision.
>
>    **Suggested direction:** carry acquisition provenance and its policy reference with the reading. Later withdrawal must govern future execution without rewriting the source classification of work already acquired.
>
> 4. **P304-C4 — Medium; 1b: existing checker readings bypass durable classification.**
>    `update-desk/crates/ud-store/src/card_checks.rs:907`; `update-desk/crates/ud-adapters/src/checker.rs:914`.
>
>    **Failure scenario:** a card check or scheduled recheck reads installed-version metadata through a declared wrapperless host’s transport login. `record_observations` stores that reading and links the checker result to it, but never writes `observation_evidence`. The runner is the only production classification caller. Consequently, following the derived result’s observation cannot recover the promised classification or policy revision.
>
>    **Suggested direction:** cover currently active acquisition/persistence paths, including checker observations, with durable source classification. This part must enter Batch 1; it is not merely deferred rendering.
>
> 5. **P304-C5 — Low; 1b: desk-side HTTP readings receive false transport provenance.**
>    `update-desk/crates/ud-adapters/src/runner.rs:258`, `:339`.
>
>    **Failure scenario:** an installed-version `HttpJsonVersion` probe belongs to a declared wrapperless host. It performs a desk-side HTTP fetch, without using the SSH login, yet the unconditional post-probe classification records `wrapperless_transport`.
>
>    **Suggested direction:** classify from the acquisition’s actual source rather than the record’s host mode alone.
>
> Identity-report acquisition wiring, execution-route integration, and display-only work may remain in Batch 4 for this non-deployable intermediate build. Missing or incorrect durable provenance for readings already produced cannot: later rendering cannot reliably reconstruct it.
>
> Reviewed `74595ac` read-only. `git diff --check` passed; all migrations applied in memory, and classification immutability was confirmed. The separate-write gap was reproduced in SQLite. No files changed, root/network operations performed, or reported Rust/JS/mutation suites rerun.

---

## Part 2 — Responses

Opus 5.5, 2026-11-16. Recorded in PLAN Task 28b Part 2, Batch 1's *As
built (the P304 fixes)*:
- **C1:** Part 1's failure is folded into the recorded system outcome:
  activated, a passed verdict with Part 1 failed becomes a refusal naming
  it, keeping the bound account evidence, never fabricating Part 1; tested
  through `record_with` with the production gate shut, with round-trip.
- **C2:** every store path writes an installed observation's class in the
  observation's own transaction; an injected failure of the class's write
  stores no observation.
- **C3:** the acquisition's source and policy revision are fixed before the
  reading starts and travel with it, on every path, verification included;
  a declaration cleared during the reading leaves its class as acquired.
- **C4:** the source is mandatory at the storage layer: every append takes
  it as an argument, so no path can store an observation without one. A
  card check's installed reading carries its source as part of itself,
  from the reader that performed it (no second parse of the card), with
  the revision fixed when the run was prepared. A stored reading without
  one is dropped and the check saved as refused with the reason, never
  lost. No class is ever decided by the policy at storage time.
- **C5:** the source is the reader's actual channel: `http_json_version`
  and the desk's own machine are desk-side and never classified.
