# GPT-6 Astra review P229: Task 28, fixes for review P228

- **Review:** GPT-6 Astra, round P229 (2026-11-08), in its own worktree,
  of `git diff 64fbaf2..d28db34`: the answer to P228, made by Opus 5.5
  through a helper session.
  - Each signed `act` is recorded with its expiry before it is sent.
  - A quarantine is lifted only when every recorded `act` is closed by
    a sealed answer, or dead by an expiry fallback.
  - Code read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with three findings and
  non-blocking notes. P229-C1 and C2 are high; C3 is medium. No private
  operational material was found.
- **Responses:** Opus 5.5, through a helper session, in the commit that
  adds this file. The coordinator directed a structural answer: no root
  action starts on a single frame.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`d28db34`.

---

## Part 1 — Review text (P229)

> **CHANGES REQUIRED**
>
> P228-C1 is not fully closed. Recording before send and transactional lift checks address the original path, but three recovery gaps remain. References below are into `d28db34`.
>
> 1. **P229-C1 — High: elapsed expiry can release quarantine while the root unit still runs.**
>
>    `outstanding_in` drops every request after expiry plus 20 minutes, regardless of its actual state (update-desk/crates/ud-store/src/runs.rs:494). Reconciliation uses that filtered list, so an attempt after the deadline does not even ask for status (update-desk/crates/ud-exec/src/dispatch.rs:551).
>
>    **Concrete route:** on a host configured with `DefaultTimeoutStopSec=1h`, an interceptor submits its retained `act` shortly before expiry. An installation child that handles or ignores SIGTERM continues during systemd’s stop period. The wrapper specifies `RuntimeMaxSec=900` and `KillMode=control-group`, but no `TimeoutStopSec` (update-desk/crates/ud-root/src/systemd.rs:77). At expiry plus 20 minutes, the store permits lifting while that child remains alive. This needs neither clock manipulation nor a timing race.
>
>    `RuntimeMaxSec` initiates termination; it does not guarantee immediate death. The assumed 90-second stop timeout is configurable. DESIGN 14.4’s existing terminal-status rule checks that the unit is gone; this fallback bypasses that evidence.
>
>    **Required change:** do not treat expiry alone as proof that an already-started request ended. Establish and enforce the complete lifetime bound before relying on it, or retain quarantine until authenticated terminal evidence. Cover a request still running at the fallback deadline and a nondefault stop timeout.
>
> 2. **P229-C2 — High: restoring a snapshot can reproduce the original withheld-frame release.**
>
>    **Concrete route:** take a backup containing an already-clicked item before its command is admitted. The original desk subsequently signs a mutating `act`; the interceptor retains it without submitting it. Stop the original desk, restore the backup, and adopt it. No installer is running, so the owner can truthfully satisfy the existing adoption confirmation.
>
>    Adoption quarantines the known item’s resource, but the restored ledger has no signing. The lift checks only commands present in that ledger (update-desk/crates/ud-store/src/runs.rs:463, update-desk/crates/ud-store/src/exec.rs:1147). It therefore releases the adoption quarantine immediately. Before the retained frame expires, the interceptor submits it and starts the root operation.
>
>    The new documented limitation (update-desk/docs/DESIGN.md:6765) does not close this route. DESIGN 5.7 already accounts for stale snapshots of **known items**; its separate residual concerns batches approved after the backup (update-desk/docs/DESIGN.md:2901). Stopping the old desk and inspecting current processes cannot revoke retained authorizations.
>
>    **Required change:** adoption recovery must invalidate outstanding old authorizations or enforce a sound recovery barrier before lifting these holds. Add the backup-before-signing, restore, lift, and retained-frame submission case.
>
> 3. **P229-C3 — Medium: migration trusts historical `refused` results that did not establish closure.**
>
>    Migration 0039 backfills every existing root command with a nonexpiring signing (update-desk/crates/ud-store/src/migrations/0039_signed_acts.sql:46). However, `outstanding_in` skips any finished `refused` result before considering that expiry (update-desk/crates/ud-store/src/runs.rs:448, update-desk/crates/ud-store/src/runs.rs:476).
>
>    **Concrete route:** a pre-P227 schema-38 installation records the known double-submit `reused` refusal while the first invocation runs. The desk stops before its run concludes. Upgrade to this revision: recovery quarantines the interrupted run, but the migrated `refused` command is excluded from reconciliation and the lift succeeds without proving it terminal.
>
>    **Required change:** distinguish migrated records from results produced under the corrected follower semantics. Historical `refused` must require authenticated reconciliation; the nonexpiring backfill alone does not provide that protection.
>
> Non-blocking notes:
>
> - I found no production path returning a mutating run frame before its signing record commits. Repeated tool calls reuse ledger results; restart followers send status/cancel rather than another `act`.
> - The append-only triggers and the lift’s generation/advisory transaction boundaries appear sound.
> - Checker requests do not install packages or start/restart application services. “Read-only” is imprecise: scheduled `apt-keep` downloads and maintains stored package files.
> - I found no additional release bypass through ordinary run completion, Stop, restart recovery, six-hour click expiry, or the older executor, apart from the findings above.
> - No private operational material was found in the diff. Test implementations were inspected, not executed.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5, through a helper session)

Rounds P227 to P229 each found another way an interceptor in the host account's shell could make a signed `act` start after the desk stopped expecting it. A signed `act` that left the desk was an authorisation the desk could not take back for 15 minutes. This round removes that: **no root action starts on a single frame.**

### The two-step start

- **`act` only claims.** The wrapper checks the request and claims the id (`O_CREAT|O_EXCL`). It stores the `act` and a *claimed* record with a fresh 128-bit claim nonce from the OS random source, all synced, and answers a sealed *claimed* with the nonce. Nothing is launched.
- **`go` starts.** It is a second signed message with its own 15-minute expiry, and it never creates a request file. Under the request file's lock it requires *claimed* with a matching nonce (compared in constant time), run and item. It checks the stored `act`'s executables again, then writes *launching*, runs `systemd-run`, and writes *started*. A `go` for an unknown id, a wrong nonce, a second `go`, or a `go` after `cancel` each get a sealed refusal or *cancelled before start*.
- **The desk sends exactly one `go`,** only after a sealed *claimed* for its own live request, and records it with its expiry in the transaction that signs it (`signed_gos`, migration 0040). A claim that is never sent a `go` stays inert: `status` reports *claimed*, and `cancel` makes it *cancelled before start*. A restarted follower never sends a `go`.
- **Confirmed before building:** the wrapper's step from *claimed* to *launching* was already a lock-protected, durable state write, so the gate sits between two existing states.

| Finding | Response | Where |
|---|---|---|
| P229-C1 elapsed expiry can release quarantine while the root unit still runs | The expiry fallback (`ACT_DEAD_AFTER_EXPIRY`) is deleted. *Outstanding* now means a `go` the desk sent, or a migrated single-phase `act`, with no sealed terminal evidence. The lift asks the host about every outstanding request and never filters by expiry. The transient unit also gets `TimeoutStopSec=90` and `SendSIGKILL=yes`, but no release rule depends on them. A host that never answers about a request it was sent a `go` for keeps that quarantine. | `ud-store/src/runs.rs`, `ud-exec/src/dispatch.rs`, `ud-root/src/systemd.rs`, DESIGN 14.4 *As built (PLAN Task 28 review P229)* |
| P229-C2 restoring a snapshot can reproduce the original withheld-frame release | **Closed for a kept `act`:** after a restore and a lift it is claimed and inert, because the restored desk never sends its `go`. **Left as a documented limit:** a `go` the old desk signed after the backup, kept by the interceptor. The restored ledger has no record of it, so it can start within its 15 minutes after a lift. An adoption window (no lift for 20 minutes after an adoption) was built and then removed: it bounded the case only by time and made every recovery wait. The limit will be closed by owner decision 48 (PLAN Task 28b), which keeps Pi's commands off the desk's control account, so no interceptor can sit on that channel. | DESIGN 14.4 *As built (PLAN Task 28 review P229)*, DESIGN 5.7 |
| P229-C3 migration trusts historical `refused` results that did not establish closure | Migration 0040 marks every `act` signed before it as single-phase (`single_phase_acts`, insertable only by the migration). Such a row closes only through a sealed closure recorded since, or a finished `not_signed` (nothing was sent). A finished `refused` or `ended` never closes it, and nothing expires it. No installation exists before this revision, but the rule holds regardless. | `ud-store/src/migrations/0040_two_phase.sql`, `ud-store/src/runs.rs` |

### Designer's calls

- **A lost *claimed* answer:** a sealed `status` of a claimed request carries the nonce, so the desk can still send its one `go`. Only the desk signs an `act`, so the claim can only be its own. P227's rule stands: a command is "not run" only after a sealed *cancelled before start*.
- **A `go` the run gate refuses to sign** finishes the command `not_signed`, and the claim stays inert.
- **The checker's wrapper calls are two-step too** (`act`, `go`, `status`). A lost `go` gets one best-effort `cancel`, and the fact is unavailable. Astra's note is taken: DESIGN now says that `apt-plan` and a scheduled `apt-keep` download package files, rather than calling them read-only.
- **Bounds:** each root action takes two round trips, each within the call timeout and the command's single bound. Each message has its own 15-minute expiry, counted from its own signing.
- **Old wrapper:** the trusted release hash is taken from the release wrapper's bytes when the desk starts. The new bytes replace it, so every host is asked to run the install command again. An old wrapper refuses a `go`, unsealed, which gives the desk no usable answer.

### Owner decision 48

Recorded in DESIGN 13 and REQUIREMENTS, with PLAN Task 28b. Pi still performs the update. On each host, its own shell commands for system items will run as a separate account. The desk's control account gets a root-owned home and a shell that reads no startup files, and Pi never runs anything as it. Once that exists, withholding and replay on the control channel leave the threat model.

### Tests

- **Real wrapper (root-ns):**
  - `an_act_only_claims_and_only_its_go_starts_the_unit`;
  - `a_go_after_cancel_reports_cancelled_before_start`;
  - `a_go_for_an_unknown_or_unrecorded_claim_is_refused`;
  - `a_go_checks_the_executables_again`;
  - the sealing test covers `go` refusals, the unit's new properties are checked, and the concurrency test sees one claim, one `go` and one unit.
- **Store:**
  - `a_signed_go_keeps_the_quarantine_until_closed_whatever_its_expiry` (C1);
  - `only_a_signed_go_without_terminal_evidence_is_outstanding`;
  - `migration_0040_marks_single_phase_acts_closed_only_by_a_sealed_answer` (C3).
- **Follower and run:**
  - `a_root_command_is_started_by_its_go_after_a_sealed_claim`;
  - `a_lost_claimed_answer_still_starts_and_a_lost_go_is_cancelled`;
  - `a_refused_go_is_followed_like_a_refused_act`;
  - `a_genuine_refusal_of_a_repeated_act_never_starts_it`;
  - `a_double_submitted_act_never_starts_and_the_run_goes_on`.
- **Web dispatch:**
  - `a_withheld_act_is_claimed_and_inert_after_the_quarantine_is_lifted`;
  - `a_withheld_go_holds_the_quarantine_until_a_sealed_cancel` (P228's route);
  - `a_kept_act_from_before_a_restore_is_claimed_and_inert` (C2);
  - `a_release_waits_for_a_running_request_and_takes_an_ended_one` (C1, six hours past every deadline).
- **Checker:** `a_lost_check_go_is_cancelled_and_the_fact_unavailable`.

### Notes

- **Visible changes:**
  - every host runs the install command again, because the wrapper's bytes changed;
  - every root action takes two round trips;
  - a quarantine with a `go` the host never answers for is held indefinitely. There is no release for a host that is gone for good; that is left for the owner with Task 29's panel.
- Astra's other non-blocking notes needed no change.
- Verification, rerun by the coordinator on the build host:
  - `cargo test --locked --workspace --no-fail-fast`: 2278 passed, 0 failed, 19 ignored; all 319 root-ns tests passed;
  - fmt, workspace clippy (all targets) and `ud-root` clippy with and without hooks pass;
  - the release builds and both marker scans pass for `ud-root` and `ud-xfer`.
