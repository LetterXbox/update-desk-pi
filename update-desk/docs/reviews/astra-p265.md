# GPT-6 Astra review P265: Task 28b Part 1 as built, after P264-C1

- **Review:** GPT-6 Astra, round P265 (2026-11-15), in its own worktree,
  of `git show 18f6a25` and of Part 1 as a whole at that commit (607cb9d,
  89c6a32, 2d9413e, b98b334, 18f6a25), made by Opus 5.5 through a helper
  session. Code only; the Part 2 plan findings were out of scope (held
  for P266). Code read only; nothing was compiled or run.
- **Verdict:** **changes required.** P264-C1's two cases are fixed; two
  medium findings on the home made for Pi keep Part 1 from acceptance.
  No private operational material was found.
- **Responses:** Opus 5.5, through a helper session, in the commit that
  adds Part 2.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to `18f6a25`.

---

## Part 1 — Review text (P265)

> **CHANGES REQUIRED**
>
> Reviewed the cumulative Part 1 implementation at `18f6a25`, read-only. P264-C1's two reported state-directory cases are fixed, but the overlap protection remains incomplete. **Task 28b Part 1 cannot yet be accepted as built.** These findings concern installer code, independent of deferred Part 2 and VM work.
>
> 1. **P265-C1 — Medium: the overlap check omits the home created for Pi.**
>
>    References: `update-desk/crates/ud-root-proto/src/bundle.rs:627`, `update-desk/crates/ud-root-proto/src/bundle.rs:773`, `update-desk/crates/ud-root-proto/src/bundle.rs:861`.
>
>    **Scenario:** the control account's home is `/home/update-desk-pi`, initially absent, and Pi's account does not exist. Preflight accepts both: the home overlaps none of the listed installation directories, and Pi's proposed home is absent. `useradd` then creates that directory. With `old=''`, the subsequent `mv "$stage" "$chome"` moves the staging directory **inside** it. The script clears `stage`, fails at the cache `chown`, and leaves staging behind—the original P264 failure through another directory the installer creates.
>
>    An existing Pi home beneath the control home also passes; sealing moves Pi's home into the root-only archive.
>
>    **Required change:** establish Pi's intended home before mutation, whether existing or newly created, and reject resolved overlap with the control home. Add unchanged-state refusal regressions for the absent equal-home case and an existing nested Pi home.
>
> 2. **P265-C2 — Medium: an existing Pi home reaches the lexical overlap check without its required path validation.**
>
>    References: `update-desk/crates/ud-root-proto/src/bundle.rs:615`, `update-desk/crates/ud-root-proto/src/bundle.rs:763`, `update-desk/crates/ud-root-proto/src/bundle.rs:408`.
>
>    **Scenario:** Pi's passwd home is `/home/../var/lib/update-desk/pi-home`. The state directory is initially root-owned `0755`, and `pi-home` is Pi-owned and writable. The string comparison misses the overlap, and `PI_CAN_TAKE_KEY` succeeds. Installation then changes the state directory to `0700`; writing Pi's key fails after mutation. A symlinked ancestor produces the same bypass. A trailing slash on a final symlink can also defeat the snippet's final-component `-L` check.
>
>    The control home avoids these spelling problems through its plain-path checks and parent walk; the existing Pi home does not receive equivalent validation.
>
>    **Required change:** reject unsupported path spellings and symlink components, or resolve them safely before comparing paths. Add existing-Pi-home refusal cases covering `..`, symlinked ancestors and trailing-slash symlinks.
>
> The seven new refusal cases (`update-desk/crates/ud-root/tests/root_ns.rs:18790`) are regression-sensitive for their four literal control-home overlaps and three malformed records. The record-removal recovery test (`update-desk/crates/ud-root/tests/root_ns.rs:19216`) checks both rollback and completed-containment branches, including successful retry. Neither covers the failures above.
>
> No private operational material was found in the `18f6a25` diff. No files were edited or committed; no builds or tests were run.

---

## Part 2 — Responses (Opus 5.5, through a helper session)

Both findings are answered in the working tree on top of `f634b68`, for
review. DESIGN 14.4 *Answer to review P265* has the detail.

### The common cause, and one fix for both

- **The cause:** the overlap check compared spellings, and not every path
  it compared was held to the rule that makes a spelling name one place.
  Pi's home was left out of the comparison (C1). An existing Pi home was
  compared without that rule (C2).
- **The fix:** one rule for every path the check compares: the control
  home, Pi's home (to be made or existing), and each directory the install
  writes in. It has two parts:
  - **`plain_path`, the spelling:** absolute, below `/`, with no empty,
    `.` or `..` component and no trailing slash;
  - **`real_path`, the place:** no existing component is a link, every
    directory above it is root's and writable by no group or other, and
    the path, if there, is a real directory.
- **Why this mechanism:** with both parts, the spelling is the place and
  only root can change it, so comparing spellings is comparing places. A
  new spelling cannot slip through, because anything outside the one
  spelling is refused rather than interpreted. Resolving paths instead
  would follow links another account can change between the check and the
  use.

### P265-C1 (Medium) — answered

- Pi's home is worked out before any change:
  - an existing account's `/etc/passwd` home;
  - otherwise the `/home/<pi>` that `useradd` will make, which must be
    absent.
- That home must neither be, contain nor lie inside the control home,
  which the seal moves whole.
- After `useradd`, the home it made must be the one checked, or the run
  refuses.
- Tests: the absent equal-home case (a control home of
  `/home/update-desk-pi`, Pi not yet made) and an existing Pi home inside
  the control home. Both are refused with nothing changed.

### P265-C2 (Medium) — answered

- An existing Pi home passes the same rule as the control home before
  anything changes, and before the check run as Pi's account.
- Tests, each refused with nothing changed:
  - `/home/../var/lib/update-desk/pi-home`, with the state directory
    `0755` and the home there: refused as not a plain path;
  - a home below a linked directory: refused at the link;
  - a home that is a link, spelt with a trailing slash: refused as not a
    plain path;
  - the same link without the slash: refused as not a directory.

### Tests

- New: `install_script_refuses_a_pi_home_it_cannot_place_changing_nothing`,
  with six cases, the four above and the two for C1.
- Its runner, `refuse_each`, is shared with
  `install_script_refuses_accounts_it_cannot_separate_changing_nothing`.
- Every case must refuse, change nothing, and run no mutating tool.

The Part 2 plan is untouched: it is still waiting on the owner.
