# Issue resolver: P325-2 (not critical, awaiting Astra's confirmation)

- **Why escalated:** P325-2 was raised in P325 and was still open or
  partial after P326, P329 and P330, which is more than two fix attempts.
  Under the owner's rule of 2026-11-21, an Astra finding that fails two fix
  attempts goes to two independent judges.
- **What was judged:** HEAD `b7bc9f1`, which includes the newest attempt
  (`041a596`, `4325a6c`, `b7bc9f1`). Astra has not reviewed that attempt yet.
- **The bar:** critical means, in a realistic case, any of these:
  - a wrong or unrecoverable change on a managed host;
  - a lost or unusable backup, or a restore over the wrong state;
  - an action the owner did not authorise;
  - a breach of the `AGENTS.md` safety or privacy contract.
- **Judges:** Claude Fable 5.2 (high) and Gemini 4 Carbon (high), each in
  its own checkout. Both were read-only and neither saw the other's answer.
- **Verdicts:** both **not critical**. Both say HEAD closes the paths Astra
  named, and that any remaining path still meets a lock-held comparison
  before every mutation. The narrower remaining paths they name:
  - `effect_set_changed` is not terminal when packages change between the
    unlocked check and planning;
  - an `uncertain` non-package command loses its refusal code in
    `close_requests`;
  - `quiescent` polls only the target unit's job.
- **Decision:** not critical. Both judges' reasoning goes to GPT-6.2 Astra
  for confirmation in P331, together with the question of whether these
  paths may stay open past the full VM test.
- **Follow-up already asked for:** a test and a VM case for "a guarded step
  is refused `host_changed`, the version returns, and Restore is refused
  from the hold and the row".

---

## Part 1 — Claude Fable 5.2

> VERDICT: not critical
>
> BAR CLAUSE: none
>
> FAILURE SCENARIO: HEAD closes every path Astra named; this is from a code read, and I ran no tests.
> - **P330-1 (a later recovery forgets a terminal mismatch):** closed. The store now returns one answer, `terminal_evidence_in` (`update-desk/crates/ud-store/src/recovery.rs:439`). It fires on any root command, whatever the verb, refused `host_changed`, `lock_not_held`, `service_job_unsettled` or `acceptance_unknown`, on an unreadable ledger row, and on a baseline step recorded `different`. Four places read it:
>   - the hold's Restore admission (`recovery.rs:139`);
>   - the row offer and row admission (`recovery.rs:553`, used by `restore_from_row` at `:687`);
>   - the run's own expectation (`update-desk/crates/ud-exec/src/run.rs:4710`);
>   - the page's Restore control (`update-desk/crates/ud-web/src/view_updates.rs:601`).
> - **P330-5 (unreadable acceptance marker):** closed. Only `ENOENT` counts as absent, and anything else is terminal `acceptance_unknown` (`update-desk/crates/ud-root/src/state.rs:349`, `step.rs:1006`).
> - **P330-6 (partial baseline read):** closed. Chunks are compared as they return and a difference wins (`run.rs:2684-2726`).
> - **P330-2 (job outliving the request):** closed on the desk side. No restore runs until each unsettled unit's status shows no job (`run.rs:4157`, `:5174`, `:5021-5103`).
>
> REACHABLE AT HEAD: no, for the named paths.
> - **Astra's example:** a guarded restore-stop sees version 3 where 2 is expected, and the version later returns to 2. The refusal is stored in `outcome.refused.code` (`ud-root/src/service.rs:867`), the field the query reads, and recovery commands are written under the same run id. The next Restore is then refused at admission, and `expectation()` returns `Unknown`, so `restore_start` (`run.rs:4972`) and `expected_restore` (`run.rs:2759`) send nothing.
> - **Tests:** `ud-exec/tests/run.rs:5270-5325` and `ud-web/tests/pi_dispatch.rs:3327` cover the admission bar. I did not see one that restores the version first.
>
> REASONING FOR ASTRA: Two independent layers hold.
> - **Persisted evidence.** Terminal evidence no longer depends on the verb or on the in-memory `mismatch` flag. Every Restore entry point reads the same store answer, and both admissions read it inside their transaction.
> - **Lock-held comparison.** Every mutation of a restore carries a comparison vector, checked by the wrapper under dpkg's frontend lock before it acts: the stop, `restore apt`, the path restore and the start (`run.rs:4180-4303`; `ud-root/src/service.rs:355-357`; `ud-root/src/step.rs:1775`, `:1788`; `ud-root/src/verify.rs:654`). A restore can therefore only run from a state equal to the signed expectation.
>
> If the first layer ever missed an excursion that had already reverted, the restore would run from exactly the expected package state, on the owner's own Restore click. That is DESIGN 15.2.8's disclosed "identical compared state" class. I judge it neither a restore over the wrong state nor an unauthorised action.
>
> RESIDUAL RISK:
> - **`effect_set_changed` is not terminal.** A change landing between the wrapper's unlocked vector check and its planning (`step.rs:1788-1812`) gives this code, so Restore is offered again. The window is a few milliseconds.
> - **A lost result leaves no evidence.** If the desk never records a terminal refusal's result (the command ends uncertain), nothing bars a later Restore. Outstanding requests must be reconciled first (`recovery.rs:119`).
> - **A guarded `apt_locked` is not terminal.** This follows Astra's own ruling to keep lock contention distinct.
>
> All three lead to a fresh lock-held comparison on the next attempt: it refuses visibly if the state differs and proceeds only if it is identical.
>
> - **Finding 2, wrapper side.** I only confirmed that `complete` is written false before the job is submitted (`service.rs:834`) and that the settle loop watches the canonical Id and names (`service.rs:526-533`). The rest is P329-7's to close.
>
> CAN IT WAIT PAST THE NEXT GATE: yes. The VM acceptance test should include the missing case: a guarded step refused `host_changed`, the version returned to its prior value, and Restore then refused from both the hold and the row.

## Part 2 — Gemini 4 Carbon

> VERDICT: not critical
> BAR CLAUSE: none
> FAILURE SCENARIO: HEAD closes all six direct P330 paths for P325-2: verb-independent terminal mismatch persistence (`update-desk/crates/ud-store/src/recovery.rs:139-143,425-494,553-555`; `update-desk/crates/ud-exec/src/run.rs:4710-4712`), canonical/alias job watching plus pre-restore quiescence (`update-desk/crates/ud-root/src/service.rs:470-549,752,786`; `update-desk/crates/ud-exec/src/run.rs:4157-4159,5021-5103,5174-5179`), monotonic 4-attempt service deadlines (`update-desk/crates/ud-root/src/service.rs:397-451`; `update-desk/crates/ud-root/src/budget.rs:43-76`), pre-planning branch on signed empty `restore apt` (`update-desk/crates/ud-root/src/step.rs:1772-1785`), fail-closed `Acceptance::Unavailable` (`update-desk/crates/ud-root/src/state.rs:347-358`; `update-desk/crates/ud-root/src/step.rs:649-665,995-1016`), chunk-immediate baseline drift detection (`update-desk/crates/ud-exec/src/run.rs:2687-2726,4881-4916`), and empty-trigger checks on absent packages (`update-desk/crates/ud-root-proto/src/message.rs:169-176`). Three narrower residual paths remain: (1) if a guarded `service`, `restore path`, or `discard-replaced` command refuses with `host_changed` on the host while the desk marks it `uncertain` (e.g., an SSH drop past `recover_by`), `close_requests` records only terminal `State` and discards `Reply.outcome` (`update-desk/crates/ud-exec/src/dispatch.rs:738,763-766`), and `expectation` skips non-package verbs (`update-desk/crates/ud-exec/src/run.rs:4757-4761`); (2) on a non-empty signed `restore apt`, an outside package change between unlocked `vector_holds_now` and `plan_restore` (`update-desk/crates/ud-root/src/step.rs:1616,1788-1814`) can run `daemon-reload` via `with_reload` and refuse with `EffectSetChanged` instead of `HostChanged`, omitting terminal mismatch evidence (`update-desk/crates/ud-store/src/recovery.rs:425-430`) and releasing the lock on row Restore (`update-desk/crates/ud-exec/src/run.rs:4667-4673,5194-5197`); (3) `quiescent` checks `Job` only on `req["args"][1]`, not unordered propagated jobs in the walked unit closure (`update-desk/crates/ud-exec/src/run.rs:5040-5087`). None crosses the critical bar: while any covered package differs from expectation, every mutating verb still validates the full vector under `dpkg`'s frontend lock before acting (`update-desk/crates/ud-root/src/verify.rs:653-654`; `update-desk/crates/ud-root/src/service.rs:355-365`; `update-desk/crates/ud-root/src/step.rs:1775-1780,1932-1945`), so no restore can overwrite an outside update.
> REACHABLE AT HEAD: partly, at `update-desk/crates/ud-exec/src/dispatch.rs:738`, `update-desk/crates/ud-exec/src/run.rs:4757-4761,5040-5087,5194-5197`, and `update-desk/crates/ud-root/src/step.rs:1788-1814` (Astra's six direct P330 paths are closed at the lines cited above).
> REASONING FOR ASTRA: Every mutating apt-workflow request (`apt-upgrade`, `apt-install`, `restore apt`, `restore path`, `discard-replaced`, and guarded `service`) is required by the signer (`update-desk/crates/ud-adapters/src/root.rs:1896-1951`) to carry the full covered vector and checks settled status plus trigger consistency under `dpkg`'s frontend lock before mutating (`update-desk/crates/ud-root/src/verify.rs:118-195,653-654`; `update-desk/crates/ud-root/src/step.rs:1033-1096,1772-1785,1923-1949`; `update-desk/crates/ud-root/src/service.rs:355-372`). On normal completion paths, `terminal_evidence_in` (`update-desk/crates/ud-store/src/recovery.rs:439-494`) permanently bars Restore across all root verbs, baseline differences, and unreadable ledger JSON, while `quiescent` (`update-desk/crates/ud-exec/src/run.rs:5062-5103`) blocks Restore until any incomplete `service` target unit reports `job == ""`. Residual paths (1) and (2) can only permit a subsequent owner-requested Restore if an outside tool both hit that fault/millisecond window and later reverted every covered package back to the exact expected settled state—equivalent to an inter-run round-trip that `update-desk/docs/DESIGN.md:18020-18026` explicitly accepts. In path (3), ordered systemd dependencies keep the target unit's own `Job` non-empty, and `restore-stop` re-runs `safe`, `recheck`, and `queued_jobs_safe` under the lock (`update-desk/crates/ud-root/src/service.rs:345-372`).
> RESIDUAL RISK: A millisecond package drift before `plan_restore` on a non-empty restore can trigger `systemctl daemon-reload` and refuse as `effect_set_changed` (releasing the lock on row Restore rather than quarantining); an `uncertain` non-package command closed via `close_requests` loses its wrapper refusal code; and an unordered propagated unit job after owner `Stop` is not polled by `quiescent` ahead of `restore-stop`'s own job check. All refusals and `uncertain` states remain recorded in `run_commands`/`run_steps` and visible in the UI.
> CAN IT WAIT PAST THE NEXT GATE: yes

## Part 3 — Astra's confirmation (P331)

- **(a) Not confirmed.** Astra agrees that the lock-held package comparison
  prevents a downgrade while a covered version still differs. It gives two
  concrete critical scenarios (P331 findings 1 and 2):
  - a restore over an active writer, from an unordered job that the
    accepted action pulled in, while every package version matches;
  - a manager reload before the signed-effect comparison in non-empty
    restore planning.
- **(b)** Both of those paths must close before A1–A21 is declared passed.
  The lost non-package refusal (P331 finding 3, the judges' second path)
  may stay open past the full VM test. That deferral is recorded
  explicitly in PLAN.
- **Outcome, under the owner's rule:**
  - P325-2 is treated as critical. Findings 1 and 2 get one more fix. If
    the next round still doesn't pass them, the owner decides, with all
    three views.
  - Finding 3 is deferred, with Astra's confirmation.
