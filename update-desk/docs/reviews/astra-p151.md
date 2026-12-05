# GPT-6 Astra review P151: Task 27 Part C1, the P150 fixes

- **Review:** GPT-6 Astra, round P151 (2026-11-02), in its own worktree,
  of `git diff f7c0c9d..621c5a4`: the fixes for review P150 of PLAN M8
  Task 27 Part C1 (the unit check). The apt verbs (C2), Parts D and E and
  the open owner question on systemd 257's own targets were out of scope.
  Code read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with five findings (P151-C1 to C5)
  and non-blocking notes. No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes. Line numbers refer
to `621c5a4`.

---

## Part 1 — Review text (P151)

> **CHANGES REQUIRED**
>
> 1. **P151-C1 — High — Replacing a linked directory’s target escapes detection.**\
>    `update-desk/crates/ud-root/src/units/check.rs:903`\
>    `Links::hit()` never matches a directory target itself: `in_dir()` requires a child, and `below()` requires a strict ancestor. For example, `demo.service.d -> /opt/current -> /opt/v1` records both directory targets, but a package replacing `/opt/current` with a symlink to `/opt/v2` is skipped. Unsafe drop-ins under the new destination can therefore escape checking.\
>    **Fix:** match directory targets exactly, seed their consumers, and refuse replacement links unless their complete effects can be checked. Cover both `.d` and `.wants` directory chains.
>
> 2. **P151-C2 — High — Filesystem-equivalent paths and ancestor-link hops remain unmapped.**\
>    `update-desk/crates/ud-root/src/units/check.rs:936`\
>    The map stores written targets and canonical endpoints, but package paths are compared literally. On merged `/usr`, a drop-in pointing to `/usr/lib/systemd/system/shared.conf` does not match a package entry at `lib/systemd/system/shared.conf`; that entry becomes `Place::Other` and its unsafe contents are skipped. Also, `read_link(last)` follows intermediate directories without recording their hops: for `/opt/a/file.conf`, with directory links `a -> b -> c`, replacing `/opt/b` can escape detection.\
>    **Fix:** resolve path components and match package paths through existing filesystem aliases, including existing ancestors of new files. Retain every traversed link for replacement detection; refuse unresolved cases. Add engine regressions for both examples.
>
> 3. **P151-C3 — High — Link-related retention can discard required unit contents.**\
>    `update-desk/crates/ud-root/src/units/check.rs:1276`\
>    `Keep::Name` overrides `want(p, k)`. If `demo.service.wants` points to `/usr/lib/systemd/system`, a candidate `helper.service` under that directory is retained only by name. Its normal unit-file assessment then silently skips `Data::None`, while the dependency assessment considers it covered. A candidate `FailureAction=reboot` can pass.\
>    **Fix:** combine retention requirements, preserving content whenever either the ordinary path or any consumer requires it. Treat missing retained content for a regular unit file or drop-in as an error. Add a regression where one entry serves both roles.
>
> 4. **P151-C4 — High — Unaffected installed aliases arrive too late for exemption rules.**\
>    `update-desk/crates/ud-root/src/units/check.rs:1451`\
>    `declared_special_aliases()` discards the owner–alias relationships and adds names only after discovery and evaluation. Suppose installed `reboot.target` declares `Alias=custom-reboot.target`, without an existing alias symlink. A candidate `custom-reboot.target.d/x.conf` adding `Wants=ordinary.service` receives ordinary checking and can pass, although §14.13 forbids every dependency added by that shutdown unit’s drop-ins. Other aliases of these late-added names also remain absent from the forbidden set passed to `safe_outside()`.\
>    **Fix:** collect and join the installed owner–alias pairs before closure and evaluation, so membership, strict drop-in checking, and dependency traversal use the same complete relationships.
>
> 5. **P151-C5 — High — Remapped candidates receive exemptions based only on basename.**\
>    `update-desk/crates/ud-root/src/units/check.rs:796`\
>    `special_path(origin)` checks only the last component. With the new remapping, a `systemd` package file such as `/opt/example/reboot.target`, consumed through `demo.service`, receives the shutdown-file exemption even though its archive path is not a special unit’s file on the search path. Its reboot actions are ignored.\
>    **Fix:** require the original archive path to classify as `Place::UnitFile` with a §14.13 name before granting the candidate exemption. Test a same-basename file outside the unit directories.
>
> Non-blocking notes:
>
> - P150-C3–C5’s duplicate-path, stale-view, and arithmetic fixes look correct by inspection. Repeated slashes are rejected; case remains significant.
> - The orphan PAX-size check and client-path redaction regression address the previous notes.
> - The namespace regressions call the real engine. The added `ctrl-alt-del.target` expectation is consistent with reading `Alias=`.
> - No private operational material was found in the diff.
>
> The review was **read-only**. No files were created, edited, or committed; no compilation, tests, or network requests were performed.

---

## Part 2 — Responses (Opus 5.5)

All items are accepted. C1, C2, C3 and C5 are holes in the link remapping that answered P150-C1. Following arbitrary host links is open-ended, so the remapping is not patched. It is replaced by a refusal rule, the alternative P150-C1 itself offered ("or refuse unresolved mappings"). C4 is fixed on its own terms. The systemd 257 rule is unchanged and still awaits the owner.

| Finding | Response | Where |
|---|---|---|
| P151-C1 Directory link targets | No longer reachable. A directory that is a link, anywhere on the search path (first level, `*.d`, `*.wants`, `*.requires`, `*.upholds`), refuses the check as `unit_link_unsupported`, naming the path. Test `directory_link_on_search_path_refused`, for both `.d` and `.wants`. | `ud-root/src/units/layout.rs`, tests |
| P151-C2 Equivalent paths and ancestor hops | **Merged `/usr`:** handled, not refused. Each search directory must be canonical, or reached only through merged `/usr`'s root-owned top-level link (`/lib -> usr/lib`) to another search directory. Every path a package, dpkg (including `md5sums`) or a link names is normalised against the canonical set, so `lib/systemd/system/x` and `usr/lib/systemd/system/x` are one path. **Ancestor hops:** a link at an ancestor of a search directory refuses, unless it is merged `/usr`'s own. Links are never followed beyond the single hop allowed. Tests `merged_usr_paths_are_one_path` and `link_chain_refused`. The root-ns harness now builds a merged-`/usr` root, as Debian 13 has. | `ud-root/src/units/layout.rs`, `check.rs`, tests |
| P151-C3 Retention by name | The link-target retention in the archive filter is deleted, together with the `Links` map and consumer seeding. A unit file that is a link is not read. Its target is judged under its own name, and the alias joins the affected set. Tests `alias_link_adds_target_to_affected_set` and `linked_drop_in_refused`; P150's example is now refused. | `ud-root/src/units/check.rs`, tests |
| P151-C4 Installed aliases too late | Before the closure, aliases are collected from links on disk and in packages, from `Alias=` in every downloaded unit file, and from `Alias=` in every 14.13 unit file on disk. Membership, the strict drop-in rule and the forbidden names passed to `safe_outside()` all use these groups. Test `installed_alias_makes_candidate_drop_in_strict`. | `ud-root/src/units/check.rs`, tests |
| P151-C5 Exemption by basename | `Cand::origin` and its remapped exemptions are deleted. The exemption applies only to a regular file at its canonical first-level place, with its 14.13 name, in `systemd`'s `md5sums` with a matching MD5. Nothing is followed. Test `special_basename_outside_search_dirs_not_exempt`. | `ud-root/src/units/check.rs`, tests |

### Notes

**The link rule** (a designer's call, under "refused when it cannot be established" in DESIGN 14.4) is a precondition checked before any closure. Every first-level entry, and every entry of a `*.d`, `*.wants`, `*.requires` or `*.upholds` directory, must be one of:
- a regular file;
- a real directory;
- a mask: a link to exactly `/dev/null`;
- a one-hop alias or enablement link.

An alias or enablement link must be named as a unit, either at the first level or in a dependency directory. It points to a unit name in a search directory and is written in one of three forms:
- absolute: `<search dir>/<unit name>`;
- relative, at the first level: `<unit name>`;
- relative, in a dependency directory: `../<unit name>`.

Its target must be a regular file or absent. Anything else refuses with `unit_link_unsupported`, including a drop-in that is a link. Links in packages, both archives and installed listings, are held to the same forms.

**Honest limit:** a host where an administrator linked an override in from elsewhere is refused, with the path named.

**The two relative forms** go beyond the first brief's absolute-only wording. Stock Debian 13 ships same-directory relative aliases in `/usr/lib/systemd/system`, such as `ctrl-alt-del.target -> reboot.target`. systemd's generators write `../unit` links in dependency directories. Refusing them would refuse every stock host. Test `stock_like_tree_passes` covers a tree with `.wants` links, a `default.target` link, D-Bus aliases and masks.

**P150's three link designer's calls are removed.** DESIGN states that the remapping was replaced. PLAN marks the P150-C1 entry superseded and adds a P151 note. In hindsight the pre-P150 behaviour, which refused links outside the search directories, was closer to right than the remapping that replaced it.

### Verification

On the build host:
- fmt clean;
- `cargo clippy --locked --workspace --all-targets -- -D warnings` clean;
- `cargo test --locked --workspace --no-fail-fast`: 1520 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 57 root-ns tests ran through `bwrap` and passed, none skipped.

A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
