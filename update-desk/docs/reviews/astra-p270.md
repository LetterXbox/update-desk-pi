# GPT-6 Astra review P270: Task 28b Part 1 accepted, with the layout rule

- **Review:** GPT-6 Astra, round P270 (2026-11-15), in its own worktree,
  of `git show 4245134` (P269's supported-layout rule, answering P268)
  and of Part 1 as a whole across 607cb9d, 89c6a32, 2d9413e, b98b334,
  18f6a25, 60c4f85, 3e84ece and 4245134. Code read only; nothing was
  compiled or run.
- **Verdict:** **accepted with changes.** Part 1 is accepted as built;
  three Low findings join the Lows batch (PLAN Task 28c Part C). Part 2,
  the earlier queued Lows and the VM stage are excluded. No private
  operational material was found.
- **Responses:** the three Lows are queued in PLAN Task 28c Part C, with
  Task 28b; Part 1 is marked accepted in PLAN Task 28b.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to `4245134`.

---

## Part 1 — Review text (P270)

> **ACCEPTED WITH CHANGES**
>
> Reviewed HEAD **`42451346c7cfc77424cb702fb61b8468cf42afdc`**, also the current `main`.
>
> **Task 28b Part 1 may now be accepted as built across the listed commits**, with the Low findings below joining the Lows batch. Part 2, the existing queued Lows and VM-stage acceptance remain excluded. I found no new overlap bypass within P269's static-layout contract.
>
> 1. **P270-C1 — Low: mountinfo parsing is incomplete.**
>    Reference: `update-desk/crates/ud-root-proto/src/bundle.rs:454`.
>
>    Root, mountpoint and source remain octal-escaped. A valid block-device source containing an escaped character is consequently tested under its encoded spelling and refused despite the actual node being readable. Also, the parser accepts this incomplete line:
>    ```
>    21 1 8:1 / / rw shared:1 - ext4 /dev/sda1
>    ```
>    The optional field satisfies the initial field count, while the separator check permits the missing mandatory superblock-options field.
>
>    **Required change:** safely decode mountinfo's defined escapes and validate the mandatory fields after the exact `-` separator. Add fixtures covering escaped fields, multiple optional fields and incomplete suffixes.
>
>    This is Low: genuine kernel output supplies the mandatory fields, and the current `plain_path` restriction prevents escaped characters from concealing an ancestor of a compared path. I found conservative refusal, not an overlap bypass.
>
> 2. **P270-C2 — Low: the XFS fixture puts the version nibble in the wrong byte.**
>    Reference: `update-desk/crates/ud-root-proto/src/bundle.rs:1584`.
>
>    Setting byte 100 to `0x04` or `0x44`, with byte 101 zero, produces version words `0x0400`/`0x4400`, whose version nibble is zero. The BORGBIT difference is correct, but these are not ordinary XFS version words. A regression depending on the erroneous version encoding could escape these tests.
>
>    **Required change:** encode valid big-endian v4/v5 version words, with representative flags, and toggle `0x4000` independently for the ASCII-ci case. Preserve the positive/negative pair.
>
> 3. **P270-C3 — Low: unchanged-state assertions do not protect "before the first mktemp."**
>    References: `update-desk/crates/ud-root/tests/root_ns.rs:19054`, `update-desk/crates/ud-root/tests/root_ns.rs:19267`.
>
>    Moving `layout_check` after input staging and copying would still permit these tests to pass: the exit handler removes staging, restoring the snapshot, and the checked command log does not record `mktemp`.
>
>    **Required change:** instrument `mktemp` in these refusal cases and assert zero invocations. Retain the final-state assertions. The production ordering is currently correct; this finding concerns regression protection.
>
> The substantive implementation matches P269:
>
> - Ext4 magic at byte 1080 and incompat features at 1120 are correct; testing byte 1122's `0x02` detects `CASEFOLD = 0x20000`.
> - XFS magic and version offset 100 are correct; the high-byte `0x40` test detects `BORGBIT = 0x4000`.
> - GNU `stat`'s `%Hd:%Ld` and `%Hr:%Lr` produce decimal major/minor identities matching mountinfo. Following source-node symlinks supports ordinary LVM/dm paths.
> - Missing `/dev/root` is conservatively refused; an existing matching block-device alias can pass. That follows the unknown-evidence rule.
> - Mount-root, duplicate-device, placement and device-consistency checks precede staging. Missing or short superblock evidence refuses through the magic/length checks. The stated refusal message is present.
> - The backstop is explicitly described as non-atomic.
>
> The tests are regression-sensitive for the decision branches they exercise, including P268's two failures. The response and design honestly disclose fixture-based topology and superblocks. Root-ns retains real path `stat` checks but replaces `rdev_of`, `is_block` and `sb_bytes`; it does not establish real-device compatibility. That remains VM-stage work.
>
> **No private operational material was found in the diff.** Review was read-only: no edits, commits, builds or tests.
