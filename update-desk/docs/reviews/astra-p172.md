# GPT-6 Astra review P172: Task 27 Part D2a, path backup and restore

- **Review:** GPT-6 Astra, round P172 (2026-11-02), in its own worktree,
  of `git diff b4b11be..8eaacdb`: new work for PLAN M8 Task 27 Part D2a.
  That is the wrapper's `backup path`, `restore path` and
  `discard-replaced`, built on D1's layout, manifest, intent record and
  reconciliation, with the refused-path rule shared with the desk. It
  includes the desk signer's covered paths and tests for the P171 notes.
  Part D2b, Part E, user-level paths, Tasks 27b and 28 and the open
  owner question on systemd 257's own targets were out of scope. Code
  read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with eight findings (P172-C1 to C8)
  and non-blocking notes. No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`8eaacdb`.

---

## Part 1 — Review text (P172)

> **CHANGES REQUIRED**
>
> 1. **P172-C1 — High — Restore deletes unowned temporary siblings.**
>
>    References: update-desk/crates/ud-root/src/paths.rs:1488, update-desk/crates/ud-root/src/paths.rs:1373, update-desk/crates/ud-root-proto/src/reply.rs:550.
>
>    Restore unconditionally removes `<name>.ud-restore-<run>` before building, without a record proving that this run created it. A root-owned parent and a run-shaped name do not establish ownership. For example, restoring `/opt/app` deletes an unrelated `/opt/app.ud-restore-run-1`. Both paths can also be selected for the same backup: the overlap checks permit these siblings, and building the first destroys the second destination before the provisional outcome is written.
>
>    **Suggested fix:** Record and verify ownership of staging entries; refuse unknown occupants. Reject collisions between destinations, staging names and replaced names across the entire manifest. Add regressions for an unrelated occupant and two colliding selected paths.
>
> 2. **P172-C2 — High — Recovery can clear the journal before the recovered namespace is durable.**
>
>    References: update-desk/crates/ud-root/src/paths.rs:1051, update-desk/crates/ud-root/src/paths.rs:1061, update-desk/crates/ud-root/src/paths.rs:1075, update-desk/crates/ud-root/src/paths.rs:1082.
>
>    The branches that observe an already-completed exchange, fallback, put or removal do not necessarily sync the destination parent before clearing the journal. Consider a fallback whose second rename succeeds but whose parent sync fails. A retry observes the restored destination and the displaced entry, then durably clears `pending` without retrying that sync. A subsequent power loss can lose the second rename, leaving the destination absent and the displaced entry present, but no pending repair. Another restore then refuses with `replaced_entry`.
>
>    **Suggested fix:** Sync the affected parent before durably acknowledging any completed recovery state, including branches that perform no new rename. Retain the journal if that sync fails. Test recovery after failure of the second rename’s sync and include the subsequent power-cut sequence in VM validation.
>
> 3. **P172-C3 — High — Journal repair publishes surviving copies without verifying their contents.**
>
>    References: update-desk/crates/ud-root/src/paths.rs:1067, update-desk/crates/ud-root/src/paths.rs:1180, update-desk/crates/ud-root/src/paths.rs:1466, update-desk/crates/ud-root/src/paths.rs:1567.
>
>    Recovery identifies the surviving copy only by device and inode. Copies already have their recorded ownership and permissions, so an allowed non-root-owned file beneath a root-owned parent can be modified after a stopped restore without changing its inode.
>
>    After a fallback stops between renames, that owner can alter the sibling copy. `discard-replaced` then repairs the fallback by publishing the altered copy and deletes the displaced entry, without checking the installed contents. `restore path` also publishes it first; its later planning check can refuse only after the destination has changed. Verification of the protected `.file` blobs does not verify this surviving sibling.
>
>    **Suggested fix:** Verify the surviving copy against the manifest before recovery publishes it, protect staging contents against concurrent modification, and verify a repaired destination before discard removes its displaced entry. Add a regression that changes a surviving copy in place between requests.
>
> 4. **P172-C4 — Medium — Recovery mutations are omitted from request outcomes.**
>
>    References: update-desk/crates/ud-root/src/paths.rs:1466, update-desk/crates/ud-root/src/paths.rs:1506, update-desk/crates/ud-root/src/paths.rs:1521, update-desk/crates/ud-root/tests/root_ns.rs:9030.
>
>    Repair runs before the provisional outcome and does not return its changed paths. With a single backed-up path stopped between fallback renames, the next restore installs the copy during repair, subsequently skips that matching destination, and reports `changed=false`, `paths=[]`. A failure after the repair rename can likewise return an unchanged refusal. The existing multi-path test explicitly omits the repaired destination, masking this case.
>
>    Ordinary discard also begins deleting entries without a provisional outcome, so interruption during deletion leaves no corresponding outcome describing that work.
>
>    **Suggested fix:** Include recovery and discard mutations in durable request evidence before they begin. Carry repaired paths through success and error outcomes, and allow an appropriate incomplete discard outcome. Add single-path recovery and interruption-during-discard tests.
>
> 5. **P172-C5 — High — Backup limits are enforced after potentially excessive copying or allocation.**
>
>    References: update-desk/crates/ud-root/src/paths.rs:410, update-desk/crates/ud-root/src/paths.rs:526, update-desk/crates/ud-root/src/paths.rs:754, update-desk/crates/ud-root/src/backup.rs:1036.
>
>    The file-size check uses the initial metadata, but `hash_copy` reads and writes until EOF without a bound. A small eligible file can grow substantially after that check; the wrapper can fill the backup filesystem before detecting the size mismatch. The later refusal does not prevent that exhaustion.
>
>    Similarly, `list_dir` collects an entire directory before the entry budget is applied, and the 48 MiB manifest limit is checked only after all entry metadata and hex-encoded xattrs have accumulated and been serialized. Inputs within the per-entry limits can therefore consume far more memory than the advertised manifest bound.
>
>    **Suggested fix:** Bound reads and writes during copying, stop directory enumeration at the remaining entry allowance, and enforce a cumulative metadata budget during the walk. Exercise growth during copying and oversized directory/metadata inputs with deterministic hooks.
>
> 6. **P172-C6 — Medium — Capacity checks reject valid deduplicated backups.**
>
>    References: update-desk/crates/ud-root/src/paths.rs:754, update-desk/crates/ud-root/src/paths.rs:776, update-desk/docs/DESIGN.md:7848.
>
>    `keep_file` charges the candidate’s full size before determining whether its content is already stored. Two separate, identical 1.5 GiB files require only one 1.5 GiB blob under the documented accounting, but the second is refused because the preliminary calculation reaches 3 GiB. Extending an existing backup with duplicate content has the same problem.
>
>    **Suggested fix:** Determine whether content is already present before charging additional committed bytes, while maintaining a separate bounded staging allowance. Add a near-capacity duplicate-content regression.
>
> 7. **P172-C7 — Medium — Mutation-time inode checks do not enforce the journal’s ownership assumptions.**
>
>    References: update-desk/crates/ud-root/src/paths.rs:1333, update-desk/crates/ud-root/src/paths.rs:1393, update-desk/crates/ud-root/src/paths.rs:1433, update-desk/crates/ud-root/src/paths.rs:1596, update-desk/crates/ud-root/src/paths.rs:1616.
>
>    Restore records the destination inode during planning, then builds every copy before using that identity. A concurrent root service can atomically replace a destination in that interval. Restore exchanges the replacement successfully but records the earlier inode as the displaced entry; final content verification can pass, while subsequent discard or crash repair rejects the actual displaced inode.
>
>    Discard has a related gap: it checks ownership while collecting `doomed`, but `remove_tree` later obtains fresh metadata without comparing it with the recorded identity. A replacement between those stages can be deleted despite never belonging to the restore.
>
>    **Suggested fix:** Revalidate identities at mutation time, verify the actual displaced object after renames, and preserve an explicit uncertain state on conflict. Pass the expected identity into deletion rather than discarding it after planning. Add controlled concurrent-replacement tests.
>
> 8. **P172-C8 — Medium — A backed-up file can combine metadata from different versions.**
>
>    References: update-desk/crates/ud-root/src/paths.rs:592, update-desk/crates/ud-root/src/paths.rs:599, update-desk/crates/ud-root/src/paths.rs:636, update-desk/crates/ud-root/src/paths.rs:645.
>
>    Owner, mode and modification time are copied from the initial pathname stat. After opening, `same` checks only identity and type; content, size and the final stability comparison use the later descriptor metadata. A chmod or rewrite between the initial stat and open can therefore produce an accepted entry containing old permissions or timestamps alongside newer content and xattrs. This is a single-file inconsistency, beyond the documented lack of a whole-tree snapshot.
>
>    **Suggested fix:** Populate file metadata from the opened descriptor and compare all recorded metadata across the read, or reject a mismatch between the initial and opened snapshots. Add a deterministic stat-to-open mutation test.
>
> Non-blocking notes:
>
> - The signer’s run/item/digest binding, pending-commit gate, unknown-account-home refusal and preservation of earlier covered records appear consistent with the scoped design.
> - Empty path lists remain omitted from apt-only manifests and reports. The shared manifest reader, `.file` preservation in `clean`, and `.deb` selection for store eviction appear consistent with D1.
> - The P171 regression tests cover the requested outcome-write stages, unreadable-outcome cancellation and hook refusal. New fault-file accesses and abort hooks are feature gated; release-binary exclusion was not independently verified.
> - The documented VM checks remain necessary for non-root ownership, capabilities, security labels and actual power-loss behavior. I found no private operational material in the scoped diff.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5)

All eight findings and the notes are accepted. The systemd 257 rule is
unchanged and still awaits the owner.

| Finding | Response | Where |
|---|---|---|
| P172-C1 Restore deletes unowned copies | The restore record names each copy before its `<name>.ud-restore-<run>` entry is made, and records its inode once it exists. Both writes are durable. An occupant the record doesn't name by inode is refused as the new `staging_entry` and left alone; a recorded one is removed only after its inode is compared. A copy removed after a failure leaves the record, so a reused inode is never taken for it. Each path has three names: itself, its copy's and its replaced entry's. A path whose names equal, lie within or hold another path's names is refused (`path_refused`), at backup, restore and discard. Test: `restore_refuses_unowned_copies_and_colliding_paths`. | `ud-root/src/paths.rs`, `ud-root-proto/src/reply.rs`, tests |
| P172-C2 The journal cleared before the namespace is durable | Every repair branch syncs the affected parent before it durably clears that journal entry, including the branches that rename nothing; if the sync fails, the journal stays. The repair judges each step by where its copy is now, by inode. Test: `recovery_syncs_the_parent_before_clearing_its_journal`, with the second rename's sync failing. | `ud-root/src/paths.rs`, tests |
| P172-C3 Repair publishes an unverified copy | While a copy is built, its top entry is root's alone (0700 for a directory, 0600 for a file), so nothing beneath it can be reached. Just before the journal entry and the rename, the whole copy is checked against the manifest; only then does the top get its recorded owner, xattrs, mode and time. Before a repair publishes a copy that the fallback left between its renames, it checks the whole copy; a mismatch is `restore_unverified` and nothing moves. `discard-replaced` checks a destination its repair completed before it removes the replaced entry. Test: `a_surviving_copy_changed_in_place_is_not_published`. | `ud-root/src/paths.rs`, tests |
| P172-C4 Recovery and discard missing from outcomes | A provisional outcome is written before any repair, and before `discard-replaced` removes anything. Repaired paths are carried in both success and error outcomes, so a single-path restore that only repairs reports that path, changed. An incomplete `discard-replaced` outcome is valid. Test: `repairs_and_discards_are_in_the_outcome`. The existing multi-path test now expects the repaired path. | `ud-root/src/paths.rs`, `step.rs`, `ud-root-proto/src/reply.rs`, tests |
| P172-C5 Limits enforced after the copy | `hash_copy` reads at most the recorded size plus one byte, and refuses before it writes the chunk that goes over. Directory listing stops at the remaining entry allowance. A metadata budget of 40 MiB per run is charged as each entry is recorded. Test: `backup_bounds_hold_while_reading`, using test hooks that lower the limits and grow a file during its read. | `ud-root/src/paths.rs`, `hooks.rs`, tests |
| P172-C6 Duplicates charged twice | A file's content is charged to the 2 GiB budget only once it is known not to be stored already. One file is staged at a time, within 2 GiB; a larger one is refused before it is read. Test: `duplicate_content_costs_nothing_near_the_limit`, in one backup and in an extension. | `ud-root/src/paths.rs`, tests |
| P172-C7 Identity not checked when renaming or deleting | The destination and its copy are checked again immediately before each rename; a change there is the new `destination_changed`, with nothing renamed. After each rename, the displaced entry must be the planned inode. If it is not, the journal keeps the step marked uncertain, and the request returns `destination_changed`. Later restores and discards of the run then refuse until the owner looks. `remove_tree` takes the expected inode and compares it before removing; a mismatch is `replaced_entry`. Test: `concurrent_replacements_are_caught`, through test hooks that swap entries at each point. | `ud-root/src/paths.rs`, `hooks.rs`, tests |
| P172-C8 One entry from two versions | Files, directories and links are recorded from the opened descriptor. Its metadata must equal the first look and still match after the read (for a directory, after its listing), and a file's xattrs are compared before and after. Any difference refuses (`io`). Test: `an_entry_changed_between_its_stat_and_its_open_refuses`. | `ud-root/src/paths.rs`, tests |

### Notes

- **Designer's calls**, marked in DESIGN 14.4 *As built (Part D2a)*:
  - copies are recorded and owned by inode, and an unknown occupant refuses;
  - the name-collision rule;
  - copies are built root-only and closed, and get their top attributes last;
  - the repair judges each step by where its copy is, and syncs before it clears;
  - the uncertain journal state and `destination_changed`;
  - the 40 MiB metadata budget;
  - one staged file at a time, within the 2 GiB limit.
- **New residuals:**
  - A crash between recording a copy's name and its inode leaves a copy that refuses the run's restores (`staging_entry`) until the owner removes it.
  - An uncertain step blocks the run's restores and discards until the owner looks.
  - A non-root owner can change a copy's top entry between its final attributes and the rename, as they could after the restore.
  - `remove_tree` compares a file's inode, then unlinks it by name; only a root process could swap it in between.
  - A directory is checked unchanged across its own listing, not across the walk beneath it.
  - Each copy is read once more before it is used.
- **New test-hook stages,** all under `test-hooks`:
  - `restore-record` and `restore-record-sync` (`staged`, `journal`, `clear`, `unbuild`);
  - `restore-parent-sync` (`first`, `in`, `repair`, `discard`);
  - `restore-built-crash` and `discard-crash`;
  - `/hook/path-limits`;
  - `/hook/path-event` (`chmod-before-open`, `grow-on-read`, `swap-before-check`, `swap-before-rename`, `swap-before-remove`).
- **VM stage:** the power-cut sequence of C2 (a power cut after the second rename's sync fails, then the next restore).
- PLAN Task 27 gains a P172 note.

### Verification

On the build host:
- fmt clean;
- `cargo clippy --locked --workspace --all-targets -- -D warnings` clean, after touching the sources so it re-checked them;
- `ud-root`'s clippy without test hooks clean;
- `cargo test --locked --workspace --no-fail-fast`: 1694 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 166 root-ns tests ran through `bwrap` and passed, none skipped.

The `crt-static` release build of `ud-root` contains none of the test-hook strings, the new ones included. A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
