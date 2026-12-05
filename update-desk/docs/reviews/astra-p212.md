# GPT-6 Astra review P212: Task 28 Part A, fix for review P210

- **Review:** GPT-6 Astra, round P212 (2026-11-07), in its own worktree,
  of `git diff 2a85df7..dc5c41f`: the answer to P210, made by Opus 5.5
  through a helper session. Each command entry point splits into an
  admission prologue and a follower that receives only `Recovery` and
  `Ctx`; a test-only allowlist audit covers the follower, `bound.rs` and
  the prologue's tail. Code read only; the reviewer did not compile or
  run the tests.
- **Verdict:** **changes required**, with two findings (P212-C1 and C2)
  in the regression guard. The type boundary was found materially
  stronger, and the refactor was found to change no runtime decision.
  No private operational material was found.
- **Responses:** Opus 5.5 made the fixes, through a helper session, in
  the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`dc5c41f`.

---

## Part 1 — Review text (P212)

> **CHANGES REQUIRED**
>
> Reviewed `2a85df7..dc5c41f` and P210 Part 2, excluding P209’s fixes. The follower’s type boundary is materially stronger, and I found no runtime regression in the refactor. Two concrete gaps remain in the regression guard; neither requires type resolution or a perfect static proof to close.
>
> 1. **P212-C1 — Medium: the prologue audit permits aliased waits after the boundary and does not enforce a tail call.**
>
>    References: update-desk/crates/ud-exec/src/commands/audit.rs:434, update-desk/crates/ud-exec/src/commands/audit.rs:587, update-desk/crates/ud-exec/src/commands/audit.rs:789, update-desk/crates/ud-exec/src/commands/audit.rs:833, update-desk/crates/ud-exec/src/commands.rs:734.
>
>    Imports are removed before scanning, and prologue imports are unrestricted. Consequently, adding `use std::thread::sleep as backoff;` and inserting `backoff(Duration::from_secs(30));` between construction of `Recovery` and the follower call passes the audit’s rules. It contains no forbidden name or await and references neither dependency.
>
>    **Failure scenario:** a launch backoff added there waits outside `Recovery::call`, even when an earlier stored bound has expired. The claimed tail-call check also never examines what follows `.await`, so it permits additional statements and dependency access after the follower returns.
>
>    **Suggested fix:** enforce the actual admitted suffix: the permitted failpoint, boundary construction and terminal follower call, with restricted argument expressions. Reject intervening and subsequent executable statements, and add negative fixtures for an aliased blocking wait and dependency access after the await. Borrowing the dependencies can remain; the compensating structural check needs to enforce its stated restriction.
>
> 2. **P212-C2 — Medium: argument containment is mistaken for execution inside the bounded closure.**
>
>    References: update-desk/crates/ud-exec/src/commands/audit.rs:569, update-desk/crates/ud-exec/src/commands/audit.rs:714, update-desk/crates/ud-exec/src/commands/audit.rs:765, update-desk/crates/ud-exec/src/commands/bound.rs:332.
>
>    `inside_call` accepts everything between `self.call(` and its matching `)`. It does not distinguish the closure body from expressions evaluated while constructing the argument.
>
>    **Failure scenario:** changing the signing argument to the following passes those rules:
>
>    ```rust
>    self.call({
>        let signed = signer.sign_run(msg, scope);
>        |_| std::future::ready(signed)
>    }).await?
>    ```
>
>    Signing now executes before `call` checks the bound, including when it has already expired. Similarly, an argument block in `Recovery::sleep` can await `tokio::time::sleep(poll)` before returning a closure; the audit accepts that unchecked await because it lies inside the argument parentheses.
>
>    **Suggested fix:** require a direct closure argument and allow sensitive operations and nested awaits only within that closure’s body. Add negative fixtures for eager signing and an eager timer await inside argument blocks.
>
> Non-blocking notes:
>
> - **Types:** `Recovery`’s private fields and the follower’s restricted inputs prevent direct access to the original transport and signer. References: update-desk/crates/ud-exec/src/commands/bound.rs:97, update-desk/crates/ud-exec/src/commands/bound.rs:122, update-desk/crates/ud-exec/src/commands/follow.rs:29.
> - **Runtime equivalence:** the relocated polling, output, settlement and result-recording sections match their predecessors after mechanical parameter/path substitutions and comment changes. I found no changed runtime decision or existing unchecked operation.
> - **Departures:** borrowing instead of moving is reasonable with an enforced handoff. Allowing the host specification’s `transport` field is also reasonable; a blanket field-name ban is unnecessary.
> - **Limits and wording:** the stated limitations concerning name-based analysis and allowlisted methods are appropriate. The late-answer and FIFO qualifications address P210’s notes. The two findings concern ordinary syntax within the guard’s claimed coverage, rather than those accepted limitations.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5, through a helper session)

Both findings are accepted and closed in the test-only audit. The real
sources already had the stricter shape, so no runtime code changed.
The audit's module text and DESIGN 14.5 *What enforces it* state what
it covers and what it does not. PLAN Task 28 has a *Review P212* entry.

| Finding | Response | Where |
|---|---|---|
| P212-C1 the prologue audit permits aliased waits after the boundary and does not enforce a tail call | Each `Recovery` must begin an exact admitted suffix. It is the statement building `Recovery`, then at most the one permitted failpoint, then the matching follower call as the entry point's final expression. That call's other arguments are names, references to names or field reads, never the deps. Its `.await` is followed at once by the entry point's closing brace. Every `Recovery`, every `follow` and every `.await` in the prologue must belong to such a suffix. Negative fixtures cover:<br>- an aliased blocking wait before the tail;<br>- a binding of the follower's result;<br>- a statement after the call;<br>- a deps access after the await;<br>- the call used as an argument;<br>- `follow` named elsewhere. | `ud-exec/src/commands/audit.rs`, tests |
| P212-C2 argument containment is mistaken for execution inside the bounded closure | `self.call(` must be given a direct closure with plain-name parameters. Transport, signer and timer calls, and nested awaits, count only inside that closure's body. Negative fixtures cover eager signing and an eager timer await in an argument block, and a typed closure parameter. | `ud-exec/src/commands/audit.rs`, tests |
| Other notes (types; runtime equivalence; the departures; limits and wording) | No change. | — |

### Notes

- **What the audit covers:** the prologue's exact suffix, direct closures for `call`, the follower's imports, paths, macros and awaits, and `bound.rs`'s method set.
- **What it does not cover:** it is name-based, it does not look into methods of allowlisted types, and it is not a parser. Before the boundary, the prologue's imports are free and its code is checked only for awaits and the signer, sender and timer names. The type boundary does the real enforcement; the audit is a guard against regressions.
- **Scope:** this closes the two holes the review named. Further hardening of the test-only audit is not planned unless a review shows a plausible bypass within its stated coverage.
- **Tests:** two audit tests were added, with the fixtures listed above and one positive case for the permitted failpoint.

### Verification

The helper ran fmt, clippy and the privacy scan; all were clean. Opus 5.5 reran on the build host:
- fmt clean;
- `cargo test --locked --workspace --no-fail-fast`: 2093 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 310 root-ns tests passed.

A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
