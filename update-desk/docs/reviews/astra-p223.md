# GPT-6 Astra review P223: Task 28 Part B2b, first slice

- **Review:** GPT-6 Astra, round P223 (2026-11-08), in its own worktree,
  of `git diff 5aa2ac6..5926994`: Part B2b's first slice, made by Opus 5.5
  through a helper session. The account helper joins the install bundle;
  the desk keeps a trusted helper release, read at start; `serve`'s runs
  get the helper and a stream on the pinned SSH transport; the installed
  helper is checked before a health unit is stopped; and two tests from
  review P222's notes are added. Code read only; the reviewer did not
  compile or run the tests.
- **Verdict:** **changes required**, with one finding (P223-C1, medium)
  and non-blocking notes. No private operational material was found.
- **Responses:** Opus 5.5, through a helper session, in the commit that
  adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`5926994`.

---

## Part 1 — Review text (P223)

> **CHANGES REQUIRED**
>
> Reviewed `5aa2ac6..5926994`. References below are into `5926994`.
>
> 1. **P223-C1 — Medium: a non-executable helper passes the check before the health unit is stopped.**
>
>    References: update-desk/crates/ud-exec/src/account_copy.rs:117, update-desk/crates/ud-exec/src/run.rs:1747, update-desk/crates/ud-exec/src/run.rs:1758.
>
>    A root-owned helper containing the trusted bytes but having mode `0644` passes `HELPER_CHECK`: it checks ownership, write permissions, regular-file status and SHA-256, but never executability. The same problem occurs with an executable helper on a `noexec` mount.
>
>    With `backup.stop_unit`, the desk then stops the healthy unit, discovers that the helper cannot execute during backup, and attempts to restart the unit. This violates the requested guarantee that an unusable helper causes no host changes. It is a deterministic configuration failure, not a timing effect.
>
>    **Requested fix:** check executability as the item’s account before stopping the unit. If broader runtime usability is promised, add a bounded, non-mutating helper handshake after hash verification. Cover matching bytes with missing execute permission and a `noexec` mount, asserting that no unit action occurs.
>
> Non-blocking notes:
>
> - Both source hashes precede installation changes. Destination checks, copied-byte verification and atomic replacement extend the wrapper’s existing pattern. Later failures retain the documented partial-install semantics; there is no whole-install rollback.
> - The trusted-release persistence, startup ordering and helper marker rejection appear consistent. The positive and negative artifact tests were inspected, not executed.
> - `PinnedSsh::run_stream` retains the existing SSH options, pinned key, stream bounds and timeout. No additional Part C2 regression was identified.
> - The two P222 tests address the requested cases. The 15-entry executable list and wrapper drift assertion remain aligned.
> - No private operational material was identified in the diff.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5, through a helper session)

| Finding | Response | Where |
|---|---|---|
| P223-C1 a non-executable helper passes the check before the health unit is stopped | After the hash check and before the unit's stop, the desk runs the verified helper once as the account with an empty request, within 60 seconds (`PROBE_LIMIT`, **designer's call**). The helper answers `ready` naming `ud-xfer/1` and refuses the empty request (`bad_message`, status 1) before taking a lock, opening a path or touching its runtime directory; only exactly that answer passes. A file that cannot execute, a `noexec` mount, another program or no answer ends the item *not started: backup failed*, with no unit action. The order is: hash, Stop check, probe, Stop check, unit stop. `ud-xfer` and its protocol are unchanged. | `ud-exec/src/account_copy.rs` (`exec_probe`, `Xfer::check_runs`), `ud-exec/src/run.rs`, DESIGN 14.5 *As built (PLAN Task 28 Part B2b)* |

### Tests

- `ud-exec/tests/helper_probe.rs` (real processes, local transport): the same bytes pass at 0755 and fail at 0644; a program that does not answer as the helper fails; `the_probe_refuses_a_helper_sh_cannot_execute_or_on_a_noexec_mount` reaches the helper through `sh -c exec`, as over SSH. The `noexec` case uses a stand-in: a non-executable file reached through `sh` fails with the same `EACCES` and status 126 as a `noexec` mount. The test's branch with a real `noexec` bind mount in a `bwrap` namespace did not run on the build host, which refuses mounts there, so that branch has not run anywhere.
- `run_user.rs`: `a_helper_that_cannot_execute_does_not_start_the_item` (the fake host answers the probe as `sh` would; no `systemctl --user` call, no request, nothing kept); the real helper's answer to an empty request; no probe is sent when the hash check fails.
- The web end-to-end test now expects a probe before the backup.

### Notes

- Astra's notes (the install order, trust and marker handling, the pinned stream, the P222 tests, `EXECUTABLES`) needed no change.
- Verification, rerun by the coordinator on the build host: `cargo test --locked --workspace --no-fail-fast`: 2225 passed, 0 failed, 19 ignored; all 310 root-ns tests passed. fmt and clippy (workspace, all targets; `ud-xfer` with and without hooks) pass.
