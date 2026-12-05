# GPT-6 Astra review P65: Task 20b Part 1, P64 fixes

- **Review:** GPT-6 Astra, round P65 (2026-10-28), of the P64 fixes to
  Task 20b Part 1 (exploration backend), commit `60c4b25`
  (`git diff bcd3704..60c4b25`), in its own worktree.
- **Verdict:** changes requested: 3 Medium (C1–C3), 1 Low (C4).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths and line breaks
are written as backslashes.

---

## Part 1 — Review text (P65)

> **CHANGES REQUESTED**
>
> 1. **P65-C1 — Medium — `update-desk/crates/ud-adapters/src/explore.rs:964–970`: duplicate JSON keys bypass filtering.**\
>    For `{"p":"/home/u/.netrc","p":"ok"}`, parsing into `Value` retains only the last value. Pruning sees no denied path, then returns the **original line**, exposing the discarded value.
>
>    **Fix:** reject duplicate keys, inspect every member during deserialization, or always serialize the inspected/pruned value instead of returning the original JSON. Add duplicate-key fixtures, including escaped-equivalent keys.
>
> 2. **P65-C2 — Medium — `update-desk/crates/ud-adapters/src/explore.rs:1035–1048`: equivalent path spellings evade multi-component patterns.**\
>    Splitting literally on `/` misses `/etc//ssh/sshd_config` and `/etc/./ssh/sshd_config`, although both name files beneath denylisted `etc/ssh`. Shell-escaped diagnostic output such as `/Users/demo/Library/Application\ Support/Google` also passes: JSON decoding preserves the backslash before the space.
>
>    **Fix:** conservatively inspect normalized candidate components, handling repeated separators and `.` without joining unrelated diagnostic text. Inspect common shell-escaped representations as additional candidates. Add these fixtures alongside ordinary quoted and relative paths.
>
> 3. **P65-C3 — Medium — `update-desk/crates/ud-adapters/src/explore.rs:1034,1071`: lowercasing before applying `NAME_MAX` loses valid filenames.**\
>    `/srv/` followed by 90 copies of `İ` and `.pem` passes. The original filename occupies **184 bytes**, but lowercasing expands it to **274 bytes**. The first-255-byte window excludes `.pem`; because this is the terminal segment, the suffix-oriented check does not run. Filesystem-path denylisting and output filtering consequently disagree.
>
>    **Fix:** apply filesystem length reasoning to original components and preserve their complete lowercase expansion, or fail closed when normalization exceeds the matching window. Add terminal and intermediate Unicode-name fixtures.
>
> 4. **P65-C4 — Low — `update-desk/crates/ud-adapters/src/explore.rs:961–1006`: exhausted-budget behavior contradicts the documented policy.**\
>    After `work_left` reaches zero, subsequent JSON lines are still parsed and traversed. Arrays containing only numbers, booleans, nulls or empty containers can be returned unchanged because those branches never check the budget. Thus remaining lines are neither universally dropped nor left unexamined.
>
>    **Fix:** check exhaustion before parsing each line and after charging its size; omit that line when exhausted. Test an exhausting line followed by numeric/container-only JSON in both stdout and stderr.
>
> Judgement on points 1–6:
>
> 1. **Text matching:** ordinary punctuation, quotes, case conversion, relative `.ssh/config`, and strict JSON escapes are substantially improved. C2 and C3 show that the filter is still insufficiently conservative.
>
> 2. **Work bounds:** the automaton removes exponential glob backtracking, and segment matching is linear in output size for a fixed denylist, with pattern-dependent cost. Dropping output upon exhaustion is acceptable for discovery. C4 must align implementation with that policy; the counter is not currently a hard bound on all parsing and allocation work.
>
> 3. **JSON pruning:** denied keys and direct object members correctly invalidate their containing object. Nested arrays remove offending entries while retaining sanitized containers. Recursion-limit failures fall back to text matching, inheriting its limitations. C1 defeats the otherwise useful structured inspection.
>
> 4. **Settlement:** normal returns, operation errors, retirement observed before finalization, cancellation, and ordinary unwinding reach one settlement attempt. Bypassing `mutate` is narrowly limited to refund/audit work for an existing reservation; I found no new assistant authorization path. However, “settled exactly once however its call ends” is stronger than the implementation: `finish` disarms before a fallible transaction, and `Drop` ignores settlement errors. Database failure or process abort can leave an unsettled reservation. Qualify the guarantee or add durable recovery if unconditional settlement is required.
>
> 5. **Reservation concurrency:** the transaction is sound across connections: its first statement is a write, so concurrent writers serialize before deciding which call ends the session. The terminal log and transition commit together. The supplied concurrency test shares one `Store` connection, so it does not independently test this multi-connection behavior. DESIGN’s refusal-logging distinctions are now accurate; settlement and output-budget wording retain the qualifications above.
>
> 6. **Evidence and acceptance:** the new tests substantiate the targeted P64 examples, cancellation, retirement, and single terminal logging. They miss the cases identified here. The response matrix overstates complete resolution of filtering and exhaustion behavior. **Part 1 should not yet be accepted.**
>
> **Verification:** Read-only review at `60c4b25727c52fba7556117e43d35918987ef0e7`, covering the scoped diff, requirements, implementation, tests, lifecycle/store helpers, and documentation. In-memory Python reproductions confirmed the text-matcher failures and illustrated duplicate-key information loss. `git diff --check bcd3704..60c4b25` passed; the worktree was clean. Cargo was unavailable, so I did not independently rerun Rust tests, clippy, mutations or the offline test. No files were modified, network requests made, or prohibited directories read.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P65-C1 | A key given twice hid a value | What is shown for a JSON line is now the inspected value, serialized again, never the line. A value the parser discarded for a repeated key, written plainly or escaped, is never shown. | `listing_and_command_output_omit_denylisted_paths`: `{"p":"/home/u/.netrc","p":"ok"}` and `{"p":"/home/u/.netrc","p":"ok"}` both come back as `{"p":"ok"}`; `{"p":"ok","p":"/home/u/.netrc"}` is dropped. | Resolved |
| P65-C2 | Other spellings of a path passed | Empty and `.` segments are skipped before matching, as path resolution skips them, so `/etc//ssh` and `/etc/./ssh` match `etc/ssh`. Text is also checked with JSON escapes decoded and then shell escapes removed (each backslash dropped, the next character kept). Decoding keeps a backslash that is not a JSON escape, so `\ ` survives to the shell pass. | The same test: `/etc//ssh/sshd_config`, `/etc/./ssh/sshd_config` and `ls: /Users/demo/Library/Application\ Support/Google: denied` are dropped. | Resolved |
| P65-C3 | Lower-casing pushed a name out of its window | Each segment's windows (its first and last 255 bytes, and whether it fits in 255) are cut from the text as written, then lower-cased, so a lengthening case mapping cannot push a name out. A window cut short counts as a name boundary, so matching errs towards dropping there. | The same test: `/srv/` followed by 90 `İ` and `.pem`, as the last component and followed by `/x`. Both are dropped. | Resolved |
| P65-C4 | JSON was still shown past the bound | `line` omits every line once the bound is reached. It checks before parsing and again after inspecting a JSON line, so the line that reaches the bound goes too. | `long_adversarial_output_matched_in_bounded_time`: after a line that reaches the bound, `[1,2,[]]` and `plain` in stdout and `[true,null,{}]` and `{}` in stderr are all dropped. Unit test `nothing_shown_past_the_work_bound`: these and a JSON line that itself reaches the bound. | Resolved |
| Point 4 | "Exactly once" was too strong | The `Reserved` comment and DESIGN now say settlement is attempted once. If that transaction fails, or the process ends first, the reservation stays spent and unlogged, still bounded by the session's budget and expiry. Durable recovery is not added. | — | Qualified |
| Point 5 | The concurrency test shares one connection | A state directory is opened by one `Store` at a time (`instance.lock`), and a `Store` has one connection, so concurrent reservations from separate connections cannot occur. The transaction would still serialize them, as you note. | — | Noted |

`astra-p64.md` has a "Corrected in P65" note after its matrix.

**Corrected in P66** ([astra-p66.md](astra-p66.md)). Two statements here
were wrong.
- *Point 5:* `Store::connection()` opens further connections to the same
  database. The instance lock keeps a second application out; it does not
  limit a `Store` to one connection.
- *The mutation note below:* the raw shell pass was not redundant. JSON
  decoding reads `.\netrc` as a newline, which no later shell pass can
  undo. The survivor showed a missing fixture, not an equivalence.

**Mutation checks.** Each was run against the changed code, one at a time.
- **Totals:** 54 mutations: the 47 from P64 (four re-anchored) and 7 new
  ones. 52 were detected on the first run. Two survived:
  - *Shell escapes not removed* removed a separate shell pass over the
    raw text. That pass was redundant: the decoded text's shell pass
    catches the same lines. It was dropped, the mutation now removes the
    remaining pass, and it is detected.
  - *Bound not checked before a line* is equivalent in output. Past the
    bound, text matching already fails closed and JSON lines are checked
    after parsing. The check stays because it spares parsing a line once
    the bound is spent.
- **Mutations added for P65:**
  - *original JSON line shown*;
  - *empty segments kept*;
  - *dot segments kept*;
  - *shell escapes not removed*;
  - *lower-cased before the cut*;
  - *bound not checked before a line*;
  - *bound not checked after JSON*.

**Verification.** On the build host: `cargo test --workspace`: 876
passed, 12 ignored; clippy with `-D warnings` clean; `cargo fmt --check` and
`git diff --check` clean. `explore_entries_succeed_offline` passed inside
`unshare -rn` with loopback only. The extension and the session were not
changed, so the real-Pi tests were not rerun.
