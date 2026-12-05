# GPT-6 Astra review P326: the P325 fixes to Stage 1 Batch 3 (changes required)

- **Review:** GPT-6 Astra, round P326 (2026-11-17), in its own checkout,
  of `git show a7f3f48`, the answers to P325, written by Opus 5.5
  through a helper session. Code read only.
- **Verdict:** **changes required**.
  - **Closed:** P324-C3 and C4, and P325 findings 3 to 6.
  - **Still open:** P324-C1 and C7, and P325 findings 1 and 2.
  - **New findings:** three high, on the restore's baseline, a second
    unchecked package restore and the unchanged covered packages; and
    one medium, on the owner's card-save check.
- **Responses:** in Part 2.

---

## Part 1 — Review text (P326)

> **P326 verdict: changes required**, including for this non-deployable intermediate Batch 3.
>
> Reviewed `a7f3f48` against `7e78cbe`, including the P324/P325 history and DESIGN §15. No edits, commits, builds, tests or host access. Reported test and VM results were not independently rerun.
>
> | Open item | Status | Reason |
> |---|---|---|
> | P324-C1 | **Open** | The baseline can capture later external changes, and Restore still has unprotected paths described below. |
> | P324-C3 | **Closed** | Executable identity is compared before and after inspection. The real-kernel exec test and reported mount/overlay cases address the validation gap. |
> | P324-C4 | **Closed** | Unresolved keep failures block pruning-producing work; ordinary read errors no longer establish absence. |
> | P324-C7 | **Open** | Scheduled/manual Re-check publication is fixed, but owner card-save checks still publish without epoch protection. |
> | P325-1 | **Open** | All covered packages are read, but the baseline is not bound to the verified state, and unchanged packages disappear from the signed precondition. |
> | P325-2 | **Open** | The signed restore improves the first operation, but a successful result is followed by another restore without the expected state. |
> | P325-3 | **Closed** | Run-scoped dependency reads are authorized and chunked at 64 names; the 70-dependency test exercises the signer. |
> | P325-4 | **Closed** | `backup_gone` requires `NotFound`; unreadable, malformed and unusable backups retain the blocking behavior. |
> | P325-5 | **Closed** | Both scheduled and manual Re-check use the atomic completion path. The separate owner-edit path is P326-C4 below. |
> | P325-6 | **Closed** | Unchanged cancellation/refusal closes the recovery and transactionally restores the historical run’s outcome and eligibility. |
>
> 1. **P326-C1 — High: the baseline can adopt an external update as this run’s verified state.**
>
>    Location: `update-desk/crates/ud-exec/src/run.rs:2556`.
>
>    Verification succeeds on version 2. Before `record_baseline` reads dpkg, another updater installs version 3. The baseline records 3 without comparing it with the verified version or this run’s accepted effects. A later Restore consequently accepts 3 and downgrades it to the backup’s version 1—the external update this guard was supposed to preserve. Separate chunks can also observe different package-manager states.
>
>    **Required fix:** bind the baseline to the verified update’s state. Establish expected states from the backup and accepted update effects, validate them under package-manager exclusion, and refuse drift or incomplete evidence. Add races after verification and between chunks.
>
> 2. **P326-C2 — High: successful row Restore performs a second package restore without the expected state.**
>
>    Locations: `update-desk/crates/ud-exec/src/run.rs:4368` and `update-desk/crates/ud-exec/src/run.rs:3929`.
>
>    After `row_packages()` successfully restores version 2 to 1, `recover()` calls generic `restore()`. That stops the health unit and sends another `RestoreApt` through `desk_root`, with no expected effect set. If another updater installs version 3 between these operations, the second request derives a fresh plan and restores 3 to 1.
>
>    The second request remains cryptographically signed; it lacks the safety precondition.
>
>    **Required fix:** execute the package restore once. Continue with path restoration, service handling and verification without issuing another unrestricted package restore. Add a regression that introduces an external update after the first restore reply and asserts no second package mutation.
>
> 3. **P326-C3 — High: unchanged covered packages are not checked under apt’s lock.**
>
>    Locations: `update-desk/crates/ud-exec/src/run.rs:2629`, `update-desk/crates/ud-root/src/step.rs:1555` and `update-desk/crates/ud-root/src/verify.rs:529`.
>
>    The backup contains A1/B1 and the baseline is A2/B1. `expected_restore()` signs only A2→A1. The wrapper’s early plan sees that state and passes. Another updater then installs B2 before apt acquires its lock.
>
>    The hook checks A’s transaction but carries no B1 precondition. A can therefore be downgraded before the final backup verification discovers B’s mismatch. The operation changes the host instead of refusing unchanged.
>
>    **Required fix:** carry the complete baseline separately from the mutation effect set, including unchanged and absent packages. Compare that baseline under package-manager exclusion before mutation. Add a race changing an otherwise untouched covered package between planning and apt admission.
>
> 4. **P326-C4 — Medium: owner card-save checks bypass epoch-protected publication.**
>
>    Location: `update-desk/crates/ud-web/src/routes/monitoring.rs:1618`.
>
>    `checked_edit()` acquires checker evidence without admitting a host read, then calls ordinary `finish_card_check`. An owner save can read version 2 and passing health, overlap a Restore to version 1, then save the old observations and checker result. Restore does not change the catalog revision, so the catalog revision check does not reject this ordering.
>
>    **Required fix:** admit owner checker acquisitions under the host epoch and atomically validate it with result/catalog publication. Abandon overlapping evidence. Cover both successful saves and failed checker results.
>
> On the apt-hook question: the relevant guarantee is continuous **frontend-lock exclusion across all dpkg calls**. `Pre-Install-Pkgs` is a transaction hook; this patch does not establish a fresh validation before every dpkg child. The wrapper’s later configure/trigger stage reacquires the frontend lock and compares database state. The new expected-restore namespace test uses apt stubs, so a real multi-dpkg contention case remains necessary to substantiate the locking claim. Regardless, that lock cannot protect baseline information omitted from the hook’s request.

---

## Part 2 — Responses

- **The four findings, and a real contention test with more than one
  dpkg call, go to the implementer.** They are fixed in a separate commit
  ahead of Batch 4, then re-reviewed (P327).

### Implementer's responses (Opus 5.5, 2026-11-17)

One fix commit on top of `0b5ab02`; Batch 4 waits (stashed).

- **C1 (High): the baseline bound to the verified update.**
  - **The expected state comes first.** After a verified update, the run
    works out the state that update left, before it reads anything: each
    covered package at the candidate of the update's accepted effect set
    (from its ended, unrefused `apt-upgrade`), or else at its backed-up
    state. Absent packages are absent. No accepted effect set recorded:
    drift.
  - **The reads only confirm it.** dpkg's record of every covered
    package is then read in requests of at most 64 names. Any package
    that differs from the expected state, in any request, a package the
    reply leaves out, a half-installed record, or a read that fails, is
    recorded as the baseline's `error` (drift), never as its state. An
    external update after verification is therefore never adopted, and
    chunks that saw different states cannot both agree with the one
    expected state.
  - **Under exclusion:** these reads are not taken under apt's lock, and
    need not be. They can only reject. The check that matters is the
    restore's: the baseline is checked under apt's frontend lock before
    dpkg runs (C3).
  - **A Restore from the row** is refused, nothing changed, when the
    baseline is missing or records drift.
  - **Tests:** `a_baseline_that_drifted_after_verification_refuses_the_restore`
    (another version installed between verification and the baseline
    read: drift recorded; the row Restore is refused with nothing sent) and
    `a_baseline_whose_chunks_disagree_is_drift` (70 dependencies; the
    second request sees a dependency changed: drift).
- **C2 (High): the package restore runs once.** A row Restore's signed
  `restore-row` is the recovery's only package restore. On its success
  the recovery records that the packages are restored. The generic
  restore then stops the health unit, restores paths, starts it and
  verifies, with no second `RestoreApt`. **Test:**
  `a_row_restore_restores_the_packages_once` (another updater installs
  a newer version after the first restore's reply: one `restore apt`
  sent, no second; the verification finds the newer version, so the run
  is *failed, not restored* and the host quarantined, and that version is
  not downgraded). The flag lives in the recovery's own run of the
  executor: a desk that stops mid-recovery never resumes it (the run
  ends *outcome unknown*, nothing replays), and a new Restore is a new
  recovery, signed again. **On the test VM:**
  the restored run's ledger holds one `restore apt` per recovery, then
  `service stop`, `service start`, the version read and the health reads.
- **C3 (High): the whole baseline under apt's lock.**
  - **The signed request:** `restore apt` now carries the whole
    baseline (`Act.baseline`, every covered package with its expected
    version or absence), apart from the effect set. The signer allows
    one only with an effect set, on `RestoreApt`, and its packages must
    be exactly the covered ones. The wrapper refuses a baseline on any
    other verb, and an empty or malformed one.
  - **Checked twice:** the wrapper checks it against dpkg's record
    before it plans, and passes it to its `apt-verify` hook in the
    checked set. Under apt's frontend lock, before dpkg runs, the hook
    checks the transaction (as before) and then every baseline package.
    Any difference refuses `effect_set_changed` naming the package, and
    dpkg never runs.
  - **Test:** `a_row_restore_holds_its_whole_baseline` (namespace, the
    covered but untouched `demo-lib`):
    - changed before the restore: refused, apt never called;
    - changed between the wrapper's plan and apt's admission (the stub
      apt changes it as it starts): the hook refuses naming `demo-lib`,
      and dpkg never runs.
- **C4 (Medium): the owner's card-save check under the host's epoch.**
  - **Admitted as a read:** `checked_edit` now admits a read on the
    host's lock key before the checker starts. A busy host (an update, a
    restore or apt maintenance) is refused at once.
  - **Published with its epoch:** every end goes through
    `finish_card_check_read`. In one transaction, it ends the read,
    checks its epoch, and saves the check's result and, on a pass, the
    catalog. An overlapped read saves neither; its run is abandoned, and
    the owner is told to check again. A request dropped mid-check (the
    owner's connection closed) still ends its read.
  - **Test:** `an_owner_check_overlapped_by_an_operation_saves_nothing`
    (busy: refused; maintenance taken while the card is checked: nothing
    saved, for a passing card and for a failing one). The existing
    card-save tests cover the unoverlapped saves.
- **The apt hook: exclusion is continuous across apt's dpkg calls, not
  after apt exits.** (Corrected and superseded by the follow-up below:
  the second dpkg call was the wrapper's own, and the desk's unit stop
  and start ran over the outside change.)
  - **The contention case on the test VM:** a row Restore from 1.1-1 to
    1.0-1, with a 20-second postinst. Once the restore's dpkg started, a
    contender tried `dpkg -i` of 1.3-1 and `apt-get install` once a
    second.
    - apt ran dpkg twice: unpack at 09:56:06, then configure from
      09:56:07 to 09:56:27.
    - Every attempt in that time was refused on the lock, 21 rounds of
      both (`apt-get`: *Unable to acquire the dpkg frontend lock*;
      `dpkg -i`: *lock held by another process*).
  - **The gap:** at 09:56:28, after apt exited, the contender's
    `dpkg -i` took the lock and installed 1.3-1. The restore's
    verification found it: dpkg read `iF`, then 1.3-1. Recovery 2 ended
    *failed, not restored*, the host quarantined, and the row still
    reads *Not working*.
  - **Plainly:** the desk shows frontend-lock exclusion from before dpkg
    runs (where the hook checks the transaction and the whole baseline)
    through apt's last dpkg call. It does not show exclusion after apt
    exits: through the wrapper's own trigger stage, its post-check, and
    the desk's verification. A change there comes after the restore's
    mutation. It is found (*not restored*, the host quarantined), not
    prevented.
  - **Proposed design limit:** this as the stated limit for Batch 3,
    since the change is caught: the row Restore never downgrades over
    it, and the quarantined host waits for the owner (Restore of the
    quarantined run, or Accept), as any unresolved host does.
  - **Proposed follow-up (needs a ruling and VM evidence):**
    - the wrapper takes dpkg's frontend lock itself, before its early
      check;
    - it runs apt with `DPKG_FRONTEND_LOCKED` set, so apt and its dpkg
      calls run under the wrapper's lock;
    - it holds the lock through its trigger stage and a post-check of the
      restored state, so the wrapper's reply confirms the state under
      exclusion.
    The desk's own later read would still be outside the lock, as any
    read after an operation is.

**Checks:**
- `fmt --check`, `clippy -D warnings` and the workspace tests (both skip
  variables) all exited 0;
- 4 `SKIPPED` lines;
- totals: 161 results, 2751 passed, 0 failed, 24 ignored;
- the release check's test passed.

**VM** (the test VM, rolled back before and after each session; all four
release binaries rebuilt):
- **A1 passed:** updated and verified, its checks sampled, the baseline
  recorded and the backup kept.
- **Row Restore, refusal case:** with 1.3-1 installed outside the desk,
  the signed restore (with the baseline) was refused and nothing was
  stopped. The run kept *updated, verified by the desk*, recovery 1
  recorded *refused*, and the lock was released.
- **Row Restore:** with 1.1-1 put back, recovery 2 restored 1.0-1 with one
  package restore and confirmed it, and the row cleared.
- **The contention case:** as above.

### Follow-up on the coordinator's questions (Opus 5.5, 2026-11-17)

A second fix commit on top of `cd57f21`; Batch 4 stays stashed.

- **What ran after the outside install** (the contention case run again
  with the commands' and the wrapper's times recorded; the same case as
  above, at 11:30 UTC):
  - **The wrapper's restore** (one request, 11:30:02.39 to 11:30:24.14):
    - apt's package step made **one** dpkg call, the unpack (11:30:03).
    - The configure (11:30:03 to 11:30:23) was the wrapper's own `dpkg
      --configure`, in its configure and trigger stage, under its own
      frontend lock. That stage took the lock without waiting, and first
      compared dpkg's database with the state right after apt.
    - The earlier text's "apt ran dpkg twice" was therefore wrong. The
      case shows exclusion across apt's call and the wrapper's, not
      across two calls of apt's.
  - **The outside install** began at 11:30:24 (the unpack to 1.3-1; its
    postinst ran until 11:30:45), after the wrapper's last mutation and
    in the second its unit ended. No wrapper mutation ran after it.
  - **The desk's mutations ran over it.** Nothing compared first, and
    neither was refused:
    - `service stop` (admitted 11:30:25.79);
    - `service start` (admitted 11:30:28.19).
    Only the version read after them found the change (`iF`, then
    1.3-1). No path restore was sent, since this card covers no paths;
    the desk sends one between the stop and the start.
  - **So this is not a limit; P325-2 stays open** for the desk's own
    steps after the package restore. The earlier text's "found, not
    prevented" understated it.
- **The probe of `DPKG_FRONTEND_LOCKED`** (apt 3.0.4, dpkg 1.22.22, on
  the test VM). A holder process took the frontend lock and ran:
  - **P1:** `apt-get install` with the variable set. apt refused, *Unable
    to acquire the dpkg frontend lock*: **apt 3.0.4 ignores the
    variable** for its own locking.
  - **P2 (control):** the same without the variable, refused the same
    way.
  - **P3:** the holder also held the database lock. apt still failed on
    the frontend lock, so this shows nothing about the inner lock.
  - **P4:** under the holder's lock, without the variable, `apt-get -s`
    and `apt-get download` ran; `--download-only` was refused on the
    frontend lock.
  - **P5:** `dpkg -i` with the variable ran under the holder's lock:
    **dpkg honours it**.
  - So the helper-held lock as ruled (apt run with the variable) cannot
    be built: apt never runs under a lock someone else holds.
  - **P6, an option, not the ruled design.** The holder took the frontend
    lock and apt's archive lock, and ran apt with `-o Debug::NoLocking=true`
    and the variable in its environment, which apt's dpkg calls inherit.
    - That apt made two dpkg calls (unpack, then configure).
    - dpkg held the database lock during each (119 samples of
      `/proc/locks`); apt itself took no lock (no sample).
    - A contender's `dpkg -i` and `apt-get install` were refused once a
      second in every saved line (10:58:10 to 10:58:15). apt exited at
      10:58:17 and the holder released at 10:58:23. dpkg.log shows no
      other dpkg run until 10:58:24, when the contender's install began.
    - P4 bears on it: `--download-only` is refused under a held frontend
      lock, so the shape must say where the wrapper takes the lock
      relative to the download (after it, for `apt-upgrade`).
    - **What it changes:** apt then holds nothing of its own, and the
      archive lock becomes the wrapper's. Between apt's dpkg calls the
      database lock is free, as it already is between the wrapper's own
      dpkg calls (DESIGN 14.4's residual for a program ignoring the
      frontend lock).
    - **Not shown:** it ran a bare `apt-get install`, not the wrapper's
      package step with its hook, `--no-download` and deferred triggers.
    - Not built: it needs a ruling.
- **Fixed in this commit:**
  - **The window between apt's exit and the wrapper's read after it**
    (found by reading the code, not on the VM). The read after the
    package step skipped the effect set's packages (the hook binds
    them). An outside change to one in that window was found only by the
    final check, after the configure and trigger rounds had run.
    - Now each effect package must be as the transaction left it (at its
      candidate; a removal not on disk) before the configure and trigger
      stage runs anything. Otherwise: `apt_transaction_mismatch`, or
      `restore_unverified` for a restore, naming it.
    - The repair's `-f install` is not changed (**designer's call**).
    - A reinstall at the same version stays invisible, DESIGN 14.4's
      stated residual.
    - **Test:**
      `an_effect_package_moved_after_the_package_step_runs_no_trigger`
      (namespace: refused, naming the package; no configure, no trigger
      run). The stub `apt-get` now also sets the effect rows after the
      step (`/stub/apt/install.set`), which the upgrade and install
      fixtures use.
  - **A later Restore after the packages were restored.**
    - The in-memory "restored" flag only covers the recovery that set
      it. The P326-C2 answer's account of a desk death holds: the run
      ends *outcome unknown*, nothing replays.
    - But the owner's next Restore of the quarantined run (after a desk
      death, or after a failed confirmation such as the contention
      case's) sent an unguarded `restore apt`. It would have downgraded
      1.3-1 to 1.0-1.
    - Now the desk reads the run's ledger. If the last command that may
      have changed packages is a package restore that succeeded, the
      next one is signed as no change (an empty expected set), with the
      backed-up state as the baseline, and sent before any unit is
      stopped. Another package manager's change since is refused,
      nothing changed.
    - A restore that is uncertain, failed or changed without succeeding
      leaves the state unknown. The next Restore is then unguarded, as
      after a failed update: it restores the backup over whatever is
      there.
    - **Test:** `a_row_restore_restores_the_packages_once`, extended with
      the owner's Restore of the quarantined run. One `restore apt`, with
      `[]` and the baseline; refused; no `service stop`; 1.4.0 kept; still
      quarantined.
    - **On the test VM:** recovery 3 of the contention case sent only
      that restore (`[]`, baseline `udpi-demo-a 1.0-1`). It was refused
      `effect_set_changed`; 1.3-1 was kept, the host stayed quarantined,
      and nothing was stopped.
- **Disclosed:**
  - The wrapper's effect check above was not asked for. It also changes
    `apt-upgrade`'s and `apt-install`'s refusals in that window, and the
    stub `apt-get` changed with it.
  - **A restore refused after it changed something leaves the next
    Restore unguarded** (by the code; not run): for example a
    `restore-row` refused `apt_locked`, when an outside package manager
    takes the lock between apt's exit and the wrapper's relock, or
    `restore_unverified` from the new check. The ledger then leaves the
    state unknown, and the owner's next Restore stops the unit and
    restores the backup over whatever is installed, an outside version
    included. One option (needs a ruling): read the covered packages
    first; if each is at the run's baseline or its backed-up version,
    sign the restore from that read, else send nothing. That leaves a
    half-configured package to Accept alone.
  - The change ending the owner's check's read on a dropped request (in
    `cd57f21`) was not asked for. It is web-only, and the
  binaries of `cd57f21`'s VM runs did not include it. This commit's VM
  runs do.
- **Rulings needed** (Batch 4 waits, its apt lock handling with them):
  1. P6's shape for the wrapper-held lock (`Debug::NoLocking`, the
     archive lock the wrapper's, the database lock free between apt's
     dpkg calls), or the stated limit.
  2. A guard for the desk's unit stop, path restore and start after the
     package restore. For example, each carries the baseline (the
     backed-up state), and the wrapper takes the frontend lock, compares
     and acts under it, as the restore does. Without one, P325-2 stays
     open.
  3. The same shape for `apt-upgrade-system`, and for the restarts of
     tracked units after it.
  4. What the next Restore sends after a restore refused with a change
     (above).

**Checks** (this commit):
- `fmt --check`, `clippy -D warnings` and the workspace tests (both skip
  variables) all exited 0;
- 4 `SKIPPED` lines;
- totals: 161 results, 2752 passed, 0 failed, 24 ignored;
- the release check's test passed.

**VM** (rolled back before and after each session; all four release
binaries rebuilt):
- **A1 passed.**
- **Refusal case passed:** as at `cd57f21`.
- **The contention case and recovery 3:** as above.
- **Row Restore:** recovery 2 restored 1.0-1 with one package restore
  (`restore-row`, then `service stop`, `service start`, the version read
  and the health reads), confirmed it, and the row cleared.

### The DESIGN 15.2.8 build (P328's accepted block; Opus 5.5, 2026-11-17)

A third fix commit, on top of `e1fd9b1` (DESIGN at `0600081`); Batch 4
stays stashed and out of it. It builds the block, and with it answers the
findings still open in code.

**The open findings, each to code and evidence:**
- **P324-C1** (a Restore downgrading an outside update) and **P326-C1**
  (the baseline bound to the verified update):
  - *Code:* a restore starts only from a state the ledger establishes
    (`Desk::expectation`, `Desk::restore_start` in `ud-exec/src/run.rs`).
    Its package restore is signed with that state as its comparison
    vector and with the restore it expects; the wrapper compares the
    vector before planning and again in its hook under apt's lock
    (`verify::vector_holds`).
  - *Evidence:* `a_row_restore_reads_the_installed_state_again_first`;
    on the test VM, with 1.3-1 installed outside the desk, the Restore
    from the row was refused `host_changed` naming `udpi-demo-a`, nothing
    was stopped, and the run kept *updated, verified by the desk*.
- **P325-2** (later steps of a restore without the expected state) and
  **P326-C2** (a second, unchecked package restore):
  - *Code:* every unit stop, path restore and start after the package
    restore carries the backed-up state, and the wrapper compares it
    under the frontend lock and acts holding it (`step::guarded`). A
    restore with nothing left to restore sends no package restore
    (`packages_restored` and the ledger flag are gone).
  - *Evidence:* `a_row_restore_restores_the_packages_once`,
    `drift_before_the_path_restore_or_the_start_sends_nothing_more`,
    `after_a_successful_package_restore_only_the_backup_is_admissible`;
    on the VM, drift injected before the stop, the path restore and the
    start (below).
- **P326-C3** (the whole baseline under apt's lock): the hook compares
  the whole vector, unchanged and absent packages included, settled
  (`a_row_restore_holds_its_whole_baseline`, now `host_changed`).

**The block, as built:**
- **The comparison vector** (`ud_root_proto::message::Vector`): the
  covered part, and Batch 4's excluded and tracked parts, typed and
  refused by the signer until Batch 4.
  - The signer's `vector_gate` signs no apt-workflow mutation (package
    step, path restore, unit start, stop or restart) of a run whose
    backup covers packages without one, and no package restore without
    its expected restore. Only those verbs carry one; its covered part
    is exactly the run's covered packages.
  - **Test:** `the_comparison_vector_gate`.
- **Phase predicates** (`verify::StatePhase`; `settled_status`, one
  definition for the wrapper and the desk):
  - *settled:* installed at the version with no pending triggers and no
    error flag, or not on disk for an absence;
  - *after the package step:* an effect package installed or unpacked
    at its candidate; any other vector package installed or with
    deferred triggers at its version;
  - never half-installed or with an error flag, whatever the version.
  - **Tests:** `a_unit_step_with_a_vector_compares_under_the_lock` (an
    other version, half-installed, an error flag, a pending trigger, an
    absence not absent);
    `the_vector_after_the_package_step_takes_only_legitimate_states`.
- **Fields bound under the lock** (trigger lists, the trigger
  interests): apt runs `DPkg::Post-Invoke` after its last dpkg call while
  it still holds the frontend lock. The wrapper adds `apt-snapshot <id>`
  there (`snapshot.rs`), which records dpkg's database and the await
  interests. Once apt has exited, the wrapper takes the lock back and
  requires the live state to be that record exactly.
  - Any difference, the lock taken by another process first, or no
    record: `host_changed`, and no later stage of the request runs.
  - **Probe on the test VM** (apt 3.0.4, a Pre-Depends pair):
    - `Post-Invoke` ran once, after apt's last dpkg call, with the
      frontend lock held by `apt-get`, after a host-configured
      `Post-Invoke` entry;
    - it also ran when dpkg failed (apt then exited 100);
    - a failing one failed apt (exit 100, *Problem executing scripts
      DPkg::Post-Invoke*).
  - **Test:** `drift_after_apts_checkpoint_stops_before_the_configure_stage`
    (namespace: an outside package changed, a trigger added, an effect
    package's status changed after the checkpoint; each refused naming
    it; no configure, no trigger run).
  - The configure and trigger stage then holds the lock through its last
    round and a post-check: for an upgrade, the vector as the transaction
    leaves it; for a restore, the restored versions and the vector.
- **Guarded steps:** a unit start, stop or restart
  (`service::perform`, once its unit walk has passed) and a path restore
  (`step::guarded`) with a vector take the frontend lock, compare
  settled, and act while still holding it. The lock held elsewhere is
  `apt_locked`, a difference `host_changed`, both with nothing done.
  - **Tests:** `a_unit_step_with_a_vector_compares_under_the_lock`,
    `a_path_restore_with_a_vector_compares_under_the_lock`.
- **On a mismatch** (the desk's `note_mismatch`: `host_changed`, or the
  lock held elsewhere on a guarded unit or path step):
  - nothing that changes the host is sent after it, only bounded reads
    (an allowlist, `read_only`);
  - an update run captures its record and ends quarantined, with no
    restore (`end_mismatch`);
  - a restore stops, with no best-effort start;
  - a Restore from the row refused so keeps the run's end and
    quarantines the host (`Store::end_row_recovery_mismatch`).
  - **Tests:** `drift_before_the_restart_stops_the_run_without_a_restore`
    (only reads after the refused restart), and the restore tests above.
- **The next Restore's admissible states** (`Desk::expectation`): the
  ledger's latest established package-operation outcome.
  - After a successful package restore: only the backed-up state.
  - After a partly completed one (a restore refused after it changed
    something, `apt_locked` after apt's exit among them): a fresh read
    in which every covered package is at its state before that
    operation or after it, signed as that exact selection and compared
    under the lock again.
  - Otherwise, or a half-configured package: refused, and nothing
    unguarded is sent.
  - **Test:** `after_a_partial_restore_the_next_restore_takes_only_a_permitted_selection`
    (before, after, a third version, half-configured).
- **The host's page** (`/hosts/{id}/install`) states the lock boundary
  and what a comparison does not prove (`install_bundle.rs`).

**Changed behaviour, disclosed:**
- A Restore from the row refused because the host changed now
  quarantines the host (until P326 it released the lock). A Stop before
  any change still releases it (P325-C6).
- A restore with nothing to restore (no package operation ran, or a
  Restore from the row restored them already) sends no package restore.
  Adapted to it:
  - three driver tests in `ud-exec/tests/run.rs`;
  - `owner_restore_route_reopens_and_restores_the_run` (`ud-web`);
  - `restore_failure_quarantines_and_skips_host` (`ud-assistant`): Pi now
    upgrades first, so the restore has something to fail on.
- After apt's package step, a frontend lock held by another process is
  `host_changed`, no longer `apt_locked`.
- The stub `apt-get` runs `DPkg::Post-Invoke` and copies
  `/stub/apt/install.post` after it (drift after the checkpoint).
- `tests/vm/make-repo.sh` adds `udpi-demo-pre` and `udpi-demo-d` (1.0-1,
  1.1-1; d Pre-Depends on pre), listed with every suite's 1.0-1 files
  and in `s1`.
- The repair's package step also runs under the relock and checkpoint,
  without a vector.

**Checks:** fmt, clippy (`-D warnings`), workspace tests 161 results,
2761 passed, 0 failed, 24 ignored, the four `SKIPPED` lines, the release
check's test.

**VM** (test VM 1, rolled back before and after each session; all four
release binaries rebuilt):
- **A real several-dpkg package step** (`udpi-demo-d` 1.0-1 to 1.1-1,
  its pre-dependency with it), `/proc/locks` sampled every 2 ms:
  - apt made three dpkg calls (unpack `udpi-demo-pre`, configure it,
    unpack `udpi-demo-d`);
  - `apt-get` held the frontend lock without a break from 13:49:02.381
    until 13:49:03.227, each dpkg taking the database lock in turn, with
    the hook before the first call and the checkpoint after the last;
  - the lock was free for 11 ms; then the wrapper held it (13:49:03.238)
    for its own configure of `udpi-demo-d` and the post-check;
  - each comparison vector was as the ledger established it: the
    backed-up state on the upgrade, the candidates on the restart.
  - On that first build, the run's restart was then refused
    `unit_query_failed` by the restart's own unit walk, after the guard
    had passed (no restart reached systemd), and the run restored and
    confirmed 1.0-1. See *The service verb's order*, below.
- **The same step under contention** (another process looping `dpkg -i`
  of `udpi-demo-a` from apt's first dpkg call):
  - it got the lock in the gap after apt's exit;
  - the wrapper's relock refused (*another package manager took dpkg's
    lock after apt's exit*), `host_changed`;
  - after it, only the record's reads (`deb-installed`, `journal-read`,
    `host-facts`), no restore; the host quarantined, the record naming
    `udpi-demo-a` changed beyond the backup.
- **Drift before each step of a Restore from the row**
  (`udpi-demo-pre` 1.1-1 installed the moment the previous command's
  unit ended):
  - before the stop, the path restore and the start in turn: each was
    refused `host_changed`, naming `udpi-demo-pre`;
  - it was the last command of its recovery each time, and the host was
    quarantined.
- **The contention case of P326 again** (`udpi-demo-a`, a 20-second
  postinst, a contender from the restore's first dpkg call):
  - refused on the lock throughout the wrapper's request
    (14:03:59–14:04:20);
  - the contender's install began as the wrapper's unit ended;
  - the desk's stop, guarded, then found the lock held: `apt_locked`, a
    mismatch, nothing more sent, the host quarantined, 1.3-1 kept.
- **The next Restore** of that quarantined run (repeated recovery):
  - no package restore was sent, since the last package operation was
    a successful restore;
  - its stop, carrying the backed-up state, was refused `host_changed`
    naming `udpi-demo-a`, and nothing more was sent.
- **The refusal case:** as under P324-C1 above, then quarantined. Accept
  released it, and the run kept its end.

**The service verb's order** (a change after the first VM session):
- On the first build the guard wrapped the whole `service` verb. Two
  guarded restarts were then refused by the restart's own unit walk:
  - the several-dpkg run's (`unit_query_failed`);
  - A6's second item's (`unit_view_stale`).
- The guard's extra read put the walk later into the request. The walk
  compares every unit its action reaches, and its re-read of them is
  where the refusal came from.
- **Now** (`service::perform`): the unit walk runs first, as without a
  vector. Then the wrapper takes the frontend lock, compares the vector,
  and runs the action while holding the lock. The walk is not loosened.
- **On the final binaries:** no `unit_view_stale` or `unit_query_failed`
  refusal in any of the three sessions. A diagnostic after each listed
  every action refused so, with the units systemd started or stopped
  while it ran: none.
- Because none recurred, there is no evidence of whether the drift those
  two refusals reacted to was the desk's own SSH sessions or its
  transient request units; the first session's logs do not say which.
- The typed retry (at most 4, `UNIT_READ_RETRIES`) applies only to
  verification's status reads (`TRANSIENT_UNIT_REFUSALS`). It does not
  apply to a restart, a stop or a start, guarded or not, and nothing
  here retries them.
- **A1 on the `a9ec318` binaries** (before this build), the same class:
  its restart was refused `unit_view_stale` as `systemd-timedated`
  deactivated mid-walk, about 30 seconds after the case's own
  `timedatectl`. With the case waiting for timedated to go idle, A1
  passed.

**The final binaries** (the checks above, the release check, all four
binaries rebuilt; three VM sessions, each rolled back before and after;
test VM 1 stopped at the end):
- **Batch 1 and 2 apt cases:**
  - **A1 and A3 passed:** updated and verified, on local time; outside
    the desk only `udpi-demo-a` changed.
  - **A6 passed:** the failing version restored and confirmed (*failed,
    restored*), and the second item then updated.
  - **A15 passed:** a partial record (*journal failed*, named), then the
    restore.
  - **A7 passed:** *failed, not restored*, the host quarantined, the
    other item *skipped*. With the kept file put back, the owner's
    Restore restored and confirmed. It started from the upgrade's
    established state, and its package restore carried the vector.
  - **A12 passed:** the duplicate enrolment refused; the read in flight
    *overlapped* and run again; two batches serialized.
  - **A13 passed:** both Stops ended *stopped after change*; the
    Restore, and the owner's Accept; the desk restart's command
    followed to its end, then Accept.
  - **A14 passed:** *uncertain*, quarantined, no restore sent; then
    Accept.
- **The several-dpkg case:**
  - updated and verified (`udpi-demo-d` and `udpi-demo-pre` 1.1-1);
  - apt made three dpkg calls under one unbroken frontend hold by
    `apt-get` (00:44:39.572 to 00:44:40.634);
  - the lock was free for 3 ms before the wrapper held it for its
    configure and post-check;
  - the guarded restart held the lock for its action (126 ms) and
    passed.
- **Its contention variant** started its contender too early this time:
  the script's 30-second wait for apt's first dpkg call ran out first.
  apt then found the lock held and refused before any change
  (`apt_locked`, *not started*). The package step's code is the same
  as on the first build, whose run is the detection evidence above.
- **Drift before the stop, the path restore and the start:** each
  refused `host_changed`, naming `udpi-demo-pre`, as the last command
  of its recovery; the host quarantined each time.
- **The plain Restore from the row:**
  - the refusal case first: `host_changed`, quarantined, then Accept;
  - with 1.1-1 put back, the next Restore sent one package restore
    (`restore-row`, its vector the update's state). The guarded stop
    and start, each carrying the backed-up state, followed, then the
    reads.
  - The run ended *failed, restored* (restored and confirmed).
