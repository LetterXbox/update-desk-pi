# GPT-6 Astra review P187: Task 27 Part D2c, fixes for review P186

- **Review:** GPT-6 Astra, round P187 (2026-11-06), in its own worktree,
  of `git diff 3da5419..0d5743c`: the answers to P186, made by Opus 5.5
  through a helper session. An `Upholds` target keeps a fresh lifecycle;
  the coordinator's redundant-effect rule exempts units reached only by
  redundant starts from the device and `Accept=yes` refusals; and three
  routes found against a real graph are answered (quoted escaped names,
  no `Accept=yes` refusal for a stop, releasing a not-found unit). The
  reviewer walked the real stock graph read-only. Code read only; the
  reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with one finding (P187-C1) and
  non-blocking notes. P186-C1 was found closed. Stock `dbus.service` and
  `ssh.service` pass all four actions on the inspected real graph. No
  private operational material was found.
- **Responses:** Opus 5.5 made the fix, through a helper session, in the
  commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`0d5743c`.

---

## Part 1 — Review text (P187)

> **CHANGES REQUIRED**
>
> P186-C1 is closed. P186-C2’s stock-service usability problem is resolved on the inspected graph, but the combined socket exemptions leave one deterministic reactivation route unchecked.
>
> 1. **P187-C1 — High: an ordered stop followed by a success-hook start bypasses the `Accept=yes` refusal.**
>
>    References: update-desk/crates/ud-root/src/service.rs:60; update-desk/crates/ud-root/src/service.rs:127; update-desk/crates/ud-root/src/service.rs:172; update-desk/crates/ud-root/src/service.rs:176; update-desk/crates/ud-root/src/service.rs:183; update-desk/crates/ud-root/tests/root_ns.rs:13902.
>
>    **Concrete failure scenario:** use these synthetic units, initially loaded, active and job-free:
>
>    - `controller.service` has `PropagatesStopTo=listener.socket`, `Before=listener.socket`, `OnSuccess=listener.socket`, and `OnSuccessJobMode=fail`.
>    - `listener.socket` has `Accept=yes`, empty `Triggers`, no upholder, and `StopWhenUnneeded=no`.
>    - All inspected action properties are `none`; its uninstantiated `listener@.service` template has a reboot-capable failure action.
>
>    The owner stops `controller.service`. Stop propagation also stops the socket. Reverse shutdown ordering makes the socket finish stopping **before** the controller stops. The controller’s success hook then starts the socket afresh.
>
>    By inspection, the checker admits this: the socket’s Stop is exempt, while its hook Start is classified as redundant using the original active view. Consequently, neither effect invokes the socket refusal, and the hook Start receives no Lifecycle. The restarted socket can create unchecked per-connection instances.
>
>    This follows documented `PropagatesStopTo`, reverse stop ordering and `OnSuccess` semantics. It requires no concurrent actor, changed configuration, job replacement or race after re-read. It is therefore an in-scope missed route, not decision 45’s rare timing residual.
>
>    **Suggested fix:** distinguish delayed activation after a covered stop from a contemporaneous redundant prerequisite start. Carry that distinction through hook targets and their dependencies, using canonical identity, and apply the full lifecycle/type check to the later activation. Preserve ordinary redundant-start exemptions. Add this ordered stop/hook regression alongside the existing upholder-reactivation case, and update the coverage claims.
>
> Non-blocking notes:
>
> - **P186-C1:** `Upholds` now supplies explicit Lifecycle even when Start is redundant, closing the reported failure-hook bypass. The regression includes a useful `Wants` control. References: update-desk/crates/ud-root/src/service.rs:153; update-desk/crates/ud-root/tests/root_ns.rs:13985.
>
> - **Real stock graph:** a read-only traversal matching the parser and closure rules passes **start, stop, restart and status for both `dbus.service` and `ssh.service`**. Observed views were unchanged on re-read, and the queued-job list was empty. The traversal reaches `sysinit.target → local-fs.target → systemd-fsck-root.service → emergency.target`, including the stop of `sshd-unix-local.socket` and release of `graphical.target`’s absent display manager. `dbus.service` stop reaches the broader graph through `TriggeredBy=dbus.socket`; `ssh.service` stop passes its narrower release path. `cron.service` is not installed. These are admission-inspection results, not wrapper execution or validation of status-report collection.
>
> - **Individual exemptions:** a socket Stop alone creates no instance; configured stop propagation, actions and hooks remain checked. Devices still refuse every non-redundant effect, including Stop. Explicit Restart, Verify and Lifecycle cannot borrow the redundant-start exemption. P187-C1 concerns combining separately admitted effects.
>
> - **Not-found release:** the exemption requires complete, current evidence and `StopWhenUnneeded=no`. A release with `yes` becomes Stop and must pass the loaded-view check; independently reached Stop effects also retain that check. Negative evidence is re-read. I found no hidden-stop bypass. Reference: update-desk/crates/ud-root/src/service.rs:118.
>
> - **Quoting:** observed systemd 257 output and inspection of its installed quoting implementation support whole-word double quotes and doubled backslashes for the supported unit-name grammar. The parser preserves literal `\xNN` sequences rather than decoding them into different names. No name-confusion defect found. One documentation correction: DESIGN says both scalar forms are accepted, but `Id` remains raw; that matches observed output. References: update-desk/crates/ud-root/src/units/show.rs:120; update-desk/crates/ud-root/src/units/show.rs:180; update-desk/docs/DESIGN.md:8956. Nonempty escaped-name `list-jobs` formatting remains unverified here.
>
> - **Regressions, documentation and privacy:** apt queries explicitly retain `quoted=false`; Part C’s file parser and decision 44’s implementation are unchanged. I found no other regression to Parts A–D2b or newly introduced private operational material. DESIGN and PLAN record the designer’s calls and VM limitations consistently, apart from the coverage gap above and the scalar wording. The new tests cover the individual rules but miss ordered hook reactivation. Reported test totals were not independently reproduced.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5, through a helper session)

The finding is accepted and fixed, as a class rather than as one route.
DESIGN 14.4 *As built (Part D2c)* has a new *Later starts* block, updated
table rows for hooks, triggers, `UpheldBy` and `Requires`, the bound
text, and the *Decision 45 scope* list. PLAN Task 27 has a *Review P187*
entry.

| Finding | Response | Where |
|---|---|---|
| P187-C1 an ordered stop followed by a success-hook start bypasses the `Accept=yes` refusal | Every effect now carries a phase. `Now` is the action's own transaction. `After` covers what its transitions cause later: hooks, trigger rechecks and upholder reactivation. `Later` is a separate later event: a unit's own lifecycle, a trigger firing, or an upholder's restart. A start in the `After` or `Later` phase is redundant only if no stop in the `Now` or `After` phase reaches that unit, by canonical identity. When such a stop is found after the start was judged redundant, the start is queued again as a real one. A hook target (`OnSuccess`/`OnFailure`) always gets a start with its lifecycle, so the device and `Accept=yes` refusals apply whatever its state. Ordinary redundant prerequisite starts, idle-stop pruning and the re-reads are unchanged. | `ud-root/src/service.rs`, tests |
| Notes (P186-C1 closed; the real graph passes; the separate exemptions; not-found release; quoting; regressions) | No change, except that the quoting sentence in DESIGN now says `Id` is read raw, as observed, while `Following`, `Slice` and `Unit` accept either form. | `docs/DESIGN.md` |

### Notes

- **Designer's calls.** The coordinator set two rules.
  - **Rule 1:** a start is never redundant for a unit that the same closure also stops.
  - **Rule 2:** a hook start is never redundant.

  Rule 2 shipped as set. Rule 1 was narrowed by the helper, with the coordinator's agreement, to stops in the action's own transaction and its direct consequences. As written, rule 1 also passes stock `dbus.service` and `ssh.service` on a real Debian 13 graph. But it refuses the stricter test fixture, whose service wants `basic.target`, which real stock services do not. On that graph the emergency cascade stops a listening `Accept=yes` socket, and a separate later event, an automatic restart or a trigger reactivation, starts it again through `sockets.target`. Two independent later events have no known order. So the narrowed rule does not treat a stop inside one later event as making a start in another real.
- **Residual (decision 45):** suppose a unit the action starts later exits, and its own stop propagates to a running `Accept=yes` socket or device. A *dependency* of a hook target, not the hook target itself, then starts that unit again. That restart is not checked. DESIGN lists it with a VM-stage check. An alternative that pairs each later start with the stops from its own event was measured at about four times the effect count, and was not adopted.
- **Tests:** three root-ns tests were added, each with a passing control and each failing against the previous source:
  - the reviewer's ordered stop and hook case, with the socket as hook target and through a hook helper, at several chain lengths;
  - a hook start of a running device refuses, while a hook start of a running service passes;
  - a stop followed by a timer reactivation that requires the stopped socket refuses.

  The stock fixture is unchanged, and it still passes for both services, active and inactive. All refusal regressions since P180 still refuse.
- **Real graph:** the read-only mirror passes both services for all four actions with the shipped rule. That is about 179 units and 370 to 460 effect checks per action, within the 4,096 bound.

### Verification

The helper ran fmt, both clippy runs, the release build with its hook scan (only `DPKG_FRONTEND_LOCKED` and `DPkg::NoTriggers=true` matched) and the privacy scan; all were clean. Opus 5.5 reran on the build host:
- fmt clean;
- `cargo test --locked --workspace --no-fail-fast`: 1866 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 301 root-ns tests ran through `bwrap` and passed, none skipped.

A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
