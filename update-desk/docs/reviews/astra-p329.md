# GPT-6.2 Astra review P329: DESIGN 15.2.8 built into Stage 1 Batch 3 (changes required)

- **Review:** GPT-6.2 Astra, round P329 (2026-11-18), in its own
  checkout, of `git show 901ecef`, with `cd57f21` and `a9ec318` as
  context. The commit builds the outside-change rule accepted at P328,
  written by Opus 5.5 through a helper session. Code read only. This is
  the first review on GPT-6.2 Astra, which replaces GPT-6 Astra from
  this round.
- **Verdict:** **changes required.**
  - **Closed:** P326-C2 and C3.
  - **Still open:** P324-C1, P325-2 and P326-C1.
  - **Findings:** eight high and three medium.
  - **Evidence gap:** the VM case where the change lands before
    configure, after the contender releases the lock, is still required.
- **Responses:** in Part 2.

---

## Part 1 — Review text (P329)

> **P329 verdict — changes required**, including for the non-deployable Batch 3 build. The ordinary row Restore now sends one package restore with a complete comparison vector. Three other paths still break the safety contract: a backup can stop a service before any vector exists, a checkpoint failure can trigger automatic recovery, and the wrapper can reload systemd after detecting a mismatch.
>
> I reviewed `901ecef` against `e1fd9b1`, with `cd57f21` and `a9ec318` as context. This was a local, read-only source review. I made no edits or commits, ran no builds or tests, and contacted no host, VM, or build machine. All file references below are relative to `update-desk/`.
>
> ### Earlier findings
>
> | Finding | Status | Reason |
> |---|---|---|
> | P324-C1 | **Open** | A newly recorded baseline rejects an outside version. Row Restore still accepts an older baseline that recorded the outside version as authoritative. Finding 1 gives the downgrade case. |
> | P325-2 | **Open** | On the normal locking path, the signed package precondition closes the original read-to-downgrade window. The wrapper still assumes apt took the expected lock, and some detected or uncheckable states reach ordinary recovery. Findings 3–5 apply. |
> | P326-C1 | **Open** | `record_baseline` now derives the expected versions from accepted effects and the backup. `expected_restore` does not establish that provenance for a baseline already in the ledger. |
> | P326-C2 | **Closed** | After a successful row package restore, recovery derives the backed-up state from the command ledger. An empty remaining effect set skips a second package restore. Subsequent stop, path restore, and start requests carry their own vectors. |
> | P326-C3 | **Closed** | The original omission of unchanged and absent packages is fixed. The signer requires the covered names to match the backup, and the pre-install hook checks the whole vector before accepting the transaction. Finding 4 concerns whether that hook actually has frontend-lock exclusion. |
>
> ### High-severity findings
>
> 1. **An older baseline can still authorize a downgrade of an outside update.** Before `cd57f21`, the desk stored observed versions in the same `baseline.packages` format used today. Suppose the accepted update was 1→2, but the older run observed 3 after verification. Opening that run today signs 3→1. The locked comparison passes precisely because 3 is still installed. **Required fix:** reconstruct the permitted starting state from the accepted operation and backup when consuming a baseline. Refuse a missing or inconsistent history. Cover an old-format run whose observation disagrees with its accepted effect. `crates/ud-exec/src/run.rs:2752`, `:2781`, `:4487`
>
> 2. **An apt card’s backup stop bypasses the vector gate.** With `backup.stop_unit` enabled, the desk sends `backup-stop` before `back_up` establishes package coverage. Both the desk and signer treat missing coverage as permission to omit the vector. An outside update after pre-start validation can therefore be followed by a real service stop. A failed package backup can also leave the compensating start unguarded. **Required fix:** establish the package expectation before the first unit action, and make the signer recognize an apt workflow from its run and card even before its first backup. Exercise both the stop and the failed-backup start. `crates/ud-exec/src/run.rs:3652`, `:3661`, `:3696`, `:4595`; `crates/ud-adapters/src/root.rs:1888`
>
> 3. **A missing checkpoint can become an ordinary apt failure.** After the pre-install hook accepts, an earlier host `Post-Invoke` hook can fail before the desk’s hook runs. The desk’s checkpoint writer can also fail. When apt exits unsuccessfully and the record is missing, `package_step_checked` returns apt’s error. A failed live reread also returns before the missing-record branch. The desk can then read a settled partial selection and issue a stop or automatic restore. **Required fix:** once the pre-install hook accepted, make an absent, unreadable, or uncomparable checkpoint a terminal guard failure regardless of apt’s exit status. Preserve apt’s error as secondary evidence. Test a failed dpkg call with a valid checkpoint separately from a failed or skipped checkpoint, and assert the subsequent command sequence. `crates/ud-root/src/step.rs:975`, `:979`; `crates/ud-exec/src/run.rs:4568`, `:5104`
>
> 4. **The hooks assume apt owns the frontend lock.** The mutating invocation pins the lock timeout but does not override a host setting that disables apt locking. The checkpoint checks the request unit, step claim, and accepted verdict. None establishes ownership of the expected lock. On such a host, an ordinary competing package manager can enter between validation and dpkg, and the checkpoint can label its observation as taken under apt’s lock. **Required fix:** enforce locking for the mutating apt invocation and verify the expected lock owner and lock file at the hooks, failing closed before dpkg if exclusion is unavailable. The private request directory limits who can write a record. A deliberately hostile root hook remains outside the accepted threat model. `crates/ud-root/src/apt.rs:72`, `:262`; `crates/ud-root/src/snapshot.rs:72`
>
> 5. **A mismatch can be masked, and the wrapper can mutate after detecting it.** In the pre-install hook, transaction judgment runs before the vector check. If an outside updater installs one of two planned candidates before apt takes the lock, apt can present a reduced transaction. Judgment returns `apt_transaction_mismatch` before the covered-version difference is classified. The provisional `changed` result can then admit the outside candidate as a partial upgrade and automatically restore over it. Separately, even an explicit `host_changed` reaches `finish`, which calls `live` first. `live` can issue `daemon-reload`, and its error takes precedence over the mismatch. **Required fix:** preserve a detected vector mismatch as the primary terminal outcome, check the vector even when the transaction differs, and permit only read-only diagnostics afterward. Keep a hook refusal distinct from evidence that dpkg performed a partial transition. `crates/ud-root/src/verify.rs:605`; `crates/ud-root/src/step.rs:432`, `:597`, `:633`; `crates/ud-exec/src/run.rs:4679`
>
> 6. **The service walk’s final evidence can go stale during the package comparison.** Both `recheck(&views)` and `queued_jobs_safe()` finish before the lock acquisition and full dpkg query. A dependency judged already running can become inactive during that query, or a new job can enter the queue. The package vector can still match, and `systemctl` then receives an action whose effects differ from those the walk judged. **Required fix:** the initial walk can stay early. Take the frontend lock, compare packages, then repeat the unit-view and queued-job checks immediately before submission while retaining the lock. Test a unit-only change with identical package state. The disappearance of `unit_view_stale` refusals on the VM does not exercise this ordering. `crates/ud-root/src/service.rs:159`, `:269`, `:603`, `:630`
>
> 7. **The service job can outlive the frontend lock.** The wrapper waits up to 300 seconds for the `systemctl` client. On timeout it kills that client and returns, dropping the lock. A start job already accepted by systemd can continue in the manager. A slow service can therefore still be starting while the desk treats the command as finished and begins recovery. **Required fix:** track the submitted job through a terminal result or confirmed cancellation. If quiescence cannot be established, record uncertainty and bar later mutations. `crates/ud-root/src/service.rs:630`; `crates/ud-root/src/program.rs:63`
>
> 8. **A recovery with no package effects can falsely confirm the whole backup.** Consider a package-only card covering A and dependency B. Its package restore succeeded, but a later verification read failed. Before the next recovery, B changes externally while A stays at its backed-up version. Recovery skips the empty package operation. With no unit or path action, nothing checks the vector, and final verification reads only A. The run can report *restored and confirmed* and release quarantine. **Required fix:** keep the no-op optimization, but require a read-only, locked verification of the complete backup before confirming recovery. Preserve the existing checks for configuration-files-only packages, trigger state, and audit. `crates/ud-exec/src/run.rs:4124`, `:4222`, `:3410`; `crates/ud-root/src/step.rs:1633`
>
> ### Medium-severity findings
>
> 9. **The phase predicates disagree and reject legitimate deferred work.** The wrapper implements settled state independently of `settled_status` and does not inspect `pending` or `awaited` in its settled vector comparison. Baseline capture uses a third rule, including an absence branch that ignores the error flag. Conversely, after the package step an effect package can only be `i` or `U`. A pre-dependency configured early and then triggered by a later unpack can legitimately be `t` or `W` at its candidate. That transaction is quarantined before the existing checked trigger stage can finish it. **Required fix:** share the settled classification, check trigger-list consistency where the fields are available, and admit checkpoint-bound, validated deferred triggers for effect packages too. Test an effect package as the trigger recipient. `crates/ud-root/src/verify.rs:130`; `crates/ud-exec/src/run.rs:2712`, `:4724`; `crates/ud-root/src/step.rs:1199`
>
> 10. **`apt-repair` is still signable without a vector.** The deterministic Batch 3 driver does not request it, but the signer permits it during a covered run. Repair can configure pending packages and run a package step with an explicitly empty vector while another covered package differs from the run’s expectation. **Required fix:** refuse repair in this workflow until it has a defined phase-specific guard, or enforce that guard at each repair mutation. Add a signer test for the public command path. `crates/ud-root-proto/src/message.rs:140`; `crates/ud-adapters/src/root.rs:1333`; `crates/ud-root/src/step.rs:1371`, `:1433`
>
> 11. **A detected baseline mismatch still ends as verified success.** If the fresh baseline read sees version 3 after the desk verified version 2, it records an error and returns success. The caller sends `backup-keep` and ends `UPDATED`. The regression test explicitly expects that outcome. **Required fix:** propagate a confirmed state difference into the mismatch path, capture it, and quarantine. Preserve the distinction between observed drift and a read that was unavailable. `crates/ud-exec/src/run.rs:2721`, `:5073`; `crates/ud-exec/tests/run.rs:4227`
>
> ### Evidence ruling
>
> The reported 2,761 passing tests, 412 namespace tests, and VM reruns of A1, A3, A6, A7, and A12–A15 provide regression evidence for those paths. The final three-dpkg run supports continuous apt exclusion on the tested configuration. The final stop, path restore, and start injections also establish the right outcome for those cases: each refusal was the last command and the host was quarantined. The help page accurately describes the same-state detection limit.
>
> **The before-configure VM case remains an acceptance gap.** The namespace case changes the stub database after the checkpoint. The earlier real contender was still holding the lock when the wrapper tried to reacquire it. Those exercise different branches. The required VM case must let the contender **finish and release** the lock, then show that the wrapper reacquired it, detected the changed state, and ran no configure, trigger, reload, restore, or service action. The earlier contention result is relevant evidence if the tested code identity is traceable. The final run’s early `apt_locked` refusal does not reproduce it. Rerun both handoff cases on the corrected build. Batch 4’s tracked-unit restart evidence remains due in Batch 4. `docs/DESIGN.md:18007`; `docs/reviews/astra-p326.md:532`, `:611`; `crates/ud-root/tests/root_ns.rs:21768`

---

## Part 2 — Responses

- **All eleven findings, and the evidence ruling, go to the
  implementer.** They are fixed in a separate commit ahead of Batch 4,
  then re-reviewed (P330).

### Implementer's responses (Opus 5.5, 2026-11-18)

Two fix commits on top of `ad0c034`: `814d17e` (the eleven findings) and
`c40d12c` (finding 6 reworked after the VM). Batch 4 stays stashed. One
question is open for a ruling: the last item under **VM**.

**The findings:**
1. **(High) Old baselines.** A Restore from the row takes its starting
   state from the ledger: the accepted operation over the backup
   (`Desk::expectation`). The recorded baseline must equal that state.
   A different baseline, or a history that does not reconstruct, is
   refused, nothing sent (`expected_restore`).
   **Test:** `a_baseline_not_from_the_accepted_operation_is_refused` (an
   old-format baseline recording an observed 1.4.0 where the accepted
   effect says 1.3.0).
2. **(High) The backup stop.**
   - An apt item backs up its packages first, before any unit action,
     so the stop and its start carry the backed-up state.
   - The backup's version of the card's package must be the one the
     click froze; another ends *changed since the click*, nothing
     touched.
   - The signer refuses any apt-workflow mutation of an apt item's run
     before its package backup exists, vector or not.
   - **Tests:** `the_backup_stop_and_its_start_after_a_failed_backup_are_guarded`,
     `backup_restart_failure_quarantines` (the new order), and
     `the_comparison_vector_gate` (a stop before the backup, refused).
3. **(High) The checkpoint.** Once the hook has accepted, each of these
   is `host_changed`, terminal, whatever apt's exit, with apt's error
   kept in the log as secondary evidence:
   - the lock not taken back;
   - the state not read again;
   - a checkpoint missing, unreadable or different.

   No configure, trigger, reload or live check follows. A failed dpkg
   call with a valid checkpoint stays apt's own failure.
   **Tests:** `a_missing_checkpoint_is_terminal_and_a_failed_dpkg_is_not`
   (Post-Invoke skipped; Post-Invoke failing; dpkg failing) and
   `a_change_detected_in_the_package_step_bars_the_next_restore` (the
   desk: only reads follow, then the next Restore is refused).
4. **(High) apt's lock.**
   - The mutating apt call carries `-o Debug::NoLocking=false`.
   - The step records apt's pid as it starts it.
   - Both hooks ask the kernel (`F_GETLK`) who holds the frontend lock,
     and require that pid: `lock_not_held` otherwise, before dpkg runs.
   - **Test:** `the_hook_refuses_without_apts_lock`. The stub `apt-get`
     now holds the lock as apt does.
   - **VM:** with a host `Debug::NoLocking "true"`, `apt-get
     --download-only` ran under a lock held elsewhere; with the
     override, it was refused on the lock. The desk's update with that
     host setting in place was updated and verified, its hooks finding
     the lock held.
5. **(High) Masking.**
   - The hook checks the lock and then the vector before it judges the
     transaction, so an outside change is the refusal.
   - A hook that never accepted reports not *changed*: acceptance is
     recorded once and never removed.
   - After `host_changed` or `lock_not_held`, `finish` runs no live
     check, so no daemon-reload.
   - The desk sends only bounded reads after a mismatch, ends
     quarantined whatever ends the run, and never restores.
   - **Test:** `a_vector_difference_is_not_masked_by_the_transaction`.
6. **(High) Units during the comparison** (`c40d12c`).
   - Under the lock, after the package comparison, the units the walk
     judged are read again (any difference is `unit_view_stale`, the
     unit and the pass named in the log), and the job check is repeated,
     right before submitting.
   - `814d17e` walked again under the lock instead. On the VM that met
     the host's session churn (3 of 4 guarded actions refused), so it
     was replaced by the recheck.
   - **Test:** `a_unit_change_during_the_package_comparison_is_walked_again`
     (a unit-only change, identical packages: refused, nothing
     restarted).
7. **(High) A job outliving the lock.** When the action's client fails
   or times out, the wrapper, still holding the lock, waits for every
   job on the walked units to end (bounded, **designer's call**: 120 s).
   - Jobs left at the bound are `service_job_unsettled`. The desk treats
     it as a mismatch and as no admissible state: the next Restore is
     refused, Accept only.
   - It does not cancel jobs (no further mutation).
   - **Test:** `a_failed_unit_action_waits_for_its_jobs`.
8. **(High) A no-op recovery.** With nothing left to restore, the desk
   still sends `restore apt` with an empty set and the backed-up vector.
   The wrapper performs it as a read-only check under the frontend lock:
   the vector settled, no unfinished work, the restored versions. The
   P326-C2 rule holds: only one package restore carries a change. Tests
   count those.
   **Tests:** `a_restore_with_nothing_to_do_checks_under_the_lock`,
   `after_a_successful_package_restore_only_the_backup_is_admissible`.
9. **(Medium) Predicates.**
   - One settled classification for the wrapper and the desk
     (`settled_status` / `settled_with`), with trigger lists checked
     against the status (`triggers_consistent`), the desk's baseline
     included.
   - After the package step, an effect package may also be `t` or `W`
     at its candidate, its trigger then run by the stage.
   - **Test:** `an_effect_package_with_a_deferred_trigger_is_admitted`.
10. **(Medium) apt-repair** is refused in an apt item's run before
    anything else is checked. **Test:** `the_comparison_vector_gate`,
    and the repair signer test.
11. **(Medium) Baseline drift.** A confirmed difference after the
    verified update goes to the mismatch path: captured, quarantined, no
    backup marked kept. A read that is not available is recorded as
    such and is not a difference.
    **Tests:** `a_baseline_that_drifted_after_verification_is_a_mismatch`,
    `a_baseline_whose_chunks_disagree_is_drift`,
    `an_unavailable_baseline_read_is_not_a_difference`.

**Changed behaviour, disclosed:**
- A detected outside change (`host_changed`, `lock_not_held`) or an
  unsettled job leaves no admissible state. After it, the owner can only
  Accept; Accept establishes nothing, so a later Restore of that run
  stays refused.
- An account command that changed a root package outside the wrapper's
  package operations is now an outside change
  (`failed_account_command_reaches_fix_with_its_result` ends quarantined).
- The repair's package step runs under the relock and checkpoint
  without a vector, and is not signed in an apt item's run.

**The sweep** (every apt-workflow mutation path, and every path from a
mismatch):
- *Desk sends:*
  - the backup stop and start: after the package backup, guarded;
  - `apt-upgrade` and `apt-install`: vector;
  - the update's restart: guarded;
  - the restore's stop, `restore apt` (a change, or the empty check),
    path restore, `discard-replaced` (now guarded) and start;
  - the best-effort start after a failed package restore: not sent;
  - `apt-repair`: refused in apt runs;
  - Pi's `ud_root` calls: the same gate and vector;
  - account commands: cannot change dpkg state, and are detected by the
    baseline if they do.
- *Not dpkg or unit state, outside the block's list:* `backup apt`,
  `backup path`, `backup-keep`, `apt-keep`, `apt-refresh`, and the
  archive-cache staging of a restore.
- *Wrapper:*
  - the package step: hook lock and vector;
  - the configure and trigger stage: relock, checkpoint, held through
    the post-check;
  - the service action: lock, vector, recheck, jobs;
  - path restore and discard: guarded;
  - the live check's daemon-reload: only after a step that was not a
    guard refusal;
  - `with_reload` during planning: after the early vector check, before
    any package change.
- *After a mismatch:* reads only (an allowlist). `end()` never releases
  the lock. An owner's Stop then ends the run quarantined (stopped after
  change). The next Restore is refused for a detected change.

**Checks** (`c40d12c`):
- fmt and clippy (`-D warnings`) clean;
- workspace tests 161 results, 2773 passed, 0 failed, 24 ignored, the
  four `SKIPPED` lines;
- the release check's test.

**VM** (test VM 1, rolled back before and after each session, stopped at
the end; each log begins with the commit and the four binaries'
SHA-256):
- **The handoff cases** (`814d17e`; `c40d12c` changes only the service
  verb, which neither reaches):
  - A host `Post-Invoke` entry kept apt's standard error open 3 s after
    apt's exit, so the wrapper took the lock back 3 s later. A
    contender looped `dpkg -i` from apt's first dpkg call.
  - **H1, before configure:**
    - apt held the frontend lock without a break through its three dpkg
      calls (02:09:12.749–02:09:13.703);
    - the contender took it at 02:09:13.930, installed `udpi-demo-a`
      1.1-1, and released it at 02:09:14.286;
    - the wrapper took the lock at 02:09:16.902, found dpkg's database
      changed since apt's checkpoint, refused `host_changed` naming
      `udpi-demo-a`, and released it 5 ms later;
    - nothing more ran: `udpi-demo-d` stayed unpacked (`iU`), not
      configured; no trigger, reload, restore or service action; the
      desk sent only the record's three reads; the host quarantined.
  - **H2, after apt's exit:** the contender, with a 6-second postinst,
    still held the lock (02:10:04.029–02:10:10.289) when the wrapper
    tried to take it back: `host_changed`, then the same reads only,
    quarantined.
  - **Locking:** as under 4 above.
- **A1 and A3 passed** (`c40d12c`): updated and verified; outside the
  desk only `udpi-demo-a` changed.
- **The row Restore passed** (`c40d12c`), in this order:
  - `restore-row` (one package restore, its vector the update's state);
  - the guarded stop;
  - the locked check (`restore-check`, no effects);
  - the guarded start;
  - the reads.

  The run ended *restored and confirmed*. The refusal-first variant
  now quarantines and, after Accept, refuses the next Restore, as
  disclosed above.
- **Open: A6's second item and A7.** Their guarded unit actions were
  refused `unit_view_stale`. The wrapper's log named the unit that
  moved:
  - in a session with the harness polling the VM over root SSH:
    `user-0.slice` (before the lock) and `systemd-logind.service` (under
    the lock);
  - in a session with no polling at all: `systemd-user-sessions.service`,
    under the lock, both times (A6's second item's restart, and its
    restore's start).

  The drift is login sessions, not transient request units. Each new
  SSH login, the desk's own status polls among them, adds a session
  scope, whose ordering edges and membership appear in those units'
  views. The views the walk judged before the lock then differ from the
  re-read under it, about 2 s into the request.

  The existing typed retry (at most 4, `UNIT_READ_RETRIES`) covers only
  verification's status reads, not a start, stop or restart. The walk
  was not loosened. Without a ruling, A6's second item and A7's owner
  Restore end *not restored* and quarantined on this host. The options
  I see:
  - the desk not opening new logins while a guarded unit action runs
    (one connection, or polling after it);
  - a bounded retry of an unchanged unit-action refusal (`changed:
    false`);
  - leaving the reverse edges and members of login sessions out of the
    comparison (a narrowing, which needs your call).

### The coordinator's ruling on the `unit_view_stale` refusals, and the implementer's answer (2026-11-18)

**The ruling.** Two facts to establish, then three options:
- **Fact 1:** log which properties differed between the judged view and
  the re-read.
- **Fact 2:** confirm that an exhausted refusal does not take the
  `host_changed` path, and that the owner's Restore is still offered.
- **(a) yes:** the desk opens no new login during a guarded unit action.
  Its follow, poll and Stop use one SSH connection for the run, if
  multiplexed channels add no session scope.
- **(b) yes:** a bounded retry inside the wrapper request, of the typed
  codes raised before `systemctl` runs. Each attempt is a complete fresh
  judgement. The retries are bounded by count and by the deadline, and
  each refused attempt is recorded in the reply.
- **(c) not yet:** session edges stay in the comparison. If refusals
  remain, the question goes to Astra, defined by property class.

Three commits on top of `6e24fd5`. Batch 4 stays stashed.
- `8c66660`: fact 1 and (b), in the wrapper.
- `e7c993d`: (a), in the desk's transport.
- `d5d8507`: fact 2's desk test.

**Fact 1: which properties moved.**
- When a judged unit's view differs, the wrapper logs:
  - the unit and the pass (as before);
  - then one line per property that differs (`show::differences`):
    - a list property: the elements added (`+`) and removed (`-`), or
      `order only` when the elements are the same;
    - any other property: its old and new value.
  - Values are scrubbed to printable ASCII and cut at 160 bytes. At most
    24 lines are logged, the last one counting the rest.
- **Test:** `differences_name_each_moved_property`. The namespace tests
  match the logged lines.
- **On the final build, in the ruling's reruns, no view moved.** That
  covers 16 guarded unit actions (listed under **VM** below): every
  reply's `retries` is empty, and no request logged a moved view.
- **To get the evidence anyway**, I added one case: another user logs in
  to the host over SSH while an item updates.
  - At one login every 4 s (9 logins during the run), nothing moved.
  - At one login about every 0.4 s (186 logins), the restart's attempts
    and the run's restore start were refused. Each logged property was
    a dependency list holding the same units in a different order:
    - `-.mount RequiredBy: order only`
    - `-.mount Before: order only`
    - `shutdown.target After: order only`

    Every one was in the pass before the lock.
  - Two of the restart's attempts were `unit_query_failed` instead. The
    walk's own read failed, and that code carries no property detail.
- **What this evidence does not show:**
  - `recheck` stops at the first unit whose view differs, and it visits
    the walked units in name order. Each attempt therefore logged one
    unit: `-.mount` and `shutdown.target` sort first. The units after
    them were not compared in those attempts. These include
    `systemd-logind.service`, `systemd-user-sessions.service` and
    `user-0.slice`.
  - So the log does not show that only order moved. Other units, or
    other properties, may also have differed.
  - `order only` says the two lists hold the same units. It does not
    give the old and new lists, which the ruling asked for.
  - The earlier refusals (A6's second item, A7, on the build before the
    log) named units that sort after `-.mount` and `shutdown.target`.
    Those two had therefore not moved then. Their cause is not shown to
    be the same reordering. It does not recur now that the desk's own
    logins are gone.
- **My reading, with that caveat:**
  - systemd prints these lists in its internal hash order. Session
    scopes coming and going can reorder a list without changing which
    units it names.
  - The wrapper compares lists in the order shown.
  - I have changed neither the comparison nor the log.
- **A follow-up, if you want it:** the wrapper could log every moved
  unit and give a list's old and new contents, not stop at the first
  unit. That changes `ud-root`, so it would need the full reruns.

**Fact 2: an exhausted refusal is no host change.**
- `unit_view_stale` and `unit_query_failed` are in neither mismatch set:
  - not in `note_mismatch` (`host_changed`, `lock_not_held`,
    `service_job_unsettled`, and `apt_locked` on a guarded step);
  - not in the ledger's no-admissible-state codes (`expectation`).
- So an exhausted refusal ends as a unit action's ordinary refusal:
  - in an update run, the run goes on to its restore;
  - on a Restore's start, the Restore ends not restored and
    quarantined, and the next Restore is offered and admitted;
  - on a Restore's stop, the Restore carries on. In the desk test it
    ended *restored and confirmed; the health unit was not stopped*.
    That ending was seen while writing the test and is not asserted by
    any test.
- Nothing needed fixing.
- **Test:** `an_exhausted_stale_view_refusal_is_not_a_host_change`.
  - The update run's restart is refused so (four retries recorded): the
    run restores (*failed, restored*), with no mismatch.
  - The owner's Restore whose start is refused so ends *failed, not
    restored*, quarantined.
  - The run's covered set still offers Restore. The next Restore runs:
    its stop, the locked check, its start. It ends *failed, restored*.
- **VM, live** (the 0.4 s login case above):
  - The restart was refused after four retries (`unit_query_failed` ×2,
    `unit_view_stale` ×2). The run went on to its restore: the stop
    passed, and the package restore put `udpi-demo-b` back to 1.0-1.
  - The restore's start was refused after four retries. The run ended
    *failed, not restored*, quarantined. Its detail names
    `unit_view_stale`, with no `host_changed` and no "not in the state
    the desk expects".
  - With the logins stopped, the batch page showed the hold's Restore
    and Accept controls. The owner's Restore ran its stop, the locked
    check (`restore-check`, no effects) and its start: *restored and
    confirmed*.

**(a) One connection per run** (`e7c993d`).
- A run's pinned transport now opens one master connection per host and
  sends each command over it as a channel:
  - the master: `ControlMaster=yes`, `ControlPersist=60`,
    `ServerAliveInterval=15`, `ServerAliveCountMax=3`, `-f -N`;
  - each command: `ControlMaster=no` on the same socket.
- Every command goes through it, the follow's polls and the Stop
  included. They run on the same transport as the command they follow.
- The socket is `m-<16 hex>`, in the desk's state directory beside the
  run's pinned `known_hosts`. The name is a digest of that file and the
  destination, so each run and host has its own.
- A socket that no longer answers is removed, and a new master is
  opened.
- **The probe** (before the change, on test VM 1): three commands over one
  master opened no new logind session. All three ran in the master's
  session scope, and a 5 s command and a short one ran at once over the
  same master.
- When the run's transport is dropped, the desk sends `ssh -O exit`, so
  the master's logout does not come a minute later inside another run's
  guarded action.
- With keepalives, a master whose connection died silently ends in about
  45 s, and the commands after it connect again.
- **Test:** `a_multiplexed_transport_sends_its_commands_over_one_master`
  (with a fake `ssh`):
  - the master's argv and the commands' argv;
  - no second master while one answers;
  - a dead socket replaced;
  - one `-O exit`, however often the masters are closed.
- **VM:** I counted the desk user's logind sessions opened inside each
  run's or recovery's window. There was exactly one per run transport:
  - A1: one;
  - A6: one, for both items of the batch;
  - A7: one for the run and one for the owner's Restore;
  - A13.1: one for the run and one for the Restore;
  - the row Restore: one;
  - P329's three runs: one each.

  Each was opened at the run's claim and removed as the run ended. A6's
  single login stayed open about 2 min 50 s across both items, with the
  follow's polls throughout. That covers a unit action running for
  minutes; A13.1's restart lasted about 4 s. The
  same desk's check passes, which run on the base transport, still open
  a login per command (about 50 in 9 s before each run).
- **Stop over the multiplexed connection** (A13.1 on the final build):
  - Stop was sent during the 45 s start of the item's restart, and the
    run ended 2 s later (*stopped after change*).
  - The owner's Restore then restored `udpi-demo-c` to 1.0-1, active.

**(b) The retry** (`8c66660`).
- `service::perform` makes its judgement in `judge`: the walk, the
  recheck before the lock, the job check; then, with a vector, the lock,
  the package comparison, the recheck under the lock and the job check
  again.
- On `unit_view_stale` or `unit_query_failed` from any of these, nothing
  has been submitted. `judged` then:
  - records the refusal in the outcome's new `retries`;
  - releases the lock;
  - waits 1, 2, 4, then 8 s;
  - judges again from the walk.
- **The bounds (designer's calls):**
  - at most 4 retries (5 attempts);
  - a new attempt begins only within 180 s of the first.
- Any other refusal ends the request as before: a package mismatch, an
  unsafe unit, or the lock.
- `retries` appears only on `service`, at most `MAX_RETRIES` (8) items,
  each one of the two codes, with no detail (`Outcome::valid`).
- **The deadline:** at worst, 15 s of waits and five judgements, then
  the 300 s action and the 120 s job wait. That stays inside the
  request's `RuntimeMaxSec=900` and the desk's 15-minute command limit.
- **Tests:**
  - `a_view_that_moved_once_is_judged_again_and_the_action_runs`. A view
    that moves once under the lock and back is judged again; the action
    runs, with one retry recorded. A view that moves at every read is
    refused after four retries, nothing submitted.
  - `a_unit_change_during_the_package_comparison_is_walked_again`. A
    reboot action appears during the comparison: the stale attempt is
    recorded, and the next judgement refuses for the reboot action.

**(c)** Not done. Session edges stay in the comparison, and so does the
order of every list.

**Changed behaviour, disclosed:**
- **The reversal of P325-6's "refused" half.** P325-6 closed with this
  rule: a Restore that changed nothing, stopped or refused, gave the run
  back its outcome and its Restore eligibility. Now a Restore that the
  wrapper refuses for a detected outside change is different:
  - the refusals are `host_changed`, `lock_not_held`, and an unsettled
    job (`service_job_unsettled`);
  - the run then ends quarantined, with no admissible state;
  - after Accept, the run's next Restore is refused, nothing sent.

  - The run keeps its own end
    (`a_row_restore_reads_the_installed_state_again_first`).
  - A Restore stopped before any change still gives the eligibility
    back (`a_row_restore_stopped_before_any_change_can_run_again`).
  - I have not checked, in this round, other unchanged refusals.
- **The 120 s job wait** (P329-7). When a unit action's client fails or
  times out, the wrapper keeps the frontend lock up to 120 s longer,
  waiting for the walked units' jobs to end.
- **The empty-set `restore apt`** (P329-8). A Restore with nothing left
  to restore still sends `restore apt`, with no effects and the
  backed-up vector. The wrapper treats it as the read-only check under
  the lock (`restore-check`). The ledger shows a `restore apt` that
  changed nothing; only one package restore ever carries a change.
- **A moved view is now judged again.** Five existing recheck tests
  expected the first `unit_view_stale` to be final:
  - `service_stock_graph_redundant_device_and_socket_limits`;
  - `service_not_found_dependency_release_only`;
  - `service_pruned_state_and_job_are_rechecked_before_submission`;
  - `service_running_start_and_release_configuration_are_rechecked`;
  - and the P329-6 test.

  They now assert the recorded stale attempt and then the second
  judgement on the new view. That judgement is a unit-type or reboot
  refusal, or the action running when the walk finds the new view safe.
- **Refusals that persist now take longer.** A `unit_query_failed` or a
  `NeedDaemonReload=yes` that persists ends the request only after the
  four retries: about 15 s, five walks.
- **The fallback is silent.** Without a usable socket, the commands
  connect one login each, as before, and nothing records it. That
  happens with a state directory path that makes the socket longer than
  90 bytes, or with a master that cannot start.
- **Channels count against the host's sshd `MaxSessions`.** OpenSSH's
  default is 10. A run's commands are sequential, its polls and Stop
  included.
- **DESIGN's SSH argv no longer matches the run transport.** DESIGN
  (the SSH transport section) gives the argv with `-o ControlMaster=no
  -o ControlPath=none`. A run's pinned transport now uses its own
  `ControlMaster`/`ControlPath` and the master's `ControlPersist` and
  keepalive options. Every other transport keeps the documented argv.
  DESIGN is yours to edit.
  - Related: PLAN's account-transition test has a desk-like client
    trying to open a multiplexed channel during the transition, and
    expects it to fail. The desk now does open such channels, though
    only within a run.
- **The desk's other logins are unchanged.** Check passes and health
  passes still connect once per command on the base transport. One that
  lands during a guarded action is outside churn, covered only by (b).

**Checks** (`d5d8507`):
- fmt and clippy (`-D warnings`) clean;
- workspace tests: 2777 passed, 0 failed, 24 ignored, with the four
  `SKIPPED` lines;
- the release check's test passed.

**VM** (test VM 1: rolled back before and after each of three sessions,
stopped at the end). Every log begins with `commit d5d8507` and the four
binaries' SHA-256.
- **A1** (on a host kept on local time): updated and verified. **A3**:
  outside the desk only `udpi-demo-a` changed.
- **A6:** the first item failed verification and was restored and
  confirmed. The second item (`udpi-demo-b`) was updated, its guarded
  restart passing first time.
- **A7:** the run's own restore was refused on the changed kept file
  (`backup_unusable`), *failed, not restored*. The owner's Restore, once
  the file was back, ran its guarded stop, the package restore and its
  guarded start: *failed, restored*, with `udpi-demo-a` 1.1-1 active.
- **H1, H2 and the locking case:** as on `814d17e`.
  - H1: the contender installed `udpi-demo-a` after apt's exit and
    released the lock. The wrapper relocked, found dpkg's database
    changed since the checkpoint, and refused `host_changed`
    (`udpi-demo-a`). `udpi-demo-d` was left `iU`, and only the record's
    reads followed.
  - H2: the lock was still held at the relock: `host_changed`.
  - Locking: with the host's `Debug::NoLocking`, the desk's update was
    updated and verified.
- **The row Restore:**
  - `restore-row` (one package restore);
  - the guarded stop;
  - `restore-check` (no effects);
  - the guarded start;
  - *restored and confirmed*.
- **A13.1** (Stop) and the two login cases, as above.
- Across the reruns, no guarded action was refused, retried or saw a
  view move.

### The coordinator's follow-up on (a), and the implementer's answer (2026-11-18)

**The follow-up:**
- record a fallback on the run and show it on the run's detail, still
  falling back, never refusing;
- tie a master to one (user, host, port, identity);
- check PLAN's account-transition expectation.

Commit `c842e96`, on top of `485705c`.

**The fallback is recorded.**
- When a run's login cannot use a master, the transport notes it once
  per login and reason. That happens when the socket path would pass 90
  bytes or cannot be given to `ssh`, or when the master cannot open:
  - `ssh` exits non-zero;
  - it does not open within 15 s;
  - it opens no control socket within a second of backgrounding.
- The desk records each note on the run as a new `transport` step. The
  step holds the login (`<user>@<host id>`), what happened, and a label.
  The desk records it in three places:
  - before each command's admission;
  - before each step the run records;
  - before the run's end.

  Migration 0049 widens `run_steps.kind`, rebuilding the table as 0046
  did.
- The run's end detail carries the label: *its SSH commands could not
  share one connection, so each logged in on its own: a guarded unit
  action may have been refused more often*. Every later end of that run
  shows it too, a recovery's included, as the evidence label does. The
  running row's step text skips the step.
- The commands still run, each with the plain argv (`ControlMaster=no`,
  `ControlPath=none`).
- **One behaviour change on the failure path only:** a master that
  failed is not tried again in that transport.
  - Before, each command tried a master again and fell back through
    `ssh`'s own client fallback.
  - The success path is unchanged except for the socket's name.
  - So I did not rerun the VM.

**A master is tied to one login.**
- The socket's tag now digests the run's pinned `known_hosts` path, the
  user, the host, the port and the identity.
- A command is only ever given its own login's socket. That matters
  because `ssh` sends a command over whatever master answers on the
  socket it is given, whatever its own `-l` and identity say.
- So a master never carries another account's or another identity's
  commands.
- Of the socket's directory, only the desk's state directory is used.

**Tests:**
- `a_master_carries_only_its_own_logins_commands`: four logins differing
  only in user, port or identity get four masters on four sockets, and
  each of eight commands goes over the master of the same user, port and
  identity.
- `a_master_that_cannot_be_used_falls_back_and_is_noted`:
  - a master exiting 255: one attempt, three commands on the plain argv,
    one note, handed over once;
  - a state directory whose socket path passes 90 bytes: no master, one
    note.
- `a_transport_fallback_is_recorded_on_the_run_and_its_detail`: the run
  updates; one `transport` step; the end detail is `verified by the
  desk (<label>)`.
- `a_multiplexed_transport_sends_its_commands_over_one_master` now has a
  fake master that binds its socket, and asserts that nothing is noted.

**PLAN's account-transition case** (Task 28b Part 2, VM evidence E3: a
desk-like client trying, during the transition, to reconnect as Pi and to
open a multiplexed channel; both fail).
- **The expectation holds, unchanged.** It is about the host: the
  transition ends Pi's authenticated connections, `ssh -N` masters
  included, and refuses new Pi logins until completion.
- **The desk keeps no master as Pi.** Its run masters are its run
  logins: the control account and the item accounts. Pi's grant
  commands never use the control login (DESIGN's decision-48 row).
- **A Pi command could not use another login's master.** It would get
  its own socket, for Pi's user and identity.
- **How the desk would meet it.** Suppose the desk held a master as some
  login that a transition retires. It would find the socket dead and
  try one new master, which fails during the transition. That gets
  noted, and the commands go on with the plain argv, which fails as the
  case expects until completion.
- **The case itself is not run.** DESIGN's retirement table lists Part 2
  Batch 3 and E3 as *retire: not built*.

**DESIGN's new text against the build** (DESIGN is not mine to edit):
- **Lifetime.** DESIGN says the master is bound to its run and closed
  when the run ends. The build closes it when the run transport drops.
  The dispatch takes one transport per host for a batch's items, so the
  items of one batch on one host share a master: A6's two items had one
  login. Either the text or the build should change.
- **Compatibility.** DESIGN says PLAN Task 4's check also covers the
  master and client options. The build's check still covers only the
  fixed options, not `ControlMaster=yes`, `ControlPersist` or
  `ServerAlive*`. That check is not built.

**Checks** (`c842e96`):
- fmt and clippy (`-D warnings`) clean;
- workspace tests: 161 results, 2780 passed, 0 failed, 24 ignored, with
  the four `SKIPPED` lines;
- the release check's test passed.
- `commands.rs`'s source audit holds: the recorder is a module of its
  own, and each entry point still ends in its follower.
