# GPT-6 Astra review P219: Task 28 Part B2, the account helper

- **Review:** GPT-6 Astra, round P219 (2026-11-08), in its own worktree,
  of `git diff 0d30961..7f6bc85`: PLAN Task 28 Part B2's first slice,
  made by Opus 5.5 through a helper session. A new static program,
  `ud-xfer`, run as the item's account without sudo, streams user-level
  backups to the desk and restores them by one journalled rename; the
  desk keeps the copies and the run state machine uses them for
  user-level items. Code read only; the reviewer did not compile or run
  the tests.
- **Verdict:** **changes required**, with nine findings (P219-C1 to C9)
  and non-blocking notes. No private operational material was found.
- **Responses:** Opus 5.5 made the fixes, through a helper session, in
  the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes. Line numbers
refer to `7f6bc85`.

---

## Part 1 — Review text (P219)

> **CHANGES REQUIRED**
>
> Reviewed `0d30961..7f6bc85`, “feat: user-level backups through the account helper ud-xfer.” C2/P218 changes and the accepted owner decisions were excluded.
>
> 1. **P219-C1 — High: post-rename failures incorrectly clear the journal.**\
>    References: update-desk/crates/ud-xfer/src/host.rs:1367; update-desk/crates/ud-xfer/src/host.rs:1371; update-desk/crates/ud-exec/src/account_copy.rs:859.\
>    After `renameat2` succeeds, either subsequent identity lookup or the parent `fsync` can fail. These failures become `Refused(Io)`, which the desk interprets as “nothing renamed”: it clears `pending` and attempts copy cleanup. An exchange then leaves the displaced entry recorded as the wrong inode and role; a removal can leave it completely unrecorded.\
>    **Fix:** distinguish failures before mutation from failures after mutation may have occurred. Preserve the pending journal for the latter, including durability failures. Add fault cases immediately after rename and at parent sync.
>
> 2. **P219-C2 — High: reconciliation does not establish that the original helper has stopped.**\
>    References: update-desk/crates/ud-adapters/src/transport/ssh.rs:329; update-desk/crates/ud-adapters/src/transport/process.rs:171; update-desk/crates/ud-exec/src/account_copy.rs:605; update-desk/crates/ud-exec/src/account_copy.rs:612.\
>    A timeout kills the local SSH process group; it does not prove the remote helper has terminated. A delayed helper can remain immediately before its rename while a second connection’s `status` reports the original namespace. Reconciliation declares `NotDone`, clears the journal, and starts cleanup, although the original rename can still happen. Likewise, observing the resulting namespace does not prove that the original helper completed its parent sync.\
>    **Fix:** establish remote operation termination or serialization before treating status as final. Keep unresolved operations journalled and quarantined. Test a helper paused before rename and after rename but before sync; the existing lost-answer test simulates failure only after `serve` returns.
>
> 3. **P219-C3 — High: failed-stage cleanup can delete an entry the helper did not create.**\
>    References: update-desk/crates/ud-xfer/src/host.rs:1226; update-desk/crates/ud-xfer/src/host.rs:1230; update-desk/crates/ud-xfer/src/host.rs:1245.\
>    After checking that the sibling is absent, `build_copy` can wait for input. Another account process can place a valuable directory at that name. Creation then fails, but the code reads the foreign directory’s inode, adds it to `made`, and recursively removes it. The comment asserting that whatever occupies the name belongs to this request is false.\
>    **Fix:** track ownership from successful creation, retaining the created inode even when construction fails. Never adopt an inode discovered after failure. Add a synchronized real-filesystem race test.
>
> 4. **P219-C4 — High: aggregate entry, metadata, and stored-file bounds are not enforced while receiving.**\
>    References: update-desk/crates/ud-exec/src/account_copy.rs:274; update-desk/crates/ud-exec/src/account_copy.rs:469; update-desk/crates/ud-exec/src/account_copy.rs:478; update-desk/crates/ud-xfer/src/host.rs:1214; update-desk/crates/ud-xfer/src/host.rs:1285.\
>    The desk accumulates entries without the 100,000-entry or 40 MiB metadata limits. It also accepts arbitrary `Data`/`Hashed` sequences without requiring a corresponding manifest entry: a hostile host can create large numbers of distinct tiny blob files, then finish with an empty path manifest. Those unreferenced files remain. The overall wire cap does not bound filesystem allocation or inode consumption as intended.\
>    On the helper, stage counts entries per path rather than per request, and rename collects up to 100,000 individually bounded JSON frames before validating them, without a cumulative metadata budget.\
>    **Fix:** enforce shared request-wide budgets before accumulating or writing; bound completed blobs and bind them to declared entries; reject or remove unreferenced content. Apply equivalent accounting to stage, rename, and status receivers.
>
> 5. **P219-C5 — High: a valid manifest can amplify restore beyond 2 GiB.**\
>    References: update-desk/crates/ud-xfer/src/desk.rs:87; update-desk/crates/ud-xfer/src/proto.rs:602; update-desk/crates/ud-exec/src/account_copy.rs:491; update-desk/crates/ud-exec/src/account_copy.rs:366; update-desk/crates/ud-xfer/src/host.rs:1035.\
>    Manifest validation limits unique stored content, while the chosen policy counts every file’s streamed bytes. A hostile host can stream one 1 GiB blob and reference it from three files. The desk accepts the manifest and later streams 3 GiB during restore. More references amplify this further, and the helper has no aggregate stage-byte limit.\
>    **Fix:** validate the checked sum of all file sizes, including duplicate content, against 2 GiB. Independently enforce that total while staging. Keep deduplication solely as a storage optimization.
>
> 6. **P219-C6 — Medium: unsolicited stage results become destructive cleanup instructions.**\
>    References: update-desk/crates/ud-exec/src/account_copy.rs:392; update-desk/crates/ud-exec/src/account_copy.rs:404; update-desk/crates/ud-exec/src/account_copy.rs:809; update-desk/crates/ud-exec/src/account_copy.rs:944.\
>    `stage` accepts arbitrary result paths and checks only that every requested path appears. Extra paths are persisted into `restore.json`. After a successful restore, `discard` sends deletion requests for those extra paths’ siblings, including paths outside the item’s manifest.\
>    **Fix:** require exactly the requested stage-result set, reject duplicates and unexpected paths, and validate journal paths against the manifest before mutation. Tighten status framing similarly.
>
> 7. **P219-C7 — High: new mutating requests can be sent after Stop.**\
>    References: update-desk/crates/ud-exec/src/run.rs:1923; update-desk/crates/ud-exec/src/run.rs:1942; update-desk/crates/ud-exec/src/account_copy.rs:674; update-desk/crates/ud-exec/src/account_copy.rs:944.\
>    If Stop arrives during the awaited release check, `desk_backup` still starts the helper, including its filesystem probe. Cleanup also checks the gate once before loops: Stop during the first discard does not prevent subsequent discards. Several restore error branches call cleanup without another gate. This contradicts the new design’s explicit Stop guarantee.\
>    **Fix:** pass admission checking through cleanup and check before each new mutating request, including after awaited prerequisite operations. Test Stop during release checking and between two discards.
>
> 8. **P219-C8 — Medium: an unsupported current entry prevents an otherwise possible rollback.**\
>    References: update-desk/crates/ud-xfer/src/host.rs:499; update-desk/crates/ud-xfer/src/host.rs:530; update-desk/crates/ud-xfer/src/host.rs:1023; update-desk/crates/ud-exec/src/account_copy.rs:737.\
>    Restore requires a successful full walk of the damaged destination before planning replacement. If an update adds a FIFO, leaves a socket, introduces a hard link, or makes a directory unreadable, that walk refuses and no replacement is attempted—even with a valid backup and usable parent. The accepted whole-entry replacement behavior should handle such damage.\
>    **Fix:** distinguish “cannot establish equality with the backup” from “cannot safely identify or replace the destination.” Preserve parent and mount safety checks, but allow an identified destination to be exchanged when its contents cannot be compared. Keep final verification strict.
>
> 9. **P219-C9 — High: device-number checks do not prevent same-filesystem mount traversal.**\
>    References: update-desk/crates/ud-xfer/src/host.rs:178; update-desk/crates/ud-xfer/src/host.rs:443; update-desk/crates/ud-xfer/src/host.rs:776.\
>    Traversal and deletion compare device numbers, without checking mount identity. A bind mount beneath the item can expose another directory on the same filesystem and pass these checks. After restoring the item, discarding its displaced tree can recurse into that bind mount and delete the external directory’s contents before failing to remove the mountpoint.\
>    **Fix:** enforce mount boundaries using mount IDs or suitable `openat2` resolution flags throughout traversal, staging, and deletion. Add a real-filesystem bind-mount test that verifies external contents remain untouched.
>
> Non-blocking notes:
>
> - The separate helper, one-operation requests, Linux-only first slice, and desk-owned journal are reasonable choices. Mirroring the root implementation is acceptable temporarily, but it does not establish equivalent guarantees; the findings above need dedicated coverage.
> - The attribute policy is reasonable with its documented label limitation. Add actual `user.*`, access/default ACL, inherited-ACL, and supplementary-group round-trip tests; the current filesystem tests principally exercise modes and contents.
> - The parent/ancestor ownership rule correctly distinguishes an account-owned immediate parent from root-owned sticky shared ancestors. Ordinary symlink and hard-link refusals are present. Host `status` contains no explicit filesystem mutations; reconciliation intentionally updates the desk’s journal.
> - Desk storage uses descriptor-relative directories and locally computed content hashes. Pruning relies on the surrounding host/account run lock; `prune` itself cannot distinguish an active manifest-less backup from an abandoned one. Preserve that calling invariant.
> - Intended transfer bytes bypass Pi’s tools and transcripts. The screen cannot prevent Pi from invoking the executable through a script or constructed command. That grants no additional OS privilege or direct access to remote desk backups, but “Pi has no route” in update-desk/crates/ud-exec/src/account_copy.rs:12 overstates the boundary.
> - PLAN and DESIGN agree on the B2b deferrals. The protocol comment at update-desk/crates/ud-xfer/src/proto.rs:19 describes backup entry-before-data ordering, whereas the implementation sends file data/hashes before the path’s entries; correct that documentation.
> - I found no private operational material in the reviewed diff. No additional Parts A–C regression was identified through source inspection; test execution and static-release verification remain unverified.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5, through a helper session)

All nine findings and the review's notes are accepted and fixed. DESIGN
14.5 *As built (PLAN Task 28 Part B2)* marks each change with its
finding. PLAN Task 28 has a *Review P219* entry. Nothing is installed
yet, so the protocol changes stay within `ud-xfer/1`.

| Finding | Response | Where |
|---|---|---|
| P219-C1 post-rename failures incorrectly clear the journal | After `renameat2` succeeds, a failed lookup or parent sync answers `unsettled`, not a refusal; a failure of the rename itself still refuses. On `unsettled` the desk keeps the journal, sends nothing more, and the item ends *failed, not restored*. | `ud-xfer/src/host.rs`, `ud-exec/src/account_copy.rs`, tests |
| P219-C2 reconciliation does not establish that the original helper has stopped | **Per-item lock** (designer's call, the coordinator's). Stage, rename, discard and status each take an exclusive `flock` on a per-item lock file, and a mutating helper releases it only after its parent sync. Status waits up to the request's bound, then answers `busy`. On `busy` the desk settles nothing and keeps the journal; the item ends not restored, so it is quarantined. | `ud-xfer/src/host.rs`, `ud-exec/src/account_copy.rs`, tests |
| P219-C3 failed-stage cleanup can delete an entry the helper did not create | A copy's top is adopted only right after its own successful creation. A name taken after the check gives `staging_entry` and is never adopted or removed. | `ud-xfer/src/host.rs`, tests |
| P219-C4 aggregate entry, metadata and stored-file bounds are not enforced while receiving | One budget per request or answer covers 100,000 entries, 40 MiB of metadata and 2 GiB. It is applied in the helper's stage and rename and in the desk's status and backup receivers. At each path's end, the files streamed must be exactly those its entries name, or the backup fails and its run directory is removed. | `ud-xfer/src/proto.rs`, `ud-xfer/src/host.rs`, `ud-exec/src/account_copy.rs`, tests |
| P219-C5 a valid manifest can amplify restore beyond 2 GiB | The total counts every file, duplicates included. It is checked when paths are validated, in the manifest's validation and at backup, and the helper's stage charges each file's size before reading its bytes. | `ud-xfer/src/proto.rs`, `ud-xfer/src/desk.rs`, `ud-exec/src/account_copy.rs`, tests |
| P219-C6 unsolicited stage results become destructive cleanup instructions | A stage answer must name exactly the requested paths, in order, and status framing follows the same rule. The journal is checked against the manifest before restore, discard and reconciliation. | `ud-exec/src/account_copy.rs`, `ud-xfer/src/desk.rs`, tests |
| P219-C7 new mutating requests can be sent after Stop | A gate check follows the awaited release check. Cleanup and discard take the gate and check it before each request. | `ud-exec/src/run.rs`, `ud-exec/src/account_copy.rs`, tests |
| P219-C8 an unsupported current entry prevents an otherwise possible rollback | Status reports an `unreadable` destination when it cannot compare contents; an unsafe destination still refuses. The desk then exchanges the whole destination, and final verification stays strict. A mode-0000 directory can be removed. | `ud-xfer/src/host.rs`, `ud-exec/src/account_copy.rs`, tests |
| P219-C9 device-number checks do not prevent same-filesystem mount traversal | Every look uses `statx` with `STATX_MNT_ID`, and device and mount id are compared, by name and again through the opened descriptor, in the walk, in relative opens and in tree removal. A kernel that does not report mount ids gives `io`. | `ud-xfer/src/host.rs`, tests |
| Notes (attribute round trips; "Pi has no route"; the ordering comment; `prune`'s invariant) | Attribute tests cover `user.*`, access and default ACLs, inherited ACLs and a supplementary group. The boundary wording is an honest limit: Pi could run the executable through a script, which grants no extra privilege or access to desk backups. The protocol comment is corrected. `prune`'s reliance on the run lock is documented. | `ud-xfer/tests/helper.rs`, `ud-exec/src/account_copy.rs`, `ud-xfer/src/proto.rs`, `ud-xfer/src/desk.rs` |

### Notes

- **Designer's calls:**
  - The lock file is `$HOME/.local/state/update-desk/xfer/<item-hex>.lock`, under the same parent and ancestor rules; its directories are created 0700 and it is never removed. `HOME` comes from the login.
  - `Hello` gains `item` and `wait_ms`, at most ten minutes, and there are new `Busy`, `Unsettled` and `Unreadable` answers.
  - During a run the desk waits its per-call timeout, capped at two minutes, and reconciliation waits half its timeout.
  - A bind mount inside the destination is a mount-safety refusal, so restore stays blocked; as a side effect, a bind mount at the item path itself is now refused.
  - On `unsettled`, the owner's reconciliation settles the item later; the desk does not settle it automatically.
  - Test hooks are a feature carried on the configuration, with a marker `UD-XFER-TEST-HOOKS-BUILT` that the release scan checks.
- **Tests:** eighteen tests were added:
  - helper tests for C1 to C5 and C8, attribute round trips and the request grammar, including a deterministic pause before the rename and before the sync with a status and discard racing it, and a synchronized creation race on a real filesystem;
  - a namespace test with a same-device bind mount under the item, where external contents stay untouched;
  - eight run-level tests, one or more for each of C1, C2, C4, C6, C7 and C8;
  - two unit tests for the 2 GiB total and the journal's paths.

### Verification

The helper ran fmt, clippy for the workspace and for `ud-xfer` with and without test hooks, the static release build with its scan (no interpreter, no hook markers), and the privacy scan; all were clean. Opus 5.5 reran on the build host:
- fmt clean;
- `cargo test --locked --workspace --no-fail-fast`: 2196 passed, 0 failed, 16 ignored (13 environment-gated tests, the two real-Pi tests deferred to the VM stage, and the account helper's release scan);
- all 310 root-ns tests passed.

A search of the changed and new files found no private host names, addresses, account names, thread ids or local paths.
