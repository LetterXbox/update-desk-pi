# GPT-6 Astra review P48: Task 17

- **Review:** GPT-6 Astra, round P48 (2026-10-28), of Task 17 (launch
  profile and startup contracts), commit `fad7d9b`, in its own worktree.
- **Verdict:** changes requested: 2 Major (C1, C2), 2 Minor (C3, C4).
  Positions 1–5, 7 and 8 accepted; position 6 rejected as written (C1).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged with two exceptions. Links
into the reviewer's local checkout are given as repository paths. Four
hard line breaks written as trailing spaces are written as backslashes
(review P49), which render the same.

---

## Part 1 — Review text (P48)

> **CHANGES REQUESTED** — 2 Major, 2 Minor findings at `fad7d9be256a1569d739cef2513efd76098dd39c`. These findings are based on code inspection; I did not reproduce them with Rust probes.
>
> 1. **P48-C1 — Major — Cancellation during the version check leaves a live child.**\
>    `update-desk/crates/ud-assistant/src/startup.rs:145`
>
>    **Scenario:** Drop `launch()` while `pi --version` is hanging. This phase owns a plain Tokio `Child` with `kill_on_drop(false)`; no `RpcClient` exists yet. Dropping the future therefore leaves the version process running and detaches its stdout-reader task. The internal deadline disappears with the future. `remove_stale_launches` cannot terminate either resource.
>
>    **Suggested fix:** Give the version phase a cancellation guard that kills its owned process group and aborts its reader, with signal ownership retired before reaping. Preserve the documented directory-recovery policy if desired. Test cancellation after observing that the version process has started.
>
> 2. **P48-C2 — Major — A successful response can overtake an already-observed startup failure.**\
>    `update-desk/crates/ud-assistant/src/startup.rs:249`
>
>    **Scenario:** Pi writes a valid `get_state` response followed immediately by malformed JSON in the same stdout buffer. The reader can deliver the response, detect the malformed record, kill Pi, and enqueue `Inbound::Closed(NotJson)` before startup resumes. Both receivers are ready, but the biased selection takes the response first. With an absent or empty `auth.json`, startup returns a successful `Launch` for the rejected child.
>
>    **Suggested fix:** Ensure an already-observed terminal failure takes precedence over startup success. Drain queued startup notifications before accepting the response, or expose terminal reader status separately and check it before returning success. Add a deterministic response-plus-malformed-record test.
>
> 3. **P48-C3 — Minor — Relative state directories produce incorrect child paths.**\
>    `update-desk/crates/ud-assistant/src/launch.rs:259`
>
>    **Scenario:** `LaunchPaths.state_dir` is relative, such as `state`, which the existing CLI permits through `--state`. Preparation creates files relative to the supervisor’s working directory. After changing the child’s working directory, the relative `HOME`, agent directory, prompt path and socket path resolve somewhere else. Pi cannot reliably load the prepared configuration or connect to its socket. Only Pi, Node and extension paths are currently validated.
>
>    **Suggested fix:** Convert `state_dir` to an absolute path before deriving launch paths, as `Store::open` already does, or explicitly reject relative state paths. Test both launch modes.
>
> 4. **P48-C4 — Minor — Concurrent first launches can fail while creating their shared parent directory.**\
>    `update-desk/crates/ud-assistant/src/launch.rs:197`
>
>    **Scenario:** Two launches on separate runtime workers both observe that `pi-launch` does not exist. One creates it; the other receives `AlreadyExists` and returns `launch_io`, despite the directory being valid. The concurrency test uses `tokio::join!` within one task, so the synchronous preparation calls do not overlap.
>
>    **Suggested fix:** On `AlreadyExists`, repeat the directory-type, ownership and permission validation. Keep each individual launch directory’s exclusive creation unchanged. Test concurrent preparation with threads or a synchronization barrier.
>
> **Judgment on the eight positions**
>
> | Position | Judgment |
> |---|---|
> | 1. Absent or empty-object `auth.json` only | **Accept.** Conservative, explicit, and rejects unreadable files and symlinks without exposing their contents. |
> | 2. Direct Pi executable; narrower version environment | **Accept.** Omitting credentials and tool variables from the version command is appropriate. The separate scratch home and agent directory preserve isolation. |
> | 3. Retire token before shutdown ladder | **Accept.** This closes admission when teardown begins; 410 during shutdown is appropriate. |
> | 4. Handshake opens tools before set validation | **Accept for the shipped extension.** It initiates no tool execution before startup validation. “Within milliseconds” is not a guaranteed bound and should not be the justification. |
> | 5. Drop startup session events | **Accept** before any prompt, while preserving dialog cancellation. Terminal protocol failures must remain authoritative; see C2. |
> | 6. Non-cancellation-safe launch with kill-on-drop fallback | **Reject as written.** Leaving directories for recovery is a defensible limitation, but the claimed child-killing fallback does not cover step 1; see C1. |
> | 7. Widened interfaces | **Accept.** The additional arguments express dependencies needed to enforce the contracts. |
> | 8. Explicit skills under `--no-skills`; unused in v1 | **Accept the v1 decision.** It introduces no dependency on that behavior. I did not independently verify the upstream CLI statement under the network restriction. |
>
> **Verification:** The extension’s six Node tests passed. `git diff --check` passed and the working tree remains clean. Rust and Cargo were unavailable on PATH, so I did not rerun Rust tests or clippy. No real Pi, external network requests, repository edits, commits, or new probe tests were used.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P48-C1 | A cancelled version check leaves its child running | `pi_version` holds the child with a guard, declared after the `Child` so it drops first. If the check is cancelled, the guard kills the child's process group (the unreaped leader still reserves it) and aborts the stdout reader. The guard is disarmed before the leader is reaped, so nothing signals the ID after that. Position 6 now reads: a dropped launch kills its child in every phase (the guard in step 1, the client's `Drop` after spawn); only the directory waits for `remove_stale_launches`. | `cancelled_version_check_kills_child` drops the launch once the fake has logged its version and is hanging, then checks the version child is gone. | Resolved |
| P48-C2 | A response can overtake an already-seen failure | Two layers. The startup waits look at the reader's queue before the response, so an end already passed on wins. Before reporting success, `startup` drains the queue, and an end found there fails the launch. An end the reader has not yet seen when startup returns belongs to the session, which stops on it as before. | `bad_record_after_state_response_fails_startup`: the fake writes the `get_state` response and a non-JSON line in one write (`state_then_garbage`); both modes end `protocol_not_json`, torn down. | Resolved |
| P48-C3 | A relative state directory gives the child wrong paths | `prepare_launch` canonicalizes the state directory, so the launch directory, `HOME`, agent directory, prompt path and socket path are absolute. Canonical rather than only absolute: a first fix with `std::path::absolute` kept `..` components, which pushed the socket path past the Unix limit, and the new test failed on it. The state directory always exists. | `relative_state_dir_made_absolute` (both modes, a `../…` path to the test's state directory). | Resolved |
| P48-C4 | Racing first launches fail creating `pi-launch` | `private_dir` creates first and accepts `AlreadyExists`, then checks type, owner and mode the same way whichever launch created it. Each launch's own directory is still created exclusively. | `concurrent_first_launches_share_parent`: 8 threads behind a barrier, 20 fresh state directories. | Resolved |

On position 4, the justification is now the one you gave: the shipped
extension starts no tool call before startup completes. The handshake
handler is unchanged.

**Mutation checks.** All detected:
- C1, guard never armed: `cancelled_version_check_kills_child`.
- C3, state directory used as given: `relative_state_dir_made_absolute`.
- C4, check then create: `concurrent_first_launches_share_parent`.
- C2: removing either layer alone survives, because the other still
  catches the case. Removing both is detected by
  `bad_record_after_state_response_fails_startup`.

**Verification.** On the build host: `cargo test --workspace`: 749
passed, 9 ignored; clippy with `-D warnings` clean; `cargo fmt --check` and
`git diff --check` clean. The 7 real-Pi tests passed again with Pi 1.4.0
in a loopback-only namespace with a synthetic key. Node tests: 6 passed.
