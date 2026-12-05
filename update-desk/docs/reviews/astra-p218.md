# GPT-6 Astra review P218: Task 28 Part C2, fixes for review P216, and Stop batch

- **Review:** GPT-6 Astra, round P218 (2026-11-08), in its own worktree,
  of `git diff 1363126..0d30961`: the answers to P216, made by Opus 5.5
  through a helper session, together with owner decision 47's Stop batch
  and decision 46's resume of items caught while claimed. Adoption
  retires clicked items not yet taken up and marks every running command
  uncertain; pending clicks expire without Pi; the pinned `known_hosts`
  path is checked and `serve` refuses an unsafe `--state` path;
  restarted followers retry store failures. Code read only; the reviewer
  did not compile or run the tests.
- **Verdict:** **changes required**, with two findings (P218-C1 and C2)
  and a low-severity note (C3). P216-C1 to C3 were found closed; Stop
  batch, the resume, adoption and expiry were found sound. No private
  operational material was found.
- **Responses:** Opus 5.5 made the fixes, through a helper session, in
  the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`0d30961`.

---

## Part 1 — Review text (P218)

> **CHANGES REQUIRED**
>
> Reviewed `1363126..0d30961` and P216 Part 2. P216-C1–C3 are closed. The pinned-path protection addresses P216-C4’s original parser issue, but startup path handling remains incomplete.
>
> 1. **P218-C1 — Medium: startup validates a path it does not subsequently use.**
>
>    References: update-desk/crates/update-desk/src/main.rs:379; update-desk/crates/update-desk/src/main.rs:459; update-desk/crates/ud-adapters/src/transport/ssh.rs:340; update-desk/crates/ud-web/src/pi_runs.rs:215.
>
>    `check_state_path` validates an absolute conversion of `--state`, then discards it. `serve` constructs the SSH transport from the original argument.
>
>    **Failure scenario:** start from `/srv/desk` with `--state state`. Validation accepts `/srv/desk/state/ssh/known_hosts`, but SSH receives `state/ssh/known_hosts` and runs with working directory `/`, resolving a different file. Enrolment and capability trust files inherit this discrepancy. The new pinned-run guard instead rejects the relative path, so an otherwise valid click ends “not started” after startup accepted the configuration.
>
>    **Suggested fix:** resolve the state path once, validate that exact path, and consistently use it for the store and all state-derived SSH paths. Add coverage for a plain relative `--state` from a non-root working directory, including the actual transport path.
>
> 2. **P218-C2 — Medium: a failed ledger read bypasses follower retries and uncertainty recording.**
>
>    Reference: update-desk/crates/ud-web/src/pi_runs.rs:404.
>
>    After `follow_again` fails, `.command(...).ok().flatten()` treats a store read error as evidence that the command is no longer running. The function returns immediately, bypassing both backoff and the final `command_uncertain` attempt.
>
>    **Failure scenario:** a transient database I/O failure affects the follower and its immediate status read. The follower exits after its first attempt. Even if storage recovers a second later, the command remains recorded as running without a follower until another restart.
>
>    **Suggested fix:** distinguish a successful terminal-state read from a failed read. Retry read failures within the same bounded budget; on exhaustion, attempt uncertainty recording and report any failure to persist it. Add fault coverage for consecutive follower/status-read failures followed by recovery.
>
>    The normal retry path is bounded to five attempts with waits of 1, 2, 4 and 8 seconds, and preserves the stored command bound. It cannot guarantee a durable uncertain result when storage remains unavailable; DESIGN appropriately acknowledges that limitation.
>
> Non-blocking notes:
>
> - **P218-C3 — Low: resumed items can return and log a nonexistent run ID when expired or skipped.** References: update-desk/crates/ud-exec/src/prestart.rs:156; update-desk/crates/ud-exec/src/dispatch.rs:286; update-desk/crates/ud-exec/src/run.rs:2448; update-desk/crates/ud-store/src/run_record.rs:192. If a released claimed run expires during reclamation, the store ends its original ID, but `Taken::Ended` returns the fresh unused ID. Host skipping/setup refusal has the same mismatch because `skip_item` preserves the existing run while callers return their generated ID. Execution remains safe, but returned results and logs cannot be correlated with the durable run. Return or retrieve the actual persisted ID and assert it in expiry/skip tests.
>
> - **Adoption is sound.** Target collection, retirement, command uncertainty, quarantine and adoption metadata commit together at update-desk/crates/ud-store/src/adopt.rs:251. Released claimed runs are included when collecting quarantine targets. Lock-only quarantine is sufficient under the accepted locking design: claims wait on that host-and-account lock; other recorded resources are not execution locks. The unconditional command update at update-desk/crates/ud-store/src/run_record.rs:428 closes C2.
>
> - **Expiry is race-safe.** Expiry and claims serialize through immediate transactions. Expiry excludes actively held claimed runs; if pre-start checks cross the six-hour boundary, `start_run` expires the item before execution at update-desk/crates/ud-store/src/runs.rs:799.
>
> - **Stop batch is sound in the reviewed paths.** Its transaction either cancels an unclaimed/released item or stores Stop on an actively claimed/running run. A stale dispatch list cannot bypass the subsequent claim check. Per-item Stop uses the same helper. Command admission refuses stopped runs, and the state machine checks Stop before inventory/backup. The route inherits session, Origin, Fetch-Site and CSRF protection through update-desk/crates/ud-web/src/lib.rs:840.
>
> - **Keeping the run ID is safe in the production resume flow.** Reclamation restores the lock atomically and re-enters all shared pre-start checks. Admission rejects claimed runs at update-desk/crates/ud-store/src/runs.rs:978, so a valid claimed run cannot have a ledger command. “Claimed, no command, no Stop” is appropriately narrower than merely “no command”; running runs remain uncertain. Dispatch, expiry, cancellation, host skip, adoption and the page consistently recognize released claimed runs, apart from C3’s returned-ID mismatch.
>
> - The added tests cover the principal adoption, expiry, Stop and resume cases. Relative state-path propagation, follower read failures and resumed expiry/skip IDs remain uncovered. DESIGN/PLAN broadly match the implementation, subject to these findings. The bounded `AlreadyRunning` retry is reasonable test stabilization; it does not independently prove the flake’s cause. I found no private operational material in the additions.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5, through a helper session)

Both findings and the low-severity note are accepted and fixed. DESIGN
14.5 *As built (Part C)*'s C2 subsection records each change. PLAN Task
28 has a *Review P218* entry.

| Finding | Response | Where |
|---|---|---|
| P218-C1 startup validates a path it does not subsequently use | `--state`, or its default, is resolved once against the working directory into an absolute path, without creating anything. `serve` checks exactly that path and uses it for the store, secrets, launch directories, Pi's launch and the SSH transport. Enrolment's temporary file, the probe's trust file and each run's pinned file are made beside the transport's `known_hosts`, so they are absolute and inside the checked directory. The other commands resolve the path the same way. | `update-desk/src/main.rs`, tests |
| P218-C2 a failed ledger read bypasses follower retries and uncertainty recording | The retry loop tells a read that finds the command no longer running, which ends the retries, from a failed read, which is retried within the same five tries. When the tries run out, the uncertain record is attempted whatever the last read said; if that write fails too, an error says the ledger still holds the command running. | `ud-web/src/pi_runs.rs`, tests |
| P218-C3 resumed items can return and log a nonexistent run ID | An expired claim names the run it actually ended (`RunClaim::Expired { run_id }`), and `skip_item` returns the id of the run it ended. Pre-start, dispatch and the run state machine return that id. | `ud-store/src/runs.rs`, `ud-store/src/run_record.rs`, `ud-exec/src/prestart.rs`, `ud-exec/src/dispatch.rs`, `ud-exec/src/run.rs`, tests |
| Other notes (adoption, expiry, Stop batch and the resume sound; tests) | No change. | — |

### Notes

- **Designer's calls:**
  - The state path is made absolute, not canonicalized. The store already refuses a state directory reached through a symlink in any part of the path, and canonicalizing first would resolve the link and accept a path the store refuses today.
  - The relative-path case is tested inside the program with a fake `ssh` that records its arguments, since `serve` looks for `ssh` on a fixed path a test cannot redirect.
  - The read failure is tested through a seam in the retry loop, since the store's fault layer cannot fail a read.
  - The start-time refusal of an unsafe state path still applies to `serve` only.
- **Tests:** seven tests were added:
  - a relative state path resolving against the working directory, with a symlink still refused by the store;
  - SSH receiving exactly one absolute `UserKnownHostsFile` inside the state directory;
  - failed follows and failed reads retried until recovery, failed reads to the last try still recording uncertain, and a command no longer running not followed again;
  - a resumed item past its hours, and one ended *not started*, each keeping its stored run id.

### Verification

The helper ran fmt, clippy and the privacy scan; all were clean. Opus 5.5 reran on the build host:
- fmt clean;
- `cargo test --locked --workspace --no-fail-fast`: 2178 passed, 0 failed, 16 ignored (13 environment-gated tests, the two real-Pi tests deferred to the VM stage, and the account helper's release scan);
- all 310 root-ns tests passed.

A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
