# GPT-6 Astra review P100: re-review of the P99 fix

- **Review:** GPT-6 Astra, round P100 (2026-10-29), in its own worktree,
  of `git diff 23db6ea..193f133`, the response to P99
  ([astra-p99.md](astra-p99.md)).
- **Verdict:** **changes required**: one Low finding. When the remaining
  budget equalled the directory's own cap, a listing did not stop as
  DESIGN said. No implementation defect was found otherwise, and no
  private detail. The reviewer did not build or run the tests. The owner
  choices Q1 to Q6 were not judged.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that line breaks are
written as backslashes.

---

## Part 1 — Review text (P100)

> **CHANGES REQUIRED**
>
> 1. **P100-C1 — Low — `update-desk/docs/DESIGN.md:701–704`: the stopping guarantee still omits the equal-limit case.**
>
>    The implementation sets `exhausted` only when `over && room < caps.per_dir` (`ops.rs:388`). When the remaining budget equals the per-directory cap, an overflow probe produces `Problem::Capped`, but traversal can continue despite the budget reaching zero.
>
>    For example, enumerate three empty child directories with `total_cap = per_dir_cap = 2` and depth 1. The parent reads three names, including its probe, then lists and opens the two admitted directories. Neither empty child produces another probe. The result has a parent `Problem::Capped` mark, while `Listing.capped` remains false. Thus a probe encountering an exhausted budget does not invariably stop traversal as DESIGN now promises.
>
>    **Fix:** qualify the stopping rule with the implementation’s strictly-smaller-budget condition. Describe equal limits as a per-directory cap mark with possible continued traversal under the exhausted shared budget. Align the P99 response summary and add an equal-limit regression. No traversal change is necessary to preserve bounded work.
>
> **P99-C1 is partially resolved.** Both requested eight/nine-name cases now count reads directly for both walks and assert the expected entries, diagnostics and bound. PLAN accurately describes that instrumentation. The P98 correction acknowledges the probe and discarded ancestor names, although it retains the earlier contradictory “nothing more is scanned or entered” sentence; replace that sentence with the qualified rule above. Its correction references dated P99 rather than containing an explicit correction date.
>
> No additional implementation defect was found:
>
> - `Step::NameRead` runs after dot-name filtering and **before** the budget decision, including overflow probes and invalid UTF-8 names.
> - No affected exhaustive match was found in the workspace. The helper uses `serve_json` → `serve` with a no-op hook; the variant does not change the wire protocol.
> - No private material was found in the diff. `git diff --check 23db6ea..193f133` passed.
>
> Task 21d is **not yet accepted overall** because the documentation finding remains. Foreign-owner staging verification, macOS builds, real-SSH helper integration and release packaging remain deferred to VM stage A and the release.
>
> No builds or tests were run. The reported 1,109 passing tests, 13 ignored tests and clean clippy remain author claims. Q1–Q6 were neither selected nor endorsed.
>
> **This review was read-only with no network requests. No files were created, edited or committed.**

---

## Part 2 — Response matrix

| # | Finding | Response | Status |
|---|---|---|---|
| P100-C1 | With the remaining budget equal to the directory's cap, a probe marked the directory but the listing went on | Agreed. Rather than documenting the exception, the code now follows one rule. A probe past the directory's own cap marks the directory, as before. A probe that finds the shared budget used up caps the listing and stops it, whether or not the cap was also reached. `budget_equal_to_the_directory_cap_stops_the_listing` has three empty subdirectories under a total and cap of 2, with both walks. It reads 3 names in the parent, enters none of the subdirectories, lists two entries, and returns one `Capped` mark with the listing capped. DESIGN 3.7.0 states the rule. The P98 response row now gives the rule, with the date of its correction and the sentence it replaces. The P99 response row notes this case. | Resolved |

**Mutation notes.** `ud-read` `ops.rs` (the stopping rule) and
`tests/contract.rs`; DESIGN 3.7.0; PLAN Task 21d; the P98 and P99
records' response rows.

**Verification.** `cargo fmt` is clean. Clippy passes with
`--workspace --all-targets --locked -- -D warnings`. The full test run
is 1110 Rust tests passing, 13 ignored. `git diff --check` passes. The
new text was searched for private hostnames, addresses, paths, account
names and catalog identifiers, and none was found.
