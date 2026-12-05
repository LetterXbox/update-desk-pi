# GPT-6 Astra review P95: code review of Task 21b

- **Review:** GPT-6 Astra, round P95 (2026-10-29), in its own worktree,
  of the Task 21b code, `git diff 1af48a8..5c07dc6`, with the twelve
  deviations from the plan disclosed in the brief.
- **Verdict:** **changes required**: one Medium and three Low findings.
  All twelve disclosed deviations were judged acceptable, two with
  conditions answered below. No private detail was found. The reviewer
  did not build or run the tests. The owner choices Q1 to Q6 were not
  judged.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths and line breaks
are written as backslashes.

---

## Part 1 — Review text (P95)

> **CHANGES REQUIRED**
>
> 1. **P95-C1 — Medium — `update-desk/crates/ud-store/src/backup.rs:259`, `update-desk/crates/ud-store/src/durable_tests.rs:751`. Backup crash tests do not establish the claimed interruption coverage.**\
>    `backup.during_flag_commit` runs **before** `tx.commit()`, so it never interrupts the commit’s write or sync. The parent accepts any unsuccessful child exit; a panic or startup failure passes the pre-publication cases without reaching their failpoint. This fails P94’s explicit hook-reached requirement.
>
>    **Fix:** interrupt an identified write/sync within the flag commit, report the reached failpoint to the parent, and assert termination by the expected signal. Add explicit injection counters to the backup directory-sync and hard-link fault tests as well. The dispatch write/sync tests already assert injection or a held sync.
>
> 2. **P95-C2 — Low — `update-desk/crates/ud-store/tests/source_check.rs:40`. The raw-handle exception is broader than P94 allowed.**\
>    The substring `sqlite3_prepare` correctly catches all prepare variants. However, the unconditional VFS-file exemption also permits raw handle creation in its **production** code, rather than narrowly identifying the intentional test exceptions.
>
>    **Fix:** scan the production portion of `vfs.rs` and allow raw calls only in the named test functions or a separately identified test module. Keep the deferred-close prohibition everywhere.
>
> 3. **P95-C3 — Low — `update-desk/crates/ud-store/tests/durable_state.rs:151`, `update-desk/crates/ud-store/src/durable_tests.rs:650`. Two planned properties are not actually observed.**\
>    `side_file_link_swap_refused_by_nofollow` installs the symlink before startup. Preflight rejects it; the test does not exercise a swap after inspection or the VFS’s `O_NOFOLLOW`. `backup_links_the_kept_descriptor` checks the published inode and rename-over refusal, but does not record the `linkat` operands as PLAN claims.
>
>    **Fix:** inject the side-file replacement after preflight and assert that the VFS open refuses it without touching the target. Record and assert the backup link’s source descriptor path, destination descriptor, and flags—or accurately narrow PLAN’s claimed evidence.
>
> 4. **P95-C4 — Low — `update-desk/crates/ud-store/src/root.rs:131`. The walk mutates directories before establishing ancestor trust.**\
>    Ancestors are checked only after the walk. Opening a missing state root beneath a group-writable ancestor therefore creates directories before returning `UntrustedAncestor`. Moreover, the `mkdirat` `EEXIST` branch applies `fchmod` to the subsequently opened directory without first checking its ownership. This is avoidable mutation on a refused startup, rather than a demonstrated database-access bypass.
>
>    **Fix:** validate each held parent before descending or creating beneath it; check the opened child’s ownership before changing permissions. Test that rejection beneath an untrusted ancestor creates nothing and changes no existing modes.
>
> The disclosed deviations have these judgments:
>
> | # | Judgment |
> |---|---|
> | 1 | Acceptable: the two explicit Host values remain behind peer, secret and owner authentication. |
> | 2 | Acceptable for the single-owner process: realm changes invalidate sessions; epoch authentication preserves step-up. |
> | 3 | Acceptable: matches the explicit fixed-asset exemption. |
> | 4 | Acceptable as a legacy recognition rule, not proof of database authenticity. |
> | 5 | Acceptable descriptor-stack resolution; address C4’s validation order. |
> | 6 | Acceptable conservative refusal and diagnostic. |
> | 7 | Acceptable additive migration. |
> | 8 | Acceptable: publication applies the evidence floor and prior plans are superseded. |
> | 9 | Acceptable qualified behavior for rename-over that removes the kept inode’s last name. |
> | 10 | Acceptable test architecture: the wrapper forwards file operations to Unix methods and intercepts writes/syncs. It establishes application ordering under injected failures, not release-binary fault execution or power-loss durability. |
> | 11 | Acceptable explicit CLI confirmation override and offline CLI exposure of the backup API. |
> | 12 | Acceptable deferral to VM stage A; those foreign-owner properties remain unverified here. |
>
> I found no additional concrete defect in the adoption transaction’s interaction with the existing triggers, proxy authentication checks, or VFS forwarding code. The Unix syscall signatures appear consistent, but bundled SQLite/rusqlite dependency sources were unavailable inside this worktree, so I could not independently verify their exact casts and close implementation. The busy-close test exercises manually retained guards, rather than the production `Store` teardown path.
>
> No concrete private deployment material was found in the reviewed diff. `git diff --check` passed. I did not build or run tests; all reported test counts, Clippy results and release-binary checks remain **author claims**. I have neither selected nor endorsed Q1–Q6.
>
> **This review was read-only, with no network requests. No files were created, edited or committed.**

---

## Part 2 — Response matrix

| # | Finding | Response | Status |
|---|---|---|---|
| P95-C1 | The backup crash tests did not show where the child died, and `backup.during_flag_commit` ran before the commit | Agreed. That failpoint is removed. The file fault layer gains two faults, `KillWrite` and `KillSync`, which kill the process at the write carrying a marker and at the sync after it. The child arms them with the marker `needs_adoption` once the copy is done, so only the flag's commit matches. Before any kill, the child writes the point it reached to a file the parent names (`UD_TEST_REACHED`). `backup_killed_at_each_step` now runs five children: before the flag, at the flag commit's write, at its sync, before publication and after the link. For each, the parent checks that the child died by `SIGKILL` and reported that point, so a panic or a startup failure fails the test. The backup's directory-sync, file-sync and link fault tests now check counters showing each failure was injected exactly once. | Resolved |
| P95-C2 | The source check exempted all of `vfs.rs` | Agreed. The check now removes only the test `busy_close_keeps_registration` from `vfs.rs`, and applies the raw-handle rule to the rest of the file, its production code included. It also checks that the exempt test is inside the test module and still makes the raw statement and backup it is exempt for, so the exemption cannot outlive its reason. The deferred-close rule still covers every file. | Resolved |
| P95-C3 | Two planned properties were not observed | Agreed, both fixed. A new failpoint, `open.before_write`, follows the file inspection and the `immutable=1` check. `side_file_swapped_after_preflight_refused_by_nofollow` puts a link at `desk.db-wal` there. Startup fails, the VFS log shows the WAL opened through the registered root, and the link's target keeps its bytes and modification time. The earlier test, which put the link in place before startup, is kept as `side_file_link_present_at_startup_refused`. The test hook on the backup's link now records its operands. `backup_links_the_kept_descriptor` checks a source of `/proc/self/fd/<n>` that resolves to the published inode, the destination directory, the requested name and `AT_SYMLINK_FOLLOW`. PLAN now says the operands come from that hook, not a system-call log. | Resolved |
| P95-C4 | The walk created and changed directories before checking ancestor trust | Agreed. Every directory that stays an ancestor is now checked before anything beneath it is opened or created, and the check after the walk is removed. A directory the path only passes through, undone by a later `..`, holds nothing in the end. It is opened without being judged, never created, and nothing is created beneath it. A missing one refuses, as the kernel would. Only a directory the walk itself has just made, and found to be the service user's, has its mode set to `0700`. One that appeared meanwhile is judged as it is. `refusal_beneath_untrusted_ancestor_creates_nothing` checks that a refusal beneath a group-writable directory creates nothing and leaves every mode unchanged. It also checks that a trusted `0750` ancestor keeps its mode, and covers the passing-through cases. | Resolved |
| Deviation 5 | Descriptor-stack `..` resolution: acceptable, subject to C4's order | Answered by C4. `symlink_in_any_state_path_component_refused` now expects `x/../state` to refuse while `x` is missing, and to open once it exists. | Resolved |
| Deviation 10 | Fault architecture: acceptable as evidence of ordering under injected failures, not of power-loss durability or the release binary | Agreed with the scope. The PLAN and DESIGN wording already limits the claim to ordering. | Noted |
| Note | The busy-close test uses guards held by hand, not the production `Store` teardown | Noted. `Store`'s `Drop` and the backup's `close` share one rule: on a failed close they forget both the connection and its name guard. A close failure cannot be caused on demand without raw handles, which the source check now confines to that one test. | Noted |

**Mutation notes.** The walk in `ud-store` `src/root.rs`, a new
failpoint `open.before_write` in `src/lib.rs`, the link hook's
signature in `src/backup.rs` (with the misnamed failpoint removed), and
the test fault layer in `src/faults.rs`: kill faults, a report of the
point reached, injection counters and the link record. Tests changed:
`src/durable_tests.rs`, `tests/durable_state.rs` and
`tests/source_check.rs`. DESIGN 5.7 and PLAN Task 21b updated.

**Verification.** `cargo fmt` is clean. Clippy passes with
`--workspace --all-targets --locked -- -D warnings`, and for
`-p update-desk` without test faults. 1051 Rust tests pass, and 13 are
ignored. The JavaScript is unchanged. The release binary builds, and
contains none of the fault layer's environment variables, messages or
failpoint names. `git diff --check` passes. The new text was searched
for private hostnames, addresses, paths, account names and catalog
identifiers, and none was found.
