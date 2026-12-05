# GPT-6 Astra review P50: Task 17 re-review

- **Review:** GPT-6 Astra, round P50 (2026-10-28), of the P49 fix to
  Task 17 (`git diff e637961..a0ba86e`), in its own worktree.
- **Verdict:** changes requested: 1 Minor (C1). P49-C1's short-alias case
  resolved.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths.

---

## Part 1 — Review text (P50)

> **CHANGES REQUESTED — 1 Minor finding.** Reviewed `e637961..a0ba86e`. P49-C1’s ordinary short-alias case is resolved, but the new selection rule introduces another startup failure.
>
> **P50-C1 — Minor — A shorter non-UTF-8 alias overrides a usable canonical socket address.**
>
> Location: [launch.rs:212](update-desk/crates/ud-assistant/src/launch.rs:212).
>
> **Failure scenario:** Supply a state-directory alias whose name contains byte `0xff`, pointing to an ASCII-named directory. Both socket addresses fit the Unix limit, but the alias is shorter. `socket_base` selects it and Rust binds successfully. However, `build_command` passes its raw bytes through `UD_TOOL_SOCKET`; Node exposes that variable as a string, losing the original pathname. The extension cannot connect and startup cannot complete its handshake. Previously, canonicalization selected the working ASCII address.
>
> I reproduced the transport behavior without Pi:
>
> - Selected alias: **95 bytes**, bind succeeded, Node connection failed with `ENOENT`.
> - Canonical address: **106 bytes**, bind and Node connection succeeded.
> - Both spellings named the same directory.
>
> **Suggested fix:** Select the shortest address that is representable by the extension’s string-based transport—prefer the valid UTF-8 canonical address over an invalid-UTF-8 alias. Return a clear error if no usable address exists. Add a regression test with this alias/canonical pair.
>
> The other requested checks:
>
> - **`..` handling:** Dropping the `..` prohibition is sound for stable paths. `absolute` preserves parent components; kernel traversal agrees with canonicalization. My `symlink/..` probe reached the intended directory and bound successfully. I found no static directory-identity or bind-length defect in that case.
> - **Races and cwd:** The author’s explanation is too broad. Retargeting an alias can redirect the socket while leaving canonical launch paths intact; my probe confirmed this. Likewise, concurrent supervisor `chdir` between canonicalization and `absolute` could split relative-path resolution. Changing only the child’s cwd is harmless. I found no application `set_current_dir` calls, and a one-time inode check would not protect subsequent alias use. Document stable aliases/cwd as assumptions; making the input absolute once before canonicalizing would remove the avoidable double cwd lookup.
> - **Tests and mutation checks:** The short-alias test directly covers P49-C1, and the revised environment assertion correctly compares directory identity. The reported “always use given” mutation detection depends on the build host’s path lengths: `relative_state_dir_made_absolute` asserts only that the socket is absolute. Add an explicit expected-base assertion to make that coverage independent of checkout depth. None of these tests covers P50-C1.
> - **DESIGN/PLAN:** They describe the implemented length rule, but need qualification for address usability and stable path resolution.
> - **P48 quotation:** Backslash hard breaks preserve the rendered quotation and are acceptable formatting normalization. The introduction’s claim of “unchanged, except” should also disclose that normalization; it is no longer byte-for-byte unchanged.
>
> **Verification:** Read the complete diff and relevant source, tests, and records; ran `git diff --check` successfully and isolated Python/libc/Node filesystem and Unix-socket probes. Rust and Cargo were unavailable on PATH, so I did not rerun Rust tests or mutation checks. Temporary probes were removed; the repository remains clean. No restricted paths, real Pi, external network requests, commits, or pushes were used.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P50-C1 | A shorter non-UTF-8 alias overrides a usable canonical address | `socket_base` chooses the shorter of the two spellings that are UTF-8, and the canonical one on a tie. If neither is UTF-8, the assistant is refused with `launch_paths` before anything is created. The connection test binds no socket, so it still prepares. The fake reads `UD_TOOL_SOCKET` with `std::env::var`, which fails on non-UTF-8 just as Node's string does, so the fake reproduces the failure. | `non_utf8_alias_not_used_for_socket`: the alias is the single byte `0xff`, pointing to the state directory. The test asserts it is shorter than the canonical path, then that the launch starts with the socket under the canonical path. `non_utf8_state_dir_refused_for_assistant`: a state directory named `st\xff` refuses the assistant and creates no `pi-launch/`, while the connection test prepares. | Resolved |
| Races and working directory | P49's reason for dropping the checks was too broad | Agreed. The rule assumes that the state directory's path, including any alias, does not change during a launch. DESIGN 7.3 now says so. `prepare_launch` makes the given path absolute once and canonicalizes that, so the supervisor's working directory is read once. There are no `set_current_dir` calls. | (as for P49-C1) | Resolved |
| Mutation coverage | "Always use given" detection depended on the build host's path lengths | `relative_state_dir_made_absolute` now asserts that its `../` spelling is longer than the canonical path, then that the socket is exactly `<canonical>/run/tools-<id>.sock`. | (the test itself) | Resolved |
| P48 preamble | Normalization not disclosed | `astra-p48.md`'s preamble now says that four trailing-space hard breaks are written as backslashes. | — | Resolved |

**Corrected in P51** ([astra-p51.md](astra-p51.md)). Two statements in
the P50-C1 response above were wrong. First, the fake does not fail the
way Node does: Rust's `std::env::var` rejects a non-UTF-8 value, while
Node replaces the invalid bytes and tries the resulting path. Second,
the connection test cannot run with a non-UTF-8 state directory, because
Node also reads `HOME`, the agent directory and the prompt path. Since
P51, every path the child gets must be UTF-8 in both modes, and the fake
reads its environment and arguments lossily.

**Mutation checks.** All detected:
- Socket under the canonical directory only: `short_state_alias_keeps_socket_bindable`.
- Given spelling only: `relative_state_dir_made_absolute` (now independent of checkout depth) and `non_utf8_alias_not_used_for_socket`.
- UTF-8 filter removed: both non-UTF-8 tests.
- Assistant not refused without a UTF-8 spelling: `non_utf8_state_dir_refused_for_assistant`.
- P48-C3's mutation (state directory used as given), re-pointed at the new line: three tests.

**Verification.** On the build host: `cargo test --workspace`: 752
passed, 9 ignored; clippy with `-D warnings` clean; `cargo fmt --check` and
`git diff --check` clean. The 7 real-Pi tests passed again with Pi 1.4.0
in a loopback-only namespace with a synthetic key. Node tests: 6 passed.
