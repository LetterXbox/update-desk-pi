# GPT-6 Astra review P189: Task 27 Part D2c, fixes for review P187

- **Review:** GPT-6 Astra, round P189 (2026-11-07), in its own worktree,
  of `git diff ccd46b5..76d8431`: the answer to P187, made by Opus 5.5
  through a helper session. Effects carry a phase; a later start is
  redundant only if no stop in the action's transaction or its direct
  consequences reaches the unit; hook targets always get a start with
  their lifecycle; a stop inside one later event followed by a start
  inside another was recorded as a decision 45 residual. The reviewer
  walked the real stock graph read-only. Code read only; the reviewer
  did not compile or run the tests.
- **Verdict:** **changes required**, with one finding (P189-C1) and
  non-blocking notes. The original ordered-stop case was found fixed,
  the re-queueing terminates within its bounds, and stock `dbus.service`
  and `ssh.service` pass all four actions. No private operational
  material was found.
- **Responses:** Opus 5.5 made the fix, through a helper session, in the
  commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`76d8431`.

---

## Part 1 — Review text (P189)

> **CHANGES REQUIRED**
>
> 1. **P189-C1 — High: the recorded residual includes a deterministic stop-and-hook sequence, so P187-C1 is not closed as a class.**
>
>    References: update-desk/crates/ud-root/src/service.rs:165; update-desk/crates/ud-root/src/service.rs:174; update-desk/crates/ud-root/src/service.rs:238; update-desk/crates/ud-root/src/service.rs:252; update-desk/docs/DESIGN.md:9274; update-desk/docs/PLAN.md:5292.
>
>    **Concrete failure scenario:** use these synthetic, loaded, job-free units, with safe action properties and hook modes:
>
>    - Initially inactive `controller.service` has `StopWhenUnneeded=yes`, `PropagatesStopTo=listener.socket`, `Before=listener.socket`, and `OnSuccess=helper.service`. Nothing keeps the controller needed.
>    - Initially inactive `helper.service` has `Wants=listener.socket`.
>    - Initially active `listener.socket` has `Accept=yes`, empty `Triggers`, `StopWhenUnneeded=no`, and no upholder. Its uninstantiated connection-service template has a reboot-capable failure action.
>    - Use `DefaultDependencies=no` to exclude unrelated shutdown dependencies. The controller runs an ordinary long-lived process.
>
>    The owner starts the controller. Systemd then automatically stops it as unneeded. Stop propagation and reverse stop ordering stop the socket first; the controller’s successful stop invokes the helper, which starts the socket afresh.
>
>    By inspection, this passes the checker. The controller’s Start produces `Lifecycle/Later`; its propagated socket Stop therefore never enters `stopped`. The helper receives its explicit lifecycle, but its socket dependency remains a redundant `Start/Later`, using the original active view. Consequently, the socket receives neither the full type check nor a lifecycle.
>
>    This is one causally ordered sequence using documented `StopWhenUnneeded`, stop propagation, ordering and success-hook behavior. It requires no competing actor, independent trigger firing, configuration change or race. The recorded residual therefore includes an in-scope missed route under categories **(a)** and **(c)**. Independent later events can remain residuals; this sequence cannot be justified that way.
>
>    **Suggested fix:** preserve stop provenance within a later event and its hook consequences. A targeted alternative to expanding every effect by an event identifier is to correlate each nonpruned stop’s forward stop-propagation closure with the start-dependency closure of its success/failure hooks, by canonical identity. An intersection must receive the full check. Keep unrelated lifecycle and trigger events separate and retain the existing bounds. This avoids globally combining the stock emergency cascade with an independent subsequent activation. Add the scenario above, a control without stop propagation, and alias/instance variants; revise the “class closed” and residual claims.
>
> Non-blocking notes:
>
> - **The original ordered-stop case is fixed.** Stops recorded in `Now` or `After` invalidate later redundant starts regardless of discovery order. Structural Start edges were already traversed; adding Lifecycle restores the omitted type, hook and lifecycle checks. Hook targets themselves receive explicit Lifecycle. References: update-desk/crates/ud-root/src/service.rs:168; update-desk/crates/ud-root/src/service.rs:241.
>
> - **The re-queue mechanism terminates within its bounds.** `seen` admits each triple once, each canonical identity enters `stopped` once, and duplicate lifecycle requests are suppressed. Reaching the count or depth limit refuses. I found no separate fixpoint defect within the implemented phase policy. References: update-desk/crates/ud-root/src/service.rs:130; update-desk/crates/ud-root/src/service.rs:174.
>
> - **Canonical identity is appropriate.** Pending starts and stops match through `Shown.id`, covering different alias spellings of the same unit and concrete instances without conflating distinct instances. This does not enumerate future per-connection instances. References: update-desk/crates/ud-root/src/service.rs:170; update-desk/crates/ud-root/src/units/show.rs:249.
>
> - **Stock usability passes on this machine.** An in-memory, read-only traversal matching the parser requirements and effect rules admitted **start, stop, restart and status for both `dbus.service` and `ssh.service`**. All 179 observed views were unchanged on re-read; the queued-job list was empty. This establishes admission inspection, not wrapper execution or status-report collection.
>
> - **The stricter fixture does not match Debian’s default service dependencies.** The installed manual specifies `After=basic.target`, not `Wants=basic.target`; neither inspected stock service wants that target. The fixture adds that activation edge at update-desk/crates/ud-root/tests/root_ns.rs:13705. Keeping it as an explicitly stricter synthetic case is reasonable, but its refusal does not itself demonstrate refusal of ordinary stock Debian services.
>
> - **The device residual is overstated.** A reached device Stop already refuses, including in `Later`; the described stop/restart exemption applies to the socket scenario, not an explicitly reached device stop. References: update-desk/crates/ud-root/src/service.rs:78; update-desk/docs/DESIGN.md:9279.
>
> - **Tests, documentation and privacy:** the new tests cover the direct hook, varying stop-discovery order, hook-target device refusal and timer reactivation, but miss the causally ordered `Later` sequence above. DESIGN and PLAN otherwise describe the implementation and designer’s narrowing consistently. I found no additional regression or newly introduced private operational material in the scoped diff. P188’s quoted-names fix was excluded; reported test totals were not independently reproduced.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5, through a helper session)

The finding is accepted and fixed by restoring the coordinator's rule as
written, after correcting the stock fixture. DESIGN 14.4 *As built (Part
D2c)*'s *Later starts* block becomes *Hooks and stopped units*. The table
rows, the bounds text and *Decision 45 scope* are updated, and the P187
residual is removed. PLAN Task 27 has a *Review P189* entry.

| Finding | Response | Where |
|---|---|---|
| P189-C1 the recorded residual includes a deterministic stop-and-hook sequence | **Rule 1, as written:** a start reaching a unit is never redundant if any non-pruned stop reaches that unit anywhere in the closure, in any phase, by canonical identity. A redundant start found before the stop is queued again as a real one when the stop is found. A pruned stop of an exactly inactive, job-less unit does nothing, so it does not count. Hook targets keep their explicit lifecycle. The phases from P187 served only this decision, so they are removed, and the closure tracks (unit, effect) pairs again. | `ud-root/src/service.rs`, tests |
| Note: the stricter fixture does not match Debian's default dependencies | Corrected. The fixture's stock-like services now have exactly systemd's default dependencies: `Requires=sysinit.target`, `After=sysinit.target basic.target`, `Conflicts`/`Before` `shutdown.target`, and the slice. The `Wants=basic.target` edge is gone. With it gone, rule 1 passes the fixture. | tests, `docs/DESIGN.md` |
| Note: the device residual is overstated | Corrected: any device stop already refuses. | `docs/DESIGN.md` |
| Other notes (the original case fixed, termination, canonical identity, stock usability) | No change. | — |

### Notes

- **Why the earlier narrowing is undone.** P187's response narrowed rule 1 only because it refused a stricter fixture whose service wanted `basic.target`. That edge is not stock Debian, as this review confirmed. The narrowing left the deterministic sequence P189-C1 describes, so it is withdrawn rather than patched with event tracking.
- **Usability limit of non-stock units** (recorded in DESIGN). A service that adds `Wants=basic.target` reaches a stock listening `Accept=yes` socket through `sockets.target`. That socket is also stopped in the emergency cascade, so rule 1 refuses start, restart and status, and a socket-triggered service's stop too. This is fail-closed. A named test keeps the behaviour visible.
- **Real graph.** The read-only mirror, with the same change, passes stock `dbus.service` and `ssh.service` for all four actions: about 179 units and up to 435 effect checks per action. The mirror is evidence kept outside the repository.
- **Tests:** two root-ns tests were added, both failing against the previous source:
  - the reviewer's scenario, with the start found before and after the stop, both alias spellings, and instance units, each with a passing control without the stop propagation;
  - the named non-stock `Wants=basic.target` case.

  The stock test now asserts that no stock start reaches the per-connection socket. All refusal regressions since P180 still refuse.

### Verification

The helper ran fmt, both clippy runs, the release build with its hook scan (only `DPKG_FRONTEND_LOCKED` and `DPkg::NoTriggers=true` matched) and the privacy scan; all were clean. Opus 5.5 reran on the build host:
- fmt clean;
- `cargo test --locked --workspace --no-fail-fast`: 1875 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 304 root-ns tests ran through `bwrap` and passed, none skipped.

A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
