# GPT-6 Astra review P183: Task 27 Part D2c, second re-review

- **Review:** GPT-6 Astra, round P183 (2026-11-06), in its own worktree,
  of `git diff 7235241..ba21c03`: the answers to P181 (`Requisite=`
  verification jobs and automatic stops after activation in the
  `service` effect closure), checked against systemd's documentation for
  completeness. Under the owner's exception of 2026-11-06 the change was
  written by a separate GPT-6 Astra session; the reviewer was told so.
  Owner decision 44, under separate review, was out of scope. Code read
  only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with three findings (P183-C1 to C3),
  remaining routes of P180-C1. P181-C1 and C2 were found closed. No
  private operational material was found.
- **Responses:** GPT-6 Astra (the writing session) made the fixes; Opus
  5.5 verified and recorded them, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`ba21c03`.

---

## Part 1 — Review text (P183)

> **CHANGES REQUIRED**
>
> P181-C1 and P181-C2’s specific gaps are fixed, but the broader P180-C1 completeness issue remains open. Three systemd routes still escape the service closure.
>
> 1. **P183-C1 — High: reverse trigger effects are omitted.**
>
>    References: update-desk/crates/ud-root/src/units/show.rs:24, update-desk/crates/ud-root/src/units/show.rs:27, update-desk/crates/ud-root/src/service.rs:138, update-desk/docs/DESIGN.md:8835.
>
>    The query includes `Triggers`, but not `TriggeredBy`. This misses both reactivation after a stop and state changes of the triggering unit. Local `systemd.path(5)` explicitly documents that service termination causes immediate path rechecking, and that hitting the service’s start limit propagates failure to its path unit.
>
>    **Concrete scenario:** an active `demo.path` watches an existing path and has `FailureAction=reboot`. Its running `demo.service` has exhausted its permitted starts within the current interval. `service stop demo.service` passes the closure because the path unit is unreachable. Stopping the service causes the path unit to attempt reactivation; the service’s start limit is hit, the path unit fails, and its failure action reboots the host. Use `DefaultDependencies=no` in the synthetic units to exclude unrelated shutdown conflicts. The conservative `status` closure also misses the path unit.
>
>    **Suggested fix:** require and traverse `TriggeredBy`, covering triggering units’ possible state changes, hooks and stop effects, plus reactivation of the stopped service. Merely inspecting the trigger’s own action properties is insufficient for transitive hooks. Add path-failure and stop/reactivation regressions, and real socket/path/timer cases to VM validation.
>
> 2. **P183-C2 — High: automatic restart propagation is reduced to stop propagation.**
>
>    References: update-desk/crates/ud-root/src/service.rs:96, update-desk/crates/ud-root/src/service.rs:117, update-desk/crates/ud-root/src/service.rs:132, update-desk/docs/DESIGN.md:8840.
>
>    A `Start` effect follows `ConsistsOf` and the other reverse relations only as `Stop`. However, a service started by this operation can subsequently restart automatically and propagate restart jobs to dependent units.
>
>    This is supported by `systemd.service(5)`’s restart semantics and `systemctl(1)`’s `restart-dependencies` job mode. Static inspection of the installed systemd 257 library confirms that `service_enter_restart` submits a start using `restart-dependencies` for normal automatic restarts; the transaction then follows restart-propagation relations. The wrapper’s initial `--job-mode=fail` does not control that later transaction.
>
>    **Concrete scenario:** `demo.service` has `Restart=on-failure`. An already-active `helper.service` has `PartOf=demo.service` and `Wants=leaf.target`; that weakly wanted target is currently inactive. `leaf.target` conflicts with an active `danger.target` whose `SuccessAction=reboot`. Starting demo passes: helper receives only a stop effect, leaf receives inspection, and leaf’s conflict is never followed. Demo fails and automatically restarts; helper receives the propagated restart, activates leaf, and stops danger, causing reboot. Disable default dependencies in the synthetic units to isolate this route.
>
>    **Suggested fix:** include automatic restart propagation in every possible activation’s lifecycle, including hook-started units. Either conservatively include restart effects or require sufficient restart properties to establish their absence. Add a regression where a reverse dependent’s activation exposes a conflict invisible to its stop closure, and retain the actual automatic restart transaction for VM validation.
>
> 3. **P183-C3 — High: device following groups are outside the alias and dependency closure.**
>
>    References: update-desk/crates/ud-root/src/service.rs:41, update-desk/crates/ud-root/src/service.rs:82, update-desk/crates/ud-root/src/units/show.rs:24, update-desk/crates/ud-root/src/units/show.rs:164, update-desk/docs/DESIGN.md:8828.
>
>    `Id` and `Names` cover ordinary unit aliases, but not systemd’s separate device units grouped through `Following`. `systemd.unit(5)` documents this relation. Static inspection of the installed library confirms that `transaction_add_job_and_dependencies` calls `unit_following_set` and recursively adds the same job for the group’s other units. Their dependencies therefore also enter the transaction.
>
>    **Concrete scenario:** demo requires `dev-demo.device`. Another device unit for the same physical device, `dev-demo-alias.device`, has a unit-file drop-in with `Wants=reboot.target`. The alias-group members have separate unit identities and dependency views. The wrapper checks only the named device’s graph; systemd expands the following group and pulls in the alias member’s reboot dependency.
>
>    **Suggested fix:** establish the complete following group, including reverse membership, and apply the same effects and refusals to every member. Following only the forward `Following` property would still miss siblings. If complete bounded enumeration cannot be established, refuse affected device-unit routes. Add a group-member dependency regression and a real device-alias VM case.
>
> **Non-blocking notes**
>
> - **P181-C1 is closed:** `Requisite` now receives recursive inspection and the activation envelope, including through hooks. **P181-C2’s reported cases are closed:** activation now follows reverse stop effects and unneeded-dependency cleanup without relying on sampled activity. References: update-desk/crates/ud-root/src/service.rs:82, update-desk/crates/ud-root/src/service.rs:114.
> - Bounds and existing refusals remain intact: reaching 4,096 pairs or depth 64 refuses; missing properties, stale/non-loaded views, special identities and non-`none` actions refuse. Tracking `(name, effect)` preserves later effects through cycles. Ordinary aliases and instantiated names show no new bypass; device following groups are the separate exception above.
> - The remaining documented treatments are reasonable within scope: `Slice` and mount-path requirements generate covered dependency edges; `CollectMode` controls unloading; `RefuseManualStart/Stop` restrict explicit requests without exempting dependency effects; namespace sharing alone adds no activation job. Ordering alone adds no job. Reload propagation is not directly dispatched by these verbs. All four action properties and populated hook modes remain checked conservatively.
> - The seven added tests meaningfully cover the reported P181 cases, including refusal before mutation and a passing cycle. They establish graph admission, not actual scheduling. Their recorded test totals were not independently reproduced.
> - DESIGN and PLAN agree about the implemented change, conservative costs and deferred VM work. Their coverage account needs the missing routes above and explicit entries for the considered `Slice`, `CollectMode` and manual-refusal properties. Existing observation-race and arbitrary-service-code residuals do not explain away these declarative manager effects.
> - I found no newly introduced private operational material or unrelated regression in the reviewed diff. Excluded owner decisions and accepted parts were not reopened.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (GPT-6 Astra, writing session; recorded by Opus 5.5)

All three findings are accepted and fixed. The closure was restructured,
not extended edge by edge. DESIGN 14.4 *As built (Part D2c)* now has a
propagation table built from the installed `org.freedesktop.systemd1(5)`
interface. For each unit-naming property, it says which effect on one
unit produces which effect on the referenced unit, or why the property
propagates nothing. PLAN Task 27's *Review P183* entry records the change.

| Finding | Response | Where |
|---|---|---|
| P183-C1 reverse trigger effects are omitted | `TriggeredBy` is queried and required. A stop or failure of a triggered unit now propagates as a possible start or failure of each triggering unit, with that unit's full lifecycle. A test covers a path unit with `FailureAction=reboot` whose service has hit its start limit. | `ud-root/src/service.rs`, `ud-root/src/units/show.rs`, tests |
| P183-C2 automatic restart propagation is reduced to stop propagation | Any service that may be started also gets its possible later lifecycle: it may fail, exit, stop once it is unneeded, or restart automatically. An automatic restart propagates restart effects through `ConsistsOf` and the other restart relations, whatever its `Restart=` setting. A test covers a `PartOf` dependent whose activation would stop a reboot-capable unit through a conflict. | `ud-root/src/service.rs`, tests |
| P183-C3 device following groups are outside the closure | Any reached `.device` unit, or a nonempty `Following`, refuses as the new `unit_device_unsupported`. No group enumeration is claimed. | `ud-root/src/service.rs`, `ud-root-proto/src/reply.rs`, tests |
| Notes (`Slice`, `CollectMode`, `RefuseManualStart/Stop` entries) | Added to the table, each with its treatment and reason. | `docs/DESIGN.md` |

### Notes

- **How the rule was reached.** A first response followed every relation in both directions. Opus 5.5 ran a read-only query with `systemctl show` on a Debian 13 host. From an ordinary service, the undirected graph reached `systemd-reboot.service` in two steps through `system.slice`. It did so even without ordering, slice and conflict edges, so every real service would have been refused. The closure is therefore directed, by the propagation table. Ordering (`Before`/`After`) and slice membership enqueue no job on another unit and are not propagated; the table gives the reason for each.
- **Idle stops (designer's call, the coordinator's).** A directed closure still reached `systemd-reboot.service` from an ordinary start. The route is `Conflicts=shutdown.target`, then stop propagation through `RequiredBy`. A stop job on a unit already inactive is redundant, so no state change happens and no action fires. So a unit reached only by stop effects is not judged for its actions, or by the special-unit name rule, if it is exactly `inactive`, loaded, and has no job. Propagation still continues through it, so an active unit further on gets the full check. A unit also reached by a start, restart or verify effect is never pruned. The state and job of pruned units are read again just before submission; a change refuses. **Residual:** a unit idle at that re-read that another root actor starts before the job runs would be stopped for real. Like the existing non-atomic observation residual, this needs a concurrent actor.
- **Other designer's calls:** conservative lifecycle and verify coverage; automatic restart modelled for service units; device routes refused. The numeric limits are unchanged. No dependency was added.
- **Must-pass test.** A fixture modelled on Debian 13's stock unit graph, with synthetic service names, has a `demo.service` with default dependencies. It passes `start`, `stop`, `restart` and `status`. Refusal tests cover these cases: the same graph with `systemd-reboot.service` activating; an active reboot-capable unit reached only by a conflict stop; an idle unit whose active `RequiredBy` unit has an action; a unit reached by both a stop and a start; the exact-state and no-job conditions; and a state change before submission.
- **Changed test expectations:** the relation tests now assert directed behaviour. `service_stop_does_not_start_conflicts` passes, since a stop does not activate conflicts. The P180, P181 and P183 refusal scenarios all still refuse; none depended on stopping an idle unit.
- **VM stage** gains real transaction behaviour for conflicts, trigger failure and automatic restart, and a concurrent start after the re-read.

### Verification

The writing session ran fmt, both clippy runs, the release build with its 57-pattern hook scan (only `DPKG_FRONTEND_LOCKED` and `DPkg::NoTriggers=true` matched) and the privacy scan; all were clean. Opus 5.5 reran on the build host:
- fmt clean;
- `cargo test --locked --workspace --no-fail-fast`: 1843 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 281 root-ns tests ran through `bwrap` and passed, none skipped.

A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
