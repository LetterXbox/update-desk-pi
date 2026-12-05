# GPT-6 Astra review P91: re-review of the owner-input design

- **Review:** GPT-6 Astra, round P91 (2026-10-29), in its own worktree,
  of `git diff 68b4b8e..1af48a8 -- update-desk/docs`, read with the
  whole design. That range holds the third owner message of 2026-10-29
  (commit 54d5300) and the responses to P90 (commit 1af48a8).
- **Verdict:** changes required: two High, four Medium and one Low
  finding. P90-C4, C5 and C6 were judged resolved; C1, C2 and C3 partly.
  The acceptance split was judged to keep the owner's gates. No private
  detail was found. The owner choices Q1 to Q6 were not judged.
- **Responses:** Opus 5.5, in the commit that adds this file, which
  revises DESIGN 3.7.3, 5.6, 5.7, 7.8 and 9.5 and PLAN Tasks 21b, 21d,
  21c and 22 and the acceptance stages.

Part 1 reproduces the review text unchanged, except that line breaks are
written as backslashes.

---

## Part 1 — Review text (P91)

> **CHANGES REQUIRED**
>
> Reviewed `68b4b8e..1af48a8` against the complete DESIGN.md, PLAN.md and REQUIREMENTS.md, with the P88–P90 reviews. I have not selected or endorsed any Q1–Q6 option.
>
> | P90 finding | Judgment | Reason |
> |---|---|---|
> | C1 | Partly resolved | Private database names, descriptor lifetime and direct side-file/fsync observation are addressed. Process-wide hook ownership and per-connection authorization remain underspecified (P91-C1). |
> | C2 | Partly resolved | Adoption now invalidates old execution authority and requires reconciliation and fresh approval. Restores preserving the root identity can bypass adoption (P91-C2). |
> | C3 | Partly resolved | Equality rejection, nanosecond preservation and named stamp producers improve the rule. Comparable filesystem timestamps are still assumed without a supported-filesystem boundary (P91-C3). |
> | C4 | Resolved | Linked configuration is refused; permitted keyring links cannot introduce an unscanned configuration include. Corresponding fixtures are planned. |
> | C5 | Resolved | Explicit parsed ownership arrays are required; absent/null metadata and artifact kinds with unenumerated effects fail closed. Both consumers are tested. |
> | C6 | Resolved | Expected commit, resolver-content digest, environment-file refusal and preflight rechecking address the reported identity gaps. Actual resolver contract records remain an enabling gate. |
>
> 1. **P91-C1 — Medium — DESIGN 5.7, VFS shim; PLAN Task 21b.**\
>    `xSetSystemCall` changes the Unix VFS process-wide. Its callbacks do not receive a SQLite connection, while the design promises one authorized basename per connection. Neither the mapping from callbacks to registered roots/names nor ownership of the global hook state is specified. A single mutable “current root/basename” would misroute concurrent connections; a permissive process-wide prefix check would not establish the stated connection-specific restriction. WAL/SHM methods also need the authorization context after `xOpen` returns.
>
>    **Fix:** define the VFS instance/file context and synchronized root/name registry, or explicitly enforce a suitable single-store process restriction. Specify registration, teardown, descriptor reuse, and treatment of other Unix-VFS users. Add overlapping connections/private initialization, unauthorized-name access, close/reopen and descriptor-reuse tests. Check every hook-installation result and fail closed if a required hook is unavailable. The source-inspection claim is the author’s evidence; no SQLite source was available in this worktree for independent confirmation.
>
> 2. **P91-C2 — High — DESIGN 5.7, identity and adoption; PLAN Task 21b and VM stage A restore test.**\
>    Restoring an older `desk.db` into the **existing state directory** preserves its inode and filesystem identity. Startup therefore accepts it without adoption. A backup showing an approved pending item can expose Start again even though the original installation dispatched that item after the backup. The new adoption transaction is safer, but directory identity alone does not force that transaction for every restore.
>
>    **Fix:** define a supported restore procedure that always performs adoption, including an in-place restore with unchanged root identity. Explicitly state that arbitrary rollback cannot be detected using identity stored only inside the restored state. If automatic detection is claimed, it needs a non-restored authority outside that state. Add the same-root stale-backup case, including ordinary Start and supervised entry points. Preserve the existing “new evidence, new approval, quarantine reconciliation” requirements.
>
> 3. **P91-C3 — High — DESIGN 3.7.3, strict change-time ordering; PLAN Task 21c.**\
>    Full-precision `statx` results do not establish equal timestamp resolution across filesystems. The lists and periodic directories are opened as independent roots. For example, a stamp can record `T + 0.500 s` on a fine-resolution filesystem, while a later list write on a seconds-resolution filesystem records `T`. The strict comparison accepts that later write as earlier, without any clock reversal.
>
>    **Fix:** restrict and verify the supported filesystem/timestamp configuration, or use a conservative ordering rule that accounts for timestamp uncertainty, or an explicit successful-generation record. Refuse unsupported combinations. Add deterministic mixed-resolution tests alongside equality tests.
>
>    Naming the periodic job and success hook is useful. Their real-APT tests remain necessary, with unsupported producers excluded from stamp selection—not merely documented as unsupported.
>
> 4. **P91-C4 — Medium — DESIGN 9.5, exact Origin rewrite; PLAN proxy tests and acceptance stages.**\
>    The rewrite has a collision: public origin `P` becomes loopback origin `L`, but an incoming `Origin: L` is forwarded unchanged and also accepted. Thus an attestation that “only P is rewritten” plus a test using some unrelated foreign origin does **not** establish that only the public browser origin passes. Other CSRF defenses remain, but this independent Origin property is weakened.
>
>    **Fix:** require the trusted edge to reject an original `L` and all other non-public origins before rewriting, or provide independently protected original-origin evidence. Test public-origin success and rejection of the literal rewrite destination, missing/null, duplicate and malformed Origin values with otherwise valid authentication and CSRF. Ensure rejection is attributable to Origin validation rather than an unrelated guard. If the unchanged proxy cannot meet this contract, record the incompatibility explicitly.
>
> 5. **P91-C5 — Medium — DESIGN 9.5, configurable headers and fixed assets; PLAN Task 21b.**\
>    The boundary checks depend on proxy-controlled headers, but the contract does not require stripping/replacing client-supplied identity and boundary headers or define duplicate-header handling. Configurable names also lack collision rules with each other and with Origin, Host, Cookie, CSRF and fetch-metadata headers.
>
>    **Fix:** require valid, distinct, non-conflicting header names; proxy replacement of client-supplied authentication headers; and unambiguous single-value parsing. Add spoofing, duplicate and case-insensitive name-collision tests through the proxy.
>
>    Serving shipped, data-free assets without authentication is reasonable. Make the exemption an explicit GET/HEAD route set, and test that unknown `/static/` paths, traversal attempts, mutations and error responses do not inherit a prefix-wide exemption.
>
> 6. **P91-C6 — Medium — PLAN Acceptance stages versus Task 22; DESIGN 7.8.**\
>    Stage A runs after 21c and promises Mac “Homebrew inventory and readers.” Task 21d supplies the inventory, but Task 22 still introduces the per-record `brew_formula_version` and `brew_cask_version` templates; DESIGN 7.8 explicitly says suggestions lack those readers until Task 22. Stage A cannot establish its stated monitoring coverage at the specified milestone.
>
>    **Fix:** move the installed-reader templates and their per-record tests into 21d, leaving upstream/update functionality in 22, or narrow Stage A explicitly. Update Task 22’s dependency declaration to include the read/helper work it consumes.
>
> 7. **P91-C7 — Low — PLAN VM stage A, durable-state acceptance.**\
>    A VM hard reset is useful crash-recovery testing, but calling it “the only real test of `synchronous=FULL`” overstates its evidence. The hypervisor and host storage remain powered; unflushed host-side writes may survive.
>
>    **Fix:** describe this as guest crash/recovery evidence. Specify reset boundaries and use a harmless synthetic dispatch marker in stage A. Validate sync-before-dispatch ordering and sync-failure behavior separately; disclose the virtual-disk and host-storage durability assumptions.
>
> The order **21b → 21d → 21c → 22**, with **21a pending**, remains structurally sound. The A/B acceptance split preserves the owner’s deployment and upgrade gates; it grants no deployment, live-update or publication authority. VM A appropriately adds real SSH/helper execution and real APT producer behavior beyond fixtures, subject to the coverage corrections above.
>
> **Starting blockers:** 21b remains blocked by C1, C2, C4 and C5; 21c by C3. I found no independent safety blocker in 21d’s revised ownership predicate, but C6 needs scope reconciliation, and PLAN still requires an accepted design round before these tasks start. Task 22 must retain its actual Homebrew contract-test gate.
>
> I found no concrete private hostname, LAN address, account name, deployment-specific header name, secret path, credential, catalog identifier or operational count in the diff. `Remote-User` is presented as a generic convention. `git diff --check` passed.
>
> **This review was read-only, with no network requests. No files were created, edited or committed.**

---

## Part 2 — Response matrix

| # | Finding | Response | Status |
|---|---|---|---|
| P91-C1 | The process-wide hooks had no defined way to know their root and name | Agreed. 5.7 now defines a process-wide root registry behind a mutex, keyed by descriptor number. Each entry holds the root's device and inode, and its authorized basenames counted by open connections. A hook takes its context from the path. Paths outside `/proc/self/fd/` pass through unchanged, so other SQLite users are unaffected. Under it, a call needs a registered descriptor, a matching `fstat` identity (which catches reuse), and an authorized name after removing one side-file suffix. WAL and SHM opens carry their derived path, so they get the same check. Registration, teardown and descriptor closing are ordered. Each hook installation is checked and read back, and any failure refuses startup. Authorization is now stated as per root and name, not per connection. Tests cover two stores and a private build in one process, close and reopen, descriptor reuse, outside paths and a failed installation. | Resolved |
| P91-C2 | A restore in place keeps the identity and skipped adoption | Agreed. 5.7 now states that the desk cannot detect an arbitrary rollback from the restored state alone, and claims no such detection. `update-desk state backup` sets `needs_adoption` in the copy only. Such a database refuses startup until `adopt --restored`, which runs the same transaction even when the identity is unchanged. Any other restore is supported only when followed by `adopt --restored`, as the README will say. Tests cover the same-root restore, Start and `ud_step_next` on the old batch, and that the flag is set only in the copy. | Resolved |
| P91-C3 | Timestamps from filesystems of different resolution could misorder | Agreed. *No newer* now also needs the stamp, the lists root, `partial/` and every compared entry on one device, so their times come from one clock at one resolution. A different device, including a mount point in the lists, is *Can't verify*. Stamp selection reads only stamps on the registry's supported list. `update-success-stamp` is not on it until VM stage A shows apt orders it after list writes, and adding it is a reviewed registry change. Deterministic tests cover mixed devices, a mount point and an unsupported stamp. | Resolved |
| P91-C4 | Exact rewrite let a loopback-origin `Origin` through | Agreed. Exact-rewrite mode now also requires `Sec-Fetch-Site: same-origin` on every mutating request, and refuses it when missing. Browsers set that header themselves, and mark a loopback-origin page sending to the public origin as cross-site. The proxy should also refuse the loopback origin. If it does not, Review and Settings say that cross-site protection relies on `Sec-Fetch-Site`. `Origin` parsing refuses repeated, `null`, empty and malformed values first, with the class `origin_rejected`, which the tests check. Servers stage A first checks, read-only, what the owner's proxy does. | Resolved |
| P91-C5 | Header handling and the static exemption were underspecified | Agreed. Header names must be valid tokens, differ case-insensitively, and avoid a reserved list (`Origin`, `Host`, `Cookie`, `X-UD-CSRF`, `Sec-` and `X-Forwarded-` names, and others). The boundary and identity headers must each appear exactly once. The proxy must replace both, never pass a client's value. Servers stage A stops if the owner's proxy does not. The static exemption is an explicit `GET`/`HEAD` list of four compiled-in files. Unknown names, traversal, other methods and error responses need all checks. Tests are added. | Resolved |
| P91-C6 | Stage A promised Homebrew readers that Task 22 delivers | Agreed. `brew_formula_version` and `brew_cask_version` move to Task 21d with their tests, including `multiple_kegs_need_opt_link`, and Homebrew suggestions carry them. Task 22 keeps the upstream adapter and `brew_upgrade`, and now declares that it consumes Task 21d. | Resolved |
| P91-C7 | A VM reset was overstated as a test of `synchronous=FULL` | Agreed. It is now described as guest crash and recovery evidence. The reset points are named, and a synthetic marker step shows that nothing runs twice. The record names the virtual disk's cache mode, and the hypervisor and host-storage assumptions are stated. The setting itself, and dispatch waiting for the commit (including a failed commit), are shown by Task 21b's tests. | Resolved |

**Mutation notes.** Documents only in this record. Separately, while P91
ran, Task 21b's parts already accepted in design were built (commits
48cfded, 671a1da and fa27ea5). They added as-built notes to DESIGN 3.7.1,
3.7.2, 3.7.5 and 3.7.6, and checkmarks and test names to PLAN. They need
their own code review.

**Correction to the P89 record.** The P89-C6 response says the identity
arrives in migration 0023. It arrives in 0024, because 0023 now holds
retirements (DESIGN 3.7.6, commit 671a1da).

**Verification.** `git diff --check` passes. The new text was searched
for private hostnames, addresses, paths, account names, header names of
a real deployment and catalog identifiers, and none was found.
