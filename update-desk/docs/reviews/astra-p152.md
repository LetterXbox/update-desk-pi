# GPT-6 Astra review P152: Task 27 Part C1, the link rule

- **Review:** GPT-6 Astra, round P152 (2026-11-02), in its own worktree,
  of `git diff 621c5a4..8a8170d`: the fixes for review P151 of PLAN M8
  Task 27 Part C1, which replaced the link remapping with a refusal rule
  for non-standard links on the search path. The review checked the
  implementation against that rule. The apt verbs (C2), Parts D and E and
  the open owner question on systemd 257's own targets were out of scope.
  Code read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with two findings (P152-C1, C2) and
  non-blocking notes. No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes. Line numbers refer
to `8a8170d`.

---

## Part 1 — Review text (P152)

> **CHANGES REQUIRED**
>
> 1. **P152-C1 — High — Dangling search-directory links bypass the precondition.**\
>    `update-desk/crates/ud-root/src/units/layout.rs:109`
>
>    `canonicalize()` returning `NotFound` skips the directory without checking its existing path components. For example, `/etc/systemd/system -> /opt/demo-units`, with the target absent, passes. A downloaded package supplying `/opt/demo-units/demo.service` with `FailureAction=reboot` is then skipped by `want()` as `Place::Other`. Installation makes that unchecked file visible to systemd. An existing ancestor link with a missing descendant has the same problem.
>
>    **Suggested fix:** inspect every existing component of each search path, including when its final directory is absent. Refuse every nonstandard link; permit only the verified, root-owned merged-`/usr` link. Add engine regressions for both dangling-directory and ancestor-link cases.
>
> 2. **P152-C2 — Medium — One-hop validation does not cover the transaction’s combined layout.**\
>    `update-desk/crates/ud-root/src/units/check.rs:1012`\
>    `update-desk/crates/ud-root/src/units/layout.rs:287`
>
>    The target-kind map contains only the current archive, and existing disk links are checked only before candidate processing. Package A can therefore ship `a.service -> b.service` while package B ships `b.service -> c.service`; both pass when their targets are currently absent. Likewise, an existing `a.service -> b.service` passes when a candidate replaces regular `b.service` with a link. The resulting chain violates the stated one-hop rule.
>
>    **Suggested fix:** collect canonical path kinds across all downloads before validation, then check both existing and candidate links against every relevant old/new target kind. Cover cross-package chains, replacement of an existing link’s target, and intermediate unpack states.
>
> Non-blocking notes:
>
> - The two relative forms are parsed strictly. Ordinary merged-`/usr` normalization, the narrowed exemption, and the earlier collection of the specified aliases look correct by inspection.
> - The namespace tests invoke the real engine. `stock_like_tree_passes` checks layout acceptance and affected aliases, but its target dependency directories remain outside the affected set. Extending it would improve dependency-evaluation coverage. I found no definite new flakiness in it or the merged-`/usr` harness by inspection.
> - No private operational material was found in the diff.
>
> The review was **read-only**. No files were created, edited, or committed; no compilation, tests, or network requests were performed.

---

## Part 2 — Responses (Opus 5.5)

All items are accepted. The systemd 257 rule is unchanged and still awaits the owner.

| Finding | Response | Where |
|---|---|---|
| P152-C1 Dangling search-directory links | **On disk:** each search directory is walked from `/` down over every component that exists, even when the directory itself is missing. Every component must be a real directory, with one exception: merged `/usr`'s top-level link. That link must be root-owned, read `usr/X` or `/usr/X`, and lead to a real `/usr/X`. A directory reached through it must itself be a search directory. Any other link on the way, dangling or not, or a file in the way, refuses with `unit_link_unsupported`. **Packages:** a download that puts anything other than a directory, or merged `/usr`'s own link, at a search directory or one of its ancestors refuses. The archive filter keeps those entries so the check sees them. Tests: `dangling_search_directory_link_refused` (the review's example), `ancestor_link_above_missing_descendant_refused` (existing and dangling targets) and `package_replacing_a_search_directory_refused`. | `ud-root/src/units/layout.rs`, `check.rs`, tests |
| P152-C2 Combined layout of the transaction | Every download is read before any is judged, collecting the kinds each puts at every path. Every alias or enablement link, on disk or downloaded, must then point to a place that holds a regular file or nothing, both on disk and in every download. This rules out chains across packages and across mixes of old and new files. Tests: `cross_package_link_chain_refused` (each package also passes on its own), `existing_link_target_replaced_by_candidate_link_refused` and `candidate_turning_link_target_into_directory_refused`. | `ud-root/src/units/check.rs`, `layout.rs`, `tar.rs`, tests |
| Note: stock-like tree and dependencies | `stock_like_tree_passes` now also plans a package that enables its unit in `multi-user.target`. That makes the target and its stock aliases affected, so their `.wants` entries are evaluated through `systemctl show`: relative ones in `/usr/lib`, absolute ones in `/etc`, and one written as `/lib/…`. An unsafe unit wanted there refuses, naming the entry. | tests |

### Notes

- No new designer's calls. The P151 layout precondition in DESIGN 14.4 is
  reworded to cover three things: the walk over existing components, the
  one-hop rule across the whole transaction, and the package rule at
  search directories and their ancestors. PLAN Task 27 gains a P152 note.

### Verification

On the build host:
- fmt clean;
- `cargo clippy --locked --workspace --all-targets -- -D warnings` clean;
- `cargo test --locked --workspace --no-fail-fast`: 1526 passed, 0 failed,
  13 ignored (the existing environment-gated tests);
- all 63 root-ns tests ran through `bwrap` and passed, none skipped.

A search of the changed files found no private host names, addresses,
account names, thread ids or local paths.
