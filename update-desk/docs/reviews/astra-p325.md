# GPT-6 Astra review P325: the P324 fixes to Stage 1 Batch 3 (changes required)

- **Review:** GPT-6 Astra, round P325 (2026-11-17), in its own checkout,
  of `git show 36b7ebf`, the answers to P324, written by Opus 5.5
  through a helper session. Code read only.
- **Verdict:** **changes required**. P324-C2, C5 and C6 are closed. C1,
  C3, C4 and C7 stay open. Six findings follow: two high (the restore
  scope, and the window after the fresh read) and four medium.
- **Responses:** in Part 2.

---

## Part 1 — Review text (P325)

> **P325 verdict: changes required**, including for this non-deployable intermediate Batch 3.
>
> Reviewed `36b7ebf` against `6dd0169`. No edits, commits, builds, tests or host access. The implementer’s test and VM results were not independently rerun.
>
> | P324 finding | Status | Assessment |
> |---|---|---|
> | **C1** | **Open** | The fresh root read is an improvement, but misses backed-up packages outside the upgrade effect set and leaves an external-updater window. It also cannot read ordinary dependency effects under the current signer rules. |
> | **C2** | **Closed** | Selection follows the current card’s host/item identity. The transaction checks the submitted run and manifest, and Restore publication checks the current card hash. |
> | **C3** | **Open — validation gap** | Pinning the process directory addresses PID reuse; deleted-path and file-identity checks address ordinary replacement. However, the fake tests assume the identity semantics they need to establish. They do not validate overlay backing-file behavior, host-namespace bind mounts, or executable changes during inspection. Process start time does not change across `exec`. I am not claiming a demonstrated overlay bypass from this read-only review; real kernel fixtures are needed to close the broader claim. |
> | **C4** | **Open** | Retrying before the next backup is sound, but `backup_unusable` does not establish absence. Treating it as permanently “gone” can abandon protection of an existing backup. |
> | **C5** | **Closed** | Unreadable or malformed keep marks now stop pruning. |
> | **C6** | **Closed** | Status explicitly validates both job modes; negative cases cover the reported regression. |
> | **C7** | **Open — partially fixed** | Dedicated health-result publication and Restore publication now have the required transaction/lock protection, and row Restore drains. Card re-check publication still separates the epoch check from saving its result. |
>
> The remaining findings, ordered by severity:
>
> 1. **High — Restore checks fewer packages than it can change.**
>    Location: `update-desk/crates/ud-exec/src/run.rs:2544`.
>
>    A card names packages A and B. Both are backed up, but only A needs upgrading, so B is absent from the upgrade effect set. Another updater subsequently upgrades B. The new guard checks A only and passes; `restore_effects` nevertheless restores every differing package in the manifest, including B.
>
>    **Required fix:** compare the complete restore scope against a recorded post-update baseline, including packages that the update left unchanged and relevant absence states. Refuse incomplete evidence.
>
> 2. **High — An external update can still occur after the fresh read.**
>    Location: `update-desk/crates/ud-exec/src/run.rs:4217`.
>
>    The read confirms version 2. Before the later Restore command, another package manager installs version 3. The desk’s host lock does not exclude that updater. Restore then derives its plan from the new installed state and can validly downgrade 3 to the backup’s version 1; its existing effect-set checks do not compare against the earlier version-2 expectation.
>
>    **Required fix:** carry the expected state into the signed restore operation and validate it under package-manager exclusion maintained through mutation. Service stopping must follow that protected validation if refusal promises nothing changed.
>
> 3. **Medium — Updates with dependency effects cannot pass the new Restore guard.**
>    Location: `update-desk/crates/ud-exec/src/run.rs:2557`.
>
>    Updating A also upgrades dependency D. The guard requests `deb-installed A D`, but `within_packages` permits only the card’s `update.packages`; D therefore causes signing to fail even when the host is unchanged. Additionally, one request cannot accommodate effect sets exceeding the protocol’s 64-argument limit.
>
>    **Required fix:** authorize this read against the run’s validated restore/effect scope, without widening unrelated reads, and chunk requests within protocol bounds. Add dependency and large-effect-set cases.
>
> 4. **Medium — “Unusable” permanently suppresses retention recovery without proving the backup is gone.**
>    Location: `update-desk/crates/ud-exec/src/run.rs:2602`.
>
>    A successful update’s keep mark fails. On the next attempt, a temporary manifest-read error produces `backup_unusable`; the desk records `gone: true` and continues. Later attempts never retry that mark because `unkept_update` excludes any target with a `gone` record. Once readable again, the still-existing backup becomes ordinary pruning history and can be deleted without another successful update.
>
>    A genuinely missing backup is different: the failed keep operation does not erase the previous keep marker.
>
>    **Required fix:** distinguish positively established absence from unreadable, invalid or otherwise unusable material. Preserve retention protection and block pruning-producing work when existence is unresolved.
>
> 5. **Medium — Card re-check results still publish outside the epoch transaction.**
>    Location: `update-desk/crates/ud-web/src/scheduled.rs:637`.
>
>    A re-check finishes its reads and passes `published()`. Restore or another mutation then takes the lock. Afterwards, `finish_card_check` saves the old version observations and checker result, including step-8 health evidence, without checking the epoch. The dedicated `health_results` fix does not cover this publication path.
>
>    **Required fix:** end the read, validate its epoch and save—or abandon—the card-check result in one transaction. Cover the interleaving between read completion and result persistence.
>
> 6. **Medium — Stopping row Restore before mutation removes its future Restore eligibility.**
>    Location: `update-desk/crates/ud-exec/src/run.rs:5147`.
>
>    The owner starts Restore, then stops it before anything changes. With `touched == false`, the generic stopped handler concludes the reopened historical run as `stopped`. The row subsequently refuses Restore because its latest run no longer ends `updated`, although the successful update and kept backup remain intact.
>
>    **Required fix:** record cancellation on the recovery attempt while preserving the original successful run’s outcome and Restore eligibility. Add a stop-before-change case followed by another Restore attempt.

---

## Part 2 — Responses

- **All six findings, and P324-C3's validation gap, go to the
  implementer** to be fixed in a separate commit ahead of Batch 4, and
  are then re-reviewed (P326).

### Implementer's responses (Opus 5.5, 2026-11-17)

One fix commit on top of `7e78cbe`; Batch 4 waits (stashed).

- **1 (High): the whole restore scope against a recorded baseline.**
  - **The baseline:** after a verified update, and before its backup is
    marked kept, the run reads dpkg's record of every package its backup
    covers, as root. That includes the effect set's dependencies, the
    packages the update left alone, and each one's absence (a package not
    installed, or with only its configuration). The run records it as
    the backup step's `baseline`; a read that fails is recorded as such.
  - **The expected restore:** a Restore from the row builds the restore it
    expects from that baseline to the backup, for every covered package,
    in the wrapper's own form. Without a whole baseline it is refused,
    nothing changed.
  - **Tests:** `a_row_restore_reads_the_installed_state_again_first`, and
    the baseline in `verified_update_runs_backup_update_verify_in_order`.
- **2 (High): the expectation in the signed restore, held under apt's
  lock.**
  - **The signed request:** `restore apt` may now carry an effect set
    (`Verb::may_take_effect_set`), and a row Restore signs it with the
    expected restore. The signer allows only covered packages, each to
    its backed-up state.
  - **The wrapper's check:** the restore refuses `effect_set_changed`,
    before anything changes, unless its plan is exactly that set. The
    `apt-verify` hook, which apt runs while it holds dpkg's frontend lock
    and before dpkg runs, then holds the package step to the same
    transaction, each package's installed version included.
  - **No unit stopped first:** a row Restore sends that restore before
    any unit is stopped. A refusal with nothing changed ends the recovery
    unchanged. Any other failure is never retried unsigned: the host is
    unresolved, the lock quarantined.
  - **Tests:** `an_expected_restore_runs_only_as_expected` (namespace:
    exact set restores; another installed version is refused, only the
    simulation run, dpkg never). The run test above: only the expected
    restore was sent, nothing stopped, and the lock was released.
- **3 (Medium): the read's authorization and bound.** In a run,
  `deb-installed` may name any package the run's backup covers; outside
  one, still only the card's packages. The baseline is read in requests of
  at most 64 names. The desk's separate pre-restore read is gone: the
  check is now the wrapper's (2). **Test:**
  `a_large_effect_set_is_read_back_in_bounded_requests` (70 dependencies
  through the signer's own gate: two reads, a 71-package baseline).
- **4 (Medium): absence proven, not inferred.**
  - **A new refusal, `backup_gone`:** the wrapper's `backup-keep`
    answers it only when the item's key directory is there and trusted,
    and the run's directory, or its manifest, does not exist.
  - **Everything else** (`backup_unusable` included) keeps the earlier
    run's protection. The next run does not start, so nothing that
    prunes runs while existence is unresolved.
  - **Tests:** `the_next_run_keeps_an_unkept_backup_first` (gone: goes
    on; unusable: not started); `last_success_backup_kept` (a run with no
    directory is `backup_gone`).
- **5 (Medium): re-check results with their epoch.**
  `finish_card_check_read` ends the read, checks its epoch and saves the
  re-check, or abandons it, in one transaction. The scheduler uses it for
  every re-check that ran as a read. A save that fails ends the read.
  **Test:** `a_recheck_result_is_saved_with_its_epoch_check` (the lock
  taken between the reads' end and the save: abandoned, nothing saved;
  unchanged: saved).
- **6 (Medium): a stopped Restore keeps the run.** A row Restore stopped,
  or refused, before anything changed ends through
  `end_row_recovery_unchanged`. In one transaction, the recovery records
  `stopped` (or `refused`) and why; the run goes back to its own end
  (state, outcome, detail, time), keeping its eligibility; the held hold is
  released. **Test:**
  `a_row_restore_stopped_before_any_change_can_run_again` (stopped, then a
  second Restore restores).
- **7 (P324-C3's validation gap): real-kernel cases.**
  - **The executable read twice:** `proc-read` now also reads the
    executable's identity first and last; an `exec` keeps the start time,
    not the executable.
  - **Namespace test:** `an_exec_during_the_read_never_counts`, a real
    child that `exec`s `sleep` between the inspection's reads. It keeps
    its start time, its executable changes, and it does not count.
  - **On the test VM**, the card's process check (through the wrapper)
    passed with the service running the installed file. It failed in each
    of these cases:
    - a bind mount in the host's own namespace putting other bytes at the
      path, with the running process on the old file (restarted, it
      passed);
    - a process in its own mount namespace running other bytes bound at
      the same path;
    - an overlay over the executable's directory whose file was replaced
      (copied up) under the running process (restarted, it passed).
    The service started on the overlay passed.

**Checks:**
- `fmt --check`, `clippy -D warnings` and the workspace tests (both skip
  variables) all exited 0;
- 4 `SKIPPED` lines;
- totals: 161 results, 2746 passed, 0 failed, 24 ignored;
- the release check's test passed.

**VM** (the test VM, rolled back before and after; all four release
binaries rebuilt):
- **A1 passed:** the baseline was recorded and the backup kept.
- **Row Restore, refusal case:** with 1.3-1 installed outside the desk,
  only the signed restore was sent. The wrapper refused it
  (`effect_set_changed`) and nothing was stopped. The run kept *updated,
  verified by the desk*, recovery 1 recorded *refused*, and the lock was
  released.
- With 1.1-1 put back, recovery 2 restored 1.0-1 and confirmed it, and the
  row cleared.
- **The process fixtures:** as above.
