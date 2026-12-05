# GPT-6 Astra review P258: Task 28c Part B, fix for review P255 (W-M3)

- **Review:** GPT-6 Astra, round P258 (2026-11-15), in its own worktree,
  of `git show c70e727`: the answer to P255-C1 on audit W-M3, made by
  Opus 5.5 through a helper session. Code read only; the reviewer did not
  compile or run the tests.
- **Verdict:** **changes required**, with two high findings and
  non-blocking notes. P255-C1's immediate case is closed. No private
  operational material was found.
- **Responses:** pending. After six rounds, the coordinator has asked
  for one structural rule rather than another case fix. See PLAN Task
  28c Part B, *Review P258*.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`c70e727`.

---

## Part 1 — Review text (P258)

> **CHANGES REQUIRED**
>
> The immediate P255-C1 case is closed, but **W-M3 cannot yet be accepted under decision 63**. Two concrete non-root redirection routes remain. All references below are into `c70e727`.
>
> 1. **P258-C1 — High: a protected target directory can contain an unchecked, Pi-controlled subtree.**
>
>    References: `update-desk/crates/ud-root/src/units/resolve.rs:579`, `update-desk/crates/ud-root/src/units/resolve.rs:295`, `update-desk/crates/ud-root/src/units/check.rs:992`.
>
>    Concrete route:
>
>    ```text
>    Existing:
>      /opt/demo-current                 absent
>      /var/lib/demo-state/              root-owned 0755, no write-granting ACL
>      /var/lib/demo-state/user/         owned by Pi's non-root account
>      /var/lib/demo-state/user/slot     -> /etc/systemd/system
>                                         created by Pi before the check
>
>    Trusted candidate A:
>      /opt/demo-current                 -> /var/lib/demo-state
>
>    Trusted candidate B:
>      /opt/demo-current/user/slot/demo.service
>        containing [Unit] FailureAction=reboot
>    ```
>
>    The new condition checks only `/var/lib/demo-state`, which passes. It never visits `user` or `slot`. B’s path is walked before `/opt/demo-current` exists, so its descendants are treated lexically and its payload is skipped. There need be no unsafe directory header for the header check to reject.
>
>    After A unpacks, B writes through Pi’s `slot` link into `/etc/systemd/system`. No race or maintainer script is required.
>
>    Protecting a directory’s immediate entries does not establish protection throughout its descendants. The checker must judge the affected payload suffixes through the new link, or refuse those placements when it cannot establish protection. Only one link comes from a package; decision 63 does not cover Pi’s redirect.
>
> 2. **P258-C2 — High: replacing a dangling link with a directory can change an unchanged link’s destination.**
>
>    References: `update-desk/crates/ud-root/src/units/resolve.rs:569`, `update-desk/crates/ud-root/src/units/resolve.rs:289`, `update-desk/crates/ud-root/src/units/check.rs:1249`.
>
>    Concrete route, with protected ancestors and root-owned existing links:
>
>    ```text
>    Existing:
>      /opt/staging                     -> /srv/absent
>      /srv/absent                      absent
>      /srv/demo-state/                 root-owned 0755
>      /opt/current                     -> /opt/staging/../demo-state
>      /opt/demo-state/                 owned by Pi's non-root account
>      /opt/demo-state/slot             -> /etc/systemd/system
>                                         created by Pi before the check
>
>    Trusted candidate A:
>      /opt/staging/                    directory, root-owned 0755
>      /opt/current                     -> /opt/staging/../demo-state
>                                         exactly as already on disk
>
>    Trusted candidate B:
>      /opt/current/slot/demo.service
>        containing [Unit] FailureAction=reboot
>    ```
>
>    Before installation, the walker follows `/opt/staging` to `/srv/absent`, then lexically processes `..`, yielding `/srv/demo-state`. B is consequently checked beneath that harmless tree and its contents are skipped. The existing-link comparison succeeds, and A’s directory header is trusted.
>
>    Dpkg replaces the dangling `/opt/staging` symlink with A’s directory—the replacement behavior already documented in P253. `/opt/current` now resolves to `/opt/demo-state`, without changing its target text. B subsequently writes through Pi’s `slot` link into the unit directory.
>
>    Thus, identical on-disk link text does not prove that subsequent payloads retain the resolution checked beforehand. Handle directory replacements that change affected paths’ resolution, or refuse those affected placements. This involves a packaged **directory replacing a link**, plus Pi’s redirect; it is not decision 63’s composing package links.
>
> **Non-blocking notes**
>
> - `on_disk()` correctly requires a symlink, root ownership and exact target bytes, all read through the same descriptor. A different type or owner cannot obtain the exception. The strict parent walk also prevents a direct non-root replacement of that entry.
> - Relative targets, intermediate links and a final link to an existing directory reach the resolved directory’s `Trust`. Simple dangling targets rely on the traversal/header check when a candidate creates them; that does not cover C2’s changed resolution.
> - The file-target exception is sound while the relevant path types remain unchanged.
> - I found no established ordinary Debian 13 package regression or private operational material in this commit. The reported scan and build results were not independently rerun.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (coordinator, 2026-11-16)

No code fix. After this round the coordinator stopped case fixes and
asked for one structural rule (review P259). The bound then went to
decision 64, adopted on the coordinator's recommendation under the owner's
standing instruction of 2026-11-16 (DESIGN 13, row 64): both routes, C1
and C2, need a package of the trusted sources to change an entry on the
payload's path during the transaction. They are recorded as a limit in
DESIGN 14.4 *Known limit, decision 64*. The checks built up to the P255
answer stay. Nothing more is built for W-M3.
