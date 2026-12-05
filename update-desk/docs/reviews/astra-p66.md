# GPT-6 Astra review P66: Task 20b Part 1, P65 fixes

- **Review:** GPT-6 Astra, round P66 (2026-10-28), of the P65 fixes to
  Task 20b Part 1 (exploration backend), commit `752bbf0`
  (`git diff 60c4b25..752bbf0`), in its own worktree.
- **Verdict:** changes requested: 1 Medium (C1), 1 Low (C2).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths and line breaks
are written as backslashes.

---

## Part 1 — Review text (P66)

> **CHANGES REQUESTED**
>
> 1. **P66-C1 — Medium — `update-desk/crates/ud-adapters/src/explore.rs:1038–1040`: JSON decoding loses some shell-escaped candidates.**\
>    For the literal text `/home/u/.\netrc`—one backslash before `n`—shell unescaping produces `/home/u/.netrc`. The current pipeline instead JSON-decodes `\n` into a newline, leaving neither the original nor the decoded candidate matching `.netrc`. The subsequent shell pass cannot recover it.
>
>    Consequently, the claim in `docs/reviews/astra-p65.md:73–76` that the raw shell pass was redundant is false. The surviving mutation established a fixture gap, not equivalence.
>
>    **Fix:** inspect `shell_unescaped(text)` independently, in addition to the existing candidates, using the same work budget. Add a fixture for this collision between JSON and shell escape semantics and correct the mutation explanation. This is a narrow correction to the implemented escape policy; it does not require a general shell parser.
>
> 2. **P66-C2 — Low — `update-desk/docs/reviews/astra-p65.md:66`: the single-connection justification contradicts the store API.**\
>    `Store::connection()` (`crates/ud-store/src/lib.rs:335`) explicitly opens another database connection while sharing the instance lock. The lock prevents independently opening another application instance; it does not establish one connection per state directory.
>
>    **Fix:** acknowledge that additional connections are supported and retain the narrower statement that the supplied concurrency test exercises one connection. A test using `Store::connection()` would strengthen the evidence. The reservation transaction itself still appears sound: its initial write serializes competing writers, and the terminal transition and log commit together.
>
> Judgement on points 1–5:
>
> 1. **Re-serialization:** P65-C1 is resolved. Discarded duplicate values cannot reappear, and surviving keys and strings pass through inspection. Serialization does not introduce new path-bearing values. It can reorder keys, normalize escaping and whitespace, and change number representations; sufficiently large numbers can lose precision through floating-point representation. These changes are acceptable for the registered discovery formats, whose relevant package fields are strings. Invalid, excessively nested, or otherwise unparseable JSON falls back to text filtering; it does not receive structured-pruning guarantees.
>
> 2. **Path spellings:** skipping empty and `.` components is conservative and fixes the reported examples. The shell pass fixes escaped spaces, but C1 remains. Other spellings, such as `/etc/subdir/../ssh`, embedded shell quotes, and hexadecimal/octal escapes, can still evade matching. Ordinary `~/.ssh/config` already matches without expanding `~`. I would not require general shell expansion or filesystem resolution for these two fixed programs: neither normally emits arbitrary shell expressions. Documenting that boundary is preferable to suggesting complete path equivalence. The independently advertised shell-unescape operation should nevertheless inspect the raw candidate correctly.
>
> 3. **Unicode and work:** P65-C3 is resolved. Whole components retain their complete lowercase expansion; first and last components use windows selected before expansion; middle components use the original byte length for eligibility. Treating cut edges as boundaries is conservative. Matching charges use expanded window lengths. The counter remains a matching-work budget, not a strict ceiling on parsing, splitting, allocation, or processing the line that exhausts it; the transport input limit supplies an additional bound.
>
> 4. **Exhaustion:** P65-C4 is resolved. Subsequent lines are rejected before parsing, including across stdout and stderr, and JSON that exhausts the budget is omitted. The pre-parse mutation is output-equivalent but not work-equivalent, as the report now explains.
>
> 5. **Settlement and acceptance:** the qualified settlement statement accurately describes the implementation: one attempt on normal completion or cancellation, with no durable recovery after transaction failure or process termination. No new authorization path was introduced. **Part 1 should await C1’s correction.** C2 is an evidence/documentation correction, not a demonstrated reservation race.
>
> **Verification:** Reviewed `60c4b25..752bbf0` at `752bbf0b4a91d918b735b3762b920d01d4bcd70a`, including requirements, revised documentation, tests, registry contracts, and settlement/store helpers. In-memory Python checks confirmed the escape-candidate difference and Unicode byte expansion. `git diff --check` passed; the worktree was clean. Cargo was unavailable; the reported 876 tests, clippy, offline run, and mutation totals were not independently rerun. No files were modified, network requests made, or prohibited directories read.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P66-C1 | JSON decoding lost a shell reading | The shell reading of the text is checked on its own again, beside the JSON reading and the JSON-then-shell reading, all under the same work budget. `astra-p65.md` has a "Corrected in P66" note withdrawing the redundancy claim. DESIGN 7.8 now states what is not resolved: `..` segments, shell quoting and expansion, and octal or hexadecimal escapes. | `listing_and_command_output_omit_denylisted_paths`: `cat: /home/u/.\netrc: denied`, which only the shell reading names; and a line with `/` separators and `Application\ Support`, which only the JSON-then-shell reading names. | Resolved |
| P66-C2 | The single-connection claim was wrong | Corrected in `astra-p65.md`: `Store::connection()` opens further connections. `reserve_discovery` now begins its transaction `IMMEDIATE`, so it takes the write lock first. | `reservations_on_separate_connections_cannot_overspend`: 32 threads on 8 connections give 5 granted, 1 ended, 26 inactive and one log entry. | Resolved |

**On the other remarks:** the work counter bounds matching. Splitting,
parsing and allocation are bounded by the transport's 1 MiB input limit.
DESIGN says "its work is linear in the output … and bounded", where the
bound is the matching budget.

**Mutation checks.** Each was run against the changed code, one at a time.
- **Totals:** 56 mutations: the 54 from P65 and two new ones.
- **Survivors fixed:** after the raw shell pass returned, *shell escapes
  not removed* (the JSON-then-shell reading) survived until the
  `/`-and-`\ ` line was added; it is now detected.
- **Survivors that are equivalent:**
  - *Bound not checked before a line* is equivalent in output, as in P65:
    it spares parsing, not output.
  - *Deferred reservation* is equivalent: the transaction's first
    statement is a write, which takes the write lock either way.
    `IMMEDIATE` states that intent.
- **Mutations added for P66:**
  - *raw shell pass removed*;
  - *deferred reservation*.

**Verification.** On the build host: `cargo test --workspace`: 877
passed, 12 ignored; clippy with `-D warnings` clean; `cargo fmt --check` and
`git diff --check` clean. `explore_entries_succeed_offline` passed inside
`unshare -rn` with loopback only. The extension and the session were not
changed, so the real-Pi tests were not rerun.
