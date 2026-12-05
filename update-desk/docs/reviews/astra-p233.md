# GPT-6 Astra review P233: Task 28 Part B2d, first slice, and owner decision 49

- **Review:** GPT-6 Astra, round P233 (2026-11-09), in its own worktree,
  of `git diff 423a988..c2a250d`:
  - `3a3c4ad`, owner decision 49 (DESIGN 13 row 49 and a REQUIREMENTS
    bullet), reviewed for whether the code implements it;
  - `c2a250d`, Part B2d's first slice, made by Opus 5.5 through a helper
    session: the root wrapper's read-only verbs `path-mounts` and
    `path-read`, and root-read confirmation of user-level backups and
    restores, classified at the run's start.
  - Code read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with three findings and non-blocking
  notes. P233-C1 and C2 are high; C3 is medium. No private operational
  material was found.
- **Responses:** Opus 5.5, through a helper session, in the commit that
  adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's worktree are written as repository paths, and trailing double
spaces (Markdown line breaks) are written as backslashes. Line numbers
refer to `c2a250d`.

---

## Part 1 — Review text (P233)

> CHANGES REQUIRED
>
> Reviewed `423a988..c2a250d`. References below are into `c2a250d`.
>
> 1. **P233-C1 — High: an account-controlled mount can select the labelled path.**\
>    update-desk/crates/ud-root-proto/src/rootread.rs:228 treats every listed network filesystem as `NotReadable`, without establishing whether its presence is controlled by the item’s account. For example, with an existing `noauto,user` NFS entry at `/home/demo/storage`, the account can mount it before classification of `/home/demo/storage/app`. Without that mount the path is readable; with it, update-desk/crates/ud-exec/src/run.rs:1568 freezes it as unconfirmed and skips its root confirmation. The account can then forge the helper’s backup and restore evidence.
>
>    This requires neither control-account access nor a race. Root choosing the permitted mount does not make the account’s runtime choice to mount it independent evidence. update-desk/docs/DESIGN.md:13047 acknowledges the mechanism but incorrectly exempts it from the coordinator’s rule. Classification needs trusted policy or provenance that the item’s account cannot change; filesystem type alone is insufficient.
>
> 2. **P233-C2 — High: the walk triggers unmounted automounts before validating the resulting filesystem.**\
>    update-desk/crates/ud-root/src/rootread.rs:340 and update-desk/crates/ud-root/src/rootread.rs:615 accept an `autofs` directory and open it using `O_RDONLY | O_DIRECTORY`. `AT_NO_AUTOMOUNT` protects the preceding `statx`, not this subsequent `openat`.
>
>    With an unmounted automount above the requested path, that open triggers the mount and can wait on its backing filesystem. The later identity check can reject the result only after the open returns. This is a deterministic benign configuration, not decision 45’s mount-between-check-and-open timing residual. A userspace deadline cannot interrupt the blocked syscall, and SIGKILL does not guarantee immediate termination of uninterruptible kernel I/O.
>
>    Refuse unresolved automounts before opening them, or use traversal that cannot trigger them. The documentation’s “no automount fires” claim also needs correction.
>
> 3. **P233-C3 — Medium: FUSE block-filesystem subtypes bypass the FUSE refusal.**\
>    update-desk/crates/ud-root-proto/src/rootread.rs:193 recognizes `fuse`, `fuseblk`, and `fuse.*`, but omits Linux’s `fuseblk.<subtype>` form. Such a type passes `fs_type_ok`, is classified readable even with `user_id=0`, and passes `unread_fs`.
>
>    For an item below that mount, both walks enter it; `path-read` can read through the FUSE daemon and report a root-confirmed digest instead of applying the required FUSE handling. Recognize `fuseblk.*` consistently in classification and refusal, and cover it in the mount tests.
>
> **Non-blocking notes**
>
> - Ordinary account-mounted FUSE, including `allow_other`, stays readable-classified and is subsequently refused. The parser reads the superblock’s `user_id`; I found no ordinary `fusermount` option route that turns that into UID 0. The broader claim that an account cannot cause a network mount is false for C1’s configuration.
> - Snapshot-derived paths, run-scoped signing, sealed outcomes, control-login admission, ledger account recording, and restart/lift login selection appear consistent. The comparison uses the desk’s manifest and shared canonical digest, including kind, counts and bytes. Mixed items still read their confirmed subset and label normal terminal results.
> - Wrapper loss after the click does not trigger fallback; wrapper gain retains the snapshot’s labelled classification. Control-channel withholding, delay, replay and capability interference remain the accepted Task 28b residuals.
> - The documented before/after-read file-writing residual is appropriately bounded. I found no additional concrete lock-interleaving defect or private operational material. Release hooks are feature-gated in source; release binaries were not verified. The label is added in `end`, while stopped and uncertain paths bypass it, so “every end” is broader than the UI implementation.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5, through a helper session)

| Finding | Response | Where |
|---|---|---|
| P233-C1 an account-controlled mount can select the labelled path | `path-mounts` now reads root's own `/etc/fstab` and `/run/mount/utab` and reports `PathMount::user_mountable`. A path is user-mountable when any of these holds: an fstab entry with `user`, `user=`, `users`, `owner` or `group` has its mount point at or above the path, mounted or not; the path's current mount has a user entry's source; utab records the mount as a user's; or the mount point is under `/media` or `/run/media`, where udisks mounts for users. The classifier labels a path only when it is on a network file system, or a FUSE mount with `user_id=0`, **and** has no user mount route. A user-mountable mount is classed readable, so mounting it fails the read and never moves the path to the account's evidence. A missing fstab or utab reads as empty; an unreadable, oversized or malformed one refuses the class, so the backup fails. DESIGN's claim that an account cannot cause a network mount is corrected. | `ud-root/src/rootread.rs` (`UserRoutes`), `ud-root-proto/src/rootread.rs` (`reach`), DESIGN 14.5 *As built (PLAN Task 28 review P233)* |
| P233-C2 the walk triggers unmounted automounts before validating the resulting filesystem | The no-automount `statx` reports `STATX_ATTR_AUTOMOUNT`, and an unresolved automount point is refused before it is opened, in both verbs. Above or at the path the refusal is `file_system_unsupported`; inside the tree it is `entry_unsupported`. It fails closed: the backup fails until the home is mounted. Every directory is now opened `O_PATH \| O_NOFOLLOW` without `O_DIRECTORY`, checked again (same entry, a directory, not an automount point), and reopened as `.` only where its names are read. DESIGN cites the kernel behaviour this rests on: an `O_PATH` open has no lookup intent, so `follow_automount` mounts nothing, a lookup of `.` crosses nothing, and an open path pins its mount. The "no automount fires" wording is corrected. | `ud-root/src/rootread.rs`, DESIGN 14.5 |
| P233-C3 FUSE block-filesystem subtypes bypass the FUSE refusal | `fuse_fs` recognises `fuse`, `fuseblk`, `fuse.<x>` and `fuseblk.<x>`. It is the one test used by both the class and the read's refusal. | `ud-root-proto/src/rootread.rs` |

### Designer's calls

- **Residual, stated in DESIGN:** a user mount route that root's configuration grants but the wrapper cannot see, such as a polkit rule for udisks elsewhere, a sudo rule for `mount`, or a setuid helper. Through one, the account can still move a path to the label. That fails toward the label, the open side, which the page shows, and never toward a forged *restored* on a path classed readable.
- **The label on every end** (Astra's note): stopped and uncertain ends of a user-level item on a labelled path now carry the label too, both in what the run returns and in the stored run detail the page shows (`Store::note_uncertain_run`). The wording was not narrowed.

### Tests

- **Root-ns:**
  - a `user` fstab NFS entry, unmounted and mounted, classes readable both ways, and the mounted one fails the read;
  - a utab user mount, and the same source mounted elsewhere, do the same;
  - a root-made NFS mount with no route stays labelled;
  - a malformed fstab refuses the class;
  - an unresolved automount above the path, at it and inside the tree is refused;
  - `fuseblk.ntfs` is FUSE in both the class and the read.
- **Unit:** fstab and utab parsing; the mount table's sources and mount points; the FUSE family, including that `fusectl` is not FUSE.
- **Run:** a user-mountable NFS path is read and its mount fails the backup, unlabelled, while without the route it is labelled; the stopped and uncertain ends of a labelled item say so.

### Notes

- **Kernel checks left for the VM stage:** the root-ns namespace cannot make a real `autofs` trigger or a network mount, so those tests use stand-ins through the test hooks (`/hook/automount`, now in the release scan's list, and a source field in `/hook/fs-as`). PLAN Task 32's wrapper stage now names a real `autofs` map, a real `noexec` mount, and a report of the VM's polkit and sudo mount grants.
- **Visible changes:**
  - a path under a user mount route is always read as root, and its mount fails the backup;
  - an unmounted automount on an item's path ends *not started: backup failed* until it is mounted;
  - the wrapper's bytes changed again, so every host runs the install command again.
- Astra's other non-blocking notes needed no change. The control-channel residuals stay with PLAN Task 28b.
- Verification, rerun by the coordinator on the build host:
  - `cargo test --locked --workspace --no-fail-fast`: 2307 passed, 0 failed, 19 ignored; all 328 root-ns tests passed;
  - fmt, workspace clippy (all targets) and `ud-root` clippy with and without hooks pass;
  - the release builds and both marker scans pass for `ud-root` and `ud-xfer`.
