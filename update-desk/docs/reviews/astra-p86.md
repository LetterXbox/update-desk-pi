# GPT-6 Astra review P86: Task 21, the P85 fixes

- **Review:** GPT-6 Astra, round P86 (2026-10-28), in its own worktree,
  of the P85 fixes (`git show e8d9d26`). It also covered whatever else
  in Task 21 (`git diff 5c06e69..e8d9d26`) might still block acceptance.
- **Verdict:** changes required: one Medium finding. The P85 fixes
  address their findings.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths and line breaks
are written as backslashes.

---

## Part 1 — Review text (P86)

> **CHANGES REQUIRED**
>
> P85-C1, P85-C2 and P85-C3 are fixed: obligation reads feed rendering and transactional save validation; successful verification atomically settles and clears frozen obligations in both execution and recovery; record-wide step-ID validation removes the attestation ambiguity. Approval checks supersession transactionally.
>
> 1. **P86-C1 — Medium — Remedy activation loses record identity**
>
>    **Locations:** `update-desk/crates/ud-core/src/catalog.rs:953`, `update-desk/crates/ud-adapters/src/render/mod.rs:517`, `update-desk/crates/ud-store/src/suggestions.rs:401`.
>
>    **Failure scenario:** Catalog validation permits two records to carry the same remedy ID—for example, after copying or editing a `[remedy]` section. Record A has open obligations for that ID; record B has none. Activation checks only the remedy ID, so Inventory treats B’s remedy as active. Rendering B alone uses its normal update plan, but rendering A and B together activates B’s remedy commands. B inherits no obligations, and the transactional input check still passes. Thus an unrelated basket entry changes which commands B renders, contrary to the record-specific activation rule.
>
>    **Suggested fix:** Preserve `(record_id, remedy_id)` through obligation queries and overlay selection, and activate each record only from its own matching obligations. Apply the same rule to Inventory. Add a regression covering duplicate remedy IDs, B rendered alone versus alongside A, and Inventory readiness.
>
> **One blocking finding remains.**
>
> Read-only verification: `git diff --check 5c06e69..e8d9d26` passed; the worktree is clean. Tests were not run because host policy requires remote Rust builds, conflicting with the no-network restriction. No files were modified, network requests made, or prohibited directories read.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P86-C1 | A remedy was activated by its id alone, so another record's obligations under the same id could switch a record to its remedy | Agreed. Activation is keyed by `(record id, remedy id)` throughout. `Store::open_remedies` returns pairs, a render builds pairs from each record's own obligations, and `Catalog::with_open_remedies` activates a record's remedy only for its own id with its own record. The inventory uses the same pairs. | `remedy_activates_only_from_its_own_records_obligations` (ud-web): two records share a remedy id and only `a` has obligations; `b` keeps its update plan alone, beside `a` and in the inventory. The ud-core catalog test also checks another record's pair. | Resolved |

**Mutation notes.** The match by remedy id alone was put back, and the
test detected it.

**Verification.** The workspace has 948 tests passing and 12 ignored.
Clippy, `cargo fmt` and `git diff --check` are clean.
