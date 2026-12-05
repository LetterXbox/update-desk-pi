# GPT-6 Astra review P90: re-review of the owner-input design

- **Review:** GPT-6 Astra, round P90 (2026-10-29), in its own worktree,
  of the design revision after review P89
  (`git diff bd6e561..68b4b8e -- update-desk/docs`, read with the whole
  design).
- **Verdict:** changes required: three High and three Medium findings.
  P89-C1, C5 and C9 were judged resolved; C2, C3, C4, C6, C7 and C8
  partly. No private detail was found. The owner choices Q1 to Q6 were not
  judged.
- **Responses:** Opus 5.5, in the commit that adds this file, which
  revises DESIGN 3.7.1, 3.7.3, 5.6 and 5.7 and PLAN Tasks 21b, 21d, 21c
  and 22 and the acceptance stages. The same next round also reviews
  commit 54d5300 (the third owner message of 2026-10-29), made while P90
  ran.

Part 1 reproduces the review text unchanged, except that line breaks are
written as backslashes.

---

## Part 1 — Review text (P90)

> **CHANGES REQUIRED.** Reviewed commit `68b4b8e` against `bd6e561`, with DESIGN.md, PLAN.md, REQUIREMENTS.md and the P88/P89 reviews. I have not selected or endorsed any Q1–Q6 option.
>
> 1. **P90-C1 — Medium — DESIGN 5.7, VFS shim and private database creation; PLAN Task 21b.**\
>    `xFullPathname` accepts exactly `/proc/self/fd/<root>/desk.db`, but initialization must open a database under a private temporary name. Both requirements cannot hold as written.
>
>    **Fix:** define a connection-specific authorized database basename, including the exclusively created temporary database, and permit only its required side-file names. Keep the root descriptor alive through connection closure. Test fresh initialization through the actual shim, publication, reopening and ancestor replacement during initialization.
>
>    The descriptor-preserving approach is sound **conditional on the stated Unix VFS behavior**: suffix-derived WAL, SHM and journal paths, and a parent-directory open for fsync, remain rooted at the held descriptor. I found no SQLite source in this worktree, so this is reasoning from the VFS interface and documented behavior, not independent verification of SQLite 3.53.2’s internals.
>
>    The `/proc` identity/procfs check is appropriate. However, `sqlite3_db_filename` checks SQLite’s reported filename; it does not prove which paths underlying file methods actually opened, particularly SHM and directory fsync. Treat it as a diagnostic guard, not a complete upgrade-safety gate. Extend the real SQLite test to force side-file creation after the swap and observe the directory actually synced. The same-user substitution residual should explicitly include side files.
>
> 2. **P90-C2 — High — DESIGN 5.7, offline `state adopt`; PLAN Task 21b.**\
>    “Holds every non-terminal batch” and “the owner resumes each one” introduce an undefined recovery state and can permit replay after restoring an older backup. A backup can show an item as pending even though the original installation subsequently dispatched it. Ensuring the old copy no longer runs does not establish that the step never ran.
>
>    **Fix:** define durable adoption holds and enforce them at every execution entry point, including startup, ordinary Start and supervised calls. For backup restoration, invalidate existing execution authority and require reconciliation plus a new approval; do not resume potentially stale pending work. Preserve dispatch records, uncertainty and quarantine. Test restart persistence and a backup taken before a dispatch that subsequently occurred.
>
>    Legacy enrollment itself is now well specified: recognized legacy schema, marker validation, atomic migration/enrollment and refusal of missing identity on enrolled schemas.
>
> 3. **P90-C3 — High — DESIGN 3.7.3, change-time ordering; PLAN Task 21c.**\
>    The statement that every later write has a **later** change time is stronger than filesystem timestamp guarantees. Distinct operations can receive equal timestamps. The rule accepts `lists_ctime <= stamp_ctime`; a subsequent failed refresh within the same timestamp interval can therefore satisfy it, with empty `partial/` and identical before/after scans. The planned test assumes strictly later time and misses this case.
>
>    **Fix:** preserve full timestamp precision and conservatively reject ambiguous equality, with explicit supported clock/filesystem assumptions, or use an explicit successful-generation record. Add deterministic equal-timestamp cases alongside the real-filesystem preserved-mtime case.
>
>    Cleanup-before-stamp ordering is asserted but not independently established by the planned tests. Specify the supported stamp-producing hook/configuration and test successful and failed refresh sequences, including cleanup and later hooks. Cleanup **after** the stamp normally causes conservative refusal; it does not itself create false *No newer*. The design should distinguish that availability limitation from the timestamp-equality correctness gap.
>
> 4. **P90-C4 — High — DESIGN 3.7.3, external link roots and `#include` search; PLAN Task 21c.**\
>    Permitted external link targets contribute timestamps, but the include search covers only regular files **under `/etc/apt`**. An allowed symlinked configuration file can contain `#include` referencing another file outside the scanned trees. APT reads that configuration while the evidence scan misses its dependency, potentially accepting *No newer* after the dependency changes.
>
>    **Fix:** search every permitted regular-file target that can supply APT configuration for `#include`, through its already authorized descriptor and under the same aggregate caps. Alternatively, refuse linked configuration files while permitting explicitly classified keyring links. Add a linked-config fixture containing an include, and tests for oversized and changing targets.
>
> 5. **P90-C5 — Medium — DESIGN 3.7.1, `cask_ownership_certain`; PLAN Task 21d.**\
>    The shared predicate removes the previous disagreement, but missing ownership metadata remains ambiguous. Receipt validation accepts absent/null legacy fields, and `uninstall_artifacts` is checked only “if present.” “Every app list parses” can therefore pass vacuously for an installed cask with a valid legacy receipt but no app list, allowing an unclaimed bundle to be labelled vendor.
>
>    **Fix:** require an explicitly present, successfully parsed ownership list for every installed cask before making a negative ownership claim. Distinguish a valid empty list from absent/null metadata. Add tests for `{}` receipts and absent/null `uninstall_artifacts`, in both record and inventory paths.
>
> 6. **P90-C6 — Medium — DESIGN 5.6 B3, resolver identity; PLAN Task 22.**\
>    A release-tag name and `HEAD` matching that local tag do not uniquely identify the tested resolver. A tag can point to another commit, and locally modified resolver files can retain the same `HEAD`. The matrix currently records neither the expected commit nor a check of the executed working-tree contents.
>
>    **Fix:** bind each matrix entry to the expected peeled commit and a validated resolver-content identity, or explicitly require and verify an unmodified supported installation. Freeze and recheck that identity. Add cases for a moved tag and modified resolver code with unchanged `HEAD`. This blocks enabling `brew_upgrade`, not the earlier readers.
>
> P89 disposition:
>
> | Finding | Judgment | Reason |
> |---|---|---|
> | C1 | Resolved | All existing verified-evidence sources are preserved. |
> | C2 | Partly resolved | Descriptor-based APT reads and real-filesystem tests replace unsafe commands; external configuration dependencies remain incomplete (P90-C4). |
> | C3 | Partly resolved | Change time catches the ordinary preserved-mtime failed refresh, but equal timestamps remain ambiguous (P90-C3). |
> | C4 | Partly resolved | The shim addresses canonicalization; temporary creation and verification claims need correction (P90-C1). |
> | C5 | Resolved | Destination orphan side files are refused unchanged, with each name/type tested. |
> | C6 | Partly resolved | Legacy enrollment is defined; offline adoption lacks safe restore/resume semantics (P90-C2). |
> | C7 | Partly resolved | One predicate now serves both paths, but absent ownership lists need explicit refusal (P90-C5). |
> | C8 | Partly resolved | Platform/kind/cache coverage and invalidation are scoped; resolver identity remains incomplete (P90-C6). |
> | C9 | Resolved | References consistently place helper staging in 21d, separately from Task 22 artifact staging. |
>
> The helper request set covers the required filesystem operations. `Transport::stage_helper` now has a clear task and lifetime distinct from batch artifacts. Its containment, substitution, cap and hash-mismatch tests are appropriate; no additional dependency cycle is introduced.
>
> The order **21b → 21d → 21c → 22**, with **21a pending**, is consistent. The planned tests substantially improve coverage, but cannot establish all claimed properties until the cases above are added. Task **21b** remains blocked by P90-C1/C2, **21d** by P90-C5, and **21c** by P90-C3/C4. Task 22 additionally needs P90-C6 resolved and its actual resolver contract records.
>
> I found no concrete private hostname, LAN address, account name, credential, catalog identifier or operational count in the diff. `git diff --check` passed.
>
> **This review was read-only, with no network requests. No files were created, edited or committed.**

---

## Part 2 — Response matrix

| # | Finding | Response | Status |
|---|---|---|---|
| P90-C1 | The shim accepted only `desk.db`, so a database could not be built under a private name; the filename guard proved nothing about side files | Agreed. Each connection now has one authorized basename: `desk.db`, or the private build name `desk.db.new-<random>`, created exclusively. Only that name and its suffixes are accepted. The design no longer relies only on the kernel's handling of `/proc` links. The `unix` VFS lets a program replace each path-based system call it makes, and the desk replaces all of them with calls relative to the held root descriptor (`openat` with `O_NOFOLLOW`, `fstatat`, `faccessat`, `unlinkat`, and `openat(root, ".")` for the directory fsync). The list of calls and the suffix naming were checked in the bundled SQLite 3.53.2 source. Tests observe that layer directly: side files created after the swap, a `-journal` probe and the directory fsync. `sqlite3_db_filename` is now described as a diagnostic. The root descriptor stays open until every connection closes. The residual now covers side files, and with `O_NOFOLLOW` it is limited to a regular-file swap by the service user. Fresh initialization, publication, reopening and a swap during initialization are tested. | Resolved |
| P90-C2 | Adoption held batches for the owner to resume, which can replay steps after a stale restore | Agreed. Adoption never resumes anything. In one transaction it stops every non-terminal batch (reason *adopted*) and revokes its delegations. Items never dispatched become `not_started`, and open dispatches become `uncertain`; existing records and quarantines are kept. Every resource those batches declare, or that is already held, gets a durable adoption quarantine. Earlier evidence becomes historical. Enforcement reuses what every execution path already obeys: terminal batches and quarantined resources. The owner checks each host, lifts the quarantine with the usual attestation, and approves again on new evidence. Tests cover restart, every entry point, and a backup taken before a dispatch that later happened. | Resolved |
| P90-C3 | Equal change times could let a later failed refresh pass | Agreed. Times are kept at full precision from `statx`, and every lists entry must be **strictly earlier** than the stamp; equal times are refused. 3.7.3 separates correctness from availability. A later write can never be earlier than the stamp, assuming the clock does not step backwards. Equal times, cleanup after the stamp and later hooks only cause conservative refusals. The supported stamp producers are named. `update-stamp` comes from the periodic job after `apt-get update` exits. `update-success-stamp` comes from a success hook, and stays supported only if VM stage A confirms that apt cleans lists before that hook. Deterministic equal-time tests are added. | Resolved |
| P90-C4 | A permitted linked configuration file could `#include` files outside the scan | Agreed. The second option is taken: only keyring links are permitted, directly in `trusted.gpg.d/` or `keyrings/`, and keyrings are never read as configuration. Any other link, including linked configuration files, makes the scan incomplete. Tests cover a linked `apt.conf.d` file holding `#include`, keyring links elsewhere, and targets that change type. | Resolved |
| P90-C5 | The ownership predicate passed for casks without an artifacts list | Agreed. Every installed cask must have `uninstall_artifacts` present as an array that parses. A valid empty array is accepted, while absent, `null` or `{}` fail the predicate but keep the version. Every artifact kind must name what it installs: `pkg`, `installer`, `suite`, `artifact`, an `uninstall` with `pkgutil` or `delete`, and unknown kinds fail it. A `pkg` cask can otherwise place an app bundle it never names. Tests cover both the record and the listing paths. | Resolved |
| P90-C6 | A tag name and `HEAD` did not identify the tested resolver | Agreed. A matrix entry now binds the tag, the expected peeled commit and a resolver content digest over `Library/Homebrew` and `bin/brew`, read through the helper. Homebrew environment files must be absent. The identity is frozen in the snapshot and read again at preflight. Tests cover a moved tag, a modified file with an unchanged `HEAD`, an environment file, and a digest change before dispatch. | Resolved |

**Mutation notes.** Documents only; no code changed in this round.

**Verification.** `git diff --check` passes. The new text was searched
for private hostnames, addresses, paths, account names, header names and
catalog identifiers, and none was found.
