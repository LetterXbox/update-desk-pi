# GPT-6 Astra review P185: Task 27 Part D2c, third re-review

- **Review:** GPT-6 Astra, round P185 (2026-11-06), in its own worktree,
  of `git diff d4fe679..bcc5f35`: the answers to P183, a restructured
  `service` effect closure (a directed propagation table from systemd's
  interface, the later lifecycle of possibly started units, devices
  refused, and the coordinator's idle-stop pruning), with a fixture
  modelled on Debian 13's stock unit graph. The reviewer also compared
  read-only against the installed systemd 257 and its stock units. Under
  the owner's exception of 2026-11-06 the change was written by a
  separate GPT-6 Astra session; the reviewer was told so. Code read only;
  the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with three findings (P185-C1 to C3)
  and non-blocking notes. P183-C1 to C3 were found closed, and the
  idle-stop pruning was found sound for its narrow case. No private
  operational material was found.
- **Owner decision.** After this round the owner chose a bounded check
  (DESIGN 13, item 45): step 7's rule and the routes reviews found, with
  refusal of what cannot be judged; ordinary stock services must pass,
  and rarer transaction timing effects are recorded residuals tested at
  the VM stage.
- **Responses:** GPT-6 Astra (a new writing session) made the fixes
  under decision 45; Opus 5.5 verified and recorded them, in the commit
  that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`bcc5f35`.

---

## Part 1 — Review text (P185)

> **CHANGES REQUIRED**
>
> P183-C1–C3’s specific scenarios are covered, but the propagation model still misses an activation route and effects on existing jobs. The must-pass fixture also omits a stock branch that defeats ordinary-service usability.
>
> 1. **P185-C1 — High: `Accept=yes` socket activation escapes the `Triggers` inventory.**
>
>    References: update-desk/crates/ud-root/src/service.rs:107; update-desk/crates/ud-root/src/units/show.rs:63; update-desk/docs/DESIGN.md:8908; update-desk/docs/DESIGN.md:8922.
>
>    `systemd.socket(5)` specifies that `Accept=yes` creates a service instance for each connection. Those future instances need not appear in the socket’s current `Triggers`. Read-only queries on installed systemd 257 confirmed that stock `systemd-creds.socket` and `systemd-sysext.socket` report `Accept=yes` with empty `Triggers`. The checker neither queries `Accept` nor accounts for this activation mechanism.
>
>    **Failure scenario:** in an otherwise admissible graph, `demo.service` wants `listener.socket`, configured with `Accept=yes`. No connection instances exist during admission. `listener@.service` contains `SuccessAction=reboot`. The closure checks the socket and passes; a connection after activation creates an unchecked instance whose successful exit requests reboot. This needs neither a configuration change nor a concurrent privileged actor.
>
>    **Suggested fix:** require the socket’s `Accept` property and refuse affected `Accept=yes` routes unless complete, bounded checking of future instances—including instance-specific configuration and dependencies—is established. Merely inspecting currently loaded instances is insufficient. Add an empty-`Triggers` regression and a real per-connection activation VM case.
>
> 2. **P185-C2 — High: ordering can trigger an existing job’s timeout action without enqueueing another job.**
>
>    References: update-desk/crates/ud-root/src/service.rs:99; update-desk/crates/ud-root/src/units/show.rs:41; update-desk/crates/ud-root/tests/root_ns.rs:12924; update-desk/docs/DESIGN.md:8905; update-desk/docs/DESIGN.md:8919.
>
>    “Ordering does not enqueue a job” is correct, but does not establish that the named unit is unaffected. `Before`/`After` constrain already queued jobs too. `systemd.unit(5)` documents that `JobTimeoutSec` runs from queuing and can invoke `JobTimeoutAction` without changing the unit’s state. The checker never reads ordering-only neighbours’ jobs or actions.
>
>    **Failure scenario:** `danger.target`, with `DefaultDependencies=no`, has an existing start job waiting for `gate.target`. It also has `After=demo.service`, `JobTimeoutSec=30s` and `JobTimeoutAction=reboot`. The gate would finish before that timeout. The wrapper starts `demo.service`, whose initialization takes 60 seconds. The new job keeps the existing target job waiting past its deadline. The checker ignores `demo.service`’s `Before=danger.target`; `--job-mode=fail` sees no conflicting job reversal and does not prevent the reboot.
>
>    All relevant jobs and configuration can exist before admission. This is not merely a change after the final reread.
>
>    **Suggested fix:** account for pending jobs whose ordering can be delayed, including transitive ordering effects, and check their timeout consequences—or conservatively refuse such contention. Preserve directionality rather than traversing every ordering relation as a start. Add a pending ordering-only target regression and corresponding VM validation.
>
> 3. **P185-C3 — High: the stock fixture hides a deterministic refusal of ordinary default-dependent services.**
>
>    References: update-desk/crates/ud-root/tests/root_ns.rs:13119; update-desk/crates/ud-root/tests/root_ns.rs:13190; update-desk/crates/ud-root/src/service.rs:57; update-desk/crates/ud-root/src/service.rs:107; update-desk/crates/ud-root/src/service.rs:130; update-desk/docs/PLAN.md:5189.
>
>    The fixture gives `sysinit.target` no outgoing dependencies. Stock Debian instead supplies `Wants=local-fs.target swap.target`. Stock `local-fs.target` has `OnFailure=emergency.target` and `OnFailureJobMode=replace-irreversibly`, which `full()` rejects.
>
>    Installed-file evidence: /usr/lib/systemd/system/sysinit.target:14 and /usr/lib/systemd/system/local-fs.target:17. Read-only queries confirmed this route for stock `dbus.service`.
>
>    **Failure scenario:** an ordinary service with default dependencies reaches:
>
>    `service → Requires=sysinit.target → Wants=local-fs.target`
>
>    Start, restart and conservative status fully judge `local-fs.target` and refuse its hook mode. Stop also reaches it through the unconditional dependency-release traversal while these stock targets are active. Idle-stop pruning cannot help. This is a standard initialization branch, not an unusual host customization.
>
>    **Suggested fix:** expand the sanitized fixture to include actual stock initialization dependencies and hook modes, then revise the effect model sufficiently to meet the ordinary-service acceptance requirement. Distinguish real dependency-release stops from unconditional stops of prerequisites, and distinguish activation of an already-running prerequisite from a new lifecycle where appropriate. Keep the safety regressions while resolving this; do not merely weaken the fixture or special-case the stock hook.
>
> **Non-blocking notes**
>
> - **P183 closure:** reverse `TriggeredBy` traversal addresses C1’s path-failure scenario; service lifecycle restart effects address C2’s dependent restart scenario; refusing every reached device or nonempty `Following` addresses C3 without claiming incomplete group enumeration.
>
> - **Idle-stop pruning:** static inspection of installed systemd 257 supports removing redundant non-anchor stop jobs before job installation and timer setup. `unit_stop` also returns without transitioning an inactive unit. Thus the narrow, unchanged-state case does not itself invoke success/failure actions, start limiting or hooks, and the removed job has no timeout action. The code preserves structural propagation through pruned units, fully checks later start/restart/verify/lifecycle reaches, and reconciles aliases by canonical identity. The reread checks retained actions and relations as well as state/job. Actual scheduling remains appropriately deferred to VM validation.
>
> - **Residual wording:** the reread is an observation, not a reservation. Autonomous timer/socket/path activity can also change state; “another root actor” is too narrow. Moreover, P185-C2 exists before the reread, and P185-C1 follows already-installed configuration. Neither is explained away by that residual.
>
> - **Other table rows:** the requirement, requisite, reverse stop/restart, conflict, hook, upholder and stop-propagation directions are conservative. The non-propagation treatments of `PartOf`, `WantedBy`, reverse hook attribution, `StopPropagatedFrom`, namespace sharing, client `Refs` and Job-interface `Unit` are reasonable. Slice and mount-path requirements are represented by generated dependency edges; those properties do not justify an undirected closure.
>
> - **Reload explanation needs qualification:** DESIGN.md:8912’s blanket explanation is too strong for a *later lifecycle*. Static inspection of systemd 257 confirms that a running service’s `RELOADING=1` notification can call `manager_propagate_reload`, which creates propagated reload jobs. I have not established a separate bypass of this implementation’s broad closure through that route. Correct the coverage explanation and explicitly address spontaneous reload propagation before narrowing that closure.
>
> - **Tests and documentation:** the new pruning, reread and P183 regression fixtures are useful admission tests. The all-relations test largely encodes the table’s assumptions, so it cannot independently establish their completeness. DESIGN and PLAN otherwise agree with the implementation and clearly identify designer’s calls and deferred VM work. Recorded test totals were not independently reproduced. I found no newly introduced private operational material or unrelated regression in the reviewed diff, and did not reopen the excluded decisions or accepted parts.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (GPT-6 Astra, writing session; recorded by Opus 5.5)

All three findings are accepted and fixed under owner decision 45, which
bounds the check (DESIGN 13, item 45). DESIGN 14.4 *As built (Part D2c)*
now has a **Decision 45 scope** list: the routes covered, and the
recorded residuals with their VM-stage checks. The propagation table and
PLAN Task 27's *Review P185* entry are updated.

| Finding | Response | Where |
|---|---|---|
| P185-C1 `Accept=yes` socket activation escapes `Triggers` | `Accept` is now mandatory on socket units. Any route reaching an `Accept=yes` socket refuses, as the new `unit_socket_accept_unsupported`, even when `Triggers` is empty. No check of future per-connection instances is claimed. | `ud-root/src/units/show.rs`, `ud-root/src/service.rs`, `ud-root-proto/src/reply.rs`, tests |
| P185-C2 ordering can push an existing job past its timeout action | Immediately before a mutation, the wrapper lists the manager's queued jobs within a bound. If any queued job's unit has a `JobTimeoutAction` other than `none`, it refuses as the new `unit_queued_job_unsafe`. Missing or unreadable job evidence refuses. `status` mutates nothing and does not run this guard. This is a bounded guard, not a transaction model. A job queued after the guard is a recorded residual. | `ud-root/src/service.rs`, tests |
| P185-C3 the stock fixture hides a refusal of every ordinary service | The fixture now follows Debian 13's stock start-up branch: `sysinit.target` wants `local-fs.target` and `swap.target`; `local-fs.target` has `OnFailure=emergency.target`; and the emergency and rescue units are included. `demo.service` passes all four actions on it. Three changes made this possible. First, a start of a unit exactly `active`, loaded and with no job is redundant: its start edges still propagate, but it gets no new lifecycle, and its state and job are re-read before submission. Second, the stop of a unit that is no longer needed is followed only for units configured `StopWhenUnneeded=yes`. Third, a populated hook in `replace` or `replace-irreversibly` mode is accepted when its target passes the check like any other started unit; `isolate` and dependency-bypassing modes still refuse. | `ud-root/src/service.rs`, tests |
| Notes (reload propagation; residual wording) | Reload propagation from a running service's own reload is a recorded residual. The residual wording now includes autonomous timer, socket and path activity between the re-read and the job, not only another root actor. | `docs/DESIGN.md` |

### Notes

- **Designer's calls:**
  - redundant starts of running units, mirroring the idle-stop pruning;
  - dependency-release stops follow the configuration;
  - `replace` and `replace-irreversibly` hooks are judged through their targets;
  - every observed view is re-read before submission;
  - a reactivation by a trigger or an upholder keeps the full lifecycle check.

  No dependency was added.
- **Tests:** 11 regression tests were added, one or more for each finding: future socket instances, ordering-only pending timeouts, safe and unreadable job evidence and its bound, running prerequisites and their re-read, dependency release, hook targets, and reactivation. The activation fixtures were corrected. Every P180, P181, P183 and P185 refusal scenario still refuses.
- **VM stage** gains real transaction timing, reload propagation, a job queued after the guard, and the stock start-up branch on a real host.
- This was the last change GPT-6 Astra wrote. After it the owner returned code writing to Opus 5.5; Astra continues as reviewer.

### Verification

The writing session ran fmt, both clippy runs, the release build with its 59-pattern hook scan (only `DPKG_FRONTEND_LOCKED` and `DPkg::NoTriggers=true` matched) and the privacy scan; all were clean. Opus 5.5 reran on the build host:
- fmt clean;
- `cargo test --locked --workspace --no-fail-fast`: 1854 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 292 root-ns tests ran through `bwrap` and passed, none skipped.

A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
