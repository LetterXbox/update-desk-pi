# GPT-6 Astra review P166: Task 27 Part C2b, config-files owners

- **Review:** GPT-6 Astra, round P166 (2026-11-02), in its own worktree,
  of `git diff edad6fd..d46d1bb`: the fixes for review P165 of PLAN M8
  Task 27 Part C2b, which decided disappearance by path coverage alone,
  for effect-set members too, and admitted awaits on consumers the
  transaction brings. Part D, Part E and the open owner question on
  systemd 257's own targets were out of scope. Code read only; the
  reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with one finding (P166-C1) and
  non-blocking notes. No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`d46d1bb`.

---

## Part 1 — Review text (P166)

> **CHANGES REQUIRED**
>
> 1. **P166-C1 — High: config-files packages are omitted from third-party ownership evidence.**
>
>    References: update-desk/crates/ud-root/src/unpack.rs:305, update-desk/crates/ud-root/src/unpack.rs:335, update-desk/crates/ud-root/src/unpack.rs:265, update-desk/docs/DESIGN.md:6905.
>
>    The `on_disk` filter excludes state `c`, and that filtered collection supplies every installed list. Excluding config-files packages as disappearance **targets** is correct, but excluding them as third-party **owners** is not.
>
>    Static inspection of the installed dpkg confirms the distinction: its list loader loads config-files packages, and `filesavespackage` counts a third package with a valid file list without requiring an installed state.
>
>    **Concrete failure scenario:** package C was removed without purging, retaining `/etc/demo/settings.conf` and its parent directory `/etc/demo` in its list. Subsequently installed package B ships only directories, including `/etc/demo`, and has a `postrm`; nothing depends on B. An unrelated candidate A is now unpacked. Other packages cover B’s common directories, while C covers `/etc/demo`. dpkg can therefore make B disappear and invoke `B.postrm disappear`. The wrapper omits C’s list, treats `/etc/demo` as saving B, and permits the transaction. The subsequent database check detects the removal only after it happened.
>
>    **Suggested fix:** separate disappearance targets from ownership evidence. Include config-files packages’ retained lists in the ownership index, while keeping them excluded as targets. Add a regression for this scenario and a corresponding real-dpkg VM case. **P165-C1 remains open.**
>
> Non-blocking notes:
>
> - **P165-C2’s effect-set exemption and unpack-order defects are addressed.** Installed and candidate lists are both checked against other candidates at update-desk/crates/ud-root/src/unpack.rs:273. The ownership omission above still prevents accepting the overall disappearance bound.
> - **P165-C3 is closed.** update-desk/crates/ud-root/src/step.rs:723 validates current await interests against judged versions before checking new awaited entries. The added tests cover newly installed consumers, upgrades introducing interests, and negative cases.
> - Apart from P166-C1, the third-package clause, `/.` handling, merged-`/usr` normalization and conservative diversion handling agree with the inspected scan. Architecture-qualified list queries preserve instance selection; existing transaction restrictions remain relevant to Multi-Arch support.
> - Local dpkg-query documentation confirms ordered lists separated by blank lines. The byte and subprocess-time limits fail closed. One diagnostic discrepancy remains: update-desk/crates/ud-root/src/units/dpkg.rs:230 can report `package_query_failed` after an oversized output causes SIGPIPE, before preserving the reader’s `TooLarge` result. Preserve that result first to match DESIGN’s promised `unit_check_limit`.
> - I found no concrete ordinary Debian 13 upgrade refusal to report. The synthetic compatibility tests and reported single-host inventory check do not establish general compatibility.
> - The added tests and VM-stage list address the original P165 scenarios. Add the residual-config ownership case above; parser boundary/error cases would also strengthen coverage. Reported test totals were not independently verified.
> - No additional regression or private operational material was found in the scoped diff.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5)

The finding and the notes are accepted. The systemd 257 rule is
unchanged and still awaits the owner.

| Finding | Response | Where |
|---|---|---|
| P166-C1 Config-files packages omitted as owners | The scan now separates disappearance **targets** from ownership **evidence**. Targets are unchanged: packages whose files are on disk, and set members' candidate lists. Evidence is every package dpkg holds a list for, packages with only configuration files (`c`) included; a `c` package is never a target. Both groups are read in the same bounded `dpkg-query -L` call. Packages at `n` have no list and are not read. Tests: in the review's scenario, `c` package C keeps `/etc/demo` and directory-only B is otherwise covered. B is refused as `apt_removal`, and without C's list B passes. A wholly covered `c` package is never a target. | `ud-root/src/unpack.rs`, tests |
| Note: an oversized `-L` output reported as `package_query_failed` | The reader's result is now settled before dpkg-query's exit status. An oversized output therefore refuses as `unit_check_limit`, as DESIGN says, even when dpkg-query then dies on the closed pipe. Test: `oversize_reported_before_the_exit_status` (a unit test, since the stub cannot easily pass 128 MiB). | `ud-root/src/units/dpkg.rs` |
| Note: parser boundary and error cases | Parsing is now strict and separately tested. Each list has at least one line, and exactly one blank line separates two lists, with none first or last. Test `list_output` covers: a blank line first or last; two blank lines; a missing or extra list; a path that isn't absolute; a line in another form; a no-files line naming another package; no final newline; a control character; bytes that aren't UTF-8; and the oversize case. | `ud-root/src/units/dpkg.rs` |
| Notes: P165-C2, P165-C3, the scan's other clauses | No change needed. | — |

### Notes

- **VM stage, added:** the review's scenario on a real dpkg, and how
  `dpkg-query -L` prints a `c` package, empty list included. The build
  host had no `c` package to check; the reader accepts a list, or dpkg's
  "does not contain any files" line, for one.
- No existing fixture tripped the change.
- PLAN Task 27 gains a P166 note.

### Verification

On the build host:
- fmt clean;
- `cargo clippy --locked --workspace --all-targets -- -D warnings` clean
  (run after the last code change), and also clean for `ud-root` without
  the test hooks;
- `cargo test --locked --workspace --no-fail-fast`: 1629 passed, 0 failed,
  13 ignored (the existing environment-gated tests);
- all 124 root-ns tests ran through `bwrap` and passed, none skipped;
- the release build of `ud-root` contains none of the test-hook strings.

A search of the changed files found no private host names, addresses,
account names, thread ids or local paths.
