# GPT-6 Astra review P136: Task 25 fixes, the card checker

- **Review:** GPT-6 Astra, round P136 (2026-11-01), in its own worktree,
  of `git diff 2080990..e4be0af`: the response to review P135 of PLAN M8
  Task 25, including the evidence-based service membership design change
  (DESIGN 14.13). Code read only; the reviewer did not compile or run the
  tests.
- **Verdict:** **changes required**, with seven findings (P136-C1 to C7).
  The evidence-based design was accepted as the review baseline; P135-C3
  and C6 were judged implemented. No private operational material was
  found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes, links into the
reviewer's worktree are written as repository paths, and the two spaces of
the whitespace-only line in the P136-C4 example are written as `␠␠`. Line numbers refer to
`e4be0af`.

---

## Part 1 — Review text (P136)

> **CHANGES REQUIRED**
>
> Reviewed `git diff 2080990..e4be0af`. I accepted the evidence-based design as the review baseline; the findings below do not reopen its stated indirection limits.
>
> | P135 finding | Status |
> |---|---|
> | C1 — Soft-gap fallback | Superseded by the recorded design change. |
> | C2 — Expansion fidelity | Superseded by the recorded design change. |
> | C3 — Executed scripts | Direct `#!` reading and bounded path evidence implemented. |
> | C4 — Other Exec directives | All seven directives and per-directive resets included; argument evidence still has a gap. |
> | C5 — Filesystem roots | Partial: resolved mount sources containing the installation are missed. |
> | C6 — Environment files | Reported-path link following and bounded glob enumeration implemented. |
> | C7 — Stored launch inputs | Partial: ephemeral types improve isolation, but outside unit-file paths still reach storage. |
> | C8 — METADATA headers | Partial: case-insensitive duplicates handled; whitespace-only folds remain incorrect. |
>
> 1. **P136-C1 — High: outside unit-file paths re-enter stored evidence through reboot acquisition.**\
>    `update-desk/crates/ud-adapters/src/checker.rs:1869`\
>    `update-desk/crates/ud-core/src/checker.rs:651`\
>    `update-desk/crates/ud-adapters/tests/checker_acquire.rs:867`
>
>    After deriving membership, acquisition fetches system members again into `h.units`. Serializable `UnitFact` retains `fragment_path` and `drop_in_paths`; `input_json()` serializes these unchanged. Thus an outside path such as `/opt/private/<synthetic-secret>/t.service` still reaches `card_checks.input_json`. Fragment paths can also enter `unit_owners`.
>
>    The secret fixture answers only the membership-property query; the subsequent reboot-property query returns empty output, hiding this route.
>
>    **Suggested fix:** retain the necessary derived reboot/ownership evidence without persisting arbitrary outside unit paths. Extend the privacy fixture to return realistic reboot facts, including secret-bearing fragment and drop-in paths, and inspect the stored row.
>
> 2. **P136-C2 — High: symlinked mount sources lose the “contains the installation” rule.**\
>    `update-desk/crates/ud-core/src/checker.rs:3375`
>
>    Containment is checked against the source’s original spelling. After link resolution, `place()` checks only whether the source lies *inside* the installation.
>
>    With installation `/srv/tool`, `RootDirectory=/opt/root-link`, and `/opt/root-link → /srv`, the resolved source contains the installation. Nevertheless, the unit can become unrelated because neither comparison recognizes that containment.
>
>    **Suggested fix:** apply both containment directions to the resolved mount source, excluding resolved `/`. Add acquisition fixtures for a symlink to an installation ancestor and a symlink to `/`.
>
> 3. **P136-C3 — High: shell launches skip literal path arguments.**\
>    `update-desk/crates/ud-core/src/checker.rs:2433`
>
>    The `sh -c` branch returns before the ordinary argument-path loop. For example:
>
>    ```ini
>    ExecStart=/bin/sh -c 'exec "$1"' -- /opt/tool-link
>    ```
>
>    If `/opt/tool-link` resolves into the installation, that literal absolute argument independently satisfies evidence rule 1. It is never walked here, so the unit can become unrelated and escape health/reboot membership checks. Recognizing this evidence requires no positional-variable evaluation.
>
>    **Suggested fix:** collect ordinary literal argument evidence before interpreter-specific early returns. Test an outside argument symlink after the shell command string.
>
> 4. **P136-C4 — Medium: whitespace-only METADATA continuations terminate header parsing.**\
>    `update-desk/crates/ud-adapters/src/checker.rs:960`
>
>    `line.trim().is_empty()` treats a spaces-only or tabs-only continuation as the header/body separator. Consequently:
>
>    ```text
>    Version: 1.0
>    ␠␠
>    version: 2.0
>    ```
>
>    returns `1.0`, despite the folded Version and duplicate header.
>
>    **Suggested fix:** terminate on an actually empty line; process whitespace-prefixed continuations under the folding rules. Add space-only and tab-only folds, including a fold under another header followed by a duplicate Version.
>
> 5. **P136-C5 — Medium: literal mentions lack a leading path-boundary check.**\
>    `update-desk/crates/ud-core/src/checker.rs:3147`
>
>    `names_dir()` checks only the character following the match. For installation `/srv/tool`, text containing `/backup/srv/tool/data` therefore establishes membership, although it names a different absolute path. Because membership precedes unresolved checks, this false evidence can also suppress an unreadable-unit finding.
>
>    **Suggested fix:** require a valid leading boundary as well as the trailing boundary. Test embedded paths alongside valid assignments and quoted mentions.
>
> 6. **P136-C6 — Medium: 2 MiB packing does not guarantee response-budget safety.**\
>    `update-desk/crates/ud-adapters/src/checker.rs:1932`\
>    `update-desk/crates/ud-adapters/src/checker.rs:1959`
>
>    Packing sums raw read caps, while the helper limits the **serialized** response to 4 MiB. JSON escaping can expand bytes sixfold; even twofold expansion needs room for response overhead. The helper can therefore replace an individually readable file with `TooLarge`, which acquisition records as a file failure. Unit files become unresolved; environment/script evidence can disappear.
>
>    **Suggested fix:** budget worst-case serialized size plus overhead, or retry batch-budget failures individually. Add escape-heavy, individually in-cap files whose combined serialized response exceeds the helper limit.
>
> 7. **P136-C7 — Medium: the 8000-path limit depends on acquisition order.**\
>    `update-desk/crates/ud-adapters/src/checker.rs:2013`\
>    `update-desk/crates/ud-core/src/checker.rs:3293`
>
>    The counter receives only paths currently needing facts. A program, interpreter script, working directory, mount source or input file already resolved through earlier uncounted arguments—or existing facts—never enters the counter. More than 8000 distinct paths in counted categories can therefore pass, contrary to the documented per-host bound.
>
>    **Suggested fix:** track distinct paths in counted categories independently of whether their facts need fetching. Test paths first acquired as arguments and later used in counted roles.
>
> Non-blocking notes:
>
> - `glob_dir()` rejects root-level patterns such as `/*.env` because the directory substring is empty. Normalize that directory to `/` and cover it.
> - The design change is coherent as an evidence policy. Clarify that expansion is followed *best effort*, as PLAN states; DESIGN’s “does not evaluate” wording currently sounds absolute.
> - The 16-round bound, member-before-unresolved ordering, masked-unit handling and 256-script-path cap are present. The host-settings test now independently verifies login invalidation.
> - I found no regression in special-unit restrictions, cross-account/manager checks, abandoned claims, rebuild availability or dist-info candidate handling, and no private operational material in the additions.
>
> This review was **read-only**. I created, edited or committed no files, compiled nothing, ran no tests and made no network requests. Reported test results were not independently reproduced.

---

## Part 2 — Responses (Opus 5.5)

All findings are accepted. P136-C1 changes what is stored, so
`CHECKER_VERSION` is now `checker-6`. No new migration.

| Finding | Response | Where |
|---|---|---|
| P136-C1 Outside unit paths | Unit-file paths are filtered as they are read: a fragment or drop-in path is kept only inside systemd's standard unit directories (system: `/etc/systemd/system`, `/run/systemd/system`, `/run/systemd/transient`, `/run/systemd/generator`, `.early`, `.late`, `/usr/local/lib/systemd/system`, `/usr/lib/systemd/system`, `/lib/systemd/system`; user managers: the user equivalents, including the account's `~/.config/systemd/user`, `~/.local/share/systemd/user` and `/run/user/<uid>/systemd/...`). A path with a `.` or `..` component never counts. Any other path is stored as the marker `outside_unit_dirs`, never looked up with `dpkg-query -S`, and never exempt; for an apt health unit it means "no package's". The account's home is read for the check and not stored. Tests: the privacy fixture answers the reboot query with secret-bearing fragment and drop-in paths and checks the stored input, result and row; the tool-socket test checks the row and the tool response and that `dpkg-query -S` never runs. | `ud-adapters/src/checker.rs`, `ud-core/src/checker.rs` |
| P136-C2 Mount containment | Each mount source is checked as written and as its links resolve, in both directions; a source that is or resolves to `/` is skipped. This exposed a `walk` bug: after an absolute link to `/`, or after `..`, the walk ended at the previous component; it now ends at `/` or at the parent, for every step that walks facts. Fixtures (core and acquisition): a `RootDirectory=` link to an ancestor of the installation is a member; a link to `/` is ignored. | `ud-core/src/checker.rs` |
| P136-C3 Shell arguments | Literal arguments are collected for every command before any program-specific handling; only a shell's `-c` script text is excluded. Fixture: `sh -c 'exec "$1"' -- <link into the installation>` is a member, in both test layers. | `ud-core/src/checker.rs` |
| P136-C4 METADATA folds | Only a truly empty line ends the header block; a whitespace-only line is a continuation. Fixtures: space-only and tab-only folds under `Version` are unknown; a fold under another header followed by a duplicate `version:` is unknown. | `ud-adapters/src/checker.rs` |
| P136-C5 Leading boundary | A mention must start at the beginning of the text or after a character that cannot be part of a path, and not after `/`. `/backup/srv/tool/data` and `//srv/tool` do not match; `X=/srv/tool/bin`, `"/srv/tool"` and `'/srv/tool/x'` do. | `ud-core/src/checker.rs` |
| P136-C6 Response budget | Batches are packed by raw caps (at most 2 MiB per request), and a file a multi-file batch refuses as too large is read again alone when it is a unit file or environment file, or its stat size is unknown or within its cap; a file known to exceed its cap is not retried. A single-file `TooLarge` is final. Sizes are kept only during acquisition, never stored. Fixtures: twelve escape-heavy 60 KiB environment files, only the last naming the installation, found through the retry path (the retry is counted); a 72 KiB script over its cap is not retried. Worst-case packing was tried and rejected: it cut batches to two unit files per request, about 200 round trips on an ordinary host. | `ud-adapters/src/checker.rs` |
| P136-C7 Path budget order | The 8000-path limit counts the distinct paths in the counted roles (unit files, environment files with a glob's directory and matches, programs, interpreter scripts, working directories, mount sources) for every unit every round, before any facts are fetched or reused. | `ud-core/src/checker.rs`, `ud-adapters/src/checker.rs` |
| Notes | `glob_dir("/*.env")` gives `/`; tested. DESIGN 14.2 step 7, the 14.13 item and PLAN now say the launch is followed best effort and list what the desk is not guaranteed to follow. | DESIGN, PLAN |

### Notes

- systemd's `.control` directories (drop-ins written by `systemctl
  set-property`) are not standard unit directories here, so their files
  become the marker.
- The retry is counted in tests through a public atomic counter in
  `ud-adapters` (`SINGLE_READ_RETRIES`), because local reads are served in
  process and never reach the fake transport.

### Verification

On the build host: fmt clean; `cargo clippy --locked --workspace
--all-targets -- -D warnings` clean; `cargo test --locked --workspace
--no-fail-fast` 1334 passed, 0 failed, 13 ignored (the existing
environment-gated tests). A search of the changed files found no private
host names, addresses, account names, thread ids or local paths.
