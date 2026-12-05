# GPT-6 Astra review P231: Task 28, fixes for review P230

- **Review:** GPT-6 Astra, round P231 (2026-11-08), in its own worktree,
  of `git diff af83d28..8036bd2`: the answer to P230, made by Opus 5.5
  through a helper session.
  - A `go`'s signed expiry is capped at its command's deadline, with a
    least life of 10 s.
  - The follower, the run gate and the sender each refuse a late `go`.
  - Code read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with two findings and non-blocking
  notes. P231-C1 and C2 are medium. No private operational material was
  found.
- **Responses:** Opus 5.5, through a helper session, in the commit that
  adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`8036bd2`.

---

## Part 1 — Review text (P231)

> **CHANGES REQUIRED**
>
> P230’s original late-claim route is closed, but two blocking-wait paths still violate the deadline rule. References below are into `8036bd2`.
>
> 1. **P231-C1 — Medium: the checker extends its deadline by time spent waiting to sign.**
>
>    `query` captures the remaining duration before invoking the signer (update-desk/crates/ud-adapters/src/checker_root.rs:132). The application then waits for the signing transaction and reads a fresh clock (update-desk/crates/ud-web/src/request_keys.rs:202). `sign_check_message` adds the **old remaining duration** to that **new time** (update-desk/crates/ud-adapters/src/checker_root.rs:58).
>
>    **Concrete route:** with 12 seconds remaining, the checker captures `within = 12s`; signing waits 15 seconds for the store. It then signs a fresh 12-second `go`, three seconds after the query deadline, expiring 15 seconds beyond it. The query sends it immediately without checking `until` again. An aligned host accepts it. Every signing wait extends the intended expiry; this is stale-duration arithmetic, not a control-channel replay or scheduling race.
>
>    **Required change:** carry the original deadline through signing, recompute remaining time inside the transaction, and recheck before sending. Add deterministic coverage for a signing wait crossing the deadline and the 10-second minimum, asserting no `go` is sent and cancellation is attempted.
>
> 2. **P231-C2 — Medium: the send-time expiry check precedes another blocking store refresh.**
>
>    `Recovery::send` checks expiry at update-desk/crates/ud-exec/src/commands/bound.rs:347, then enters `call`. Before invoking the transport, `call` executes `refresh` and checks only the recovery bound (update-desk/crates/ud-exec/src/commands/bound.rs:291). Those store reads can wait on the connection mutex (update-desk/crates/ud-store/src/lib.rs:632).
>
>    **Concrete route:** a recorded `go` passes the expiry check two seconds before its deadline. The subsequent refresh waits five seconds behind a store operation. Recovery grace remains, so `call` sends the expired `go` three seconds after the deadline instead of returning `Sent::Late`. A trusted host ten seconds behind can accept it immediately. No interception or delayed control-channel delivery is needed.
>
>    **Required change:** check the message’s expiry inside the final call, after its blocking refresh and immediately before invoking transport. Add deterministic coverage asserting zero transport calls and retention of the recorded `go` as outstanding until sealed cancellation.
>
> **Non-blocking notes**
>
> - The protocol restriction is sound: only `go` permits a positive lifetime below 900 seconds; no kind permits more than 900 seconds. A short-lived `act` fails decoding before claiming.
> - The run signer reads its clock inside the transaction. Late claims, `PastDeadline`, and gate refusals leave no executable authorization. Where `Sent::Late` is reached, the recorded `go` remains outstanding and follows cancellation. I found no new unsealed root-outcome acceptance or additional quarantine-release defect.
> - Avoiding a fixed 150-second margin is justified for 120-second verification windows. The stated behind-clock allowance is accurate under the assumed offset/drift bounds. Cancellation occurs when the follower regains control, rather than necessarily at the exact deadline; an ahead-clock host can also refuse short-window reads early.
> - Withholding, delayed delivery, replay across restore, and withholding a checker’s cancellation remain accepted residuals for Task 28b coverage. They are not findings here.
> - No private operational material was found in the diff. Test code was inspected, not executed.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5, through a helper session)

Both findings were a clock read followed by a blocking wait before a signature or a send. Each check now reads the clock after the last wait.

| Finding | Response | Where |
|---|---|---|
| P231-C1 the checker extends its deadline by time spent waiting to sign | `CheckMessage::Go` carries the query's absolute deadline (`not_after`), taken when the query starts on the signer's own clock (`CheckSigner::now`; the application supplies its clock), instead of a remaining duration. `sign_go` applies the 15-minute cap and the 10 s least life with the clock it reads inside the signing transaction. After signing, the query reads the clock again and sends nothing past the `go`'s expiry. In every refused case it sends a best-effort `cancel`, and the fact is unavailable. | `ud-adapters/src/checker_root.rs`, `ud-web/src/request_keys.rs` |
| P231-C2 the send-time expiry check precedes another blocking store refresh | The expiry check moved inside the final call's closure. It runs after the call's refresh and bound check, reads the clock afresh, and comes immediately before `send_within`. An expired `go` returns `Sent::Late` and never reaches the transport. The earlier check, before the refresh, is removed. | `ud-exec/src/commands/bound.rs` (`Recovery::send`) |

### The sweep

The helper looked for the same pattern elsewhere and found none:
- the run signer already reads its clock inside the `under_current_run` transaction, where the gate's deadline rule applies;
- the follower's `go_in_time` check on a claim is only an early exit; the binding checks are in the transaction and the final call;
- the checker's `cancel` and status polls carry a full 15-minute life and cannot start anything;
- lift reconciliation, the capability probe and the pre-start check send only `status` and `cancel`.

DESIGN 14.4 has *As built (PLAN Task 28 review P231)*, which lists the sweep.

### Tests

- **Checker:** `a_wait_to_sign_never_stretches_a_check_go_past_its_bound`. With 12 s of the bound left, no `go` is sent and a `cancel` follows in three cases: a 15 s wait to sign, past the bound; a 5 s wait, which leaves less than the least life; and a 15 s wait after signing. With no wait, the `go` is sent.
- **Follower:** `a_go_whose_send_waits_past_its_deadline_is_never_sent`. The clock passes the deadline inside the send call's refresh. The transport gets no `go`, and the `go` stays recorded. When the `cancel` is answered, the command ends *cancelled before start* and nothing is outstanding. When it is not, the command is uncertain and the `go` stays outstanding.

### Notes

- Astra's wording notes are taken. DESIGN's P230-C1 residual now says the follower cancels when it next has control, not at the exact deadline, and that a host whose clock runs ahead can refuse a short-lived `go` early.
- The other non-blocking notes needed no change. The residuals Astra confirmed stay with PLAN Task 28b.
- The wrapper is unchanged (`ud-root`, `ud-root-proto` and `ud-xfer` are untouched), so hosts need not run the install command again for this change.
- Verification, rerun by the coordinator on the build host:
  - `cargo test --locked --workspace --no-fail-fast`: 2283 passed, 0 failed, 19 ignored; all 320 root-ns tests passed;
  - fmt, workspace clippy (all targets) and `ud-root` clippy with and without hooks pass.
