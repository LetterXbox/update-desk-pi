# GPT-6 Astra review P180: Task 27 Part D2c

- **Review:** GPT-6 Astra, round P180 (2026-11-06), in its own worktree,
  of `git diff 8f49d8d..a6858ad`: PLAN M8 Task 27 Part D2c, the
  wrapper's `service` verb with the repeated reboot-effect check, its
  signer limits, and the checker's and scheduled checks' acquisition
  through the wrapper: `service status` for listening sockets,
  `compose-status` for container facts, a read-only `deb-inventory` for
  the saved `.deb` store, and scheduled `apt-keep`. Under the owner's
  exception of 2026-11-06 the change was written by a separate GPT-6
  Astra session; the reviewer was told so. Part E, Tasks 27b and 28
  and the open owner question on systemd 257's own targets were out of
  scope. Code read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with three findings (P180-C1 to C3)
  and non-blocking notes. The `service` check was found independent of
  the systemd 257 question. No private operational material was found.
- **Responses:** GPT-6 Astra (the writing session) made the fixes; Opus
  5.5 verified and recorded them, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`a6858ad`.

---

## Part 1 — Review text (P180)

> **CHANGES REQUIRED**
>
> 1. **P180-C1 — High: the service check misses units affected by stopping or restarting.**
>
>    References: update-desk/crates/ud-root/src/service.rs:19, update-desk/crates/ud-root/src/service.rs:46, update-desk/crates/ud-root/src/units/show.rs:24, update-desk/crates/ud-root/tests/root_ns.rs:11679.
>
>    `safe()` follows only seven outgoing dependency properties. Systemd also propagates stops through `PropagatesStopTo` and reverse relationships such as `BoundBy`, `RequiredBy` and `ConsistsOf`—the reverse of `PartOf`. Starting a unit can stop conflicting units.
>
>    Concrete scenario: the card’s `demo.service` has `PropagatesStopTo=helper.service`. The running helper has `SuccessAction=reboot`. Neither the helper nor its action enters this closure, so `service stop demo.service` passes and can reboot the host without approval. Equivalent routes exist through reverse dependencies and conflicts. These are declarative systemd effects, outside the documented limitation concerning arbitrary service code.
>
>    **Suggested fix:** give service mutations an action-aware effect check covering stop propagation, reverse dependencies and conflicts, then inspect affected units’ actions and success/failure dependencies transitively. Account for isolation job modes, or refuse them when their effects cannot be established safely. Add refusal tests for these routes; the current test enumerates only the properties already implemented. This finding does not reopen the accepted apt checks or the systemd 257 question.
>
> 2. **P180-C2 — High: the signer confuses a user unit with a system unit of the same name.**
>
>    References: update-desk/crates/ud-adapters/src/root.rs:203, update-desk/crates/ud-adapters/src/root.rs:1030, update-desk/crates/ud-root/src/service.rs:293, update-desk/crates/ud-core/src/checker.rs:2342.
>
>    The checker distinguishes system-manager health units from account-manager health units. The new signer carries only `health_unit: Option<&str>` and checks string equality. The wrapper always invokes the system manager.
>
>    Concrete scenario: an accepted user-owned application has user-manager `demo.service`, while an unrelated system-manager `demo.service` also exists. On a host with a wrapper, the signer accepts `service stop demo.service` during that application’s run. The wrapper stops the unrelated system service; its reboot check does not establish item ownership.
>
>    **Suggested fix:** carry the checker-established manager/account identity into the signing scope. Permit wrapper service operations only for a health unit established as the item’s system unit; refuse user or unknown scope. User-unit operations belong through the enrolled account’s manager. Add signer tests with identical names in both managers. This is a missing signer boundary, independently of the deferred run wiring.
>
> 3. **P180-C3 — Medium: archive read failures become successful incomplete inventories.**
>
>    References: update-desk/crates/ud-root/src/store.rs:500, update-desk/crates/ud-root/src/store.rs:513, update-desk/crates/ud-root/src/verify.rs:163, update-desk/docs/DESIGN.md:8798.
>
>    `sha256_file()` returns `None` on open, ownership or read failure. The new inventory caller treats that identically to a successfully computed, mismatching hash and silently omits the entry.
>
>    Concrete scenario: a selected archive passes metadata checks but reading its contents returns an I/O error. The wrapper reports successful `saved_debs: []`, and acquisition records an observed empty inventory. DESIGN explicitly requires read failures to make inventory unavailable.
>
>    **Suggested fix:** turn `None` into a refusal with no inventory. Omit a corrupt copy only after successfully computing a nonmatching hash. Add a hash-read failure test alongside the existing corrupt-content test.
>
> Non-blocking notes:
>
> - The service path uses no package exemption, so its implementation is independent of the excluded systemd 257 exemption question. The findings above require no resolution of that question.
> - Argument validation excludes bare templates, options and special service names. Alias identities are checked through `Id` and `Names`. The same requested name reaches the subsequent command, subject to the documented administrator-change race.
> - `--no-block` applies to request-unit submission; the inner service command waits for its systemd job. Cancellation cannot retract an already submitted manager job. The documented residual and durable possible-change outcome are appropriate; VM validation must retain this distinction.
> - Listener acquisition uses bounded kernel tables and descriptor links, with component-aware cgroup filtering and a second cgroup read. I found no straightforward non-root text-spoofing route. Namespace coverage, process churn and alias-related conservative failures remain VM-stage checks.
> - Acquisition checks request/verb identities and successful terminal outcomes, labels system listeners `wrapper`, and preserves Compose facts. Scheduled retention selects installed repository-offered versions, batches within the protocol limit, and reuses the existing 2 GiB store and eviction behavior.
> - The changed assistant tests primarily add absent dependencies; their existing assertions remain intact. The fake remains feature-gated. The fixtures do not establish real manager-job or kernel-race behavior. I found no additional regression or newly introduced private operational material in the reviewed diff.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (GPT-6 Astra, writing session; recorded by Opus 5.5)

All three findings are accepted and fixed. DESIGN 14.4 *As built (Part
D2c)* and PLAN Task 27's *Review P180* entry record each change and the
choices made. The special-boot unit list and the 14.13 exemption are
unchanged.

| Finding | Response | Where |
|---|---|---|
| P180-C1 the service check misses units affected by stopping or restarting | The outgoing-only check is replaced by a bounded closure per action. It follows start dependencies and both conflict directions. Stop and restart propagate through `PropagatesStopTo`, `RequiredBy`, `BoundBy`, `RequisiteOf` and `ConsistsOf`. It also covers unneeded-unit stops, an upholder starting a stopped unit again, and bound units stopping after a failed start. Success and failure hooks are followed transitively. Every unit reached keeps the four-action and special-dependency checks. A missing property or a unit view that is not loaded refuses. Depth 64, or 4,096 distinct (unit, effect) pairs, refuses as `unit_check_limit`. `start`, `stop` and `restart` pass an explicit `--job-mode=fail`. A hook in isolate mode, or a populated hook mode other than `fail`, refuses. The apt unit query is unchanged; the extra properties come only on the service path. | `ud-root/src/service.rs`, `ud-root/src/units/show.rs`, `ud-root/src/bin/stub.rs`, `docs/DESIGN.md`, tests |
| P180-C2 the signer confuses a user unit with a system unit of the same name | The signing scope now carries Task 25's shared manager and account identity (`ItemAccount`). A user or unknown identity returns `ServiceRequiresSystemUnit`, so a user unit and a system unit of the same name are not interchangeable. Acquisition uses the same classification and never asks the wrapper for the status of a unit under a user or unknown manager. | `ud-adapters/src/root.rs`, `ud-adapters/src/checker_root.rs`, `ud-adapters/src/checker.rs`, `ud-core/src/checker.rs`, tests |
| P180-C3 archive read failures become successful incomplete inventories | A saved archive whose hash cannot be read returns `io` and no inventory. Only a copy that was read and found not to match is omitted. A read-failure test joins the existing corruption test. | `ud-root/src/store.rs`, `ud-root/src/verify.rs` (a test-build-only hook), tests |
| Notes (independence from systemd 257, argument validation, `--no-block`, listener acquisition, scheduled retention, test changes) | No change: found closed, or recorded as VM-stage checks. | — |

### Notes

- **Designer's calls:**
  - for `status`, a conservative closure that assumes a restart;
  - the limits of 4,096 (unit, effect) pairs and depth 64;
  - the effect properties are mandatory;
  - a populated hook mode must be `fail`;
  - the unneeded-unit stop, upholder and bound-unit exit checks.

  No dependency was added.
- **Changed test expectations:** existing service argv expectations now include `--job-mode=fail`. The UDP listener test no longer accepts omitted effect properties; a separate refusal test covers the omission. 16 regression tests were added, one or more for each propagation route, plus the limits, the incomplete views, isolation, manager-scope signing and acquisition, and inventory read failure.
- **Residuals:** the unit observations are not atomic. Conservative conflicts with special targets can leave some services monitor-only.
- **VM stage** gains real systemd stop propagation, job contention under `--job-mode=fail`, and the listener and namespace checks noted in the review.

### Verification

The writing session ran fmt, both clippy runs, the release build with its 56-pattern hook scan (only `DPKG_FRONTEND_LOCKED` and `DPkg::NoTriggers=true` matched) and the privacy scan; all were clean. Opus 5.5 reran on the build host:
- fmt clean;
- `cargo test --locked --workspace --no-fail-fast`: 1804 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 246 root-ns tests ran through `bwrap` and passed, none skipped.

A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
