# GPT-6 Astra review P97: code review of Task 21d

- **Review:** GPT-6 Astra, round P97 (2026-10-29), in its own worktree,
  of the Task 21d code, `git diff 8362061..98a38db`, with the thirteen
  deviations disclosed in the brief.
- **Verdict:** **changes required**: one High, three Medium and one Low
  finding. Eight disclosed deviations were judged acceptable; five need
  a change or are incomplete, answered below. No private detail was
  found. The reviewer did not build or run the tests. The owner choices
  Q1 to Q6 were not judged.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths and line breaks
are written as backslashes.

---

## Part 1 — Review text (P97)

> **CHANGES REQUIRED**
>
> Reviewed `8362061..98a38db` against DESIGN 3.7.0–3.7.1, PLAN Task 21d, and the P94/P96 records. I neither selected nor endorsed Q1–Q6.
>
> 1. **P97-C1 — High — `update-desk/crates/ud-adapters/src/helper.rs:200`: unchecked staging ancestor permits other-account substitution.**
>
>    `.cache` can be a symlink or a directory writable by another account. Private, owner-held directories beneath it do not prevent that account from renaming the entire `update-desk` entry and substituting another tree. Substitution between hash verification and execution can therefore execute different bytes. This exceeds the disclosed residual of interference by the helper account itself.
>
>    **Fix:** establish trusted ancestry before staging: reject unsafe `.cache` ownership, permissions and symlinks, and ensure its ancestors cannot redirect the path. Preserve that trust assumption for subsequent uses. Add tests for writable/foreign ancestors and symlinked `.cache`, including refusal without writes to the redirected destination.
>
> 2. **P97-C2 — Medium — `update-desk/crates/ud-read/src/lib.rs:321,366`: the response can exceed 4 MiB.**
>
>    The budget reserves only 256 bytes, regardless of operation count. Once exhausted, `within()` continues returning serialized `too_large` results while its budget remains zero. A large result followed by thousands of operations can exceed both the advertised response budget and the transport’s additional 64 KiB allowance, losing the entire response.
>
>    **Fix:** reserve envelope, separators and a minimal error result for every remaining operation before allocating result space. Check the complete serialized response against the limit. Test a near-budget listing/extraction followed by the maximum operation count, preserving result alignment.
>
> 3. **P97-C3 — Medium — `update-desk/crates/ud-read/src/ops.rs:338–365`; `src/lib.rs:408`: enumeration work and allocation escape the caps.**
>
>    Non-UTF-8 names append `BadName` and continue without consuming the per-directory cap. A directory of such names is scanned completely and produces an unbounded partial-results vector. Separately, `per_dir_cap` has no fixed upper bound, and names are collected before the total cap is consulted: even `total_cap = 1` can collect an enormous directory.
>
>    **Fix:** count every encountered entry toward bounded scan work, including invalid names and failed stats; bound partial diagnostics; constrain name collection by fixed limits and the remaining traversal budget. Test invalid-byte filenames, excessive `per_dir_cap`, and small total caps against large directories.
>
> 4. **P97-C4 — Medium — `update-desk/crates/ud-adapters/src/brew.rs:307,808`: the documented metadata limit is not enforced.**
>
>    `METADATA_MAX = 1000` becomes a **per-directory** cap, while `total_cap` stays 100,000. For example, two version directories containing 600 timestamps each exceed the promised 1,000-entry `.metadata` limit without becoming capped or uncertain.
>
>    **Fix:** give metadata enumeration an explicit aggregate limit of 1,000, shared by inventory and per-record readers. Test a nested tree exceeding that aggregate while every individual directory remains below its cap.
>
> 5. **P97-C5 — Low — `update-desk/crates/ud-adapters/tests/helper.rs:231`; `update-desk/docs/PLAN.md:2434`: coverage claims exceed the assertions.**
>
>    `staging_refuses_a_linked_or_foreign_helper_directory` tests only a symlink at `update-desk`; it never tests foreign ownership. PLAN also says the read-contract tests run with both walks, but cap and response-budget tests use only `Walk::Native`.
>
>    **Fix:** add the missing cases or narrow the claims and test names. Keep platform compilation and actual staged-binary integration explicitly outstanding.
>
> The real-filesystem tests meaningfully cover descriptor-based swaps, symlink refusal, FIFO refusal, hard links, receipt validation and conservative ownership. The following properties are not established by the current tests:
>
> - Foreign-owner staging refusal.
> - The complete response bound across a maximum-size operation batch.
> - Bounded enumeration with invalid names and oversized per-directory limits.
> - The aggregate metadata cap.
> - Actual `ENOSYS` fallback dispatch; selecting `PerComponent` tests the fallback implementation, not that branch.
> - Stdin backpressure timing out and killing descendants; existing timeout tests do not exercise the new input-feeding path.
> - An actual helper binary staged and invoked through real SSH, or macOS compilation/execution.
> - Homebrew-specific fingerprint invalidation: the new template test checks rendering and round-trip serialization, not changes to `probe_rev`.
>
> I found no additional blocker in quoting, receipt selection, batching/result alignment, or the inspected runner/web/assistant integration. `Rendered::FileRead` includes reader, root, target and contract in fingerprint construction. The new readers remain `metadata_only` and are excluded from plan verification probes.
>
> | # | Judgment | Reason |
> |---|---|---|
> | 1 | **Needs change** | Stdin and the truncation policy are acceptable; response and enumeration limits need C2/C3. |
> | 2 | Acceptable as built | Fixed build/hash semantics are coherent; incompatible operations must fail closed. |
> | 3 | Acceptable as built | Fixed `uname -s -m` belongs to the explicit staging action. |
> | 4 | Acceptable as built | Registry-scoped `shasum` and revision increment are appropriate; macOS execution remains unverified. |
> | 5 | **Needs change** | Explicit owner staging is appropriate, but unchecked ancestry violates the private-directory assumption—C1. |
> | 6 | **Needs change in its security qualification** | Two runs and batching are acceptable. The stated TOCTOU residual is acceptable only after C1 excludes other-account substitution. |
> | 7 | Acceptable as built | Local Linux versus staged-helper routing follows the disclosed architecture. |
> | 8 | Acceptable as built | Discovery roots are restricted; owner-entered record roots are separately validated. |
> | 9 | Acceptable as built | Suggestions without readers avoid inventing installed-version evidence. |
> | 10 | **Needs change for the metadata cap** | The listed interpretation choices are consistent with the amended design; the aggregate cap is not implemented—C4. |
> | 11 | Acceptable as unit-test decomposition | Stand-in staging plus real-binary protocol tests provide useful separate evidence, but do not establish end-to-end staged-binary operation. |
> | 12 | **Incomplete delivery/verification** | Document the glibc requirement and finish platform builds and packaging before claiming shipped multi-platform helpers. Linux source review does not establish macOS support. |
> | 13 | Acceptable scoped deferral | Remote exploration fails closed and the refusal text is accurate; remote exploration remains undelivered. |
>
> No concrete private hostname, LAN address, account identity, deployment header, secret path, credential, catalog identifier or operational count was found in the reviewed diff. The `owner` paths and `.example.test` hosts are synthetic fixtures.
>
> `git diff --check 8362061..98a38db` passed. I did not build or run tests. All reported test totals, Clippy results, release builds and binary-string checks remain **author claims**.
>
> **This review was read-only with no network requests. No files were created, edited or committed.**

---

## Part 2 — Response matrix

| # | Finding | Response | Status |
|---|---|---|---|
| P97-C1 | Staging did not check `.cache` or the directories above it, so another account could swap the helper between its hash check and its start | Agreed. The staging script now checks the home directory, every directory above it and `.cache` by the rule for the state directory's ancestors (DESIGN 5.7). Each must be no link, owned by root or the account, and not writable by group or others unless sticky and root's. A failure exits with its own code and names the directory and `chmod go-w`. Each use no longer starts the helper directly. A fixed use script checks every directory above the helper again, checks the helper is a regular file, then starts it with the request on standard input. The hash check still runs first, so no other account can swap the helper between the two. New tests cover a link at `.cache`, a link at `update-desk`, and a home or `.cache` writable by group or others: staging is refused and nothing is written where a link points. Another test loosens `.cache` after staging, and the next use is refused before the helper starts. A directory of another account needs a second account and is added to VM stage A. | Resolved |
| P97-C2 | The response could pass 4 MiB after a large result followed by many operations | Agreed. Before any result, the response keeps back room for its envelope and for a failure of every operation (32 bytes each). Each result may use what is free plus its own share, so the bound holds whatever follows. `response_bound_holds_for_a_full_batch` sends a large listing, 9,998 more operations and a last stat, the full 10,000, with both walks. It checks the size of the whole serialized response, the count and the order of the results, and that the last one is still answered. | Resolved |
| P97-C3 | Names that are not UTF-8 escaped the caps, `per_dir_cap` had no upper bound, and a small total did not limit the scan | Agreed. A directory is now scanned only as far as the smaller of its own cap and what is left of the total, and every name met counts, valid or not. A name that is not UTF-8 marks its directory once. Partial marks stop at 1,000, after which the listing is capped. `per_dir_cap` is refused above the fixed entry limit. `enumeration_bounded_by_its_caps_whatever_the_names` covers 50 names that are not UTF-8 against a cap of 10, a total of 1 against 1,000 entries, and an oversized `per_dir_cap`, with both walks. | Resolved |
| P97-C4 | The 1,000-entry `.metadata` limit was per directory, not in all | Agreed. A cask's `.metadata`, and its `Casks` directory, are listed with a total of 1,000 as well as the per-directory cap, in the index and the per-record reader alike. More make the cask *uncertain*. `metadata_beyond_its_aggregate_cap_uncertain` has two version directories of 600 timestamps each. | Resolved |
| P97-C5 | Two coverage claims exceeded the assertions | Agreed. The cap and response-bound tests now run with both walks, so PLAN's claim holds. The staging test is renamed `staging_refuses_linked_or_loose_ancestors`, and PLAN says the other-account case is checked on the VM. PLAN also states what is not simulated (`ENOSYS`) and what is not verified here (macOS builds, a real helper over real SSH). | Resolved |
| Not established | Stdin feeding under a timeout; Homebrew fingerprint changes | Added. `unread_input_ends_at_the_timeout` feeds 4 MiB to a program that never reads and checks it ends at the timeout. `brew_reader_changes_move_the_probe_fingerprint` checks that a change of prefix, name or kind changes the record's probe fingerprint and that the same reader keeps it. | Resolved |
| Deviations 1, 5, 6, 10 | Needed changes | Answered by C1 to C4 above. | Resolved |
| Deviation 12 | Incomplete delivery and verification | Agreed and stated. DESIGN 3.7.0 now says the Linux build needs a compatible C library. PLAN keeps macOS builds, release packaging and a real staged helper outstanding, for VM stage A and the release. | Noted |
| Deviation 11 | Unit-test decomposition, not end-to-end | Agreed. The end-to-end check is in VM stage A. | Noted |

**Mutation notes.** `ud-read` (`lib.rs` response reserve and
per-directory limit; `ops.rs` scan bounds and partial marks),
`ud-adapters` (`helper.rs` trust functions, staging and use scripts,
`Untrusted` error; `brew.rs` aggregate metadata listing), and tests in
`ud-read/tests/contract.rs`, `ud-adapters/tests/helper.rs`,
`ud-adapters/tests/brew.rs`, `ud-core/tests/templates.rs` and the web
test harness, whose fake SSH home is now `0700`. DESIGN 3.7.0 and 3.7.1
and PLAN Task 21d updated.

**Verification.** `cargo fmt` is clean. Clippy passes with
`--workspace --all-targets --locked -- -D warnings`. 1108 Rust tests
pass, and 13 are ignored. `git diff --check` passes. The new text was
searched for private hostnames, addresses, paths, account names and
catalog identifiers, and none was found.
