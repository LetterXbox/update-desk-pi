# GPT-6 Astra implementation review M1-B4: findings and responses

- **Review:** GPT-6 Astra, round M1-B4 (2026-10-23), verifying the answers
  to M1-B3 ([astra-impl-m1b3.md](astra-impl-m1b3.md)).
- **Reviewed:** `e25492a..d2e8888`. The reviewer reported a clean checkout
  with HEAD unchanged at `d2e8888`.
- **Verdict:** changes required. B3-1, B3-2 and B3-3 are resolved. One
  Important finding (B4-1) and one Minor (B4-2) remain, both reproduced.
- **Responses:** Opus 5.5, in the same commit as this file.

Part 1 reproduces the review text unchanged.

---

## Part 1 — Review text (M1-B4)

> **Verdict: Changes required. M1-B (Tasks 5–8) is not accepted.** The three B3 fixes are verified, but one Important and one Minor issue remain.
>
> Reviewed `e25492a..d2e8888`. File references are relative to `update-desk/`.
>
> | Item | Status | Reason |
> |---|---|---|
> | B3-1 — edit-away/edit-back | Resolved | Generation checks reject stale fetch, confirmation and identity results, including deletion/recreation. All four checkpoints checked. |
> | B3-2 — origins | Resolved | Generated default ports are canonicalized; built-in TLS rejects HTTP origins. |
> | B3-3 — cancelled confirmation | Resolved | Dropping the handler removes its candidate file without publishing trust. |
> | Record edits / suggestion acceptance | Verified | Preserve host configuration; enrollment remains valid. |
> | Catalog import | Important gap | Cannot race the server, but preserves obsolete enrollment across offline host changes/removal. |
> | Prior accepted findings | Acceptance retained | Authentication cancellation and shared-key regression checks passed. |
>
> **Critical:** None identified.
>
> **Important — B4-1: Imports preserve obsolete host enrollment.**
>
> `crates/update-desk/src/main.rs:119`; `crates/ud-store/src/revisions.rs:137`
>
> Reproduced through the actual `import-catalog` executable using synthetic state:
>
> - Changing an enrolled host’s destination retains its old confirmed key and observed identity.
> - Removing the host and subsequently importing it again restores visibility of that old enrollment without fresh confirmation.
>
> Monitoring displays those records as enrolled/observed (`crates/ud-web/src/view.rs:549`). The exclusive instance lock prevents concurrent import, but does not reconcile persisted trust.
>
> **Minimal fix:** reconcile changed and removed hosts during import: clear their stored key/identity and remove obsolete `known_hosts` entries while preserving destinations still used by other hosts. Deletion/recreation must require fresh enrollment.
>
> **Minor — B4-2: Cancelled initial fetch still leaves its temporary file.**
>
> `crates/ud-web/src/routes/monitoring.rs:521`
>
> Reproduced by pausing fake SSH after it writes `enroll-*.known_hosts`, then cancelling the handler. Cleanup after `.await` is skipped and the file remains. Repeated cancellations accumulate files; no trusted key is published.
>
> **Minimal fix:** give the initial fetch file the same owned cleanup guard used for confirmation, covering cancellation and unwinding.
>
> **Checks performed**
>
> - Offline workspace suite: **256 reported passed, 0 failed, 2 ignored**. Two reported passes are browser-gated early returns.
> - Adapted reproductions and added probes: **26/26 passed**.
> - Authentication cancellation/lifecycle probes: **4/4 passed**.
> - Import tests: **5/5 passed**, including two tests asserting the defects above.
> - Concurrent key writes: **16/16 succeeded and retained**.
> - Clippy with warnings denied, formatting, and diff whitespace checks passed.
> - Scratch harness routing/dependency mistakes were corrected before the final runs.
>
> **Limits**
>
> No external network requests, real SSH, inference, registry traffic, live discovery/checks, deployment, migration or push. Browser QA was not repeated. I read **nothing under `~/.codex`, `~/.pi`, `~/.ssh` or `~/.dsh`**, and no real credential, cookie or key material.
>
> M4’s full catalog-validation requirement and the documented scheduler crash window remain unchanged. Scratch sources/logs remain in `$SCRATCH/udpi-astra-m1b4/`; **2.4 GB of build output was deleted**.
>
> **Final repository state**
>
> - `git status --porcelain=v1`: empty
> - Branch: `main`
> - HEAD: `d2e888861f0ebeea37d30dd0cf553449520caf51`
> - Repository unchanged.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| B4-1 | Import keeps obsolete enrollment | The reconciliation sits at the lowest common point, `Store::save_catalog`, so every way of saving a catalog applies it: the editor, import, suggestion accept and anything added later. In the same transaction as the new revision, every host with a stored key or identity that is missing from the new catalog, or whose transport (user, host, port, identity) differs from the previous revision, loses both. A host removed and later re-added therefore needs fresh enrollment. `import-catalog` also removes `known_hosts` entries for previous destinations that no host in the new catalog uses, and keeps entries still in use and unrelated ones. | `catalog_save_clears_enrollment_of_changed_or_removed_hosts` (store: unrelated edit keeps, destination change clears, remove then re-add stays cleared). Mutation-checked: disabling the clean-up fails it. `import_clears_enrollment_of_changed_hosts` (the real executable: an identical re-import keeps; a moved destination clears the key and its `known_hosts` entry; an unrelated entry stays). | Resolved |
| B4-2 | A cancelled fetch leaves its temporary file | The fetch's temporary file now uses the same `TempFile` Drop guard as the confirmation candidate. | `cancelled_fetch_removes_its_temporary_file`: the fake `ssh` pauses *after* writing the file, and the handler is dropped through `oneshot`. It failed before the fix; that was its red run. | Resolved |

**State after the responses:** 259 workspace tests pass, plus 2 browser
tests when `UD_PLAYWRIGHT_NODE` is set. Clippy and fmt are clean.
