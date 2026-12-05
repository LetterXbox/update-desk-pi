# GPT-6 Astra review P51: Task 17 re-review

- **Review:** GPT-6 Astra, round P51 (2026-10-28), of the P50 fix to
  Task 17 (`git diff a0ba86e..49c03b9`), in its own worktree.
- **Verdict:** changes requested: 1 Minor (C1). P50-C1's socket-alias
  failure resolved.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths.

---

## Part 1 — Review text (P51)

> **CHANGES REQUESTED — 1 Minor finding.** Reviewed `a0ba86e..49c03b9`. P50-C1’s original socket-alias failure is resolved.
>
> **P51-C1 — Minor — UTF-8 validation misses other paths consumed by Node.**
>
> Location: [launch.rs:282](update-desk/crates/ud-assistant/src/launch.rs:282), particularly the connection-test exception at line 286.
>
> **Failure scenario:** Use a canonical state directory named `st\xff`. Connection-test preparation succeeds and creates launch files, but `build_command` passes non-UTF-8 canonical paths through `HOME`, `PI_CODING_AGENT_DIR`, and `--append-system-prompt`. Node replaces the invalid bytes, so those strings address different filesystem paths.
>
> An isolated Node probe using that argument/environment layout returned:
>
> - Prompt read: `ENOENT`.
> - Prepared settings read: `ENOENT`.
> - Prepared home lookup: nonexistent.
> - Relative prompt read from the actual child cwd: successful.
>
> A UTF-8 alias pointing to that directory also lets assistant preparation and socket connection succeed while the canonical prompt/settings paths remain unusable.
>
> **Suggested fix:** Validate the canonical launch-directory spelling before creating anything, for **both modes**, while launch paths remain canonical. Alternatively, provide usable UTF-8 spellings for every Node-consumed path. Replace the connection-test preparation-success assertion with coverage of the chosen policy, and cover a UTF-8 alias targeting a non-UTF-8 canonical directory. Update the corresponding DESIGN/P50 response wording.
>
> The other requested judgments:
>
> - **Socket selection and early refusal:** Correct for P50-C1. Valid UTF-8 round-trips through Node’s string transport; the shorter invalid alias is filtered out. Assistant refusal when neither candidate is UTF-8 occurs before the first filesystem mutation.
> - **Working directory and stability:** `absolute` followed by canonicalization of that absolute path removes the double cwd lookup. The documented stable-path assumption is sufficient for directory identity provided it includes all traversed components and symlink targets throughout launch.
> - **Tests and mutations:** The exact canonical socket assertion fixes the checkout-depth-dependent mutation detection. The suite still requires a suitably short temporary-directory prefix. Reported mutations are plausible, but do not cover P51-C1.
> - **Fake fidelity:** Adequate to detect the original regression, but not behaviorally identical to Node. Rust rejects non-Unicode environment values; Node substitutes replacement characters and attempts the resulting path. Moreover, the fake’s `env_json()` can panic before reaching its socket read.
> - **Records:** P48’s four hard-break normalizations are accurately disclosed. PLAN’s socket-rule bullets match the implementation. P50’s fake-equivalence explanation needs qualification, and its connection-test rationale overlooks the other Node-consumed paths. Build-host verification claims were not independently rerun.
>
> **Verification:** Read the complete diff and relevant source, tests, requirements, and records. All six extension Node tests passed; `git diff --check` passed. Ran isolated Python/Node Unix-socket and argument/environment path probes. Rust/Cargo were unavailable on PATH, so Rust tests, clippy, and mutations were reviewed by inspection. Temporary directories were removed; the repository remains clean. No real Pi, external requests, restricted-directory reads, commits, or pushes.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P51-C1 | UTF-8 checks miss other paths Node reads | I took the first option. `prepare_launch` refuses a launch in both modes, with `launch_paths` and before anything is created, if a path the child would get is not UTF-8: `pi`, the extension (assistant mode) or the canonical state directory. The launch directory's paths stay canonical, so all of them are UTF-8. The connection-test exception is gone. `socket_base` now always has a usable answer: the given spelling if it is UTF-8 and shorter, otherwise the canonical one. | `non_utf8_child_paths_refused` replaces the P50 test and covers both modes for four cases: a state directory named `st\xff`; a UTF-8 alias for that directory; a `pi` path; an extension path (assistant mode only). Each is refused, and no `pi-launch/` is created. `non_utf8_alias_not_used_for_socket` is unchanged. | Resolved |
| Fake fidelity | The fake rejects non-UTF-8 where Node substitutes, and `env_json()` can panic | The fake now reads its environment, its arguments and `UD_TOOL_SOCKET` lossily (`to_string_lossy`), as Node does. A mangled socket path then fails to connect, as in your probe, instead of skipping the handshake. | Mutation "non-UTF-8 alias allowed" is still detected by `non_utf8_alias_not_used_for_socket`, now through the lossy path. | Resolved |
| Records | P50's fake and connection-test statements | `astra-p50.md` now has a "Corrected in P51" note after its matrix that names both statements and what replaced them. DESIGN 7.3 states the UTF-8 rule for every path the child gets. The stable-path assumption already covers the state directory's whole path, including any alias. | — | Resolved |
| Tests | The suite needs a short temporary-directory prefix | Acknowledged and unchanged. `short_state_alias_keeps_socket_bindable` asserts its preconditions with messages, so a long prefix fails with a clear reason. | — | Noted |

**Mutation checks.** All detected:
- P51-C1, canonical state directory not checked: `non_utf8_child_paths_refused`.
- P51-C1, `pi` and extension not checked: `non_utf8_child_paths_refused`.
- P50-C1, non-UTF-8 alias allowed: `non_utf8_alias_not_used_for_socket`.
- P49-C1, socket under the canonical directory only: `short_state_alias_keeps_socket_bindable`.
- P49-C1, given spelling always used: `relative_state_dir_made_absolute` and `non_utf8_alias_not_used_for_socket`.
- P48-C3, state directory used as given: four tests.

**Verification.** On the build host: `cargo test --workspace`: 752
passed, 9 ignored; clippy with `-D warnings` clean; `cargo fmt --check` and
`git diff --check` clean. The 7 real-Pi tests passed again with Pi 1.4.0
in a loopback-only namespace with a synthetic key. Node tests: 6 passed.
