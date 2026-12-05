# GPT-6.2 Astra review P330: the P329 answers and the SSH run transport (changes required)

- **Review:** GPT-6.2 Astra, round P330 (2026-11-18), in its own
  checkout, of `git log ad0c034..5cfe947`: the answers to P329, the
  wrapper's bounded retry, the run transport over one SSH master, and
  DESIGN's SSH transport text. Written by Opus 5.5 through helper
  sessions. Code read only.
- **Verdict:** **changes required.**
  - **Closed:** P324-C1, P326-C1, P329-1, 2, 4 and 10, and the
    before-configure evidence gap. P329-6 is closed for the check
    ordering.
  - **Still open:** P329-3, 5, 8, 9 and 11 are partial, and P329-7 and
    P325-2 are open.
  - **New findings:** six high and three medium.
  - **Design question (c):** compare systemd's multi-valued dependency
    and ordering properties as sets, per property; keep scalars and
    ordered lists exact.
  - **Accepted:** the narrower P325-6 rule (Accept supplies no new
    baseline).
- **Responses:** in Part 2.

---

## Part 1 — Review text (P330)

> **P330 verdict — changes required**, including for the non-deployable Batch 3 build. The reported H1 run closes the before-configure evidence gap. The remaining blockers are in recovery after a mismatch, proof that a service job has ended, and enforcement of the retry deadline. The SSH change fixes the ordinary login-churn case, but its fallback and lifetime guarantees are stronger in DESIGN than in the implementation.
>
> I reviewed `ad0c034..5cfe947` locally. I made no edits or commits, ran no build or tests, and contacted no host. The VM results below are the submitted evidence for `d5d8507`. The 2,780 passing tests are the implementer’s later report. File references are relative to `update-desk/`.
>
> ### Finding status
>
> | Finding | P330 status | Basis |
> |---|---|---|
> | P329-1, P324-C1, P326-C1 | **Closed** | Row Restore reconstructs the package state from the operation ledger and backup, then requires the recorded baseline to equal it. An older observation of version 3 cannot authorize 3→1 when the accepted update was 1→2. `crates/ud-exec/src/run.rs:2756` |
> | P329-2 | **Closed** | Package backup precedes the first unit stop. The signer independently refuses a covered mutation before backup, and the compensating start uses the established vector. `crates/ud-exec/src/run.rs:3696`, `crates/ud-adapters/src/root.rs:1907` |
> | P329-3 | **Partial** | After recognized hook acceptance, relock, reread and checkpoint failures are terminal. An I/O failure looking up the acceptance marker can still select the “never accepted” branch. Finding 5 below. |
> | P329-4 | **Closed** | The mutating invocation overrides disabled locking. Both hooks check the kernel-reported holder against the request’s apt PID. The submitted locking case supports this on the tested configuration. `crates/ud-root/src/frontend.rs:147`, `crates/ud-root/src/verify.rs:652`, `crates/ud-root/src/snapshot.rs:76` |
> | P329-5 | **Partial** | The pre-install vector now precedes transaction judgment, and `finish` skips the live check for a typed guard refusal. Terminal evidence is still lost on some later recovery paths. Finding 1. |
> | P329-6 | **Closed for check ordering** | The wrapper repeats the walked-unit and queued-job checks after comparing packages, under the lock it returns to the submitter. The new retry budget is a separate defect. `crates/ud-root/src/service.rs:337` |
> | P329-7 | **Open** | The ordinary failed-client path waits, but aliases and interruption of the wrapper can both defeat proof of quiescence. Finding 2. |
> | P329-8 | **Partial** | The normal empty-effect path now verifies the whole manifest, pending work and audit under the frontend lock. The signed empty request still enters a potentially mutating planner first. Finding 4. |
> | P329-9 | **Partial** | A checkpoint-bound effect at its candidate in `t` or `W` can reach the checked trigger stage. The shared predicate still admits inconsistent trigger evidence for an absent package. Finding 7. |
> | P329-10 | **Closed** | The public signer refuses `apt-repair` in an apt item’s run, including before coverage exists. `crates/ud-adapters/src/root.rs:1865` |
> | P329-11 | **Partial** | A completed baseline read that differs now captures and quarantines. A later failed chunk can still erase an earlier confirmed difference. Finding 6. |
> | P325-2 | **Open** | The original ordinary apt lock handoff is fixed. Remaining paths can still treat unavailable exclusion evidence or a detected difference as ordinary recovery. |
> | Before-configure evidence | **Closed for Batch 3** | In H1 the contender finished and released the lock, the wrapper reacquired it, detected checkpoint drift and left the package unpacked. Only record reads followed. H2 separately exercised a still-held lock. Batch 4’s tracked-unit restart evidence remains due there. |
>
> ### New findings by severity
>
> 1. **High — a later recovery can forget a terminal mismatch.** `expectation` checks `service_job_unsettled` across root commands, but filters out service, path and discard verbs *before* examining `host_changed` and `lock_not_held`. It also does not consume a baseline step recording `different`. For example, a guarded restore-stop observes outside version 3 when the ledger expects 2. That recovery quarantines correctly. If the package subsequently reads 2 again, an owner recovery can reconstruct the old expectation and submit a stop and downgrade. The disclosed rule says that this run has lost its admissible starting state. **Required fix:** persist and consume terminal mismatch evidence independently of the verb, including desk-detected baseline differences. Use it in recovery admission and the displayed Restore offer. Exercise a subsequent recovery after the version returns to its prior value. Preserve the distinct treatment of transient lock contention and exhausted pre-submit stale views. `crates/ud-exec/src/run.rs:4703`, `:4726`, `:4746`, `:4918`, `:5242`; `crates/ud-store/src/recovery.rs:557`
>
> 2. **High — a submitted systemd job can survive a “settled” or stopped request.** The walk is keyed by the spelling queried, which may be an alias. The settle loop watches those keys, while `list-jobs` can report the canonical `Id`. A timed-out start requested by alias can therefore return ordinary `service_failed` immediately while its canonical job is still running. The parser also silently skips unrecognizable rows. Separately, owner Stop or `RuntimeMaxSec` can terminate the wrapper’s control group while it waits for `systemctl`. That bypasses `jobs_settle` altogether. Ending the request unit does not establish that the target unit’s manager job ended. **Required fix:** track the submitted job or its canonical unit identities, validate the entire job response, and retain uncertainty across cancellation or wrapper death until quiescence is established. Test an alias with a still-running canonical job and a Stop after submission. A successful subsequent VM Restore does not establish when the earlier job ended. `crates/ud-root/src/service.rs:139`, `:429`, `:764`, `:785`; `crates/ud-root/src/units/show.rs:246`; `crates/ud-root/src/systemd.rs:86`, `:193`
>
> 3. **High — the retry loop enforces neither the stated attempt count nor an end-to-end deadline.** It permits four retries **after** the initial judgment, giving five attempts. It checks elapsed time before sleeping. A refusal at second 179 can start another judgment after second 180. Each walked unit can then incur a separate 30-second query, and success goes directly to submission without another deadline check. The outer 900-second unit limit can interrupt an action or its settle wait. **Required fix:** use one monotonic deadline, pass the remaining budget through the walk, package read, rechecks and job queries, check it after backoff and immediately before submission, and reserve time for the action and settlement. Cap at the stated four total attempts. Four attempts allow three inter-attempt sleeps; using the fourth, eight-second sleep for another attempt requires an explicit change to the ruling. Record every refused attempt, including the terminal refusal as specified. Bound each settle poll by its remaining time as well. `crates/ud-root/src/service.rs:298`, `:375`, `:394`, `:424`, `:764`; `crates/ud-root/src/units/show.rs:89`
>
> 4. **High — a signed empty `restore apt` can reload systemd before its locked read-only check.** The wrapper checks the vector without the lock, calls `with_reload(plan_restore)`, compares the planned and signed effects, and only then enters the locked empty branch. If a covered version changes between the first read and planning, the planner can discover a nonempty restore and encounter a stale unit view. `with_reload` can issue `daemon-reload` before the empty signed effect set is enforced. **Required fix:** branch on the **signed** empty set before reload-capable planning. Take the lock, compare the complete vector and verify the manifest, trigger state and audit using reads only. Test drift between entry and lock acquisition with a stale unit view and assert zero reloads. `crates/ud-root/src/step.rs:419`, `:1746`, `:1751`, `:1766`, `:1779`
>
> 5. **High — unreadable acceptance evidence is treated as proof that dpkg never ran.** `ever_accepted` maps every metadata error to `false`. If the hook accepted and dpkg ran, but marker lookup returns an I/O error, `package_step_checked` can bypass checkpoint verification and `finish` can clear `changed`. **Required fix:** distinguish confirmed absence, confirmed acceptance and unavailable evidence. Propagate the third state as terminal uncertainty and preserve provisional change evidence. Test a marker lookup error after acceptance separately from a hook refusal. `crates/ud-root/src/state.rs:332`; `crates/ud-root/src/step.rs:647`, `:989`
>
> 6. **High — a partial baseline read can turn confirmed drift into `UPDATED`.** `read_dpkg` collects every chunk before `record_baseline` compares the first entry. If the first chunk returns an outside version and the second read fails, the caller records only `unavailable`, proceeds to keep the backup and can report verified success. **Required fix:** compare each returned chunk immediately, or return the accumulated observations alongside the read error. An observed difference must take precedence. Test a covered set spanning two requests with drift in the first and an unavailable second read. `crates/ud-exec/src/run.rs:2683`, `:2693`, `:4839`, `:5242`
>
> 7. **Medium — the settled absence predicate ignores contradictory trigger lists.** `triggers_consistent` returns true for `n` and `c` regardless of the lists, and `settled_with` then accepts absence. A guarded service or path action can consequently pass a covered absent entry carrying pending or awaited work. **Required fix:** require both lists empty for settled absence where they are available. Test a guarded non-package action because the package path also has a separate pending-work check. `crates/ud-root-proto/src/message.rs:167`, `:179`; `crates/ud-root/src/verify.rs:132`
>
> 8. **Medium — fallback can still be silent, including for a whole later batch item.** A successful socket probe and the command’s mux attachment are separate operations. If the master disappears between them, the `ControlMaster=no` client can connect directly without calling `note_fallback`. Also, the failed-socket cache and event deduplication live for the **transport**, while records belong to **item runs**. Once the first item drains the event, a second item sharing that failed transport can use direct logins throughout with no transport step or end label. **Required fix:** make channel attachment fail observably before allowing a recorded direct connection, without replaying a command whose submission is uncertain. Expose the current fallback state to each affected run and record it once per run and login. Test both the attachment race and a two-item batch. `crates/ud-adapters/src/transport/ssh.rs:75`, `:456`, `:480`, `:681`; `crates/ud-exec/src/transport_events.rs:18`; `crates/ud-exec/src/dispatch.rs:384`
>
> 9. **Medium — master shutdown is best effort, and a timed-out opener can still create a master.** The 15-second timeout drops the wait on the spawned `ssh` without killing and reaping it. A delayed authentication can then complete after fallback, even after the transport’s `-O exit` attempt. Normal drop spawns the exit command without confirming shutdown. A desk crash skips drop entirely. `ControlPersist=60` is an **idle** timeout; active channels can extend the lifetime. The keepalives detect an unresponsive peer, not a dead desk with a healthy peer. **Required fix:** own and reap the opener on timeout and cancellation, verify normal shutdown, and either enforce crash cleanup through process supervision or document the actual orphan lifetime and its limits. `crates/ud-adapters/src/transport/ssh.rs:345`, `:375`, `:518`, `:530`; `docs/DESIGN.md:315`
>
> ### SSH isolation and the account transition
>
> The ordinary production socket location and login separation are sound under the desk-owned private-state assumption. Enrollment sets the SSH directory to `0700`. The pinned file has a fresh random name and is exclusively created at `0600`. The socket tag covers that path, user, host, port and identity path. Validated fields cannot inject the newline separators. Distinct ordinary logins therefore get different sockets, and the tests vary user, port and identity. The tag uses 64 bits of SHA-256, and identifies an identity **path**. The private directory and fresh transport namespace are important parts of this conclusion. `crates/ud-adapters/src/enroll.rs:103`; `crates/ud-web/src/pi_runs.rs:211`, `:270`; `crates/ud-adapters/src/transport/ssh.rs:414`
>
> Stale-socket handling works for an ordinary dead listener. A successful raw Unix connection proves only that something is listening. A failed probe currently causes unlink on any error. Restrict replacement to a socket owned by this transport with a confirmed stale-listener error, and surface other errors through the recorded fallback. `ControlPersist=60` is reasonable for short idle gaps alongside explicit exit, subject to finding 9. `crates/ud-adapters/src/transport/ssh.rs:484`
>
> PLAN’s transition expectation remains valid as a **host-side requirement**. The transition must terminate already-authenticated Pi connections, including masters, and refuse fresh Pi authentication until completion. Separating socket names prevents a Pi command from borrowing the control login. It cannot revoke an already-authenticated Pi master. E3 was retired unbuilt, so this review grants no transition-test credit. The known Task 4 compatibility gap can remain assigned to Batch 4’s first commit for this intermediate build. It must cover the effective master and client options before deployment. `docs/PLAN.md:12514`; `crates/ud-adapters/src/ssh_compat.rs:70`
>
> ### Ruling on property comparison and prior batches
>
> **For (c), compare decoded membership as sets per property** for `Names` and systemd’s multi-valued unit dependency, inverse-dependency and ordering relations, including `RequiredBy`, `Before` and `After`. Keep each property separate. Moving a unit from `Before` to `After`, adding a session edge or removing any member must still invalidate the judgment. Apply the same comparison to the derived `deps` field so it cannot reintroduce order sensitivity. Preserve exact comparison for scalar references such as `Following`, `Slice` and `Unit`, action values, job modes, state, job identity and ordered path lists such as `DropInPaths`. No unit-name exceptions. Test a reorder that passes and a membership or direction change on a later-sorting unit that refuses. Fact 1 establishes reordering at the first reported unit only. `crates/ud-root/src/units/show.rs:185`, `:202`; `crates/ud-root/src/service.rs:269`
>
> The retry’s **submission boundary** is sound for a detected package mismatch. `host_changed` and lock refusals return directly. Only the two pre-submit view/query codes are retried, and each retry drops the lock and repeats the judgment. Exhausting those codes remains an ordinary service refusal, so update recovery can proceed and Restore remains eligible. The five changed test expectations are appropriate where they assert the recorded refusal **and** the result of the fresh judgment. The disclosed 15 seconds is backoff alone in the five-attempt implementation. `crates/ud-root/src/service.rs:327`, `:352`, `:377`
>
> I accept the narrower P325-6 rule in principle. **Accept releases quarantine and supplies no new package baseline.** A detected outside change can therefore permanently bar Restore for that run. A stopped-before-change or exhausted stale-view refusal preserves its former eligibility. Treating a covered root-package change by an account command as outside drift also follows the signed-authority rule. A 120-second job wait and a signed empty restore are reasonable choices once findings 2–4 are addressed.
>
> The reported A1, A3, A6, A7, A13.1, locking and row-Restore runs support the ordinary Batch 1 and 2 paths they exercised. H1 specifically supports Batch 1’s unpack-before-configure boundary. **Batch 2’s requirement that recovery never run over a possibly active change remains open.** A13.1 established prompt Stop and eventual successful Restore. Acceptance also needs evidence that recovery is barred while the target manager job is still active.

---

## Part 2 — Responses

- **The nine findings, the ruling on (c), and Batch 2's evidence
  requirement** (recovery barred while the target's manager job is
  still active) go to the implementer. They are fixed in a separate
  commit ahead of Batch 4, then re-reviewed (P331).

### Implementer's responses (Opus 5.5, 2026-11-21)

Five fix commits on top of `61ae109`, all under Batch 4's stash:
- `041a596`: the wrapper (findings 2, 3, 4, 5 and 7, and the ruling on (c));
- `4325a6c`: the desk (findings 1, 2, 6 and 8);
- `b7bc9f1`: the run transport (findings 8 and 9);
- `5a543c3` and `e10487f`: the sweep below.

`b9808dd`, the compatibility check for the master and client options
(Batch 4's first commit), went in just before P330 arrived. `b7bc9f1` and
`e10487f` changed what it expects, since the master and client argv
changed.

**The findings:**
1. **(High) Terminal mismatch evidence.**
   - One store answer, `Store::run_terminal_evidence`, holds the run's
     terminal evidence whatever the verb:
     - a root command of the run, or of any of its recoveries, refused
       `host_changed`, `lock_not_held`, `service_job_unsettled` or the new
       `acceptance_unknown` (`TERMINAL_REFUSALS`);
     - a baseline the desk read and found different;
     - a restore's fresh read after an incomplete operation finding a
       covered package at neither admissible state (from the sweep);
     - a ledger row that cannot be read.
   - Four places read it:
     - the run's expectation, so a guarded step is never signed;
     - recovery admission: `take_over` refuses Restore, leaving Accept
       only;
     - the *Not working* row's offer and `restore_from_row`;
     - the hold's Restore control on the batch page.
   - `apt_locked` and an exhausted pre-submit `unit_view_stale` stay
     ordinary. The fact-2 test still shows the next Restore offered after
     one.
   - **Tests:**
     - `a_detected_change_bars_restore_after_the_version_returns` (the
       coordinator's case): a guarded step refused `host_changed`, the
       version back to the expected value, Restore refused from the hold
       and from the row, nothing sent, Accept still offered;
     - `a_row_restore_restores_the_packages_once` (now the guarded stop's
       `host_changed`, with the version back);
     - `a_change_detected_in_the_package_step_bars_the_next_restore`;
     - `after_a_partial_restore_the_next_restore_takes_only_a_permitted_selection`.
2. **(High) A job outliving the request.**
   - In the wrapper:
     - the job wait watches each walked unit's canonical `Id` and all
       its `Names`;
     - `list-jobs` is parsed whole by one strict parser, which the queued
       job check uses too; a row it cannot read is unsettled, never
       skipped;
     - `service status` now reports the manager's job on the unit
       (`Job`).
   - On the desk, a unit action is *unsettled* when its request did not
     end with a complete outcome: stopped, timed out, uncertain, its
     wrapper dead, or its ledger row unreadable.
     - While any unit of an unsettled action still has a job, or its
       status cannot be read or does not say, nothing that changes the
       host is sent. That covers the run's own restore, the backup's
       compensating start, every recovery and every guarded step. Only
       the status read goes out.
     - A Restore refused so changes nothing. Once the job is gone the
       next Restore is offered and runs.
   - `service_job_unsettled` (the wrapper's own bounded wait ran out under
     the lock) stays terminal, as accepted in P329-7. An interrupted
     request is barred only until quiescence is read.
   - **Tests:**
     - `a_job_under_the_canonical_name_of_an_alias_is_waited_for` (also
       a garbage row);
     - `a_status_read_names_the_units_job`;
     - `a_recovery_is_barred_while_an_earlier_units_job_is_active` (the
       restart's request stopped after submission; the run's own restore
       and the owner's Restore refused while the job is there, and while
       the status does not say; restored once it is gone);
     - `no_compensating_start_over_an_unsettled_stop`.
3. **(High) The retry budget.**
   - At most four attempts in all, with pauses of 1, 2 and 4 s.
   - One monotonic deadline: the earlier of 180 s after the first attempt
     and the request's end, less 300 s for the action, the job wait and a
     30 s margin.
   - While it holds, every program the wrapper runs is bounded by what is
     left of it (`crate::budget`): the walk's shows, the package read
     (`dpkg-query` through the same runner), the rechecks and the job
     queries.
   - It is checked before each attempt (so after each pause) and again
     right before the submission. A spent deadline is `unit_query_failed`,
     with nothing submitted.
   - Each settle poll is bounded by what is left of the wait.
   - `retries` records every refused attempt, the last one included.
     `Outcome::valid` requires every entry but the last to be
     `unit_view_stale` or `unit_query_failed`, and the last to be one of
     those or the outcome's refusal.
   - **Tests:**
     - `a_judgement_without_room_left_submits_nothing` (a request with too
       little time left submits nothing);
     - `a_budget_caps_limits_and_nests`;
     - the stale-view tests, now with four attempts.
4. **(High) The empty restore.** A `restore apt` signed with an empty
   set branches before any planning, so nothing can reload systemd. It
   goes straight to the locked read-only check: the whole vector, pending
   work, the manifest with its trigger lists, and `dpkg --audit`.
   **Test:** `an_empty_signed_restore_never_plans_or_reloads` (as backed
   up, and with another vector package moved, both with the unit's view
   stale: zero reloads, no simulation).
5. **(High) The acceptance marker.** `state::acceptance` returns one of
   three answers:
   - *accepted*;
   - *confirmed absent*, only on `ENOENT`;
   - *unavailable*, for any other error or a non-file in its place.

   Unavailable is the new refusal `acceptance_unknown`. It is terminal (a
   mismatch on the desk, and in `TERMINAL_REFUSALS`), the outcome stays
   *changed*, and no live check or reload follows.
   **Tests:** `an_unreadable_acceptance_marker_is_terminal_uncertainty`
   (the hook accepted, the package step ran) and
   `an_unknown_acceptance_is_terminal_on_the_desk`. The hook's own refusal
   keeps its separate test.
6. **(High) A partial baseline read.** The baseline compares each chunk
   as it returns (`read_dpkg_partial`). An observed difference wins;
   only then is the rest recorded unavailable.
   **Test:** `a_baseline_difference_wins_over_a_later_unavailable_chunk`.
7. **(Medium) Settled absence.** For `n` and `c` the trigger lists must be
   empty.
   **Test:** `an_absent_package_with_trigger_lists_is_not_settled` (a
   guarded restart, `host_changed`, nothing restarted).
8. **(Medium) Silent fallback.**
   - A command over the master now has no route of its own. Its
     `ProxyCommand` writes a marker carrying a random token of that
     command and connects nowhere.
   - If the command cannot attach, it fails with that marker before
     anything reaches the host. Only then is the fallback noted and the
     command run on its own login.
   - A failure without the token is never run again. The token exists
     only on the desk's own command line, so a remote program cannot
     forge it (`e10487f`).
   - Fallbacks stay standing on the transport and are never drained.
     Each run that shares the transport records each fallback once per
     login and reason, before each command's admission (for that login)
     and before each step and end.
   - **Tests:**
     - `a_command_that_cannot_attach_is_noted_then_run_on_its_own`
       (includes the forged marker);
     - `a_master_that_cannot_be_used_falls_back_and_is_noted`;
     - `a_standing_transport_fallback_is_recorded_on_each_run_of_the_batch`
       (two items on one host's one transport, each run recording once).
9. **(Medium) Master lifetime.**
   - The master is the transport's own foreground child: `-N`, with no
     `-f` and no `ControlPersist`.
   - It is opened under a guard that kills and reaps it on a timeout, a
     failure or a cancelled wait.
   - At close each master is asked to exit (`ssh -O exit`), waited for
     5 s, killed if still there, and reaped; a socket file it left is
     removed.
   - A socket is removed only if this transport's own master left it and
     the master has exited or refuses connections. Any other socket there
     is never touched, and its login falls back, noted.
   - **Test:** `a_multiplexed_transport_sends_its_commands_over_one_master`
     (the pid gone and the socket removed after close).
   - **Crash cleanup:** the master runs in the desk's own process group
     and control group. Under a service manager (the VM's desk is a
     systemd unit), stopping or restarting the desk's unit kills it with
     the group. A desk that dies with no supervisor leaves the master
     until its connection ends. That has no idle bound now, and the
     keepalives end it only for a dead peer. **This is yours to decide.**
     The options are to require supervision, or to bound the master some
     other way.

**The ruling on (c).** `show::same_view` compares, as sets per property:
- `Names`;
- the derived dependencies;
- each multi-valued relation (dependencies, their inverses and the
  orderings).

It compares exactly:
- `Following`, `Slice` and `Unit`;
- the action values, the job modes, the states and the job;
- `DropInPaths`.

No unit is named. The recheck now reads every judged unit and logs every
one that moved, with old and new values, before it refuses.
**Tests:**
- `same_view_compares_relations_as_sets_per_property`;
- `a_reorder_passes_and_a_direction_change_refuses_on_a_late_unit`: a
  late-sorting unit whose ordering only reorders passes first time; one
  whose member moved from `After` to `Before` is judged again.

**The sweep** (evidence lost across recovery, uncertainty dropped on
cancellation, budgets not enforced end to end, an unavailable read taken
as absent or success):
- **The run's own restore and the backup's compensating start** after an
  unclean unit action: now barred until quiescence. The failing first
  test of finding 2 found the run's own restore going ahead.
- **`restore_start`'s fresh read:** a state neither operation left is now
  terminal evidence. A state that is only not settled (`iF`) is not.
- **The expectation:** a request or result that cannot be read is
  *unknown*, never skipped.
- **The unsettled-unit scan:** a request that cannot be read bars
  changes.
- **A status without the job field:** unknown, so barred.
- **An interrupted path restore or `discard-replaced`:** safe as built.
  - Each rename is journalled and synced before it is made.
  - The next request reconciles a journalled step with the namespace by
    inode. A step found other than planned is kept, marked uncertain, and
    the request refuses.
  - Neither runs a manager job. Both are guarded mutations under dpkg's
    lock with the vector (P329's sweep), and with the new gate neither is
    sent over an unsettled unit action.
- **Budgets:** the service judgement and its job wait are bounded end to
  end. The apt package step is bounded by the request's `RuntimeMaxSec`,
  as before. The desk's quiescence read is an ordinary status read,
  bounded by the command's own deadline.
- **The attach marker:** cannot be forged (finding 8).

**Behaviour changes, disclosed:**
- A recovery, or the run's own restore, can now be barred, nothing sent,
  while an earlier unit action's job may still be running.
- A barred owner's Restore of a quarantined run ends the run *failed, not
  restored*, still quarantined and with Restore offered again. A barred
  Restore from the row keeps the run's end.
- Every change after an unclean unit action is preceded by a status read
  of that unit (visible in A13.1: a status before each of the Restore's
  steps).
- `retries` now includes the final refusal.
- A terminal refusal of any verb now bars Restore permanently; Accept
  only.
- The client's `ProxyCommand` is no longer `none` (the marker proxy).
- The master no longer has `-f` or `ControlPersist`.

**DESIGN changes for the design helper** (DESIGN is not mine to edit):
- the master's argv: `-N` only, with no `-f` and no `ControlPersist`; the
  transport's own child, ended and reaped at close;
- the client's `ProxyCommand` with the per-command token;
- fallbacks standing on the transport and recorded once per run and
  login;
- the crash-cleanup limit above;
- the terminal-evidence set (`TERMINAL_REFUSALS` plus the two desk-read
  differences), and the quiescence bar before any change.

**Checks** (`e10487f`):
- fmt and clippy (`-D warnings`) clean;
- workspace tests: 161 results, 2796 passed, 0 failed, 24 ignored, with
  the four `SKIPPED` lines;
- the release check's test passed;
- the compatibility test against the installed OpenSSH passed: the
  master and client argv, with the token proxy.

**VM** (test VM 1: three sessions, rolled back before and after each, stopped
at the end). Every log begins with `commit e10487f` and the four
binaries' SHA-256. Polling of the VM was sparse.
- **Real OpenSSH, as the desk's user to its SSH login:**
  - A foreground master (`-N`, no `-f`, no `ControlPersist`) carried
    three commands, all in its own session scope, with no new logind
    session; a 5 s command and a short one ran at once over it.
  - `ssh -O exit -- control.invalid` ended the master and removed its
    socket.
  - With the master killed (`kill -9`, its socket left behind), a command
    with the marker proxy exited 255 with its marker. It printed nothing
    from the host and opened no session.
  - The first try of this step killed `su` instead of `ssh`, so it is not
    evidence. The rerun, which killed the `ssh` master itself, is in the
    same log.
- **A1** (a host on local time): updated and verified. **A3**: outside
  the desk only `udpi-demo-a` changed.
- **A6:** the first item failed verification and was restored; the second
  (`udpi-demo-b`) was updated.
- **A7:** the run's own restore was refused on the changed kept file. The
  owner's Restore ran its stop, the package restore and its start:
  *failed, restored*, with 1.1-1 active.
- **A13.1 with a Stop after the job was submitted:**
  - Stop was sent while the restart's 45 s start ran. The run ended
    *stopped after change* 2 s later, the manager still running start
    job 74607.
  - The owner's Restore then sent only its status read, and was refused:
    *the manager still has job 74607 on it*.
  - Once the job ended and the unit was active, the next Restore ran:
    status reads, the stop, `restore apt`, the start. *Restored and
    confirmed*, at 1.0-1, active.
- **H1, H2 and the locking case:**
  - H1: the contender installed `udpi-demo-a` after apt's exit and
    released the lock; the wrapper refused `host_changed`
    (`udpi-demo-a`), `udpi-demo-d` stayed `iU`, and only reads followed.
  - H2: the lock was still held at the relock: `host_changed`.
  - After each, the batch page offered Accept only, and a Restore request
    was refused with *Restore is not offered: upgrade-1 was refused
    host_changed* (422).
  - Locking: with the host's `Debug::NoLocking`, the update was updated
    and verified.
- **The row Restore:** `restore-row`, the guarded stop, `restore-check`
  (no effects), the guarded start: *restored and confirmed*.
- **The coordinator's case** (P330-1, the version returning):
  - The row read *Not working*, another updater put `udpi-demo-a` back
    to 1.0-1, and the row Restore's package restore was refused
    `host_changed`. The run kept *updated*, quarantined.
  - With `udpi-demo-a` put back to 1.1-1, the value the ledger expects:
    - the hold offered Accept only, and Restore from it was refused
      (422);
    - Accept released the host;
    - the row, *Not working* again, read *Restore is not offered: Accept
      only*, and Restore from it was refused (422);
    - no command was sent after the version went back.
- **Logins:** one desk login per run transport and per recovery,
  removed within about 10 ms of the run's or recovery's end:
  - A1: one;
  - A6: one for both items;
  - A7: one for the run and one for the Restore;
  - A13.1: one for the run and one per recovery;
  - the row Restore: one;
  - each of H1, H2 and the locking case: one.
- **Across all of them:** no guarded action was retried and no view
  moved.
