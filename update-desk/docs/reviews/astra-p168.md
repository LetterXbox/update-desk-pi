# GPT-6 Astra review P168: Task 27 Part D1, apt backup and restore

- **Review:** GPT-6 Astra, round P168 (2026-11-02), in its own worktree,
  of `git diff 96070fb..807fa5c`: new work for PLAN M8 Task 27 Part D1,
  the wrapper's `backup apt` and `restore apt` verbs, the kept-deb layout
  shared with the archive store, and the desk signer's coverage gate.
  Part D2, Part E, Tasks 27b and 28 and the open owner question on
  systemd 257's own targets were out of scope. Code read only; the
  reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with four findings (P168-C1 to C4)
  and non-blocking notes. No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`807fa5c`.

---

## Part 1 — Review text (P168)

> **CHANGES REQUIRED**
>
> 1. **P168-C1 — High: restore can purge packages despite the documented removal-only policy.**
>
>    References: update-desk/crates/ud-root/src/apt.rs:119, update-desk/crates/ud-root/src/apt.rs:520, update-desk/crates/ud-root/src/verify.rs:357, update-desk/crates/ud-root/src/step.rs:1324, update-desk/docs/DESIGN.md:6860.
>
>    Restore does not override `APT::Get::Purge`. The installed apt-get manual documents that this setting substitutes purge for removal. The simulation parser collapses `Purg` and `Remv` into the same effect; the hook accepts `**REMOVE**`, which does not distinguish purge; and the post-check accepts complete absence.
>
>    **Failure scenario:** a host has `APT::Get::Purge=true`. A package recorded as *absent*—including one that originally had configuration files only—is installed during the run. Restore can purge it, deleting configuration and running `postrm purge`, yet report success. This contradicts the enumeration’s “never purge” claim.
>
>    **Suggested fix:** explicitly disable purge in both restore simulation and execution, retain enough simulation information to reject `Purg`, and check the effective purge setting in the hook. Add a regression case and a real-apt VM case with purge enabled globally.
>
> 2. **P168-C2 — High: successful backup does not establish the promised durability for every source.**
>
>    References: update-desk/crates/ud-root/src/backup.rs:480, update-desk/crates/ud-root/src/backup.rs:568, update-desk/crates/ud-root/src/backup.rs:586, update-desk/crates/ud-root/src/backup.rs:634, update-desk/crates/ud-root/src/backup.rs:293, update-desk/docs/DESIGN.md:7420.
>
>    `copy_in` synchronizes saved/cache copies, but `place` never synchronizes the archive itself. Downloaded and rebuilt files proceed through chmod, rename and directory synchronization without the wrapper establishing file-data durability. Hashing reads bytes; it does not flush them. Newly created `backup/` and item-key directories also lack synchronization of their parent directory entries.
>
>    **Failure scenario:** backup reports success, permitting the update, then the host loses power. The committed manifest can survive without all archive data or newly created directory ancestry being durably established. Restore then refuses material that was reported as safely kept.
>
>    **Suggested fix:** synchronize every completed archive, regardless of source, before publishing it; synchronize newly created directory entries through their parents before returning success. Add fault/crash-oriented coverage for first backups and downloaded/rebuilt material.
>
> 3. **P168-C3 — Medium: the backup lock does not protect the restore transaction.**
>
>    References: update-desk/crates/ud-root/src/backup.rs:892, update-desk/crates/ud-root/src/backup.rs:924, update-desk/crates/ud-root/src/backup.rs:944, update-desk/crates/ud-root/src/backup.rs:763, update-desk/crates/ud-root/src/step.rs:1343, update-desk/docs/DESIGN.md:7410.
>
>    `open_for_restore` acquires `_lock` locally and drops it when returning `Restorable`. Simulation, checking, apt execution and verification therefore run without that lock. This contradicts the stated serialization of every backup and restore.
>
>    **Failure scenario:** while a restore consumes an older run’s kept paths, another backup commits and prunes that run. If pruning happens after hook acceptance but before dpkg opens a later archive, restore can fail after earlier removals or downgrades have already happened.
>
>    **Suggested fix:** retain the lock guard in `Restorable`, or acquire it around the entire restore operation, through verification. Add a concurrent restore/pruning test and a restore/manifest-extension test.
>
> 4. **P168-C4 — Medium: manifest-write failures bypass rollback and can invalidate the desk’s digest binding.**
>
>    References: update-desk/crates/ud-root/src/backup.rs:374, update-desk/crates/ud-root/src/backup.rs:822, update-desk/crates/ud-root/src/backup.rs:836, update-desk/docs/DESIGN.md:7482.
>
>    Cleanup handles failures from `add`, but `write_manifest(...)?` bypasses it. A pre-rename failure leaves newly placed files and potentially a first run directory without a manifest. More seriously, a successful rename followed by failed directory synchronization returns a refusal even though the visible manifest has changed.
>
>    **Failure scenario:** during a coverage extension, manifest rename succeeds and directory synchronization fails. The desk retains the previous digest because it received a refusal; subsequent backup and restore requests using that digest receive `manifest_changed`. The advertised unchanged-on-refusal contract is false, and restoring an already changed run can become inaccessible through the normal protocol.
>
>    **Suggested fix:** distinguish failures before and after the commit point. Roll back pre-commit additions; for post-rename failures, implement explicit reconciliation or recoverable commit-state reporting rather than claiming the previous manifest remains intact. Add write, rename and synchronization failure cases.
>
> Non-blocking notes:
>
> - The coverage calculation includes both effects and repair-pending packages. I found no production caller of `sign_act`; removing `AwaitsCoverage` does not currently expose an application signing route before Task 28.
> - The restore path retains the accepted C2 checks. I found no additional demonstrated bypass admitting an outside package or an unpack from an unrecorded path/hash. Database comparisons remain detection after execution, as documented.
> - Source ordering, identifier validation, manifest identity/digest checks, and the shared two-level store reader agree with the design in the ordinary success path.
> - The stubs supply simulated transactions and prebuilt repack output; they do not establish real apt ordering or `dpkg-repack` behavior. Keep the listed VM checks and add pure-removal restores, purge configuration, concurrency and durability failures.
> - The rebuilt residual is appropriately disclosed, but update-desk/docs/DESIGN.md:6855 should say scripts “recorded at backup time”; the code cannot establish that locally stored scripts are exactly those previously executed.
> - I found no private operational material introduced in the reviewed diff.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5)

All four findings and the note are accepted. The systemd 257 rule is
unchanged and still awaits the owner.

| Finding | Response | Where |
|---|---|---|
| P168-C1 Restore can purge | The restore's simulation and package step pass `-o APT::Get::Purge=false -o APT::Get::AutomaticRemove=false`. apt-get(8) names only `APT::Get::Purge` as turning a removal into a purge. `AutomaticRemove` is pinned too, so apt cannot add removals of unused dependencies. `Purg` lines are kept apart from `Remv`, and any `Purg` refuses the restore with the new refusal `apt_purge`, naming the package. The hook reads `APT::Get::Purge` from apt's protocol-3 configuration lines and refuses as `apt_purge` unless it is false or absent; that check applies only to a restore. The manifest gains `config_files`: the *absent* packages that had only configuration files before the run. After a restore they must read `rc` again, so purging one is `restore_unverified`. Purging a package without configuration files leaves the same database state as removing it; DESIGN states that as a residual. The enumeration's "never purge" wording now says what enforces removal. Tests: the pins on both calls; a `Purg` line; a host config with purge on (refused) or off (accepted); an `rc` package removed (passes) or purged (refused); and a restore that only removes. | `ud-root/src/{apt.rs, verify.rs, step.rs, backup.rs}`, tests |
| P168-C2 Backup durability | Every kept file is synced before its rename into place, whatever its source; then the run directory is synced. When the backup creates `backup/`, the item-key directory or the run directory, it syncs the parent before reporting anything. A failed sync refuses the whole request as `io` and undoes it. The request files, the saved store and the backup now share one helper, `checks::sync_dir`. Test: a new `test-hooks` fault, `/hook/fail-backup`, fails each sync stage: a download's or rebuild's archive sync, and a first backup's directory sync. No success is reported. | `ud-root/src/{backup.rs, checks.rs, store.rs, state.rs, hooks.rs}`, tests |
| P168-C3 The lock does not cover the restore | `Restorable` keeps the backup lock for the whole restore: simulation, checks, the apt run, the trigger stage, the live check and the post-check. Both `backup` and `restore` take the lock without waiting; a held lock refuses as `apt_locked`, naming the lock file, before anything changes. Test: a backup that would prune the run, and one that would extend it, are both refused during the restore's package step and change nothing. The restore finishes, and afterwards the same pruning backup prunes. | `ud-root/src/{backup.rs, step.rs}`, tests |
| P168-C4 Manifest-write failures | The rename is the commit point. A write or rename failure before it undoes everything the request added: kept files, the temporary file, and a run directory its first backup made. The outcome is an `io` refusal, and the manifest is unchanged. A directory-sync failure after the rename reports the new manifest marked `unconfirmed`, so the desk learns the new digest in the same answer. The desk binds it: `backup` and `restore` of the run still sign, but `apt-upgrade`, `apt-install` and `apt-repair` refuse (`SignError::Unconfirmed`) until a backup confirms it. Every backup of an existing run syncs the run directory first, so a backup naming an already-covered package confirms without adding anything. Test: write and rename failures on a first backup and on an extension. A sync failure gives an unconfirmed report; the old digest is then `manifest_changed`, the new one restores, and a later backup confirms it. | `ud-root/src/backup.rs`, `ud-root-proto/src/reply.rs`, `ud-adapters/src/root.rs`, tests |
| Note: the *rebuilt* residual | DESIGN now says the maintainer scripts are those dpkg recorded at backup time, and that the code cannot establish they are the ones dpkg executed for that version. | DESIGN 14.4 |
| Notes: the gate, C2 retained, stub fidelity | No change needed. The VM-stage list gains the cases named (below). | DESIGN 14.4 |

### Notes

- **Designer's calls:**
  - a restore's own simulation pins `APT::Get::AutomaticRemove=false`;
  - a backup or restore that finds the backup lock held refuses rather
    than waits, like the other fail-fast locks;
  - a manifest whose directory sync failed is reported unconfirmed rather
    than unchanged;
  - mutating apt verbs are not signed on an unconfirmed covered set.
- **VM stage, added:**
  - real apt with `APT::Get::Purge "true";` set globally: whether the
    command-line `false` wins, whether the simulation writes `Remv`, and
    how the hook's configuration dump spells the key;
  - a restore that only removes;
  - durability on a real file system, with a power cut after a reported
    backup.
- PLAN Task 27 gains a P168 note.

### Verification

On the build host:
- fmt clean;
- `cargo clippy --locked --workspace --all-targets -- -D warnings` clean
  (run after the last code change), and also clean for `ud-root` without
  the test hooks;
- `cargo test --locked --workspace --no-fail-fast`: 1657 passed, 0 failed,
  13 ignored (the existing environment-gated tests);
- all 139 root-ns tests ran through `bwrap` and passed, none skipped;
- the release build of `ud-root` contains none of the test-hook strings,
  including the new backup fault.

A search of the changed files found no private host names, addresses,
account names, thread ids or local paths.
