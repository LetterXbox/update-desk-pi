# GPT-6 Astra review P170: Task 27 Part D1, fixes for review P169

- **Review:** GPT-6 Astra, round P170 (2026-11-02), in its own worktree,
  of `git diff 8ac4e47..486646a`: the fixes for review P169 of PLAN M8
  Task 27 Part D1. With them, every backup syncs every directory level
  under the lock. The backup also writes an intent record before its
  manifest rename, `status` reconciles it, and the desk keeps an
  unconfirmed set pending. Part D2, Part E, Tasks 27b and 28 and the open
  owner question on systemd 257's own targets were out of scope. Code
  read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with one finding (P170-C1) and
  non-blocking notes. P169-C1 was found closed. No private operational
  material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`486646a`.

---

## Part 1 — Review text (P170)

> **CHANGES REQUIRED**
>
> P169-C1 is closed on code review. P169-C2’s intent record repairs the rename/crash gap, but the new missing-outcome handling leaves a recovery defect.
>
> 1. **P170-C1 — Medium: an unreadable outcome is treated as proof that the manifest was unchanged.**
>
>    References: update-desk/crates/ud-root/src/state.rs:280, update-desk/crates/ud-root/src/state.rs:347, update-desk/crates/ud-root/src/lib.rs:388, update-desk/crates/ud-root/src/lib.rs:415, update-desk/crates/ud-adapters/src/root.rs:216, update-desk/crates/ud-adapters/src/root.rs:265.
>
>    `read_outcome` returns `None` for absence, open/read failures, oversized records and invalid records. The desk’s new `after_backup` path interprets all of these as “nothing was renamed” and returns the prior set without retaining a pending request.
>
>    **Failure scenario:** the desk holds manifest A. A coverage extension commits B and persists its confirmed outcome. The first outcome read in `status` encounters a transient I/O error. Even if `reconcile_backup`’s second read succeeds, it finds a confirmed report and returns `None`, leaving the reply’s original missing outcome unchanged. The desk therefore retains A. Subsequent backup or restore requests name A and receive `manifest_changed`, blocking the normal recovery flow despite B and its valid report being available.
>
>    **Suggested fix:** distinguish genuine absence from unreadable or invalid outcome records. For backup status, propagate an unreadable record as a status-level error or explicit unresolved state; do not synthesize an ordinary backup `io` refusal, which also means unchanged to the desk. Return the authoritative outcome read under the request lock, including an already-confirmed report. Add regression coverage for a failed first read followed by a successful confirmed read, and for persistently unreadable outcomes.
>
> Non-blocking notes:
>
> - **Directory durability:** locking now precedes directory creation and synchronization. Existing upper directories and run entries receive the missing parent syncs. The retry tests cover the P169-C1 failure sequence. References: update-desk/crates/ud-root/src/backup.rs:357, update-desk/crates/ud-root/src/backup.rs:928, update-desk/crates/ud-root/tests/root_ns.rs:8046.
> - **Crash ordering:** before a durable intent, no manifest rename occurs. After intent persistence, interruption leaves enough information to distinguish the requested manifest, the prior manifest and an unexpected manifest. Reconciliation syncs a surviving requested manifest before confirming it. Interruption while replacing the resolved outcome leaves either the intent to reconcile again or the resolved answer. I found no additional crash-ordering defect in these paths.
> - **Binding and locks:** reconciliation uses the stored request’s run, item, key and `prev`; it does not adopt an arbitrary host digest. The pending set preserves prior coverage and blocks upgrade, install, repair, backup and restore. The nonblocking backup-lock acquisition introduces no deadlock with the restore hold. Other verbs’ valid outcomes do not enter reconciliation.
> - **Tests:** the new cases cover directory retries, worker abortion after rename, simulated rename loss, lock contention, stable resolved answers and a removal-only restore through the wrapper. `manifest-intent` is not exercised by the failure loops, and there is no crash injection during reconciliation’s outcome replacement. Add these cases, including outcome-write/sync failures. References: update-desk/crates/ud-root/tests/root_ns.rs:7912, update-desk/crates/ud-root/tests/root_ns.rs:8100, update-desk/crates/ud-root/src/lib.rs:427.
> - **Hooks and documentation:** hook execution remains feature-gated, including `abort`. DESIGN substantially matches the implementation apart from the missing-outcome assumption above. Update the stale “Only the step writes it” comment at update-desk/crates/ud-root/src/state.rs:334 and the old confirmation description at update-desk/crates/ud-root/tests/root_ns.rs:7897.
> - **VM stage:** retain the real-apt removal-only and global-purge cases, plus real filesystem power cuts around intent, rename, final outcome and reconciliation. Stub tests do not establish those results. I did not independently verify the author’s reported test or release-binary results.
> - I found no other blocking regression or private operational material in the reviewed diff.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5)

The finding and the notes are accepted. The systemd 257 rule is unchanged
and still awaits the owner.

| Finding | Response | Where |
|---|---|---|
| P170-C1 An unreadable outcome read as "unchanged" | `read_outcome` now tells absence from failure. It returns none only when the outcome file does not exist. A file that isn't regular, an open or read failure, an oversized record or an invalid record is an `io` error naming the file. `status` and `cancel` pass that error on, so the call itself fails, for every verb: a failed status means "unknown, ask again". `status` reads the outcome once, under the request lock, and its reply always carries that read. For an ended backup, the outcome is reconciled first. A resolved answer is reported only after it is stored; if the store fails, the stored outcome stands and the next `status` reconciles again. On the desk, `after_backup` and `reconcile` take the `status` call's result, not a bare outcome. A failed call, or a request not yet ended, is the new `SignError::Unresolved`: an in-flight backup stays unresolved and a pending set stays pending. Only an ended, stopped, interrupted or cancelled request with no outcome file at all means nothing was renamed. Tests: `an_unreadable_outcome_fails_status` uses a test hook that fails the outcome read once or always. A read that fails once fails that status, and the next one returns the confirmed manifest. A read that always fails, or an invalid record, fails every status with `io`, never a backup refusal. A request with no outcome still answers with none. `a_failed_backup_status_concludes_nothing` is the desk side. | `ud-root/src/state.rs`, `lib.rs`, `verify.rs`, `hooks.rs`, `ud-adapters/src/root.rs`, tests |
| Note: `manifest-intent` not in the failure loops | It joins both loops, a first backup and an extension. A failure there is refused and undone, and leaves the manifest unchanged. That one fault on the intent step stands for the record's write and sync failures. | tests |
| Note: no crash during reconciliation | New test-hook stages abort the worker before and after reconciliation stores its answer. `a_crash_during_reconciliation_is_recovered_by_the_next_status`: before the store, the next status reconciles again; after it, the stored answer is returned. | `ud-root/src/hooks.rs`, tests |
| Note: stale comments | The comment in `state.rs` saying only the step writes the outcome, and the test's old confirmation description, are corrected. | `ud-root/src/state.rs`, tests |

### Notes

- **Designer's calls:**
  - an unreadable outcome fails the `status` (and `cancel`) call itself, for every verb, rather than adding a new reply state;
  - `cancel` still stops the unit before it reports that failure.
- The apt hook still refuses as `bad_state` when it cannot read the outcome.
- **VM stage:** unchanged from P169. Astra lists the real-apt removal-only and global-purge cases, and real power cuts around the intent record, the rename, the final outcome and reconciliation.
- PLAN Task 27 gains a P170 note.

### Verification

On the build host:
- fmt clean;
- `cargo clippy --locked --workspace --all-targets -- -D warnings` clean, after touching the sources so it re-checked them;
- `ud-root`'s clippy without test hooks clean;
- `cargo test --locked --workspace --no-fail-fast`: 1664 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 145 root-ns tests ran through `bwrap` and passed, none skipped.

The release build of `ud-root` contains none of the test-hook strings, the new ones included. A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
