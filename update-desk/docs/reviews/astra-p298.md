# GPT-6 Astra review P298: Task 28b Part 2 Batch 1, changes required

- **Review:** GPT-6 Astra, round P298 (2026-11-16), in its own worktree,
  of `git show 1a02793`. That commit is Task 28b Part 2 Batch 1, the
  desk's disabled model of the separation result, its words and
  admission, plus decision 76's Batch 1 rows (P297). Opus 5.5 wrote it
  through a helper session. Code read only.
- **Verdict:** **changes required for both 1a and 1b**, with seven
  findings:
  - **1a, the result:**
    - **C1 (Medium):** the store accepts a passed result while the gate
      is off.
    - **C2 (High, latent):** duplicate UID facts are last-writer-wins.
    - **C3 (Medium):** account evidence is lost when a system-only check
      refuses.
  - **1b, decision 76:**
    - **C4 (Medium):** absence is treated as an explicit wrapperless
      declaration.
    - **C5 (High, latent):** the wrapperless exclusion is by name, not
      identity.
    - **C6 (Medium):** no policy revision.
    - **C7 (Medium):** the inventory account binding isn't persisted.

  It also rules on the author's nine open points. No production route
  consumes the new model, and nothing outside the batch changed
  behaviour.
- **Responses:** in Part 2.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to
`1a02793`.

---

## Part 1 — Review text (P298)

> **P298 verdict: 1a — CHANGES REQUIRED. 1b — CHANGES REQUIRED.**
>
> Reviewed HEAD `1a0279354b8c2cb98208316fa819e99498570281` against P295 and P297. Read-only; no builds, tests, edits or real-host operations. `git diff --check` passed; the worktree remains clean. The reported test and mutation results were not independently rerun.
>
> **Findings**
>
> 1. **P298-C1 — Medium, 1a: the disabled gate does not cover persistence.**  
>    References: enrolments.rs:202 (`update-desk/crates/ud-store/src/enrolments.rs:202`), enrolment.rs:603 (`update-desk/crates/ud-core/src/enrolment.rs:603`), install_bundle.rs:1700 (`update-desk/crates/ud-web/tests/install_bundle.rs:1700`).
>
>    **Failure route:** construct a structurally valid `Passed` result and call the production `record_host_enrolment_for` API. The store accepts it despite `PART2_ROUTES_BUILT = false`. The new web test does exactly this, then confirms Monitoring displays the passed claim.
>
>    The probe gate works, but “no code path can record a passed result” is false. Enforce the disabled condition at the persistence boundary and prevent stored passes from becoming effective while disabled. Exercise future passed-state presentation through fixtures that do not bypass the production invariant.
>
> 2. **P298-C2 — High, 1a; latent admission bypass: duplicate UID facts use last-writer-wins.**  
>    References: admission.rs:279 (`update-desk/crates/ud-core/src/admission.rs:279`), capability.rs:760 (`update-desk/crates/ud-adapters/src/capability.rs:760`), reply.rs:1817 (`update-desk/crates/ud-root-proto/src/reply.rs:1817`).
>
>    **Failure route:** two enrolled names share UID 1001. The first reports `CheckedAuthority::Sudo`; the second reports `NoListedTrigger`. The wire grammar and validator permit this arrangement. `by_uid.insert` overwrites the refusal, so both names subsequently receive `NoListedTrigger`. Username-dependent sudo rules make differing alias findings meaningful.
>
>    Aggregate conservatively across every name sharing a UID: detected authority or unresolved required evidence must prevent admission. Reject contradictory name-to-UID mappings. Test both input orders and aliases enrolled separately. No execution route currently consumes this model.
>
> 3. **P298-C3 — Medium, 1a: account admission is lost whenever the system result refuses.**  
>    References: capability.rs:625 (`update-desk/crates/ud-adapters/src/capability.rs:625`), capability.rs:798 (`update-desk/crates/ud-adapters/src/capability.rs:798`), capability.rs:857 (`update-desk/crates/ud-adapters/src/capability.rs:857`).
>
>    **Failure route:** a fresh trusted reply contains complete enrolled-account evidence, but a system-only check—such as Pi’s polkit check—refuses. `Verdict::Refused` cannot retain those account facts, and its recorded result always has `facts: None`, even beyond the disabled gate. Consequently, the account cannot receive the independent admission P297 permits.
>
>    Separate authenticated, bound account evidence from the system verdict. Preserve valid account findings when an unrelated system check fails; binding or identity failures must still invalidate affected evidence. Batch 1 must continue making that evidence ineffective while disabled.
>
> 4. **P298-C4 — Medium, 1b: absence is treated as explicit wrapperless configuration.**  
>    References: admission.rs:368 (`update-desk/crates/ud-core/src/admission.rs:368`), clicks.rs:185 (`update-desk/crates/ud-store/src/clicks.rs:185`).
>
>    **Failure route:** a newly enrolled Debian host has no request key or recognized wrapper record. It is classified as wrapperless, including when an existing wrapper could not be recognized. The owner can enable the exception without ever declaring that this host is intended to operate without a wrapper.
>
>    Add an explicit owner-selected wrapperless configuration, defaulting to undeclared/expected. Bind the declaration to the host configuration. Keep expected-wrapper history as a veto; missing, failed or unreadable evidence must not supply the declaration.
>
> 5. **P298-C5 — High, 1b; latent identity bypass: wrapperless permission excludes names, not identities.**  
>    Reference: admission.rs:463 (`update-desk/crates/ud-core/src/admission.rs:463`).
>
>    **Failure route:** an enrolled `toor` has UID 0, or another enrolled name aliases the control UID. With the setting enabled, `permission` returns `WrapperlessUnchecked`. It even does so if the supplied admission explicitly reports `Uid0` or `SharesControlUid`, because that argument is ignored on the wrapperless branch.
>
>    Model identity validity separately from privilege admission. Require an enrolled, resolved non-root identity distinct from control and Pi; unresolved identity or a known collision must refuse. This requires a defined wrapperless identity-resolution path, **not** a sealed privilege-admission result or a new Mac privilege inventory.
>
> 6. **P298-C6 — Medium, 1b: the required policy revision is absent.**  
>    References: 0043_wrapperless_user_work.sql:18 (`update-desk/crates/ud-store/src/migrations/0043_wrapperless_user_work.sql:18`), admission.rs:391 (`update-desk/crates/ud-core/src/admission.rs:391`).
>
>    **Failure route:** enable the setting, create a click, then change the setting again. The mutable row overwrites `changed_at`; the click retains only `allowed` and `mode`. Historical evidence cannot identify the policy revision governing it. A timestamp that is neither retained nor frozen cannot satisfy P297 §2.
>
>    Persist a stable policy revision and its content, freeze its reference with clicked work, and provide it to durable unchecked evidence. Keep current withdrawal effective independently of historical permission.
>
> 7. **P298-C7 — Medium, 1b: the owner inventory binding is not represented durably.**  
>    References: catalog.rs:360 (`update-desk/crates/ud-core/src/catalog.rs:360`), catalog.rs:453 (`update-desk/crates/ud-core/src/catalog.rs:453`), PLAN.md:11008 (`update-desk/docs/PLAN.md:11008`).
>
>    **Failure route:** an owner inventory reader needs to bind to Alice. The new enum can compute Alice’s trust context, but the inventory record cannot store or round-trip that selection. After serialization/reload, there is no explicit account binding to distinguish it from control-context monitoring.
>
>    Add the persisted binding model now, with validation and round-trip coverage. Execution remains deferred. P297 explicitly assigned this representation to Batch 1; an unused context helper alone does not complete it.
>
> **Rulings on the nine open points**
>
> 1. **Check time and revisions:** acceptable as immutable *result-history* revisions. Do not equate a new observation with changed execution configuration. Existing click/checker consumers compare enrolment revisions, so Batch 4 must explicitly handle unchanged-configuration rechecks without perpetual invalidation. The existing configuration digest provides a useful distinction.
>
> 2. **Result nested under Part 1 success:** safe against false success, but insufficient as the final evidence model. A failed Part 1 check must not erase the diagnostic result or automatically erase independently valid account evidence. Address with C3; never fabricate Part 1 success to store it.
>
> 3. **“Monitor only” and “watch-only” before enforcement:** acceptable solely for this explicitly non-deployable intermediate build. These words are not evidence of present enforcement. Activation must wait for Batch 4’s route coverage.
>
> 4. **Unavailable reader wording:** use **“Installed version unavailable: ⟨reason⟩.”** Any retained last value must be visibly historical, never current. Route activation and its integration test may wait for Batch 4. Correct PLAN’s claim that the current scoped-result test already covers this reader state.
>
> 5. **Deferred observations and inventory binding:** observation-label production may accompany Batch 4’s readers, provided durable labels exist before the first exception-derived observation is written. **Inventory binding may not be deferred wholesale:** C7 covers the Batch 1 representation requirement.
>
> 6. **Explicit wrapperless configuration:** **not sound as implemented**; C4 gives the smallest correction. A fresh host is undeclared, not automatically wrapperless.
>
> 7. **Policy revision:** **required now** in the policy/snapshot model; C6.
>
> 8. **Name-only exclusions:** **not sufficient**; C5. Wrapperless permission waives privilege admission, not identity-collision rules.
>
> 9. **Install page instead of Settings:** **accepted.** A discoverable per-host setting on that page satisfies the purpose; a separate Settings page is unnecessary. Preserve owner authentication, CSRF protection and local-host refusal.
>
> **Gate, scope and privacy conclusions**
>
> The normal probe path correctly converts every verdict to a refusal without facts. I found **no production execution consumer of the new Part 2 admission model**, and no moved execution route. However, I cannot confirm the broader no-recorded-pass invariant because of C1.
>
> The changes to schema, click snapshots, terminal-label handling, capability responses and pages are within Batch 1’s stated scope. I found no unrelated execution-policy change. The wrapper sets `separation: None`; serde **omits** that field rather than sending an empty value. Binary release identity still needs the normal release handling.
>
> The profile placeholders, revised limits 7 and 9, separate custom-trust contexts, and owner-only setting route are consistent with the intended design, subject to the findings above.
>
> No new private operational material was found in this commit’s additions. This was not a full repository-history privacy audit.

---

## Part 2 — Responses

Opus 5.5, 2026-11-16. All seven findings are fixed, and the nine
rulings are followed. PLAN Task 28b Part 2, Batch 1's *As built (the P298
fixes)*, maps each finding to its change and test:
- **C1:** the store refuses a passed result, or one with facts, while the
  gate is off; a held pass shows as refused; passed and stale are shown
  from fixtures only.
- **C2:** states combine conservatively over every name of a UID, in any
  order; a name with two UIDs resolves no identity and is refused.
- **C3:** account evidence is kept apart from the system verdict, and
  survives system-only refusals; under the gate none is recorded.
- **C4:** an explicit owner declaration, bound to the host card, with the
  history as a veto; a fresh host is undeclared.
- **C5:** identity validity apart from privilege, with a defined
  wrapperless resolution path (the host's account database through its own
  login); no privilege inventory.
- **C6:** numbered, immutable policy revisions, frozen in clicked work and
  carried by the label.
- **C7:** a persisted, validated `account` binding on inventory records,
  round-tripped; such a record is not read until Batch 4.
