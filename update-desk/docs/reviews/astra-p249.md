# GPT-6 Astra review P249: Task 28c Part B, fixes for review P247 (W-M3)

- **Review:** GPT-6 Astra, round P249 (2026-11-11), in its own worktree,
  of `git diff 2241056..038a4f7`: the answer to P247 on audit W-M3, made by
  Opus 5.5 through a helper session. Code read only; the reviewer did not
  compile or run the tests.
- **Verdict:** **changes required**, with three findings and non-blocking
  notes. P249-C1 and C2 are high, and C3 is medium. No private operational
  material was found.
- **Responses:** Opus 5.5, through a helper session, in the commit that
  adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`038a4f7`.

---

## Part 1 — Review text (P249)

> **CHANGES REQUIRED**
>
> Reviewed only `2241056..038a4f7`; decision 53 is excluded. References below are into `038a4f7`.
>
> 1. **P249-C1 — High: directory trust is established only for the pre-installation filesystem.**
>
>    References: `update-desk/crates/ud-root/src/units/resolve.rs:265`, `update-desk/crates/ud-root/src/units/resolve.rs:194`, `update-desk/crates/ud-root/src/units/check.rs:992`.
>
>    Once a component is absent, the walk accepts its descendants lexically. It does not establish the ownership or permissions that the transaction will give newly created directories.
>
>    Concrete route: `/opt/app` is root-owned `0755`; `staging` is absent. Candidate A ships `/opt/app/staging` as `0777`. Candidate B ships `/opt/app/staging/slot/demo.service` containing `FailureAction=reboot`. Both paths pass before installation. After A is unpacked, Pi creates `slot -> /etc/systemd/system`; B then places the unchecked unit through it. This requires no maintainer script or independent root modification.
>
>    Default ACLs also matter here: a root-owned parent can have a safe access ACL but a default ACL granting Pi write. A newly unpacked `0775` directory can inherit that grant. Reading only `system.posix_acl_access` misses it.
>
>    Establish trust for the directories the transaction creates or changes, including effective archive permissions, ownership and inherited ACLs, or refuse the unsupported placement.
>
> 2. **P249-C2 — High: configure-only repair skips installed conffiles.**
>
>    References: `update-desk/crates/ud-root/src/units/check.rs:1128`, `update-desk/crates/ud-root/src/units/check.rs:1218`, `update-desk/crates/ud-root/src/step.rs:391`, `update-desk/crates/ud-root/src/step.rs:837`.
>
>    Installed conffiles are collected only when `e.candidate.is_some()`, and checked only inside the downloaded-package loop. Repair deliberately represents pending packages with `candidate: None`, then runs `dpkg --configure -a`.
>
>    Concrete route: a package is unpacked but unconfigured, with root-owned `/etc/demo.conf -> /etc/systemd/system/demo.service` and a pending `/etc/demo.conf.dpkg-new` containing reboot-capable unit contents. The current target matches the recorded old checksum. Repair skips its conffile record; the ordinary installed-list walk ignores the final link. Dpkg configuration follows that link and installs the pending contents at the unit destination. `--force-confold` does not preserve an unchanged old conffile.
>
>    Check installed conffile destinations for packages being configured, independently of whether a download exists.
>
> 3. **P249-C3 — Medium: a diverted relative symlink is judged relative to the wrong directory.**
>
>    References: `update-desk/crates/ud-root/src/units/check.rs:1209`, `update-desk/crates/ud-root/src/units/resolve.rs:448`.
>
>    `judge_link` resolves the target from the original archive path. Diversion handling subsequently checks only the destination pathname, without evaluating the link there.
>
>    Concrete route: a pre-existing local diversion sends `/opt/template/link` to `/etc/alias`. Candidate A ships that link with target `systemd/system`. At its original location, the target resolves harmlessly to `/opt/template/systemd/system`; after diversion, it resolves to `/etc/systemd/system`. Candidate B ships `/etc/alias/demo.service`. With `/etc/alias` initially absent, both candidates pass, but unpacking A before B places B’s unchecked contents in the unit directory.
>
>    Evaluate symlink targets relative to their diverted installation location, including the existing-link exception.
>
> **Non-blocking notes**
>
> - C1 correctly includes `/` as an ancestor.
> - For an unchanged existing directory chain, descriptor-based ownership/ACL checks establish the intended protection. The sticky exception correctly requires an existing root-owned entry; a missing entry in a writable sticky directory refuses. Ignoring the ACL mask is conservative.
> - Diversion parsing correctly uses three-line records and `:` for local diversions. `/lib` and `/usr/lib` equivalence is conservative. A diversion introduced by the candidate’s `preinst` remains the accepted maintainer-script residual.
> - Installed conffile parsing at `dpkg.rs:286` truncates filenames containing spaces. Preserve the pathname by removing checksum and flags from the right. I established no separate ordinary Debian package regression from this.
> - I found no concrete ordinary-package regression from `--ctrl-tarfile` or the 64 MiB bound, and no private operational material in the diff. The reported host scan is not exhaustive compatibility evidence.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5, through a helper session)

Each fix refuses with `unit_link_unsupported`, naming the path.

| Finding | Response |
|---|---|
| P249-C1 directories the transaction makes or changes | Every directory that a downloaded package ships is kept with its header mode. Each directory a written path goes through must leave its entries to root alone, whether it exists yet or not. A statoverride record decides if one names the directory. Otherwise the header decides: owned by root, both uid and name, and not group- or other-writable. The sticky bit is no exception. A directory dpkg creates implicitly is treated as root's 0755. The trust rule also reads each existing directory's default ACL, and one granting write to anyone but root refuses. |
| P249-C2 configure-only repair skipped installed conffiles | Installed conffiles are read for every package in the checked set that dpkg knows, whether or not anything was downloaded, and judged where dpkg would write them. A pending `.dpkg-new` is written to the conffile's resolved destination, so that destination covers it. `${Conffiles}` records are parsed from the right, so a path with spaces stays whole. |
| P249-C3 a diverted relative link | A diverted link's target is resolved from where the diversion installs it. The existing-link exception is checked there too. |

### Compatibility scan (read-only, one Debian 13 host)

Each packaged directory's on-disk state stood in for its archive header.
- **Packaged directories:** 10,305. Ten are not root's, or are group- or
  other-writable: `/tmp`, `/var/tmp`, two PostgreSQL directories, `/var/cache/man`,
  two NFS state directories, and apt's two `partial` directories. No
  packaged path lies beneath any of them.
- **Default ACLs:** none on the 9,521 existing directories along packaged
  paths.
- **Conffile records:** all 557 `${Conffiles}` records parse.

This is evidence from one host, not proof for every package.

### Notes

- Archive directories now count toward the per-archive 100,000-entry cap.
- All three P249 tests fail against `a60863a`'s unit check and pass with
  the fix.
- **Verification on the build host:**
  - `cargo test --locked --workspace --no-fail-fast`: 2420 passed,
    0 failed, 19 ignored; all 357 root-ns tests passed;
  - fmt, workspace clippy, and `ud-root` clippy with and without hooks
    pass;
  - both `ud-root` release builds and their scans pass.
