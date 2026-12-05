# GPT-6 Astra review P135: Task 25 fixes, the card checker

- **Review:** GPT-6 Astra, round P135 (2026-11-01), in its own worktree,
  of `git diff 52dbc56..2080990`: the fixes for review P134 to PLAN M8
  Task 25 (DESIGN 14.2 with 14.13). Code read only; the reviewer did not
  compile or run the tests.
- **Verdict:** **changes required**, with eight findings (P135-C1 to C8).
  P134-C4 was judged resolved. No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes, and links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`2080990`.

---

## Part 1 — Review text (P135)

> **CHANGES REQUIRED**
>
> Reviewed `git diff 52dbc56..2080990`. Line references below are repository paths at `2080990`.
>
> | P134 finding | Status |
> |---|---|
> | C1 — Launch parsing | Partial: several real launches can still become “unrelated.” |
> | C2 — Uninspectable paths | Ordinary path walking fixed; optional environment-file handling still confuses unknown with absent. |
> | C3 — Unrelatedness rule | Not resolved: literal path words do not establish unrelatedness across unevaluated syntax. |
> | C4 — Host-settings binding | Resolved on inspection, including legacy NULL refusal and the actual host-edit route. |
> | C5 — Metadata ambiguity | Candidate-type handling fixed; header uniqueness still has a parsing gap. |
>
> 1. **P135-C1 — High: the “soft gap” fallback can dismiss actual members.**\
>    `update-desk/crates/ud-core/src/checker.rs:2536`, `:3130`
>
>    For installation `/srv/tool`, consider:
>    ```ini
>    ExecStart=/bin/sh -c 'exec /srv/*/bin/server'
>    ```
>    The shell can execute `/srv/tool/bin/server`. The checker marks the glob soft, walks the literal pathname containing `*`, finds it absent, and concludes unrelatedness because no input contains `/srv/tool` literally. Reading all input path words does not resolve globbing, directory changes, substitutions or `eval`.
>
>    **Suggested fix:** keep these launches unresolved unless the particular operation is evaluated completely under bounded rules. A missing literal expression must never prove its possible expansions outside. Add this acquisition fixture and equivalent relative-path/directory-change cases.
>
> 2. **P135-C2 — High: supported-looking expansion rules produce different commands from systemd and the shell.**\
>    `update-desk/crates/ud-core/src/checker.rs:2686`, `:2763`, `:2433`\
>    `update-desk/crates/ud-adapters/src/checker.rs:1931`
>
>    Three concrete mismatches remain:
>
>    - Systemd’s standalone `$NAME` expansion respects and removes quotes during word splitting; `split_whitespace()` does neither.
>    - Shell unquoted expansion is appended to one token without field splitting. With `RUNNER=/opt/bridge --serve` and `ExecStart=/bin/sh -c 'exec $$RUNNER'`, the checker walks `/opt/bridge --serve`; the shell executes `/opt/bridge`. If that executable links into the installation, the checker can miss it.
>    - Environment-file parsing preserves backslashes that systemd removes. `RUNNER=/opt/bridge\ server` can therefore resolve differently, again missing a link into the installation.
>
>    The `:` prefix is also discarded without disabling systemd expansion. The `path=` cross-check cannot catch these argument-level differences.
>
>    **Suggested fix:** implement the supported grammars faithfully, retaining expansion/quoting context, or mark unsupported forms unresolved. Add acquisition fixtures with quoted systemd expansion, shell field splitting, escaped environment values and `:`.
>
> 3. **P135-C3 — High: directly executed scripts are omitted, and read scripts are only searched lexically.**\
>    `update-desk/crates/ud-core/src/checker.rs:2338`\
>    `update-desk/crates/ud-adapters/src/checker.rs:2024`
>
>    `ExecStart=/usr/local/bin/start-tool` never adds that executable to `l.scripts`. A normal shebang wrapper containing `exec /srv/tool/bin/server` can therefore be classified unrelated without reading its contents.
>
>    Even an explicitly named shell script is reduced to substring matching and `path_words()`. A script containing `exec /srv/"tool"/bin/server` executes inside `/srv/tool`, but neither the mention test nor the extracted path fragments establish that.
>
>    **Suggested fix:** identify directly executed scripts through bounded reads. Evaluate supported script syntax, or retain unresolved membership where lexical scanning cannot establish the launch. DESIGN’s claim that directly named scripts are read “as … the shell would read them” currently overstates the implementation.
>
> 4. **P135-C4 — High: other executable unit directives are treated as irrelevant text.**\
>    `update-desk/crates/ud-adapters/src/checker.rs:1509`\
>    `update-desk/crates/ud-core/src/checker.rs:2663`
>
>    Only `ExecStart` is acquired and interpreted. For example, a service with `ExecStart=/usr/bin/true` and `ExecStartPre=/opt/tool-pre`, where `/opt/tool-pre` links into the installation, can become unrelated. The resolved-launch branch never walks the pre-start executable, and the literal mention test misses its target.
>
>    `ExecCondition`, `ExecStartPre/Post`, `ExecReload` and `ExecStop/Post` execute code; they are not equivalent to `ReadWritePaths` or `PIDFile`. Their failures can also affect service failure/reboot behavior.
>
>    **Suggested fix:** include effective executable directives in membership analysis, with their reset and expansion semantics, or classify their unsupported presence as unresolved. Add a symlinked pre-start/reload acquisition fixture.
>
> 5. **P135-C5 — High: service filesystem roots are ignored when resolving launch paths.**\
>    `update-desk/crates/ud-core/src/checker.rs:2830`\
>    `update-desk/crates/ud-adapters/src/checker.rs:1509`
>
>    With installation `/srv/tool`:
>    ```ini
>    RootDirectory=/srv
>    ExecStart=/tool/bin/server
>    ```
>    systemd executes `/srv/tool/bin/server`. The checker instead examines host path `/tool/bin/server`; its absence can produce `Unrelated`. Neither literal input mentions `/srv/tool`.
>
>    **Suggested fix:** account for the service’s filesystem namespace, including supported root/bind-mount settings, or fail unresolved when such settings prevent host-path interpretation. Narrowing genuinely non-launch directives is reasonable; treating execution-context directives the same way is not.
>
> 6. **P135-C6 — High: optional environment-file expressions can be incorrectly declared absent.**\
>    `update-desk/crates/ud-adapters/src/checker.rs:1470`, `:1903`\
>    `update-desk/crates/ud-core/src/checker.rs:2818`
>
>    Systemd permits wildcard environment-file paths. For `EnvironmentFile=-/etc/tool/*.env`, acquisition tries the literal filename, records `missing`, and silently ignores it. An existing matching file can override an inline `RUNNER=/usr/bin/true` with a launch into the installation; the checker retains the unrelated default.
>
>    The `/lib`–`/usr/lib` fallback also assumes equivalence without proving it. On a split layout, an unreadable symlink at one spelling followed by an absent alternative can become `missing`.
>
>    **Suggested fix:** expand supported environment-file patterns with complete, bounded enumeration, otherwise remain unresolved. Only treat an optional file as absent when its actual location is proven absent. Establish alias equivalence before substituting paths.
>
> 7. **P135-C7 — High: launch contents are persisted, and diagnostics can expose expanded values to Pi.**\
>    `update-desk/crates/ud-core/src/checker.rs:452`\
>    `update-desk/crates/ud-adapters/src/checker.rs:1985`, `:2011`, `:2275`\
>    `update-desk/crates/ud-assistant/src/tools.rs:1741`
>
>    `LaunchFile` is serializable, and `input_json()` serializes the entire `CheckInput`. Consequently, fragment/drop-in text and retained environment values are written into `card_checks.input_json`. They do not remain in memory as the response notes claim. Existing `ServiceUnit.environment` values also arrive from `systemctl show` without this redaction step.
>
>    Best-effort redaction cannot protect arbitrary secrets unknown to the desk. Expanded values can additionally enter diagnostic path strings, which `membership()` places in reasons returned to Pi.
>
>    **Suggested fix:** separate ephemeral launch inputs from durable, replayable derived evidence. Persist only the approved evidence representation; make outward diagnostics use unit names and fixed reason codes rather than expanded contents. Test with synthetic unknown secrets in inline environment, environment files and unit text, inspecting both stored JSON and tool responses.
>
> 8. **P135-C8 — Medium: METADATA uniqueness is case-sensitive.**\
>    `update-desk/crates/ud-adapters/src/checker.rs:951`
>
>    Metadata header names are case-insensitive, but only exact `Version:` is counted. A header block containing both `Version: 1.0` and `version: 2.0` therefore yields a definite version despite having duplicate Version headers.
>
>    **Suggested fix:** parse header names case-insensitively and handle or conservatively reject folded values. Count all Version headers before accepting exactly one. Add mixed-case duplicate and continuation fixtures.
>
> Non-blocking notes:
>
> - Migration 0032 preserves null-safe immutability guards. The settings hash covers host ID, transport, SSH destination, port, login and identity path; host-key/capability changes remain covered by enrolment revision. Legacy missing hashes fail closed.
> - The host-route test is useful, but its login edit follows an already-invalidating destination edit. Independently re-enrol/recheck before testing login invalidation.
> - `Extract::Text` retains descriptor-based symlink/hard-link protections, whole-file bounds and overflow refusal. Older helpers should refuse the unknown extraction variant. I did not execute compatibility tests.
> - Contrary to the response notes, ordinary path arguments **are still walked** at `ud-core/src/checker.rs:2351`. Correct that documentation; a literal mention test alone would not cover argument symlinks.
> - Multiple `ExecStart` entries are accumulated without checking `Type`. Add faithful `Type=oneshot` and invalid non-oneshot fixtures. Unsupported C escapes/specifiers currently fail conservatively; continuation comments and prefix semantics need stronger coverage.
> - The new acquisition tests improve filesystem coverage, but their generated `systemctl` output does not independently establish systemd grammar fidelity.
> - I found no regression in the earlier special-unit, cross-account, abandoned-claim or rebuild-availability fixes, and no private operational material in the additions.
>
> This review was **read-only**. I created, edited or committed no files, ran no compilation or tests, and made no network requests. Reported test results were not independently reproduced.

---

## Part 2 — Responses (Opus 5.5)

P135-C7 and C8 are fixed as asked. P135-C1 to C6 are answered by a design
change rather than a wider parser: four rounds (P132 to P135) tried to
prove every unit on a host unrelated to the card's installation by
emulating systemd, shell and environment-file semantics and mount
namespaces, and each round found another construct. That target cannot be
reached, and a single unit the desk could not evaluate made every card on
the host *monitor only*. Service membership is now **evidence-based**:
DESIGN 14.13 records it as a designer change awaiting the owner's
confirmation, and DESIGN 14.2 step 7 (*The item's services*) states the
rule and its honest limit. `CHECKER_VERSION` is now `checker-5`. No new
migration.

| Finding | Response | Where |
|---|---|---|
| P135-C1 Soft-gap fallback | The soft-gap and full input path-word machinery and every "proven outside" judgement are removed. A unit is a member on positive evidence only; a glob, `eval`, `cd` or unevaluated expansion gives no evidence and decides nothing. `/srv/*/bin/server` without a literal mention is outside the desk's view, stated in the honest limit and kept as a named honest-limit test. | `ud-core/src/checker.rs`, DESIGN 14.2 step 7, 14.13 |
| P135-C2 Expansion fidelity | The parser now only extracts literal evidence; its gaps no longer make a unit unrelated by proof, because nothing is proven unrelated. Variable indirection and quoting the parser does not follow are in the honest limit. A quoted `/srv/"tool"` spelling is a named honest-limit test. | as above |
| P135-C3 Executed scripts | An Exec program or interpreter script argument whose first bytes are `#!` is read (64 KiB): a literal mention of the installation, or one of its first 256 path words resolving into it, makes the unit a member (`mention`, `script_path`). The DESIGN claim that scripts are read as the shell would read them is removed. Fixture: a wrapper script outside the installation that execs into it is a member. | `ud-core/src/checker.rs`, `ud-adapters/src/checker.rs` |
| P135-C4 Other Exec directives | `ExecCondition`, `ExecStartPre`, `ExecStart`, `ExecStartPost`, `ExecReload`, `ExecStop` and `ExecStopPost` are all read with their empty-assignment resets; any of their programs or path arguments resolving into the installation is evidence. Fixtures: `ExecStartPre=` and `ExecReload=` symlinked into the installation. | as above |
| P135-C5 Filesystem roots | A `RootDirectory=`, `RootImage=`, `BindPaths=`, `BindReadOnlyPaths=`, `MountImages=` or `ExtensionImages=` source that lies in the installation or contains it is evidence (`mount_source`); a source of `/` is ignored. Fixture: `RootDirectory=/srv` with installation `/srv/tool` is a member. Paths inside other namespaces are in the honest limit. | as above |
| P135-C6 Environment files | `EnvironmentFile` patterns with a glob in the last component are enumerated (bounded) and each match read; other patterns give no evidence. The `/lib`↔`/usr/lib` substitution is removed: each reported path is followed through its links by path facts and read where it really is (the read contract refuses symlinks in a path). An unreadable environment file is no evidence and does not change the outcome. Fixtures: a matching `*.env` that names the installation; an unreadable environment file. | `ud-adapters/src/checker.rs` |
| P135-C7 Stored launch contents | Launch inputs live only in new types without serde derives (`LaunchInputs`, `InputFile`, `InputKind`, `ReadState`); `ExecCommand` and `EnvFileRef` lost theirs and `LaunchFile`/`EnvVar` are deleted. A stored `ServiceUnit` holds only name, active and unit-file state, user and `evidence { class, reason, path }`, with fixed enum codes and a path only inside the installation. Launch path facts are no longer merged into `HostFacts.paths`. Reasons read `scope:unit (code)`. Tests with synthetic unknown secrets in inline `Environment=`, `argv[]=`, an environment file, fragment text and a script assert their absence from the tool response, `input_json`, `result_json`, a real `card_checks` row and every reason; a guard test fixes the stored unit's keys. The P134 notes that claimed in-memory handling are corrected in place. | `ud-core/src/checker.rs`, `ud-adapters/src/checker.rs`, tests |
| P135-C8 METADATA headers | Header names match in any case; every `Version` header is counted and exactly one is required; a continuation line belongs to the header before it, so a folded `Version` (or a continuation with no header) is unknown while a folded `License:` is ignored. Fixtures: mixed-case duplicate, folded `Version`, folded `License`, lowercase names. | `ud-adapters/src/checker.rs` |
| Notes | The `/api/hosts` route test re-enrols and records a re-check after the destination edit, so the login edit invalidates on its own. `Type=oneshot` and simple units with several `ExecStart=` lines are covered; for membership every line is evidence. The P134 note on argument paths is corrected: they were walked, and they still are. | tests, `astra-p134.md` |

### Notes

- **Unresolved** is now narrow: an unreadable unit file systemd reports,
  or an Exec program, interpreter script or working directory that cannot
  be resolved. Member evidence is checked first. An unreadable argument
  path or environment file is no evidence.
- **Known consequence, watched in Task 32:** a working directory or
  interpreter script under a root-only directory (say `/root/app`) still
  makes every non-apt card on that host *monitor only*.
- The 8000-path budget counts programs, interpreter scripts, working
  directories, mount sources, unit files and environment files; each
  script's first 256 path words are walked outside the budget and later
  words give no evidence. Fixture: a script of about 8100 path words.
- For non-apt kinds the health unit must still be a member, so a unit that
  reaches the installation only through indirection cannot be named.
- Development databases written by unreleased `checker-3`/`checker-4`
  builds may hold unit text in `input_json`; no release carries them, so
  there is no scrub migration.

### Verification

On the build host: fmt clean; `cargo clippy --locked --workspace
--all-targets -- -D warnings` clean; `cargo test --locked --workspace
--no-fail-fast` 1329 passed, 0 failed, 13 ignored (the existing
environment-gated tests). A search of the changed files found no private
host names, addresses, account names, thread ids or local paths.
