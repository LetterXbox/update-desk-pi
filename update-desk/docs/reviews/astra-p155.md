# GPT-6 Astra review P155: Task 27 Part C1, the link rule

- **Review:** GPT-6 Astra, round P155 (2026-11-02), in its own worktree,
  of `git diff a16c555..d763c36`: the fixes for review P154 of PLAN M8
  Task 27 Part C1. Installed versions' merged links meet the same rule as
  downloaded ones, and statoverride lines must match a stated grammar. The
  apt verbs (C2), Parts D and E and the open owner question on systemd
  257's own targets were out of scope. Code read only; the reviewer did not
  compile or run the tests.
- **Verdict:** **changes required**, with three findings (P155-C1 to C3)
  and non-blocking notes. No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`d763c36`.

---

## Part 1 — Review text (P155)

> **CHANGES REQUIRED**
>
> 1. **P155-C1 — Medium — Equivalent dpkg paths bypass the statoverride check.**
>
>    References at `d763c36`: `update-desk/crates/ud-root/src/units/layout.rs:362`, `layout.rs:385`, `layout.rs:322`.
>
>    The parser accepts any absolute path and stores its spelling unchanged. dpkg normalizes leading `/` and `./` components before looking up overrides.
>
>    **Failure scenario:** the database contains `#1000 #0 755 /./lib\n`, and the candidate ships root-owned `/lib -> usr/lib` over an already-merged disk. The checker retains `/./lib`, so neither lookup for `/lib` nor `/usr/lib` finds it. dpkg interprets that record as an override for `/lib`, defeating the ownership safeguard. `//lib` has the same problem.
>
>    **Suggested fix:** normalize override keys according to dpkg’s lookup rules, or refuse noncanonical spellings. Add installed-link and candidate-link regressions for these forms.
>
> 2. **P155-C2 — Medium — The account-name restriction rejects valid dpkg output.**
>
>    Reference at `d763c36`: `update-desk/crates/ud-root/src/units/layout.rs:375`.
>
>    dpkg resolves account names from the account database; it does not impose this character whitelist. Valid Linux account names can end in `$`, and dpkg can write those names into statoverride.
>
>    **Failure scenario:** an existing account `demo$` owns an unrelated override recorded as `demo$ root 750 /srv/demo\n`. The new parser rejects it. Because `statoverrides()` runs unconditionally, otherwise valid package checks fail, even when no affected package touches that path.
>
>    **Suggested fix:** support dpkg-compatible account tokens, including trailing `$`, and correct the documentation’s claim that this whitelist is dpkg’s grammar. Add a positive regression for such an unrelated override.
>
> 3. **P155-C3 — Medium — Malformed databases still pass, leaving P154-C2 incomplete.**
>
>    References at `d763c36`: `update-desk/crates/ud-root/src/units/layout.rs:360`, `layout.rs:362`, `layout.rs:370`.
>
>    Three unchecked cases remain:
>    - `text.lines()` accepts a final record without its required newline.
>    - Numeric accounts accept arbitrarily large digit strings without overflow validation.
>    - `BTreeSet::insert` silently collapses duplicate paths; dpkg rejects duplicate overrides.
>
>    **Failure scenario:** an otherwise valid merged-link candidate passes with an unrelated database record `root root 755 /opt/demo` lacking its final newline. Likewise, `#18446744073709551616 root 755 /opt/demo\n` passes this parser but fails dpkg’s numeric conversion. Two records for `/opt/demo` also pass here and fail dpkg.
>
>    **Suggested fix:** require newline termination for every nonempty record, validate numeric conversions against the supported dpkg representation, and reject duplicate normalized paths. Add database-level regressions for each case.
>
> Non-blocking notes:
>
> - **P154-C1’s original filter omission is fixed.** Installed `/lib` now reaches `package_link`. Real directories such as `/usr` and `/etc` skip that logic because `read_link` fails, and they classify as `Place::Other`; no directory regression was found.
> - The original P154-C2 examples—invalid modes, empty fields and blank lines—now refuse. The mode bound agrees with dpkg’s `07777` limit.
> - The new upgrade fixture correctly supplies installed and candidate versions over a merged stock tree. It exercises upgrade checking through stubs, not an actual package installation.
> - The tar fixtures correctly cover base-256 ownership, combined pax ownership, reset between entries, invalid UID text and orphan records. The nonregular and unreadable database fixtures target the intended refusal paths.
> - Grammar comparisons used local manuals and static inspection of dpkg 1.22.22. No private operational material was found in the scoped diff.
>
> The review was **read-only**. No files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5)

All three findings are accepted. All three followed from the P154 rule
that a malformed statoverride database refuses. That rule had the desk
re-implement dpkg's grammar, and each round found another gap. So the rule
is changed rather than tightened again, and the P154-C2 response is
reversed. The systemd 257 rule is unchanged and still awaits the owner.

**The new rule.** The check no longer judges whether the database is well
formed. The installed dpkg rejects a malformed database itself, and its
reader stops on these errors:
- "statoverride file is missing final newline";
- "statoverride file contains empty line";
- "syntax error in statoverride file";
- "invalid statoverride uid/gid/mode";
- "multiple statoverrides present for file".

So the check only has to find every record dpkg could read as naming the
merged link, and it over-matches. Every line, including an unterminated
last one, is read from its start and from just after each space. Each rest
of the line is a candidate path. A candidate is normalised: leading runs of
`/` and `./` are stripped, `//` collapsed, `.` components and a trailing
`/` dropped. If it then equals `X` or `usr/X` (for the link `/X`), or has
any `..` component, the link refuses. Matching more than dpkg does only adds
refusals.

A database that exists but isn't a regular file, can't be opened or read,
or exceeds 16 MiB still refuses.

| Finding | Response | Where |
|---|---|---|
| P155-C1 Equivalent dpkg paths | Covered by the normalisation above. Tests: the unit test `statoverride_records_naming_the_link` matches `/lib`, `/./lib`, `//lib`, `/lib/`, `/./usr/./lib`, `/usr//lib`, `/../lib`, `lib` and `./usr/lib`. Each is tried after extra spaces and after a `demo$` owner. It doesn't match `/usr/lib/foo`, `/library`, `/srv/lib`, `/usr/lib64` or `/lib/x`. In root-ns, a `/./lib` override refuses for a downloaded link and for an installed one, and so does a line naming `/lib` with doubled spaces. | `ud-root/src/units/layout.rs`, tests |
| P155-C2 Account names | The account-name whitelist and the grammar check are deleted. A `demo$` owner on an unrelated path now passes, in root-ns too. | `ud-root/src/units/layout.rs`, tests |
| P155-C3 Malformed databases | Left to dpkg, which rejects each case named (missing final newline, numeric overflow, duplicates) before it unpacks anything. In root-ns, databases whose malformed records name only unrelated paths now pass a merged-link upgrade. That covers garbage, an invalid mode, leading spaces, a duplicate pair, an oversized id, no final newline and an empty line. | tests |

### Notes

- **Designer's calls** (DESIGN 14.4 states the rule they follow from):
  - the matcher works on bytes, so content that isn't UTF-8 is matched
    rather than refused;
  - any `..` component counts as a match, so an unrelated override such
    as `/srv/../x` refuses every merged-`/usr` link upgrade on that host.
    Such overrides should be rare.
- The matcher summarises each line right to left, so it runs in linear time
  even for lines with many spaces.
- **Test flake, outside this change:** `ud-store`'s
  `existing_state_files_are_tightened_on_open` failed once on the first run
  and passed on a full re-run. Its first `Store::open` doesn't use the retry
  helper its file documents for a lock briefly held by another test's child
  process. `ud-store` is unchanged since `251bea5`. The fix is queued as a
  small test change.
- `astra-p154.md` carries a correction note. PLAN Task 27 marks the P154-C2
  note as reversed and gains a P155 note.

### Verification

On the build host:
- fmt clean;
- `cargo clippy --locked --workspace --all-targets -- -D warnings` clean;
- `cargo test --locked --workspace --no-fail-fast`: 1531 passed, 0 failed,
  13 ignored (the existing environment-gated tests), on the re-run noted
  above;
- all 65 root-ns tests ran through `bwrap` and passed, none skipped.

A search of the changed files found no private host names, addresses,
account names, thread ids or local paths.
