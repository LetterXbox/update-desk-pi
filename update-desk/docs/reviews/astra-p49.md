# GPT-6 Astra review P49: Task 17 re-review

- **Review:** GPT-6 Astra, round P49 (2026-10-28), of the P48 fixes to
  Task 17 (`git diff fad7d9b..e637961`), in its own worktree.
- **Verdict:** changes requested: 1 Minor (C1). P48-C1 to C4 resolved;
  position 6 now accurate.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged with two exceptions. Links
into the reviewer's local checkout are given as repository paths. In the
probe, the reviewer's scratch directory under the home directory is
written as `<scratch>`.

---

## Part 1 — Review text (P49)

> **CHANGES REQUESTED** — the four P48 findings are resolved, but canonicalization introduces one Minor regression.
>
> | Finding | Disposition | Evidence |
> |---|---|---|
> | P48-C1 | **Resolved** | `startup.rs:179–218`: the guard is armed before the first await. Cancellation during the polling sleep kills the group and aborts the reader. Before `child.wait().await`, the group has already received SIGKILL and the guard is disarmed; cancellation during reaping or reader completion cannot signal a recycled PID. |
> | P48-C2 | **Resolved** | `startup.rs:276–284` checks queued terminal notifications before responses; `363–367` checks again before success. The response-plus-garbage fixture exercises the original failure. |
> | P48-C3 | **Resolved**, with regression below | `launch.rs:264–281` derives absolute launch and socket paths from the canonical state directory. This fixes relative paths in both modes. |
> | P48-C4 | **Resolved** | `launch.rs:190–201` accepts `AlreadyExists`, then validates directory type, owner and permissions. Existing files, symlinks and foreign-owned directories are rejected without chmod. Per-launch directory creation remains exclusive. |
>
> **P49-C1 — Minor — Canonicalization breaks working short socket aliases.**
>
> Location: [launch.rs:264](update-desk/crates/ud-assistant/src/launch.rs:264), with the canonical path propagated to `run_dir` at line 281.
>
> **Failure scenario:** The owner supplies a short state-directory symlink pointing to a longer physical path. Previously, the tool socket used the short spelling and could bind successfully. Canonicalization expands it beyond the Unix-domain socket pathname limit, so assistant startup fails with `ToolSocket`. Connection-test mode does not bind this socket and can still succeed.
>
> I reproduced the underlying filesystem/socket behavior locally: the original 95-byte address bound successfully; its canonical 185-byte equivalent failed with `AF_UNIX path too long`. This was a kernel-level probe, not an execution of the Rust launch code.
>
> An adjacent test assumption also needs attention: [tests/launch.rs:751](update-desk/crates/ud-assistant/tests/launch.rs:751) compares the emitted socket address against uncanonicalized `env.state()`. With a symlinked `TMPDIR`, that assertion can fail even when both addresses are short enough and startup succeeds.
>
> **Suggested fix:** Separate canonical filesystem paths from the socket’s short absolute address. Preserve a suitable trusted alias or use a private short runtime directory, without reintroducing the oversized `../…` spelling. Add coverage for a short alias to a long target, and align the existing environment assertion with the chosen path contract. Revise DESIGN’s claim that canonicalization “keeps the socket’s path short.”
>
> The queue-first waits and final drain introduce no additional defect under the documented fresh-session contract: no prompt has been sent, unclaimed responses are disposable, and dialogs have already been cancelled. A queued `Closed` must reject startup. Events arriving after startup’s final check remain available to the session.
>
> **Position 6 is now accurate** in DESIGN 7.3 and the Task 17 done-note. The version guard covers cancellation before the RPC client exists; subsequent phases have the client’s drop fallback. This does not promise completed asynchronous teardown or synchronous reaping on cancellation, and leaving the directory for recovery remains explicitly documented.
>
> **Verification:** Rust and Cargo were unavailable on PATH, so I did not rerun the Rust suite. The Rust-source diff whitespace check passed. The full diff check reports four Markdown hard-break lines in the verbatim P48 quotation. The working tree remains clean; no restricted paths, real Pi, external network requests or repository edits were used.
>
> The complete probe, executed through Python stdin and automatically cleaned up:
>
> ```python
> import os
> import socket
> import tempfile
> from pathlib import Path
>
> scratch = Path.home() / '<scratch>'
> with tempfile.TemporaryDirectory(prefix='p49-', dir=scratch) as tmp:
>     base = Path(tmp)
>     target = base / ('long-state-' + 'x' * 80)
>     target.mkdir(mode=0o700)
>     (target / 'run').mkdir(mode=0o700)
>     alias = base / 's'
>     alias.symlink_to(target, target_is_directory=True)
>     name = 'tools-' + '0' * 32 + '.sock'
>     original = alias / 'run' / name
>     canonical = alias.resolve() / 'run' / name
>     print('state resolves to same directory:', os.path.samefile(alias, target))
>     for label, path in [('original', original), ('canonical', canonical)]:
>         with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as sock:
>             try:
>                 sock.bind(str(path))
>             except OSError as exc:
>                 print(label, len(os.fsencode(path)), 'bytes:', str(exc))
>             else:
>                 print(label, len(os.fsencode(path)), 'bytes: bind succeeded')
>                 path.unlink()
>     print('lexical socket paths equal:', original == canonical)
> ```
>
> ```text
> state resolves to same directory: True
> original 95 bytes: bind succeeded
> canonical 185 bytes: AF_UNIX path too long
> lexical socket paths equal: False
> ```

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P49-C1 | Canonicalization breaks a short alias for the socket | The launch directory's paths stay canonical. The socket is bound under the shorter of two spellings of the state directory: the canonical one, and the given one made absolute (`std::path::absolute`, which `Store::open` also uses, so the owner's alias reaches the launch). Both name the same directory, since the kernel resolves any `..` in the given spelling the way `canonicalize` did. A short alias therefore wins, and a `../` spelling longer than the real path, as in P48's first fix, does not. DESIGN 7.3 now says this in place of "keeps the socket's path short". | `short_state_alias_keeps_socket_bindable`: alias `<tmp>/s` to a 150-character directory. The test first asserts that the canonical socket path exceeds the limit and the alias path does not. Then the assistant launch starts with the socket under the alias, the launch directory under the canonical path, and both are removed on shutdown. | Resolved |
| P49-C1 (test) | The environment assertion compared spellings | `env_cleared_to_allowlist` now checks the socket's file name, and compares its directory to `<state>/run` by canonical path. | (the test itself) | Resolved |
| Record | Four trailing-space hard breaks in `astra-p48.md` | Changed to backslash hard breaks, which render the same. P48's "`git diff --check` clean" was for the code; the record file was not covered. | `git diff --check` over the whole diff is clean. | Resolved |

I first wrote the rule with two more conditions: the given spelling must
have no `.` or `..`, and must have the same device and inode as the
canonical one. Neither can change the result. A `..` spelling that is
shorter names the same directory and binds. The same-directory check could
only fail if the directory were replaced between the two calls, which
breaks every path in the launch anyway. So I left both out.

**Mutation checks.** All detected:
- Socket under the canonical directory again: `short_state_alias_keeps_socket_bindable`.
- Given spelling always used, even when longer: `relative_state_dir_made_absolute`. Its `../` path is longer than the real one, so the socket path exceeds the limit on the build host.
- P48-C3's mutation (state directory used as given) is still detected, now by both tests.

**Verification.** On the build host: `cargo test --workspace`: 750
passed, 9 ignored; clippy with `-D warnings` clean; `cargo fmt --check` and
`git diff --check` clean. The 7 real-Pi tests passed again with Pi 1.4.0
in a loopback-only namespace with a synthetic key. Node tests: 6 passed.
