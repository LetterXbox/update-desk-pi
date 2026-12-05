# GPT-6 Astra review P232: Task 28, fixes for review P231

- **Review:** GPT-6 Astra, round P232 (2026-11-09), in its own worktree,
  of `git diff 8036bd2..0081269`: the answer to P231, made by Opus 5.5
  through a helper session.
  - The checker carries its query's absolute deadline through signing.
  - The expiry check before a send runs after the last store refresh.
  - Code read only; the reviewer did not compile or run the tests.
- **Verdict:** **accepted**, with no findings and non-blocking notes. No
  private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`0081269`.

---

## Part 1 — Review text (P232)

> **ACCEPTED**
>
> No blocking findings in `8036bd2..0081269`. P231-C1 and P231-C2 are closed.
>
> - **Checker:** the absolute deadline is captured before signing on the same clock the application signer uses. Waiting for the signing transaction cannot extend it; the transaction applies the minimum lifetime, and the post-signing clock check prevents sending an expired `go`. Deadline refusals attempt cancellation and yield no fact. See update-desk/crates/ud-adapters/src/checker_root.rs:130 and update-desk/crates/ud-web/src/request_keys.rs:202.
> - **Follower:** expiry is checked inside the final call, after refresh. `Sent::Late` leaves the recorded `go` outstanding and follows cancellation. The call’s subsequent refresh and bound check still give `Call::Past` precedence, producing uncertainty rather than accepting a late result. See update-desk/crates/ud-exec/src/commands/bound.rs:286, update-desk/crates/ud-exec/src/commands/bound.rs:350, and update-desk/crates/ud-exec/src/commands/follow.rs:557.
> - **Sweep:** I found no additional captured-duration or stale-clock route in production `go` signing or sending. No new unsealed root-outcome acceptance, store/state-machine regression, or private operational material was found.
>
> Non-blocking notes:
>
> - The historical P230-C1 paragraph still names the removed `CheckMessage::Go::within` field at update-desk/docs/DESIGN.md:7035. Marking it superseded would avoid conflicting descriptions.
> - “Every refused case” has the existing stale-scope exception: acquisition stops without further signing, including cancellation. A refused `go` leaves the claim inert, and acquisition discards its newly acquired facts.
> - Withholding, delayed delivery, replay across restore, and withheld checker cancellation remain accepted residuals for Task 28b coverage.
> - The added tests cover the two concrete routes and successful/unsuccessful cancellation. Their source was inspected; reported test results were not independently executed.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5)

No findings. P231-C1 and C2 are closed. With this review, the two-step start and its deadline rule (reviews P229 to P231) are closed.

| Note | Response |
|---|---|
| The P230-C1 paragraph still names the removed `CheckMessage::Go::within` | Marked superseded in DESIGN 14.4, naming `CheckMessage::Go::not_after` and the computation inside the signing transaction. |
| "Every refused case" has the stale-scope exception | Taken as stated: a scheduled check with a stale scope stops without further signing, including the `cancel`. Its claim stays inert, because no `go` is sent, and the newly acquired facts are discarded. No change. |
| Control-channel residuals | They stay with PLAN Task 28b, whose tests are to cover them. |
| Tests inspected, not run | The coordinator's run on the build host for `0081269`: 2283 passed, 0 failed, 19 ignored; all 320 root-ns tests passed. |

PLAN Task 28 has a *Review P232* entry. Only documentation changes in this commit.
