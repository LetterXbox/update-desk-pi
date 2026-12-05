# GPT-6 Astra review P156: Task 27 Part C1, the link rule

- **Review:** GPT-6 Astra, round P156 (2026-11-02), in its own worktree,
  of `git diff d763c36..216bdf5`: the fixes for review P155 of PLAN M8
  Task 27 Part C1. The check stopped judging the statoverride database's
  grammar and now over-matches records that could name the merged link.
  The apt verbs (C2), Parts D and E and the open owner question on systemd
  257's own targets were out of scope. Code read only; the reviewer did not
  compile or run the tests.
- **Verdict:** **changes required**, with one finding (P156-C1) and
  non-blocking notes. No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local worktree are reduced to their file and line labels. Line
numbers refer to `216bdf5`.

---

## Part 1 — Review text (P156)

> **CHANGES REQUIRED**
>
> 1. **P156-C1 — Medium — Embedded NUL bytes hide overrides that dpkg applies.**
>
>    References at `216bdf5`: `layout.rs:401`, `layout.rs:427`.
>
>    **Failure scenario:** the database contains the bytes `b"#1000 #0 755 /lib\0ignored\n"`, and a candidate supplies root-owned `/lib -> usr/lib` over an already-merged disk. The matcher compares `lib\0ignored` with `lib` and finds no override. dpkg reads the newline-delimited record but treats its path as a NUL-terminated string, registering the override for `/lib`. The candidate therefore passes despite an override that changes its ownership.
>
>    Static inspection of the local dpkg 1.22.22 binaries confirms the length-based record parsing followed by C-string filename lookup. This is a missed record naming the protected link, within the new rule’s scope.
>
>    **Suggested fix:** additionally normalize and match each candidate’s prefix ending at its first NUL, while preserving the existing full-suffix matching. Add byte-level regressions for `/lib\0ignored`, `/./lib\0ignored` and `/usr/lib\0ignored`, plus installed-link and downloaded-link refusal cases. Unrelated malformed records should continue to pass.
>
> Non-blocking notes:
>
> - Apart from NUL handling, the right-to-left summary implements the stated normalization correctly. Three retained components prevent longer paths from matching either permitted shape; `dotdot` survives truncation. Empty lines, space-only lines and `/` produce no match, and leading spaces still expose subsequent candidates.
> - Both installed and downloaded links still consult the overrides through `package_link` (`check.rs:983`, `check.rs:1053`). The installed ancestor filter remains intact.
> - The flipped root-ns expectations agree with the revised rule. Existing unreadable/nonregular database refusals and the 16 MiB read cap remain intact. Explicit tests for the summary’s empty/space/root-only cases and `..` beyond three components would strengthen coverage.
> - Memory amplification merits improvement: every slash retains a summary with a separately allocated component vector. A slash-heavy line within the 16 MiB cap can require over 1 GiB of allocations on a 64-bit host. This is a static estimate, not a measurement.
> - No private operational material or other definite functional regressions were found in the scoped diff.
>
> The review was **read-only**. No files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5)

The finding and the notes are accepted. The systemd 257 rule is unchanged
and still awaits the owner.

| Finding | Response | Where |
|---|---|---|
| P156-C1 Embedded NUL bytes | The database is now cut into lines at every NUL as well as every newline. dpkg looks a path up as a C string, so a NUL ends it; the part after a NUL is read as a line of its own. This only adds matches. Tests: the unit test matches `/lib\0ignored`, `/./lib\0ignored`, `/usr/lib\0ignored` and a record after a NUL on the same line, and doesn't match `/srv/x\0lib`. In root-ns, `/lib\0ignored` refuses both a downloaded and an installed link. The unrelated malformed records from P155 still pass. | `ud-root/src/units/layout.rs`, tests |
| Note: memory amplification | `Overrides::names` is now one right-to-left scan per line. It keeps a fixed summary of the components after the current slash (at most three, plus a `..` flag) and allocates nothing. Time is linear and memory constant per line, where each slash used to keep its own vector. | `ud-root/src/units/layout.rs` |
| Note: summary edge cases | New unit cases: an empty line, a line of spaces only, a lone `/`, an empty path, and `/a/b/c/../lib`, a `..` beyond the third component, which matches. | `ud-root/src/units/layout.rs` |

### Notes

- **Narrowed candidate starts:** a line's own start is no longer a
  candidate; only the positions just after each space are. A dpkg record
  always has its path after three spaces, since owner, group and mode come
  first. A line without them is a syntax error, and dpkg stops on it. Keeping
  the line start would also have matched `/srv/x\0lib`, where dpkg reads only
  `/srv/x`. DESIGN 14.4 now states the starts this way.
- **The P155 test flake is fixed:** `existing_state_files_are_tightened_on_open`
  makes the open it expects to be refused through `open_retrying`. That is the
  retry its file already documents, now returning the result instead of
  unwrapping it.
- PLAN Task 27 gains a P156 note.

### Verification

On the build host:
- fmt clean;
- `cargo clippy --locked --workspace --all-targets -- -D warnings` clean;
- `cargo test --locked --workspace --no-fail-fast`: 1531 passed, 0 failed,
  13 ignored (the existing environment-gated tests), in one run;
- all 65 root-ns tests ran through `bwrap` and passed, none skipped.

A search of the changed files found no private host names, addresses,
account names, thread ids or local paths.
