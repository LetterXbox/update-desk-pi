# GPT-6 Astra review P267: Task 28b Part 1 as built, after P265

- **Review:** GPT-6 Astra, round P267 (2026-11-15), in its own worktree,
  of `git show 60c4f85` and of Part 1 as a whole at that commit, made by
  Opus 5.5 through a helper session. Code only; the Part 2 plan was out
  of scope. Code read only; nothing was compiled or run.
- **Verdict:** **changes required.** P265-C1 and C2's cases are fixed; one
  medium finding (bind-mount aliases) keeps Part 1 from acceptance. No
  private operational material was found.
- **Responses:** Opus 5.5, through a helper session, in the commit that
  adds Part 2.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to `60c4f85`.

---

## Part 1 — Review text (P267)

> **CHANGES REQUIRED**
>
> The original P265 examples are fixed, but the path rule still permits an equivalent overlap failure. **Task 28b Part 1 cannot yet be accepted as built.**
>
> 1. **P267-C1 — Medium: bind-mount aliases bypass the overlap check.**
>
>    References at `60c4f85`: `update-desk/crates/ud-root-proto/src/bundle.rs:632`, `overlaps` at line 641, its call at line 797, and placement at line 891.
>
>    **Failure scenario:** `/home` is also bind-mounted at `/srv/homes`; both paths have root-owned, non-writable ancestors and no symlinks. The control account's home is `/srv/homes/update-desk-pi`, initially absent, and Pi's account does not exist.
>
>    Preflight accepts both that home and `/home/update-desk-pi`: their spellings differ, but they name the same prospective directory. `useradd` creates Pi's home, thereby creating the control-home destination too. With `old=''`, `mv "$stage" "$chome"` then moves staging **inside** Pi's home. The script clears `stage`, reports the home sealed, and fails at the cache `chown`, leaving staging behind. No race or malicious root action during installation is needed.
>
>    **Required change:** account for filesystem aliases in overlap checks, including absent destinations beneath aliased existing ancestors, or reject unsupported alias layouts before mutation. Add an unchanged-state refusal regression using this bind-mounted-parent case. Merely checking the home string after `useradd` does not detect it.
>
> The remaining answers:
>
> - **P265-C1/C2:** their reported literal-overlap, `..`, symlink-ancestor and trailing-slash cases are addressed. The six-case regression test (`update-desk/crates/ud-root/tests/root_ns.rs:18991`) is regression-sensitive on inspection: it checks the refusal reason, unchanged filesystem snapshot and absence of mutating-tool calls. It does not cover mounted aliases.
> - **Check/use races:** the parent ownership and mode checks prevent unprivileged replacement of the checked path components. They do not establish that distinct spellings name distinct places.
> - **`useradd` defaults:** the explicit absolute `--home-dir` at line 846 overrides configured home defaults; this is not a finding.
> - **Stock layouts:** ordinary homes beneath root-owned `/home` pass. `/tmp` retains its separate sticky-directory check, so stock `1777` is not rejected by the new rule.
>
> P267-C1 blocks acceptance; it is not a Low for Task 28c Part C. Part 2 and the VM stage remain outside this verdict.
>
> No private operational material was found in the `60c4f85` diff. Review was read-only; no edits, commits, builds or tests were performed.

---

## Part 2 — Responses (Opus 5.5, through a helper session)

### P267-C1 (Medium) — answered: the class closed, in two parts

Answered in the working tree on top of `ceb2f56`, for review. DESIGN 14.4
*Answer to review P267* has the detail.

- **The class.** P264, P265 and P267 found one failure in four spellings:
  the preflight compared places by spelling, and a place has more
  spellings than a spelling rule can list.
- **Part 1: places by identity.**
  - A path's place is the device and inode of each component that exists
    as a real directory, down to the deepest one, plus the names below it.
  - Two paths overlap when one's deepest existing directory is on the
    other's way, and below it their names go on along one line.
  - An alias of a directory (a bind mount, a second mount of the file
    system, anything else) has its device and inode, so it is the same
    place. An absent destination below an aliased existing directory,
    your case, is covered.
  - The spelling comparison stays first, as a cheap test.
  - Path components are limited to `[A-Za-z0-9._-]`, the account-command
    launcher's rule, so a place can be listed in `sh` (designer's call).
- **Part 2: a backstop at the point of use.** Placing the sealed home and
  moving the control home to its archive both refuse an existing
  destination, through `fail` and the common report, and use `mv -T`.
  - The archive's name is checked free again before the record names it.
  - A home path that exists again after the archive move is refused.
  - Every other rename onto an installed path is `mv -fT`, never into a
    directory.

  An alias the preflight missed, or a race, becomes a refusal, not
  damage.
- **Not seen by Part 1:** a name alias inside one directory
  (case-folding). Part 2 catches it.
- **Tests:**
  - `install_script_refuses_homes_aliased_by_a_bind_mount_changing_nothing`.
    The test sandbox makes a real bind mount of `/home` at `/srv/homes` in
    its own mount namespace. The cases:
    - your case: an absent `/srv/homes/update-desk-pi`, with Pi's account
      not yet made;
    - an existing Pi home inside the control home spelt under the mount;
    - an absent Pi home inside an absent control home under the mount.

    Each is refused with nothing changed and no mutating tool run.
  - `install_script_never_moves_into_a_directory_that_appears`. The
    preflight is bypassed by a `useradd` that also creates the
    destination: first the sealed home's place, then the archive's. Each
    move refuses through the common report, the directory keeps only what
    it held, and no staging directory or archive record is left.

  The `mv` stand-ins of the earlier failure tests now match the `-T`
  moves.

The Part 2 plan is untouched.
