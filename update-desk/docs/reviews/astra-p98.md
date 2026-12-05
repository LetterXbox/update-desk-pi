# GPT-6 Astra review P98: re-review of the Task 21d code fixes

- **Review:** GPT-6 Astra, round P98 (2026-10-29), in its own worktree,
  of `git diff 98a38db..7e14cf0`, the responses to P97
  ([astra-p97.md](astra-p97.md)).
- **Verdict:** **changes required**: one Medium and one Low finding.
  P97-C1, C2, C4 and C5 were judged resolved; C3 not fully. The shell
  scripts were found portable, with no further blocker. No private
  detail was found. The reviewer did not build or run the tests. The
  owner choices Q1 to Q6 were not judged.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths and line breaks
are written as backslashes.

---

## Part 1 — Review text (P98)

> **CHANGES REQUIRED**
>
> Reviewed `98a38db..7e14cf0`. The remaining blocker is aggregate enumeration work; there is also a documentation overstatement.
>
> | P97 finding | Judgment | Reason |
> |---|---|---|
> | C1 — Helper ancestry | **Resolved by inspection** | Staging establishes trusted ancestry; every helper execution rechecks it. Under the stated root/helper-account trust model, another account cannot substitute an accepted subtree. Foreign-owner and macOS execution remain unverified. |
> | C2 — Response bound | **Resolved** | Operation-count validation makes the initial subtraction safe. Each result receives at least 32 bytes, enough for the current error encodings and separator. `within()` falls back to `TooLarge`; the full-batch test checks serialized size and alignment with both walks. |
> | C3 — Enumeration bounds | **Not fully resolved** | Per-directory scanning, name allocation and partial diagnostics are bounded. However, rejected names and failed stats still do not consume a shared traversal budget. See P98-C1. |
> | C4 — Metadata cap | **Resolved for the original listing requirement** | Inventory and per-record readers use aggregate limits for each metadata listing. Both `select()` and `judge()` reject incomplete listings. The revised documentation promises more than this implementation provides; see P98-C2. |
> | C5 — Coverage claims | **Resolved** | Tests now exercise caps and response budgets with both walks. Foreign ownership, ENOSYS dispatch, macOS builds and real-SSH integration are explicitly deferred. |
>
> 1. **P98-C1 — Medium — `update-desk/crates/ud-read/src/ops.rs:334`: the aggregate scan budget still counts successful results rather than encountered names.**
>
>    `left` derives from `out.entries.len()`, while `met` resets for every directory. Invalid UTF-8 names and failed `fstatat()` calls consume no shared budget. Setting `out.capped` also does not stop traversal.
>
>    For example, with `total_cap = per_dir_cap = 10`, two child directories containing eight invalid names each cause 18 names to be processed, while only two entries are returned. Neither child exceeds its calculated room, so `capped` can remain false. Larger trees amplify this into approximately quadratic scanning relative to the nominal total cap, despite the bounded diagnostic vector.
>
>    **Fix:** maintain a shared encountered-name budget across recursion, including invalid names and failed stats. Account for names already collected in ancestor frames, stop further scanning when that budget is exhausted, and mark the listing capped when work is omitted. Add a multi-directory regression for both walks that measures scan work, rather than only returned entries. Align DESIGN 3.7.0’s “caps count every name” claim with that behavior.
>
> 2. **P98-C2 — Low — `update-desk/docs/DESIGN.md:898`: the metadata limit is described as covering the entire subtree.**
>
>    “`.metadata`, with everything beneath it” promises one shared 1,000-entry limit. The implementation enumerates `.metadata` at depth 1, then gives the selected `Casks` directory a separate 1,000-entry allowance. Deeper contents elsewhere are not counted. A subtree exceeding 1,000 entries can therefore still be accepted.
>
>    **Fix:** describe the actual per-listing limits and traversal depths. The original P97-C4 requirement does not require expanding traversal into the entire subtree.
>
> The shell review found no additional blocker: the new `find` predicates require no GNU-only syntax; conditional failures interact correctly with `set -e`; slash-only `IFS` and disabled globbing preserve spaces and wildcard characters; helper functions do not clobber the caller’s path. Symlinked HOME components are rejected. All inspected staged-helper execution paths use the wrapper after hash verification. This is source inspection, not macOS execution evidence.
>
> PLAN’s platform and integration qualifications are appropriate. The backpressure test establishes timeout return, not independently verified descendant termination. The fingerprint test checks canonical probe-spec changes, supported by the existing hashing/check path.
>
> No private material was found in the diff. `git diff --check` passed; `7e14cf0` contains only formatting changes. The reported **1,108 passing tests, 13 ignored tests and clean Clippy remain author claims**. I did not build or run tests, or select or endorse Q1–Q6.
>
> **This review was read-only with no network requests. No files were created, edited or committed.**

---

## Part 2 — Response matrix

| # | Finding | Response | Status |
|---|---|---|---|
| P98-C1 | The scan budget counted returned entries, not names met, and was not shared across directories | Agreed. A listing now has one budget, the request's total, shared by every directory in it through the recursion. Every name met takes one from it, whether or not the name is valid UTF-8 and whether or not its `fstatat` works. A directory is scanned only as far as the smaller of its own cap and what is left. Each directory opened is read one name past what is left, as a probe. When a probe finds the budget used up, the listing is capped and stops, and names met earlier in the directories above and not yet visited are dropped. `scan_budget_shared_across_directories` has two subdirectories of eight names that are not UTF-8 each, under a total of 10, with both walks. The first uses up the budget and the listing is capped. (Corrected on 2026-10-29 after P99-C1 and P100-C1. The first version of this row said nothing more was scanned once the budget was used up, which missed the probe. See [astra-p99.md](astra-p99.md) and [astra-p100.md](astra-p100.md).) DESIGN 3.7.0 now describes this budget. One existing assertion was corrected: after a listing is cut for the response bound, the next operation is guaranteed only room for a failure, so it is answered or reads `too_large`, in its place. | Resolved |
| P98-C2 | DESIGN said the metadata cap covered the whole subtree | Agreed. DESIGN 3.7.1 now gives the actual listings. `.metadata` is listed two levels deep and the selected `Casks` directory one level, each held to 1,000 entries in all. | Resolved |
| Note | The backpressure test shows the timeout returns, not that descendants are killed | Agreed. The test's claim is the timeout. Killing the process group is the existing runner's, unchanged here. | Noted |

**Mutation notes.** `ud-read` `ops.rs` (shared scan budget, no descent
once it is used up) and `tests/contract.rs`; DESIGN 3.7.0 and 3.7.1;
PLAN Task 21d.

**Verification.** `cargo fmt` is clean. Clippy passes with
`--workspace --all-targets --locked -- -D warnings`. The whole workspace
passes but for one assertion, corrected as described; `ud-read` then
passes 16 of 16 contract tests twice. `git diff --check` passes. The new
text was searched for private hostnames, addresses, paths, account names
and catalog identifiers, and none was found.
