# GPT-6 Astra review P216: Task 28 Part C2, dispatch from serve

- **Review:** GPT-6 Astra, round P216 (2026-11-07), in its own worktree,
  of `git diff b6bf06f..b671ada`: PLAN Task 28 Part C2, made by Opus 5.5
  through a helper session. With `--pi-updates`, `serve` runs startup
  recovery, restarts followers of commands left running from their
  stored bound, and runs clicked batches through `run_batch` and
  `PiDriver` with each host's transport pinned to the snapshot's host
  key; the batch page shows item states, the desk's verification and
  Pi's claim, with a per-item Stop. Code read only; the reviewer did not
  compile or run the tests.
- **Verdict:** **changes required**, with four findings (P216-C1 to C4)
  and non-blocking notes. Recovery ordering, the follower markers,
  snapshot construction, Stop's protection and the separation of Pi's
  claim from the desk's verification were found sound. No private
  operational material was found.
- **Responses:** Opus 5.5 made the fixes, through a helper session, in
  the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`b671ada`.

---

## Part 1 — Review text (P216)

> **CHANGES REQUIRED**
>
> Reviewed `b6bf06f..b671ada` (“feat: dispatch clicked batches to Pi from serve”).
>
> 1. **P216-C1 — High: adopted pending clicks can dispatch from stale state.**
>
>    References: update-desk/crates/ud-store/src/run_record.rs:511; update-desk/crates/ud-store/src/adopt.rs:270; update-desk/crates/ud-web/src/pi_runs.rs:456; update-desk/docs/DESIGN.md:2895.
>
>    Adoption handles existing item runs, but does not retire clicked items without a run. The new dispatcher selects those items automatically. Restore a backup taken before dispatch, adopt it within six hours, and start `serve --pi-updates`: the old click can execute again. The original installation may already have attempted and restored the update, leaving the installed version unchanged and allowing pre-start checks to pass.
>
>    **Fix:** adoption must atomically retire pending click items and quarantine their affected resources under §5.7. Require fresh evidence and a new click. Add an adopted-backup dispatch regression test.
>
> 2. **P216-C2 — Medium: adoption misses running commands beneath already-uncertain runs.**
>
>    References: update-desk/crates/ud-store/src/run_record.rs:189; update-desk/crates/ud-store/src/run_record.rs:472; update-desk/crates/ud-web/src/pi_runs.rs:319.
>
>    Ordinary recovery now creates the combination “uncertain run, running command.” If the desk stops again before that follower finishes, subsequent adoption ignores the run because `adopt_runs` selects only claimed/running runs. Startup then restarts its follower, potentially issuing stop/cancel traffic from adopted state. This contradicts C2’s stated adoption behavior.
>
>    **Fix:** adoption must mark every remaining running command uncertain, including commands belonging to already-uncertain runs. Extend the test at update-desk/crates/ud-store/tests/run_record.rs:386 with recovery → adoption → startup.
>
> 3. **P216-C3 — Medium: unavailable Pi prevents pending items from expiring.**
>
>    References: update-desk/crates/ud-web/src/pi_runs.rs:461; update-desk/crates/ud-web/src/pi_runs.rs:469; update-desk/crates/ud-web/src/view_updates.rs:450.
>
>    With no usable Pi configuration/key, dispatch returns before reaching `claim_run`, where expiry is enforced. After six hours these items remain pending indefinitely, and the page still says “waiting.” DESIGN’s statement that expiry ends them is therefore false. Restoring Pi later remains execution-safe because `claim_run` rejects expired items.
>
>    **Fix:** settle expired pending items independently of driver availability, before constructing Pi or item transports. Test missing-Pi/key cases across the six-hour boundary and restart.
>
> 4. **P216-C4 — Medium: the pinned known_hosts path is not protected from OpenSSH’s configuration parser.**
>
>    References: update-desk/crates/ud-web/src/pi_runs.rs:192; update-desk/crates/ud-web/src/pi_runs.rs:205; update-desk/crates/ud-adapters/src/transport/ssh.rs:22.
>
>    The new private filename inherits the state directory’s path and is interpolated directly into `UserKnownHostsFile`. OpenSSH parses that option as a whitespace-separated list and performs path expansion. A state directory containing spaces can make SSH read different paths instead of the private file; an existing file at a split path can supply keys outside the snapshot’s pin.
>
>    **Fix:** validate or safely encode the complete path, including expansion-sensitive characters, before returning the pinned transport. Add coverage using the production `DeskHosts` path; the current fake merely records the requested fingerprint.
>
> Non-blocking notes:
>
> - Recovery’s store transaction finishes before dispatch starts. The optional follower markers bypass launch/act, preserve the existing bound, and leave recovered runs requiring an owner decision. The audit changes re-anchor fixtures without changing its rules.
> - A recovered follower’s `StoreError` is only logged at update-desk/crates/ud-web/src/pi_runs.rs:380. Its command can remain running without a follower until another restart. Document this recovery limitation alongside the existing batch store-failure limitation, or supervise retries.
> - Snapshot card/hash construction, existing destination and root-signing gates, Stop’s session/CSRF protection, and the separation/redaction of Pi’s claims and desk verification appear sound apart from the findings above.
> - Resume-after-restart versus Start, and per-item versus batch-wide Stop, remain owner notes—not findings.
> - The reported `AlreadyRunning` flake plausibly comes from another parallel test’s fork temporarily inheriting the instance-lock descriptor before exec. The repository already documents this exact mechanism at update-desk/crates/ud-store/src/durable_tests.rs:10; web restart opens immediately at update-desk/crates/ud-web/tests/common/mod.rs:303. This is a plausible cause, not a reproduced diagnosis.
> - I found no private operational material in the reviewed additions. The tests inspected do not cover the adoption sequences, unavailable-Pi expiry, or production pin-path handling above.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5, through a helper session)

All four findings and both notes are accepted and addressed. This change
also builds owner decision 47's Stop batch, and completes decision 46
for items caught while claimed. DESIGN 14.5 *As built (Part C)*'s C2
subsection and DESIGN 5.7 record each change. The §13 notes on
decisions 46 and 47 are updated. PLAN Task 28 has a *Review P216* entry.

| Finding | Response | Where |
|---|---|---|
| P216-C1 adopted pending clicks can dispatch from stale state | Adoption ends every clicked item not yet taken up as *not started: the desk was restored from a backup* (or *the state directory was adopted*), and quarantines its host-and-account lock, in the same transaction. The adoption plan lists these items before the owner adopts. A new click, on fresh evidence, is then required. | `ud-store/src/run_record.rs`, `ud-store/src/adopt.rs`, `update-desk/src/main.rs`, tests |
| P216-C2 adoption misses running commands beneath already-uncertain runs | Adoption marks every running command uncertain, whatever its run's state, so startup restarts no follower for adopted state. | `ud-store/src/run_record.rs`, tests |
| P216-C3 unavailable Pi prevents pending items from expiring | `expire_pending_clicks` ends items past their 6 hours as *expired, not started*. It runs first on every worker pass and at startup, before checks, Pi or any transport, with or without `--pi-updates`. The batch page shows such an item as expired even before a pass records it. | `ud-store/src/run_record.rs`, `ud-web/src/pi_runs.rs`, `ud-web/src/view_updates.rs`, tests |
| P216-C4 the pinned known_hosts path is not protected from OpenSSH's parser | The pinned path is built and checked with the identity path's refusals plus `~`, and must be absolute; an unsafe path ends that host's items *not started*, and nothing is written or sent. In addition, as a coordinator's call, `serve` refuses to start, with or without `--pi-updates`, when its `--state` path contains characters OpenSSH would misread, since the desk's other SSH files live there too. | `ud-adapters/src/transport/ssh.rs`, `ud-web/src/pi_runs.rs`, `update-desk/src/main.rs`, tests |
| Note: a recovered follower's store failure is only logged | The restarted follower retries up to five times with a doubling backoff while its command is still running, then marks the command uncertain if the store allows. | `ud-web/src/pi_runs.rs` |
| Note: the `AlreadyRunning` flake | The web tests' restart retries `Store::open` briefly while the lock is still held. | `ud-web/tests/common/mod.rs` |
| Other notes (recovery ordering, follower markers, snapshot construction, Stop, the claim's separation) | No change. | — |

### Owner decisions 46 and 47

- **Decision 47, Stop batch.** `POST /batches/{id}/stop` sits behind the session and CSRF guard. In one transaction it stops any claimed or running item through the same path as the per-item Stop, with the command grace, and ends every item not yet started as *not started: stopped by the owner*. Both the claim and the Stop take the store's write lock, so an item being claimed is either cancelled before its claim or stopped as running, never both and never missed. It answers 409 when nothing is running or pending.
- **Decision 46, items caught while claimed (designer's call, the coordinator's).** An item a crash caught while claimed, with only read-only pre-start reads and no ledger command, now resumes. At restart, recovery releases its lock and leaves it claimed, and the next claim retakes it under the same run id, running every pre-start check again within its 6 hours. The record never moves backwards, and the database's one-run-per-item rule stays. A claimed run with a stored Stop ends *not started*; a running run is never resumed and still needs a decision.

### Notes

- **Designer's calls:**
  - the C1 quarantine covers the host-and-account lock, the only resource a claim waits on;
  - an unsafe state path refuses rather than falling back to another file name;
  - the follower's retry count and backoff;
  - Stop batch records an already-expired pending item as expired.
- **Tests:** eleven tests were added:
  - adoption retiring clicked items, and an adopted backup never dispatching a pending click;
  - recovery, then adoption, then start;
  - pending clicks expiring without Pi or a key, across the boundary and a restart;
  - Stop batch with one item running and two pending, and racing a claim;
  - refusal without CSRF and when nothing is left;
  - the pinned path's refusals;
  - the unsafe state path refusing start in both modes;
  - a run caught claimed resuming under its own id, while one with an admitted command needs a decision.

### Verification

The helper ran fmt, clippy and the privacy scan; all were clean. Opus 5.5 reran on the build host:
- fmt clean;
- `cargo test --locked --workspace --no-fail-fast`: 2148 passed, 0 failed, 15 ignored (13 environment-gated tests and the two real-Pi tests deferred to the VM stage);
- all 310 root-ns tests passed.

A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
