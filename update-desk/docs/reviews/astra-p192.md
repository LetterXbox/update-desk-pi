# GPT-6 Astra review P192: Task 27 Part D2c, fixes for review P189

- **Review:** GPT-6 Astra, round P192 (2026-11-07), in its own worktree,
  of `git diff ff24e98..f8f5bdc`: the answer to P189, made by Opus 5.5
  through a helper session. The coordinator's rule is restored as
  written (a start is never redundant for a unit that any non-pruned
  stop in the closure reaches), the stock fixture has only systemd's
  default service dependencies, P187's phases and residual are removed,
  and a non-stock `Wants=basic.target` service is a recorded, tested
  usability limit. The reviewer walked the real stock graph read-only.
  Code read only; the reviewer did not compile or run the tests.
- **Verdict:** **accepted**, with no findings and non-blocking notes.
  P189-C1 and the stopped-unit/start class of P187-C1 were found closed;
  stock `dbus.service` and `ssh.service` pass all four actions. This
  closes Task 27 Part D2c. No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`f8f5bdc`.

---

## Part 1 — Review text (P192)

> **ACCEPTED**
>
> No P192 findings in `git diff ff24e98..f8f5bdc`. P189-C1 and P187-C1’s stopped-unit/start class are closed within decision 45’s scope.
>
> Non-blocking notes:
>
> - **Rule 1 covers both discovery orders and canonical aliases.** A previously discovered non-pruned Stop prevents redundancy immediately; a subsequently discovered Stop queues Lifecycle for pending redundant starts. Their structural Start edges were already traversed, so Lifecycle supplies the omitted type, hook and lifecycle checks. Hooks, triggers, upholders and their dependency chains retain this coverage. References: update-desk/crates/ud-root/src/service.rs:149; update-desk/crates/ud-root/src/service.rs:163; update-desk/crates/ud-root/src/service.rs:184; update-desk/crates/ud-root/src/service.rs:209.
>
> - **The fixpoint terminates within the bounds.** Each `(name, effect)` pair enters the queue once; each canonical identity enters `stopped` once; pending starts are drained once. An already queued or processed Lifecycle needs no duplicate execution. Reaching 4096 pairs or depth 64 refuses. Removing phases loses no independently required distinction: they controlled redundancy and duplicate suppression, and the new rule deliberately applies across all events. References: update-desk/crates/ud-root/src/service.rs:108; update-desk/crates/ud-root/src/service.rs:117; update-desk/docs/DESIGN.md:9161.
>
> - **Admission-time pruning does not hide an action-started unit’s later stop.** An initially inactive unit subsequently reached by Start cannot qualify as a redundant start: it receives the full check and Lifecycle. Even if its earlier pruned Stop is already in `seen`, structural stop propagation already ran, while Lifecycle independently supplies hooks, trigger rechecks and dependency release. Services also receive Restart; an upholder’s same-unit Start/Lifecycle adds no missing coverage. Alias spellings retain the canonical full-check reconciliation. The existing idle-stop-then-start regression covers the direct unsafe-action case. References: update-desk/crates/ud-root/src/service.rs:149; update-desk/crates/ud-root/src/service.rs:196; update-desk/crates/ud-root/src/service.rs:209; update-desk/crates/ud-root/src/service.rs:227; update-desk/crates/ud-root/src/service.rs:246; update-desk/crates/ud-root/tests/root_ns.rs:14731.
>
> - **Stock usability passes the requested read-only inspection.** An in-memory traversal matching the effect rules admitted start, stop, restart and status for both `dbus.service` and `ssh.service`. All 179 queried views were unchanged on re-read, and `list-jobs` was empty. This is graph-admission evidence, not execution of the wrapper or its status-report collection.
>
> - **The fixture correction and non-stock limit are justified.** The installed manuals specify `Requires`/`After=sysinit.target`, `After=basic.target`, `Conflicts`/`Before=shutdown.target`, and the slice requirement/order. None of the 171 installed service files inspected explicitly pulled in `basic.target`. The documented refusal with the extra Want is therefore an acceptable, tested usability limit under decision 45, rather than an ordinary-stock-service finding. The phrase “no stock service has” would be more precise as “no inspected stock service has”; this inspection does not establish every Debian package’s configuration. References: update-desk/crates/ud-root/tests/root_ns.rs:13931; update-desk/crates/ud-root/tests/root_ns.rs:14495; update-desk/docs/DESIGN.md:9287; update-desk/docs/DESIGN.md:9323.
>
> - **Tests and documentation agree with the change.** The new regression covers both discovery orders, aliases in both directions, concrete instances and passing controls without propagation. DESIGN and PLAN consistently restore the coordinator’s rule, remove phases and the superseded residual, and preserve device-stop refusal. I found no additional regression or newly introduced private operational material. Reported test results were not independently reproduced; P190 and P191 were excluded. References: update-desk/crates/ud-root/tests/root_ns.rs:12786; update-desk/docs/DESIGN.md:9001; update-desk/docs/DESIGN.md:9334; update-desk/docs/PLAN.md:5468.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5)

The review is accepted as written.

| Note | Response | Where |
|---|---|---|
| "no stock service has" should be "no inspected stock service has" | Changed. | `docs/DESIGN.md` |
| Rule 1, termination, admission-time pruning, stock usability, tests and documentation | No change. | — |

### Notes

- **Task 27 Part D2c is closed**, after rounds P180 to P192. It covers the wrapper's `service` verb with its reboot-effect closure under owner decision 45, its signer limits, and the checker's and scheduled checks' acquisition through the wrapper: `service status`, `compose-status`, `deb-inventory` and scheduled `apt-keep`. DESIGN 14.4 *As built (Part D2c)* lists the covered routes, the recorded residuals and the VM-stage checks.
- Along the way, three regressions in accepted parts were found and fixed under their own reviews:
  - quoted escaped unit names in the apt unit check and the checker (P188, P190);
  - the checker's systemd root units (P191);
  - a follow-up to P190's and P191's notes (`7172aab`), reviewed separately.
- PLAN Task 27 gains a P192 note. Part E, the per-host install bundle, comes next.
- This change touches documentation only, so the P189 verification stands: 1875 passed, 0 failed, 13 ignored; all 304 root-ns tests passed.
