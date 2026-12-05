# GPT-6 Astra review P16: findings and responses

- **Review:** GPT-6 Astra, round P16 (2026-10-26), of PLAN Task 10
  (approval snapshots; unpinned safeguards) and the P15 fixes, range
  `2eda694..d771a08`, in its own worktree.
- **Verdict:** changes required: 5 Important (C1–C5) and 3 Minor (C6–C8).
  No Critical findings. P15-C1 to C6 resolved.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text. A link to the reviewer's scratch is
removed; nothing else is changed.

---

## Part 1 — Review text (P16)

> **P16: changes required — Critical: 0 / Important: 5 / Minor: 3.**
>
> Reviewed `2eda694..d771a08`, at `d771a08c9e17ee6cebbf8aced5ed8f7fa8986afe`.
>
> P15 dispositions:
>
> - **P15-C1 — Resolved.** Input revisions and published observations are checked inside the saving transaction. A two-connection reproduction confirmed that a save waiting behind another writer rejects changed inputs. Post-download aging is also checked.
> - **P15-C2 — Resolved.** Multiple update steps are rejected before downloading.
> - **P15-C3 — Resolved.** Relative state directories now produce absolute artifact paths.
> - **P15-C4 — Resolved.** The tested unsupported-step and missing-executable cases fetch nothing.
> - **P15-C5 — Resolved.** Effective-user execute access is checked; removing that check fails the regression test.
> - **P15-C6 — Resolved.** Package/version mismatch and download-cap tests detect the previously surviving mutations.
>
> 1. **P16-C1 — Important — `INSERT OR REPLACE` bypasses snapshot immutability.**
>    `update-desk/crates/ud-store/src/migrations/0008_batches.sql:33`
>
>    With `recursive_triggers=0`, replacement does not invoke the deletion trigger. A replacement can change both the snapshot and its hash while preserving the batch identity.
>
>    **Evidence:** `review_replace_cannot_change_approval` approved a batch, then replaced its installation argument and hash through another SQLite connection, with foreign keys enabled and every trigger intact. Replacement returned `Ok(1)`; `load_snapshot` successfully loaded `/unapproved.tgz`.
>
>    **Suggested fix:** Reject conflicting inserts explicitly, covering both batch-ID and plan-ID collisions. Test replacement as well as UPDATE and UPSERT. The tested UPSERTs against all six protected columns were correctly refused.
>
> 2. **P16-C2 — Important — Effect-member snapshots lack information needed for the promised safeguards.**
>    `update-desk/crates/ud-core/src/snapshot.rs:113`
>    `update-desk/crates/ud-adapters/src/render/unpinned.rs:47`
>
>    Members can be approved without a canonical collateral-listing identity. `FrozenMember` also carries no member-specific candidate or upstream revalidation contract.
>
>    **Evidence:** `review_custom_mapping_frozen` rendered and stored an acknowledged custom batch whose two members both had `listing_name: None`. The secondary member had only its record ID, target, unchanged flag and observation sequence.
>
>    This also leaves decision 13's secondary-candidate check unsupported: an installed listing showing B still at its frozen version cannot establish that the updater would leave B there. DESIGN's "as built" substitution does not provide that guarantee.
>
>    **Suggested fix:** Freeze the listing mapping and the necessary per-member candidate/revalidation contracts. Refuse approval when those safeguards cannot be represented. Task 11 may implement their execution, but needs their inputs frozen now.
>
> 3. **P16-C3 — Important — Pip approval does not enforce interpreter consistency.**
>    `update-desk/crates/ud-adapters/src/render/unpinned.rs:147`
>
>    The installer independently resolves `python3` from PATH, without binding it to the interpreter used by the installed reader.
>
>    **Evidence:** Using a trusted, same-package reader through a synthetic `venv-python3`, the real `LocalTransport` produced installed evidence. Rendering, snapshot construction and approval then succeeded with installation through a different `python3`, while verification retained `venv-python3`. See `review_pip_wrong_reader_is_not_ready`.
>
>    **Suggested fix:** Bind the package and Python environment explicitly across installed reading, installation and collateral listing. Refuse unmatched readers instead of assuming PATH's `python3` is the correct interpreter.
>
> 4. **P16-C4 — Important — Cross-host effect members are approved and held under the wrong host.**
>    `update-desk/crates/ud-adapters/src/render/unpinned.rs:93`
>    `update-desk/crates/ud-store/src/batches.rs:109`
>
>    Effect-member resolution checks that the record exists, but does not check its host. Storage assigns every member the updating item's host.
>
>    **Evidence:** `review_cross_host_member_refused` successfully approved a local custom step containing an SSH-host record in its effect set. The snapshot supplied no destination or verification probe for that remote member; storage's hold construction uses the local host.
>
>    **Suggested fix:** Restrict effect members to the updating destination until cross-host effects have explicit frozen destinations, probes and correctly keyed holds.
>
> 5. **P16-C5 — Important — A member updated in its own batch is incorrectly "busy."**
>    `update-desk/crates/ud-store/src/batches.rs:116`
>
>    Storage treats legitimate overlap between an effect member and a selected update item as a duplicate conflict.
>
>    **Evidence:** `review_effect_member_can_join_own_batch` rendered two ready items. Snapshot construction correctly froze the secondary member at its selected update target, with `unchanged=false`. Approval nevertheless returned `ItemBusy` for that member.
>
>    **Suggested fix:** Deduplicate batch membership holds by `(host, record)` while preserving step associations. Continue rejecting duplicate update items and conflicts with *other* unfinished batches.
>
> 6. **P16-C6 — Minor — Nested unknown fields are silently discarded during hash verification.**
>    `update-desk/crates/ud-store/src/batches.rs:173`
>    `update-desk/crates/ud-core/src/plan.rs:207`
>
>    Snapshot-owned structs deny unknown fields, but reused nested types such as `StepEnv`, `Destination` and several probe/safeguard types do not.
>
>    **Evidence:** After disabling the update trigger solely to simulate corruption, `review_nested_unknown_fields_refused` added an unknown environment field without changing the stored hash. Loading succeeded because deserialization discarded the field before recomputation.
>
>    **Suggested fix:** Reject unknown fields throughout the snapshot representation. This is a fail-closed loading gap, not a demonstrated collision between supported typed snapshots.
>
> 7. **P16-C7 — Minor — Inventory and Review still disagree on deterministic readiness rules.**
>    `update-desk/crates/ud-core/src/readiness.rs:92`
>
>    Shared readiness returns `Ready` for two enforced npm steps, although rendering rejects that configuration.
>
>    **Evidence:** `review_inventory_rejects_two_steps` obtained inventory readiness `Ready` and Review's reason "more than one update step is not supported yet" from the same catalog and evidence.
>
>    **Suggested fix:** Move supported-step and step-count rules into the shared readiness decision.
>
> 8. **P16-C8 — Minor — Two gate requirements lack effective regression coverage.**
>    `update-desk/crates/ud-core/tests/snapshot.rs:307`
>    `update-desk/crates/ud-core/tests/snapshot.rs:506`
>
>    **Evidence:** The existing snapshot suite remained green after either:
>    - disabling PEP 440 major-change detection; or
>    - removing timestamp freshness checks for effect members while retaining the missing-observation check.
>
>    Independent tests passed on the original implementation and failed under both mutations.
>
>    **Suggested fix:** Add PEP 440 major-transition cases and stale/future effect-member timestamp cases.
>
> Satisfactory findings:
>
> - Canonical encoding refuses non-NFC strings and floating-point numbers. Ninety-five accepted known-field mutations changed the snapshot hash.
> - Decision-time freshness, future-timestamp rejection, expiry bounds, selection checks, coordination choices, exact-target major acceptance and per-item acknowledgements passed.
> - Same-snapshot concurrent approval is idempotent; conflicting approvals on two connections produce one success and one conflict.
> - Unattested, void, untrusted and multiple-custom-step cases were refused. Existing SSH and apt restrictions remained enforced.
> - P15's checked-save consistency and effective-user execution checks withstood the targeted tests.
>
> Verification: `ud-core`/`ud-store`/`ud-sched` 172 passed (one helper ignored); render, runner and discovery 41 passed; independent reviewer tests 8 passed and 7 failed as expected, reproducing C1–C7; twelve mutations, 10 detected and 2 survived (C8); clippy, fmt and `git diff --check` passed.
>
> Task 11 dispatch, revalidation execution, collateral completeness handling and post-update verification could not be exercised because the executor does not exist. Task 12 approval authentication was also outside this implementation. No network, SSH, model inference, live installation or prohibited-path reads were performed. Arbitrary privileged schema changes are outside the protection demonstrated by these triggers.
>
> Final integrity: branch `t3/review-task-10-snapshots`; HEAD `d771a08c9e17ee6cebbf8aced5ed8f7fa8986afe`; clean status and empty staged/unstaged diffs. No commits or tracked-file modifications.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P16-C1 | `INSERT OR REPLACE` swapped an approval | Migration 0009: `BEFORE INSERT` triggers refuse any insert colliding with an existing batch (`batch_id` or `plan_id`) or batch item; batch items cannot be deleted either. | `replace_cannot_change_an_approval` (REPLACE by batch id, by plan id, batch-item replace, batch-item delete; the snapshot is unchanged). | Resolved |
| P16-C2 | Effect members without listing identity or per-member contracts | Narrowed rather than extended: an unpinned custom pair is approvable only when its effect set is the record alone and the record has a collateral-listing name. The pair's effect set may declare `listing_names` (part of the attestation digest); otherwise the installed probe's package is used. `build_snapshot` refuses any other member, or a member without a name. Multi-record effect sets wait until each member can carry its own frozen destination, candidate and revalidation. | `approved_target_frozen_in_snapshot` (other member and unnamed member refused), `pip_and_wide_or_unnamed_effect_sets_not_ready` (render). | Resolved |
| P16-C3 | pip's installer not bound to the reader's interpreter | pip unpinned approval is withdrawn: not ready (*the installed reader is not bound to the interpreter pip would use*). The pip render path is removed. | `pip_template_version_only_not_ready_without_unpinned_safeguards`, `pip_and_wide_or_unnamed_effect_sets_not_ready`. | Resolved |
| P16-C4 | Cross-host members | Moot after C2: the only member is the item's own record on its own destination. | As C2. | Resolved |
| P16-C5 | Own-batch member "busy" | Approval holds each `(host, record)` once: update items first (two items for one record are refused), then members not already held. | `unpinned_item_holds_its_record_once`. | Resolved |
| P16-C6 | Nested unknown fields ignored | Every plan type the snapshot embeds, and `Parser`, refuse unknown fields; a stored snapshot with an extra nested field fails to load. | `nested_unknown_fields_refused_on_load`. | Resolved |
| P16-C7 | Inventory and Review disagreed | The shared readiness decision now requires exactly one `npm_global_install` step for enforced rows (other templates: *rendering … is not available yet*), so the inventory and render give the same answer. | `two_artifact_steps_are_not_ready_and_fetch_nothing` now gets its reason from readiness. | Resolved |
| P16-C8 | Missing gate coverage | Added PEP 440 major transitions (1.9.2 → 2.0.0 refused without acceptance; → 1.10.0 allowed) and stale and future effect-member timestamps. | `gate_requires_major_acceptance`, `approved_target_frozen_in_snapshot`. | Resolved |

DESIGN 4.2's "as built" paragraph and 4.4's storage notes describe the
narrower scope.
