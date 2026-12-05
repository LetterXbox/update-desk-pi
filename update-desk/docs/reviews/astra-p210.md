# GPT-6 Astra review P210: Task 28 Part A, fixes for review P208

- **Review:** GPT-6 Astra, round P210 (2026-11-07), in its own worktree,
  of `git diff 8a795a2..a634e41`: the answers to P208, made by Opus 5.5
  through a helper session. `Recovery` (`commands/bound.rs`) owns the
  command's transport and signer, and its bounded call is the follower's
  only way to reach the host, sign or wait; a source-audit test guards
  it; the identity is opened without blocking. Code read only; the
  reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with one finding (P210-C1) on the
  regression guard. No current follower call was found outside the
  bounded call; P208's runtime findings were found addressed. No private
  operational material was found.
- **Responses:** Opus 5.5 made the fix, through a helper session, in the
  commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`a634e41`.

---

## Part 1 — Review text (P210)

> **CHANGES REQUIRED**
>
> Reviewed `8a795a2..a634e41`, including `bound.rs`, P208 Part 2 and the earlier recovery-bound records. The current follower paths address P208’s runtime findings, but the claimed structural guard remains incomplete.
>
> 1. **P210-C1 — Medium: the source audit permits unchecked calls and excludes `bound.rs`.**
>
>    References: update-desk/crates/ud-exec/src/commands/bound.rs:303, update-desk/crates/ud-exec/src/commands/bound.rs:315, update-desk/crates/ud-exec/src/commands.rs:763, update-desk/crates/ud-exec/src/commands.rs:1085.
>
>    The audit checks a substring blacklist in `commands.rs` only. Both command entry points still receive the original dependencies; putting a shared reference inside `Recovery` does not remove their access.
>
>    **Concrete failure scenario:** a launch path using `let wire = d.transport;` followed by `wire.run(...).await` escapes every listed transport pattern. Existing `rec.run`, `rec.send` and `rec.sleep` occurrences elsewhere satisfy the positive assertions. Likewise, a helper or macro imported through another module can hide a timer call, and an unchecked await added inside `bound.rs` is outside the scan entirely. The scripted failpoint tests cover executed branches, so an unexercised branch can escape both checks.
>
>    This is a defect in the promised regression guard; I found no such bypass executing in the present follower.
>
>    **Suggested fix:** restrict post-admission follower functions to `Ctx` and `Recovery`, and audit both modules using an explicit allowlist of permitted call/await forms. Reject unaudited helper or macro routes. Add negative fixtures for transport aliases, re-exports/macros and unchecked calls inside `bound.rs`. Align DESIGN/PLAN’s structural-closure claims with the enforced boundary.
>
> Non-blocking notes:
>
> - **Current recovery paths:** I found no existing follower host, signer or timer operation outside `Recovery::call`. Initialization precedes launch/signing; signing and sending have separate checks. The before/after refresh incorporates stored Stop and earlier `recover_by`, and rejects answers at the bound. References: update-desk/crates/ud-exec/src/commands/bound.rs:162, update-desk/crates/ud-exec/src/commands/bound.rs:212, update-desk/crates/ud-exec/src/commands/bound.rs:262.
>
> - **Withheld answers:** I found no information required by the uncertainty transaction that is lost. The root client does parse replies and mutate the in-memory output log before the post-call check, so “never read” is stronger than the implementation; rejected results are nevertheless not used to finish the command. References: update-desk/crates/ud-adapters/src/root.rs:1683, update-desk/crates/ud-store/src/runs.rs:1011.
>
> - **Timeout cleanup:** no outer timeout was introduced. The production transport’s timeout sends `SIGKILL` to its local child process group; transport errors also trigger that cleanup. This does not itself kill the remote command’s unit/session. References: update-desk/crates/ud-adapters/src/transport/process.rs:35, update-desk/crates/ud-adapters/src/transport/process.rs:58, update-desk/crates/ud-adapters/src/transport/process.rs:92.
>
> - **Designer’s calls:** late `NOT_STARTED` and refusals becoming uncertain are conservative and consistent with the acceptance bound. Following identity symlinks is coherent with SSH and the documented trust boundary. Refusing unsafe identity paths before admission is appropriate.
>
> - **C3:** `O_NONBLOCK` plus descriptor metadata fixes the FIFO writer-wait defect on Linux and macOS. Regular-file reads retain their ordinary semantics; directories and devices fail the regular-file check. `O_NOCTTY` is appropriate. “Refused at once” should not imply that arbitrary device-driver opens or filesystem I/O cannot block. Reference: update-desk/crates/ud-adapters/src/capability.rs:262.
>
> - **Regressions and records:** the added runtime tests cover the stated P208 scenarios on inspection. I found no additional Part A regression or compatibility regression for Part B callers, and no newly introduced private operational material. P209’s desk-owned calls were excluded. Reported test totals were not independently verified.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5, through a helper session)

The finding and both wording notes are accepted and addressed. DESIGN
14.5 *As built (Part A)* has a new *What enforces it* section; the FIFO
and late-answer wording are qualified. PLAN Task 28 has a *Review P210*
entry, and P208's entry marks its audit as replaced. Runtime behaviour
is unchanged.

| Finding | Response | Where |
|---|---|---|
| P210-C1 the source audit permits unchecked calls and excludes `bound.rs` | **Types.** Each entry point is split into an admission prologue (`commands.rs`), which validates and admits, and a follower in the new module `commands/follow.rs`. The prologue ends by building `Recovery` and calling the follower. The follower functions take only `Recovery` and `Ctx`, never the deps. The transport, signer and poll interval are private fields of `Recovery`, so the follower has none of them in scope. Inside `bound.rs`, the transport is read only in `run` and `send`, the signer only in `send`, and the timer only in `sleep`, each inside the closure handed to `call`. **Allowlist audit** (`commands/audit.rs`, test-only). It tokenizes each file with comments stripped and literals blanked. In the follower and `bound.rs`, imports and `super::`, `crate::` or absolute paths must be on exact allowlists; `as` renames, unlisted macros, `macro_rules!`, `mod`, `extern` and `unsafe` are refused. In the follower, every `.await` must be on `rec.run`, `rec.send`, `rec.sleep` or a local `async fn`. In `bound.rs`, `async` and `.await` appear only in the four methods, each defined once, with every await on `self.call` or inside its argument. In the prologue, every await must be the follower tail call, and the deps may not be named after `Recovery` is built. | `ud-exec/src/commands.rs`, `ud-exec/src/commands/bound.rs`, `ud-exec/src/commands/follow.rs`, `ud-exec/src/commands/audit.rs`, tests |
| Note: "never read" is too strong | Corrected: the root client parses a late reply into its in-memory output log, but a rejected answer never finishes or records the command. | `docs/DESIGN.md`, `ud-exec/src/commands/follow.rs` |
| Note: "refused at once" over-promises for device opens | Qualified: a FIFO is refused without waiting for a writer; an arbitrary device driver's open is not promised to return at once. | `docs/DESIGN.md` |
| Other notes (current paths sound; timeout cleanup is local; designer's calls; C3) | No change. | — |

### Notes

- **What the audit does not prove.** It reads names, not types. It does not look into methods of allowlisted types, so a new waiting method on the store or the output log would not be caught, and it cannot see a busy loop on the clock. The types do the real enforcement. This is stated in the module and in DESIGN.
- **Designer's calls:**
  - The deps are borrowed, not passed by value, because the entry points are public and called from Part B and the tests. The prologue's tail-call shape and its rule against naming the deps afterwards stand in for that.
  - The prologue rule refuses signer reads but not `transport`, because a host spec has its own transport field that the prologue legitimately reads. The review's alias example is still refused, by the await rule.
- **Tests:** six audit unit tests were added, and the old blacklist test was removed. Each negative fixture inserts code into the real source and checks that the refusal names it:
  - a transport alias;
  - a re-export, macro, `super::`, `crate::` or absolute route;
  - an unchecked await inside `bound.rs`;
  - a new import;
  - comments and strings that are not code;
  - the real sources passing.

  The integration and failpoint tests pass unchanged.

### Verification

The helper ran fmt, clippy and the privacy scan; all were clean. Opus 5.5 reran on the build host:
- fmt clean;
- `cargo test --locked --workspace --no-fail-fast`: 2087 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 310 root-ns tests passed.

A search of the changed and new files found no private host names, addresses, account names, thread ids or local paths.
