# GPT-6 Astra review P221: Task 28 Part B2, fixes for review P219

- **Review:** GPT-6 Astra, round P221 (2026-11-08), in its own worktree,
  of `git diff 878d732..4e43036`: the answers to P219, made by Opus 5.5
  through a helper session, on the account helper `ud-xfer` and its desk
  side: an `unsettled` answer after a rename, a per-item lock, adoption
  only of created entries, request-wide budgets, exact result sets,
  Stop before every mutating request, exchange of an uncomparable
  destination, and mount ids. Code read only; the reviewer did not
  compile or run the tests.
- **Verdict:** **changes required**, with six findings (P221-C1 to C6)
  and non-blocking notes. P219-C4 to C7 were found closed. No private
  operational material was found.
- **Responses:** Opus 5.5 made the fixes, through a helper session, in
  the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`4e43036`.

---

## Part 1 — Review text (P221)

> **CHANGES REQUIRED**
>
> Reviewed `878d732..4e43036`, including P219 Part 2. P219-C4, C5, C6 and C7 are closed by source inspection. C1’s explicit `Unsettled` handling is corrected, but C1/C2 remain incomplete together. C3, C8 and C9 have remaining routes below.
>
> 1. **P221-C1 — High: releasing the lock does not establish durability.**
>
>    References: update-desk/crates/ud-xfer/src/host.rs:1784; update-desk/crates/ud-xfer/src/host.rs:1796; update-desk/crates/ud-exec/src/account_copy.rs:773; update-desk/crates/ud-exec/src/account_copy.rs:1101; update-desk/docs/DESIGN.md:11578.
>
>    A post-rename lookup failure returns before parent sync; a failed sync also returns and drops the lock. If that `Unsettled` answer is lost, reconciliation acquires the now-free lock, recognizes the resulting inodes and clears the journal as `Done`. The restore can therefore continue without established durability. Termination between rename and sync has the same consequence.
>
>    **Suggested fix:** distinguish namespace agreement from durable completion. When completion cannot be proved, retain the journal and quarantine rather than automatically accepting namespace-only status as `Done`. Alternatively, add an explicit durability-establishing recovery operation. The new DESIGN “honest limit” does not satisfy the chosen through-sync guarantee. Add a lost-answer test combined with each post-rename fault.
>
> 2. **P221-C2 — High: status can overtake a mutating helper before it acquires the lock.**
>
>    References: update-desk/crates/ud-xfer/src/host.rs:1221; update-desk/crates/ud-xfer/src/host.rs:1714; update-desk/crates/ud-exec/src/account_copy.rs:777.
>
>    A rename reads and validates its entire request before acquiring the lock. Pause a `How::Remove` request immediately before that acquisition, then lose its connection. Status can acquire the lock first, report the original namespace, and cause reconciliation to clear `pending` as `NotDone`. The original helper can subsequently resume, acquire the lock and remove the destination without a journal. No staged-copy cleanup prevents this removal.
>
>    **Suggested fix:** establish admission ordering, such as a lock-acquired handshake before the desk sends the mutating body, with fencing against late execution. Moving acquisition earlier alone does not prove an earlier request has reached it. Test a pause before acquisition, particularly for `How::Remove`.
>
> 3. **P221-C3 — High: the lock pathname can resolve to a different inode while the original helper still runs.**
>
>    References: update-desk/crates/ud-xfer/src/host.rs:480; update-desk/crates/ud-xfer/src/host.rs:488; update-desk/crates/ud-xfer/src/host.rs:507; update-desk/crates/ud-xfer/src/host.rs:1768; update-desk/crates/ud-root-proto/src/paths.rs:83.
>
>    The parent/ancestor checks are applied, but the namespace remains replaceable by the account. Unlinking or renaming the lock file lets status create and lock a different inode while the original mutation holds the old one.
>
>    The helper can also cause this itself: an allowed restore of `$HOME/.local` exchanges an ancestor of its lock directory. Status then opens or creates the lock inside the replacement `.local`, bypassing the lock held in the displaced tree—even while the rename is paused before sync.
>
>    **Suggested fix:** preserve a stable lock namespace and identity across requests, exclude its directory and ancestors from restore targets, and quarantine on identity replacement. Keep the chosen per-item locking design. Test both replacement by another account process and a restore overlapping the lock location.
>
> 4. **P221-C4 — High: a directory substituted after successful `mkdirat` is still adopted and deleted.**
>
>    References: update-desk/crates/ud-xfer/src/host.rs:1506; update-desk/crates/ud-xfer/src/host.rs:1508; update-desk/crates/ud-xfer/src/host.rs:1513; update-desk/crates/ud-xfer/src/host.rs:1644.
>
>    The C3 fix handles creation returning `EEXIST`, but successful directory creation does not return the descriptor subsequently adopted. Another account process can replace the newly created empty sibling with a valuable directory between `mkdirat` and `open_dir_at`. The helper records the replacement’s inode as `made`; a later malformed entry or read failure recursively deletes that directory.
>
>    **Suggested fix:** do not treat a post-creation pathname lookup as proof of ownership. Establish and retain a trustworthy creation identity; where ownership cannot be established, leave the entry for inspection rather than recursively cleaning it. Add a synchronized test after successful `mkdirat`, before the open.
>
> 5. **P221-C5 — High: staging accepts a mounted top directory as its mount baseline.**
>
>    References: update-desk/crates/ud-xfer/src/host.rs:1508; update-desk/crates/ud-xfer/src/host.rs:1527; update-desk/crates/ud-xfer/src/host.rs:1405; update-desk/crates/ud-xfer/src/host.rs:1616.
>
>    Stage discards the parent’s metadata and never compares the newly opened top directory’s mount ID with that parent. If another process bind-mounts an external directory over the newly created sibling before its open, that mounted directory becomes `top_meta`. Subsequent relative opens compare against this incorrect baseline, allowing restore files to be created inside the external directory. Later rename verification cannot undo those writes.
>
>    **Suggested fix:** carry the parent metadata into `build_copy` and verify the top descriptor’s mount before adoption or child creation. Audit subsequent opens against that established boundary. Extend the namespace tests to cover a mount introduced between top creation and opening.
>
> 6. **P221-C6 — Medium: an early unreadable entry hides a later bind mount.**
>
>    References: update-desk/crates/ud-xfer/src/host.rs:716; update-desk/crates/ud-xfer/src/host.rs:750; update-desk/crates/ud-xfer/src/host.rs:1368; update-desk/crates/ud-xfer/src/host.rs:1762.
>
>    Put a FIFO named `a` and a bind-mounted directory named `z` inside the destination. The sorted walk stops at `a` and returns a soft refusal, which status converts to `Unreadable`; it never inspects `z`. Rename checks the staged copy and destination inode, then exchanges the destination containing the mount. This bypasses the chosen rule that a bind mount inside the destination blocks restore. Discard eventually refuses at the mount, after potentially deleting preceding contents.
>
>    **Suggested fix:** separate content comparability from mount-safety validation. Do not authorize replacement from an aborted content walk unless mount safety has independently been established. Add FIFO-before-mount and unreadable-directory-containing-mount cases.
>
> Non-blocking notes:
>
> - The request budgets, duplicate-inclusive 2 GiB accounting, blob-to-entry binding, exact stage/status result sets, manifest-bound journal paths and added Stop checks address their original findings. Frame lengths are checked before payload allocation.
> - Holding the unchanged lock indefinitely produces bounded `Busy` handling and quarantine, as intended. The wait bounds and new protocol messages are reasonable; the problems are ordering, identity and durability.
> - Keeping explicit `Unsettled` results journalled without automatic continuation is appropriate.
> - The ordinary mode-0000 deletion path checks the `O_PATH` descriptor before `/proc/self/fd` chmod and checks the reopened directory afterward. I found no separate defect in that path under a normal procfs.
> - Configuration-scoped test hooks are reasonable. Add a positive artifact check proving a hook-enabled linked binary retains the release marker; the negative release scan alone does not establish that.
> - Existing tests cover the principal happy and refusal paths, but omit the races above. The combined unreadable-entry test stops at its first failure, so it does not independently exercise every listed cause.
> - DESIGN and PLAN describe the intended fixes, but their blanket closure claims exceed the implementation. No separate Parts A–C or Part B first-slice regression, or private operational material, was identified in the reviewed diff. Reported test and release results were not independently verified.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5, through a helper session)

The findings are answered under an explicit threat model, now a section
of DESIGN 14.5 *As built (PLAN Task 28 Part B2)*. C1, C2, C3's in-scope
case, C5 and C6 are fixed. C4 is out of scope under the model, with a
cheap improvement made anyway. PLAN Task 28 has a *Review P221* entry,
and P219's entry now marks what that round did not close.

**The threat model** (designer's call, the coordinator's). `ud-xfer`
runs as the item's account, with exactly that account's privileges. A
race by another process of the same account can only affect what that
account could already change or delete itself. It cannot reach another
account, root or the desk.

The helper must still never act with more than the account's
privileges. The desk must never conclude *done* or *restored* on
evidence a race or a failure could fake; it quarantines instead.

Benign failures are in scope: crashes, lost answers, paused or slow
helpers, a helper still running after its connection was lost, and
mounts made by root, who is trusted. Making the helper's own handling
atomic against a hostile process of the same account is not.

| Finding | Response | Where |
|---|---|---|
| P221-C1 releasing the lock does not establish durability | Under the lock, every `status` syncs each existing parent before reporting on the path. If a sync fails it answers `unsettled`, and the desk keeps the journal and quarantines. The earlier "honest limit" is removed. | `ud-xfer/src/host.rs`, `ud-exec/src/account_copy.rs`, tests |
| P221-C2 status can overtake a mutating helper before it acquires the lock | Stage, rename and discard take the lock, then answer `locked`, and the desk sends the request body only after that. A `busy` or refused answer means nothing more is sent. The body must start within 30 seconds, read unbuffered, or the helper answers `expired` without changing anything. | `ud-xfer/src/host.rs`, `ud-xfer/src/proto.rs`, `ud-exec/src/account_copy.rs`, tests |
| P221-C3 the lock pathname can resolve to a different inode | The lock moves to the account's runtime directory, `/run/user/<uid>/update-desk-xfer/<item>.lock`, which must be the account's own and mode 0700. A missing runtime directory refuses, pointing at lingering. A request naming a path at, under or above the runtime directory is refused, so no restore can move the lock. Backup takes the lock too. The lock stays open, and before the final answer its path must still name the same inode, or the answer is `unsettled`. | `ud-xfer/src/host.rs`, `ud-exec/src/account_copy.rs`, tests |
| P221-C4 a directory substituted after `mkdirat` is adopted and deleted | **Out of scope** under the threat model: only a process of the same account could substitute it, and that account could delete the directory itself, so no privilege is gained. As a cheap improvement, the opened top is adopted only if it is the account's, carries no group, other or special bits except an inherited setgid, is on the parent's mount, and is empty. Otherwise it is left alone with `staging_entry`. | `ud-xfer/src/host.rs`, tests |
| P221-C5 staging accepts a mounted top directory as its mount baseline | Mounts need root, so a race here is outside the model, but the check is cheap: `build_copy` receives the parent's metadata and checks the top's mount id before adopting it or building inside it. | `ud-xfer/src/host.rs`, tests |
| P221-C6 an early unreadable entry hides a later bind mount | When the content walk stops early, `unreadable` is answered only after a separate mount-safety walk of the whole destination. A directory the account cannot list is checked against `/proc/self/mountinfo`; without `/proc`, status refuses with `io`. | `ud-xfer/src/host.rs`, tests |
| Notes (a positive marker check; split the combined test; closure claims) | The test-hooks marker is kept linked and checked positively on a hook-enabled static release. The unreadable-entry test is split by cause. DESIGN and PLAN's closure claims are corrected. | `ud-xfer/src/host.rs`, `ud-xfer/tests/release.rs`, tests, docs |

### Notes

- **Designer's calls:**
  - only the parent is synced, because a copy's contents are all synced before the rename and a destination of mode 0000 could not be opened to sync;
  - a 30-second body deadline, with `expired`;
  - `XDG_RUNTIME_DIR` is used only when it equals `/run/user/<uid>`;
  - the `mountinfo` fallback;
  - a stage that ends `unsettled` leaves its copies recorded and sends no discard;
  - the desk may wait up to its request limit for `locked`.
- **Tests:** fourteen tests were added:
  - a `Remove` paused before its lock with its connection lost, and late or never-sent bodies;
  - the runtime-directory checks and the overlap refusal;
  - a lock replaced while held;
  - a directory substituted after creation left alone;
  - a status that cannot sync;
  - namespace cases with a FIFO before a mount and a mount inside a closed directory;
  - run-level cases combining a lost answer with a lookup failure, a sync failure, and a helper death between rename and sync, each with the status's sync succeeding and failing;
  - a rename never admitted, sent only its hello;
  - a stage whose lock was replaced;
  - three unit tests.

  The fake transport now streams in both directions.

### Verification

The helper ran fmt, clippy (workspace, and `ud-xfer` with and without test hooks), both static release builds with their marker checks, and the privacy scan; all were clean. Opus 5.5 reran on the build host:
- fmt clean;
- `cargo test --locked --workspace --no-fail-fast`: 2210 passed, 0 failed, 17 ignored (13 environment-gated tests, the two real-Pi tests deferred to the VM stage, and the account helper's two release scans);
- all 310 root-ns tests passed.

A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
