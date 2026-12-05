# GPT-6 Astra review P206: Task 28 Part A, fixes for review P204

- **Review:** GPT-6 Astra, round P206 (2026-11-07), in its own worktree,
  of `git diff 2ce8867..dcc90c0`: the answers to P204, made by Opus 5.5
  through a helper session. Output evidence tells a seen-then-missing
  file apart; the login's key id joins the checked destination; one
  absolute recovery deadline bounds sleeps, sends and draining and is
  kept in the ledger. Code read only; the reviewer did not compile or
  run the tests.
- **Verdict:** **changes required**, with three findings (P206-C1 to C3).
  P204-C1 and P202-C7 were found closed; P204-C2/P202-C2 and
  P204-C3/P202-C6 remained incomplete. No private operational material
  was found.
- **Responses:** Opus 5.5 made the fixes, through a helper session, in
  the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`dcc90c0`.

---

## Part 1 — Review text (P206)

> **CHANGES REQUIRED**
>
> Reviewed `2ce8867..dcc90c0`, P204 Part 2 and P202. **P204-C1 / P202-C7 are closed within the documented output-cap policy. P204-C2 / P202-C2 and P204-C3 / P202-C6 remain incomplete.**
>
> 1. **P206-C1 — Medium: successful terminal paths bypass the recovery deadline.**
>
>    References: update-desk/crates/ud-exec/src/commands.rs:1106, update-desk/crates/ud-exec/src/commands.rs:1310, update-desk/crates/ud-exec/src/commands.rs:1348, update-desk/crates/ud-exec/src/commands.rs:1485.
>
>    A root status returns terminal after the absolute bound—for example, following scheduler suspension or a forward clock adjustment—with its complete output. `follow_root` calls `settle` before testing expiry; `drain` returns success when no output remains **before checking time**. The command finishes. The same bypass applies when the final drain reply completes the output. Account output reads likewise break directly on success without re-reading the clock.
>
>    Consequently, the documented rule that a command first observed finished after deadline plus grace becomes uncertain is not consistently implemented.
>
>    **Suggested fix:** check expiry immediately after each awaited call, before accepting terminal evidence or returning drain success. Also recompute the remaining duration after signing in `drain`: currently it captures `left` at line 1354 before the potentially blocking signer at line 1364. Add late-success cases for terminal root status, the final drain chunk and account output, including replies that contain everything needed to finish.
>
> 2. **P206-C2 — Medium: checking the public-key sidecar does not prevent fallback from a missing explicit identity.**
>
>    References: update-desk/crates/ud-exec/src/commands.rs:362, update-desk/crates/ud-adapters/src/capability.rs:196, update-desk/crates/ud-adapters/src/transport/ssh.rs:108, update-desk/crates/ud-exec/tests/commands.rs:2459.
>
>    Suppose the clicked login uses explicit identity A. Its private identity file is subsequently removed, but `A.pub` remains. The new check still derives A’s fingerprint and admits the command. The transport passes `-i A`; OpenSSH can discard that missing identity argument and select its default identities. If default key B is authorized for the same account, execution uses B despite the snapshot naming A. `IdentitiesOnly=yes` does not exclude default identity files.
>
>    The new test creates only public sidecars and uses a fake transport, so its successful case cannot establish which credential SSH would use.
>
>    **Suggested fix:** fail closed when an explicitly configured identity is unavailable, and prevent SSH from falling back to default identities in that path. Add a missing-private-file/present-public-sidecar regression. This concerns enforcement of the explicit identity checked by this diff; it does not require reopening the accepted default-identity policy.
>
> 3. **P206-C3 — Medium: Stop arriving during a terminal read is omitted from the recovery bound.**
>
>    References: update-desk/crates/ud-exec/src/commands.rs:860, update-desk/crates/ud-exec/src/commands.rs:1072, update-desk/crates/ud-exec/src/commands.rs:1310, update-desk/crates/ud-exec/src/commands.rs:1420, update-desk/crates/ud-store/src/runs.rs:730.
>
>    Stop is checked before polling, but not again when the reply is terminal or while output drains. For example, a status begins at time 0, the owner stops at 1 second, and the terminal reply arrives at 119 seconds. Settlement records a deadline of 419 seconds instead of 301 seconds. Slow draining can continue beyond Stop plus five minutes even though every individual transport call honors its supplied timeout.
>
>    `request_run_stop` only records the run’s timestamp; it does not shorten the command’s persisted deadline. The new recovery object therefore never incorporates that earlier Stop on this path.
>
>    **Suggested fix:** incorporate the stored Stop timestamp when initializing recovery, before terminal settlement, and before further output reads. Ensure an earlier persisted bound is observed by the active follower. Add a Stop-during-terminal-poll test followed by slow draining, asserting the exact persisted deadline and no sends after it.
>
> Non-blocking notes:
>
> - **Output evidence:** the empty-file → missing-file case now becomes discontinuous, and started requests require `latest_found_file()`. The explicit cap policy still permits completion using the last requested output observation after reaching 256 KiB; it does not establish that the file remained present at termination.
> - **Stalled calls:** the original 420-second cancellation problem is addressed for an already established bound: timeouts are shortened, and the production transport enforces them with `tokio::time::timeout` at update-desk/crates/ud-adapters/src/transport/process.rs:92. Findings C1 and C3 prevent claiming that every await obeys the correct absolute bound.
> - **Designer’s calls:** starting recovery on a terminal reading reasonably bounds output collection. A 15-minute command limit matches account `RuntimeMaxSec` and the root wrapper’s 900-second limit. Ordinary commands finishing within that limit should fit the additional five minutes. Delayed launch, shutdown, observation or desk suspension can nevertheless make a genuinely finished command uncertain; the conservative rule is reasonable, but should be implemented consistently.
> - **Part B:** the two 11-minute commands preserve the changed test’s purpose: each stays within its command allowance, together they exhaust the 20-minute fix window, and the next call is refused while restore remains possible. Passing the checked login into installed-version reads is coherent. I found no additional regression in the scoped Part B changes.
> - **Tests and records:** the earlier-only ledger guard, multibyte redaction cases and P203 gate timeout adjustment look sound on inspection. The stalling fake always returns a timeout at its supplied limit, so it misses C1’s late-success paths. DESIGN and PLAN overstate closure of credential binding and deadline enforcement.
> - I found no newly introduced private operational material in the diff. Restart follower wiring remains explicitly deferred to Part C.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5, through a helper session)

All three findings and the cap-policy note are accepted and addressed.
DESIGN 14.5 *As built (PLAN Task 28 Part A)* no longer overstates the
key binding and the deadline. It adds *Late answers* and *A Stop during
a call*, and states the 256 KiB cap's limit. DESIGN 3.1 shows the new
SSH option. PLAN marks P204's C2 and C3 as not closed alone and adds a
*Review P206* entry.

| Finding | Response | Where |
|---|---|---|
| P206-C1 successful terminal paths bypass the recovery deadline | Every awaited call is checked against the deadline before its answer is used. A terminal root reply at or after the deadline makes the command uncertain, for the first `act` reply and every `status` and `cancel` reply. `drain` checks the deadline at the top of every round, before it can report that nothing is left, and takes the remaining time after signing. Account output reads check it before a successful read is used. | `ud-exec/src/commands.rs`, tests |
| P206-C2 checking the public-key sidecar does not prevent fallback from a missing explicit identity | The SSH transport passes an explicit identity as `-o IdentityFile=<path>` instead of `-i`. It keeps `-F none`, `IdentitiesOnly=yes` and `IdentityAgent=none`, and refuses paths with white space, quotes, backslashes, `%` or `$`. Before admission and the pre-start reads, the desk checks that the private file is present and regular, without reading it or naming its path. The SSH compatibility check also requires `ssh -G` to list a missing explicit identity exactly once. The default-identity path is unchanged. | `ud-adapters/src/transport/ssh.rs`, `ud-adapters/src/capability.rs`, `ud-adapters/src/ssh_compat.rs`, `ud-exec/src/commands.rs`, tests |
| P206-C3 a Stop arriving during a terminal read is omitted from the recovery bound | `request_run_stop` moves every running command's stored deadline to the Stop time plus the grace, earlier only, in its own transaction. The follower re-reads the stored Stop and deadline when it starts, before accepting a terminal reply, and before and after every drain or output read. | `ud-store/src/runs.rs`, `ud-exec/src/commands.rs`, tests |
| Note: at the cap, completion uses the last requested observation | Documented as the cap policy's limit. | `docs/DESIGN.md` |
| Other notes (output evidence closed; stalled calls; designer's calls; Part B's test) | No change. | — |

### Notes

- **SSH evidence.** Evaluating configuration without connecting (`ssh -F none -G`, OpenSSH 10.0, synthetic paths):
  - `-i` with a missing file warns, drops it and lists the six default identities, even with `IdentitiesOnly=yes`;
  - `-o IdentityFile=` with the same path lists only that file.

  `ssh_config(5)` agrees that `IdentitiesOnly` limits agent identities only. The compatibility test against the installed OpenSSH passed on the build host.
- **Designer's calls:**
  - the caller of `request_run_stop` passes the grace, and Part C must pass the command grace;
  - unsafe identity paths are refused at send time in the transport;
  - the private-file check sits in the destination check;
  - the compatibility check covers the identity too.
- **Limit:** the desk never reads the private key, so it does not compare it with the public key it fingerprints.
- **Tests:** seven tests were added:
  - a Stop shortening running commands' bounds in its transaction;
  - an explicit identity unable to fall back, by argv;
  - a missing private key beside its public key refused before anything is sent;
  - a late terminal root status, a late final drain chunk and a late account output read, each uncertain. Each fails with its check disabled.
  - a Stop during a terminal status bounding a slow drain to exactly Stop plus five minutes, with nothing sent after it.

### Verification

The helper ran fmt, clippy and the privacy scan; all were clean. Opus 5.5 reran on the build host:
- fmt clean;
- `cargo test --locked --workspace --no-fail-fast`: 2066 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 310 root-ns tests passed.

A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
