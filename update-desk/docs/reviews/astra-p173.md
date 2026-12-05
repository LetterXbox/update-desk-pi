# GPT-6 Astra review P173: Task 27 Part D2a, fixes for review P172

- **Review:** GPT-6 Astra, round P173 (2026-11-03), in its own worktree,
  of `git diff 8eaacdb..e647988`: the fixes for review P172 of PLAN M8
  Task 27 Part D2a, the wrapper's `backup path`, `restore path` and
  `discard-replaced`. With them, copies are owned by inode and built
  root-only, a repair syncs and verifies before it publishes, and
  repairs and discards appear in outcomes. Reads are bounded, with a
  metadata budget and charging by content, and identity is checked at
  renames. Part D2b, Part E, Tasks 27b and 28 and the open owner
  question on systemd 257's own targets were out of scope. Code read
  only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with eight findings (P173-C1 to C8)
  and non-blocking notes. P172-C2, C6 and C8 were found closed. No
  private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`e647988`.

---

## Part 1 — Review text (P173)

> **CHANGES REQUIRED**
>
> P172-C2’s journal-clear ordering, C6 and C8 are closed by source inspection. C1, C3, C4, C5 and C7 remain partially open.
>
> 1. **P173-C1 — High — Failed verification after repair is forgotten on retry.**
>
>    References: update-desk/crates/ud-root/src/paths.rs:1339, update-desk/crates/ud-root/src/paths.rs:2086, update-desk/crates/ud-root/src/paths.rs:2108.
>
>    `repair` durably clears `pending` before discard verifies the repaired destination. Verification depends on the path returned by that invocation of `repair`.
>
>    After an exchange crash, change the installed destination in place. The first discard repairs the journal, clears it, then refuses with `restore_unverified`. A second discard finds no pending repair, skips verification and deletes the displaced entry despite the unresolved mismatch. A crash between journal clearance and verification has the same bypass.
>
>    **Suggested fix:** Persist the outstanding verification requirement until it succeeds, or verify every destination whose displaced entry will be discarded. Add a failed-verification-then-retry regression and interruption coverage between repair clearance and verification.
>
> 2. **P173-C2 — High — Interrupted cleanup leaves ownership records that can match reused inodes.**
>
>    References: update-desk/crates/ud-root/src/paths.rs:334, update-desk/crates/ud-root/src/paths.rs:1828, update-desk/crates/ud-root/src/paths.rs:1834, update-desk/crates/ud-root/src/paths.rs:1848, update-desk/crates/ud-root/src/paths.rs:2134.
>
>    Ownership is only device plus inode. Cleanup deletes the entry before durably retiring that identity. A crash or failed record write can therefore leave an identity for an inode that no longer exists. The comments claiming that inode reuse cannot be mistaken for ownership are incorrect.
>
>    For example, let `unbuild` remove a copy while its record write fails. An unrelated entry subsequently created at the same staging name can receive the freed inode. The next restore accepts it as its recorded copy and deletes it. Interrupted discard leaves the analogous stale `replaced` identity.
>
>    **Suggested fix:** Use a crash-safe deletion/retirement protocol with ownership evidence that distinguishes inode lifetimes, or refuse ambiguous leftovers. Reconcile missing entries and test interruption after deletion but before record retirement, including inode reuse.
>
> 3. **P173-C3 — Medium — Identity checks do not cover every rename.**
>
>    References: update-desk/crates/ud-root/src/paths.rs:1293, update-desk/crates/ud-root/src/paths.rs:1317, update-desk/crates/ud-root/src/paths.rs:1936, update-desk/crates/ud-root/src/paths.rs:1941, update-desk/crates/ud-root/src/paths.rs:1957, update-desk/docs/PLAN.md:4768.
>
>    The initial restore rename receives checks, but subsequent and recovery renames do not consistently revalidate their source and verify the resulting identity.
>
>    After an exchange passes `displaced_ok`, a root process can replace the entry at the copy name during the parent sync. The second rename moves that replacement aside, but `rec.set_aside` records the original inode. Destination verification can pass and restore can report success; later discard refuses the incorrectly recorded aside. Recovery has similar gaps around its renames, including after the potentially lengthy copy verification.
>
>    **Suggested fix:** Apply identity checks immediately before every rename and verify the moved object afterward, including repair and fallback operations. Preserve uncertainty on mismatch. Add hooks between the first rename’s sync and the second rename, and around recovery renames. These gaps exceed the documented unlink race.
>
> 4. **P173-C4 — High — Directory enumeration still permits excessive aggregate allocation.**
>
>    References: update-desk/crates/ud-root/src/paths.rs:424, update-desk/crates/ud-root/src/paths.rs:636, update-desk/crates/ud-root/src/paths.rs:677, update-desk/crates/ud-root/src/paths.rs:689.
>
>    `list_dir` limits each listing to `self.room`, but queued names do not consume that allowance. Ancestor name vectors remain allocated during recursive descent.
>
>    An adversarial tree can place a lexically first child directory beside almost 100,000 long-named siblings at every level. Each nested listing receives almost the same allowance because only visited entries reduce `room`. Many millions of names can accumulate before the entry or depth limit refuses the walk, consuming gigabytes despite very little recorded metadata.
>
>    **Suggested fix:** Reserve the shared entry and memory budgets when names are queued, or stream traversal with bounded retained state. Add a nested wide-tree regression; the existing shallow listing test does not cover this case.
>
> 5. **P173-C5 — Medium — The metadata charge is not an upper bound on serialized metadata.**
>
>    References: update-desk/crates/ud-root/src/paths.rs:169, update-desk/crates/ud-root/src/paths.rs:586, update-desk/crates/ud-root/src/paths.rs:722, update-desk/crates/ud-root/src/backup.rs:1036, update-desk/docs/DESIGN.md:7868.
>
>    `meta_cost` charges raw string lengths, while JSON serialization escapes allowed characters. Symlink targets, relative names and xattr names can therefore cost substantially more than charged.
>
>    Approximately 9,000 symlinks with 4,095-byte targets consisting of a non-NUL control character fit the new accounting, but their targets alone serialize to over 200 MiB. The full allocation occurs before the old 48 MiB check rejects it. This contradicts the stated “within the manifest’s 48 MiB” guarantee.
>
>    **Suggested fix:** Charge actual encoded size through a bounded/counting serializer, or use a proven conservative bound including escaping and field overhead. Add escape-heavy metadata coverage.
>
> 6. **P173-C6 — Medium — A discard refusal can erase an already-performed repair from the outcome.**
>
>    References: update-desk/crates/ud-root/src/paths.rs:1316, update-desk/crates/ud-root/src/paths.rs:2086, update-desk/crates/ud-root/src/paths.rs:2126, update-desk/crates/ud-root/src/paths.rs:2130.
>
>    When deletion returns `replaced_entry`, discard unconditionally removes the path from `changed`, even if repair already changed that path earlier in the request.
>
>    Start with a fallback stopped between renames. Discard repairs it by installing the copy. Then `swap-before-remove` replaces its aside. Deletion correctly refuses, but the final outcome becomes `changed=false`, `paths=[]`, overwriting the provisional evidence despite the completed repair.
>
>    **Suggested fix:** Track repair and deletion effects separately, or preserve whether the path was already changed before deletion began. Add this combined repair-and-refusal regression.
>
> 7. **P173-C7 — Medium — Retrying an interrupted discard can report success without making deletion durable.**
>
>    References: update-desk/crates/ud-root/src/paths.rs:2099, update-desk/crates/ud-root/src/paths.rs:2134, update-desk/crates/ud-root/src/paths.rs:2135, update-desk/crates/ud-root/src/paths.rs:2138.
>
>    If discard removes an entry and stops before its parent sync, the next request observes the name absent and skips it entirely. It neither syncs the parent nor clears the corresponding record before returning success.
>
>    A power cut after that successful retry can therefore resurrect the discarded entry. The new discard-crash test exercises an absent entry on retry but checks only the live namespace.
>
>    **Suggested fix:** Reconcile recorded-but-absent asides by syncing their parent before durably retiring their records. Add sync-failure coverage for this branch and a VM power-cut sequence after the successful retry.
>
> 8. **P173-C8 — Medium — The uncertain state has no documented recovery procedure.**
>
>    References: update-desk/crates/ud-root/src/paths.rs:1265, update-desk/docs/DESIGN.md:8183.
>
>    Every restore and discard immediately refuses a persisted uncertain step. Restoring the expected namespace manually does not unblock it: the flag is checked before the namespace. “Until the owner has looked” specifies no actionable transition, and the wrapper provides none.
>
>    A detected exchange conflict can consequently strand the run even after the owner identifies and preserves all affected entries. Unlike `staging_entry`, whose documented escape is removing the blocking occupant, uncertainty requires an unspecified record intervention.
>
>    **Suggested fix:** Document a concrete owner-operated recovery or abandonment procedure, including exclusion of concurrent requests, preservation of unknown entries, namespace verification and durable record reconciliation. An automatic resolver is not required, and this must not grant Pi additional authority.
>
> Non-blocking notes:
>
> - The name-collision checks, bounded file copying, deduplicated-content charging, descriptor metadata comparisons and parent sync before journal clearance address their respective core cases.
> - New hook access is feature gated at module inclusion and call sites. Release-binary exclusion and the author’s reported test results were not independently verified. The “lowering” limit hook can actually raise limits; clamp it or correct that description.
> - The added tests are useful but omit the combined failure/retry cases above and the distinction between recording a staging name and recording its inode.
> - The documented VM checks remain necessary, particularly non-root ownership, capabilities, ACLs, security labels and real power-loss behavior. Extend them to the cleanup and discard retry boundaries identified here.
> - I found no additional D1 regression or private operational material in the scoped diff. The excluded owner decisions, accepted parts and systemd 257 question were not reopened.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5)

All eight findings and the notes are accepted. Most of the findings sat in
one mechanism: the two-rename fallback, its journal repair and the
recovery renames. Rather than harden it a third time, this round removes
it (**designer's call**). DESIGN 14.5 *Replacing a path* now says that a
file system without `RENAME_EXCHANGE` or `RENAME_NOREPLACE` is not
supported. The backup refuses there, so the restore never needs a second
rename. The systemd 257 rule is unchanged and still awaits the owner.

| Finding | Response | Where |
|---|---|---|
| P173-C1 A failed check after repair is forgotten on retry | Discard no longer repairs. Every `discard-replaced` checks every destination whose replaced entry it would remove against the manifest, every time, so a failed check refuses again on retry. A discard refuses while a rename is still journalled. | `ud-root/src/paths.rs`, tests |
| P173-C2 Stale ownership records after interrupted cleanup | A recorded copy or replaced entry is deleted in four durable steps: mark its record entry *retiring*, delete it, sync the parent, then drop the record entry. On retry, a retiring name that is absent is synced and dropped. A retiring name that is present is refused (`staging_entry`) and never deleted; the owner removes it. The comments about inode reuse are corrected: only a root process can create an entry under a root-only parent, so reuse is a correctness concern, not an attack surface. Tests cover an interruption after deletion and before retirement, then a retry, and a present entry under *retiring*. | `ud-root/src/paths.rs`, tests |
| P173-C3 Identity checks miss some renames | Each path now has exactly one rename: an exchange where it existed before and exists now; a put (`RENAME_NOREPLACE`) where it existed before and is now absent; or a removal (`RENAME_NOREPLACE` to its sibling name) where it was absent before. The destination and the sibling are checked immediately before that rename and again after it. A mismatch after is the uncertain state. There are no recovery renames; the old repair is now a reconcile that only brings the record into line with what is on disk. | `ud-root/src/paths.rs`, tests |
| P173-C4 Queued names escape the bounds | A name takes its entry allowance and its metadata bytes when it is queued for the walk, not when it is visited, so the listings retained above it are bounded too. Test: a nested wide tree, using the limits hook. | `ud-root/src/paths.rs`, tests |
| P173-C5 The metadata charge is not an upper bound | Each entry is charged its serialized JSON size plus 16 bytes, so escapes count. The 48 MiB manifest check stays as the final guard. Test: symlink targets made of control characters. | `ud-root/src/paths.rs`, tests |
| P173-C6 A refusal erases a repair from the outcome | A path, once in an outcome's changed paths, never leaves it. A reconciled rename is added before its sync. | `ud-root/src/paths.rs`, tests |
| P173-C7 A discard retry reports success without durability | Covered by C2's retire protocol: a retiring name found absent has its parent synced before its record entry is dropped. Test: a parent-sync failure on that retry branch. | `ud-root/src/paths.rs`, tests |
| P173-C8 No recovery from the uncertain state | DESIGN gives the owner four shell steps, beside the `staging_entry` escape. Confirm no request of the run is live (the backup lock is free, no `ud-req-*` unit of the run is active). Inspect the destination and its sibling, keeping any unknown entry elsewhere. Fix the paths by hand. Remove the run's `restore.json` and sync. The item is then *failed, not restored* and quarantined as 5.7 says; wiring that is Task 28's. There is no new wrapper verb, and Pi gains nothing. | `docs/DESIGN.md` |
| Note: the limits hook can raise limits | It now only lowers them. | `ud-root/src/hooks.rs` |
| Note: a copy's name apart from its inode | A test now tells a copy recorded by name alone from one recorded by inode. | tests |

### Notes

- **The probe** (**designer's call**). At backup, and again at restore before anything is built, the wrapper tests the parent's file system. It makes root-only `.ud-probe-<run>-a` and `-b` in the destination's parent, exchanges them, and renames one to `-c` with `RENAME_NOREPLACE`. Then it removes all three and syncs the parent. `EINVAL` refuses with the new `restore_unsupported` (`man 2 renameat2`: the file system does not support one of the flags); any other failure is `io`. A probe name already present is never removed (`staging_entry`). A backed-up path whose last component starts with `.ud-probe-` is refused.
- **One sibling name per path** (**designer's call**). After the exchange, the replaced entry stays at the copy's name, `<name>.ud-restore-<run>`. Moving it to `<name>.ud-replaced-<run>` would take a second rename. 14.5 steps 3 and 4 are rewritten to match.
- **Removed:**
  - the fallback branch and its journal steps, and every recovery rename;
  - discard's repair step;
  - the restore record's separate `replaced` and `staged` lists, merged into one sibling entry per path;
  - the hooks `restore-no-exchange`, `restore-fallback-crash`, `restore-exchange-crash` and `discard-crash`, and the `restore-parent-sync` steps `first`, `in`, `repair` and `discard`.
  The tests built on the fallback were rewritten for the single rename; a new stage, `restore-rename-crash`, crashes right after it.
- **New residuals:**
  - file systems without `RENAME_EXCHANGE` or `RENAME_NOREPLACE` are not supported;
  - a crash mid-probe leaves probe names that block the run's backup and restore until the owner removes them;
  - a crash between recording a copy and recording its inode, or between marking a sibling retiring and deleting it, leaves an entry that refuses until the owner removes it;
  - the uncertain state is resolved only by the owner's steps.
  The residual about leftover copies being removed only by the next restore is gone, because discard removes them now.
- **VM stage:**
  - the probe residue;
  - the retiring sequence;
  - a power cut after a discard's retry.
- PLAN Task 27 gains a P173 note.

### Verification

On the build host:
- fmt clean;
- `cargo clippy --locked --workspace --all-targets -- -D warnings` clean, after touching the sources so it re-checked them;
- `ud-root`'s clippy without test hooks clean;
- `cargo test --locked --workspace --no-fail-fast`: 1700 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 172 root-ns tests ran through `bwrap` and passed, none skipped.

The `crt-static` release build of `ud-root` contains none of the test-hook strings, old, new or removed. None of the removed hook names remain in the sources. A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
