# GPT-6 Astra review P269: the layout rule for Task 28b Part 1's overlap check

- **Review:** GPT-6 Astra, round P269 (2026-11-15), in its own worktree,
  at `59957f4`. A structural question, not a case review: after the
  install's overlap failure returned as a new kind of alias in four
  rounds (P264-C1, P265, P267, P268), the coordinator asked for the
  acceptance rule as an allowlist of supported layouts, the finite list
  of alias sources in scope, the ordinary layouts that must pass, and
  the cost. Nothing was compiled or run.
- **Outcome:** **rule approved** (not the code at `59957f4`): only
  ordinary, uniquely mounted, byte-sensitive trees (local ext4 without
  casefold, case-sensitive XFS, tmpfs for `/tmp`), mount roots of `/`,
  one attachment per file system, no mounts at or below a compared path,
  established read-only before the first change; anything else is
  refused with nothing changed. P268-C3 may stay queued for the Lows.
  Estimated one round, two with corrections. No private operational
  material was found.
- **Responses:** Opus 5.5, through a helper session, builds the rule and
  answers P268 in `astra-p268.md` Part 2.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to `59957f4`.

---

## Part 1 — Review text (P269)

> **Acceptance rule: accept only ordinary, uniquely mounted, byte-sensitive directory trees whose topology is established before the first change. Refuse every unclassified layout.** Under this contract, the existing spelling and identity comparison can establish overlap; it need not understand arbitrary filesystem aliases.
>
> 1. **Concrete allowlist**
>
>    Apply the rule to both homes, existing or proposed, and every installation directory compared by `apart_from_installation`.
>
>    - **Path spelling and permissions:** retain `plain_path` and `real_path`: absolute ASCII components, no empty/`.`/`..` components, no symlinks, and root-owned ancestors writable by neither group nor others. See `update-desk/crates/ud-root-proto/src/bundle.rs:613`.
>    - **Filesystems:** allow local ext4 and XFS with proven byte-sensitive name lookup. For a deliberately simple contract, refuse an ext4 filesystem with the `casefold` feature enabled, even if its relevant directories are not currently case-folding. Refuse XFS with ASCII case-insensitive naming enabled. Allow ordinary tmpfs specifically for `/tmp`.
>    - **Mount roots:** every mount traversed by a compared path must have decoded mountinfo `root` exactly `/`. Refuse subtree roots, including bind-mounted directories and subvolume roots.
>    - **Unique attachment:** each filesystem involved must have only one mount attachment in the installer's mount namespace, identified by mountinfo device identity, consistently checked against filesystem identity. Refuse duplicate attachments, including whole-filesystem binds and repeated mounts. Mountinfo does **not** provide a dependable historical "this was a bind mount" flag; checking for the word `bind` is insufficient.
>    - **Mount placement:** allow mounts at **strict ancestors** of compared paths, such as `/home` or `/var`. Refuse mounts **at or below** either home or an installation directory. One explicit exception: `/tmp` itself may be a full-root, uniquely attached ext4, XFS or tmpfs mount; mounts beneath it still refuse.
>    - **Unknown evidence:** unreadable or ambiguous mount topology, unsupported filesystem types, or inability to establish naming attributes means refusal. Obtain this evidence read-only; do not install probing tools or create probe files first.
>
>    Unrelated `/proc`, `/sys`, `/dev`, `/run`, boot and data mounts need not meet this allowlist unless they intersect a compared tree or duplicate a filesystem involved in one.
>
>    Complete these checks before the first staging `mktemp` at `update-desk/crates/ud-root-proto/src/bundle.rs:900`. Then require the existing overlap checks to pass, including home versus home. The identity comparison remains useful, but its unrestricted "whatever aliases" claim at `update-desk/crates/ud-root-proto/src/bundle.rs:708` should become conditional on this contract.
>
> 2. **Finite alias scope**
>
>    I would assess acceptance against these categories:
>
>    - Lexical alternatives: repeated separators, dot components, trailing slashes.
>    - Symlinks, including ancestor links.
>    - Subtree binds, including a source strictly inside a home.
>    - Whole-filesystem binds, repeated mounts and recursive bind arrangements.
>    - Mounts inside, or directly on, compared directories.
>    - Overlay/union filesystems, subvolumes, network shares mounted repeatedly, FUSE and automount arrangements.
>    - Case-insensitive or Unicode-normalising name equivalence, including absent descendants.
>
>    **Yes: unchanged-state refusal outside the allowlist is sufficient for all these categories.** Supporting their non-overlapping instances is unnecessary. Unsupported filesystem families are rejected as families; they do not require successive alias detectors.
>
>    Ordinary file hard links do not alias directory ancestry; directory hard links are not an ordinary supported operation on the allowed filesystems. Corrupt filesystems, deliberately overlapping block-device mappings and a privileged administrator changing topology during installation are outside this static-layout contract. Root-owned ancestors establish the unprivileged boundary; they do not freeze root.
>
> 3. **Layouts that must pass this gate**
>
>    Assuming conventional, non-overlapping homes and the existing ownership checks pass:
>
>    | Layout | Result |
>    |---|---|
>    | One ext4 root filesystem, casefold feature disabled | Pass |
>    | One ordinary, case-sensitive XFS root filesystem | Pass |
>    | `/home` on its own ext4 or XFS partition/filesystem | Pass |
>    | `/var` on its own ext4 or XFS filesystem | Pass |
>    | Conventional Debian 13 VM, including LVM or encrypted block storage beneath ext4 and tmpfs `/tmp` | Pass |
>    | Debian merged-`/usr` layout | Pass: the compared `/usr/local/...` path does not traverse `/bin` or `/lib` symlinks |
>
>    The rule deliberately refuses Btrfs/ZFS layouts, overlay-root containers, network-backed homes, bind-mounted homes, individual home mountpoints, separate mounts directly on installation directories, and casefold-enabled ext4 volumes. It also refuses harmless duplicate mounts of an involved filesystem. **Those availability restrictions are acceptable for this bounded Part 1 contract**, provided the installer explains "unsupported layout; no installation changes made; sealing not performed."
>
>    "Debian 13" alone is not a filesystem guarantee; its conventional default layout must pass, while customised unsupported layouts may refuse.
>
> 4. **P268-C3**
>
>    **Yes, it may remain queued for the Lows batch.** The static overlap guarantee must be established independently of that backstop.
>
>    `update-desk/crates/ud-root-proto/src/bundle.rs:727` still performs an existence check followed by non-atomic `mv -T`. The test at `update-desk/crates/ud-root/tests/root_ns.rs:19139` creates a nonempty destination before that check. Keep the atomic no-replace operation and actual move-boundary tests together in the Low item; do not describe the current backstop as atomic.
>
> 5. **Estimated rounds**
>
>    **One implementation-and-review round should be achievable; budget two for corrections.** That requires tests for the allowlist boundary, unchanged-state refusals, and the ordinary passing layouts—not just P268's two examples. Newly named aliases already excluded by the contract should not generate further implementation rounds. This estimate excludes Part 2 and VM-stage acceptance.
>
> This approves the proposed structural contract, not Part 1 as currently implemented at `59957f4`. No private operational material was found in the public project material inspected. Review was read-only: no edits, commits, builds or tests.
