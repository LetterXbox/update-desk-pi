# GPT-6 Astra implementation review M1-B5: acceptance

- **Review:** GPT-6 Astra, round M1-B5 (2026-10-23), verifying the answers
  to M1-B4 ([astra-impl-m1b4.md](astra-impl-m1b4.md)).
- **Reviewed:** `d2e8888..c70f264`. The reviewer reported a clean checkout
  with HEAD unchanged at `c70f264`.
- **Verdict:** **accepted.** The M1-B review of PLAN Tasks 5–8 is complete,
  with no new findings.
- **Carried forward:** M4 must keep full catalog validation for
  suggestions. The documented scheduler crash window is unchanged.

## Review text (M1-B5)

> **Verdict: Accepted. M1-B (PLAN Tasks 5–8) has no remaining review findings.**
>
> Reviewed `d2e8888..c70f264` independently.
>
> | Item | Status | Reason |
> |---|---|---|
> | B4-1 — obsolete enrollment | Resolved | Catalog saves transactionally clear keys and identities for changed or removed hosts. Removal/recreation requires fresh enrollment. |
> | B4-2 — cancelled fetch | Resolved | Cancelling after the temporary file exists removes it without publishing trust. |
> | Web reconciliation | Verified | `forget_host` preserves destinations used by other hosts; generation checks still reject stale enrollment results. |
> | Startup `reconcile()` | Verified | A probe-reconciliation revision preserves enrollment; a subsequent transport change clears it. |
> | Shared/moving import destinations | Verified | Shared destinations, swaps and handovers preserve needed `known_hosts` entries while clearing affected hosts’ enrollment. |
> | Prior accepted fixes | Retained | Authentication, origins, custom-command trust, cancellation and concurrent key-write regression probes passed. |
>
> **New findings:** Critical: none. Important: none. Minor: none.
>
> **Checks performed**
>
> - Offline workspace suite: **259 reported passed, 0 failed, 2 ignored**. Two reported passes are browser-gated early returns.
> - Adapted scratch reproductions and added web probes: **27/27 passed**.
> - Import/startup tests: **8/8 passed**, including three shared/moving-destination scenarios.
> - Store regression matrix: **1/1 passed**, covering 18 context/enrollment combinations and stale-revision rejection.
> - Concurrent key writes: **16/16 succeeded and retained**.
> - Clippy with warnings denied, formatting and diff whitespace checks passed.
> - Deleted **2.3 GiB** of scratch build output; sources and logs remain in `$SCRATCH/udpi-astra-m1b5/`.
>
> **Limits:** No external network requests, real SSH, inference, registry traffic, live discovery/checks, deployment, migration or push. Browser QA was not repeated. I read **nothing under `~/.codex`, `~/.pi`, `~/.ssh` or `~/.dsh`**, and no real credential, cookie or key material.
>
> M4 must retain full catalog validation for suggestions. The documented scheduler crash window remains unchanged.
>
> **Final repository state:** `git status --porcelain=v1` empty; branch `main`; HEAD `c70f2646466fb74f6667a6612be27301f568a92b`. Repository unchanged.

## Summary of the M1-B series

| Round | Reviewed | Outcome | Answer |
|---|---|---|---|
| M1-B | `a965212..1f1375d` | 6 Important, 3 Minor | `41f126c` |
| M1-B2 | `1f1375d..41f126c` | 3 Important, 1 Minor (two partial fixes) | `e25492a` |
| M1-B3 | `41f126c..e25492a` | 1 Important, 2 Minor (edit-away/edit-back, origins, cancellation) | `d2e8888` |
| M1-B4 | `e25492a..d2e8888` | 1 Important, 1 Minor (import enrollment, cancelled fetch) | `c70f264` |
| M1-B5 | `d2e8888..c70f264` | **Accepted** | — |

Lesson carried into M2: state that binds trust to a context (host keys,
identities, custom commands) must be reconciled at the lowest common write
point, here `Store::save_catalog`, so that every route that saves a catalog
applies it. Cancellation and concurrent edits need explicit tests that
fail before the fix.
