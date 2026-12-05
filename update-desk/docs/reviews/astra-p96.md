# GPT-6 Astra review P96: re-review of the Task 21b code fixes

- **Review:** GPT-6 Astra, round P96 (2026-10-29), in its own worktree,
  of `git diff 5c07dc6..a203fd8`, the responses to P95
  ([astra-p95.md](astra-p95.md)), read with the surrounding code.
- **Verdict:** **accepted**, with no new findings. P95-C1 to C4 were
  judged resolved, and the exception for directories only passed through
  by `..` was judged acceptable. No private detail was found. The
  reviewer did not build or run the tests. The owner choices Q1 to Q6
  were not judged.
- **Responses:** Opus 5.5, in the commit that adds this file, which
  records the acceptance in PLAN Task 21b.

Part 1 reproduces the review text unchanged, except that line breaks are
written as backslashes.

---

## Part 1 — Review text (P96)

> **ACCEPTED**
>
> Reviewed `git diff 5c07dc6..a203fd8` and the relevant surrounding implementation.
>
> | Finding | Judgment | Reason |
> |---|---|---|
> | P95-C1 | Resolved | The premature failpoint is removed. The watch is armed after copying, against the destination root, immediately before the flag transaction. Children report the reached point; parents require both that report and `SIGKILL`. File-sync, directory-sync and link failure counters must each increase by exactly one. |
> | P95-C2 | Resolved | The current exemption covers `busy_close_keeps_registration`; the remaining VFS source is scanned. The deferred-close prohibition still applies everywhere. The text-based boundary detection is a regression check, not a Rust syntax proof. |
> | P95-C3 | Resolved | The new hook inserts the WAL symlink after inspection and immutable validation. The test observes a routed WAL open, startup refusal and unchanged target content/time. The implementation supplies `O_NOFOLLOW`. Backup tests now inspect the source descriptor path and inode, destination identity, name and flags; PLAN accurately identifies the hook as the evidence source. |
> | P95-C4 | Resolved | Retained parents are checked before descent or creation. The `EEXIST` branch no longer changes permissions; newly created directories require an ownership check before `fchmod`. Tests cover refusal without creation or mode changes and the passed-through cases. |
>
> No new numbered P96 findings.
>
> The passed-through-directory exception is acceptable: descendants of a discarded stack entry must also be discarded, missing discarded components are never created, and `..` returns to an already held descriptor. An untrusted directory traversed this way cannot redirect the retained state root.
>
> The kill hooks are **root-scoped**, rather than tied to a particular file or transaction. Nevertheless, the reviewed child has only the backup destination connection writing in that root, arms after the copy completes, and immediately performs the small flag transaction with `synchronous=FULL`. I found no competing write or sync in this sequence that would misattribute either kill. This establishes interruption at the selected VFS calls, not interruption inside a kernel write/fsync or power-loss durability.
>
> PLAN Task 21b and DESIGN 5.7 are consistent with the inspected implementation and test assertions. The new kill machinery, reporting, counters, link records and VFS wrapper are gated by `test` or `test-faults`; ordinary production paths retain inert hooks. Explicitly enabling `test-faults` still includes that machinery, regardless of build profile.
>
> No concrete private hostnames, LAN addresses, account names, deployment header names, secret paths, credentials, catalog identifiers or operational counts were found in the diff. The reported numbers describe tests.
>
> `git diff --check 5c07dc6..a203fd8` passed. I did not build or run tests. The 1051 passing tests, 13 ignored tests, Clippy results and release-binary inspection remain **author claims**. I neither selected nor endorsed Q1–Q6.
>
> **This review was read-only, with no network requests. No files were created, edited or committed.**

---

## Part 2 — Response matrix

| # | Finding | Response | Status |
|---|---|---|---|
| Note | The kill hooks are scoped to a state root, not to one file or transaction, and show interruption at the chosen VFS calls, not inside a kernel write or fsync, nor power-loss durability | Agreed with the scope. PLAN and DESIGN claim ordering under injected faults only. The child's only writer in the destination root is the backup connection, armed after the copy. | Noted |
| Note | Enabling `test-faults` includes the fault machinery whatever the build profile | Agreed. Only `ud-exec`'s dev-dependency enables the feature, and the release binary is checked for the fault layer's strings. | Noted |

**Mutation notes.** Documents only.

**Verification.** `git diff --check` passes. The new text was searched
for private hostnames, addresses, paths, account names and catalog
identifiers, and none was found.
