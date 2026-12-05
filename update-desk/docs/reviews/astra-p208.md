# GPT-6 Astra review P208: Task 28 Part A, fixes for review P206

- **Review:** GPT-6 Astra, round P208 (2026-11-07), in its own worktree,
  of `git diff 6aea9af..c63f351`: the answers to P206, made by Opus 5.5
  through a helper session. Awaited answers are checked against the
  recovery deadline; an explicit SSH identity is passed as
  `-o IdentityFile=` so OpenSSH cannot fall back to default keys; a Stop
  moves running commands' stored deadlines earlier. The reviewer checked
  OpenSSH's configuration evaluation locally with synthetic paths. Code
  read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with three findings (P208-C1 to C3).
  P206-C2, and so P204-C2 and P202-C2, were found closed; P206-C1/C3 and
  P204-C3/P202-C6 remained incomplete. No private operational material
  was found.
- **Responses:** Opus 5.5 made the fixes, through a helper session, in
  the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`c63f351`.

---

## Part 1 — Review text (P208)

> **CHANGES REQUIRED**
>
> Reviewed `6aea9af..c63f351`, P206 Part 2, and the P202/P204 records. **P206-C2’s explicit-identity fallback issue, and consequently P204-C2/P202-C2, are closed. P206-C1/C3 and P204-C3/P202-C6 remain incomplete.**
>
> 1. **P208-C1 — Medium: early completion replies still bypass the deadline check.**
>
>    References: update-desk/crates/ud-exec/src/commands.rs:842, update-desk/crates/ud-exec/src/commands.rs:852, update-desk/crates/ud-exec/src/commands.rs:1280, update-desk/crates/ud-exec/src/commands.rs:1282.
>
>    An account launcher can return its `NOT_STARTED` marker after deadline plus grace, following suspension or a forward clock step. That branch calls `finish` before constructing `Recovery`. Likewise, an initial root reply classified as `ClientError::Refused` finishes immediately without refreshing or checking recovery.
>
>    These are awaited answers used to record completion after the bound. The new terminal-status, drain and account-output checks do not cover them; DESIGN specifies no exception for these replies.
>
>    **Suggested fix:** initialize recovery immediately after admission, bound the account launch call, and refresh/check recovery after both initial sends before matching their answers. Add late `NOT_STARTED` and root-refusal cases, including Stop during the initial call.
>
> 2. **P208-C2 — Medium: a Stop racing with signing can leave the active follower using an obsolete deadline.**
>
>    References: update-desk/crates/ud-exec/src/commands.rs:1513, update-desk/crates/ud-exec/src/commands.rs:1533, update-desk/crates/ud-exec/src/commands.rs:1544, update-desk/crates/ud-exec/src/commands.rs:1560, update-desk/crates/ud-store/src/runs.rs:775.
>
>    For example, a root follower reads “no Stop,” then enters signing. Stop commits at time 1, setting `recover_by=301`. After a suspension or clock step, signing returns at 302. The follower recomputes remaining time against its **cached** deadline, without refreshing the stored bound, and sends another status after 301.
>
>    Nonterminal replies also bypass `Recovery::refresh`: a late running reply can be evaluated against the obsolete bound and followed by another sleep before Stop is noticed. The transaction prevents deadline extension, but that alone does not make the active consumer obey it.
>
>    **Suggested fix:** refresh recovery after signing and before calculating the send timeout; refresh/check immediately after transport calls, before branching on terminal or nonterminal answers. Cover Stop during signing and during a late nonterminal poll. The existing Stop-during-terminal-status test misses these interleavings.
>
> 3. **P208-C3 — Medium: the private-file validator can block before rejecting a nonregular file.**
>
>    References: update-desk/crates/ud-adapters/src/capability.rs:239, update-desk/crates/ud-adapters/src/capability.rs:240, update-desk/crates/ud-exec/src/commands.rs:385.
>
>    If the explicit identity is a FIFO with a valid regular `.pub` sidecar, `File::open` blocks waiting for a writer. The subsequent `is_file()` check is never reached. This synchronous operation runs during destination validation, before command recovery can bound it, potentially hanging admission or pre-start verification.
>
>    **Suggested fix:** use a nonblocking open followed by descriptor metadata validation, rejecting nonregular files. A pathname-only precheck is insufficient against replacement between checking and opening. Add a FIFO regression alongside the missing-file and directory cases.
>
> Non-blocking notes:
>
> - **SSH behavior and compatibility:** local OpenSSH **10.0p2** with synthetic, nonconnecting `ssh -G` arguments lists only the missing explicit `IdentityFile`; `-i` lists six defaults instead. The full compatibility argv reports the expected options. DESIGN’s floor is behavioral, not a numeric version: unsupported options fail, and the new check requires exactly one matching identity line. `IdentityFile` introduces no apparent new version requirement, though I did not exercise older binaries.
> - **Enrolment and checker transports:** the shared builder preserves enrolment’s `StrictHostKeyChecking=accept-new`; local configuration evaluation confirms it retains the explicit identity. Unsafe-path refusal now applies to both enrolment and ordinary SSH calls. I found no additional transport regression.
> - **TOCTOU:** removing the private file after validation no longer restores default-key fallback—the explicit identity remains configured. The check does not pin the inode through SSH’s later open or establish private/public-key correspondence. Those limits are consistent with the documented owner-controlled key material and same-account threat boundary; the FIFO defect above is separate.
> - **Designer’s calls:** caller-supplied grace is reasonable if Part C uses the same configuration as `CommandDeps::unreachable_grace`; currently the call sites are tests. Send-time unsafe-path refusal is fail-closed. Reusing that validation before admission would avoid recording an uncertain command for a path that could never be dispatched.
> - **Store, tests and records:** the immediate Stop transaction and minimum updates preserve earlier deadlines against concurrent recovery writes. The added tests cover their stated cases on inspection, but miss the findings above. DESIGN at update-desk/docs/DESIGN.md:10537 and PLAN’s P206 entry still overstate complete deadline enforcement. Reported test totals were not independently verified. I found no newly introduced private operational material.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5, through a helper session)

All three findings are accepted. This was the fourth round to find
another awaited call unchecked against the deadline, so C1 and C2 are
closed by structure rather than by more individual checks. DESIGN 14.5
*As built (Part A)* replaces the overstated deadline text with a new
*One bounded call* section. PLAN's P206 entry says its C1 and C3 fixes
did not close those findings alone, and a *Review P208* entry is added.

| Finding | Response | Where |
|---|---|---|
| P208-C1 early completion replies still bypass the deadline check | **One bounded call** (designer's call, the coordinator's). `Recovery`, in the new module `commands/bound.rs`, holds the command's transport and signer in private fields, and the follower code receives neither. Its `call` is the only way to reach the host, sign or wait. Before each call it reads the stored Stop and `recover_by` again and refuses to start if the bound has passed. It gives the call only the time left, and reads the bound again when the call returns. If the bound has passed, it yields a single "past bound" outcome in place of the answer, terminal or not. `Recovery` is loaded right after admission, before the launch or the `act` is signed, so `NOT_STARTED`, a wrapper refusal and every other early answer pass through it. | `ud-exec/src/commands/bound.rs`, `ud-exec/src/commands.rs`, tests |
| P208-C2 a Stop racing with signing can leave the follower on an obsolete deadline | `send` signs in one bounded call and sends in the next, so a Stop committed during signing is read before the send's timeout is computed. Nonterminal replies pass through the same post-call check, so a late running reply is followed by nothing. Sleeps between polls are bounded calls too. | `ud-exec/src/commands/bound.rs`, tests |
| P208-C3 the private-file validator can block before rejecting a nonregular file | The identity and its `.pub` are opened with `O_NONBLOCK` and `O_NOCTTY`, judged by `fstat` on the descriptor, and refused unless they are regular files. | `ud-adapters/src/capability.rs`, tests |
| Note: refuse an unsafe identity path before admission | The SSH transport's unsafe-path refusal also runs in the destination check, so no ledger row is written for a path that could never be sent. The transport keeps its own check. | `ud-adapters/src/capability.rs`, `ud-adapters/src/transport/ssh.rs` |
| Other notes (SSH behaviour and compatibility; enrolment; TOCTOU limits; the designer's calls) | No change. | — |

### Notes

- **How the class is audited.** A unit test reads `commands.rs`, with comments and white space stripped, and fails on any direct use of the transport, the signer or a timer; it fails on the code from before this change. Test-only failpoints let the integration tests check that every host call, wrapper call, signature and wait sits alone between the two checks.
- **Designer's calls:**
  - A late *not started* or a late wrapper refusal makes the command uncertain, not *not started*. So does a signer refusal, or the bound passing, before the `act` is sent.
  - Past the bound, the late answer is never read.
  - Each call is ended by the transport's own timeout, cut to the time left, not by an outer timer; the transport kills the whole process group only when its own timeout fires.
  - No `O_NOFOLLOW`, because `ssh` follows a symlinked identity file.
- **Tests:** nine tests were added:
  - a scripted follow whose every call is bracketed by the checks;
  - a late `NOT_STARTED` and a late root refusal, uncertain one second past the bound and normal one second before;
  - Stop during the initial call, during signing, and during a late nonterminal poll;
  - an unsafe identity path refused before the ledger;
  - a FIFO, directory or missing identity refused without waiting;
  - the source audit.

  One existing test's expected text changed because the late answer is no longer read.

### Verification

The helper ran fmt, clippy and the privacy scan; all were clean. Opus 5.5 reran on the build host:
- fmt clean;
- `cargo test --locked --workspace --no-fail-fast`: 2078 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 310 root-ns tests passed.

A search of the changed and new files found no private host names, addresses, account names, thread ids or local paths.
