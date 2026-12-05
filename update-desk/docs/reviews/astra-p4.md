# GPT-6 Astra review P4: findings and responses

- **Review:** GPT-6 Astra, round P4 (2026-10-26), verifying the answers to
  P3 ([astra-p3.md](astra-p3.md)).
- **Reviewed:** through `6fdf3a6`. The reviewer reported a clean checkout
  with HEAD unchanged.
- **Verdict:**
  - **Design accepted for Task 20a to start**, with one nonblocking README
    correction (D1).
  - Code changes required: 2 Important (C1, C2) and 2 Minor (C3, C4). No
    Critical findings.
  - P3 dispositions: C1, C2 (bounds), C4, D1, D2, D3 and D4 (cited
    examples) resolved; C3 partially resolved.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text. Links to local absolute paths are
rewritten as repository-relative `file:line` references; nothing else is
changed.

---

## Part 1 — Review text (P4)

> P4 found **2 Important and 2 Minor code issues**, plus one nonblocking documentation issue. **No Critical findings.** The repository is unchanged.
>
> P3 dispositions:
>
> - **C1 — Resolved.** With a trusted interpreter and standard library, `-I -S` prevents the reported dependency-shadowing and site-hook execution. Synthetic modules, `.pth` hooks and venv startup hooks did not execute.
> - **C2 — Resolved for resource bounds.** Reads are bounded, FIFOs do not block, the entry counter spans roots, and the reader stops at 1,001 distributions. Truncation reporting has a separate defect below.
> - **C3 — Partially resolved.** Canonicalization is correct, but discovery and version lookup still use different selection rules.
> - **C4 — Resolved.** The runner, view and confirmation route consistently use the digest. An independent test renewed legacy trust through the web route with a context exceeding 512 bytes, then reloaded the stored catalog successfully.
> - **D1 — Resolved at design level.** Correspondence is distinct from command permission; custom correspondence requires separate, explicitly disclosed owner attestation.
> - **D2 — Resolved at design level.** Every member receives candidate revalidation; collateral coverage, completeness, limits, failure handling, additions and removals are specified.
> - **D3 — Resolved at design level.** Task 20a now covers both command purposes, step associations, parsers, individual trust, attestation, persistence and snapshot inclusion.
> - **D4 — Resolved for the reported examples.** The three cited passages were corrected. A related README overstatement remains below.
>
> The **code findings** are:
>
> **P4-C1 — Important: `-S` changes the package environment being reported.**
>
> Location: `crates/ud-core/src/templates.rs:1063`, `roots()`.
>
> On Python 3.13, disabling site startup also prevents normal venv prefix initialization. `site.getsitepackages()` therefore supplies base-interpreter roots, while the reader unconditionally includes the user site.
>
> A synthetic venv with system packages disabled contained `demo-pkg 2.0`; its synthetic user site contained `1.0`. Normal Python reported **2.0**. Both application APIs reported **1.0**, and the installed probe classified it as `MetadataOnly`. The reader also listed base-system packages absent from that venv.
>
> **Suggested fix:** derive metadata roots without executing startup hooks, while respecting the selected interpreter's venv configuration and user/system-site policy. If that environment cannot be determined safely, return an explicit unsupported-environment failure. Add package-selection assertions to the existing venv hook test.
>
> **P4-C2 — Important: unreadable metadata silently becomes successful fallback evidence.**
>
> Location: `crates/ud-core/src/templates.rs:1063`, exception handling in `roots()`, `dists()` and `hdr()`.
>
> The reader suppresses root traversal and metadata-open errors. In an actual application test, a synthetic user distribution reported version `99.0.0`. After its user-site directory became unreadable, the probe silently returned the system distribution's **1.1.0** as `MetadataOnly`; discovery succeeded without indicating incomplete coverage.
>
> When all supplied roots fail, the reader can return exit 0 with `[]`.
>
> **Suggested fix:** distinguish absent optional directories from permission, I/O and metadata failures. Propagate incomplete coverage as failure or an explicit incomplete result; do not fall back to a lower-precedence distribution when the higher-precedence root cannot be inspected.
>
> **P4-C3 — Minor: filename filtering breaks discovery/probe correspondence.**
>
> Location: `crates/ud-core/src/templates.rs:1063`, `dists(want)`.
>
> Only version mode filters by a name guessed from the filename using `.split('-')[0]`. Discovery instead trusts the metadata's `Name`.
>
> Reproductions:
>
> - Flat `demo-pkg.egg-info` is discovered as `demo-pkg 1.2.3`, but its installed probe returns `Unknown / exit_1`.
> - Two distributions declaring the same canonical name, with differing filename/name correspondence, cause discovery to select **9.0.0** while the probe selects **1.2.3**.
>
> **Suggested fix:** use one bounded enumeration and selection rule for both modes. Either select consistently by parsed canonical metadata name or reject inconsistent metadata consistently.
>
> **P4-C4 — Minor: validation can erase the reader's truncation signal.**
>
> Location: `crates/ud-adapters/src/discovery.rs:193`.
>
> The reader stops after 1,001 distinct entries, but Rust sets `capped` only after collecting 1,000 **valid suggestions**. Invalid entries are skipped first.
>
> A fixture containing 1,001 invalid package names followed by a valid package returned:
>
> ```text
> Discovered { suggestions: [], capped: false, skipped: 1001 }
> ```
>
> The valid package was never examined, yet truncation was not reported.
>
> **Suggested fix:** carry an explicit completeness/capped field from the reader, or recognize the raw-entry sentinel before validation. Keep rejected-entry counts separate.
>
> The **design/documentation finding** is:
>
> **P4-D1 — Minor, nonblocking: the README overstates verification coverage.**
>
> Location: `README.md:44`.
>
> "Everything the step may touch is checked again" exceeds DESIGN 4.2's explicitly limited inventory comparison. A custom updater can change a configuration file without changing any listed component's version. The preceding candidate description also omits the custom-pair attestation limitation.
>
> **Suggested fix:** describe verification of declared members and inventory changes within the listing's scope, and disclose that custom candidate correspondence is owner-attested. This does not block Task 20a; the detailed design contains those limits.
>
> **Code verdict (`c70f264..HEAD`): changes required.**
>
> **Design verdict: accepted for Task 20a to start**, with the nonblocking documentation correction above. These are specification-level conclusions; the proposed safeguards are not yet implemented.
>
> Checks and limits:
>
> - Workspace tests, locked/offline, `-j 4`: **280 passed, 0 failed, 2 ignored under each of umask 0077 and 0022**. Two reported passes are browser-gated early returns.
> - Workspace/all-target clippy with `-D warnings`, formatting and diff whitespace checks passed.
> - **17 independent Rust checks passed**, including retained P2 regressions, adapted P3 reproductions, P4 defect reproductions and web trust renewal.
> - Python fixtures exercised shadowing, startup hooks, FIFO/sparse metadata, flat egg-info, canonical names, multiple-root limits, truncation and venv selection. Exit 3 and no-match exit 1 map to failed discovery or `Unknown` probes.
> - Ordinary system/user metadata matched normal Python: **93 packages, no version differences**. This does not establish parity for venvs, `.pth`-extended environments, other Python versions or macOS.
> - No external requests, SSH connections, inference, registry traffic or prohibited-directory reads.
> - Removed **2.22 GiB** of build output. Logs and reproductions remain under the P4 scratch directory.
>
> Final tracked-file checksums match the initial snapshot. `git status --porcelain=v1 --untracked-files=all` is empty; branch **`main`**; HEAD **`6fdf3a6f3cbb228446be3854d34571c8d836e0cf`**.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P4-C1 | `-S` reported the wrong environment | The reader follows Python's own start-up rules without running them. A `pyvenv.cfg` beside the interpreter, or one level up, marks a venv. Its `lib/pythonX.Y/site-packages` is used. The user site (when the real and effective IDs match) and the system site directories are added only when `include-system-site-packages = true`, in Python's order: user, venv, system. An unreadable `pyvenv.cfg` exits 4. Without a venv, the roots are the user site, then `site.getsitepackages()`. | `venv_site_hooks_do_not_run` now also asserts selection: venv `demo-pkg 2.0` wins over user-site `1.0`, and discovery lists only the venv's package. Mutation: removing venv detection fails it. | Resolved |
| P4-C2 | Unreadable data fell back silently | Missing directories are skipped; any other error is reported. In `version` mode, a root that cannot be listed, or an unreadable entry whose file name names the package, before a match exits 4. There is no fallback to a lower-precedence copy. In `list` mode, unreadable entries are counted (`unreadable`), names they may shadow are left out, and discovery returns the count. The web message says the list is incomplete. | `unreadable_user_site_fails_instead_of_falling_back` (the user site `99.0.0` becomes unreadable: the probe fails rather than reporting the venv's `1.1.0`, and discovery reports unreadable entries); `unreadable_entry_for_the_package_fails_the_probe`; the FIFO test counts 2 unreadable entries while other packages still probe. Mutation: falling back past unreadable data fails both. | Resolved |
| P4-C3 | Different selection rules | One enumeration and one rule for both modes: the first entry, in root and sorted order, whose canonical metadata `Name` matches. The file name is used only to attribute unreadable entries. | `flat_egg_info_and_misnamed_entries_select_consistently` (a flat `flat-pkg.egg-info`, and `aaa-1.2.3.dist-info` declaring `demo-pkg` beside `demo_pkg-9.0.0`: the probe and discovery agree). Mutation: restoring the file-name filter fails it. | Resolved |
| P4-C4 | Truncation lost behind invalid entries | `list` prints `{"entries", "truncated", "unreadable"}`, and discovery sets `capped` from the reader's own flag before validation. Rejected and unreadable counts stay separate. | `truncation_reported_when_listed_entries_are_invalid` (1001 invalid names, then a valid one: `capped` is true); `metadata_listing_is_capped` checks the reader's own `truncated`. Mutation: ignoring the flag fails it. | Resolved |
| P4-D1 | README overstated verification | The README now says that declared packages are checked against their approved versions and the manager's list is compared before and after; that changes outside that list, such as a configuration file, are not detected; and that for a custom updater the "what would install" query is a command the owner confirms as matching, which the app cannot verify. | Doc review. | Resolved |

**State after the responses:** 284 workspace tests pass (2 ignored helpers)
under umask 0022. Clippy and fmt are clean. On the disposable Debian test
VM, the revised reader matched pip again: 37 packages, `requests 2.32.3`,
not truncated, nothing unreadable.

**Not verified:** macOS Python environments (framework builds, Homebrew)
and Python versions other than Debian 13's 3.13 were not available.
