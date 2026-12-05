# GPT-6 Astra review P253: Task 28c Part B, fixes for review P251 (W-M3)

- **Review:** GPT-6 Astra, round P253 (2026-11-11), in its own worktree,
  of `git diff e7118a3..2490edf`: the answer to P251-C1 to C4 on audit
  W-M3, made by Opus 5.5 through a helper session. Code read only; the
  reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with one high finding and
  non-blocking notes. The reviewer found no further concrete route outside
  the deferred P251-C5 class. No private operational material was found.
- **Responses:** Opus 5.5, through a helper session, in the commit that
  adds Part 2. **P251-C5 stays open pending owner decision D17.**

Part 1 reproduces the review text unchanged; its references are already
repository paths. Line numbers refer to `2490edf`.

---

## Part 1 — Review text (P253)

> **CHANGES REQUIRED**
>
> Reviewed `e7118a3..2490edf`, excluding decision 53 and the deferred P251-C5 class.
>
> 1. **P253-C1 — High: followed symlink entries are still missing from the traversal trace.**
>
>    References into `2490edf`: `update-desk/crates/ud-root/src/units/resolve.rs:340`, `update-desk/crates/ud-root/src/units/check.rs:1250`, `update-desk/crates/ud-root/src/units/check.rs:1330`.
>
>    The followed-symlink branch records the target’s components but never records the symlink entry itself. A shipped directory’s unsafe header is rejected only when its installation pathname appears in that trace.
>
>    Concrete route:
>
>    ```text
>    Existing:   /opt/staging -> /opt/absent   (root-owned; target absent)
>    Candidate A: /opt/staging/               (directory, root:root 0777)
>    Candidate B: /opt/staging/slot/demo.service
>                 containing [Unit] FailureAction=reboot
>    ```
>
>    Before unpacking, B resolves lexically beneath `/opt/absent`; its payload is skipped. The trace contains `/opt/absent`, but not `/opt/staging`. A’s unsafe directory header is therefore accepted.
>
>    Dpkg preserves a directory symlink only when it resolves to an existing directory. Here it replaces the dangling symlink with A’s directory. Pi can then create `slot -> /etc/systemd/system` before B unpacks, placing the unchecked unit there. Static inspection of local dpkg 1.22.22 confirms this directory-replacement behavior.
>
>    Record each followed symlink’s pathname before expanding its target, and ensure a directory replacing that entry receives the header trust check. This route involves an existing link replaced by a directory and subsequent **non-root redirection**; it is outside the deferred candidate-link composition class.
>
> **Non-blocking notes**
>
> - **C1:** The statoverride key matches local dpkg 1.22.22: leading `/` and `./` are stripped; trailing `/`, internal `//` and `..` remain significant. No filesystem aliasing occurs. Duplicate matching records grant no trust.
> - **C2:** Every retained directory now enters header/statoverride evaluation, including `Place::OwnerDir`.
> - **C3:** The pending unit-conffile route is refused. For a triggers-pending package, this is conservative: trigger processing does not promote pending conffiles, so a stray `.dpkg-new` can cause an unnecessary refusal. `.dpkg-dist` and `.dpkg-old` are not pending replacements automatically promoted by configuration; their omission establishes no additional route.
> - **C4:** Previously visited directories survive absolute-target stack resets, and the hop counter remains cumulative, refusing the 41st followed link. The missing symlink entry above remains the gap.
> - C5 is clearly recorded as unresolved pending D17. I found no additional concrete route beyond P253-C1 outside that excluded class, no established ordinary Debian 13 package regression, and no private operational material in the diff.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5, through a helper session)

Each fix refuses with `unit_link_unsupported`, naming the path.

| Finding | Response |
|---|---|
| P253-C1 followed symlink entries missing from the trace | The walk records each followed link's own pathname before expanding its target. A directory the transaction ships at that entry is then judged by its header (or statoverride record). That covers a dangling link, which dpkg replaces with the shipped directory, and, conservatively, a link to an existing directory, which dpkg keeps. |
| P251-C5 candidate links that compose | **Open, pending owner decision D17.** |

### Notes

- Merged `/usr`'s `/lib` link is recorded the same way. A root 0755
  `./lib/` or `./lib/systemd/system/` header, as ordinary packages ship,
  passes.
- New root-ns test: `p253_c1_a_followed_links_own_entry_is_judged`. It
  fails against `2490edf`'s `resolve.rs` (the dangling-link route is
  planned there) and passes with the fix.
- **Verification on the build host:**
  - `cargo test --locked --workspace --no-fail-fast`: 2432 passed,
    0 failed, 19 ignored; all 362 root-ns tests passed;
  - fmt, workspace clippy, and `ud-root` clippy with and without hooks
    pass;
  - both `ud-root` release builds and their scans pass.
