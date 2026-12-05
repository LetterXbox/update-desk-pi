# GPT-6 Astra review P154: Task 27 Part C1, the link rule

- **Review:** GPT-6 Astra, round P154 (2026-11-02), in its own worktree,
  of `git diff 2855cd1..a16c555`: the fixes for review P153 of PLAN M8
  Task 27 Part C1, which narrowed the merged-`/usr` link exception for
  packages: the link must change nothing, be owned by root and not be named
  by a dpkg statoverride. The apt verbs (C2), Parts D and E and the open
  owner question on systemd 257's own targets were out of scope. Code read
  only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with two findings (P154-C1, C2) and
  non-blocking notes. No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes. Line numbers refer
to `a16c555`.

---

## Part 1 — Review text (P154)

> **CHANGES REQUIRED**
>
> 1. **P154-C1 — Medium — Installed ancestor links bypass the new statoverride check.**\
>    References at `a16c555`: `update-desk/crates/ud-root/src/units/check.rs:971`, `check.rs:978`.
>
>    The installed-file filter retains only `relevant(p) || under_unit_dirs(p)`. Neither includes `/lib`, so the new `package_link(..., &overrides)` call never checks that installed ancestor.
>
>    **Failure scenario:** the disk has root-owned `/lib -> usr/lib`; an affected installed package lists `/lib`; statoverride contains `root root 0755 /lib`; and the candidate does not ship that link. The disk layout passes, the database parses, and the installed `/lib` entry is discarded. The check can accept despite the stated rule forbidding an override on the installed package’s merged link.
>
>    **Suggested fix:** include `at_or_above(p)` in the installed-file filter. Add an installed-version regression with the link absent from the candidate, testing overrides on both `/lib` and `/usr/lib`.
>
> 2. **P154-C2 — Medium — Malformed statoverride records are accepted.**\
>    Reference at `a16c555`: `update-desk/crates/ud-root/src/units/layout.rs:356`.
>
>    The parser ignores the first three fields and checks only that the fourth starts with `/`.
>
>    **Failure scenario:** a database containing `root root invalid-mode /opt/demo\n`, or `   /opt/demo\n`, is accepted. An otherwise valid merged-link download then passes, although the database is malformed and the requested behavior is refusal with `unit_link_unsupported`.
>
>    **Suggested fix:** validate owner, group, mode and path fields against the supported database grammar, refusing malformed records. Add regressions for empty fields and invalid modes alongside the existing `garbage` case.
>
> Non-blocking notes:
>
> - The candidate-link change closes P153-C1 for both an absent `/lib` and a real-directory `/lib`: neither produces the verified mapping required for acceptance.
> - P153-C2’s candidate ownership gap is addressed. Ustar and GNU use the correct uid/uname offsets; pax ownership overrides are consumed per entry, and both pending ownership fields participate in truncation detection. No additional definite ownership-parsing defect was found.
> - The same root-owned link on an already-merged disk remains accepted. The new positive test exercises a **new installation**, however, rather than an actual upgrade with an installed-file list.
> - Useful additional coverage includes GNU base-256 UIDs, simultaneous pax uid/uname overrides, override reset between entries, orphan pax uname, and an unreadable/non-regular statoverride database.
> - No other definite regressions or private operational material were found in the scoped diff.
>
> The review was **read-only**. No files were created, edited or committed; no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5)

Both findings and the notes are accepted. The systemd 257 rule is unchanged
and still awaits the owner.

| Finding | Response | Where |
|---|---|---|
| P154-C1 Installed ancestor links skip the statoverride check | The installed-file filter now also keeps every path at or above a search directory. So a merged-`/usr` link that an installed version lists meets the same rule as a downloaded one, statoverrides included. Test: `installed_merged_usr_link_meets_the_same_rule`. The installed version lists `/lib` and the candidate doesn't ship it. An override on `/lib` or on `/usr/lib` refuses; with no override the check passes. | `ud-root/src/units/check.rs`, tests |
| P154-C2 Malformed statoverride records | Each line must match what `dpkg-statoverride` writes, or the check refuses. A line has four fields separated by single spaces. The owner and group are each a name of `[A-Za-z0-9._-]` not starting with `-`, or `#` followed by digits. The mode is 1 to 5 octal digits, at most `07777`. The path is absolute and runs to the end of the line, so it may contain spaces. Blank lines refuse, since dpkg doesn't write them. Tests: the unit test `statoverride_grammar`; the root-ns test adds an invalid mode, leading spaces, an empty field and an empty line beside the existing garbage case. | `ud-root/src/units/layout.rs`, tests |
| Note: positive case as a real upgrade | The merged-disk positive case is now an upgrade over the stock tree. The installed version lists `/lib`, and the candidate ships the same root-owned `/lib -> usr/lib`. It passes. | tests |
| Note: owner-parsing coverage | New unit tests cover a GNU base-256 uid, a pax uid and user name in one header, overrides reset before the next entry, a pax uid that isn't digits, and an orphan pax `uid` or `uname`. An orphan record is refused as truncated, like any pax header with no entry after it. | `ud-root/src/units/tar.rs` |
| Note: unreadable or non-regular database | A statoverride database that is a directory, a link, or a file no one may read refuses. Root inside the test namespace has no permission-override capability, so the unreadable case really exercises the refusal. | tests |

### Notes

- DESIGN 14.4's P153 bullet now also covers links an installed version
  lists and spells out the statoverride grammar. PLAN Task 27 gains a P154
  note. No new designer's calls beyond the mode bound and the blank-line
  refusal stated above.
- **Corrected after review P155:** the P154-C2 response is reversed. Its
  grammar was not dpkg's: dpkg does not restrict account names to that set.
  The check no longer judges whether the database is well formed, because
  dpkg rejects a malformed database itself. It only finds every record dpkg
  could read as naming the merged link. See `astra-p155.md`.

### Verification

On the build host:
- fmt clean;
- `cargo clippy --locked --workspace --all-targets -- -D warnings` clean;
- `cargo test --locked --workspace --no-fail-fast`: 1531 passed, 0 failed,
  13 ignored (the existing environment-gated tests);
- all 65 root-ns tests ran through `bwrap` and passed, none skipped.

A search of the changed files found no private host names, addresses,
account names, thread ids or local paths.
