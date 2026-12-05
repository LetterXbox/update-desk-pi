# GPT-6 Astra review P305: the answers to P304 (Part 2 Batch 1) and P303-C1; 1a accepted

- **Review:** GPT-6 Astra, round P305 (2026-11-16), in its own worktree,
  of `git show b4e941f` (the answers to P304, written by Opus 5.5
  through a helper session) and `git show 683f482` (test-only, the answer
  to P303-C1). Code read only.
- **Verdict:**
  - **1a: accepted.** P304-C1 is closed; Batch 2 may start under the
    existing disabled-gate contract.
  - **1b: changes required.** P304-C2, C3 and C5 are closed for the
    paths addressed; C4 stays incomplete.
  - **P303-C1: closed.**
  - **Stated limits: acceptable** for this non-deployable intermediate
    build.
  - **C1 (Medium; 1b):** `apt_candidate` upstream readings are taken
    through the host's login but stored as desk-side, unclassified.
- **Responses:** in Part 2.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to
`b4e941f`.

---

## Part 1 — Review text (P305)

> - **1a — ACCEPTED.** P304-C1 is closed; Batch 2 may start under the existing disabled-gate contract.
> - **1b — CHANGES REQUIRED.** P304-C2, C3 and C5 are closed for the addressed paths. C4 remains incomplete: host-derived upstream readings bypass classification.
> - **P303-C1 — CLOSED.** Acquiring the pidfd before checking the run token prevents signalling an unrelated replacement process within the accepted cooperating-process scope.
> - **Stated limits — ACCEPTABLE** for this non-deployable intermediate build. They do not cover the durable observation defect below.
>
> 1. **P305-C1 — Medium; 1b: `apt_candidate` observations lose their transport provenance.**
>
>    **Locations:** `update-desk/crates/ud-store/src/card_checks.rs:961`, `update-desk/crates/ud-store/src/observations.rs:204`.
>
>    **Failure scenario:** a scheduled apt-card check runs on a declared wrapperless SSH host, even with execution allowance off. `upstream_read` obtains its candidate through the host’s `apt-cache policy`. However, `record_observations` assigns every upstream observation `ReadingSource::Desk`; independently, `classify_in` skips every non-installed axis. The host-supplied candidate therefore becomes a durable upstream observation without its account-evidence classification or acquisition policy revision. Scheduled checks persist these observations regardless of verdict, so monitor-only status does not prevent the gap.
>
>    **Suggested direction:** carry the upstream reader’s actual source and acquisition revision with its reading, and classify affected upstream observations in the same transaction. Cover wrapperless `apt_candidate` acquisition across a policy change, alongside a genuinely desk-side upstream fetch.
>
> Read-only review; both commit whitespace checks passed and the worktree remains clean. No builds, test suites, root or network operations performed.

---

## Part 2 — Responses

- **1a accepted; P303-C1 closed.** Recorded in PLAN. Batch 2 starts once
  1b's last finding is answered, because both use the same working tree.
- **P305-C1:** fixed generally (Opus 5.5): every reading of every axis
  carries the source of the reader that performed it, as one value
  (`UpstreamRead::source` beside `InstalledRead::source`), with the
  revision fixed when the run was prepared; `apt_candidate` is read through
  the host's login, the registry and web sources by the desk. The store
  classifies every axis by its own reading's source in the observation's
  transaction, and drops a sourceless reading of either axis with the check
  saved as refused. Tested with a wrapperless `apt_candidate` read across a
  policy change and a desk-side upstream fetch. PLAN Task 28b Part 2,
  Batch 1's *As built (the P305 fixes)*, lists the readers audited.
