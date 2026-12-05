# GPT-6 Astra review P22: findings and responses

- **Review:** GPT-6 Astra, round P22 (2026-10-26), of the P21 fixes to
  Task 12a (Node engine gate), range `a7fe5ea..74c2222`, in its own
  worktree.
- **Verdict:** changes required: 1 Important (C1) and 3 Minor (C2–C4).
  P21-C4 resolved; C1–C3 resolved for their original cases.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text. Links to the reviewer's scratch are
removed; nothing else is changed.

---

## Part 1 — Review text (P22)

> **P22: changes required — Critical: 0 / Important: 1 / Minor: 3.**
>
> Reviewed `a7fe5ea..74c2222`. **Task 12a is not yet acceptable because P22-C1 permits approval of an invalid engine requirement.**
>
> P21 dispositions:
>
> - **C1: partially resolved.** All original unsafe reproductions now pass, but numeric boundary cases remain unsafe.
> - **C2: resolved for the original scenarios.** Earlier absolute-PATH Node and changed npm shebang both stop before dispatch. Missing path evidence also stops execution. See the narrower custom-PATH issue below.
> - **C3: original reproductions resolved.** Options, CRLF and unsupported flags are rejected. The helper still accepts some ambiguous `env -S` tokens, although rendering rejects their resulting names.
> - **C4: resolved.** Moving the engine gate after fetching now fails the request-recording test.
>
> **P22-C1 — Important — Numeric boundaries can still produce false satisfaction.**  
> Locations: `update-desk/crates/ud-core/src/engine.rs:100`, `:239`, `:263`.
>
> Against node-semver **7.8.5**, these return `Ok(true)` incorrectly:
>
> - Requirement `<=9007199254740991`, Node `20.19.2`: node-semver considers the range invalid. Desugaring increments the bound beyond its safe-integer limit.
> - Requirement `^9007199254740991 || >=20`, Node `20.19.2`: the invalid alternative must invalidate the range.
> - Requirement `*`, version `9007199254740992.0.0`: the version exceeds node-semver’s numeric limit.
> - Requirement `>1.2.3-9007199254740992`, version `1.2.3-9007199254740993`: Rust’s precise comparison differs from node-semver’s numeric prerelease comparison.
>
> The render reproduction for the first case produced **`not_ready=None`**, a satisfied `EngineCheck`, and both metadata and tarball requests. This affects ordinary Node `20.19.2`; it does not require an implausibly large installed version.
>
> The additional 8,323-pair corpus found **823 unsafe mismatches**.
>
> Suggested fix: validate generated bounds and input versions against node-semver’s limits, and implement its numeric prerelease comparison or reject unsupported numeric cases before matching. Add these cases to the committed regression suite.
>
> **P22-C2 — Minor — Relative entries in a custom frozen PATH escape re-resolution.**  
> Locations: `update-desk/crates/ud-adapters/src/render/mod.rs:240`; `update-desk/crates/ud-exec/src/lib.rs:286`.
>
> `resolve_program` skips relative PATH entries, but the unchanged PATH reaches `env`, which searches them relative to `/`. With a relative entry before the approved absolute Node directory, adding Node `18.20.0` there after approval leaves re-resolution and the approved `20.19.2` probe satisfied.
>
> The synthetic reproduction completed **`verified_installed`**, with **one dispatch and one installation under Node `18.20.0`**.
>
> Severity is Minor because the application currently constructs an absolute-only standard PATH; this requires a nonstandard `FixedEnv`. Reject relative/empty entries for engine-bearing plans, or consistently normalize the environment used for resolution and execution.
>
> **P22-C3 — Minor — “Plain” tokens still permit `env -S` interpretation.**  
> Location: `update-desk/crates/ud-adapters/src/render/mod.rs:100`.
>
> The helper accepts `${HOME}`, `node\x0bextra` and `node\x0cextra`. It resolves each as a literal executable name, while GNU `env -S` performs variable expansion or whitespace splitting. Synthetic execution returned Node `18.20.0` while the selected executable’s probe returned `20.19.2`.
>
> The renderer’s subsequent literal `node` basename check rejects these cases, so this is **not a demonstrated approval bypass**. Restrict the supported token to literal `node`, or reject expansion syntax and all control whitespace.
>
> **P22-C4 — Minor — Missing-path rejection lacks a regression test.**  
> Location: `update-desk/crates/ud-exec/tests/engine.rs:36`.
>
> Restoring the old optional-path comparison—allowing `None`—passes all existing executor tests, including the copied P21 tests. An added reviewer transport fixture demonstrates that this mutation permits dispatch and installation.
>
> Add cases returning missing and incorrect Node probe paths, asserting `needs_decision` and zero dispatches/installations. Both cases pass against the current implementation; the missing-path case fails against the mutation.
>
> **Over-strict results, separately from unsafe results:** the original corpora produced **29,195 unreadable-but-satisfied mismatches**, including tab whitespace and `>=vv14`. The boundary corpus added **7 unreadable** and **8 false-but-satisfied** mismatches; the latter involve large numeric prerelease identifiers. These are lower-severity compatibility differences.
>
> Satisfactory checks:
>
> - Both original corpora: **2,554,896 comparisons, zero unsafe mismatches**.
> - Original PATH/shebang drift reproductions stop before dispatch.
> - Missing and incorrect Node probe path evidence stop execution.
> - npm and Node symlink chains resolve consistently in the tested cases.
> - Short shebangs without newline and spaces after `#!` work. Leading spaces before `#!`, non-UTF-8 first lines, CRLF, tabs and overlong lines are rejected.
> - No engine-free regression appeared; encoding/hash omission and execution tests pass.
> - **Eight of nine removal mutations were caught**, including re-resolution, version checking, range rules, shebang restrictions and fetch ordering.
>
> Verification used scratch-local output, `PATH=$HOME/.cargo/bin:$PATH`, and Cargo `--offline --locked -j 4`:
>
> - `cargo test --workspace`: **466 passed, 2 ignored**.
> - Copied P21 tests: **8 passed**, with the old flag-acceptance expectation adjusted to the newly documented rejection.
> - P22 probes: reproduced C1–C3; missing/wrong-path checks passed.
> - Final original and augmented engine tests: **9 passed**.
> - `git diff --check`: passed.
> - `cargo fmt --all --check`: **failed** on the wrapping of `set_permissions` at `update-desk/crates/ud-adapters/tests/render.rs:1225`.
>
> I did not verify non-Linux shebang behavior, real package-manager execution, or exhaustive grammar equivalence. No prohibited directories were read, and no external network, SSH, model inference, commits or pushes were used. **Boundary exception:** the workspace suite and copied UI test used local loopback HTTP fixtures.
>
> Final integrity: branch **`t3/review-node-engine`**, HEAD **`74c2222a5a170edc651ec034d0130e5a87119a96`**, **clean**, with empty staged and unstaged diffs. Removed **4.61 GiB** of scratch build output.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P22-C1 | Numeric boundaries gave false satisfaction | node-semver's `MAX_SAFE_INTEGER` limit now applies to range numbers, to the Node version, and to bounds desugared past it (`<=9007199254740991` is unreadable, as there). Numeric prerelease identifiers at or above the limit, which node-semver compares as text, are unreadable here (fail closed). The reviewer's 8,323-pair boundary corpus and the earlier corpora now give no unsafe answer. | `numeric_limits` (the review's four cases, plus limits that stay readable, checked against node-semver 7.8.5). | Resolved |
| P22-C2 | Relative PATH entries escaped re-resolution | An engine check needs a fixed PATH with absolute entries only, at render and again at preflight; otherwise the row is not approval-ready or the item stops. | `node_engine_needs_an_absolute_path` (relative and empty entries), `relative_path_entry_stops_before_dispatch`. | Resolved |
| P22-C3 | `env -S` tokens such as `${HOME}` read literally | The program name must be literal: letters, digits and `._+-`, not starting with `-`. | `script_interpreter_reads_only_plain_forms` now also refuses `${HOME}`, vertical tab, form feed and backslash forms, with programs of those names present so a literal reading would resolve. | Resolved |
| P22-C4 | Missing-path rejection untested | The probe must report the approved path; tests cover no path and another path. | `node_probe_path_must_be_the_approved_one`. | Resolved |

The formatting slip in `render.rs` is fixed (`cargo fmt --check` passes).
Over-strict differences the review lists (tabs, `>=vv14`, `^=1.2.3`, large
numeric prereleases) remain unreadable here by design: they fail closed.

**Mutation checks.** Seven mutations (bound increment without the limit,
Node version without the limit, large prerelease identifiers, relative PATH
at render and at preflight, the program-name character set, optional path
evidence) are detected; the character-set one after the test gained
programs with those names.

**Verification.** `cargo test --workspace`: 470 passed, 2 ignored; clippy
with `-D warnings` and `cargo fmt --check` clean.
