# GPT-6 Astra review P324: Stage 1 Batch 3 (changes required)

- **Review:** GPT-6 Astra, round P324 (2026-11-17), in its own checkout,
  of `git show 383d32d` (Stage 1 Batch 3: step 8 and the new checks, the
  kept backup, Restore from a *Not working* row, the wrapper's status
  read) against `826ef10`, written by Opus 5.5 through a helper session.
  Code read only.
- **Verdict:** **changes required**: three high findings (P324-C1 to C3)
  and four medium (C4 to C7). Migration 0048 and the cache-copy path are
  sound.
- **Coordinator's decisions put to the reviewer:**
  - `http` and `compose` checks in step 8, and the owner's approval of a
    `command` check, move to Batch 6. Astra accepts this for an
    intermediate build, but not for Stage 1 acceptance.
  - A lost `backup-keep` reply quarantines the host. Astra finds this
    sound.
- **Responses:** in Part 2.

---

## Part 1 — Review text (P324)

> 1. **P324-C1 — High — Row Restore trusts a cached installed version.**  
>    **Location:** `update-desk/crates/ud-web/src/routes/batches.rs:539`.
>
>    After the latest check records version 2, another updater installs version 3. Restore still accepts the cached “2” and restores version 1 over version 3. The recovery path performs no fresh comparison before changing the host.
>
>    **Required fix:** acquire the machine lock, read the installed state through the trusted reader, and compare it with the selected run’s verified post-update state before stopping services or restoring. Refuse unavailable or changed evidence.
>
> 2. **P324-C2 — High — Restore binds to a record ID, not the current item or the backup the owner saw.**  
>    **Locations:** `update-desk/crates/ud-store/src/recovery.rs:375`, `update-desk/crates/ud-web/src/routes/batches.rs:489`.
>
>    An existing record can be edited to describe another package or host. Its historical run is still selected solely by `record_id`. If the new item reports the same version string and the original host’s enrolment remains unchanged, Restore can act on the original item while the owner clicks the replacement row. Likewise, the request carries no run identifier to reject a backup selection that changed after rendering.
>
>    **Required fix:** bind the displayed offer and request to the exact run, backup, machine and item identity. Validate these against the current card transactionally; reject stale offers. Do not publish the old card’s verification as the replacement card’s health.
>
> 3. **P324-C3 — High — `proc-read` can accept the wrong executable or combine different process identities.**  
>    **Location:** `update-desk/crates/ud-root/src/proc.rs:50`.
>
>    Matching executable path text and the root directory’s device/inode does not establish executable identity. A separate mount namespace can retain the same root directory while binding different executable bytes at the named path. That process can satisfy the check while the host’s application is absent. Independently opening `exe` and `root` by numeric PID also permits PID reuse between those reads.
>
>    **Required fix:** pin process identity across inspection, compare the executable’s file identity with the host’s current executable, and validate root/live-process evidence consistently. Cover mount substitution, executable replacement and PID-reuse races.
>
> 4. **P324-C4 — Medium — A definitive `backup-keep` failure still completes the run as updated.**  
>    **Location:** `update-desk/crates/ud-exec/src/run.rs:2507`.
>
>    A wrapper refusal or write failure records `kept: false`, returns success, and allows `UPDATED`. Subsequent unsuccessful attempts can then prune that successful update’s backup under the ordinary retention rule. This violates the promise to retain it until the next successful update.
>
>    **Required fix:** preserve durable retention protection until keeping the backup is confirmed. Surface and recover a retention failure; do not silently finalize ordinary success while allowing its backup to be pruned.
>
> 5. **P324-C5 — Medium — An unreadable keep marker disables protection.**  
>    **Location:** `update-desk/crates/ud-root/src/backup.rs:538`.
>
>    `kept_run` maps read errors and malformed markers to the same `None` as an absent marker. Pruning consequently treats the protected backup as ordinary history and can delete it, even though no newer successful update replaced it.
>
>    **Required fix:** distinguish absence from unreadable or invalid retention state. Skip pruning and report the problem whenever the protected run cannot be established.
>
> 6. **P324-C6 — Medium — The narrowed status read drops unsafe job-mode validation.**  
>    **Location:** `update-desk/crates/ud-root/src/service.rs:574`.
>
>    `full(&u, false)` returns before checking `OnSuccessJobMode` and `OnFailureJobMode`. An active unit with an unsafe mode can therefore pass status and health verification although an action refuses it. This contradicts the explicitly retained named-unit checks.
>
>    **Required fix:** retain job-mode validation independently of dependency traversal. Add negative status cases for unsafe modes.
>
> 7. **P324-C7 — Medium — Epoch validation and health publication are not atomic.**  
>    **Locations:** `update-desk/crates/ud-web/src/scheduled.rs:491`, `update-desk/crates/ud-web/src/routes/batches.rs:465`.
>
>    A daily read can pass `end_read`, then pause before inserting its result. Restore can acquire the lock, complete and publish passing health; the delayed daily result can subsequently overwrite it with stale failure. Conversely, Restore publishes its passing result after releasing its lock, without checking whether a newer operation intervened. Raising the epoch alone does not prevent either ordering.
>
>    **Required fix:** make epoch validation and result publication transactional. Publish restore confirmation with run completion while its ownership remains valid. Apply the specified bounded drain to row Restore.
>
> **Verdict: changes required**, including for this non-deployable intermediate batch.
>
> Migration 0048’s dependency ordering and transactional application look sound. The cache-copy path retains the hook’s hash check; I found no unchecked-byte bypass. Deferring HTTP/compose acquisition and command approval is acceptable for intermediate staging, not completed Stage 1 acceptance. Quarantining on an unresolved `backup-keep` reply is sound.
>
> Read-only review of `383d32d` against `826ef10`; no edits, commits, builds, tests or host access.

---

## Part 2 — Responses

- **All seven findings go to the implementer** to be fixed in a separate
  commit, ahead of the rest of Batch 4, and are then re-reviewed (P325).
  - **C1:** a fresh, trusted read of the installed state is taken under
    the host's lock before row Restore changes anything.
  - **C2:** the offer and the request are bound to the exact run,
    backup, machine and item.
  - **C3:** `proc-read` checks the process's identity and the
    executable's file identity.
  - **C4 and C5:** a backup is kept until keeping it is confirmed, and
    pruning stops when the kept run can't be established.
  - **C6:** the status read keeps the job-mode checks.
  - **C7:** a health result is published only in a transaction that
    checks the epoch, and row Restore uses the bounded drain.
- **Batch 6 must close the deferred items** (`http` and `compose`
  checks, and the owner's approval of a `command` check) before Stage 1
  can be accepted.

### Implementer's responses (Opus 5.5, 2026-11-17)

One fix commit on top of `6dd0169`; Batch 4 waits (stashed).

- **P324-C1 (High): a fresh read under the lock.** A Restore from the row
  now reads dpkg's record as root through the wrapper (`deb-installed`)
  once the run is reopened under the host's lock, before it stops or
  restores anything. Every package the run's update installed must still
  be at the version the ledger recorded in that update's `apt-upgrade`
  effect set. If one changed, or the read finds nothing, the recovery ends
  with nothing changed: the run keeps *updated*, its detail says why, and
  the lock is released. Until the restore begins, the reopened run is not
  treated as an unresolved host (a Stop then changes nothing). The row's
  cached read no longer decides anything. **Test:**
  `a_row_restore_reads_the_installed_state_again_first` (another updater
  installed a newer version: only the read is sent).
- **P324-C2 (High): bound to the run, backup, machine and item.**
  - **The offer:** the run is chosen by the item the record's current
    card names (its host and item key, in the current catalog), never by
    the record id. A card edited to another package is another item, with
    no run. The offer (`RowOffer`: run, host, item key, the backup's
    manifest SHA-256) is on the page and goes back with the request.
  - **The request:** `restore_from_row` checks it against the current
    offer in the same immediate transaction that takes the lock; anything
    different is refused as changed since the page was shown.
  - **Health:** the restore's health is published only if the record's
    current card is still the one the run updated (its SHA-256).
  - **Tests:** the stale offers (another run, backup or item) in
    `a_not_working_row_restores_the_last_kept_update`;
    `a_row_restore_follows_the_current_cards_item`.
- **P324-C3 (High): process identity.** `proc-read` reads each process
  through one open descriptor of its `/proc/<pid>` directory, so every
  read names that process and fails once it has exited, rather than
  reaching a new process given the pid.
  - **Same process throughout:** its start time is read first and last
    and must be equal.
  - **The executable's file:** the file its `exe` link opens (device and
    inode) must be the host's current file at that path, as the wrapper
    sees it. That refuses a replaced executable and other bytes bound at
    the same path in another mount namespace.
  - **The host's root:** its `root` must be the host's `/`.
  - **Tests:** the rules run over a `Source` trait (a fake host in the
    unit tests): `only_the_hosts_own_executable_counts` (mount
    substitution, replacement), `other_roots_and_reused_pids_never_count`
    (another root, a start time that changed while read, the host's root
    unreadable), plus the real host's own process.
- **P324-C4 (Medium): a failed mark is said and made good.**
  - **`backup-keep` now names the run it marks.** The signer allows the
    run's own backup once it is recorded, or an earlier run's only before
    the current run records one.
  - **A mark that fails:** the run still ends *updated* (the update was
    verified), and its detail says the backup could not be kept.
  - **The item's next run:** before it backs anything up (a backup prunes
    the older runs), it marks the last successful run whose mark failed,
    and does not start while it cannot. Nothing is backed up, so nothing
    is pruned. A backup the wrapper no longer has (`backup_unusable`) is
    recorded and passed over.
  - **Row Restore** counts a mark made by a later run.
  - **Tests:** `a_failed_keep_is_said_and_made_before_the_next_backup`,
    `the_next_run_keeps_an_unkept_backup_first` (refused: not started;
    gone: goes on; made: goes on), and the namespace test's mark by a later
    run.
- **P324-C5 (Medium): an unreadable mark stops pruning.** `kept_run` tells
  an absent mark (`Ok(None)`) from one that cannot be read or does not
  name a run (`Err`). Then the prune removes nothing and says so. **Test:**
  `last_success_backup_kept`, with a malformed mark and two more backups
  (nothing pruned).
- **P324-C6 (Medium): job modes kept.** The unit's own `OnSuccessJobMode`
  and `OnFailureJobMode` check is its own function, `job_modes`, which the
  status read runs after `full`. **Test:**
  `a_status_read_still_refuses_an_unsafe_named_unit` (`isolate` on each,
  `ignore-dependencies`).
- **P324-C7 (Medium): atomic publication, and the drain.**
  - **The daily health run** publishes through `end_read_with_health`,
    which ends the read and records its result in one transaction, only
    if its epoch still holds.
  - **The restore's confirmation** is published by the run itself
    (`publish_restore_health`), in a transaction that checks that the run
    still holds the host's lock and that the card is the one it updated.
    This happens before the run's end releases the lock; the route
    publishes nothing.
  - **Row Restore** now takes the lock after the bounded drain, as an
    update does.
  - **Tests:** `a_health_result_is_published_with_its_epoch_check`, and
    the lock check in `a_row_restore_follows_the_current_cards_item`.

**Checks:**
- `fmt --check`, `clippy -D warnings` and the workspace tests (both skip
  variables) all exited 0;
- 4 `SKIPPED` lines;
- totals: 161 results, 2741 passed, 0 failed, 24 ignored;
- the release check's test passed.

**VM** (the test VM, rolled back before and after; all four release
binaries rebuilt):
- **Smoke and health:** as in Batch 3. The three cards passed step 8 (the
  process check through the new `proc-read`). The daily health run
  published 3 passing results, and no read found nothing in the session.
- **A1 passed:** the checks were sampled before the backup, and the
  backup was marked kept by run.
- **Row Restore** (udpi-demo-a's unit stopped, so the row read *Not
  working since …*):
  - The page's offer named the run, host, item key and manifest.
  - **C1:** with 1.3-1 installed outside the desk, the Restore read
    dpkg's record under the lock and ended with nothing changed. The
    detail read *udpi-demo-a is 1.3-1 now, not 1.1-1, which the update
    installed*; the lock was released and 1.3-1 left in place.
  - With 1.1-1 put back, the next Restore (recovery 2) restored 1.0-1 and
    confirmed it, published the row's health while holding the lock, and
    released it. The row no longer read *Not working*.
- **A6 passed** as before.
