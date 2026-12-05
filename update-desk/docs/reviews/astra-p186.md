# GPT-6 Astra review P186: Task 27 Part D2c, under owner decision 45

- **Review:** GPT-6 Astra, round P186 (2026-11-06), in its own worktree,
  of `git diff bcc5f35..3da5419`: the answers to P185 under owner
  decision 45, which bounds the `service` check (DESIGN 13, item 45).
  `Accept=yes` sockets refuse, a pre-mutation guard covers queued jobs
  with timeout actions, the stock fixture gains Debian 13's start-up
  branch, redundant starts of running units get no new lifecycle,
  dependency release follows `StopWhenUnneeded`, and `replace` hooks are
  judged through their targets. The change was the last written by a
  separate GPT-6 Astra session; the reviewer was told so. The reviewer
  compared read-only against the installed systemd 257's stock units.
  Code read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with two findings (P186-C1 and C2)
  and non-blocking notes. P185-C1 and C2 were found closed. No private
  operational material was found.
- **Responses:** Opus 5.5 made the fixes, through a helper session, in
  the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`3da5419`.

---

## Part 1 — Review text (P186)

> **CHANGES REQUIRED**
>
> P185-C1 and P185-C2 are closed within decision 45’s bounded scope. P185-C3 is not: ordinary-service refusal remains, and redundant-start pruning misses a subsequent activation through `Upholds`.
>
> 1. **P186-C1 — High: `Upholds` can start a fresh lifecycle that redundant-start pruning never checks.**
>
>    References: update-desk/crates/ud-root/src/service.rs:102; update-desk/crates/ud-root/src/service.rs:110; update-desk/crates/ud-root/src/service.rs:130; update-desk/crates/ud-root/src/service.rs:160; update-desk/crates/ud-root/src/service.rs:172; update-desk/crates/ud-root/tests/root_ns.rs:12375; update-desk/docs/DESIGN.md:8920.
>
>    `Upholds` is grouped with one-time prerequisite starts. Unlike `Wants`, it continuously reactivates its targets while the upholder remains active, as documented by `systemd.unit(5)`.
>
>    **Failure scenario:** the owner starts an inactive `keeper.service` with `Upholds=helper.service`. Initially, `helper.service` is active and job-free, with `StopWhenUnneeded=no`, all four actions `none`, and `OnFailure=reboot.target`. Its Start is classified as redundant, so its failure hook is not traversed. Dependency release also contributes no Stop because `StopWhenUnneeded=no`. After admission, the helper exits successfully; the newly started keeper causes systemd to start it again. That fresh activation fails and invokes the unchecked reboot hook.
>
>    This requires neither changed configuration nor a race between inspection and submission. It is a configured reactivation route inside the stated scope. The existing upholder regression starts from stopping the upheld service; it does not cover starting its upholder.
>
>    **Suggested fix:** distinguish `Upholds` from one-time prerequisites and retain the target’s possible fresh lifecycle even when its initial Start is redundant, as the implementation already does for trigger activation. Add the initially-active-helper regression and update the propagation table and coverage claims.
>
> 2. **P186-C2 — High: the expanded fixture still omits ordinary Debian branches that cause refusal.**
>
>    References: update-desk/crates/ud-root/src/service.rs:44; update-desk/crates/ud-root/src/service.rs:89; update-desk/crates/ud-root/src/service.rs:129; update-desk/crates/ud-root/tests/root_ns.rs:13322; update-desk/crates/ud-root/tests/root_ns.rs:13394; update-desk/crates/ud-root/tests/root_ns.rs:13477; update-desk/docs/DESIGN.md:9076; update-desk/docs/PLAN.md:5214.
>
>    **Concrete refusal:** read-only inspection of installed systemd 257 confirms that stock `dbus.service` and `ssh.service` reach `sysinit.target`, then `local-fs.target`. The checker continues through required mounts to their device dependencies:
>
>    `dbus.service / ssh.service → Requires=sysinit.target → Wants=local-fs.target → Requires=<mount> → Requires=<device>`
>
>    Mount and device identifiers are omitted. This reaches the unconditional `unit_device_unsupported` refusal. Exactly-active prerequisites do not prevent it because redundant starts retain structural traversal. Consequently, start, restart and conservative status remain refused. For `dbus.service`, stop also reaches this branch through `TriggeredBy=dbus.socket` and that socket’s start dependencies.
>
>    There is also an entirely stock omission in the fixture’s own graph: its synthetic service explicitly wants `basic.target`, but the fixture removes that target’s stock `Wants=sockets.target`. Restoring that edge and the shipped socket wants reaches `systemd-creds.socket`, whose `Accept=yes` causes `unit_socket_accept_unsupported`. Stock evidence is /usr/lib/systemd/system/basic.target:14 and /usr/lib/systemd/system/systemd-creds.socket:20. These shipped relationships are not private installation-specific configuration.
>
>    **Suggested fix:** expand the sanitized fixture to include shipped wants directories, the basic/sockets branch, and a synthetic block-backed filesystem dependency. Resolve their effect reachability under decision 45 while preserving refusals for genuinely affected unsupported devices and per-connection sockets. The ordinary-service acceptance claim cannot be established by excluding these branches. Update DESIGN and PLAN accordingly.
>
> Non-blocking notes:
>
> - **P185-C1:** mandatory socket `Accept` evidence and unconditional refusal of reached `Accept=yes` sockets close the future-instance bypass.
> - **P185-C2:** the bounded manager-wide job enumeration closes the previously queued ordering-timeout scenario. Missing evidence fails closed; status appropriately skips the mutation guard. Jobs queued afterward remain explicitly documented residuals.
> - **Re-reads:** every cached closure view is revisited, including redundant starts and negative `StopWhenUnneeded` evidence. The state, job, relations, actions and configuration used by these pruning decisions are retained for comparison. This is appropriately documented as observation rather than reservation.
> - **Other new rules:** configuration-based dependency release is a reasonable narrowing. I found no separate blocking defect in accepting checked `replace`/`replace-irreversibly` hook targets within the accepted transaction-timing boundary. Fresh trigger and post-stop upholder activations explicitly retain Lifecycle.
> - **Documentation and tests:** decision 45’s REQUIREMENTS text and the P184 PLAN bookkeeping agree with the requested scope. Designer’s calls and deferred VM work are identified. The new tests cover the specific socket, queued-job, reread and replacement-hook cases, but miss the two findings above. The scope list therefore overstates coverage and ordinary-service usability. Recorded test totals were not independently reproduced.
> - I found no newly introduced private operational material or unrelated regression in the reviewed diff. The excluded decisions and accepted parts were not reopened.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5, through a helper session)

Both findings are accepted and fixed. A read-only check against a real
Debian 13 systemd 257 graph found three more routes that refused
ordinary stock services, and they are fixed too. DESIGN 14.4 *As built
(Part D2c)* records the rules, the propagation table changes, a *Stock
fixture and real graph* section, and the decision 45 residuals. PLAN
Task 27 has a *Review P186* entry.

| Finding | Response | Where |
|---|---|---|
| P186-C1 `Upholds` can start a fresh lifecycle that redundant-start pruning never checks | A unit listed in `Upholds=` now gets a start and a possible fresh lifecycle, as a trigger target does, even when its first start is redundant. So its hooks and actions are checked. `Upholds` has its own row in the propagation table. A test starts the upholder while the upheld unit is already running, with a reboot-type failure hook. | `ud-root/src/service.rs`, `docs/DESIGN.md`, tests |
| P186-C2 the fixture omits ordinary Debian branches that cause refusal | **Redundant-effect rule** (designer's call, the coordinator's). A unit reached only by redundant starts is exactly active, loaded and has no job, so systemd drops its job. Its start edges still propagate, so a unit further on that would really start gets the full check. But the device refusal and the `Accept=yes` socket refusal do not apply to that redundant effect: the action gives such a unit no job. They still apply to any non-redundant effect. Such a unit's view is re-read before submission, and a change refuses. The fixture now models the shipped wants of `basic.target` and `sockets.target`, `dbus.socket` with a socket-activated `dbus.service`, both stock `Accept=yes` sockets, the condition-skipped root fsck unit, `graphical.target` with an absent display manager, the emergency and rescue units, and a synthetic block-backed mount with its device. The test asserts that the closure reaches these branches. | `ud-root/src/service.rs`, tests |

### Further routes found against the real graph (designer's calls, the helper's; accepted by the coordinator)

- **Quoted unit names.** systemd 257's `systemctl show` puts double quotes around escaped names in list properties, for example an fsck instance for a filesystem named by UUID. The service queries refused these as `unit_query_failed`, so before this change every service on such a host was refused. The service queries and the queued-job check now unquote strictly. The quotes must enclose the whole word, the only escape allowed inside is a doubled backslash, and anything else refuses.
- **Stopping an `Accept=yes` socket.** The coordinator's rule kept the socket refusal for a stop of an active unit. On the real graph, a possible start of the condition-skipped root fsck unit reaches its `OnFailure=emergency.target`. That target's conflicts stop the whole system, including a listening per-connection socket, so dbus and ssh were refused. A stop creates no per-connection instance, and stopping a socket does not stop the units it triggered. So the `Accept=yes` refusal now applies to every effect except a stop. A later restart by an upholder is a real start and still refuses. Devices keep the coordinator's rule.
- **Releasing a unit that is not found.** The same cascade stops `graphical.target`, which releases its absent display manager. A release stops only a unit configured `StopWhenUnneeded=yes`, so releasing a not-found unit whose view is current and complete has no effect. Its view is still re-read. Any other effect on a unit that is not loaded still refuses.

### Notes

- **Real-graph check.** A read-only mirror of the closure rules, which ran only `systemctl show`, walked stock `dbus.service` and `ssh.service` on a Debian 13 host. Before this change all four actions refused for both; after it, all four pass. The mirror is evidence kept outside the repository. It is not the wrapper itself; the VM stage runs the wrapper.
- **Breadth.** Through the emergency cascade, the closure visits about 180 units per action on a real host, in about a second. An active unit anywhere with an action other than `none` would therefore refuse every service. That is fail-closed, and a VM-stage check.
- **Found outside this part:** Part C's apt unit check reads `systemctl show` the same way. It will refuse on hosts whose fstab names a filesystem by UUID. That fix is a separate change with its own review.
- **Unverified:** whether `systemctl list-jobs` also quotes escaped names. If it does, the guard refuses, which fails closed. That is a VM-stage check, and so is whether a condition-skipped unit really gets a start job.
- **Tests:** five root-ns tests and one unit test were added. Three tests were extended: the stock graph covers both services, active and inactive; the socket test adds the active and inactive dimension; the device test now uses an unplugged device. Nine of the service tests fail against the previous source, as they should.

### Verification

The helper ran fmt, both clippy runs, the release build with its 59-pattern hook scan (only `DPKG_FRONTEND_LOCKED` and `DPkg::NoTriggers=true` matched) and the privacy scan; all were clean. Opus 5.5 reran on the build host:
- fmt clean;
- `cargo test --locked --workspace --no-fail-fast`: 1860 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 297 root-ns tests ran through `bwrap` and passed, none skipped.

A search of the changed files found no private host names, addresses, account names, thread ids or local paths. The fixture's mount, device and UUID names are synthetic.
