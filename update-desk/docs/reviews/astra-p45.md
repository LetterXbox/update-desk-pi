# GPT-6 Astra review P45: acceptance of Task 15

- **Review:** GPT-6 Astra, round P45 (2026-10-28), of the P44 fixes to
  Task 15, range `369e997..2130e7c`, in its own worktree.
- **Verdict:** accepted, with no findings. P44-C1 and C2 resolved. Task 15
  is acceptable.
- **Recorded by:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged.

---

## Part 1 — Review text (P45)

> P45: accepted — Critical: 0 / Important: 0 / Minor: 0.
>
> Reviewed `369e997..2130e7c`. Task 15 is acceptable.
>
> | P44 finding | Disposition and evidence |
> |---|---|
> | **C1 — Important, pre-existing** | **Resolved.** `update-desk/crates/ud-assistant/src/session.rs:443` routes the protocol abort through `write_taking_cmds`. The original stalled-abort probe passes, including three repeat runs. End completed within its two-second bound. Additional probes passed with multiple Stop/End waiters and with Stop alone. |
> | **C2 — Minor, introduced by the previous fix** | **Resolved.** The `Correlation` guard removes registrations when a pending `send` is dropped. Both original P44 CAS/correlation probes pass, including three repeat runs. Cancelled queued records remain unwritten and leave no pending entries. |
>
> No P45 findings. No additional design objections.
>
> The new correlation handling is satisfactory across the checked orderings:
>
> - A response arriving before the writer’s verdict remains available in the response receiver.
> - Successful `send` preserves registration until the response arrives.
> - Dropping `send` before writer ownership, during writer ownership, or after an unconsumed successful verdict removes registration. `Ticket` cancels only records still queued.
> - Cancellation and timeout while waiting for queue capacity remove registration.
>
> The protocol path releases Stop/End waiters through shutdown, retains the `protocol_queued` reason, and refuses further messages.
>
> Carry into Tasks 16/17 without blocking Task 15: verify tool-token invalidation on child exit, the assistant extension’s handshake and tool allowlist, isolated launch profiles, and startup-failure teardown. After successful `send`, correlation remains until a response or reader closure; Task 17 should verify that startup timeout/failure closes that lifecycle.
>
> Verification used managed build-host jobs, offline dependencies, and outer timeouts:
>
> | Command or check | Result |
> |---|---|
> | `cargo test --offline --locked -j 8 --workspace --no-fail-fast` | **682 passed, 5 ignored** |
> | `cargo test --offline --locked -j 8 -p ud-assistant --no-fail-fast`, with reviewer probes added only to the build copy | **112 passed, 3 ignored** |
> | Earlier probes | P40 **12/12**; P41 **8/8**; adapted P42 **8/8**; adapted P43 **5/5** |
> | P44 probes | Session **5/5**; CAS/correlation **2/2**; controlled Drop probe passed |
> | New P45 probes | **6/6** |
> | Repeated probes and concurrent RPC/session/JSONL tests | **241 additional passes**, no failures |
> | `cargo fmt --check`; `git diff --check` | Passed |
>
> Real-Pi was rebuilt with `cargo test --offline --locked -j 8 --no-run -p ud-assistant --test real_pi --no-fail-fast`, copied back, and run locally only through:
>
> ```sh
> unshare -rn /bin/sh -c \
>   '/usr/bin/ip link set lo up && exec ./real_pi --ignored --test-threads 1'
> ```
>
> The requested `PI_CLI`, `PI_GATE`, and `NODE` settings were supplied. **3/3 passed**, using synthetic credentials and isolated profiles. The owner’s Pi profile was neither read nor used.
>
> I did not exhaustively explore all scheduler interleavings, force PID reuse, or rerun syscall tracing. Real-Pi coverage remains the existing three connection-profile scenarios; the injected fault orderings used controlled fixtures.
>
> Final integrity: branch `t3/review-pi-rpc-fixes`; HEAD `2130e7cdb185e8cabedcecbd3aa185828548888a`; working tree clean. No tracked-file changes, commits, or pushes. The build-host directory and copied executable were removed; probe sources and evidence logs were retained in permitted scratch.

---

## Part 2 — Carried forward

The residuals the review names are recorded against the tasks that own them:

- **Task 16:** the tool token becomes invalid when the child exits; the
  extension's handshake and tool allowlist.
- **Task 17:** isolated launch profiles; startup-failure teardown,
  including that a startup timeout or failure closes the response
  correlation of commands already written (it otherwise lasts until a
  response or the reader closes).

Task 15 took six review rounds (P40–P45). From P42 on, each round's
findings came mostly from the previous round's fixes; P44 found one
pre-existing case and one introduced by the P43 fix, and P45 none.
