# GPT-6 Astra review P150: Task 27 Part C1, the unit check

- **Review:** GPT-6 Astra, round P150 (2026-11-02), in its own worktree,
  of `git diff 1188cff..f7c0c9d`: PLAN M8 Task 27 Part C1, the
  file-by-file unit check the root wrapper runs before an apt change
  installs anything, and the live check after (DESIGN 14.4 *Units an apt
  change brings in*, with the 14.13 exemption and generator rule). The apt
  verbs (C2) and Parts D and E were out of scope. The open owner question
  on systemd 257's own targets was excluded. Code read only; the reviewer
  did not compile or run the tests.
- **Verdict:** **changes required**, with five findings (P150-C1 to C5)
  and non-blocking notes. No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes. Line numbers refer
to `f7c0c9d`.

---

## Part 1 — Review text (P150)

> **CHANGES REQUIRED**
>
> 1. **P150-C1 — High — Changed targets of existing links can escape checking.**\
>    `update-desk/crates/ud-root/src/units/check.rs:882`\
>    Links whose targets remain inside a search directory are excluded from the reverse-link map. For example, `demo.service.d/x.conf` can point to `/usr/lib/systemd/system/shared.conf`. A package replacing `shared.conf` with `FailureAction=reboot` is ignored because that target is classified as `Place::Other`; `demo.service` need never become affected.\
>    **Fix:** map linked files and directories back to every consuming unit, including targets inside search directories. Check their candidate contents in each consumer’s scope, or refuse unresolved mappings. Add an engine regression for this example.
>
> 2. **P150-C2 — High — Exempt files hide aliases from dependency checking.**\
>    `update-desk/crates/ud-root/src/units/check.rs:750`\
>    Exempt candidate files are skipped before parsing, including their `[Install] Alias=` declarations. A candidate special unit can declare a new alias while another candidate depends on that alias. With no existing symlink, `systemctl show` reports the alias as not found and the check accepts it, although enabling the alias makes that dependency reach the exempt shutdown unit. The installed-file exemption at line 677 has the same omission.\
>    **Fix:** collect aliases from exempt files while retaining their action/dependency exemption. Include those aliases in the forbidden-name closure. Test an alias declared only in the candidate file.
>
> 3. **P150-C3 — High — Duplicate archive paths reuse the first file’s safety result.**\
>    `update-desk/crates/ud-root/src/units/check.rs:484`\
>    Candidate parse results are cached by package and path, while the tar reader permits repeated paths. An archive containing a safe `demo.service` followed by the same path with `FailureAction=reboot` assesses both entries using the first entry’s parsed contents. The unsafe file therefore escapes the required per-file check.\
>    **Fix:** reject duplicate normalized archive paths, or give each entry a distinct parse identity and assess every occurrence. Add a safe-first/unsafe-second regression.
>
> 4. **P150-C4 — High — Stale masked or missing units are accepted.**\
>    `update-desk/crates/ud-root/src/units/show.rs:176`\
>    `loads()` returns successfully for `masked` and `not-found` before checking `NeedDaemonReload`. Consequently, a dependency reported with either state and `NeedDaemonReload=yes` is accepted in both pre-install and live checking. This violates the explicit stale-view refusal and can trust an obsolete mask after the disk configuration has changed.\
>    **Fix:** reject `NeedDaemonReload=yes` before either early return. Cover both states through the engine driver.
>
> 5. **P150-C5 — Medium — Tar size rounding overflows before enforcing the cap.**\
>    `update-desk/crates/ud-root/src/units/tar.rs:195`\
>    `n.div_ceil(512) * 512` uses unchecked multiplication. A GNU/PAX size near `u64::MAX` wraps to zero in the documented release configuration. For a skipped file, the reader can then accept missing payload bytes instead of refusing the oversized, truncated archive; debug builds panic instead.\
>    **Fix:** reject sizes exceeding the remaining archive budget before rounding, and use checked arithmetic. Add boundary cases near `u64::MAX`.
>
> Non-blocking notes:
>
> - `tar.rs:431` omits `pax_size` from its pending-header check, accepting an orphan size-only PAX header. Include it in truncation validation.
> - Refusal details still pass through desk-side secret redaction. Add an end-to-end regression using the newly permitted backslash escapes.
> - The root-ns tests exercise the real engine with external-executable stubs. The driver requires `test-hooks`, excluding it from the documented release build. I found no definite new test flake or private operational material.
>
> The review was **read-only**. No files were created, edited, or committed; no compilation, tests, or network requests were performed.

---

## Part 2 — Responses (Opus 5.5)

All items are accepted. The systemd 257 rule is unchanged and still awaits the owner.

| Finding | Response | Where |
|---|---|---|
| P150-C1 Changed link targets | Every link on the search path is now mapped back from its target, whether that target is inside the unit directories or not, through each hop of a chain and the canonical end. A package file at a target makes the link's unit affected. It is judged as that unit's file, drop-in or dependency entry, in that unit's scope and under the link's path. Anything that cannot be placed through a link is refused: a package link or directory where a file is read, or a link at a directory above a target. The review's example, `demo.service.d/x.conf` pointing to `shared.conf`, is test `linked_files_checked_in_each_consumers_scope`, which replaces the earlier outside-link test. | `ud-root/src/units/check.rs`, tests |
| P150-C2 Exempt files hiding aliases | Exempt files, on disk and downloaded, are now parsed for their `Alias=` names, which join the forbidden set; their actions and dependencies stay exempt. The aliases declared by every shutdown-unit file on disk are added too, affected or not. Test `alias_declared_by_an_exempt_file_is_forbidden` covers an alias that only the downloaded `reboot.target` declares. An existing test now expects `ctrl-alt-del.target` among a `systemd` upgrade's affected units, since `reboot.target`'s own `Alias=` is read. | `ud-root/src/units/check.rs`, tests |
| P150-C3 Duplicate archive paths | The tar reader refuses the same normalised path twice, and parses are keyed by archive path. Test `duplicate_archive_paths_refused` puts the safe entry first and the unsafe one second. | `ud-root/src/units/tar.rs`, `check.rs`, tests |
| P150-C4 Stale masked or missing units | `NeedDaemonReload=yes` is refused before the masked and not-found early returns. Test `stale_masked_or_missing_units_refused` covers both states, before install and in the live check. | `ud-root/src/units/show.rs`, tests |
| P150-C5 Tar size overflow | A size is checked against the remaining budget before rounding, and all byte counting uses checked arithmetic. Test `huge_sizes_refused_without_overflow` covers header and pax sizes from `u64::MAX` down, and the exact budget edge. | `ud-root/src/units/tar.rs`, tests |
| Note: orphan pax size | A pax header carrying only a size, with no entry after it, is refused as truncated. Test `orphan_pax_size_refused`. | `ud-root/src/units/tar.rs` |
| Note: redaction of refusal details | Test `unit_path_details_are_redacted_through_the_client` puts a saved key in a refusal detail, next to `\x2d`, `@` and `:` and once written with a JSON escape. It comes out redacted through the whole client path. | `ud-adapters/src/root.rs` |

### Notes

New designer's calls, in DESIGN 14.4 "As built (Part C1)":
- Any repeated normalised path refuses the whole archive. Paths are compared as keyed 64-bit hashes to keep memory small, so a collision can only cause a refusal.
- Link targets are recorded in every form a package could reach. A refusal names the link's path.
- A linked file outside the unit directories is checked in its consumer's scope rather than always refused.

### Verification

On the build host:
- fmt clean;
- `cargo clippy --locked --workspace --all-targets -- -D warnings` clean;
- `cargo test --locked --workspace --no-fail-fast`: 1509 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 48 root-ns tests ran through `bwrap` and passed, none skipped.

A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
