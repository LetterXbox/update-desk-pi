# GPT-6 Astra review P241: Task 28 Part B2d, fix for review P239-C1

- **Review:** GPT-6 Astra, round P241 (2026-11-11), in its own worktree,
  of `git diff 2c49c16..1ce873f`: the answer to P239-C1, made by Opus 5.5
  through a helper session. The access model allows only what the kernel
  would allow for every superset of the groups root's `/etc/group` lists.
  Code read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with one medium finding and
  non-blocking notes. P239-C1's original routes are closed. P239-C2 was
  not re-reported. No private operational material was found.
- **Responses:** Opus 5.5, through a helper session, in the commit that
  adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`1ce873f`.

---

## Part 1 — Review text (P241)

> **CHANGES REQUIRED**
>
> Reviewed `2c49c16..1ce873f` only. P239-C1’s original routes are closed, but the fix relies on an unestablished group-membership assumption.
>
> 1. **P241-C1 — Medium: locally listed groups need not belong to the account’s login.**
>
>    `update-desk/crates/ud-root-proto/src/rootread.rs:374` treats every `/etc/group` membership as held. The `update-desk/crates/ud-root-proto/src/rootread.rs:543` consequently permits access through those groups without requiring the other bits.
>
>    **Concrete route:** local account `demo` has UID/GID 1000. `/etc/group` lists `demo` in GID 2000, but NSS uses `initgroups: sss`, whose results omit that membership. The SSH login therefore lacks GID 2000. Inside its account-owned install root, `state` is root-owned, GID 2000, mode **0750**, and `state/VERSION` is owned by `demo`, mode 0644. The kernel denies the account traversal using the other bits. The wrapper assumes membership in 2000, grants traversal using the group bits, and reads the file. Pi’s forged successful account-reader response reaches this root read under the supplied threat model.
>
>    The new exclusion at `update-desk/docs/DESIGN.md:7420` records this assumption but does not enforce it; the supplied threat model does not authorize that exclusion. This is a remaining access violation, not a newly broadened grant. Establish a trustworthy lower bound of actual memberships, or conservatively handle memberships that may be absent.
>
> **Non-blocking notes**
>
> - **Superset claim:** correct when the known groups really are held. A matching group entry containing all requested bits reaches the shared mask; additional groups cannot reverse its grant. Without a mask, a valid minimal ACL has only the owning-group entry, so the argument still holds.
> - **Kernel reference:** faithful for the valid ACLs and credential model represented. Owner-mode precedence correctly bypasses `ACL_USER_OBJ`; a matching named user decides without falling through to groups. Primary GID is included, consistent with `in_group_p` checking filesystem GID alongside supplementary groups.
> - **Coverage:** the property table exercises its stated families, but does not exercise minimal ACLs without masks, named-user ACLs, or owner precedence with ACLs. Those cases were checked by inspection. The namespace tests exercise wrapper decisions using synthetic identities, rather than comparing actual account credentials against the kernel.
> - **Exact refusals:** no new grant over the old rule was found. The ACL change adds a conjunction; the mode change preserves known-member decisions and requires both classes otherwise.
> - **Regressions and release:** `path-read` remains unaffected. No new release-hook exposure or private operational material was found. Release-scan code was inspected; reported build and scan results were not independently rerun.
> - P239-C2 is explicitly recorded as pending an owner decision and is not re-reported here. The preceding sleep-unit commit was excluded.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5, through a helper session)

| Finding | Response | Where |
|---|---|---|
| P241-C1 locally listed groups need not belong to the account's login | **Fixed** (the coordinator's call: no group assumption is left). The account's identity is its uid from root's `/etc/passwd` alone, and `/etc/group` is no longer read. The owner class decides when the entry's uid is the account's, and a named-user ACL entry for that uid decides, masked. Otherwise every group-class entry and the other class must all grant, with or without an ACL. The kernel then allows for every group set, the empty one included. | `ud-root-proto/src/rootread.rs` `identity`, `may`; `ud-root/src/rootread.rs` `identity_of`; DESIGN 14.4 *As built (PLAN Task 28 review P241)*; PLAN *Review P241* |

### Designer's calls

- **The uid lookup.** `sshd`, `login` and `su` take the uid from NSS. A
  name missing or listed twice in root's passwd refuses. Not covered: a
  name that `/etc/passwd` holds once while an NSS source before `files`
  (or a `compat` line) gives the login another uid. The owner checks
  bound it: the install root and the file must be owned by
  `/etc/passwd`'s uid, while the checker classified the item by the uid
  the login's own `getent` gave. This residual joins the login-time
  question still open with P239-C2 (owner decision pending).
- **The cost.** Access that only a group gives is now refused, including
  a root-owned 0750 directory of the account's own primary group, and an
  ACL that grants only through a group entry. A refusal fails toward fix
  and restore, or on a ticked host falls back with the label.

### Tests

- **A property table** against the kernel reference copy, over 64 group
  sets, including the empty one. It covers 512 modes, minimal ACLs
  without a mask, named-user ACLs, named-group ACLs, and owner
  precedence with ACLs (the review's coverage note).
- **Root-ns, against the real wrapper:**
  - the review's route is refused, with the group either supplementary
    or primary;
  - ordinary layouts still read: a 0755 `/` and `/home`; a home of 0700,
    0750 or 0755; an install root; the account's own 0700 directory; a
    venv's `dist-info`;
  - the primary-group 0750 case now refuses;
  - the P238 and P239 routes are still refused.

### Notes

- **Verification on the build host:**
  - `cargo test --locked --workspace --no-fail-fast`: 2357 passed,
    0 failed, 19 ignored; all 347 root-ns tests passed;
  - fmt, workspace clippy, and `ud-root` clippy with and without hooks
    pass;
  - both `ud-root` release builds and their scans pass, as does the
    privacy grep.
- The wrapper's bytes change, so every host needs its install command run
  again.
