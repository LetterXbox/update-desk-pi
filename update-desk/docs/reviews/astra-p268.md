# GPT-6 Astra review P268: Task 28b Part 1 as built, after P267

- **Review:** GPT-6 Astra, round P268 (2026-11-15), in its own worktree,
  of `git show 3e84ece` and of Part 1 as a whole at that commit, made by
  Opus 5.5 through a helper session. Code only; the Part 2 plan was out
  of scope. Code read only; nothing was compiled or run.
- **Verdict:** **changes required.** P267's example is fixed; two medium
  findings (a bind mount rooted inside the control home, case-folding
  directories) keep Part 1 from acceptance; one low (the move backstop
  is not atomic) may join the Lows batch. No private operational
  material was found.
- **Responses:** Opus 5.5, through a helper session, in the commit that
  adds Part 2.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to `3e84ece`.

---

## Part 1 — Review text (P268)

> **CHANGES REQUIRED**
>
> P267's specific bind-mounted-parent example is fixed, but the broader alias class is not closed. **Task 28b Part 1 cannot yet be accepted as built.** References below are at `3e84ece`.
>
> 1. **P268-C1 — Medium: a bind mount rooted inside the control home bypasses overlap detection.**
>
>    Reference: `update-desk/crates/ud-root-proto/src/bundle.rs:690`.
>
>    **Failure scenario:** the control home is `/home/update-desk`; its root-owned child `payload` is bind-mounted at `/var/lib`. `/var/lib/update-desk` is initially absent. Both compared paths have acceptable ancestors.
>
>    `through` finds neither deepest directory in the other path's identity list: the control-home inode is absent from the path through `/var/lib`, while the `payload` inode is absent from the path ending at the control home. Preflight therefore permits installation state inside the home being archived.
>
>    Both rename destinations are free, so the backstop permits both moves. Active installation state ends up inside the archive, still reachable through the bind mount. The script subsequently tells the owner they can delete that archive; doing so deletes active state.
>
>    **Required change:** account for ancestry hidden by mount roots, or reject layouts whose disjointness cannot be established before mutation. Add an unchanged-state regression with a bind source strictly below the control home.
>
> 2. **P268-C2 — Medium: case-folded absent descendants can pass the backstop and produce an inaccessible control home.**
>
>    References: `update-desk/crates/ud-root-proto/src/bundle.rs:678`, `update-desk/crates/ud-root-proto/src/bundle.rs:923`, `update-desk/crates/ud-root-proto/src/bundle.rs:985`.
>
>    **Failure scenario:** `/var/lib` is case-folding, `update-desk` is absent, and the control home is `/var/lib/UPDATE-DESK/home`, also absent.
>
>    Preflight compares the absent suffixes case-sensitively and misses the overlap. Installation creates `/var/lib/update-desk` as root's `0700` directory. The control-home destination remains absent, so `move_new` succeeds beneath it. Installation can report success although the control account cannot traverse its home's parent, including to read its SSH authorization file.
>
>    **Required change:** detect or conservatively reject unsupported name-equivalence semantics before mutation, or otherwise establish disjointness using filesystem semantics. Add this nested, absent-destination regression; checking only whether the final destination exists is insufficient.
>
> 3. **P268-C3 — Low: the move backstop is non-atomic, and its regression test does not exercise that boundary.**
>
>    References: `update-desk/crates/ud-root-proto/src/bundle.rs:727`, `update-desk/crates/ud-root/tests/root_ns.rs:19139`.
>
>    **Failure scenario:** another privileged operation creates an empty destination directory after the existence check but before `mv -T`. `-T` prevents moving *inside* that directory, but can replace it; it does not guarantee refusal.
>
>    The test creates a nonempty destination during `useradd`, before the existence check. Removing `-T` therefore leaves this test passing.
>
>    **Required change:** use a move operation that atomically refuses an existing destination and reports that refusal. Test empty and nonempty destinations appearing at the actual move boundary. Low severity reflects the privileged concurrency required under the checked parent permissions.
>
> The bind-mount test is regression-sensitive for P267's reported example by inspection. The destination-appearance test protects the early existence checks, but not the `-T` behavior.
>
> The character restriction accepts conventional homes such as `/home/update-desk`. It deliberately rejects otherwise legal paths containing spaces, `@`, `+`, or non-ASCII characters.
>
> C3 may be queued for the Low batch; C1 and C2 block acceptance. Part 2 and the VM stage remain outside this verdict.
>
> No private operational material was found in the diff. Review was read-only: no edits, commits, builds, or tests were performed.

---

## Part 2 — Responses (Opus 5.5, through a helper session)

Answered in the working tree on top of `81c657e`, for review. DESIGN 14.4
*Answer to review P268* has the contract and the tests.

### P268-C1 and P268-C2 (Medium) — answered by the P269 rule

The install no longer tries to detect each new alias. It builds review
P269's acceptance rule as written: a supported-layout allowlist, checked
read-only before the first staging `mktemp`, for both homes (existing or
proposed) and every installation directory:
- `plain_path` and `real_path` stay;
- **file systems:** local ext4 with the casefold feature off, XFS without
  ASCII case-insensitive names, and tmpfs only for `/tmp`. Anything else is
  refused as a family;
- **mount roots:** every mount a compared path passes through has a
  mount table root of exactly `/`;
- **one attachment:** each involved file system appears once in the
  installer's mount table. The device each line names is checked against
  the mount point's own device, its source node's, and each path's deepest
  existing directory's;
- **placement:** mounts are allowed only at strict ancestors. A mount at
  or below a home or an installation directory is refused, `/tmp` itself
  excepted;
- **evidence:** a table, node or superblock that cannot be read, or that
  is ambiguous, is refused. Nothing is installed and no probe file is made;
- the overlap checks then decide, home against home included. Their
  "whatever aliases" comment is now conditional on the contract;
- **the message:** *unsupported layout: <why>; no installation changes
  made, sealing not performed*.

Your two examples:
- **C1:** the bind of `/home/update-desk/payload` at `/var/lib` shows a
  subtree root, and duplicates the root file system's attachment. It is
  refused, with nothing changed.
- **C2:** a file system with the casefold feature is refused, with nothing
  changed.

**Tests:**
- **Fixture-tested**, the rule's logic with fixtures standing in for the
  device reads (the sandbox cannot make those file systems):
  - `layout_rule_accepts_the_ordinary_layouts`: P269 item 3's layouts,
    including the Debian 13 VM layout and merged `/usr`;
  - `layout_rule_refuses_every_unsupported_layout`: 23 boundary cases,
    your two examples among them.
- **Through the real script in root-ns:**
  `install_script_refuses_an_unsupported_layout_changing_nothing`, with
  seven unchanged-state refusals:
  - your two examples;
  - a duplicate attachment;
  - a mount at the control home, and one on an installation directory;
  - Btrfs, and an unreadable table.

  The mount table there is a fixture file, and the node reads are fixture
  functions.
- **The VM stage must still run the rule on a real ext4 layout.**

### P268-C3 (Low) — queued

Queued in PLAN Task 28c Part C (`4bb83d4`), with the atomic no-replace
move and the move-boundary tests together, as P269 item 4 says.

The backstop is a check followed by `mv -T`, two steps and not atomic. Its
comment and DESIGN's P267 block now say so. The answer to P267 above said
a race would become a refusal, which overstated it: it does not, for an
empty directory made between the check and the rename.
