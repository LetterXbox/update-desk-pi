# GPT-6 Astra review P99: re-review of the P98 fixes

- **Review:** GPT-6 Astra, round P99 (2026-10-29), in its own worktree,
  of `git diff 7e14cf0..23db6ea`, the responses to P98
  ([astra-p98.md](astra-p98.md)).
- **Verdict:** **changes required**: one Low finding about wording and
  test comments. P98-C1 was judged resolved in the implementation, with
  enumeration now bounded, and P98-C2 resolved. The relaxed response
  assertion was judged to match DESIGN 3.7.0. No private detail was
  found. The reviewer did not build or run the tests. The owner choices
  Q1 to Q6 were not judged.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that line breaks are
written as backslashes.

---

## Part 1 — Review text (P99)

> **CHANGES REQUIRED** — the aggregate-work defect is fixed, but the new documentation and test comments overstate the stopping behavior.
>
> Reviewed `git diff 7e14cf0..23db6ea`.
>
> | Finding | Judgment | Reason |
> |---|---|---|
> | P98-C1 | **Resolved in implementation** | The shared budget charges names before UTF-8 validation or `fstatat`, including names buffered in ancestor frames. Aggregate enumeration is now bounded. The regression catches the original example, but does not measure scan work directly. |
> | P98-C2 | **Resolved** | DESIGN now correctly describes separate 1,000-entry listings: `.metadata` at depth 1 and selected `Casks` at depth 0. |
>
> Budget and control-flow checks:
>
> - Subtraction cannot underflow: scanning admits at most `room = min(per_dir_cap, budget)` names, and recursion starts afterward.
> - Non-dot entries inspected are bounded by **total cap + one overflow probe per scanned directory**. Dot entries and iterator termination add constant work per directory. This is a bound on application-level enumeration, not exact kernel read-ahead.
> - A per-directory overflow produces `Problem::Capped`; a strictly smaller remaining-budget overflow sets listing-wide `capped` and returns `false`. When both limits coincide, the per-directory mark still makes the result incomplete, and the shared counter prevents renewed bulk scanning.
> - The `entries.len() >= total` guard remains safe. With every buffered name already charged, successful entries cannot exceed the total; this guard is effectively redundant.
> - `mark()` exceeding its diagnostic cap sets `capped` without stopping traversal. That does not undermine the independent scan budget.
> - A recursive `false` stops callers immediately, including processing their remaining buffered names.
>
> 1. **P99-C1 — Low — `update-desk/docs/DESIGN.md:699`; `update-desk/crates/ud-read/tests/contract.rs:677,709`: the new stopping guarantees are inaccurate.**
>
>    In the new test, the root charges two names and `a` charges its eight invalid names. Because `a` reaches EOF exactly, `over` remains false and it returns `true`. The caller then opens `b`; its zero-room scan retrieves the first non-dot entry before setting `over`. Thus **`b` is scanned for an overflow probe**, contrary to the comments and response matrix.
>
>    The promise that previously met names “are listed” is also too broad. Give `a` nine invalid names instead: its overflow returns `false`, and the caller discards its already-buffered `b` without statting or listing it. The result is correctly marked capped, so this is not an unsafe completeness result.
>
>    **Fix:** describe the actual bounded lookahead and early-return behavior in DESIGN and the response record; correct the test comments. Add scan-count instrumentation/assertions for both walks so the regression verifies the intended **total-plus-per-directory-overhead** bound directly. There is no need to prohibit bounded overflow probes.
>
> The relaxed response assertion is justified by DESIGN 3.7.0: subsequent operations retain their result positions and room for a failure, not guaranteed room for a successful stat result. Accepting either `Entry` or `TooLarge` matches that contract.
>
> No private material was found in the diff. `git diff --check 7e14cf0..23db6ea` passed. No builds or tests were run; the reported Clippy and test results remain author claims. Q1–Q6 were neither selected nor endorsed.
>
> **This review was read-only with no network requests. No files were created, edited, or committed.**

---

## Part 2 — Response matrix

| # | Finding | Response | Status |
|---|---|---|---|
| P99-C1 | DESIGN, the test's comments and the P98 response overstated how a listing stops: the next directory is still read once, and names met above are dropped when the budget runs out inside a directory | Agreed. DESIGN 3.7.0 now says that each directory is read one name past what is left, as a probe. A listing therefore reads at most its total plus one name per directory it opens. When a probe finds the budget used up, the listing is capped and stops, and names met earlier in the directories above it and not yet visited are dropped. P100-C1 found that this did not yet hold when the remaining budget equalled the directory's cap; the code now stops in that case too (see [astra-p100.md](astra-p100.md)). The P98 response row carries a dated correction. A test hook, `Step::NameRead`, reports each name read. `scan_budget_shared_across_directories` now counts the names read in each directory, with both walks, in both of the cases P99 describes. With eight names in `a`, it reads 2 in `top`, 8 in `a`, and 1 probe in `b`; two entries are listed and the listing is capped. With nine names in `a`, it reads 2 and 9, and `b` is never opened; one entry is listed and the listing is capped. Both cases also check the bound of the total plus three. | Resolved |

**Mutation notes.** `ud-read` `ops.rs` (the `NameRead` hook, called
once for every name read) and `tests/contract.rs`; DESIGN 3.7.0;
PLAN Task 21d; the P98 record's response row.

**Verification.** `cargo fmt` is clean. Clippy passes with
`--workspace --all-targets --locked -- -D warnings`. 1109 Rust tests
pass, and 13 are ignored. `git diff --check` passes. The new text was
searched for private hostnames, addresses, paths, account names and
catalog identifiers, and none was found.
