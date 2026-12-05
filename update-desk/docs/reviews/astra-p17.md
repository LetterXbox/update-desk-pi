# GPT-6 Astra review P17: findings and responses

- **Review:** GPT-6 Astra, round P17 (2026-10-26), of PLAN Task 11 part 1
  (frozen-plan executor and verification) and the P16 fixes, range
  `d771a08..0dd8787`, in its own worktree.
- **Verdict:** changes required: 8 Important (C1–C8). No Critical or
  Minor findings. P16-C1 to C8 resolved.
- **Responses:** Opus 5.5, in the commit that adds this file. Task 11
  parts 2–3 and Task 12 (`0dd8787..2b3d533`) were committed before these
  fixes and go to the next round with them.

Part 1 reproduces the review text. A link to the reviewer's scratch is
removed; nothing else is changed.

---

## Part 1 — Review text (P17)

> **P17: changes required — Critical: 0 / Important: 8 / Minor: 0.**
>
> Reviewed `d771a08..0dd8787`, at `0dd8787f86241c8f861f9da397de78bdb8e7edd9`.
>
> **P16 dispositions**
>
> - **P16-C1 — Resolved.** Conflicting inserts and replacements of batches/items are blocked.
> - **P16-C2 — Resolved by narrowing scope.** Custom effect sets must contain only their own record, with a collateral-listing identity included in the attested configuration.
> - **P16-C3 — Resolved by withdrawing pip approval.**
> - **P16-C4 — Resolved by the own-record restriction.**
> - **P16-C5 — Resolved.** Approval deduplicates membership holds while rejecting duplicate update items.
> - **P16-C6 — Resolved.** Nested snapshot types reject unknown fields.
> - **P16-C7 — Resolved.** Shared readiness requires one supported npm step.
> - **P16-C8 — Resolved.** Both added regression cases detect removal of their respective safeguards.
>
> **P17 findings**
>
> 1. **P17-C1 — Important — Dispatch can occur after approval expires while waiting for SQLite.**  
>    `update-desk/crates/ud-exec/src/lib.rs:447`  
>    `update-desk/crates/ud-store/src/exec.rs:388`
>
>    The caller samples `now()` before `begin_dispatch` acquires its write transaction. Expiry and clock-regression checks subsequently use that potentially stale timestamp.
>
>    **Evidence:** `review_expiry_while_dispatch_waits_for_sqlite_writer` held SQLite’s writer lock and advanced the test clock beyond approval expiry before releasing it. The installer ran once and the batch returned `completed`.
>
>    **Suggested fix:** Sample the clock after acquiring the transaction, immediately before making the dispatch decision. Test expiry and backward-clock changes during lock contention.
>
> 2. **P17-C2 — Important — The dispatch transaction does not enforce resource or claim ownership.**  
>    `update-desk/crates/ud-store/src/exec.rs:396`
>
>    Dispatch checks item state but never verifies the required resource holds, the caller’s claim identity, or lease validity. Updating whichever holds happen to exist does not establish ownership.
>
>    **Evidence:** `review_dispatch_requires_resource_holds` successfully dispatched after all holds were released. `review_expired_claim_cannot_dispatch` successfully dispatched after the claim’s lease expired.
>
>    **Suggested fix:** Require the expected claim token and validate its lease and every snapshot-required hold in the dispatch transaction. Reject missing, released, quarantined or differently owned holds.
>
> 3. **P17-C3 — Important — Lost state comparisons still cause releases and successful completion reports.**  
>    `update-desk/crates/ud-exec/src/lib.rs:655`  
>    `update-desk/crates/ud-exec/src/lib.rs:504`
>
>    Recovery uses previously enumerated states, ignores failed transitions, and releases holds anyway. The live executor similarly ignores failed transitions and returns locally computed outcomes.
>
>    **Evidence:** In a deterministic two-connection interleaving, recovery enumerated an item as `ready`; another connection dispatched it while recovery awaited a different item’s probe. Recovery then lost its comparison but released the dispatched item’s hold. A second reproduction returned `completed` while the stored item remained `needs_decision` with quarantined resources.
>
>    **Suggested fix:** Make successful ownership/state comparisons prerequisites for subsequent effects. Couple recovery transitions and hold changes transactionally, prevent recovery from overlapping active execution, and derive completion from persisted verified states.
>
> 4. **P17-C4 — Important — Recovery misses crash windows outside its selected item states.**  
>    `update-desk/crates/ud-store/src/exec.rs:624`  
>    `update-desk/crates/ud-exec/src/lib.rs:667`
>
>    Recovery visits only six intermediate states. It misses a crash immediately after the batch becomes `running`, pending items remaining behind an interrupted item, and terminal items whose hold release or batch finalization was interrupted. Repeating recovery cannot repair these omissions.
>
>    **Evidence:** `review_recover_running_pending_batch` left the batch permanently `running`. `review_recover_terminal_item_leaked_hold` left a verified item’s resource held and its batch unfinished.
>
>    **Suggested fix:** Reconcile running batches and active holds independently of the intermediate-item scan. Give interrupted pending items an explicit disposition, repair eligible terminal-item releases without touching quarantine, and finalize batches idempotently.
>
> 5. **P17-C5 — Important — Signal termination releases resources despite surviving children.**  
>    `update-desk/crates/ud-exec/src/lib.rs:462`  
>    `update-desk/crates/ud-store/src/exec.rs:484`
>
>    `CmdOutput.code == None` means signal termination, but it enters `finish_dispatch`, becomes `step_failed`, and releases holds. This does not establish that descendants stopped.
>
>    **Evidence:** A synthetic installer spawned a child with detached output, then killed itself with SIGKILL. The executor returned `step_failed` with no active holds. The child subsequently wrote its completion marker.
>
>    **Suggested fix:** Classify signal termination as uncertain and quarantine its resources. Keep “definitely never spawned” failures distinct from post-spawn termination.
>
> 6. **P17-C6 — Important — Dispatch history repeats the replacement loophole fixed for approvals.**  
>    `update-desk/crates/ud-store/src/migrations/0010_executor.sql:55`
>
>    The deletion trigger does not prevent `INSERT OR REPLACE` when recursive triggers are disabled. Dispatch identity columns are also mutable through ordinary UPDATE.
>
>    **Evidence:** With foreign keys enabled and all triggers intact, replacement of a dispatch row returned `Ok(1)` and changed the original step’s dispatch count from one to zero.
>
>    **Suggested fix:** Add conflicting-insert guards covering dispatch ID and step ID, and prohibit updates to dispatch identity. Test REPLACE, UPDATE and UPSERT. This finding concerns the promised storage invariant; it does not demonstrate an exposed remote SQL interface.
>
> 7. **P17-C7 — Important — Frozen verification results are published under a changed current probe.**  
>    `update-desk/crates/ud-exec/src/lib.rs:310`
>
>    Verification executes the frozen probe, then creates a check under the *current* catalog. `append_observation` assigns that catalog’s probe revision without checking that it matches the executed probe.
>
>    **Evidence:** After changing the catalog’s installed reader, the frozen reader’s result was published as `Verified` with `catalog_rev: 2` and `probe_rev: 2`. The current reader had never run.
>
>    **Suggested fix:** Preserve the executed probe’s provenance. Publish into current inventory only after establishing an exact compatible probe/destination match; otherwise retain the batch-specific verification event.
>
> 8. **P17-C8 — Important — Migration makes existing Task 10 snapshot hashes fail.**  
>    `update-desk/crates/ud-core/src/plan.rs:196`  
>    `update-desk/crates/ud-store/src/batches.rs:198`
>
>    Old snapshots omit `ssh_user`, `ssh_host` and `ssh_port`. Deserialization supplies `None`, but reserialization includes three new null fields, changing the canonical hash even for local approvals. Migration 0010 does not address this encoding change.
>
>    **Evidence:** A reconstructed version-9 database with legacy snapshot encoding migrated its item to `pending`, but `load_snapshot` returned `Corrupt("snapshot hash mismatch")`.
>
>    **Suggested fix:** Preserve legacy canonical encoding or introduce explicit versioned snapshot decoding and hashing. Do not silently rewrite approved content or its authorization hash.
>
> **Satisfactory findings**
>
> - Normal concurrent execution claims a batch once, and conflicting batches serialize on resource holds.
> - Supported local execution uses frozen destinations, argv and environments.
> - Existing expiry, Stop, clock-regression, artifact-hash and independent-version checks have effective regression tests.
> - All nine tested transport-error variants received their intended classification. Timeout, overflow, connection/I/O loss, host-key failure and authentication failure retained quarantine.
> - Normal release paths exclude quarantined holds. Version observations, batch termination and restart do not lift established quarantine.
> - Zero exit alone does not establish installation; version mismatch prevents completion.
>
> **Verification**
>
> All builds used the permitted scratch directory, `--offline --locked -j 4`.
>
> - `cargo test -p ud-core -p ud-store -p ud-exec -p ud-sched`: **197 passed, 1 ignored**.
> - `cargo test -p ud-adapters --test render`: **25 passed**.
> - Independent `reviewer_p17` tests: **1 passed, 11 failed**, reproducing the eight findings above.
> - Eight mutations: **all detected**, including both P16-C8 safeguards.
> - Scoped clippy with `--all-targets -- -D warnings`, formatting and `git diff --check`: **passed**.
>
>
> No timing flake was observed. Several supplied tests require waiting events after fixed 100–150 ms delays; explicit synchronization would make those assertions more reliable.
>
> No network, real SSH, package-manager execution, model calls or prohibited-path reads were performed. Network-dependent suites were excluded. Quiescence/owner lifts and unpinned execution remain outside this range. SSH execution was not certified: supported rendering currently refuses it, and the existing SSH command builder expands remote login `HOME` rather than the frozen environment’s value.
>
> **Final integrity:** branch `t3/review-executor-dispatch-recovery`; HEAD `0dd8787f86241c8f861f9da397de78bdb8e7edd9`; clean status, empty staged and unstaged diffs. No commits, pushes or tracked-file modifications.

---

## Part 2 — Response matrix

The reviewer's reproductions are adapted in `crates/ud-exec/tests/p17.rs`.

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P17-C1 | Dispatch after expiry while waiting for SQLite | `begin_dispatch` takes the clock instead of a time and reads it after the `IMMEDIATE` transaction holds the write lock; expiry, Stop, the clock check and the high-water mark all use that time, which is returned. | `dispatch_reads_the_clock_inside_its_transaction` (the clock observes the write lock held; time moved past expiry is refused). | Resolved |
| P17-C2 | No claim, lease or hold check at dispatch | `begin_dispatch` takes a `DispatchRequest` with the claim and every resource the item declares. It refuses another claim (`LostClaim`), a lapsed lease (`LeaseExpired`) and any resource not `held` by this item (`MissingHold`). A lapsed lease is no longer renewed. The executor renews its lease during preflight and the unpinned pre-checks too. | `dispatch_requires_claim_lease_and_holds`. | Resolved |
| P17-C3 | Lost compare-and-sets still released holds and reported success | Every executor and recovery transition is checked; a lost one ends the item with `ExecError::LostItem` and nothing further. `settle_item` moves an item and releases its holds in one transaction, only if the item was still in the expected state. `finish_dispatch` records the exit once but moves the item and releases holds only if it is still `dispatched` (otherwise a `late_exit` event). `run_batch` derives the outcome from stored item states. Recovery runs before serving under the state directory lock; its stale rows are now harmless. | `recovery_stale_row_cannot_release_running_step`, `live_worker_reports_lost_item_not_completion`. | Resolved |
| P17-C4 | Recovery missed crash windows | After the in-flight scan, recovery moves `pending` items of `running` batches to `not_started` (*the executor stopped before this item started*), releases `held` holds of items that can no longer run anything (quarantine untouched), and finalizes every `running` batch whose items are all final. It is idempotent. | `recover_running_batch_with_pending_items` (and a second run changes nothing), `recover_repairs_interrupted_release_and_finalization`, `recover_never_releases_quarantine`. | Resolved |
| P17-C5 | Signal death released resources | A step without an exit code is `uncertain` with quarantine, kept separate from "did not start". `finish_dispatch` refuses a missing exit code without a did-not-start note. | `signal_death_quarantines` (the reviewer's surviving-child fixture), `finish_dispatch_refuses_a_bare_signal_exit`. | Resolved |
| P17-C6 | Dispatch history replaceable | Migration 0012 guards dispatches (colliding insert on `dispatch_id` or `step_id`, identity immutable, exit recorded once), resource holds (colliding insert, no delete, identity and set quarantine generation immutable, `released` final, no `quarantined → held`), quarantine generations (no replace, delete or decrease; the store now updates before inserting), and makes advisories, lift claims and item events refuse colliding inserts; item events are also never changed or deleted. | `executor_history_is_append_only` (REPLACE, UPSERT, UPDATE and DELETE on each table), `quarantine_generation_increases`. | Resolved |
| P17-C7 | Frozen result published under a changed probe | Verification publishes only when the record's current installed probe revision equals the snapshot's frozen `probe_rev`, checked before the check starts and again by `append_observation_for_probe` against the check's own catalog revision. The probe revision covers the destination. Otherwise the result stays the batch's event. | `verification_published_only_under_its_frozen_probe` (published when unchanged; not after the probe changes). | Resolved |
| P17-C8 | Task 10 snapshot hashes broke | `ssh_user`, `ssh_host` and `ssh_port` are omitted when absent, so local destinations encode exactly as before and old hashes verify. The round-trip check stays: a snapshot stored with explicit nulls (only possible between `0dd8787` and this fix, never released) would fail to load, which is the safe direction. | `legacy_destination_encoding_keeps_its_hash`, `task10_snapshot_survives_migration` (version-9 database). | Resolved |

The reviewer's note on SSH execution is recorded in DESIGN 5.2: before
SSH execution is enabled, the SSH command builder must use the frozen
environment's `HOME`, not the remote login's.

**Mutation checks.** Each of 12 safeguards was reverted on its own and
its regression test re-run: 10 were detected. The two survivors each have
a second guard: ignoring a lost `finish_dispatch` is still caught by the
next compare-and-set, and dropping the executor's probe-revision
pre-check is still caught by `append_observation_for_probe`. Removing both
C7 guards together is detected.

**Verification.** `cargo test --workspace`: 435 passed, 2 ignored (421 before, plus 14 in `p17.rs`).
`cargo clippy --workspace --all-targets -- -D warnings` and
`cargo fmt --check` clean.
