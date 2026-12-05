# GPT-6 Astra review P52: Task 17 acceptance

- **Review:** GPT-6 Astra, round P52 (2026-10-28), of the P51 fix to
  Task 17 (`git diff 49c03b9..43a7493`), in its own worktree.
- **Verdict:** accepted. One cosmetic documentation finding (C1).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths.

---

## Part 1 — Review text (P52)

> **ACCEPTED — P51-C1 is resolved. One cosmetic documentation finding remains.**
>
> Reviewed `49c03b9..43a7493`.
>
> - **UTF-8 guarantee:** The startup pipeline validates `node_dir` before constructing PATH, validates `pi` in both modes, validates the extension in assistant mode, and validates the canonical state directory in both modes—all before the first filesystem mutation. cwd, prompt, HOME, agent directories, and version-check directories inherit that guarantee. The socket uses a validated base plus ASCII components. `build_command` relies on startup supplying that derived socket; it does not independently validate arbitrary socket arguments.
> - **Fake fidelity:** Lossy argv/environment logging and socket lookup adequately reproduce this regression: invalid bytes become replacement characters, and connection attempts use the altered pathname. Valid UTF-8 behavior is unchanged. The fake is not universally Node-equivalent: some individual environment reads remain strict, but validated launches cannot expose the relevant invalid paths to them.
> - **Coverage:** The new rejection cases cover P51’s direct and aliased state directories, Pi path, and assistant extension. Existing socket tests cover the invalid alias and length-selection rules. The reported mutations are consistent with these assertions, but were not independently rerun. Coverage is not exhaustive: there is no explicit invalid-UTF-8 `node_dir` case, and `env.launch_dirs().is_empty()` would permit an empty `pi-launch/` parent. Neither gap reveals a current implementation defect.
> - **Records:** DESIGN and the P50 correction accurately explain the substantive fix, subject to the fake-fidelity qualification above.
>
> **P52-C1 — Minor, cosmetic — PLAN overstates extension validation.**
>
> Location: [update-desk/docs/PLAN.md:1489](update-desk/docs/PLAN.md:1489).
>
> Concrete mismatch: with otherwise valid paths, connection-test preparation accepts a non-UTF-8 extension path because that mode never passes it to the child. The bullet currently says either mode refuses it.
>
> Suggested fix: say “`pi` or the canonical state directory in both modes; the extension in assistant mode.” This is documentation-only and does not block acceptance.
>
> **Verification:** Six extension Node tests passed; `git diff --check 49c03b9..HEAD` passed. An isolated Python/Node probe confirmed argument/environment replacement, failed connection through the invalid-byte alias, and successful canonical-path connection. Rust/Cargo were unavailable on PATH, so Rust tests, clippy, formatting, and mutation claims were reviewed by inspection. Temporary files were removed; the repository remains clean. No real Pi, external requests, restricted-directory reads, commits, or pushes.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P52-C1 | PLAN overstates extension validation | The PLAN bullet now reads: `pi`, the Node directory or the canonical state directory in both modes, and the extension in assistant mode. DESIGN 7.3 said the same as PLAN, so it is corrected in the same way. | — | Resolved |
| Coverage | No invalid `node_dir` case; an empty `pi-launch/` would pass | `non_utf8_child_paths_refused` adds a non-UTF-8 Node directory case in both modes. It now asserts that the test state directory has no `pi-launch/` at all. | (the test itself) | Resolved |

Task 17 is closed with this record. **Verification.** On the build host:
`cargo test --workspace`: 752 passed, 9 ignored; clippy with `-D warnings`
clean; `cargo fmt --check` and `git diff --check` clean.
