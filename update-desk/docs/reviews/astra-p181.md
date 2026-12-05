# GPT-6 Astra review P181: Task 27 Part D2c, re-review

- **Review:** GPT-6 Astra, round P181 (2026-11-06), in its own worktree,
  of `git diff a6858ad..4df40a7`: the answers to P180 (the service
  effect closure, the system-unit scope of the signer and acquisition,
  and the inventory's hash-read failure). Under the owner's exception of
  2026-11-06 the change was written by a separate GPT-6 Astra session;
  the reviewer was told so. The systemd 257 special-boot targets, since
  answered by the owner (decision 44) and built separately, were out of
  scope. Code read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with two findings (P181-C1 and C2),
  both remaining gaps of P180-C1. P180-C2 and P180-C3 were found closed.
  No private operational material was found.
- **Responses:** GPT-6 Astra (the writing session) made the fixes; Opus
  5.5 verified and recorded them, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`4df40a7`.

---

## Part 1 — Review text (P181)

> **CHANGES REQUIRED**
>
> P180-C2 and P180-C3 are closed in the reviewed scope. P180-C1 remains open: two declarative systemd effects still escape the closure.
>
> 1. **P181-C1 — High: start effects omit `Requisite=` verification jobs.**
>
>    References: update-desk/crates/ud-root/src/service.rs:89, update-desk/crates/ud-root/src/service.rs:116, update-desk/crates/ud-root/src/units/show.rs:39.
>
>    `Requisite` is queried, but followed only under stop/restart’s unneeded-dependency handling. It is absent from both the ordinary inspection dependencies and the start-effect edges. Systemd enqueues a `verify-active` job for this relation; that job can carry a reboot-capable timeout action. Static inspection of the installed systemd 257 library confirms the verification-job creation and transaction job-timer setup.
>
>    **Concrete scenario:** `demo.service` has `Wants=slow.service` and `Requisite=ready.service`. The loaded, inactive `ready.service` has `After=slow.service`, `JobTimeoutSec=1s` and `JobTimeoutAction=reboot`. Starting `slow.service` takes longer than one second. With ordinary default dependencies disabled in these synthetic units, the wrapper’s start closure passes without reading `ready.service`. Systemd queues its verification job behind the slow start, and its timeout can reboot the host. `--job-mode=fail` does not prevent this.
>
>    **Suggested fix:** include `Requisite` verification effects whenever activation is possible, including activation through hooks and dependencies. Apply the action, special-unit, completeness and loaded-view checks to those units. Add direct-start and transitive-hook regression cases; retain the timeout scenario for VM validation.
>
> 2. **P181-C2 — High: activation can cause automatic stops that the closure never follows.**
>
>    References: update-desk/crates/ud-root/src/service.rs:68, update-desk/crates/ud-root/src/service.rs:86, update-desk/crates/ud-root/src/service.rs:98, update-desk/crates/ud-root/tests/root_ns.rs:12011, update-desk/docs/DESIGN.md:8781.
>
>    `StopWhenUnneeded` becomes a stop effect only when another stop/restart traverses an outgoing dependency. A `Start` effect never considers the started unit itself becoming unneeded, or its activation ending and releasing dependencies.
>
>    **Concrete scenario:** stopping `demo.service` invokes `OnSuccess=helper.service` with `OnSuccessJobMode=fail`. The helper has `StopWhenUnneeded=yes` and `PropagatesStopTo=danger.service`; nothing keeps the helper needed. The already-running danger unit has `SuccessAction=reboot`. Use `DefaultDependencies=no` to avoid unrelated shutdown conflicts. The closure visits the helper as `Inspect` and `Start`, never `Stop`, so it misses the danger unit. Systemd starts the helper, automatically stops it as unneeded, propagates that stop, and can reboot. The conservative `status` closure misses this same hook-started route.
>
>    **Suggested fix:** extend activation effects to cover automatic unneeded stops of the activated unit and dependency cleanup after activation fails or ends. Propagate resulting stops transitively. Add a hook-started helper regression and a start/exit dependency-cleanup case. Update DESIGN and PLAN’s coverage claims accordingly.
>
> Non-blocking notes:
>
> - **P180-C2:** the signer now requires matching health-unit text and a nonempty `ItemAccount::Root`; user, absent and empty identities refuse. The production service-request construction in acquisition uses the shared classifier and the same restriction. The same-name tests cover all four actions. Deferred run wiring must preserve that checked identity. References: update-desk/crates/ud-adapters/src/root.rs:1035, update-desk/crates/ud-adapters/src/checker_root.rs:98, update-desk/crates/ud-adapters/src/checker_root.rs:163.
> - **P180-C3:** hash-read failure now returns a refusal and clears inventory; only a successfully computed mismatch is omitted. The surrounding inventory reader propagates read errors. The new failure hook is feature-gated, and its test asserts no partial inventory. References: update-desk/crates/ud-root/src/store.rs:500, update-desk/crates/ud-root/src/store.rs:523, update-desk/crates/ud-root/src/verify.rs:167.
> - The implemented closure correctly distinguishes effects, refuses at 4,096 pairs or depth 64, and rejects incomplete, stale and non-loaded views. Its alias checks, both conflict directions, explicit stop/restart relations and hook-mode refusals address substantial portions of P180-C1.
> - The documented `--job-mode=fail` semantics agree with local `systemctl(1)`: conflicting pending start/stop reversals fail. It does not suppress dependency effects or provide transaction isolation. Populated hooks require `fail`; isolate and other disallowed modes refuse.
> - The apt property query remains unchanged, and apt does not consume the stricter service-completeness flag. I found no additional regression in the accepted Parts A–D2b or newly introduced private operational material.
> - The changed argv and UDP expectations match the new contract. The fakes establish traversal and dispatch decisions, not real manager transactions. DESIGN/PLAN otherwise agree with the implementation; the documented observation races and VM-stage checks remain appropriate. Add both scenarios above to that validation. I did not independently reproduce the recorded test totals.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (GPT-6 Astra, writing session; recorded by Opus 5.5)

Both findings are accepted and fixed. DESIGN 14.4 *As built (Part D2c)*
now lists the systemd relations considered and how each is covered, so
that a review can check the list for completeness. PLAN Task 27's
*Review P181* entry records the change.

| Finding | Response | Where |
|---|---|---|
| P181-C1 start effects omit `Requisite=` verification jobs | `Requisite` is followed during inspection and in every activation, including activation through hooks and dependencies. Each verification target gets the action, special-unit, completeness and loaded-view checks. Tests cover a direct start reaching a verification target with a reboot-type job timeout, a transitive hook, and a refused incomplete, not-loaded or special view. | `ud-root/src/service.rs`, tests |
| P181-C2 activation can cause automatic stops that the closure never follows | Every activation and verification target is now also treated as possibly stopped, whether or not it sets `StopWhenUnneeded` and whatever its current state. So stop propagation and dependency cleanup after the activation fails or ends are followed transitively. The conservative `status` closure gets the same treatment. Tests cover a hook-started helper stopped as unneeded, cleanup after a start's exit, and a possible stop without `StopWhenUnneeded`. A safe cycle of activation and verification still passes. | `ud-root/src/service.rs`, `docs/DESIGN.md`, `docs/PLAN.md`, tests |
| Notes (P180-C2 and C3 closed, the closure bounds, `--job-mode=fail`, the apt query, the fakes) | No change: found closed or appropriate. Both scenarios join the VM-stage list. | — |

### Notes

- **Designer's call:** activation and verification targets get the full possible-stop treatment, whatever their state or `StopWhenUnneeded`. This is the simpler conservative rule, not an edge-by-edge addition. Its cost: more services may be monitor-only, and the graph limits are reached sooner. No dependency was added.
- **Changed test expectations:** none; seven tests were added.
- **VM stage** gains real timeout ordering of verification jobs and the scheduling of automatic stops.

### Verification

The writing session ran fmt, both clippy runs, the release build with its 56-pattern hook scan (only `DPKG_FRONTEND_LOCKED` and `DPkg::NoTriggers=true` matched) and the privacy scan; all were clean. Opus 5.5 reran on the build host:
- fmt clean;
- `cargo test --locked --workspace --no-fail-fast`: 1820 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 260 root-ns tests ran through `bwrap` and passed, none skipped.

A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
