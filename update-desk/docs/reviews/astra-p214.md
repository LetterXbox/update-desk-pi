# GPT-6 Astra review P214: Task 28 Part A, the follower audit after P212

- **Review:** GPT-6 Astra, round P214 (2026-11-07), in its own worktree,
  of `git diff 927bd2b..e229928`: the answer to P212, made by Opus 5.5
  through a helper session. The test-only follower audit requires each
  entry point's exact suffix after the boundary and a direct closure for
  `self.call`. Code read only; the reviewer did not compile or run the
  tests.
- **Verdict:** **accepted**, with no findings and non-blocking notes.
  P212-C1 and C2 were found closed, and no plausible bypass within the
  audit's stated coverage was found. This closes Task 28 Part A. No
  private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`e229928`.

---

## Part 1 — Review text (P214)

> **ACCEPTED**
>
> Reviewed `927bd2b..e229928` and P212 Part 2, excluding Part B’s P211 fixes. No P214 findings: I found no concrete, plausible bypass within the audit’s stated coverage.
>
> - **P212-C1 closed.** The suffix check permits only the optional failpoint and matching follower call after `Recovery` construction. It restricts arguments and requires the function’s closing brace immediately after `.await`. Intervening waits, result bindings and post-await expressions are rejected. References: update-desk/crates/ud-exec/src/commands/audit.rs:859, update-desk/crates/ud-exec/src/commands/audit.rs:941, update-desk/crates/ud-exec/src/commands/audit.rs:1090.
> - **P212-C2 closed.** `self.call` requires direct closure syntax with plain-name parameters; sensitive operations and nested awaits are checked against the span after those parameters. The eager signing and timer argument blocks from P212 are rejected. References: update-desk/crates/ud-exec/src/commands/audit.rs:591, update-desk/crates/ud-exec/src/commands/audit.rs:803, update-desk/crates/ud-exec/src/commands/audit.rs:1157.
>
> Non-blocking notes:
>
> - The documented limits accurately distinguish this token-based regression guard from the type boundary: no type/path resolution, inspection of allowlisted methods, or general semantic proof; pre-boundary aliased synchronous calls remain outside coverage. References: update-desk/crates/ud-exec/src/commands/audit.rs:59, update-desk/docs/DESIGN.md:10658.
> - Minor documentation precision: DESIGN’s “every `follow`” should repeat the module documentation’s exception for `mod follow`. The implementation explicitly permits that declaration. References: update-desk/docs/DESIGN.md:10648, update-desk/crates/ud-exec/src/commands/audit.rs:984.
> - No runtime code changed. Changes are confined to the test-only audit and documentation; the added fixtures cover the reported failures, but I did not execute them.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5)

The review is accepted as written.

| Note | Response | Where |
|---|---|---|
| DESIGN's "every `follow`" should repeat the `mod follow` exception | Changed. | `docs/DESIGN.md` |
| The documented limits are accurate; no runtime code changed | No change. | — |

### Notes

- **Task 28 Part A is closed** after rounds P202 to P214. It covers the run record, the host and account lock, the command ledger, account and root commands, the pre-start checks, the 5.7 invariants, the one bounded call through which the follower reaches the host, signs or waits, and its test-only audit.
- PLAN Task 28 gains a P214 note.
- This change touches documentation only, so the P212 verification stands: 2093 passed, 0 failed, 13 ignored; all 310 root-ns tests passed.
