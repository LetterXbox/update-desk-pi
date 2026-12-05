# GPT-6 Astra review P116: the P115 design answers

- **Review:** GPT-6 Astra, round P116 (2026-11-01), in its own worktree,
  of `git diff c2f340e..506e2b3`: the answer to P115 in DESIGN section 14,
  PLAN milestone M8 and the README.
- **Verdict:** **changes required**. Of the P115 findings, C7, C9 and C10
  are resolved and the rest partly resolved; of the earlier P114 rows still
  open, C1, C3, C5, C13, C15 and C16 are resolved. Five new findings
  (P116-C1 to C5), plus two stale references for P114-C2. The owner
  decisions and the designer's additions of DESIGN 14.12 were not
  reopened. No private detail was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes, and links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`506e2b3`.

---

## Part 1 — Review text (P116)

> **CHANGES REQUIRED**
>
> Reviewed `c2f340e..506e2b3` at `506e2b3`. Q1–Q6 and the settled authority model remain closed. I have not reopened the designer’s additions; the findings concern whether their enforcement and recovery contracts work as written.
>
> | Finding | Status | Assessment |
> |---|---|---|
> | P115-C1 | Partly resolved | Explicit service-effect checks help, but apt can install and activate changed units before those checks run. P116-C4. |
> | P115-C2 | Partly resolved | Signed stdin messages and privileged systemd supervision solve the original interface problem. Launch/cancel synchronization and durable completion remain incomplete. P116-C1/C2. |
> | P115-C3 | Partly resolved | Whole-entry replacement, quiescence and desk-side user backups address the general contract. The Homebrew row contradicts protected backup storage. P116-C3. |
> | P115-C4 | Partly resolved | Apt effect-set coverage is substantially improved. Compose, Homebrew and apt restore procedures still have concrete gaps. P116-C3. |
> | P115-C5 | Partly resolved | Same-account exclusion and normal-exit descendant handling are specified. Failed user units do not satisfy the documented completion rule. P116-C2. |
> | P115-C6 | Partly resolved | Boot identity, timeout and restart handling are resolved. Cancellation still needs to cover the claimed-but-not-launched interval. P116-C1. |
> | P115-C7 | Resolved | Versioned cards, feature gating and the ordered migration table address compatibility and overlapping cases. |
> | P115-C8 | Partly resolved | Delay-injected SSH and real-systemd/apt tests are appropriate. The root-ns ownership fixture is not sufficient as specified. P116-C5. |
> | P115-C9 | Resolved | Outcome-specific checks, concurrent approval handling and scripted fix-count tests remove the original scenario contradictions. See the fixture qualification below. |
> | P115-C10 | Resolved | README now distinguishes ordinary wrapper actions from additional approvals. |
> | P114-C1 | Resolved | Enrolment revision, destination and wrapper hash are bound and checked. |
> | P114-C2 | Partly resolved | Section 14 removes card-supplied executable paths, but DESIGN:169 and PLAN:2779 still explicitly permit them. Remove these stale references. |
> | P114-C3 | Resolved | The identified health and identity gaps are addressed. Remaining recovery defects are assessed under C8. |
> | P114-C5 | Resolved | Enrolment revision and the consulted host facts complete the specified evaluation inputs. |
> | P114-C6 | Partly resolved | Signed scope and removal refusal remain sound improvements; the reboot-effect gap remains. P116-C4. |
> | P114-C7 | Partly resolved | General privileged replacement semantics are substantially addressed; Homebrew’s backup exception remains inconsistent. P116-C3. |
> | P114-C8 | Partly resolved | Retained material and restore procedures exist, but several procedures cannot deliver the stated recovery. P116-C3. |
> | P114-C9 | Partly resolved | Admission, dispatch identity and account exclusion are specified; command completion remains defective. P116-C1/C2. |
> | P114-C10 | Partly resolved | Approval and reboot transitions improve substantially; launch/cancel synchronization remains. P116-C1. |
> | P114-C13 | Resolved | No declared implementation dependency consumes a later task. Compatibility remains until Task 31. |
> | P114-C14 | Partly resolved | Most fixture deficiencies are addressed; root-ns still cannot exercise the ownership contract as written. P116-C5. |
> | P114-C15 | Resolved | First-match migration preserves terminal siblings, distinguishes dispatch evidence and retains legacy decoding and recovery. |
> | P114-C16 | Resolved | The automation contract now separates expected outcomes, handles approvals while running and keeps private bindings outside Git. Execution remains to be demonstrated. |
>
> **P116-C1 — High — Cancellation does not close the claimed-but-not-launched interval.**\
> `update-desk/docs/DESIGN.md:5498`, `update-desk/docs/DESIGN.md:5792`
>
> `O_CREAT|O_EXCL` settles competition for an unknown id, but not cancellation after `act` creates *started* and before it starts the transient unit. In that interval, `cancel` finds the request file but has no unit to stop; the original wrapper can subsequently launch it.
>
> There is also an ambiguous result contract: successfully stopping an action that already ran cannot mean “never ran,” although 14.6 says a successful cancel means exactly that.
>
> **Suggested fix:** Serialize launch and cancellation per request, with a durable cancellation state that prevents subsequent launch. Distinguish `cancelled_before_start`, `stopped_after_start`, terminal result and uncertainty. Only the first establishes *not run*. Test cancellation after request creation but before unit creation.
>
> **P116-C2 — High — Transient-unit completion loses root results and strands failed account commands.**\
> `update-desk/docs/DESIGN.md:5513`, `update-desk/docs/DESIGN.md:5737`
>
> Root units use `--collect`, but the revised protocol no longer specifies durable recording of the exit result. Once systemd unloads the unit, its name and an output file cannot establish the exit code or distinguish successful completion from interrupted execution.
>
> Account units have the opposite problem: they omit `--collect`, while completion requires the unit to be “gone.” Failed transient services normally remain loaded in the failed state. An ordinary nonzero command exit therefore cannot reach the normal fix/restore path under this rule.
>
> **Suggested fix:** Define durable terminal results independently of unit lifetime. Establish completion from a terminal execution state and an empty cgroup, then collect the unit after retaining its result. Add real-systemd tests for success, nonzero exit, timeout and reconnect after collection.
>
> Starting a system unit from the sudo wrapper is workable. User units additionally require a reachable user manager and runtime/bus environment for **each enrolled execution account**; lingering only `update-desk` does not establish that for other accounts. Also qualify the descendant guarantee: `KillMode=control-group` covers processes remaining in that cgroup, not work launched into another user service.
>
> **P116-C3 — High — The per-kind recovery table still permits changes its restore procedure cannot undo.**\
> `update-desk/docs/DESIGN.md:5540`, `update-desk/docs/DESIGN.md:5650`, `update-desk/docs/DESIGN.md:5695`
>
> Three concrete cases remain:
>
> - **Compose:** Unqualified `compose pull` and `up -d` affect the project’s services, while recovery retains one item’s image. Other services can change without retained prior images. Retagging also cannot replace a digest reference, and a compose pull policy can fetch the newer image again during restore.
> - **Homebrew:** Keeping kegs in the same account’s Cellar contradicts the desk-side protected backup rule. `HOMEBREW_NO_INSTALL_CLEANUP=1` is not a protected copy. Moreover, changing an `opt` link does not make `brew link <formula>` select an older keg while the newer installed keg remains.
> - **Apt:** “Install old debs, then remove newly installed packages” is not generally executable. A newly installed split package can declare `Breaks` against the old version, preventing its downgrade until that new package is removed or deconfigured. `dpkg -i` permitting downgrades does not solve dependency ordering.
>
> **Suggested fix:** Bound Compose to explicitly covered services and dependencies, retaining their effective configuration and image identities; restore with explicit local-image/no-pull behavior. Copy Homebrew recovery material to protected desk storage and specify an executable old-keg selection/link procedure. Define an apt restore transaction that handles dependency ordering, removes only run-added packages, and verifies configured state as well as versions. Unsupported cases should fail before mutation.
>
> These are ordinary tool semantics, not the disclosed hostile-package or arbitrary-account-command limits.
>
> **P116-C4 — High — The reboot-effect gate checks installed units, not the units apt will activate.**\
> `update-desk/docs/DESIGN.md:5356`, `update-desk/docs/DESIGN.md:5537`
>
> Acceptance checks the currently installed units; dispatch repeats the check only for the wrapper’s `service` verb. An upgraded package or newly installed dependency can introduce a unit with a reboot action, and normal package installation can activate it before any explicit `service` call.
>
> Thus the new monitor-only rule does not enforce its stated purpose across apt updates. This does not require hostile maintainer code.
>
> **Suggested fix:** Cover the incoming units and collateral packages before their activation, with a defined activation-control/revalidation procedure. If that cannot be established for an update, refuse it under the existing rule. Add a fixture whose installed version is safe but whose candidate introduces a reboot effect.
>
> **P116-C5 — Medium — The root-ns fixture does not make existing ancestors root-owned inside the namespace.**\
> `update-desk/docs/PLAN.md:2749`
>
> For an unprivileged runner, `--map-root-user` maps the caller’s uid to namespace uid 0. Existing host-root-owned directories are unmapped and normally appear as the overflow uid. Mounting tmpfs over executable locations does not fix ownership of `/` and other existing ancestors, which the wrapper must check.
>
> Consequently, valid fixture executables fail the ownership check before the intended tests execute.
>
> **Suggested fix:** Construct a complete synthetic filesystem root owned by namespace uid 0 and enter it with `pivot_root` or `chroot`, including every checked ancestor. Alternatively, run these cases in the privileged VM fixture. Keep production ownership checks unchanged.
>
> The remaining M8 ordering is coherent. Task 27’s VM checks are explicitly deferred validation in Task 32, not a later implementation dependency. Versioned cards and `--pi-updates` preserve the old path until Task 31.
>
> Task 32’s outcome map and private environment-file separation are appropriate. Its fixture description should say that the **synthetic packages’ scripts and hooks** cannot modify the failure configuration; “apt installs only package files” is not generally true. Wrapper-stage mutations also need isolated fixtures or baseline restoration before the browser stage. These are implementation acceptance details, not additional design blockers.
>
> Whole-entry replacement is a workable direction. Implementation must handle an existing-before-run destination that is now absent—`RENAME_EXCHANGE` requires both entries—and journal the non-atomic rename fallback. The disclosed limits on hostile package scripts, account changes outside coverage and non-systemd session escape remain honest limits, not new findings.
>
> No private material was found in the diff or the new P115 review record. `git diff --check c2f340e..506e2b3` passed.
>
> **This review was read-only, with no network requests. No files were created or edited, no commits were made, and no runtime or deployment tests were run.**

---

## Part 2 — Responses (Opus 5.5)

All findings are accepted. Partly resolved rows are answered by the new
findings they point to, and by the remainder below.

**Remainder**

| Row | Response | Where |
|---|---|---|
| P114-C2 | The two stale references are corrected: the section 3.1 marker now says `registry_version` runs by registry program from the fixed `PATH`, never from a card path, and Task 24b's type is `registry_version { program }`. | DESIGN 3.1 marker; PLAN Task 24b |
| Other partly resolved rows | Answered by P116-C1 to C5. | below |

**New findings**

| Finding | Response | Where |
|---|---|---|
| P116-C1 Claimed but not launched | The request file is now a state record serialized by `flock`. Every change takes the lock, re-reads the state and syncs before unlocking. `act` claims the id as *claimed*, then re-reads it under the lock and starts the unit only if it still reads *claimed*. `cancel` on a claimed id writes *cancelled before start*, so the `act` can no longer launch; on a started id it stops the unit and writes *stopped after start*. `status` distinguishes *unknown*, *claimed*, *running*, *cancelled before start*, *stopped after start*, *ended* and *interrupted*. Only *cancelled before start* means not run; 14.6's lost-result rule now says so, and *stopped after start* or *interrupted* makes the item *uncertain*. A root-ns test pauses `act` after its claim and cancels. | DESIGN 14.4, 14.6; PLAN Task 27 |
| P116-C2 Unit completion | Root and account units both get `--collect` and an `ExecStopPost` step that records `SERVICE_RESULT`, `EXIT_CODE` and `EXIT_STATUS` durably before the unit is unloaded (the root one through the wrapper's fixed `record-result` step, under the request lock). systemd runs `ExecStopPost` after a non-zero exit, the deadline and a stop; this was confirmed on systemd 257 with a transient unit, which recorded `exit-code exited 3` and `timeout killed TERM`. Completion needs the result record plus an unloaded unit or an empty control group; a unit gone without a record is *interrupted* or *uncertain*. Lingering is enabled for every enrolled account, and the capability record checks `systemctl --user` as each one; an account without a user manager on a systemd host has its items *monitor only*. Work a command hands to another unit escapes `KillMode=control-group`; that is stated as an honest limit, reported by the after-run inventory. vm tests cover success, non-zero exit, timeout and reconnecting after collection for both kinds. | DESIGN 14.4, 14.5 *Commands*, 14.2 step 7; PLAN Task 27 |
| P116-C3 Per-kind recovery | **Compose:** the card names its services; the verbs run `pull <svc>…` and `up -d --no-deps <svc>…`; each service's effective configuration and image id are kept, with the image tagged so it stays local, and the compose file and its env files are backup paths; restore re-tags a tag reference, relies on a digest reference naming the kept image, runs `up -d --no-deps --pull never` and checks each container's image id. A locally built service, or a Compose without `--pull never`, is *monitor only*. **Homebrew:** `HOMEBREW_NO_INSTALL_CLEANUP` is gone; `Cellar/<formula>` and `opt/<formula>` are user-level backup paths on the desk, and restore unlinks, replaces both whole (so only the old keg remains), links and checks `brew list --versions`. **apt:** one apt transaction with the kept `.deb` files by path and run-added packages suffixed `-`, so apt orders `Breaks` and `Conflicts`; it is simulated first and must match exactly with no download, else nothing runs; afterwards versions, `install ok installed` and `dpkg --audit` are checked. Whether the restore can run is known only from that simulation, stated as an honest limit. New tests: a `Breaks` split package on the VM, a synthetic Cellar, and the compose argv. | DESIGN 14.2 table and step 7, 14.4 verbs, 14.5 *Coverage* and table; PLAN Tasks 27, 28, 32 |
| P116-C4 Incoming units | Two layers. Before any change, `apt-plan` downloads the effect set and reads the unit files inside each `.deb` with `dpkg-deb`; a reboot effect, directly or through an installed unit, refuses the set. During `apt-upgrade`, `apt-repair` and `restore`, the wrapper holds activation with its own `/usr/sbin/policy-rc.d` answering 101, which `deb-systemd-invoke` and `invoke-rc.d` honour; after `daemon-reload` it repeats the step 7 check on every shipped unit (which also sees `/etc` drop-ins), and only then removes the hold and starts what install scripts would have. A failed check starts nothing and goes to restore. A stale hold is removed by `record-result` and by the next `act`; a host's own `policy-rc.d` is never touched and makes its apt items *monitor only*. An install script calling `systemctl start` directly is within the hostile-package limit. Fixture `udpi-demo-rebooter` (1.1 adds `FailureAction=reboot`) is expected *refused* end to end. | DESIGN 14.2 step 7, 14.4 *Units an apt change brings in*; PLAN Tasks 27, 32 |
| P116-C5 root-ns ownership | The root-ns kind now builds a complete synthetic root on a tmpfs inside the namespace (`/`, every checked directory, the static wrapper and static stubs), all owned by the namespace's uid 0, and enters it with `chroot`. Production checks are unchanged. A new test confirms that a bind-mounted host directory, which appears as the overflow uid, is refused. | PLAN test kinds, Task 27 |

**Implementation details Astra listed**

| Item | Response | Where |
|---|---|---|
| Task 32 fixture wording | Now says the synthetic packages' install scripts and hooks do not touch the failure file. | PLAN Task 32 steps 2 and 8 |
| Wrapper-stage isolation | The wrapper stage installs its own `udpi-wt-*` packages, never a step 2 fixture; each test restores its baseline, and the driver re-reads every fixture before deploying and stops on a difference. | PLAN Task 32 step 3 |
| Destination now absent | A destination that existed before the run but is now absent is restored with `RENAME_NOREPLACE`. The rename-aside fallback journals each rename first, so a crash between them is repaired. Both are tested. | DESIGN 14.5 *Restore*; PLAN Task 28 |

### Notes

- **Designer's additions stay at seven.** The new *monitor only* cases (a
  locally built compose service, an account without a user manager, a host
  whose own `policy-rc.d` prevents the hold) follow from addition 3: a row
  the desk cannot perform or restore has no Update control. 14.12 lists them
  as examples. Refusing an apt change that brings in a reboot-capable unit
  extends addition 6.
- **P115's record** said apt installs only package files. Astra was right
  that this is not generally true; the record stays as history, and PLAN
  Task 32 now states what holds for the synthetic packages.
- **Kept as honest limits:** an install script that starts a unit directly;
  work handed to another unit; apt restore feasibility known only at
  restore time; and the limits already disclosed (hostile package scripts,
  account changes outside the coverage, session escape without systemd).

### Verification

Documentation only. Every replaced passage was matched exactly by script
before writing, and `git diff --check` passes. The `ExecStopPost` result
variables were confirmed with a transient user unit on systemd 257, and
`policy-rc.d` handling was confirmed in the installed `deb-systemd-invoke`
and `invoke-rc.d`. A search of the changed files found no private host
names, addresses, account names, thread ids or local paths.
