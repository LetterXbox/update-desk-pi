# GPT-6 Astra review P255: Task 28c Part B, fix for review P253 and decision 63 (W-M3)

- **Review:** GPT-6 Astra, round P255 (2026-11-15), in its own worktree,
  of `git diff 2490edf..3f9a097`: the answer to P253-C1 on audit W-M3,
  made by Opus 5.5 through a helper session, and owner decision 63's
  bound. Code read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with one high finding and
  non-blocking notes. P253-C1 is fixed. No private operational material
  was found.
- **Responses:** Opus 5.5, through a helper session, in the commit that
  adds Part 2.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`3f9a097`.

---

## Part 1 — Review text (P255)

> **CHANGES REQUIRED**
>
> P253-C1 is fixed, but W-M3 cannot yet be accepted under decision 63.
>
> 1. **P255-C1 — High: a single new package link can expose an unchecked, Pi-controlled destination.**
>
>    References into `3f9a097`: `update-desk/crates/ud-root/src/units/resolve.rs:325`, `update-desk/crates/ud-root/src/units/resolve.rs:563`, `update-desk/crates/ud-root/src/units/check.rs:992`.
>
>    Concrete route, with root-owned, protected ancestors:
>
>    ```text
>    Existing:
>      /opt/demo-current                 absent
>      /var/lib/demo-state/              owned by the item's non-root account
>      /var/lib/demo-state/slot           -> /etc/systemd/system
>                                          created by Pi before the check
>
>    Trusted candidate A:
>      /opt/demo-current                 -> /var/lib/demo-state
>
>    Trusted candidate B:
>      /opt/demo-current/slot/demo.service
>        containing [Unit] FailureAction=reboot
>    ```
>
>    `judge_link()` walks A’s target only as far as `/var/lib/demo-state`. The walker checks the directory containing each entry, but the final directory’s own trust is returned in `Walked.last`. `judge_link()` discards that field and accepts the target because it is outside the unit directories. It never examines `slot`.
>
>    B’s path is resolved against the filesystem where `/opt/demo-current` is absent, so its payload is skipped. There need be no shipped untrusted directory header for the traversal/header comparison to reject.
>
>    When A unpacks before B, B writes through Pi’s existing `slot` link into `/etc/systemd/system`. No race or maintainer script is required.
>
>    This is outside the accepted P251-C5 class: **only one link comes from a package; Pi creates the decisive redirect.** Decision 63’s trusted-package-link exception cannot cover it. Future traversal through that new link must receive the strict directory/entry checks, or this placement must be refused.
>
> **Non-blocking notes**
>
> - **C1’s recording is correct.** `update-desk/crates/ud-root/src/units/resolve.rs:351` records every successfully followed link before target expansion: first component, absolute reset, relative target, nested links and final component with `follow_last`. The temporary push/pop preserves `merged_link` classification; the cumulative counter still refuses link 41.
> - Root-owned 0755 directory headers at `/lib`, `/bin`, `/sbin`, `/lib64` and `/var/run` do not become untrusted merely because those host entries are links. I found no established ordinary Debian 13 package regression from this change.
> - Decision 63’s wording bounds the exception to links shipped by trusted packages. The finding above concerns non-root redirection outside that boundary, not a request to restore P251’s rejected full rule.
> - The new root-ns test covers the reported dangling-link gap, existing-directory conservatism and merged `/lib`. The reported build results were not independently rerun.
> - No private operational material was found in the reviewed changes.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5, through a helper session)

The fix refuses with `unit_link_unsupported`, naming the link.

| Finding | Response |
|---|---|
| P255-C1 one package link onto a Pi-made redirect | A new package link's target is resolved, and the directory it leads to must leave its entries to root by the strict walk's own rule: root-owned, no access or default ACL granting write, and no group or other write. Sticky does not pass, because its entries are unknown. Otherwise the link is refused, so whatever Pi made inside it is never reached. A link already on disk as shipped is unchanged, because every path beneath it is walked strictly through it. A link to a file needs nothing more: nothing is written beneath a file, and the walk has already judged the directory holding it. |

### Notes

- **Read-only scan** (Debian 13 host): of 5,958 installed package links, 79
  lead to directories. One of those is not protected: base-files'
  `/var/lock -> /run/lock`, which is on disk as shipped and still passes.
  Alternatives-style links lead to files.
- **Limit:** a first install that brings a link to such a directory is
  refused.
- New root-ns test: `p255_c1_a_new_link_to_a_changeable_directory_is_refused`.
  It fails against `3f9a097`'s `resolve.rs` (the route is planned there)
  and passes with the fix.
- **Verification on the build host:**
  - `cargo test --locked --workspace --no-fail-fast`: 2450 passed,
    0 failed, 19 ignored; all 363 root-ns tests passed;
  - fmt, workspace clippy, and `ud-root` clippy with and without hooks
    pass;
  - both `ud-root` release builds and their scans pass.
