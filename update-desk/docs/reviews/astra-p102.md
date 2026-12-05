# GPT-6 Astra review P102: code review of Task 21c

- **Review:** GPT-6 Astra, round P102 (2026-10-29), in its own worktree,
  of the Task 21c code, `git diff 5357dc9..2e267b2`, with the eleven
  deviations disclosed in the brief.
- **Verdict:** **changes required**: two High, one Medium and one Low
  finding. Eight disclosed deviations were judged acceptable. The one
  about apt's `partial/` was judged to fail closed correctly, and stays
  open for the owner and VM stage A. No private detail was found. The
  reviewer did not build or run the tests. The owner choices Q1 to Q6
  were not judged.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that line breaks are
written as backslashes.

---

## Part 1 — Review text (P102)

> **CHANGES REQUIRED**
>
> Reviewed `5357dc9..2e267b2` against DESIGN 3.7.3–3.7.4, Task 21c, and the P94/P101 records. The reported tests, clippy results and release build remain **author claims**; I did not build or run tests.
>
> 1. **P102-C1 — High — `update-desk/crates/ud-adapters/src/apt.rs:696` — Configurable evidence roots are not bound to the APT commands.**
>
>    `scan()` uses the record’s three roots, but `apt-config` and the simulation use fixed argv and the host’s ordinary APT paths. A record can therefore combine a fresh stamp and stable lists from one tree with a zero-update simulation against another. Fingerprinting both inputs does not establish that they describe the same package state.
>
>    **Fix:** reject nondefault evidence roots in production until their relationship to APT’s actual configuration is verified, or implement a reviewed execution contract binding both commands and scans to the same configuration and lists. Keep synthetic-root injection available to tests. Add a regression proving mismatched trees cannot produce `NoNewer`.
>
> 2. **P102-C2 — High — `update-desk/crates/ud-adapters/src/apt.rs:661` — List symlinks can satisfy the generation check without covering their targets.**
>
>    The lists scan retains symlink metadata, and the generation predicate accepts every non-`lock` entry with an old enough ctime. It does not reject symlinks. A package index reached through a symlink can change without changing that symlink’s inode, ctime or device. Consequently, the identity and same-filesystem checks do not establish the generation of the index APT consumes.
>
>    **Fix:** conservatively reject symlinks and unsupported entry types in the lists scan. If linked indexes are intended to be supported, specify and implement target identity, device and generation checks under the read contract. Add a regression with an unchanged link and a changed target; zero updates must not become `NoNewer`.
>
> 3. **P102-C3 — Medium — `update-desk/crates/ud-adapters/src/apt.rs:406` — The settings depth limit silently produces a “complete” scan.**
>
>    `Enumerate` stops descending when its depth reaches zero without marking the listing capped. The adapter accepts every directory at line 431. Thus files below the eight-level traversal boundary are neither searched for `#include` nor included in `settings_time`, yet `problems` can remain empty. This contradicts the complete-scan requirement; documenting eight levels does not make omitted entries complete.
>
>    **Fix:** detect directories at the traversal boundary and mark the scan incomplete, or extend traversal within a bounded budget that explicitly reports depth exhaustion. Test a hidden file beyond the boundary, including `#include` and newer timestamps.
>
> 4. **P102-C4 — Low — `update-desk/crates/ud-adapters/tests/apt.rs:371` and `:389` — Race-test coverage is overstated.**
>
>    `keyring_target_changing_type_incomplete` creates an already-invalid target; no type change occurs. `apt_config_file_swapped_for_fifo_or_symlink_incomplete` replaces the file before scanning. These establish static rejection, not the planned during-scan transitions. The latter difference is also missing from PLAN’s disclosed substitutions.
>
>    **Fix:** add deterministic transition tests at the relevant scan boundaries, or rename the tests and accurately narrow the coverage claim. Existing read-contract race tests support individual operations but do not establish every adapter-level transition.
>
> The tests otherwise provide substantial coverage of the listed parser consistency checks, held packages, strict list/stamp ordering, device mismatch, include rejection, app-reader validation, metadata-only routing and stored OS claims. Additional properties not established by the new tests include the 200-entry held/removal retention bounds—the bounded-list test exercises installs only—and exact inclusive 36-hour/two-hour boundaries. The disclosed settings-time adjustment is reasonable unit-test composition, but is not a complete real-host `NoNewer` demonstration.
>
> | # | Deviation | Judgment |
> |---|---|---|
> | 1 | Unprivileged `partial/` access | **Correctly fails closed.** Keep VM stage A unresolved. A design decision must define how complete evidence becomes available, or explicitly accept persistent inability to confirm zero updates. Do not silently skip `partial/`; no owner option selected here. |
> | 2 | Installed-axis `extra_json` claim | **Acceptable.** Axis-specific decoding preserves upstream releases; ordinary installed observations previously used null extra data. |
> | 3 | Configurable roots; OS-only template | **Changes required:** C1. The catalog’s kind restrictions are otherwise appropriate. |
> | 4 | Registry rev 6, commands and stamp allowlist | **Acceptable.** Fixed simulation argv, scoped locale and `update-stamp` allowlisting match the documented contract. |
> | 5 | `fstatat`; desk clock | **Acceptable with documented clock assumption.** Nanoseconds are retained; the age comparison intentionally depends on host/desk clock agreement. |
> | 6 | Check ordering; stricter generation rule | **Ordering acceptable; scan needs C2/C3.** Strict `<` and same-device checks are correctly expressed, but cannot compensate for uncovered data. |
> | 7 | Adjusting only test `settings_time` | **Acceptable disclosed limitation.** Real-host success remains a VM-stage obligation. |
> | 8 | `FirstLine`, larger read cap, restaging | **Acceptable.** Bounded boolean output, regular-file checks and exact first-line matching are appropriate. Older-helper compatibility remains explicitly unsupported. |
> | 9 | Runtime program checked with `fstatat` | **Acceptable as documented metadata evidence.** This establishes regular-file presence without symlink traversal, not readability or executability. |
> | 10 | Release name and relative paths | **Acceptable.** Shape, manifest agreement and launcher checks are consistent with the as-built contract. |
> | 11 | Claim-based display and approval exclusion | **Acceptable.** Staleness takes precedence, claims remain metadata-only, and approval readiness is not granted. |
>
> I found no concrete private material in the reviewed diff. `git diff --check` passed. Q1–Q6 were neither selected nor endorsed.
>
> **This review was read-only with no network requests. No files were created, edited or committed.**

---

## Part 2 — Response matrix

| # | Finding | Response | Status |
|---|---|---|---|
| P102-C1 | A record's roots were not bound to the trees APT's commands read | Agreed. `apt_updates` no longer has root parameters. It reads APT's own trees (`APT_ROOTS`: `/etc/apt`, `/var/lib/apt/lists`, `/var/lib/apt/periodic`), the trees `apt-config` and the simulation read. Only the keyring link roots stay the owner's. A record naming `etc_apt`, `lists` or `periodic` is refused (`apt_updates_belongs_to_os_packages_records`). Synthetic trees are injected only below the template, through `apt::probe_at` and `apt::evidence`, which tests call directly. | Resolved |
| P102-C2 | A link in the lists could cover an index that changes behind it | Agreed. Every entry of the lists and of `partial/` must be a regular file or a directory, or the scan is incomplete. `linked_list_index_refused` links an index and changes its target with the link unchanged; the claim is never *No newer*. | Resolved |
| P102-C3 | Directories at the depth limit were left unread without making the scan incomplete | Agreed. A directory at the last level read, the ninth beneath `/etc/apt` or the second in the lists, makes the scan incomplete and is named. `directories_beyond_the_depth_limit_incomplete` hides a file with `#include` beyond the limit and checks the scan is incomplete. It also checks that one level less is read whole and finds the `#include`, and that a directory inside `partial/` is refused. | Resolved |
| P102-C4 | Two test names claimed changes during the scan that they did not make | Agreed. They are renamed `keyring_target_of_wrong_type_incomplete` and `apt_config_entry_of_wrong_type_incomplete`. PLAN now lists each substitution, including the second. A real transition is added: `keyring_target_changing_type_during_the_pass_incomplete` turns the target into a directory while the simulation runs, and the second scan is incomplete. PLAN says that the adapters' changes during a read are not tested at every boundary. | Resolved |
| Not established | Held and removal bounds; window edges | Added. `held_and_removal_lists_bounded_but_counted` keeps 200 of 250 held packages and 200 of 250 removals, counting every one. `refresh_and_settings_windows_inclusive` checks the edges. A refresh exactly 36 hours old is current, and one nanosecond more is stale. A stamp at the decision time is current, and one a nanosecond later is in the future. Settings exactly 2 hours older are old enough. | Resolved |
| Deviation 1 | `partial/` not readable by an unprivileged desk | Agreed: it fails closed, stays open in VM stage A, and goes to the owner as a decision. | Open (owner) |

**Mutation notes.** `ud-core` `templates.rs` (`apt_updates` with link
roots only, `APT_ROOTS`); `ud-adapters` `apt.rs` (`probe` and
`probe_at`, the list entry types, the depth limits); tests in
`ud-adapters/tests/apt.rs`, `ud-adapters/tests/runner.rs` and
`ud-core/tests/catalog.rs`; DESIGN 3.7.3; PLAN Task 21c.

**Verification.** `cargo fmt` is clean. Clippy passes with
`--workspace --all-targets --locked -- -D warnings`. 1162 Rust tests
pass, and 13 are ignored. `git diff --check` passes. The new text was
searched for private hostnames, addresses, paths, account names and
catalog identifiers, and none was found.
