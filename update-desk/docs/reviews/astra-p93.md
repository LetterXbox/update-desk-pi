# GPT-6 Astra review P93: re-review of the owner-input design

- **Review:** GPT-6 Astra, round P93 (2026-10-29), in its own worktree,
  of `git diff 932eba5..84729b4 -- update-desk/docs`, read with the
  whole design. That range holds the responses to P92 (commit 84729b4).
- **Verdict:** changes required: two Medium and one Low finding. P92-C3
  and C4 were judged resolved; C1 and C2 partly. The narrowed guarantee
  of the VFS shim was judged acceptable. No design blocker was found for
  the proxy, Task 21d or Task 21c. No private detail was found. The owner
  choices Q1 to Q6 were not judged.
- **Responses:** Opus 5.5, in the commit that adds this file, which
  revises DESIGN 5.7 and 9.5 and PLAN Task 21b and VM stage A.

Part 1 reproduces the review text unchanged, except that line breaks are
written as backslashes.

---

## Part 1 — Review text (P93)

> **CHANGES REQUIRED**
>
> 1. **P93-C1 — Medium — DESIGN 5.7, registration and teardown; PLAN Task 21b.**
>
>    Returning from `sqlite3_close_v2` does not necessarily finish connection cleanup. Outstanding statements, BLOB handles or backup objects can leave a zombie connection whose actual teardown occurs later. Decrementing registration at that return can unregister its names and release its root before the final callbacks. The planned failed-open and ordinary last-close tests miss this case.
>
>    **Fix:** require all dependent objects to be finalized before closing, with an enforceable ownership rule, or retain registration until actual file teardown completes. Alternatively, use `sqlite3_close` and retain registration on `SQLITE_BUSY`. Cover deferred cleanup explicitly, including backup handles and failed-open cleanup; release an open reservation directly when opening returns no handle. Keep the directory descriptor owned through subsequent backup validation and publication.
>
>    The **narrowed authorization guarantee itself is acceptable**: registered root/name authorization and descriptor-bound routing suffice for trusted application code using the store, private build and backup destination. It does not establish connection isolation, and the revised text correctly disclaims that.
>
> 2. **P93-C2 — Medium — DESIGN 5.7, backup destination and publication, particularly steps 1–6 and “nothing is assumed”; PLAN backup tests.**
>
>    The backup introduces a registered root without explicitly carrying over the state root’s protection against other users replacing directory entries. `0600`, `O_EXCL`, `O_NOFOLLOW` and a held directory descriptor do not prevent another user with write access to a non-sticky destination directory from replacing the private **regular file** after its immutable flag check but before pathname-based `linkat()`. The published inode can therefore differ from the checked, flagged inode. Unlike the state-root residual, this need not involve hostile same-UID code.
>
>    The filesystem claim is also too broad: successful hard-link creation alone does not establish SQLite’s required locking/shared-memory behavior or durable file and directory synchronization.
>
>    **Fix:** specify and enforce a trusted destination-directory contract, or use protected staging and publication that binds the published inode to the validated file. State the required filesystem and storage semantics, fail on unsupported operations, and qualify durability accordingly. Add a substitution test between validation and publication and test rejected destination permissions and sync failures. Keep the existing no-replacement policy.
>
>    Building privately, committing the flag, checkpointing, checking for side files, syncing and rechecking before publication closes the original **ordinary crash window**. Reporting crash leftovers without deleting them is appropriate; the remaining issue is the stronger destination guarantee.
>
> 3. **P93-C3 — Low — PLAN Task 21b backup interruption tests; DESIGN 9.5 and PLAN proxy acceptance wording.**
>
>    Two test assertions remain overbroad:
>
>    - “After each kill, nothing exists at the requested name” contradicts `backup_killed_after_link_leaves_only_flagged_links`. After linking, a flagged destination is expected.
>    - “An unauthenticated request is always 401” and the corresponding unrestricted test wording contradict the explicit four-route GET/HEAD asset exemption.
>
>    **Fix:** distinguish pre-publication absence from post-link flagged publication. Scope the 401 assertion to protected requests, explicitly excluding the exact asset routes. Test both branches.
>
> | P92 finding | Judgment | Reason |
> |---|---|---|
> | C1 | **Partly resolved** | Narrowed routing/authorization and negative tests are appropriate; connection teardown lifetime remains incorrect (P93-C1). |
> | C2 | **Partly resolved** | Private flagged publication fixes the original crash gap, but destination trust and filesystem assumptions remain incomplete (P93-C2). |
> | C3 | **Resolved** | Authentication precedes Origin validation; loopback rejection is correctly attributed to `origin_rejected` in pass-through and `fetch_site_rejected` in exact rewrite. The explicit asset exemption survives; qualify the universal assertions as above. |
> | C4 | **Resolved** | Blocked commit, write failure, sync failure and directory-sync failure tests are explicitly planned for ordinary and supervised execution and referenced by VM A. |
>
> The fault layer can establish commit ordering and failure behavior **provided injection targets the relevant commit and confirms the hook was reached**. These remain prospective tests, not executed evidence. I treated the SQLite 3.53.2 `fsync` statement as the author’s claim. VM resets are correctly described as guest-crash evidence, not power-loss proof.
>
> Remaining **21b durable-state work is blocked by P93-C1/C2**. Proxy implementation has no remaining substantive design blocker; correct the test wording and preserve 9.3’s optional fetch-metadata check in pass-through mode. I found no independent blocker for **21d or 21c**, but PLAN’s overall accepted-design gate remains unmet. I have neither selected nor endorsed Q1–Q6.
>
> No concrete private hostname, LAN address, account, deployment-specific header, secret path, credential, catalog identifier or operational count was found in the diff. `git diff --check` passed.
>
> **This review was read-only, with no network requests. No files were created, edited or committed.**

---

## Part 2 — Response matrix

| # | Finding | Response | Status |
|---|---|---|---|
| P93-C1 | `sqlite3_close_v2` can return before a zombie connection's files are closed | Agreed. The desk never calls `sqlite3_close_v2`. It closes with `sqlite3_close`, which rusqlite 0.40.2's `Connection::close` and `Drop` call (checked in its source). That call closes the files before returning, or returns `SQLITE_BUSY` and leaves the connection open. The name's count falls only when the close succeeds. On an error, the connection and its registration are kept, and a connection dropped without a successful close keeps its registration for the process. Ownership: statements, BLOB handles and backups borrow their connection in rusqlite, and `Connection::close` flushes the statement cache. A source check refuses `sqlite3_close_v2` and raw handle-making calls outside the VFS module. A failed open is closed by rusqlite before it returns, and the reservation is released after `open` returns, with or without a handle. The backup keeps its directory and file descriptors open until the end. New tests: `busy_close_keeps_registration` (raw statement, raw backup), `failed_open_without_handle_releases_reservation` and `no_deferred_close_or_raw_handles_in_source`. | Resolved |
| P93-C2 | Another account could replace the private file before publication, and any filesystem was accepted | Agreed, both fixes. The destination directory must now be trusted: it is opened by descriptor from `/` with the state root's ancestor rules, and must be owned by the service user and not writable by group or others, with no sticky exception. Its filesystem must be a local disk filesystem on a short list (ext4, XFS, Btrfs, ZFS, F2FS), because WAL needs POSIX locks and `fsync` must reach storage. Durability is qualified to what the filesystem and storage make of an acknowledged `fsync`. Publication now binds the inode: the private file's descriptor is kept, its identity is checked before and after the immutable check, and `linkat()` links `/proc/self/fd/<descriptor>` with `AT_SYMLINK_FOLLOW`. Substitution makes the command fail without publishing or removing anything. A failed file fsync publishes nothing, and a failed directory fsync after the link is reported as possibly not durable. The no-replacement policy is kept. New tests cover substitution, untrusted destinations, unsupported filesystems and both sync failures. | Resolved |
| P93-C3 | Two test statements were broader than the design | Agreed. The backup tests now say that after a kill before the link nothing exists at the requested name, and that after the link it holds the flagged copy. The 401 statement in 9.5 and the tests is limited to protected routes, and the four fixed asset routes are still served by `GET` and `HEAD`. Step 4 of the check order also keeps 9.3's optional fetch-metadata check in pass-through mode: a missing header is accepted, and a `cross-site` one is refused with `fetch_site_rejected`. That case is tested too. | Resolved |

**Mutation notes.** Documents only.

**Verification.** `git diff --check` passes. The new text was searched
for private hostnames, addresses, paths, account names, header names of
a real deployment and catalog identifiers, and none was found.
