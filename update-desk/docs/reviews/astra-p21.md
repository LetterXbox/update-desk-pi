# GPT-6 Astra review P21: findings and responses

- **Review:** GPT-6 Astra, round P21 (2026-10-26), of the M2 trial record
  and Task 12a (Node engine gate, owner decision 16), range
  `daaca1a..a7fe5ea`, in its own worktree.
- **Verdict:** changes required: 3 Important (C1–C3) and 1 Minor (C4).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged.

---

## Part 1 — Review text (P21)

> **P21: changes required — Critical: 0 / Important: 3 / Minor: 1.**
>
> Reviewed `daaca1a..a7fe5ea`.
>
> **P21-C1 — Important — Range translation can incorrectly report satisfied.**  
> Location: `update-desk/crates/ud-core/src/engine.rs:49` and `:68`.
>
> Differential checks against offline **node-semver 7.8.5** reproduced these false positives:
>
> - `>*` and `<*` accept `20.19.2`; node-semver rejects every version.
> - Invalid requirements `=>*` and `>=14,<15` become satisfied instead of unreadable.
> - `>14 <15.0.0-beta.1` accepts `15.0.0-alpha`; node-semver rejects it because `>14` expands to `>=15.0.0`.
>
> These permit approval contrary to owner decision 16. Validate node-semver grammar before translating, preserve wildcard and prerelease-bound semantics, and add differential regression cases.
>
> **P21-C2 — Important — Preflight checks the old Node path without resolving the Node npm will now use.**  
> Location: `update-desk/crates/ud-exec/src/lib.rs:274`.
>
> After approval with Node `20.19.2` and requirement `>=20`, either adding Node `18.20.0` earlier on the frozen PATH or changing npm’s shebang leaves the old Node probe passing.
>
> Both synthetic reproductions produced **`completed` / `verified_installed`, one dispatch, one installation**, while npm actually ran under Node `18.20.0`.
>
> Before dispatch, resolve the frozen npm executable’s current interpreter using its frozen environment, then compare that interpreter’s path and version with the approval. Reject unresolved or changed bindings. The existing `path: None` comparison also accepts missing path evidence, although the current local transport normally supplies it.
>
> **P21-C3 — Important — `env` option operands can be mistaken for the interpreter.**  
> Location: `update-desk/crates/ud-adapters/src/render/mod.rs:77`.
>
> For this valid shebang:
>
> ```text
> #!/usr/bin/env -S -u node /synthetic/other/node
> ```
>
> the parser selects `node`, which is the operand of `-u`. Actual execution uses `/synthetic/other/node`.
>
> The reproduction rendered an approvable `>=20` row with frozen Node `20.19.2`, while executing the synthetic npm reported Node `18.20.0`.
>
> Parse a clearly supported subset of kernel/`env` shebang syntax and reject ambiguous forms. Simply skipping option-looking tokens is insufficient. Related checks showed CRLF and flags without `-S` being accepted by the parser although execution failed.
>
> **P21-C4 — Minor — The no-download test verifies storage, not fetching.**  
> Location: `update-desk/crates/ud-adapters/tests/render.rs:1146`.
>
> Moving the engine gate after the tarball fetch leaves `node_engine_not_satisfied_is_not_ready_and_downloads_nothing` passing. Its artifact-directory assertion misses downloaded-but-discarded bytes.
>
> Use the existing request-recording fetch fixture and assert that only metadata was requested. My added recording test detected this mutation.
>
> Satisfactory results:
>
> - Current rejection ordering fetches metadata only, stores no artifact and leaves the row unselectable. Unpinned rendering and `save_plan_checked` remain intact.
> - Engine-free encodings omit the new field. Unknown engine fields are rejected. Changing any engine field changes the snapshot hash; stored corruption is rejected after deliberately bypassing the scratch database’s immutability trigger.
> - Missing executables, nonzero exits, empty probe output and timeouts stop before dispatch.
> - Review displays the requirement, Node path/version and probe. Injected HTML was escaped.
> - Basic `env node`, `env -S node`, symlinked npm and a short shebang without a final newline were checked. Assignments and non-script npm fail closed.
>
> Verification used scratch-local state/build output and `PATH=$HOME/.cargo/bin:$PATH`:
>
> - `cargo test --manifest-path update-desk/Cargo.toml --workspace --offline --locked -j 4`: **462 passed, 2 ignored**.
> - Scratch reviewer tests using `--offline --locked -j 4 --no-fail-fast p21_ -- --nocapture`: **5 passed, 3 failed**, reproducing C2 and C3.
> - Two generated oracle corpora: **2,554,896 comparisons**, exposing C1.
> - Four removal mutations were caught by existing tests. The ordering mutation survived the existing test and failed the added recording test.
> - `cargo fmt --all --check` and `git diff --check`: passed.
>
> No real installers, external network/SSH/model calls, commits or pushes were performed. I did not independently verify the recorded VM trial, browser layout or non-Linux shebang behavior. One boundary exception: a higher-priority bootstrap instruction caused me to read `using-superpowers/SKILL.md` under `~/.codex`; no other prohibited locations were accessed.
>
> Final integrity: branch **`t3/node-engine-review`**, HEAD **`a7fe5ea5d00c303aecfd96d97b8a1623b972fc6c`**, **clean**, with empty staged and unstaged diffs. Test processes ended; **4.24 GiB** of build output was removed.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P21-C1 | Range translation could say *satisfied* | The translation to `semver::VersionReq` is replaced by node-semver's own grammar and desugaring in `engine.rs`: strict tokens (no commas, no `=>`, no doubled `=`, no leading zeros, length cap 256, spaces only), `replaceXRange`/`replaceTilde`/`replaceCaret` bounds with `-0`, `>*`/`<*` matching nothing, `>=0.0.0` as any, an any-alternative replacing the others, and the prerelease rule. Every token of an alternative is read even after one that matches nothing. Differential runs against node-semver 7.8.5 (a systematic corpus and three random ones, about 8.2 million pairs) found no unsafe case and no case reading *not satisfied* where node-semver says satisfied; the harness stays out of the repo. | `node_semver_differential_cases` (the review's cases and those the runs found during the fix), `npm_range_forms`, `unreadable_is_an_error`. | Resolved |
| P21-C2 | Preflight checked the old Node, not the one npm would use | Preflight resolves the frozen npm's `#!` line again with the frozen `PATH`; a different Node path stops the item, then the frozen probe must report the approved version **and** the approved path (missing path evidence stops it too). | `npm_rebound_to_another_node_stops_before_dispatch` (a Node earlier on the frozen PATH; a changed `#!` line), `changed_node_stops_before_dispatch`, `unchanged_node_runs`. | Resolved |
| P21-C3 | `env` option operands mistaken for the interpreter | `script_interpreter` reads three forms only: `#!/abs/node`, `#!/abs/env node`, `#!/abs/env -S node`; anything else (options, operands, assignments, extra arguments, tabs, CR, over 255 bytes) is refused. | `script_interpreter_reads_only_plain_forms` (the review's `-S -u node /synthetic/other/node`, CRLF with an existing `node\r`, and others). | Resolved |
| P21-C4 | No-download test checked storage, not fetching | The request-recording fetch now asserts that a refused row requests only the version document. | `node_engine_refusal_fetches_metadata_only`. | Resolved |

**Mutation checks.** Eight mutations (comparator short-circuit, `>*` as
any, `>14` as `>14.0.0`, any-alternative rule, prerelease rule, Node
re-resolution removed, `env` options skipped, CR allowed) are detected; the
CR one was detected after the test gained an existing `node\r` program.

**Verification.** `cargo test --workspace`: 466 passed, 2 ignored; clippy
with `-D warnings` and `cargo fmt --check` clean.
