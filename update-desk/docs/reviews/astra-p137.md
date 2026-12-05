# GPT-6 Astra review P137: Task 25 fixes, the card checker

- **Review:** GPT-6 Astra, round P137 (2026-11-01), in its own worktree,
  of `git diff e4be0af..56d2c94`: the fixes for review P136 of PLAN M8
  Task 25, against the evidence-based membership baseline (DESIGN 14.13).
  Code read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with two findings (P137-C1, C2).
  P136-C1 and C4 to C7 were judged resolved. No private operational
  material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes, and links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`56d2c94`.

---

## Part 1 — Review text (P137)

> **CHANGES REQUIRED**
>
> Reviewed `git diff e4be0af..56d2c94` against the accepted evidence-based membership baseline. These findings do not reopen the documented indirection limits or owner decisions.
>
> | P136 finding | Status |
> |---|---|
> | C1 — Outside unit-file paths | Resolved on inspection: filtering, marker handling, ownership-query exclusion and apt health refusal are present. |
> | C2 — Mount containment | Final-target containment fixed; intermediate-link evidence regressed. |
> | C3 — Literal arguments | Improved; mistaken shell `-c` detection still suppresses literal evidence. |
> | C4 — METADATA folds | Resolved: only empty lines terminate headers; whitespace-only continuations follow folding rules. |
> | C5 — Mention boundaries | Resolved for the specified leading/trailing boundary cases. |
> | C6 — Response-budget retries | Resolved: conditional multi-file retries, final single-file failures and ephemeral sizes are implemented. |
> | C7 — Path-budget ordering | Resolved on inspection: counted roles enter a shared distinct-path set before facts are reused. |
>
> 1. **P137-C1 — High: script arguments can still be mistaken for shell command text.**\
>    `update-desk/crates/ud-core/src/checker.rs:2525`
>
>    `shell_c` searches every argument, including arguments after the shell’s script operand or `--`. Consider:
>
>    ```ini
>    ExecStart=/bin/sh /opt/runner.sh -c --data=/opt/tool-link
>    ```
>
>    With `/opt/tool-link` resolving into the installation, `--data=/opt/tool-link` independently supplies literal argument evidence. Here `-c` belongs to `runner.sh`, but the checker treats it as a shell option and excludes the following argument at line 2532. Reinterpreting that argument through `shell_script()` does not recover the path: it treats `--data=/opt/tool-link` as a command pathname.
>
>    With otherwise unrelated inputs, the unit can become unrelated and escape health/reboot membership checks. This requires no evaluation of the script’s behavior; `arg_path()` already supports this literal argument form.
>
>    **Suggested fix:** identify shell options only within the shell’s option portion, respecting the script operand and `--`. Exclude only a confirmed command-string operand from ordinary argument collection. Add core and acquisition fixtures for this example and for an absolute argument containing spaces.
>
> 2. **P137-C2 — Medium: mount resolution drops evidence from intermediate symlinks inside the installation.**\
>    `update-desk/crates/ud-core/src/checker.rs:3508`
>
>    The replacement retains only `Walk::Done.end`, discarding `visited`. For installation `/srv/tool`, consider:
>
>    ```text
>    RootDirectory=/opt/root-link
>    /opt/root-link → /srv/tool/root-link → /var/lib/other-root
>    ```
>
>    Previously, `place()` recognized the traversed link inside `/srv/tool`. Now both the original spelling and final target are outside, so the mount supplies no evidence. This regresses an already inspected source-link relationship; it is not an indirection from the honest-limit list.
>
>    **Suggested fix:** preserve the previous evidence from visited paths inside the installation, alongside the new final-target containment checks in both directions. Do not apply reverse containment indiscriminately to traversed ancestors. Add this chained-link regression fixture.
>
> Non-blocking notes:
>
> - Treating `.control` drop-ins as `outside_unit_dirs` is acceptable: their presence remains recorded and still prevents the passive special-unit exemption.
> - `SINGLE_READ_RETRIES` at `update-desk/crates/ud-adapters/src/checker.rs:2005` unnecessarily exposes mutable process-wide instrumentation. Prefer per-acquisition instrumentation or a test observer; global before/after assertions can become unreliable with concurrent retrying checks.
> - Add direct walker assertions for terminal `..`, links to `/`, and preserved `visited` facts, plus an acquisition-level 8000/8001 cutoff test with paths first encountered as arguments. Current helper tests do not fully exercise those boundaries.
> - I found no further regression in the earlier account, special-unit, metadata-candidate or stored-result protections, and no private operational material in the additions.
>
> This review was **read-only**. I created, edited or committed no files, compiled nothing, ran no tests and made no network requests. Reported test results were not independently reproduced.

---

## Part 2 — Responses (Opus 5.5)

Both findings are accepted. The stored format is unchanged, so
`CHECKER_VERSION` stays `checker-6`.

| Finding | Response | Where |
|---|---|---|
| P137-C1 Shell options | A shell's options are read only up to its first operand: they stop at `--` or a lone `-`; long `--…` options are skipped; combined groups such as `-ec` are read letter by letter; `-o`/`+o` take the next argument as an option name. The first operand is the command string when `-c` was seen, otherwise the script (so `sh -o pipefail x.sh` no longer takes `pipefail` as the script). Only a confirmed command string is excluded from ordinary argument collection. Fixtures (core and acquisition): `/bin/sh <script> -c --data=<link into the installation>` is a member; an absolute argument with a space, quoted in the unit file, resolving into the installation is a member; core also checks `-o pipefail -ec '…'`. | `ud-core/src/checker.rs` |
| P137-C2 Intermediate links | Any path the walk visits inside the installation counts again, as before P136; added to it, the final target in or containing the installation, `/` excluded. An ancestor passed through does not count as containing the installation. Fixtures (core and acquisition): `/opt/root-link → /srv/demo/tool/root-link → /var/lib/other-root` is a member; a chain that only passes an ancestor of the installation gives no evidence. | `ud-core/src/checker.rs` |
| Notes | The process-wide retry counter is gone: `CheckerDeps` takes an optional per-acquisition `AcquireStats` (production callers pass none). `walk_ends_where_the_kernel_would` asserts a terminal `..`, a relative `..` link, a link to `/` with and without a continuing path, and the exact `visited` list. `path_limit_counts_roles_not_fetches` checks the 8000/8001 cutoff at acquisition level with paths first fetched as arguments and later used as `ExecStartPre=` programs. | `ud-adapters`, tests |

### Verification

On the build host: fmt clean; `cargo clippy --locked --workspace
--all-targets -- -D warnings` clean; `cargo test --locked --workspace
--no-fail-fast` 1338 passed, 0 failed, 13 ignored (the existing
environment-gated tests). A search of the changed files found no private
host names, addresses, account names, thread ids or local paths.
