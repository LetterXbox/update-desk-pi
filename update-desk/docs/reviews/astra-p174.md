# GPT-6 Astra review P174: Task 27 Part D2a, fixes for review P173

- **Review:** GPT-6 Astra, round P174 (2026-11-03), in its own worktree,
  of `git diff e647988..8f86e23`: the fixes for review P173 of PLAN M8
  Task 27 Part D2a. They remove the two-rename fallback; a probe now
  refuses a file system without `RENAME_EXCHANGE` or `RENAME_NOREPLACE`,
  and each path takes one rename. They add retire-before-delete, a
  discard that checks every destination, queue-time and serialized-size
  charging, and the owner's recovery steps for the uncertain state.
  Part D2b, Part E, Tasks 27b and 28 and the open owner question on
  systemd 257's own targets were out of scope. Code read only; the
  reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with five findings (P174-C1 to C5)
  and non-blocking notes. The single-rename approach was found sound,
  and P173-C1, C3, C5, C6 and C7 closed. No private operational material
  was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`8f86e23`.

---

## Part 1 — Review text (P174)

> **CHANGES REQUIRED**
>
> The single-rename approach is sound in principle; restoring the fallback is unnecessary. By source inspection, P173-C1, C3, C5, C6 and C7 are closed. C4’s backup-walker case is fixed, but deletion has the same allocation problem. C2 and C8 remain partially open.
>
> 1. **P174-C1 — High — Copy ownership becomes durable before the copy’s creation does.**
>
>    References: update-desk/crates/ud-root/src/paths.rs:1953, update-desk/crates/ud-root/src/paths.rs:1958, update-desk/crates/ud-root/src/paths.rs:1441, update-desk/crates/ud-root/src/paths.rs:1894.
>
>    `build_copies` durably records each copy’s inode before syncing its top or parent directory. With the backup directory and destination on different filesystems, a power cut immediately after the second `staged` write can preserve the ownership record while losing the copy’s creation. An unrelated entry subsequently created at that sibling name can reuse the freed inode. `survey` then accepts it as `Now::Copy`, and restore or discard deletes it.
>
>    The retirement protocol protects wrapper-initiated deletion, but does not close this other way for a record to outlive its inode.
>
>    **Suggested fix:** Make the created top and its directory entry durable before publishing inode ownership. Until then, retain the name-only record that refuses an occupied name. Add failure coverage at this boundary and a VM power-cut case with separate filesystems.
>
> 2. **P174-C2 — High — Recursive deletion still permits excessive aggregate allocation.**
>
>    References: update-desk/crates/ud-root/src/paths.rs:1727, update-desk/crates/ud-root/src/paths.rs:1728, update-desk/crates/ud-root/src/paths.rs:1390.
>
>    Every `remove_tree` recursion receives a fresh `MAX_PATH_ENTRIES` allowance. Ancestor listings remain allocated while the lexically first child directory is processed.
>
>    A small backed-up directory can grow during the update into a deep tree with many long-named siblings at every level. Restore exchanges that tree aside without requiring it to fit the backup budget. Discard then retains millions of queued names, potentially consuming gigabytes before reaching the depth bound. The new `Walk` accounting does not apply here.
>
>    **Suggested fix:** Give deletion a shared entry and queued-memory budget, or use bounded traversal. Add a nested-wide-tree discard regression after restoring a small original tree. Preserve the retiring record when the bound stops deletion.
>
> 3. **P174-C3 — Medium — Probe cleanup deletes names without establishing ownership.**
>
>    References: update-desk/crates/ud-root/src/paths.rs:851, update-desk/crates/ud-root/src/paths.rs:874, update-desk/crates/ud-root/src/paths.rs:876.
>
>    The probe checks all three names initially, but retains no identities and unconditionally unlinks all three afterward.
>
>    For example, a concurrent root process creates `.ud-probe-run-1-c` after the initial checks. The probe’s `NOREPLACE` rename correctly fails with `EEXIST`, but cleanup then deletes that unrelated file. Replacements of `-a` or `-b` can likewise be moved or deleted without detection. This regresses P172-C1’s ownership protection and exceeds the documented check-to-unlink race: `-c` was never owned or identity-checked.
>
>    **Suggested fix:** Retain descriptors and identities for created entries, validate the probe transitions, and clean only entries proven to belong to this invocation. Preserve unknown occupants. Add races involving `-c` and replacement of either created probe entry.
>
> 4. **P174-C4 — Medium — Probe-name collisions through ancestors remain accepted.**
>
>    References: update-desk/crates/ud-root/src/paths.rs:802, update-desk/crates/ud-root/src/paths.rs:1078, update-desk/crates/ud-root/src/paths.rs:1090, update-desk/docs/DESIGN.md:7964.
>
>    Only the destination’s last component is checked against `.ud-probe-`; collision checking includes destinations and siblings, but not probe names.
>
>    Back up `/opt/.ud-probe-run-1-a/child` while its parent is absent, together with `/opt/app`. Both are accepted. The update creates the first path and changes the second. Restore now refuses its `/opt` probe because `.ud-probe-run-1-a` is a real parent directory of another selected destination. The documented claim that no path and probe name meet is therefore false.
>
>    **Suggested fix:** Include probe names in ancestor/equality collision checks, or reserve the prefix in every relevant path component. Apply the rule consistently when accepting and reading manifests. Add the absent-parent-then-created regression.
>
> 5. **P174-C5 — Medium — Owner recovery checks for exclusion but does not maintain it.**
>
>    References: update-desk/docs/DESIGN.md:8093, update-desk/docs/DESIGN.md:8098, update-desk/docs/DESIGN.md:8100; update-desk/crates/ud-root/src/backup.rs:422.
>
>    Observing that the lock is free and no request is active does not prevent a request starting during recovery. In particular, after the owner removes `restore.json`, another restore can proceed before quarantine is established. The procedure also syncs only the record directory, allowing manual namespace repairs to remain non-durable when their recovery evidence is discarded.
>
>    **Suggested fix:** Require exclusion throughout recovery: prevent new admissions and hold the existing backup lock while inspecting and repairing the run. Sync repaired files and affected directories before removing the record, and establish failed/quarantined state before releasing exclusion. P173-C8’s required concurrent-request exclusion and durable reconciliation are not yet complete.
>
> Non-blocking notes:
>
> - The remaining application renames have immediate before/after identity checks. Reconciliation performs no rename and syncs the parent before clearing the journal. Retirement correctly refuses present retiring entries and syncs absent ones before dropping their records.
> - Repeated discard verification closes P173-C1. Changed-path tracking no longer removes previously recorded effects. Backup traversal now reserves queued entries, and serialized-size accounting includes escaping.
> - DESIGN’s active restore-fallback instructions are rewritten. Remaining restore-fallback mentions describe its removal; unrelated credential-fallback text is unaffected.
> - Tests cover the principal revised flows, but omit the cases above. Hook access remains feature gated, and limits are clamped. Reported test results and release-binary exclusion were not independently verified.
> - The documented VM checks remain necessary, especially real power loss, probe residue, retirement retries, non-root ownership, ACLs, capabilities and security labels.
> - I found no additional D1 regression or private operational material in the scoped diff. The excluded decisions, accepted parts and systemd question were not reopened.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5)

All five findings and the notes are accepted. The single-rename design is
unchanged; each fix narrows one step around it. The systemd 257 rule is
unchanged and still awaits the owner.

| Finding | Response | Where |
|---|---|---|
| P174-C1 Copy ownership becomes durable before the copy's creation does | Each copy's top entry and each affected parent directory are synced before the second `staged` write records the copy's inode. Until that write the record names the copy by name only, and an occupied name is then refused as `staging_entry`, never deleted. The parent sync is a new hook step, `restore-parent-sync staged`. Test `a_copys_inode_is_recorded_only_once_it_is_durable`: a sync fault leaves the name-only record, the next restore refuses the copy and leaves it in place, and once the owner removes it the restore succeeds. | `ud-root/src/paths.rs`, `ud-root/src/hooks.rs`, tests |
| P174-C2 Recursive deletion still permits excessive aggregate allocation | `remove_tree` now has one shared allowance for the whole removal: 100 000 entries, 40 MiB of names and 128 levels. Names are charged when they are queued, as in the backup walk. A removal the bound stops is refused with the new `removal_limit`, naming the directory, and is left partly done. Its record stays *retiring*, so the next request refuses the entry as `staging_entry`; DESIGN says the owner removes it. Test `a_removal_has_one_bound`: a small tree is replaced by a nested wide tree, restored, and a discard under a 50-entry limit stops partway. | `ud-root/src/paths.rs`, `ud-root-proto/src/reply.rs`, `docs/DESIGN.md`, tests |
| P174-C3 Probe cleanup deletes names without establishing ownership | The probe keeps its two files open and records their inodes. After the exchange, `-a` and `-b` must hold each other's file; after the `RENAME_NOREPLACE` rename, `-c` must hold the moved one. Cleanup removes a name only while it still holds one of those two files, compared just before each unlink. An `EEXIST` on `-c`, or any unknown occupant, is refused as `staging_entry` and kept. New hooks `occupy-probe` and `swap-probe`. Test `the_probe_touches_only_its_own_entries` covers a concurrent `-c` and a replaced `-a`. | `ud-root/src/paths.rs`, `ud-root/src/hooks.rs`, tests |
| P174-C4 Probe-name collisions through ancestors remain accepted | `.ud-probe-` is reserved in every component by the shared rule, `ud_root_proto::paths::PROBE_PREFIX`. The wrapper's backup, the restore's manifest check (a manifest naming such a path is `backup_unusable`), card validation and the desk's signer (`backup_path_refusal`) all apply it. DESIGN's earlier claim is corrected. Test `probe_names_are_reserved_in_every_component` refuses `/opt/.ud-probe-run-1-a/child` at backup and at restore; the proto and `ud-core` refusal tests gain the prefix. | `ud-root-proto/src/paths.rs`, `ud-root/src/paths.rs`, `ud-core/src/machine.rs`, `ud-adapters/src/root.rs`, `docs/DESIGN.md`, tests |
| P174-C5 Owner recovery checks for exclusion but does not maintain it | DESIGN's *Owner recovery* now has six steps. (1) The item is already uncertain and quarantined, so the desk admits no new request for it (wiring that is Task 28's). (2) The owner holds the backup lock throughout, for example `flock -n /var/lib/update-desk/backup.lock sh`. (3) Inspect and repair the paths, keeping unknown entries elsewhere. (4) Sync the repaired files and every affected directory. (5) Remove `restore.json` and sync its directory. (6) Release the lock. The code was checked: `backup`, both `restore` kinds and `discard-replaced` take that lock without waiting and refuse as `apt_locked`; no other verb touches a sibling, the restore record or the backup tree. | `docs/DESIGN.md` |

### Notes

- **Designer's calls:**
  - each copy and its parent are made durable before the copy's inode is recorded;
  - one bound covers a whole removal; a stopped removal is `removal_limit`, left retiring for the owner;
  - the probe holds its files open and works by inode;
  - `.ud-probe-` is reserved in every component, including names found while walking inside a backed-up tree. That is stricter than the finding asked, and harmless, because probes are only made in a path's parent;
  - owner recovery runs under the backup lock.
- **One test change:** `path_durability_faults` now arms `restore-parent-sync rename` instead of the bare stage name. The bare name also hits the new pre-record sync, so the test failed before reaching the rename it exercises. It tests the same step as before; no assertion changed.
- **New residuals:**
  - a replaced entry larger than one removal's bound is left partly removed, retiring, for the owner;
  - a probe name compared just before its unlink could be swapped in between, but only by a root process.
  All earlier residuals stand.
- **VM stage** gains a power cut across separate file systems between a copy's sync and its inode record.
- PLAN Task 27 gains a P174 note.

### Verification

On the build host:
- fmt clean;
- `cargo clippy --locked --workspace --all-targets -- -D warnings` clean, after touching the sources so it re-checked all twelve crates;
- `ud-root`'s clippy without test hooks clean;
- `cargo test --locked --workspace --no-fail-fast`: 1704 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 176 root-ns tests ran through `bwrap` and passed, none skipped (172 plus four new).

The `crt-static` release build of `ud-root`, rebuilt after these changes, contains none of the test-hook strings, `swap-probe` and `occupy-probe` included; only the two control strings match. A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
