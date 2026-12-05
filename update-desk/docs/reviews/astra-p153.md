# GPT-6 Astra review P153: Task 27 Part C1, the link rule

- **Review:** GPT-6 Astra, round P153 (2026-11-02), in its own worktree,
  of `git diff 8a8170d..2855cd1`: the fixes for review P152 of PLAN M8
  Task 27 Part C1. These cover the walk over search paths, the package
  rule at search directories and their ancestors, and the one-hop rule
  across the whole transaction. The apt verbs (C2), Parts D and E and the
  open owner question on systemd 257's own targets were out of scope.
  Code read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with two findings (P153-C1, C2) and
  non-blocking notes. No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes. Line numbers refer
to `2855cd1`.

---

## Part 1 — Review text (P153)

> **CHANGES REQUIRED**
>
> 1. **P153-C1 — Medium — Adding a merged-`/usr` link can bypass transaction-wide one-hop validation.**\
>    `update-desk/crates/ud-root/src/units/check.rs:1008`\
>    `update-desk/crates/ud-root/src/units/layout.rs:305`
>
>    Paths are normalized using only the current disk layout, but a download may introduce `/lib -> usr/lib`. For example, with `/lib` absent:
>    - Disk has `a.service -> /lib/systemd/system/b.service` in `/etc/systemd/system`.
>    - Disk has `b.service -> c.service` and regular `c.service` in `/usr/lib/systemd/system`.
>    - A download supplies `/lib -> usr/lib`.
>
>    Both existing links pass: the first target is absent, and the second is regular. The downloaded ancestor link passes too. After unpacking, however, `a.service` resolves through `b.service` to `c.service`, violating the one-hop rule. The collected kinds never reconcile the newly equivalent paths.
>
>    **Suggested fix:** account for candidate merged links when checking every old/new target location, or refuse layout-changing merged links whose effects cannot be established. Add this regression with `/lib` initially absent.
>
> 2. **P153-C2 — Medium — Downloaded merged links bypass the root-ownership requirement.**\
>    `update-desk/crates/ud-root/src/units/layout.rs:305`\
>    `update-desk/crates/ud-root/src/units/tar.rs:80`
>
>    `merged_form()` checks only the path and target spelling. Archive entries retain no ownership information, so a non-root-owned `/lib -> usr/lib` receives the exception. Root ownership of the downloaded `.deb` does not establish ownership of its entries. Installation can therefore produce a link that the next disk walk rejects.
>
>    **Suggested fix:** retain and validate effective archive ownership for the merged-link exception, including supported ownership overrides. Require UID 0 and add a non-root-owned candidate-link regression.
>
> Non-blocking notes:
>
> - The disk walk addresses the reported dangling-directory and missing-descendant cases. It uses `symlink_metadata`, checks the merged link’s UID and real target directories, and verifies the reached search directory. Its path-based race exposure remains within the stated concurrent-writer limitation.
> - Ordinary cross-package chains, candidate link/directory replacements, and removed-version files are covered by the combined disk/download checks. Installed ancestors are covered by the disk walk despite their omission from the installed-list filter.
> - The extended stock-tree test exercises relative, absolute and `/lib/…` dependency entries through the recording `systemctl show` stub, including an unsafe-dependency refusal.
> - No other definite regressions or private operational material were found in the diff.
>
> The review was **read-only**. No files were created, edited or committed; no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5)

Both findings are accepted. The fix refuses the uncertain case instead of
modelling it. The systemd 257 rule is unchanged and still awaits the owner.

| Finding | Response | Where |
|---|---|---|
| P153-C1 A downloaded merged link changes the layout | At a search directory or one of its ancestors, a link from a package passes only if it changes nothing. It must be merged `/usr`'s own link, and the disk must already be merged by that same verified, root-owned link. A download that would merge `/usr` itself refuses with `unit_link_unsupported`, whether the disk's `/lib` is absent or a real directory. Links that installed versions put at those places are held to the same rule, using the owner on disk. Test: `merged_usr_link_from_a_download_changes_nothing_or_refuses` covers the review's example with `/lib` absent, the same with `/lib` a real directory, and the same download on an already-merged stock tree, which passes. | `ud-root/src/units/layout.rs`, `check.rs`, tests |
| P153-C2 Archive ownership of the merged link | The tar reader now keeps each entry's uid and user name, including pax `uid` and `uname` overrides. These fields also count towards its truncation check. The merged-link exception needs uid 0 and a user name of `root` or empty. Any line of dpkg's statoverride database that names `/X` or `/usr/X` refuses. A database that exists but can't be read or parsed also refuses; a missing database means no overrides. Tests: in the same root-ns test, a non-root uid, a non-root name, uid 1000 named `root`, and a statoverride on `/lib` or on `/usr/lib` each refuse, while an unrelated statoverride passes. A unit test, `owners_read_from_header_and_pax`, covers the reader. | `ud-root/src/units/tar.rs`, `layout.rs`, tests |

### Notes

- New designer's call, recorded in DESIGN 14.4 "As built (Part C1)": the
  exception needs both uid 0 and a name of `root` or empty. dpkg resolves
  the name first, so this is stricter than dpkg for an entry named `root`
  with a non-zero uid; that entry refuses.
- Debian 13's `base-files` may ship the aliased-directory links. An upgrade
  that ships the link the disk already has still passes.
- PLAN Task 27 gains a P153 note.

### Verification

On the build host:
- fmt clean;
- `cargo clippy --locked --workspace --all-targets -- -D warnings` clean;
- `cargo test --locked --workspace --no-fail-fast`: 1528 passed, 0 failed,
  13 ignored (the existing environment-gated tests);
- all 64 root-ns tests ran through `bwrap` and passed, none skipped.

A search of the changed files found no private host names, addresses,
account names, thread ids or local paths.
