# GPT-6 Astra review P134: Task 25 fixes, the card checker

- **Review:** GPT-6 Astra, round P134 (2026-11-01), in its own worktree,
  of `git diff 92be0db..52dbc56`: the fixes for review P133 to PLAN M8
  Task 25 (DESIGN 14.2 with 14.13). Code read only; the reviewer did not
  compile or run the tests.
- **Verdict:** **changes required**, with five findings (P134-C1 to C5).
  P133-C3 and C4 were judged resolved. No private operational material
  was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes, and links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`52dbc56`.

---

## Part 1 — Review text (P134)

> **CHANGES REQUIRED**
>
> Reviewed `git diff 92be0db..52dbc56`.
>
> | P133 finding | Status |
> |---|---|
> | C1 — Venv reader | Execution boundary fixed; metadata ambiguity handling still needs correction. |
> | C2 — Service membership | Not resolved: real members can still become “unrelated.” |
> | C3 — Manager coverage | Resolved on inspection: required-manager failures remain monitor only; system reboot traversal and health-manager selection are separated. |
> | C4 — Abandoned claims | Resolved on inspection: abandonment is durable, consumes attempts, retains the draft and prevents late completion. |
> | C5 — Context binding | Partial: enrolment revisions are checked, but actual host-setting changes can leave that revision unchanged. |
>
> 1. **P134-C1 — High: incomplete launch parsing can produce a definite “unrelated” result.**\
>    `update-desk/crates/ud-adapters/src/checker.rs:1434`\
>    `update-desk/crates/ud-core/src/checker.rs:2178`, `:2192`, `:2239`
>
>    Several supported-looking forms lose relevant information without setting `unresolved`:
>  \
>    - `parse_exec` splits on braces and `" ; "` without respecting argument boundaries. A shell script containing `true ; exec /srv/tool/bin/server` can lose everything after `true`, including expansions or `cd` that should make it unresolved.
>    - `env_command` does not recursively interpret its command. With `/usr/bin/env /bin/sh -c 'exec /srv/tool/bin/server'`, the script is treated as a pathname argument rather than a shell command.
>    - A bare interpreter argument such as `runner.py` is ignored. With an external `WorkingDirectory` and `runner.py` symlinked into the installation, membership is missed.
>    - Relative and empty `PATH` components are silently discarded rather than resolved against the working directory or marked unknown.
>
>    These cases can permit version-only health and omit a system service from reboot traversal.
>
>    **Suggested fix:** preserve command boundaries through a structured acquisition format, or reject ambiguous serialization. Resolve supported nested launch forms and relative paths; mark every unsupported form unresolved. Add acquisition fixtures for these cases, including shell separators and nested `env`/shell launches.
>
> 2. **P134-C2 — High: unreadable path facts are treated as evidence of non-membership.**\
>    `update-desk/crates/ud-core/src/checker.rs:2379`
>
>    `unit_membership` ignores every `Walk::Broken`. That includes `PathKind::Unreadable` and a symlink whose target could not be read—not just demonstrably unusable paths.
>
>    For example, a system service can execute a root-accessible symlink under a private directory that points into the installation. The transport account cannot inspect that link; acquisition records an unreadable fact, but membership returns `Unrelated`.
>
>    **Suggested fix:** distinguish proven path failure from inspection failure. Unreadable components, unavailable link targets and resolution limits must remain unresolved. Add an acquisition test where the service’s execution account can traverse a path that the checker cannot inspect.
>
> 3. **P134-C3 — High: package ownership does not justify dismissing an unresolved unit.**\
>    `update-desk/crates/ud-core/src/checker.rs:2335`, `:2533`\
>    `update-desk/crates/ud-adapters/src/checker.rs:1453`
>
>    The “mentions” test examines only parsed `ExecStart`, inline `Environment` and `WorkingDirectory`. Acquisition does not request `EnvironmentFiles` or `DropInPaths`, nor read their contents.
>
>    A package-owned unit can run `sh -c 'exec "$RUNNER"'`, with a drop-in selecting an environment file containing `RUNNER=/srv/tool/bin/server`. The launch is unresolved, but none of the collected text mentions the installation, so the package-ownership exception dismisses a real member. `dpkg-query -S` also establishes ownership, not that the fragment remains unmodified.
>
>    **Suggested fix:** retain unresolved membership unless unrelatedness is positively established. Remove this exception, or replace it with a narrowly justified rule backed by complete effective launch inputs. Add acquisition fixtures covering environment files, drop-ins and modified package-owned fragments.
>
> 4. **P134-C4 — Medium: ordinary host edits can retain the previous affirmative answer.**\
>    `update-desk/crates/ud-web/src/view.rs:728`\
>    `update-desk/crates/ud-adapters/src/checker.rs:2002`
>
>    Answer eligibility uses the latest stored `host_enrolments` revision, but the current host-edit route does not invalidate or advance it. `upsert_host` calls `forget_host` after changing transport settings (`ud-web/src/routes/monitoring.rs:420`); `clear_host_state` removes only the recorded host key and identity (`ud-store/src/auth.rs:397`).
>
>    Consequently, changing a host’s destination or login while keeping its record unchanged can still display the old “Can be updated reliably: yes.” Preparation also associates the old enrolment with the newly supplied `HostSpec`. The new web test directly advances enrolment, so it misses the actual settings route.
>
>    **Suggested fix:** invalidate eligibility when current transport/trust settings differ from the checked context, and refuse acquisition against stale enrolment. Test a destination/login edit through the host API without manually updating enrolment.
>
> 5. **P134-C5 — Medium: matching symlinked metadata entries disappear from the uniqueness check.**\
>    `update-desk/crates/ud-adapters/src/checker.rs:854`, `:872`
>
>    Discovery filters entries to `Kind::Dir` before checking uniqueness. A regular `demo_tool-1.0.dist-info` plus a matching symlinked `demo_tool-2.0.dist-info` therefore yields a definite version from the first directory. The second candidate is silently ignored. Symlinked `python3*` directories are similarly omitted.
>
>    The read contract correctly prevents following those links, but inability to inspect a matching candidate does not establish that exactly one installation matches.
>
>    **Suggested fix:** identify candidate names before filtering their types. A matching symlink or otherwise uninspectable candidate should make the read unknown. Add fixtures with one ordinary candidate plus one matching symlink.
>
> Non-blocking notes:
>
> - No venv executable is selected now. Enrolled-root refusal precedes acquisition, and pip items refuse `pip_version`. The underlying descriptor-based read contract protects against symlink substitution during opening.
> - Migration 0031 preserves null-safe comparisons for nullable immutable fields and permits abandonment only while running. The new late-finish and stored-draft tests address P133-C4. The direct immutability tests should also exercise **running** rows; finished-row rejection alone does not test the new field guards.
> - Enrolment revision content covers destination, host key, account/login-key configuration, exploration roots and capabilities; clock offset and observation time intentionally remain outside it. Legacy NULL revisions do not match a current non-NULL revision.
> - Manager coverage and the 8,000 launch-path cutoff fail closed. DESIGN’s honest-limit sentence describes the required scope, but should clarify that other enrolled accounts currently remain uninspectable pending Task 27.
> - Acquisition tests are improved, but the multi-manager tests still supply preconstructed facts. The launch fixtures do not establish fidelity to actual systemd argument serialization.
> - The METADATA regex scans the description as well as headers; restrict it to the header block and reject missing or duplicate `Version` headers.
> - I found no regression in P132-C2/C4/C7 and no private operational material in the additions.
>
> This review was **read-only**. I created, edited or committed no files, ran no compilation or tests, and made no network requests. Reported test results were not independently reproduced.

---

## Part 2 — Responses (Opus 5.5)

All findings are accepted. `CHECKER_VERSION` is now `checker-4`. Migration
0032 adds a host-settings hash to enrolment revisions and checker runs. The
read contract gains a bounded whole-text read, `Extract::Text` (protocol
version unchanged, so an older helper refuses it rather than misanswering).

| Finding | Response | Where |
|---|---|---|
| P134-C1 Launch parsing | Launches are taken from the unit's own files: the fragment and every drop-in, in order, read through the read contract and parsed with systemd's unit-file rules (the `@ - : + !` prefixes, quotes, C escapes, line continuations, an empty `ExecStart=` resetting the list; `$$`, `${NAME}` anywhere, `$NAME` as a whole word, from `Environment=` and the environment files). `systemctl show`'s `path=` only cross-checks each program. A `%` specifier, a lone `;`, an unknown escape, a program mismatch, an unreadable or missing unit file, an undefined variable, a relative or empty `PATH` component and `env -S` make the unit unresolved. Nested launches (`env` → `sh -c` → `env` …) are followed four deep; shell scripts are tokenised with real quoting; an interpreter's first plain argument is its script, resolved against `WorkingDirectory` even when bare. Acquisition fixtures with real unit files: a quoted shell separator, `env /bin/sh -c`, a bare script symlinked into the installation with an outside `WorkingDirectory`, a relative `PATH` component, a drop-in that resets `ExecStart`. | `ud-adapters/src/checker.rs`, `ud-core/src/checker.rs`, `ud-read` |
| P134-C2 Unreadable facts | Only a path proven absent along a fully read chain counts as outside. An unreadable component, an unread link target, a loop, a depth limit or a missing fact makes the unit unresolved. Acquisition fixture: a private link the checker cannot inspect. | `ud-core/src/checker.rs` |
| P134-C3 Package exception | The package-ownership exception is removed, with no replacement exemption. A non-member unit is unrelated only when (1) every path its launch reaches (programs, interpreter scripts, `env` and `sh -c` targets, `WorkingDirectory`, path words of scripts it names directly, which must have been read, 64 KiB cap) is proven outside; (2) nothing in its fragment, drop-ins, environment files or named scripts mentions the installation; and (3) when the launch has a gap the reader cannot evaluate, every absolute path word in those inputs is proven outside. Non-launch directives (`ReadWritePaths=`, `PIDFile=`) are judged only in case (3), so an unrelated unit's private path does not make every card monitor only. DESIGN 14.2 step 7 states the honest limit: membership follows the unit's launch inputs and directly named scripts, not what compiled programs do at run time. Fixtures: an environment file supplying `RUNNER` through a drop-in, a modified fragment, a wrapper script outside the installation that execs into it, and private `ReadWritePaths=` with a resolved and an unresolved launch. | `ud-core/src/checker.rs`, `ud-adapters/src/checker.rs`, DESIGN 14.2 |
| P134-C4 Host edits | Each enrolment revision and each run store a SHA-256 of the host's transport and trust settings as the catalog states them (transport, login account, address, port, identity file; the host key already changes the enrolment revision). `card_answer` needs both the current enrolment revision and the current settings hash, otherwise "Not checked for the current host settings."; acquisition refuses with "Enrol this host again; its settings changed since enrolment.", including enrolments recorded without a settings hash. Test through the real `/api/hosts` route, changing the destination and then the login. | migration 0032, `ud-core/src/enrolment.rs`, `ud-store`, `ud-web` |
| P134-C5 Symlinked dist-info | Candidates are matched by name before their type is read. A matching entry, or a `python3*` entry, that is a symlink or not a directory gives `dist_info_uninspectable`. Fixtures: a regular `demo_tool-1.0.dist-info` with a symlinked `demo_tool-2.0.dist-info`; a symlinked `python3.13`. | `ud-adapters/src/checker.rs` |
| Notes | `METADATA` is parsed from its header block only and needs exactly one `Version:` header. Immutability tests now update running rows (card, card hash, enrolment revision, settings hash). DESIGN 14.2 step 7 says plainly that other enrolled accounts' user managers stay uninspectable, so their cards are monitor only, until Task 27; that case now runs through acquisition. An inspected user manager with member units is still tested from prepared facts. | tests, DESIGN 14.2 |

### Notes

- Unit-file text, the environment values a launch expands, and scripts'
  path words are held in memory, redacted, for the check only; a run's
  stored result names units, never their contents. Environment files can
  hold secrets the redactor does not know, so only the variable names and
  the expanded values are kept even in memory.
  **Corrected after review P135-C7:** this was wrong at `2080990`. The
  launch inputs were serializable and reached `card_checks.input_json`,
  and expanded values could reach reasons returned to Pi. Fixed in the
  P135 response.
- A path that appears only as an argument of a resolved launch is not
  walked; an argument naming the installation is still caught by the
  mention test. A path inside the installation named in a script makes the
  unit unresolved rather than a member, since naming does not prove running.
  **Corrected after review P135:** ordinary path arguments were in fact
  still walked at `2080990`.
- The shell reader does not evaluate here-documents, arithmetic or
  `${X:-y}` modifiers; they are always gaps, never silently resolved.
- The P133 `env -i` test now expects unresolved: `-i` clears `PATH`.

### Verification

On the build host: fmt clean; `cargo clippy --locked --workspace
--all-targets -- -D warnings` clean; `cargo test --locked --workspace
--no-fail-fast` 1325 passed, 0 failed, 13 ignored (the existing
environment-gated tests). A search of the changed files found no private
host names, addresses, account names, thread ids or local paths.
