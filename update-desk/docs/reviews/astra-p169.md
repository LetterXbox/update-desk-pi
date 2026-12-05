# GPT-6 Astra review P169: Task 27 Part D1, fixes for review P168

- **Review:** GPT-6 Astra, round P169 (2026-11-02), in its own worktree,
  of `git diff 807fa5c..8ac4e47`: the fixes for review P168 of PLAN M8
  Task 27 Part D1. Those fixes make the restore never purge and make kept
  backups durable. They hold the backup lock across a restore and report
  a manifest committed without its directory sync as unconfirmed. Part D2,
  Part E, Tasks 27b and 28 and the open owner question on systemd 257's
  own targets were out of scope. Code read only; the reviewer did not
  compile or run the tests.
- **Verdict:** **changes required**, with two findings (P169-C1, C2) and
  non-blocking notes. P168-C1 and C3 were found closed. No private
  operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`8ac4e47`.

---

## Part 1 — Review text (P169)

> **CHANGES REQUIRED**
>
> P168-C1 and P168-C3 are closed on code review. P168-C2 and P168-C4 remain incomplete.
>
> 1. **P169-C1 — High: retrying a failed directory creation can report durability without syncing its parent.**
>
>    References: update-desk/crates/ud-root/src/backup.rs:329, update-desk/crates/ud-root/src/backup.rs:889, update-desk/crates/ud-root/src/backup.rs:938, update-desk/crates/ud-root/tests/root_ns.rs:7885.
>
>    `ensure_dir` syncs the parent only when `create` succeeds. If that sync fails, the newly created directory remains. Failures while establishing `backup/` or the item-key directory return before the rollback closure. A later request takes the `AlreadyExists` branch and never retries the missing parent sync.
>
>    **Failure scenario:** creating `backup/` succeeds but syncing `/var/lib/update-desk` fails. A retry sees `backup/`, creates its descendants and reports a confirmed backup. Nothing establishes durability of the original `backup/` entry; a subsequent crash can lose the backup despite that confirmation. Syncing descendants does not establish their ancestor’s directory entry durability.
>
>    **Suggested fix:** establish parent-entry durability for existing directories too, including directories left by interrupted or failed requests. Perform this under appropriate serialization. Extend fault coverage to failures creating both upper directories followed by retries. The current directory-sync test precreates those directories and therefore misses this case.
>
> 2. **P169-C2 — Medium: the unconfirmed protocol still cannot recover a manifest committed without a persisted report.**
>
>    References: update-desk/crates/ud-root/src/backup.rs:438, update-desk/crates/ud-root/src/backup.rs:903, update-desk/crates/ud-root/src/backup.rs:1068, update-desk/crates/ud-root/src/step.rs:1479, update-desk/crates/ud-root/src/step.rs:1485, update-desk/crates/ud-root/src/lib.rs:388, update-desk/crates/ud-adapters/src/root.rs:290, update-desk/docs/DESIGN.md:7450.
>
>    The manifest commit and outcome persistence remain separate operations. `unconfirmed` helps only when the report survives and reaches the desk. Status reads the saved outcome; it does not reconstruct a missing backup report.
>
>    **Failure scenario:** the desk holds manifest A after earlier package changes. A coverage extension renames manifest B into place, then the worker crashes before `write_outcome`. B survives, but the desk still holds A. Backup and restore requests naming A receive `manifest_changed`; `confirm_request` cannot discover B. The same mismatch can occur in reverse if the desk receives unconfirmed B and a subsequent power loss restores A on disk.
>
>    **Suggested fix:** provide recoverable commit reconciliation tied to the authenticated request and run—for example, durable transaction metadata that lets status recover the committed report or safely complete the pending commit. Keep mutating signing blocked while reconciliation is unresolved. Do not simply accept arbitrary digest mismatches. Add interruption cases between rename and outcome persistence, plus recovery when an unconfirmed rename does not survive. The current test always receives B before attempting recovery.
>
> Non-blocking notes:
>
> - **P168-C1:** both restore invocations pin purge and automatic removal off; accepted `Purg` lines are rejected separately; the hook checks purge configuration and exact removal membership. I found no additional demonstrated purge or extra-removal bypass within scope. The configuration-files post-check supplies the intended additional detection.
> - **P168-C3:** `Restorable` retains the lock through the package step, triggers and verification. Contention leaves the manifest unchanged and permits retry with a fresh request ID; it does not itself strand the run.
> - File synchronization now covers every archive source, and pre-rename manifest failures invoke rollback. Delivered unconfirmed reports correctly rebind the desk’s digest, block all three mutating apt verbs, and permit later confirmation. The two findings concern recovery beyond those paths.
> - The new fault hook is feature-gated at both its call site and module inclusion. I did not independently verify the reported release-binary or test results.
> - Keep the documented real-apt and filesystem VM checks. Add the retry and interrupted-report scenarios above. The new removal-only test exercises hook judgment at update-desk/crates/ud-root/src/verify.rs:896; it does not exercise a complete removal-only restore through the wrapper.
> - DESIGN largely matches the implemented normal paths, but its durability and digest-recovery assurances need the fixes above. I found no other blocking regression or private operational material in the diff.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5)

Both findings and the notes are accepted. The systemd 257 rule is unchanged
and still awaits the owner.

| Finding | Response | Where |
|---|---|---|
| P169-C1 A retry skips a failed parent sync | Every backup takes the backup lock first, then makes every level's entry durable, whether it just made the directory or found it: the state directory's entry for `backup/`, `backup/`'s for the key directory, and the key directory's for the run directory, then the run directory itself. `ensure_dir` syncs the parent on both of `create`'s outcomes. An existing run's entry in its key directory is synced too. The test hook's `dir-sync` stage now names its level (`state`, `backup`, `key`). Test: `directory_entries_are_synced_by_every_backup`. For the `backup/` level and the key level separately, the first backup refuses, a retry with the fault still armed refuses too, and with the fault cleared it succeeds. It also covers an existing run whose entry sync faults. | `ud-root/src/backup.rs`, `hooks.rs`, tests |
| P169-C2 A committed manifest without a persisted report | An intent record comes before the commit point. Before the rename, the backup writes its own request's outcome, durably, as the new manifest's report marked unconfirmed; if that fails, the request is refused and undone. The step's final outcome replaces it as before. `status` of that request, once it is no longer running, reconciles an unconfirmed backup outcome under the backup lock, taken without waiting (held, it reports the outcome as it is). The new manifest on disk is synced, entry and directory, and confirmed. The prior manifest, or none for a first backup, is a refusal (`io`) that leaves it unchanged. Anything else is `backup_unusable`. A resolved answer replaces that request's outcome under its request lock. `prev` comes from the request's own signed message, so nothing new is stored. On the desk, a set reported unconfirmed is *pending*: it keeps the request that reported it and the prior set, and nothing is signed for the run (no mutating apt verb, `backup` or `restore`) until that request's status resolves it. A confirmed report binds the new manifest, a refusal rebinds the prior set, and `backup_unusable` or `manifest_changed` blocks (`SignError::Unreconciled`); a host digest is never adopted. `confirm_request`, and the signer's path admitting covered packages only to confirm, are removed. Tests: `a_crash_after_the_rename_is_reconciled_by_status` uses a new test-hook stage that aborts the worker right after the rename. It covers the new manifest recovered and confirmed, the prior manifest put back (unchanged), and the lock held (reported as it is). `a_crash_in_a_first_backup_is_reconciled_by_status` covers a first backup whose rename survived, whose manifest or run directory is gone, or whose run holds another manifest. `pending_backup_reconciles_through_its_request` is the desk side. | `ud-root/src/backup.rs`, `lib.rs`, `hooks.rs`, `ud-adapters/src/root.rs`, tests |
| Note: a removal-only restore through the wrapper | Added: `restore_that_only_removes`. The backup covers one absent package that the run installed; the restore removes it alone, through the wrapper. | tests |
| Note: DESIGN's durability and digest-recovery claims | DESIGN 14.5 *Durability*, *The commit point* and *The desk's side* are rewritten, with a new bullet: *`status` reconciles a backup*. DESIGN 14.4 §2 says what `status` may now touch: two directory syncs and that one request's outcome, only for an unconfirmed backup no longer running. | `docs/DESIGN.md` |

### Notes

- **Designer's calls:**
  - the intent record is the request's own outcome, not a separate journal, so the desk recovers through a request it already tracks;
  - `status` reconciles only an unconfirmed backup that is no longer running, and rewrites that one outcome;
  - while a set is pending, the desk signs nothing for the run, not even a `backup` or `restore`. That is stricter than P168's response, which allowed both.
- `lock()` no longer writes a log line, since `status`'s output is its answer.
- **VM stage:**
  - a real crash and a real power cut around the rename and the outcome;
  - the removal-only restore with real apt.
- PLAN Task 27 gains a P169 note.

### Verification

On the build host:
- fmt clean;
- `cargo clippy --locked --workspace --all-targets -- -D warnings` clean, after touching the sources so it re-checked them;
- `ud-root`'s clippy without test hooks clean;
- `cargo test --locked --workspace --no-fail-fast`: 1661 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 143 root-ns tests ran through `bwrap` and passed, none skipped.

The release build of `ud-root` contains none of the test-hook strings, the new stages included. A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
