# GPT-6 Astra review P15: findings and responses

- **Review:** GPT-6 Astra, round P15 (2026-10-26), of PLAN Task 9
  (rendered plans and npm artifacts), range `54c3fc9..2eda694`, in its own
  worktree.
- **Verdict:** changes required: 3 Important (C1–C3) and 3 Minor (C4–C6).
  No Critical findings.
- **Responses:** Opus 5.5, in the commit that adds this file. Task 10
  (`6e8220b`, `6d75153`) was committed while the review ran; the fixes
  apply on top of it.

Part 1 reproduces the review text. A link to the reviewer's scratch is
removed; nothing else is changed.

---

## Part 1 — Review text (P15)

> **P15: changes required — Critical: 0 / Important: 3 / Minor: 3.**
>
> Reviewed `54c3fc9..2eda694`.
>
> 1. **P15-C1 — Important — Rendering can combine incompatible revisions and retain stale readiness.**
>    `update-desk/crates/ud-adapters/src/render/mod.rs:299`
>    The catalog is captured once, while each row reads current evidence and probe revisions separately. Downloads create an intervening mutation window; saving performs no final consistency check.
>
>    **Evidence:** A deterministic fetch callback changed a later row's installed probe from `node` to `git` and published new evidence. Rendering returned that row ready, with `probe_rev = 2` but the old `node --version` specification. Separate reproductions removed scope or crossed the 24-hour evidence window during fetching; both plans remained ready. A catalog change during fetching also returned success.
>
>    **Fix:** Read catalog, scope, evidence and probe revisions consistently. After blocking I/O, validate those inputs and freshness before atomically saving; reject or rerender changed inputs.
>
> 2. **P15-C2 — Important — Multiple npm steps lose artifact manifests.**
>    `update-desk/crates/ud-adapters/src/render/mod.rs:253`
>    Each successful step overwrites `item.artifact`, although `steps` supports multiple entries.
>
>    **Evidence:** A valid catalog containing two npm installation steps produced two distinct artifact paths and an approval-ready plan, but retained only the second artifact's manifest. Both downloads were verified; the first artifact's integrity, origin and size metadata were discarded.
>
>    **Fix:** Associate artifacts with individual steps, or reject multiple artifact-bearing steps until the plan representation supports them.
>
> 3. **P15-C3 — Important — Relative state directories produce unusable installation paths.**
>    `update-desk/crates/ud-store/src/lib.rs:365`
>    `put_artifact` promises an absolute path but preserves a relative `Store::open` path. The CLI accepts relative `--state` values.
>
>    **Evidence:** Rendering returned a ready plan containing `.tmp…/state/artifacts/<hash>.tgz`. Passing its argv through the real `LocalTransport`, using a synthetic executable that checks the artifact's existence, returned exit **1**: transport executes from `/`.
>
>    **Fix:** Normalize the store directory to an absolute path before retaining it, and test relative-state rendering through the execution transport.
>
> 4. **P15-C4 — Minor — Known non-ready plans still download artifacts.**
>    `update-desk/crates/ud-adapters/src/render/mod.rs:241`
>    npm resolution happens after downloading; unsupported later steps are discovered after earlier downloads.
>
>    **Evidence:** With fixed PATH `/nonexistent`, rendering made both metadata and tarball requests before reporting missing npm. An npm step followed by unsupported `pip_install` likewise downloaded before rejecting the row.
>
>    **Fix:** Validate executable availability and every step's supported guarantee/renderability before fetching.
>
> 5. **P15-C5 — Minor — Executability checks ignore the executing user's permissions.**
>    `update-desk/crates/ud-adapters/src/render/mod.rs:69`
>    Any execute bit qualifies a file, even when that permission does not apply to the current user.
>
>    **Evidence:** A synthetic npm executable owned by the reviewing user with mode `0601` was selected and produced a ready plan. The real transport rejected execution with `PermissionDenied`.
>
>    **Fix:** Check effective-user execute access, retaining the regular-file and absolute-PATH requirements.
>
> 6. **P15-C6 — Minor — Two security requirements lack effective regression tests.**
>    `update-desk/crates/ud-adapters/tests/render.rs:232`
>    The fixture always supplies matching package/version metadata and small bodies.
>
>    **Evidence:** All **14 existing render tests passed** with either package/version matching disabled or `TARBALL_MAX_BYTES` changed to `usize::MAX`. Added independent tests detected both mutations.
>
>    **Fix:** Add mismatched-name/version cases, bounded-fetch assertions, and an oversized-tarball case.
>
> Checks found satisfactory:
>
> - SHA-512 mismatch rejection, legacy-only integrity rejection, direct tarball origin/credential checks, and hash-derived artifact filenames.
> - A 128 MiB + 1-byte fixture response was refused without storing an artifact.
> - Existing metadata-only, version-only, index-checked, custom-unpinned, SSH-delivery and unobserved-user cases remain blocked. Already stale or out-of-scope evidence caused no fetches.
> - Absolute PATH selection, ordinary executable symlinks, dangling symlinks, directory rejection and relative-entry rejection.
> - Whole-plan JSON round-trip and immunity to subsequent catalog edits.
> - Transactional supersession, rollback on failed insertion, concurrent writers leaving exactly one current plan, and random ID format.
> - Schema-6 migration preserving catalog/evidence; artifact concurrency, tamper replacement, permissions and symlink refusal; existing evidence regression tests.
>
> Verification: `ud-core`/`ud-store`/`ud-sched` 152 passed, 1 ignored; render, runner and discovery tests 30 passed; reviewer tests reproduced C1–C5 (9 failing as expected); clippy, fmt and `git diff --check` passed. Seven mutations against the existing render suite: five detected, two survived (C6).
>
> Network-backed HTTP tests, browser tests, actual SSH, live npm installation and future approval/dispatch enforcement were not exercised. No network access or prohibited-path reads were performed.
>
> Final integrity: branch `t3/review-task-9-rendered-plans`; HEAD `2eda69468e75bf3513e869aee54d572b38b8b02d`; clean status, empty staged/unstaged diffs, no commits.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P15-C1 | Inconsistent inputs, stale readiness after downloads | Render records what it read: the catalog and scope revisions, and per record and axis (effect-set members too) the published observation `seq` and the `probe_rev`. `Store::save_plan_checked` re-reads all of them in the saving transaction and refuses with `InputsChanged` if any differ; nothing becomes current. After downloads, rows whose evidence aged past the approval window (or lies in the future) become not ready. | `inputs_changed_during_download_refuse_the_plan` (new evidence, catalog edit, scope edit during the download), `evidence_aging_during_download_is_not_ready`. Mutations: no input check, no aging re-check each fail. | Resolved |
| P15-C2 | Multiple npm steps lost artifacts | A plan item has at most one update step for now; more is not ready (*more than one update step is not supported yet*), before anything is fetched. | `two_artifact_steps_are_not_ready_and_fetch_nothing`. | Resolved |
| P15-C3 | Relative state directory | `Store::open` makes the state directory absolute first, so evidence, artifact and database paths are absolute. | `relative_state_directory_gives_absolute_artifact_paths` (ud-store). Mutation: removing it fails. | Resolved |
| P15-C4 | Downloads for rows known not ready | Every check that needs no network (one supported step, npm on the fixed PATH) runs before the version document is read. | `nothing_is_fetched_for_a_row_known_not_ready`, the two-step test (no requests recorded). | Resolved |
| P15-C5 | Execute bit for anyone | `resolve_program` also requires `faccessat(X_OK, AT_EACCESS)` for this process's effective user (local hosts run steps as that user); nix's `fs` feature is enabled for it. | `executable_means_executable_by_this_user` (mode 0601 refused unless running as root). Mutation: dropping the check fails it. | Resolved |
| P15-C6 | Missing regression tests | Added: package or version mismatch in the version document, and a recording fetch asserting the caps actually requested (5 MiB for the document, 128 MiB for the tarball). The existing fixture already refuses bodies over the requested cap. | `version_document_must_name_the_package_and_version`, `downloads_use_their_documented_caps`. | Resolved |
