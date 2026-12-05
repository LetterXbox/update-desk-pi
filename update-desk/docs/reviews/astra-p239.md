# GPT-6 Astra review P239: Task 28 Part B2d, fixes for review P238

- **Review:** GPT-6 Astra, round P239 (2026-11-11), in its own worktree,
  of `git diff ac38a09..d6fabb3`: the answer to P238, made by Opus 5.5
  through a helper session. `file-read` names the item's account, resolves
  it in root's own `passwd` and `group` files, and checks the account's
  access along the path by a model of the kernel's mode-bit and ACL
  checks. Code read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with two findings and non-blocking
  notes. P239-C1 and P239-C2 are medium. P238-C1's route and P238-C2's
  mode-bit route are closed. No private operational material was found.
- **Responses:** Opus 5.5, through a helper session, in the commit that
  adds this file. P239-C1 is answered; P239-C2 waits on an owner decision.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`d6fabb3`.

---

## Part 1 — Review text (P239)

> **CHANGES REQUIRED**
>
> Reviewed `ac38a09..d6fabb3`; references below are into `d6fabb3`. P238-C1’s ownership-substitution route is closed. P238-C2’s original mode-bit route is closed, but two concrete access violations remain.
>
> 1. **P239-C1 — Medium: omitting supplementary groups can grant access.**
>
>    `update-desk/crates/ud-root-proto/src/rootread.rs:372` collects supplementary groups exclusively from `/etc/group`. Missing membership is not necessarily stricter: `update-desk/crates/ud-root-proto/src/rootread.rs:524` then selects the potentially more permissive “other” bits.
>
>    Concrete route: `demo` is a local account with UID/GID 1000, but its SSH login receives supplementary GID 2000 through directory-service group resolution. Its accepted reader names `/home/demo/state/VERSION`. An administrator makes `state` root-owned, group 2000, mode **0705**; `VERSION` remains owned by `demo`, mode 0644. The account cannot search `state`: its group bits are zero. The wrapper omits GID 2000, applies the other bits, traverses the directory and returns the file’s bytes. Pi supplies a forged successful account-reader reply, bypassing the desk’s error guard.
>
>    The same problem occurs with an omitted group matching a denying ACL entry: the model reaches `ACL_OTHER` instead of denying access. No race or malicious root is needed.
>
>    Establish complete trusted group membership, or conservatively refuse decisions where unknown membership could deny access. Correct DESIGN’s “stricter, never looser” claim at `update-desk/docs/DESIGN.md:7380`.
>
> 2. **P239-C2 — Medium: account confinement is bypassed by the root read.**
>
>    `update-desk/crates/ud-root/src/rootread.rs:925` authorizes the file from owner bits, then opens and reads it under the wrapper’s security context. It does not enforce the account’s LSM restrictions.
>
>    Concrete route: an accepted item has an account-owned install root and mode-0644 `VERSION`. An administrator applies an AppArmor login profile that denies the account reading that file, while allowing its shell and startup-file access; the root wrapper remains unconfined. Pi forges a successful version-reader reply. `update-desk/crates/ud-exec/src/run.rs:1892` therefore proceeds, and the wrapper returns bytes that the account cannot read. This is a stable configuration, not a timing effect.
>
>    `update-desk/docs/DESIGN.md:7408` acknowledges this behavior, but the supplied threat model does not accept it. Enforce the relevant confinement or refuse when that boundary cannot be established. Merely changing filesystem UID would not establish equivalent LSM confinement.
>
> **Non-blocking notes**
>
> - The signer binds the account to the snapshot. Missing names, duplicate matching passwd names and UID 0 are refused; primary-group membership is included.
> - With a complete identity, I found no additional defect in the ACL decision logic. The file-owner shortcut is correct for DAC; sticky bits do not restrict reads or traversal. Search-only directories work for named files, while listed venv directories require read and search access.
> - Directory checks use the pinned descriptors; file metadata is compared before reading and afterward. No additional concrete rename/substitution route was identified within decision 45’s boundary.
> - Skipping root verification after an account error preserves failure for both ordinary verification and *already up to date*. `account_access_denied` fits decision 50’s ticked-host fallback; no new unticked runtime downgrade was found.
> - `path-read` passes `None` for the new identity parameter, preserving its behavior. `/hook/uid-as` remains feature-gated and registered in the release scan. Normal release builds exclude it; the reported builds and scans were not independently rerun.
> - Control-channel withholding, delay and replay remain accepted Task 28b residuals. Root evidence still proves only the state at read time. No private operational material was found in the reviewed diff.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5, through a helper session)

| Finding | Response | Where |
|---|---|---|
| P239-C1 omitting supplementary groups can grant access | **Fixed** (the coordinator's call: a property, not a mechanism). The access model allows only what the kernel would allow for every superset of the groups root's `/etc/group` lists, since groups added at login cannot be ruled out from root's files. With mode bits, if the account is not known to be in the owning group, both the group and the other bits must grant. With an ACL, when no known group matches, `ACL_OTHER` and every group-class entry after the mask must grant. A grant through a known group holds for any superset, because the kernel grants on any matching group entry that holds the bits, under one shared mask. DESIGN's "stricter, never looser" claim is corrected. | `ud-root-proto/src/rootread.rs` `may`; DESIGN 14.4 *As built (PLAN Task 28 review P239-C1)*; PLAN *Review P239* |
| P239-C2 account confinement is bypassed by the root read | **Waiting on an owner decision.** Whether a security module's login confinement (AppArmor, SELinux) is a recorded limit, a per-host setting, or a reason to refuse is a product choice. It is not settled by inference from host configuration (decision 50's reasoning). | DESIGN 14.5, the P238 block's note |

### Tests

- **A property table**, checked against a reference copy of the kernel's
  algorithm. It covers all 512 modes under five owner and group cases,
  and an ACL family. Every allow must hold for all 16 supersets of the
  known groups.
- **Root-ns, against the real wrapper:**
  - the review's 0705 route, and its ACL variant, are refused;
  - a 0755 home, an account-owned 0700 directory, and a root-owned 0750
    directory of the account's primary group still read;
  - that 0750 directory is refused when its group is not the account's.

### Notes

- **The cost:** 0701 and 0705 directories owned by another group, and
  ACLs whose group entries are narrower than *other*, are now refused even
  where the account may reach them. That fails toward fix and restore, or
  on a ticked host falls back with the label.
- **Verification on the build host:**
  - `cargo test --locked --workspace --no-fail-fast`: 2354 passed,
    0 failed, 19 ignored; all 346 root-ns tests passed;
  - fmt, workspace clippy, and `ud-root` clippy with and without hooks
    pass;
  - both `ud-root` release builds and their scans pass, as does the
    privacy grep.
- The wrapper's bytes change, so every host needs its install command run
  again.
