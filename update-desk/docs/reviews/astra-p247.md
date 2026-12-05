# GPT-6 Astra review P247: Task 28c Part B, audit Medium batch 1

- **Review:** GPT-6 Astra, round P247 (2026-11-11), in its own worktree,
  of `git diff 3c6c239..af880db`. This is audit Medium batch 1 (W-M3, A-M3,
  A-M4, A-M5, A-M10), made by Opus 5.5 through a helper session. Code read
  only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with four findings, all on W-M3, and
  non-blocking notes. P247-C1 to C3 are high and C4 is medium. A-M3, A-M4,
  A-M5 and A-M10 passed. No private operational material was found.
- **Responses:** Opus 5.5, through a helper session, in the commit that
  adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`af880db`.

---

## Part 1 — Review text (P247)

> **CHANGES REQUIRED**
>
> Reviewed only `3c6c239..af880db`. All references below are into `af880db`.
>
> 1. **P247-C1 — High: a new link to `/` bypasses the package-link refusal.**  
>    `update-desk/crates/ud-root/src/units/resolve.rs:102`, `update-desk/crates/ud-root/src/units/resolve.rs:282`, `update-desk/crates/ud-root/src/units/check.rs:991`.
>
>    `near_units("/")` returns false: `at_or_above` removes the leading slash and then requires another leading slash. Consequently, a candidate package A can introduce `/opt/view -> /`, while candidate B ships `/opt/view/etc/systemd/system/demo.service` containing `FailureAction=reboot`. Before unpacking, the link is absent, so B’s path resolves as an ordinary, unrelated path and its contents are skipped. When A is unpacked before B in the same transaction, B installs the unchecked unit through that link. All existing parents can be root-owned; no race or maintainer-script-created path is necessary.
>
>    Treat `/` as an ancestor and cover this transaction with a regression fixture.
>
> 2. **P247-C2 — High: conffiles can follow the final symlink that `landing` deliberately ignores.**  
>    `update-desk/crates/ud-root/src/units/resolve.rs:244`, `update-desk/crates/ud-root/src/units/check.rs:1115`.
>
>    The premise “dpkg replaces a link there” does not cover conffile configuration. Consider an installed conffile `/etc/demo.conf`, redirected by a root-owned symlink to `/etc/systemd/system/demo.service`, whose current contents match the recorded conffile checksum. A newer package supplies reboot-capable unit contents at `/etc/demo.conf`. Both the installed-list filter and candidate filter ignore the final link, so neither identifies the unit. Dpkg’s conffile handling dereferences it and installs the changed, previously unmodified conffile at the unit destination; `--force-confold` does not preserve an unmodified old version.
>
>    Resolve conffile destinations with their actual dpkg semantics, or refuse these linked destinations before installation.
>
> 3. **P247-C3 — High: descriptor traversal does not prevent a non-root source-directory swap before unpacking.**  
>    `update-desk/crates/ud-root/src/units/resolve.rs:172`, `update-desk/crates/ud-root/src/units/resolve.rs:202`.
>
>    Ownership is enforced for symlinks, but directories are accepted without establishing that an untrusted account cannot replace their children. Suppose a package ships `/opt/app/staging/demo.service`, and Pi’s user-level account can write `/opt/app`. The check sees a real `staging` directory and skips the file as unrelated. After the check, Pi renames that directory and creates `staging -> /etc/systemd/system`; dpkg then installs the unchecked payload into the unit directory.
>
>    Root-owned **destination** parents do not prevent this: the replaced component is under the writable source parent. No trusted-root change is required. Establish that source paths cannot be redirected by an untrusted account throughout the check-to-unpack interval, or refuse paths where that cannot be established.
>
> 4. **P247-C4 — Medium: the documented diversion exclusion leaves a concrete unchecked installation route.**  
>    `update-desk/crates/ud-root/src/units/check.rs:1162`, `update-desk/docs/DESIGN.md:6608`.
>
>    A pre-existing local diversion can map `/usr/share/demo/template` to `/etc/systemd/system/demo.service`. On the package’s first installation, its archive entry is skipped because the resolver examines filesystem links, not the diversion mapping. There is no installed package list to supply the destination. Dpkg installs the candidate’s reboot-capable contents as the unit without the unit check reading them.
>
>    This is a deterministic placement route, not a rare systemd timing effect. Recording it as a residual does not satisfy decision 45. Resolve relevant diversion destinations or refuse them.
>
> **Non-blocking notes**
>
> - Ordinary entries, hard-link targets and linked-directory descendants are covered by the new filtering. Maintainer-script-created paths remain outside this review’s placement guarantee.
> - Merged-`/usr` uses the existing layout predicate; I found no separate canonicalization regression.
> - All retained symlinks now count toward the **per-archive** 100,000-entry cap. Large regular-file counts alone do not consume it. I found no concrete ordinary Debian 13 package exceeding the changed limit; the documented aggregate installed-path scan does not establish that.
> - A-M4’s normal retry/catch-up path neither repeats a recorded instant nor lets an expired refusal starve the next instant. The existing separation between starting a check and recording its instant still prevents an unconditional crash-safe “never twice” claim.
> - A-M3 follows quarantined holds and retains session, CSRF, Origin and password-mode recent-authentication enforcement. Open-session lifting remains possible until decision 52 is implemented, as explicitly excluded from findings.
> - A-M5’s listed Compose operations match the wrapper’s calls; `--pull never` is used for restore. No concrete newly accepted version causing false success was established. Real-version compatibility remains unverified.
> - README status is consistent with the reviewed PLAN scope. No private operational material was found in the diff.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5, through a helper session)

Every fix refuses with `unit_link_unsupported`, naming the path.

| Finding | Response |
|---|---|
| P247-C1 a new link to `/` | `near_units` counts `/` as an ancestor of every unit directory, so a new package link to `/` is refused like a link to `/etc`. |
| P247-C2 conffiles follow the final link | The conffiles come from the download's control archive (`dpkg-deb --ctrl-tarfile`) and from dpkg's record of the installed instance (`${Conffiles}`). Each one is resolved with its last link followed, through root-owned links only. It is refused if it lands near the unit directories through a link, or if a link on its way is not root's. The helper is about 80% confident, from dpkg's source, that dpkg writes through such a link. The refusal is kept either way. |
| P247-C3 a replaceable source directory | This applies to every path dpkg will write: entries, a new link's target, conffiles, and a diversion's destination. Every existing directory on the way must be root's, have no ACL granting write to anyone else (stricter than the kernel: the mask is ignored), and not be writable by group or others, unless the sticky bit is set and that entry exists and is root's. A read-only scan of the 110,785 installed package paths on a Debian 13 host found no package this rule refuses. |
| P247-C4 diversions | Every unit check reads `/var/lib/dpkg/diversions` (a regular file, not followed, bounded; a malformed file refuses). An entry that a diversion moves is judged at its destination. A diversion from or to the unit directories that concerns the set refuses. The *diversions not covered* residual is removed. |

### Notes

- **Still not covered:** paths created by maintainer scripts (decision 45's
  accepted residual), and links that root's own processes create after
  the check.
- All four P247 tests fail against `2241056`'s unit check and pass with
  the fix.
- **Verification on the build host:**
  - `cargo test --locked --workspace --no-fail-fast`: 2407 passed,
    0 failed, 19 ignored; all 354 root-ns tests passed;
  - fmt, workspace clippy, and `ud-root` clippy with and without hooks
    pass;
  - both `ud-root` release builds and their scans pass.
