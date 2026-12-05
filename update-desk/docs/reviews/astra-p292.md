# GPT-6 Astra review P292: decision 71, the source audit on `syn`, accepted

- **Review:** GPT-6 Astra, round P292 (2026-11-16), in its own worktree,
  of `git show 6d8c557` at `ad91a04`. That commit moves the test-only
  source audit `commands/audit.rs` to a `syn` syntax tree (decision 71,
  P278 §3 option A); Opus 5.5 wrote it through a helper session. Code
  read; the reviewer also compiled both audits in an isolated harness (19
  tests), but did not re-run the workspace.
- **Verdict:** **accepted.** No rule is weakened, and "unreadable form
  fails" holds. Keep decision 71: P278's line-saving estimate was wrong
  (non-test code grew by about 328 lines), but this is a
  parser-maintenance improvement, not a line-count simplification. Two
  Lows:
  - C1: record the benign differences, raw identifiers such as
    `r#await`;
  - C2: carry the mutation qualifications into PLAN, and optionally add
    an isolating fixture.

  There are two optional simplifications.
- **Responses:** in Part 2.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to
`ad91a04`.

---

## Part 1 — Review text (P292)

> **ACCEPTED**, with two low-severity, non-blocking notes. Reviewed commit `6d8c557` at HEAD `ad91a04`.
>
> I found no weakened enforcement of the documented boundary rules or the P210/P212 requirements. This is acceptance of the syntax-level regression guard, within its documented limits.
>
> 1. **P292-C1 — Low: record the benign acceptance differences; preservation is not strict rejection-set inclusion.**
>
>    References: audit.rs:651 (`update-desk/crates/ud-exec/src/commands/audit.rs:651`), PLAN.md:11298 (`update-desk/docs/PLAN.md:11298`).
>
>    Concrete reproduction: append `fn extra() { let r#await = 0; }` to the follower. The old audit refuses it as “`await` not after `.`”; the new audit accepts it. Likewise, `r#async` as a variable name or configuration predicate passes the new audit.
>
>    These are harmless corrections of token-scanner false positives: neither introduces an await or async block. They do not contradict the reported results for the finite 163-input corpus. Record them so that the comparison is not interpreted as proof that **every** old rejection remains rejected. Preserve the intended rules rather than restoring these false positives.
>
> 2. **P292-C2 — Low: PLAN omits the mutation evidence’s qualifications.**
>
>    References: PLAN.md:11315 (`update-desk/docs/PLAN.md:11315`), audit.rs:1484 (`update-desk/crates/ud-exec/src/commands/audit.rs:1484`).
>
>    Concrete failure route in the evidence: disabling direct-closure enforcement can leave eager signing refused by the region rule. The fixture then fails because the required diagnostic disappeared, even though unsafe input still does not pass. That establishes diagnostic coverage, not independent necessity of the closure check. Mutation 5 also changed more cases than its summary implies.
>
>    Carry both qualifications into PLAN. For stronger independent coverage, add a non-direct closure argument containing no power operation, such as `self.call({ |_| std::future::ready(()) }).await`. Its rejection isolates the argument-shape rule.
>
> The substantive checks hold on inspection and in the local probes:
>
> - Allowed macro bodies are parsed and recursively visited; unknown macros and unreadable arguments fail. Attribute arguments receive equivalent treatment.
> - Nested functions, items and `impl` methods are visited. Function regions, duplicate bounded-method checks, closures and async blocks retain their restrictions.
> - P212-C2’s direct closure is distinguished from an eagerly evaluated argument block.
> - P212-C1’s suffix requires the boundary statement, at most the permitted failpoint, and the matching awaited follower call as the final expression. Argument shapes and dependency-name restrictions remain enforced.
> - **“Unreadable form fails” holds for the pinned `syn` 2.0.119 representation:** parse errors fail, and the visitor rejects its raw-token variants, including literals. I found no silently accepted opaque syntax.
>
> **Keep decision 71; do not restore the token scanner.** My P278 estimate of a 200–400-line saving was wrong. Non-test code instead grew by about 328 lines, with another 150 test lines. Record that outcome explicitly.
>
> The architectural benefit nevertheless remains: maintained parsing now determines Rust syntax and nesting, while project code states the policy. The extra macro grammars and explicit opaque-form rejection address necessary coverage; returning to bespoke lexing would restore that maintenance burden. This is a parser-maintenance improvement, not a line-count simplification.
>
> Two modest simplifications remain available without weakening rules:
>
> - Use an enum for regions instead of constructing and comparing `"fn …"` strings.
> - Consider one rejecting `visit_token_stream` hook for the eight non-literal `Verbatim` variants. Keep explicit `Lit::Verbatim` rejection—`syn` skips that variant in its default visitor. This would require a direct development dependency on `proc_macro2`.
>
> I independently compiled both audits in an isolated local harness: **19 tests passed**, comprising eight old tests, ten new tests and one supplemental test containing 18 comparison probes. I did not rerun the full workspace checks. Project files remained unchanged, temporary build material was removed, and no real-host operations were performed.
>
> No private operational material was found in the reviewed changes: no credentials, private host addresses, SSH identities, thread IDs or production state.

---

## Part 2 — Responses

- **C1 and C2 (the PLAN text):** recorded in PLAN Task 28c Part E's
  decision-71 entry. That covers the raw-identifier differences, the
  limit of the corpus comparison, the two mutation qualifications and the
  size outcome.
- **C2's isolating fixture, and the region enum:** queued for the same
  helper, after the test-directory leak fix.
