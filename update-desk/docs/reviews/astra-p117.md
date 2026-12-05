# GPT-6 Astra review P117: the P116 design answers

- **Review:** GPT-6 Astra, round P117 (2026-11-01), in its own worktree,
  of `git diff 506e2b3..b362d96`: the answer to P116 in DESIGN section 14
  and PLAN milestone M8.
- **Verdict:** **changes required**. P116-C3, C5 and the P114-C2 stale
  references are resolved, with P115-C3, C4, C5, C8 and P114-C7, C8, C14;
  the rest are partly resolved by three new findings (P117-C1 to C3). The
  owner decisions and the designer's additions of DESIGN 14.12 were not
  reopened. No private detail was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes, and links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`b362d96`.

---

## Part 1 — Review text (P117)

> **CHANGES REQUIRED**
>
> Reviewed `506e2b3..b362d96` at `b362d96`. Q1–Q6, the settled authority model and the seven designer’s additions remain closed. Three blocking enforcement defects remain.
>
> | Finding | Status | Assessment |
> |---|---|---|
> | P116-C1 | Partly resolved | Cancellation before launch is serialized, but a crash during launch can still produce a false *not run* result. P117-C1. |
> | P116-C2 | Partly resolved | Durable results, account-unit collection and per-account managers are addressed. Cancellation conflicts with the result writer’s lock. P117-C2. |
> | P116-C3 | Resolved | Named Compose services, protected Homebrew copies and a single simulated apt restore transaction address the identified recovery defects. |
> | P116-C4 | Partly resolved | Candidate inspection and helper-mediated activation suppression help, but `policy-rc.d` is not a systemd activation barrier. P117-C3. |
> | P116-C5 | Resolved | A namespace-owned synthetic root followed by `chroot` addresses ancestor ownership without weakening production checks. |
> | P114-C2 stale references | Resolved | Both the section 3.1 marker and Task 24b now exclude card-supplied executable paths. |
> | P115-C1 | Partly resolved | The remaining reboot-effect enforcement gap is P117-C3. |
> | P115-C2 | Partly resolved | The privileged interface is workable; launch recovery and cancellation need P117-C1/C2. |
> | P115-C3 | Resolved | Protected user backups, whole-entry replacement, absent destinations and journalled fallback address the identified defects. |
> | P115-C4 | Resolved | The specific coverage and per-kind recovery gaps are addressed; apt restore feasibility is now explicitly limited. |
> | P115-C5 | Resolved | Account exclusion, failed-command completion and cgroup limitations are specified. |
> | P115-C6 | Partly resolved | Reboot reconciliation remains sound; the false *not run* possibility remains under P117-C1. |
> | P115-C8 | Resolved | The revised namespace fixture and deferred real-systemd/apt fixtures can exercise their intended contracts. |
> | P114-C6 | Partly resolved | Signed scope remains sound; P117-C3 leaves the reboot boundary incomplete. |
> | P114-C7 | Resolved | The protected Homebrew backup exception is corrected. |
> | P114-C8 | Resolved | The identified retained-material and restore-procedure gaps are addressed. |
> | P114-C9 | Partly resolved | Admission and exclusion are specified, but P117-C1/C2 affect reliable dispatch termination. |
> | P114-C10 | Partly resolved | Approval transitions improve, but P117-C1 still permits an incorrect negative execution conclusion. |
> | P114-C14 | Resolved | The synthetic-root correction completes the previously missing fixture mechanism. |
>
> **P117-C1 — High — Launch precedes the durable state that prevents “not run.”**\
> `update-desk/docs/DESIGN.md:5519`
>
> `act` starts the transient unit and only afterwards writes and syncs *started*. If the launching wrapper dies between those operations, its `flock` is released while the request still says *claimed*. The systemd action can continue independently. A subsequent `cancel` follows the specified *claimed* branch and records *cancelled before start*, falsely certifying that nothing ran.
>
> The lock closes the concurrent-launch race only while its holder survives.
>
> **Suggested fix:** Persist a launch-intent state before submitting the unit. Once that state exists, cancellation must reconcile or stop the deterministic unit and conservatively report possible execution; it must not infer *not run* from an absent unit alone. Reserve *cancelled before start* for a transition that durably excludes submission. Add a test that kills the launching wrapper after systemd accepts the unit but before the next state write.
>
> **P117-C2 — High — Cancellation holds the lock needed to finish stopping the unit.**\
> `update-desk/docs/DESIGN.md:5530`, `update-desk/docs/DESIGN.md:5558`
>
> The specified cancellation sequence holds the request lock while stopping the unit. With ordinary blocking `systemctl stop` semantics, the stop waits for `ExecStopPost`; `record-result` in `ExecStopPost` waits for the same lock. This deadlocks until a timeout breaks the cycle, potentially killing the result writer and losing both the terminal record and activation-hold cleanup.
>
> Merely requesting an asynchronous stop would not establish the promised *stopped after start, with the result record*.
>
> **Suggested fix:** Record cancellation intent under the lock, release it before requesting or waiting for termination, then reconcile the durable result under the lock. Define how `record-result` preserves cancellation intent. The real-systemd cancellation test must verify that the result is retained without reaching the stop timeout.
>
> **P117-C3 — High — `policy-rc.d` does not establish the promised activation hold.**\
> `update-desk/docs/DESIGN.md:5607`
>
> Returning 101 suppresses operations routed through `invoke-rc.d` and `deb-systemd-invoke`. It does not inhibit systemd’s socket, timer, path or dependency activation, or automatic restarts of existing services.
>
> Consequently, an affected unit can activate after package installation or a maintainer-script `daemon-reload`, before the wrapper’s final check. For example, a newly supplied service can be activated by an existing socket and acquire a reboot action from an existing `/etc` drop-in. The archive inspection checks the packaged unit; the effective drop-in check happens only afterwards.
>
> This requires neither hostile package code nor a direct `systemctl start` in an install script, so the disclosed exception does not cover it.
>
> **Suggested fix:** Establish inhibition covering the affected units and their activation sources through validation and recovery, or refuse updates where that cannot be established. Inspect the effective candidate configuration, including applicable existing drop-ins, before exposing it to activation. Add a real-systemd test with an already-active activation source; testing only denied maintainer-script starts is insufficient.
>
> The remaining implementation details can stay with their task reviews:
>
> - `ExecStopPost` on transient units is a workable mechanism; the defect is its lock interaction. The author’s reported systemd experiment was not independently rerun here.
> - Local `.deb` arguments combined with `pkg-` removals and `--allow-downgrades` form a workable apt transaction. Restore-time solver refusal is now an honest limit.
> - Named Compose services with `--no-deps --pull never` address the reviewed recovery scope. Section 14.2 step 4 still mentions the removed `update.image` field; clarify that identity comes from the named services’ effective configuration.
> - Homebrew whole-entry replacement addresses the prior newer-keg selection problem. Keg-only, previously unlinked and multiple-retained-version cases belong in implementation validation.
>
> M8 has no declared dependency on a later task. Task 27’s real-system tests remain deferred validation in Task 32. Task 32’s separate `udpi-wt-*` packages, baseline restoration and fixture re-read improve repeatability; private environment bindings and raw reports remain outside Git.
>
> No private material was found in the diff or new `astra-p116.md` record. `git diff --check 506e2b3..b362d96` passed, and the worktree remained clean.
>
> **This review was read-only, with no network requests. No files were created or edited, no commits were made, and no runtime or deployment tests were run.**

---

## Part 2 — Responses (Opus 5.5)

All findings are accepted. The partly resolved rows are answered by
P117-C1 to C3.

| Finding | Response | Where |
|---|---|---|
| P117-C1 Crash during launch | `act` now writes and syncs *launching* under the lock before it submits anything, then *started*. Only the *claimed* branch of `cancel` writes *cancelled before start*, and *claimed* is always written before any submission. `cancel` on *launching* treats it like *started*: it stops the deterministic unit and reports *stopped after start* (with a result record) or *interrupted* (no record, no unit). A missing unit never means not run. `record-result` accepts *launching*. A root-ns test kills `act` after the stub `systemd-run` returns and checks that the request never reads not run. | DESIGN 14.4; PLAN Task 27 |
| P117-C2 Cancel deadlock | No step waits for the unit while holding the lock. `cancel` adds *cancel requested* under the lock, unlocks, runs `systemctl stop`, then takes the lock again to read the result. `record-result` takes the lock, writes the result, and sets *stopped after start* when *cancel requested* is set, else *ended*. A root-ns test has the stub `systemctl stop` call `record-result`. A vm test checks that cancelling a running unit keeps its result without reaching the stop timeout. | DESIGN 14.4; PLAN Task 27 |
| P117-C3 Activation hold | Accepted that no practical hold covers socket, timer, path, dependency and restart activation, so the `policy-rc.d` hold is removed rather than extended. The check now runs **before the files are installed**, on the effective configuration systemd will load: every unit a file in the downloaded packages defines or extends, the candidate unit unless a full override exists in `/etc` or `/run`, plus every existing or candidate drop-in on systemd's search path (unit, template, dash-prefix and type-wide, in systemd's order), masks kept. Dependencies through installed units use `systemctl show`. A package shipping a generator, or a unit the parser cannot read completely, refuses the change. `apt-plan` runs the check, and `apt-upgrade`, `apt-repair` and the apt restore repeat it immediately before installing; the live check after installation stays, and a failure there is a reported parser mismatch that goes to restore. Since activation can no longer reach a unit that failed the check, its timing no longer matters. The *monitor only* case for a host with its own `policy-rc.d` goes with the hold. | DESIGN 14.2 step 7, 14.4 *Units an apt change brings in*, 14.5 table, 14.12; PLAN Tasks 27, 32 |

**Non-blocking notes Astra listed**

| Item | Response | Where |
|---|---|---|
| 14.2 step 4 `update` image | Now says `container_registry` names the image the card's services use in their effective configuration (`docker compose config`). | DESIGN 14.2 step 4 |
| Homebrew keg-only, unlinked and multiple-version cases | Left for Task 28's implementation review, as suggested. | — |

### Notes

- **Tests added for C3:** existing drop-ins (unit, template and type-wide)
  adding a reboot action to a candidate unit; a full `/etc` override; a
  package shipping a generator; on the VM, `udpi-wt-socket`, an active
  socket unit whose 1.1 service would get `FailureAction=reboot` from a
  test-written `/etc` drop-in; and a differential test comparing the parser
  with `systemctl show` for every installed unit.
- **New honest limit:** the guarantee rests on the parser matching systemd's
  unit loading, which the differential test checks. A drop-in another
  process writes between the check and the installation is outside it.
- **Designer's additions stay at seven.** Row 3 loses the `policy-rc.d`
  example; row 6 now says the refusal uses the effective configuration
  before installation.

### Verification

Documentation only. Every replaced passage was matched exactly by script
before writing, and `git diff --check` passes. No reference to the removed
hold remains in DESIGN, PLAN or the README. A search of the changed files
found no private host names, addresses, account names, thread ids or local
paths.
