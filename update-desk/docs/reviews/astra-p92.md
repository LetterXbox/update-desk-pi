# GPT-6 Astra review P92: re-review of the owner-input design

- **Review:** GPT-6 Astra, round P92 (2026-10-29), in its own worktree,
  of `git diff 1af48a8..932eba5 -- update-desk/docs`, read with the
  whole design. That range holds the responses to P91 (commit 932eba5)
  and the as-built notes of Task 21b's first parts (commits 48cfded,
  671a1da and fa27ea5).
- **Verdict:** changes required: three Medium and one Low finding.
  P91-C3, C4, C5 and C6 were judged resolved; C1, C2 and C7 partly. No
  design blocker was found for Tasks 21d or 21c. The as-built notes
  added no contradiction; their code was not judged. No private detail
  was found. The owner choices Q1 to Q6 were not judged.
- **Responses:** Opus 5.5, in the commit that adds this file, which
  revises DESIGN 5.6, 5.7, 9.3 and 9.5 and PLAN Task 21b and VM stage A.

Part 1 reproduces the review text unchanged, except that line breaks are
written as backslashes.

---

## Part 1 — Review text (P92)

> **CHANGES REQUIRED**
>
> 1. **P92-C1 — Medium — DESIGN 5.7, root registry and authorization; PLAN Task 21b.**\
>    The synchronized registry resolves callback routing, but it does not establish the statement that “a connection cannot reach another store’s root.” With roots A and B registered, a path naming B passes the described checks regardless of which connection supplied it. The planned separation test cannot prove connection isolation merely by observing normal concurrent operations.
>
>    **Fix:** either constrain each connection at an explicitly defined connection-aware boundary, or narrow the guarantee to descriptor-bound routing and authorization of registered root/name pairs. Test an attempted cross-root access against whichever guarantee is retained. Also specify that registration remains alive through opening, failed-open cleanup and closing callbacks.
>
> 2. **P92-C2 — Medium — DESIGN 5.7, product backups; PLAN Task 21b.**\
>    The backup procedure writes a copy **then** sets `needs_adoption`. A crash between those operations can leave a valid database at the backup destination without the flag. Restoring that file into the original root recreates the stale-approval problem. The current tests cover completed backups, not this publication window.
>
>    **Fix:** build the backup under a private temporary name, durably commit `needs_adoption`, finish/checkpoint the copy as necessary, and only then publish the completed backup atomically. Specify failure handling and destination replacement policy. Add interruption tests before flagging, during its commit and before publication; no published backup may start without adoption.
>
> 3. **P92-C3 — Low — DESIGN 9.5, Origin parsing and request acceptance; PLAN VM stage A.**\
>    Error precedence is contradictory. Origin parsing runs “before any other guard,” but failed proxy authentication must return 401 “for every method.” An unauthenticated POST lacking Origin satisfies both refusal rules. Separately, exact-rewrite loopback-Origin rejection comes from fetch metadata, while VM A requires `origin_rejected` for that case without defining a combined error class.
>
>    **Fix:** state the middleware order and error classes explicitly. Authenticate protected routes first, then validate Origin and fetch metadata with otherwise valid credentials. Either distinguish their rejection classes or define a combined class. Preserve the exact GET/HEAD asset exemption.
>
> 4. **P92-C4 — Medium — PLAN Task 21b and VM stage A, durable-dispatch tests.**\
>    VM A now correctly limits its claim to guest crash recovery, but says Task 21b tests establish waiting for commit “including when the commit fails.” Task 21b lists `every_connection_synchronous_full`, but no explicit blocked-commit, failed-commit or sync-failure dispatch test. Reading the pragma and resetting a guest do not establish those properties.
>
>    **Fix:** add deterministic tests that hold the dispatch commit unfinished and inject commit/sync failure, asserting zero transport dispatches for both ordinary and supervised execution. Include startup refusal on directory-fsync failure. Reference those tests from VM A.
>
> | P91 finding | Judgment | Reason |
> |---|---|---|
> | C1 | Partly resolved | Global routing, installation checks and teardown are substantially specified; the cross-store isolation claim remains unsupported (P92-C1). |
> | C2 | Partly resolved | Same-root adoption, invalidated approvals and the arbitrary-rollback limitation are explicit; backup publication still has an interruption gap (P92-C2). |
> | C3 | Resolved | Same-device enforcement addresses the reported mixed-resolution case. Equality remains refused, and unsupported stamps are excluded from reads. Real-APT validation remains required. |
> | C4 | Resolved | Mandatory `Sec-Fetch-Site: same-origin` closes the browser loopback-origin collision, conditional on faithful proxy forwarding. Positive and negative proxy tests are planned. |
> | C5 | Resolved | Header-name restrictions, single-value authentication, proxy replacement and exact static routes address the finding. Error precedence needs the minor clarification above. |
> | C6 | Resolved | Per-record Homebrew readers and tests now belong to 21d; Task 22 explicitly consumes them. |
> | C7 | Partly resolved | Guest-crash limitations and reset boundaries are corrected; the claimed separate failure tests need explicit coverage (P92-C4). |
>
> Tasks **21d, 21c and 22** otherwise have appropriate planned filesystem, helper, parser and resolver-contract tests. These are prospective tests, not executed evidence. The **21b → 21d → 21c → 22** order remains consistent, with **21a pending**. Stage A can exercise installed Homebrew readers; upstream/update functionality remains in Task 22. Its actual resolver contract records remain an enabling gate.
>
> The remaining **21b durable-state work is blocked by P92-C1/C2/C4**. Proxy implementation needs the small precedence correction in C3. I found no independent design blocker for **21d or 21c**, although PLAN’s overall accepted-design gate remains unmet.
>
> The as-built notes introduce no additional substantive design contradiction; retirement migration **0023** and identity migration **0024** are consistent. This does not accept their implementation code. I have neither selected nor endorsed Q1–Q6.
>
> No concrete private hostname, LAN address, account, deployment-specific header, secret path, credential, catalog identifier or operational count was found in the diff. `git diff --check` passed.
>
> **This review was read-only, with no network requests. No files were created, edited or committed.**

---

## Part 2 — Response matrix

| # | Finding | Response | Status |
|---|---|---|---|
| P92-C1 | The registry did not support the claim that a connection cannot reach another store's root | Agreed. The guarantee is narrowed, not enforced at a new boundary, because the hooks receive no connection. 5.7 now states what the shim guarantees: routing through each registered root's held descriptor, and authorization of registered pairs of root and basename only. Each connection stays in its own root because the desk fixes its main name at open, and SQLite forms every side-file name from that name. Code in the process that builds another registered root's path is stated as not defended, since it already runs as the service user. A name's count now rises before `sqlite3_open_v2` and falls only after `sqlite3_close_v2` returns, including after a failed open. So opening, failed-open cleanup and close-time removal of `-wal` and `-shm` all find the name registered. The separation test is renamed to what it shows (routing, from the system-call log). New tests: `cross_root_attempts_refused` (an unregistered descriptor, another root's private name, a root after teardown) and `registration_held_through_failed_open_and_close`. | Resolved |
| P92-C2 | A crash between the copy and the flag could publish an unflagged backup | Agreed. A backup is now built under a private name, `.update-desk-backup-<random>.partial`, in the destination directory, which is opened by descriptor and registered in the shim. The state root and directories inside it are refused. The flag is committed, the copy checkpointed, closed, checked for side files and fsynced, and then reopened `immutable=1` to confirm the flag. Only then is it published with `linkat()`, which never replaces a file. An existing destination is refused, and a filesystem without hard links is refused and cleaned up. A leftover private file is reported, never removed, and either was never published or is a second link to a flagged copy. Tests kill a child process at each step, before the flag, during its commit, before publication and after the link. Nothing unflagged exists at the requested name afterwards. | Resolved |
| P92-C3 | The error precedence was contradictory, and the loopback case had the wrong class | Agreed. 9.5 now fixes the order: exact fixed-asset routes; proxy authentication (401, `proxy_unauthenticated`); `Origin` on mutating requests (`origin_rejected`); in exact-rewrite mode, exactly one `Sec-Fetch-Site: same-origin` (`fetch_site_rejected`); then session and CSRF. An unauthenticated request is therefore always 401. In exact rewrite the loopback origin equals the expected value, so it is refused as `fetch_site_rejected`, and in pass-through as `origin_rejected`. The 9.5 test list, Task 21b's tests and VM stage A are corrected to these classes. 9.3 points to 9.5 for proxy mode. | Resolved |
| P92-C4 | No deterministic tests showed dispatch waiting for, or surviving a failure of, its commit | Agreed. 5.7 now lists what is tested deterministically: the transport gets nothing while the dispatch commit is held, and nothing after a write or sync failure. The same holds for a supervised claim. A failed directory fsync refuses startup. `fsync` is not a replaceable system call in the bundled SQLite 3.53.2 (`unixSync` calls it directly, checked in the source). So the faults come from a test-only layer in the desk's VFS that wraps each file's `xWrite` and `xSync`, and from a test hook on the directory fsyncs. Task 21b adds `dispatch_waits_for_commit_before_transport`, `dispatch_commit_write_failure_never_dispatches` and `dispatch_commit_sync_failure_never_dispatches`, each for the ordinary and the supervised path, and `startup_refused_on_directory_fsync_failure`. VM stage A names them, instead of claiming them. | Resolved |

**Mutation notes.** Documents only. VM stage A also gains a guest reset
during a backup, checked against the same rule as the C2 tests.

**Verification.** `git diff --check` passes. The new text was searched
for private hostnames, addresses, paths, account names, header names of
a real deployment and catalog identifiers, and none was found.
