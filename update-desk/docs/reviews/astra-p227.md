# GPT-6 Astra review P227: Task 28, fixes for review P226

- **Review:** GPT-6 Astra, round P227 (2026-11-08), in its own worktree,
  of `git diff bd49852..171ac58`: the answer to P226, made by Opus 5.5
  through a helper session. It covers two changes. Every root-wrapper reply to
  an authenticated message is sealed for that message, and an
  unverifiable reply is no answer. A new read-only wrapper verb,
  `deb-installed`, gives the root evidence an apt item's *updated*,
  *already up to date* and restore confirmation now need. Code read only;
  the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with one finding (P227-C1, high) and
  non-blocking notes. No cryptographic defect and no private operational
  material was found.
- **Responses:** Opus 5.5, through a helper session, in the commit that
  adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`171ac58`.

---

## Part 1 — Review text (P227)

> **CHANGES REQUIRED**
>
> 1. **P227-C1 — High: a genuine signed `reused` refusal can hide an executing root command.**
>
>    **Concrete route:** the account’s shell interceptor submits the desk’s exact signed `act` twice. The first invocation starts the root unit. The second returns `Refusal::Reused` at update-desk/crates/ud-root/src/lib.rs:365, sealed for the **same message**. The interceptor suppresses the first answer and forwards the second. This requires neither the request key nor a timing race.
>
>    The reply passes authentication and becomes `ClientError::Refused` at update-desk/crates/ud-adapters/src/root.rs:1728. The follower then treats it as “nothing ran” and finishes the command without asking `status` at update-desk/crates/ud-exec/src/commands/follow.rs:126. The new wrapper test explicitly demonstrates that a repeated, already-started `act` produces this valid sealed refusal: update-desk/crates/ud-root/tests/root_ns.rs:960.
>
>    Consequently, the desk can proceed while that root command remains active, without following or cancelling it. For example, after a successful package upgrade, an intercepted additional `apt-refresh` can remain fetching while genuine version and health reads pass; the run can conclude **updated** and release its lock while the refresh continues. Its command was incorrectly recorded as finished.
>
>    **Required change:** reconcile `reused` through authenticated `status`, preserving uncertainty and quarantine until execution is resolved. Audit other signed `act` refusals for the same mistaken inference, including errors after submission. Add a regression that submits the same frame twice and forwards only the second, genuinely sealed answer. The seal establishes authenticity; a refusal of one invocation does not establish that the request never ran.
>
> Non-blocking notes:
>
> - The original Docker body-rewrite route is blocked. I found no cryptographic defect in the HMAC derivation, domain separation, canonicalisation or constant-time comparison. Different message HMACs produce different reply keys; the documented identical-message residual remains.
> - Unsealed refusals and altered or incomplete signed bodies do not supply evidence. Transport exit codes and stderr do not authorize root conclusions.
> - `deb-installed` uses validated package names, fixed arguments, bounded capture and a timeout. Multiple architecture lines fail closed. Apt verification and restore confirmation require its root evidence; pre-start mismatches stop before backup or Pi work. Root-prefix npm items cannot obtain an automatic version conclusion.
> - The account-evidence limitation is explicitly documented and deferred. I found no additional blocking defect or private operational material in the reviewed diff. Reported test results were not independently executed.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5, through a helper session)

| Finding | Response | Where |
|---|---|---|
| P227-C1 a genuine signed `reused` refusal can hide an executing root command | **No refusal of an `act` counts as "not run" any more** (**designer's call**). The follower handles a sealed refusal of an `act` like a lost answer: it keeps the refusal code and asks `status`. If `status` says *unknown*, it sends `cancel`. Only *cancelled before start* proves the request never ran: that `cancel` creates the request file, so any later copy of the message gets `reused`. Only then does the command finish *refused*, with the original code. A running request is followed to its end, or cancelled at its deadline (*stopped after start*). Anything else makes the request *uncertain*, with the run and the lock quarantined. The run waits on the follower, so the item does not move on while the request might be running. DESIGN 14.4's rule that only *cancelled before start* means the action did not run now covers refusals too, with no exception. | `ud-exec/src/commands/follow.rs`, DESIGN 14.4 *As built (PLAN Task 28 review P227-C1)* |

### Why every refusal is in scope

- `reused` itself admits that an earlier invocation claimed the id.
- `expired`, `from_future`, `insecure_path`, `host_id_unusable`, `io`, and the key, executable and directory checks depend on time or on the host. An earlier invocation of the same bytes can have passed them and run.
- Refusals after the claim (`bad_state`, or `io` from a state write that failed after `systemd-run`) come after the id was claimed, and possibly after the unit was submitted.
- Refusals that depend on the message alone are the same every time, but separating them by code would make the code a proof, for no gain.
- A deterministic refusal plus a `status` of *unknown* was rejected as the rule: *unknown* proves nothing while an interceptor may still hold the frame and submit it within its 15 minutes.

### `status`, `cancel` and other callers

- `status` of a never-claimed id answers *unknown*, sealed, and creates nothing.
- A `cancel` answer reports the state it leaves, which reflects every earlier invocation, so forwarding a later copy hides nothing.
- Refusals of `status` and `cancel` already made the command uncertain.
- No other caller concluded "not run" from a refusal: not the checker's read-only wrapper reads, the backup reconciliation, the capability probe or the pre-start check.
- Two older DESIGN statements that a wrapper refusal meant "nothing ran" were corrected: in 14.5 Part A's *Root commands*, and in the P226-C1 block.

### Tests

- `a_genuine_refusal_of_a_repeated_act_is_followed_not_finished` (`commands.rs`): an interceptor runs the frame and forwards only a second invocation's genuine sealed `reused` (or `expired`). The command is followed to its end, or stopped after start, and is never *refused*.
- `a_genuine_refusal_of_an_unclaimed_act_ends_refused_after_cancel`: an `insecure_path` refusal, then `status` *unknown*, then `cancel` *cancelled before start*, so the command ends *refused* with its code.
- `a_double_submitted_act_is_followed_before_the_run_goes_on` (`run.rs`): Pi's `apt-refresh` runs behind a forwarded sealed `reused`. It is cancelled before Pi's next call, and nothing of it still runs when the run ends.
- `a_refused_repeat_of_a_started_act_is_resolved_by_status_and_cancel` (root-ns, real wrapper): the same frame twice starts one unit and gives a sealed `reused`. `status` reports it running, and `cancel` never reports *cancelled before start*. For a never-claimed id, `status` says *unknown*, `cancel` says *cancelled before start*, and a later `act` gets `reused` with no unit started.
- `late_root_refusal_is_uncertain` changed. A refusal returned just before the time bound used to finish *refused*. It is now followed by a `cancel`, which that fake wrapper also refuses, so the command ends *uncertain*.

### Notes

- **Visible behaviour change:** a genuine wrapper refusal of an `act` now costs a `status` and a `cancel` before it finishes *refused*. A refusal too late for both to fit in the command's time bound ends *uncertain*.
- Astra's non-blocking notes needed no change. The account-evidence limit remains the first item of Part B2d.
- Verification, rerun by the coordinator on the build host:
  - `cargo test --locked --workspace --no-fail-fast`: 2263 passed, 0 failed, 19 ignored; all 315 root-ns tests passed.
  - fmt, workspace clippy (all targets) and `ud-root` clippy with and without hooks pass.
  - The release builds and both marker scans pass.
  - No public API changed, and the wrapper is unchanged.
