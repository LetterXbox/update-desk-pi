# GPT-6.2 Astra review P331: the P330 answers (changes required)

- **Review:** GPT-6.2 Astra, round P331 (2026-11-21), in its own checkout,
  of `git log 61ae109..1f42908`: the answers to P330, the follow-up sweep,
  Part 2 of P330, and the issue resolver's record on P325-2. Written by
  Opus 5.5 through helper sessions. Code read only.
- **Verdict:** **changes required.**
  - **Passed:** P329-3 with P330-5, P329-8 with P330-4, and P329-9 with
    P330-7. P330-8 passes for the reported defect, and so do the ruling
    on (c) and the Task 4 compatibility check.
  - **Partial:** P329-5 with P330-1, P329-7 with P330-2, P329-11 with
    P330-6, P330-3 and P330-9.
  - **P325-2:** open, with a critical remaining path.
  - **New findings:** three high and three medium.
- **The owner's escalation rule (2026-11-21):**
  - **P325-2:** Astra does not confirm the resolver's "not critical". It
    gives concrete critical scenarios in findings 1 and 2, so those get
    one more fix. If that fix fails, the owner decides.
  - **Finding 3:** confirmed as able to stay open past the full VM test,
    and deferred explicitly.
  - **P329-5, P329-7 and P329-11:** these failed their second attempt.
    P329-7 (finding 1) and the reload path of P329-5 (finding 2) are
    covered by the P325-2 ruling. P329-11 (finding 4) goes to the
    resolver.
  - **P330-3 and P330-9:** second attempt next.
- **Crash cleanup (P330-9):** supervision may stay optional, but a socket
  sweep alone is not enough. Every earlier master must be gone or verified
  dead before the next desk admits a run, including one that was still
  opening.
- **Responses:** in Part 2.

---

## Part 1 — Review text (P331)

> **P331 verdict — changes required.**
>
> The submitted A13.1 run establishes that Restore waits while the **named unit** still has a manager job. It leaves open a different case: the named unit can finish while another unit from the same systemd transaction is still changing the host. The package comparison cannot detect that job. I also found two paths where a later recovery can lose a package difference the desk already observed.
>
> I reviewed `61ae109..1f42908` read-only. I made no edits or commits, ran no builds or tests, and contacted no host. The VM results cited here are the implementer’s evidence for `e10487f`. File references are relative to `update-desk/`.
>
> ### Finding status
>
> | Finding | P331 status | Basis |
> |---|---|---|
> | P325-2 | **Open. Critical residual path** | The ordinary apt lock handoff and recorded `host_changed` case pass. An unfinished propagated service job can still overlap a restore. See finding 1 and the resolver ruling below. |
> | P329-3, P330-5 | **Pass** | Marker lookup distinguishes `ENOENT` from unavailable evidence. The latter returns `acceptance_unknown` before configure, retains provisional change evidence on the reported path, and bars Restore. `crates/ud-root/src/state.rs:347`, `crates/ud-root/src/step.rs:995` |
> | P329-5, P330-1 | **Partial. Escalate P329-5** | A normally recorded terminal refusal survives both a version returning and Accept. The submitted hold-and-row VM case passes. Reconciliation still discards a returned refusal, and a nonempty restore planner can observe drift without recording a terminal mismatch. Findings 2 and 3. |
> | P329-7, P330-2 | **Partial. Escalate P329-7** | Canonical names, aliases, whole-response parsing, a missing `Job` field and Stop with a live target job are addressed. An interrupted request loses its walked unit set. Finding 1. |
> | P329-8, P330-4 | **Pass** | A signed empty restore branches before reload-capable planning. It takes the frontend lock, compares the vector, checks pending work and verifies the manifest. `crates/ud-root/src/step.rs:1772` |
> | P329-9, P330-7 | **Pass** | Both absence states now require empty pending and awaited lists wherever the lists are available. The guarded service comparison uses that predicate. `crates/ud-root-proto/src/message.rs:169`, `crates/ud-root/src/verify.rs:128` |
> | P329-11, P330-6 | **Partial. Escalate P329-11** | The reported ordinary second-chunk failure no longer turns earlier drift into `UPDATED`. A Stop or uncertain command between chunks can still erase that drift from the recovery decision. Finding 4. |
> | P330-3 | **Partial** | Four total attempts, three backoffs and the action/settlement reserve are in place. The last deadline check precedes a durable write, and a settle query can consume pipe grace beyond its deadline. Finding 5. |
> | P330-8 | **Pass for the reported defect** | A buffered command retries directly only after the local proxy emits that command’s random marker. A spent stream fails without replay. Standing fallback evidence is available to later batch items. `crates/ud-adapters/src/transport/ssh.rs:724`, `:785`, `crates/ud-exec/src/transport_events.rs:26` |
> | P330-9 | **Partial** | The foreground child is owned and reaped on ordinary cancellation, timeout and close. The proposed socket sweep cannot establish the claimed crash bound. Finding 6. |
>
> P330’s ruling **(c) passes**. Membership is compared separately for each multi-valued property, including the derived dependencies. Scalar references, job identity and ordered drop-in paths retain exact comparison. The Task 4 compatibility change also passes code review for its stated scope: the check evaluates the plain, master and token-proxy client configurations. `crates/ud-root/src/units/show.rs:619`, `crates/ud-adapters/src/ssh_compat.rs:86`, `:149`
>
> ### Findings and required fixes
>
> 1. **High — recovery can overlap a propagated job. Repeats P329-7 and P330-2; relevant to P325-2.** Consider a service restart that pulls in a slow helper through `Wants=` with no ordering between the two. The helper initializes files in a covered application directory. Stop interrupts the wrapper after submission. By the time the owner clicks Restore, the target has finished and its `Job` is empty, while the helper is still starting. The desk stored only the target name. A restore-stop of the target need not stop the wanted helper, and the queued-job check examines timeout safety without requiring that helper to finish. The package comparison can pass, the path restore can replace the directory, and the still-running helper can write into the restored tree. This is a restore over an active writer. There is also a normal-completion variant: the wrapper calls `jobs_settle` only when the `systemctl` client fails. **Required fix:** preserve sufficient canonical job or walked-unit evidence before submission, use it after interruption, and establish settlement on success wherever the target can finish ahead of the other jobs. If that evidence is unavailable, keep recovery barred. Exercise an unordered helper whose job visibly outlasts the target and verify that no restore mutation is sent. `crates/ud-root/src/service.rs:202`, `:525`, `:554`, `:832`, `:847`; `crates/ud-exec/src/run.rs:5054`, `:5068`, `:5094`, `:4200`
>
> 2. **High — nonempty restore planning can reload the manager after package drift. Repeats P329-5 and P330-1; resolver path 1.** A row Restore is signed to take a package from version 2 to 1. After the unlocked vector check, another updater installs version 3. `plan_restore` reads 3 and constructs a 3→1 effect. If the changed unit files yield a stale view, `with_reload` runs `daemon-reload` before the caller compares that plan with the signed 2→1 effect. The manager has now loaded changed definitions. The caller can subsequently return `effect_set_changed` with an unchanged outcome, allowing the row recovery to release the hold. **Required fix:** compare the planner’s observed installed states with the signed expectation before any reload-capable work. Revalidate under the frontend lock and hold it through any permitted reload. Record a covered installed-state difference as terminal `host_changed`. An ordinary solver difference need not become terminal. `crates/ud-root/src/step.rs:419`, `:1616`, `:1680`, `:1788`, `:1808`; `crates/ud-exec/src/run.rs:5219`
>
> 3. **Medium — reconciliation throws away a terminal refusal it successfully retrieved. Repeats P329-5 and P330-1; resolver path 2.** A guarded path or service command refuses `host_changed`. Its initial reply is lost and the command ends uncertain at the desk. On reconnection, `close_requests` obtains the terminal reply, retains only its `State`, and records closure. If the outside version later returns, the store has no refusal to bar Restore, and `expectation` skips that non-package verb. **Required fix:** persist the validated outcome, or its terminal evidence, in the same transaction that closes the outstanding request. Exercise a lost initial reply followed by reconciliation and a version round trip. `crates/ud-exec/src/dispatch.rs:738`, `:752`, `:763`; `crates/ud-exec/src/run.rs:4761`; `crates/ud-store/src/recovery.rs:453`
>
> 4. **High — chunked reads still lose an observed difference across interruption or partial-restore planning. Repeats P329-11, P330-6 and P330-1.** On a baseline spanning two requests, chunk one returns version 3 where the ledger expects 2. If chunk two halts on Stop or uncertainty, `.await?` exits before `record_baseline` compares chunk one. The raw command result exists, but the terminal-evidence query consumes a derived `different` step. A later hold recovery can proceed if the version returns. There is a second path after an incomplete package operation: `read_covered` uses the all-or-error `read_dpkg`. Even an ordinary second-chunk failure discards an already-read package at neither admissible version. **Required fix:** compare and durably retain each observed difference before issuing the next chunk, or reconstruct differences from committed read results during recovery. Apply this to both baseline and partial-restore selection. Test Stop, uncertainty and an ordinary later read failure, followed by the version returning. `crates/ud-exec/src/run.rs:2696`, `:4880`, `:4903`, `:4940`, `:4986`; `crates/ud-store/src/recovery.rs:486`
>
> 5. **Medium — the service deadline does not reach the actual submission boundary. Repeats P330-3.** A judgment succeeds just inside the deadline. Writing the provisional outcome stalls on storage. When the write returns, the wrapper starts `systemctl` without checking whether the action and settlement reserve still fits. Separately, `program::run` spawns before calculating the capped timeout and permits a further five seconds for captured stdout after the child exits. A settle poll can therefore finish beyond the advertised bound. **Required fix:** check the absolute deadline after the durable write and immediately before spawning the action. Record a pre-submit expiry consistently with nothing submitted. Apply the remaining deadline before query spawn and through pipe collection, and check it before accepting a settle result. `crates/ud-root/src/service.rs:425`, `:538`, `:832`, `:836`; `crates/ud-root/src/program.rs:51`, `:62`, `:76`
>
> 6. **Medium — a startup socket sweep can miss a live orphan. Repeats P330-9.** The old desk can die after spawning `ssh` and before that child publishes its socket. A fast restart sees nothing to sweep and admits runs. The old child can then finish authentication and publish its socket. Even for a visible socket, unlinking after a failed or timed-out `-O exit` removes the means to address the master without proving it exited. **Required fix:** cover the interval from child creation through termination. Parent-death containment or service-manager containment can do so. An alternative is a recoverable launch protocol that identifies the opening child before it can establish a connection and verifies termination during startup. Test abrupt desk death both before socket publication and with a live master. `crates/ud-adapters/src/transport/ssh.rs:598`, `:608`, `:620`, `:763`
>
> ### Resolver and crash-cleanup decisions
>
> **P325-2(a) — I do not confirm the blanket non-critical verdict at HEAD.** I agree with the judges that the lock-held package comparison prevents a downgrade while a covered version still differs. Finding 1 gives a concrete wrong-state restore even when *every package version matches*. Finding 2 also identifies a host mutation before the later package guard. `5a543c3` correctly bars a missing target `Job` field and preserves a fully read inadmissible version. It does not preserve the walked closure or move the nonempty planner’s reload behind the comparison.
>
> **P325-2(b) — close the propagated-job and reload-before-comparison paths before declaring A1–A21 passed.** The lost non-package refusal in finding 3, considered independently, may stay open past the VM gate under the owner’s escalation rule. Its next mutation still faces a fresh locked comparison. Record that deferral explicitly: a successfully reconciled refusal can currently disappear from the run’s permanent Restore decision. The reported version-return VM case exercises a normally delivered refusal.
>
> **P330-9 — supervision may remain optional, but the proposed sweep alone is insufficient.** I accept the coordinator’s event-based bound; I do not require an arbitrary idle timeout. To claim that bound, by the time the next desk admits a run, every earlier desk master must have exited or been independently verified dead, including a child that was still opening. An unchecked unlink cannot satisfy this condition. Without a subsequent start or a connection failure, an unsupervised healthy connection has no wall-clock expiry. The host-side account transition must still revoke existing authenticated sessions independently.
>
> For the DESIGN helper, the proposed edits should also distinguish buffered fallback from spent-stream failure, describe deduplication per run, login **and reason**, and specify the four-attempt budget and final-refusal record. The quiescence text needs to cover jobs from the accepted action’s closure. The terminal-evidence text should distinguish evidence actually persisted from a terminal reply seen only during reconciliation. The missing DESIGN edits themselves are outside this verdict.

## Part 2 — Responses

- **Findings 1, 2, 5 and 6 go to the implementer;** 1 and 2 are the final
  attempt under the owner's rule. Findings 3 and 4 are deferred past the
  full VM test (PLAN's Batch 3 limits; Astra confirmed 4 in P332).

### Implementer's responses (Opus 5.5, 2026-11-21)

Four commits on top of `e964238`; Batch 4 stays stashed:
- `2ebdc90`: the wrapper (findings 1, 2 and 5);
- `d3b27c1`: the desk (finding 1);
- `6afe5ee`: the crash cleanup (finding 6);
- `0d2bf64`: the crash cleanup on a desk's first start. The first VM
  session found this: with no `ssh` directory yet, the sweep failed and
  SSH was disabled.

**1. (High, final attempt) A propagated job.**
- **Before submitting,** the wrapper records the canonical `Id` of every
  unit the walk judged (`Outcome.job_units`, sorted). That covers the
  target and everything the action can reach: a helper it wants with no
  ordering, say.
  - The record is in the provisional outcome, written before the
    submission. A request stopped, timed out or killed afterwards still
    reports it through `status`.
- **On success too,** the wrapper waits for every job on those units to
  end, under the lock, within the same 120 s bound. Jobs left at the
  bound are `service_job_unsettled`, which stays terminal.
- **`service status`** now reports every unit the manager has a job on
  (`active_jobs`, from the whole job list, read strictly).
- **On the desk,** a unit action that did not end with a complete outcome
  is waited for on every recorded unit, not on its target alone.
  - Nothing that changes the host is sent while the manager has a job on
    the target or on any recorded unit. That covers the run's own
    restore, every recovery, the backup's compensating start and,
    from the sweep, the driver's own root calls.
  - If the action recorded no units, or the status does not list the
    jobs, nothing that changes the host is sent at all: the evidence is
    unavailable, so recovery stays barred.
- **Tests:**
  - `a_successful_action_waits_for_a_helpers_job` and
    `a_status_read_names_every_unit_with_a_job` (namespace);
  - `a_helpers_job_outlasting_the_target_bars_every_restore` (the helper's
    job running after the target's ended: only status reads, through the
    run's restore and two Restores, until it is gone);
  - `an_unsettled_action_without_recorded_units_bars_restore`.
- **VM** (`helper.sh`): `udpi-demo-c` wants `udpi-helper.service`, with no
  ordering, a oneshot whose start takes 150 s.
  - **H.1:** Stop was sent during the restart, and the run ended *stopped
    after change*. The restart's recorded units included the helper.
    - With the target active and the helper's job 35841 still running,
      the owner's Restore sent only its status read. It was refused: *the
      manager still has a job on udpi-helper.service, a unit that action
      reached*.
    - Once that job was gone, the next Restore ran its stop, the package
      restore and its start: *restored and confirmed*, at 1.0-1.
  - **H.2, the success path:** with the helper taking 150 s, the restart
    itself succeeded, but the job wait ran out: `service_job_unsettled`.
    After that the run sent only the record's reads, and the hold
    offered Accept only.
  - The first try of H.1 is kept in the log. With the helper still at
    150 s, the Restore's own start pulled the helper in again and ended
    `service_job_unsettled`: the success path, working as designed. I
    reran it with the helper at 1 s for the Restore.

**2. (High, final attempt) Reload before the signed comparison.**
- A non-empty `restore apt` now takes dpkg's frontend lock before its
  comparison and holds it through the planning and any reload. It is
  released before the package step, whose hook compares the vector again
  under apt's own lock.
- Under that lock, in this order:
  - the comparison vector settled;
  - each signed effect's starting installed state is the one on disk.
    Any difference is `host_changed`, naming the package, which is
    terminal on the desk.
  - only then the planning;
  - then the planned set against the signed one. A difference there, with
    every installed state as signed, is an ordinary solver difference
    (`effect_set_changed`).
- **Test:** `an_expected_restore_runs_only_as_expected`, two cases:
  - another installed version signed, with the unit's view stale:
    `host_changed`, no simulation, no reload;
  - a removal left out of the signed set: `effect_set_changed` after only
    the simulation.
- **The lock risk I flagged:** apt's simulation and the planning work
  under the lock. A6 (restored) and A7 (the owner's Restore) passed on
  the final binaries.
- **VM** (`reload.sh`):
  - The row read *Not working*. Another updater put `udpi-demo-a` back to
    1.0-1, and its unit file changed without a reload
    (`NeedDaemonReload=yes`).
  - The row Restore's package restore was refused `host_changed`
    (`udpi-demo-a`), its log ending *the host is not in the state the
    desk expects: nothing is restored*, with no reload.
  - `NeedDaemonReload` was still `yes` afterwards, and the hold offered
    Accept only.
  - systemd logged one *Reloading…* 1.3 s before the Restore's recovery
    began. It came from the desk's check pass (its read-only planning),
    not from the Restore. Planning without a vector may reload by design.
- **The sweep for this class** (reload-capable work before a comparison):
  - `apt-upgrade`, `apt-install` and `apt-repair` compare their signed
    set (or `apt-repair`'s pending set) before the unit check that can
    reload. I tried adding the installed-state check to them as well. It
    turned fixture inconsistencies into `host_changed` without closing
    any reload-before-comparison path, so I reverted it.
  - `service` and `restore path` never reload.
  - The live check reloads only after a package step began.

**5. (Medium) The deadline at the submission boundary.**
- The deadline is checked again after the durable write, right before
  the action is spawned. If it has passed, nothing is submitted, the
  outcome is unchanged, and `unit_query_failed` is recorded (also in
  `retries`).
- Every runner fixes its bound before spawning the program, starts
  nothing once the bound is spent, and bounds its output collection by
  the same deadline. That applies to `program::run` (its pipe grace now
  capped by it), `units::run::stream` and the `systemd` runner, whose
  output read is now bounded too.
- A job list read after its wait's bound is never taken as settled.
- **Test:** `a_stalled_write_past_the_deadline_submits_nothing`, using the
  new test-only hook `/hook/stall-after-outcome`, which is in the
  release check's forbidden list.

**6. (Medium) Crash cleanup.**
- Before the desk admits any run, `sweep_leftover_masters` acts on every
  process of the desk's user whose command line is a master
  (`ControlMaster=yes`) on a socket in the desk's own `<state>/ssh`
  (`m-<16 hex>`):
  - it is killed (`SIGKILL`), whether its socket is up or it is still
    opening;
  - it must be shown gone (exited or a zombie) within 5 s.
- Only then is a socket that nothing listens on (a refused connection)
  removed.
- Anything still answering, a socket that cannot be probed, or a master
  not shown gone fails the sweep, and the desk then admits no SSH run.
- One desk at a time holds the state directory, so no other master is
  there. A desk's first start (no directory yet) has nothing to sweep.
- This identifies the opening child by its command line, so it does not
  rely on parent-death signals, which are tied to the thread that forked
  the child.
- Supervision stays optional.
- **Test:** `the_startup_sweep_ends_every_earlier_master`:
  - a master still opening and a live master are both ended and their
    socket removed;
  - other names, non-socket files and another directory's master are
    left alone;
  - something else answering fails the sweep and keeps the socket;
  - a desk's first start passes.
- **VM** (`deskdeath.sh`): a desk started without supervision
  (`KillMode=process`) was killed with `SIGKILL`.
  - **With a master still opening** (sshd paused):
    - the orphaned master stayed;
    - once sshd resumed, it published its socket;
    - the next desk ended it and removed the socket before admitting
      anything.

    The master listed after that is the new desk's own: it took the
    claimed run up again.
  - **During a 45 s restart with a live master:** the next desk ended the
    orphan and removed its socket; nothing was left. The interrupted run
    is *uncertain*.

**A13.1 again:**
- A Stop during the restart's start left start job 67618 running.
- The owner's Restore sent only its status read and was refused.
- Once the job was gone, the next Restore was *restored and confirmed*.
- A6 and A7 passed as above.

**Behaviour changes, disclosed:**
- A successful unit action now waits for every job on its walked units,
  up to 120 s. A job still running then (from the action, or anything
  else on those units) is `service_job_unsettled`, which is terminal.
- A unit action whose request did not end, with no recorded units,
  bars every later change: Accept only, in effect.
- `service status` now reads the whole job list.
- A non-empty restore holds dpkg's frontend lock from its comparison to
  its planning.
- A desk whose sweep fails admits no SSH run.

**Checks** (`0d2bf64`):
- fmt and clippy (`-D warnings`) clean;
- workspace tests: 161 results, 2802 passed, 0 failed, 24 ignored, with
  the four `SKIPPED` lines;
- the release check's test passed.

**VM:** five sessions on test VM 1, each rolled back before and after; the
VM is stopped at the end. The logs begin with the commit and the
binaries' SHA-256. The first session ran on `6afe5ee` and found the
first-start defect. The sessions on `0d2bf64` are: A6, A7, A13.1 and the
desk death; the helper; and the reload case.
