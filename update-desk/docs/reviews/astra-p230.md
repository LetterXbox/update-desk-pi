# GPT-6 Astra review P230: Task 28, fixes for review P229

- **Review:** GPT-6 Astra, round P230 (2026-11-08), in its own worktree,
  of `git diff d28db34..af83d28`: the answer to P229, made by Opus 5.5
  through a helper session.
  - No root action starts on a single frame: an `act` only claims, and a
    second signed `go` starts it.
  - The expiry fallback is deleted, and owner decision 48 is recorded.
  - Code read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with one finding and non-blocking
  notes. P230-C1 is medium. No private operational material was found.
- **Responses:** Opus 5.5, through a helper session, in the commit that
  adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`af83d28`.

---

## Part 1 — Review text (P230)

> **CHANGES REQUIRED**
>
> P229-C1 and C3 are closed. P229-C2 is closed for a retained `act`, within the stated boundary. One new defect remains. References are into `af83d28`.
>
> 1. **P230-C1 — Medium: a late sealed claim can start an action after its command deadline.**
>
>    **Concrete route:** an `act` claims successfully, but its reply is lost during a connection failure. Subsequent polls fail until a `status` starts at 14:30 and returns a sealed `claimed` at 15:30. The command’s deadline was 15:00.
>
>    The follower checks the deadline **before** that call, then uses the unchanged `stop` value to authorize `go` after the reply (update-desk/crates/ud-exec/src/commands/follow.rs:715, update-desk/crates/ud-exec/src/commands/follow.rs:769). `Recovery` permits calls throughout the additional recovery grace (update-desk/crates/ud-exec/src/commands/bound.rs:246), and the `go` signing gate checks state, Stop and previous signings, but not `deadline_at` (update-desk/crates/ud-adapters/src/root.rs:963).
>
>    Consequently, the desk freshly signs and sends `go`, starts the root action, then attempts cancellation on its next iteration. An inert claim becomes a potentially partially executed package operation after its execution deadline. This requires ordinary connection failure and recovery, without interception, replay or a narrow scheduling race.
>
>    **Required change:** enforce the command deadline when authorizing `go`, including after receiving the claim and after waiting for the signing transaction. Once expired, follow the cancellation path. Add deterministic coverage where a sealed claim returns after `deadline_at` but before `recover_by`, asserting no `go` is signed or sent.
>
> Non-blocking notes:
>
> - The wrapper’s lock/re-read ordering, nonce generation and comparison, executable re-check, durable state writes, and cancellation of claims appear sound. Failure after `launching` remains potentially executed. Disclosing the nonce through sealed `status` does not grant signing authority.
> - Record-before-send and the unique signing records enforce at most one `go`; restarted followers send none. Migration 0040 prevents historical `refused` results from closing single-phase requests. Release and lift retain outstanding requests without an expiry fallback.
> - Checker calls require a sealed claim and attempt cancellation after a lost `go`. I found no additional unsealed root-outcome acceptance.
> - Retained `go` across restore, delayed control-channel delivery, and withholding both a checker’s `go` and its cancellation remain accepted residuals for Task 28b coverage. The unreachable-host indefinite hold remains the documented Task 29 product question.
> - No private operational material was found in the diff. Test implementations were inspected, not executed.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5, through a helper session)

| Finding | Response | Where |
|---|---|---|
| P230-C1 a late sealed claim can start an action after its command deadline | A `go` now expires no later than its command's deadline, so the host's own clock check refuses a late one. No `go` is signed with less than 10 s left. The follower reads the clock again when a claim arrives and cancels instead of signing when it is too late. The run gate, inside the signing transaction, refuses a `go` that would outlive the ledger's `deadline_at` or live less than 10 s, whatever the caller asked. `Recovery::send` sends nothing past a message's own expiry. | `ud-adapters/src/root.rs` (`go_expiry`, `sign_go`, `go_within_deadline`), `ud-exec/src/commands/follow.rs`, `ud-exec/src/commands/bound.rs`, `ud-root-proto/src/message.rs`, DESIGN 14.4 *As built (PLAN Task 28 review P230-C1)* |

### Designer's calls

- **Both options, not one.** The `go`'s signed expiry is `min(now + 900 s, deadline)`, and a least life of 10 s (`GO_MIN_LIFETIME_SECS`) applies as well. The message format changed in one place: only a `go` may be signed with a life shorter than 900 s. Every other kind keeps exactly 900 s, and a short-lived `act` is refused `bad_lifetime` without claiming anything.
- **No margin for host clock skew.** A cap 150 s before the deadline was tried first. It would have stopped every verification root read from starting, because those reads have 2-minute windows. **Residual, stated in DESIGN:** on a host whose clock is behind the desk's by up to 2 minutes 30 s, a `go` delayed in flight can still be accepted that long after the deadline, and `systemd-run` may take up to its 60 s bound after the check. The follower cancels such a request at the deadline (*stopped after start*), and it stays outstanding until a sealed answer.
- **The checker:** each query's `go` is signed for what is left of the query's own 900 s bound (`CheckMessage::Go::within`). With too little left, the claim gets a best-effort `cancel` and the fact is unavailable.

### Tests

- **Follower:** `a_claim_that_arrives_after_the_deadline_is_cancelled_never_started`. A sealed *claimed* returns after `deadline_at` but before `recover_by`, and in a second case 5 s before the deadline. No `go` is signed or sent, `signed_gos` has no row, the command ends `cancelled_before_start`, and nothing is outstanding.
- **Run gate:** the existing test is extended. A `go` past `deadline_at` is refused, the signed expiry is capped, a full 15-minute `go` is refused by the gate's own rule, one with too little left gets `PastDeadline`, and none is recorded.
- **Real wrapper (root-ns):** `a_go_past_its_capped_expiry_is_refused_by_the_host`. A short-lived `go` is taken while it lives and refused `expired` afterwards; the request stays *claimed*, and `cancel` makes it *cancelled before start*. A short-lived `act` is refused `bad_lifetime` and claims nothing.
- **Protocol:** `only_a_go_may_expire_early`.

### Notes

- **Visible change:** every host runs the install command again, because the wrapper's bytes changed.
- Astra's non-blocking notes needed no change. The residuals it confirmed (a `go` kept across a restore, delayed control-channel delivery, and withholding both a checker's `go` and its cancel) stay with PLAN Task 28b. The indefinite hold for an unreachable host stays with Task 29.
- Verification, rerun by the coordinator on the build host:
  - `cargo test --locked --workspace --no-fail-fast`: 2281 passed, 0 failed, 19 ignored; all 320 root-ns tests passed;
  - fmt, workspace clippy (all targets) and `ud-root` clippy with and without hooks pass;
  - the release builds and both marker scans pass for `ud-root` and `ud-xfer`.
