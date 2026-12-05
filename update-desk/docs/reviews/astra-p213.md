# GPT-6 Astra review P213: Task 28 Part B, fixes for review P211

- **Review:** GPT-6 Astra, round P213 (2026-11-07), in its own worktree,
  of `git diff dc5c41f..927bd2b`: the answers to P211, made by Opus 5.5
  through a helper session. Once a step has ended, `RunTools` refuses
  before queueing and the step drains the calls already accepted, then
  drops the driver within a bounded grace; `Verb` reports its argument
  count and sizes without cloning, checked before hand-over. Code read
  only; the reviewer did not compile or run the tests.
- **Verdict:** **accepted**, with no findings and non-blocking notes.
  P211-C1 and C2 were found closed. This closes Task 28 Part B's first
  slice. No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`927bd2b`.

---

## Part 1 — Review text (P213)

> **ACCEPTED**
>
> Reviewed `git diff dc5c41f..927bd2b`, P211 Part 2, and the P205/P207/P209 history. **P211-C1 and P211-C2 are closed for this slice.** No blocking P213 findings.
>
> Non-blocking notes:
>
> - **C1: the drain is race-free in the current execution model.** The ended check, counter increment and `try_send` have no suspension point; the watcher, server and driver run as branches of the same task. A call accepted immediately before closure is therefore counted before closure can be observed. Failed sends undo that increment. Likewise, sending an answer and incrementing `answered` cannot interleave with idle’s check, including when the receiver was dropped. References: update-desk/crates/ud-exec/src/run.rs:851, update-desk/crates/ud-exec/src/run.rs:1073, update-desk/crates/ud-exec/src/run.rs:1843.
>
> - **Continued cooperative calls cannot restart shutdown.** After closure, calls increment only `after_end`; `accepted` stops growing. The remaining active and queued calls stay desk-owned. Once drained, the grace counter never resets. I found no additional concrete route for a prompt-returning driver to hold this step open. Report and error exits also retain the unconditional server drain and ledger sweep. References: update-desk/crates/ud-exec/src/run.rs:598, update-desk/crates/ud-exec/src/run.rs:852, update-desk/crates/ud-exec/src/run.rs:1860.
>
> - **The three-poll choice is reasonable, with a terminology clarification.** These are timer-spaced **idle checks**, not arbitrary task polls. If `driver_saw` remains behind, the first drained check decrements 3 to 2, and the third subsequent check exits. Pending timer polls do not decrement it. This is bounded under the established progressing-runtime and prompt-return assumptions; it is not an unconditional wall-clock guarantee. Prefer “three idle-check intervals” in the documentation. References: update-desk/crates/ud-exec/src/run.rs:576, update-desk/crates/ud-exec/src/run.rs:598.
>
> - **C2: every current verb variant is covered correctly.** The constant-time count precedes argument traversal. Lengths match `args()`, including joined package/version arguments, separators, fixed backup/restore arguments and absent-manifest placeholders. Limits match the wire’s 64 arguments and 256 bytes per argument. Effect-count and aggregate-text bounds remain, and encoded-frame size is still checked separately. References: update-desk/crates/ud-root-proto/src/verb.rs:522, update-desk/crates/ud-root-proto/src/verb.rs:561, update-desk/crates/ud-exec/src/run.rs:714, update-desk/crates/ud-root-proto/src/message.rs:136, update-desk/crates/ud-root-proto/src/message.rs:266.
>
> - **The other designer’s calls are acceptable.** Immediate refusals are compatible with the explicitly documented requirement to return promptly; awaiting an immediately ready refusal alone does not yield. `Failure.omitted` accurately carries the preceding step’s omission counts and advances alongside `last_calls` for subsequent fixes. References: update-desk/crates/ud-exec/src/driver.rs:179, update-desk/crates/ud-exec/src/run.rs:1896, update-desk/crates/ud-exec/src/run.rs:1977.
>
> - **The revised tests support their stated scope by inspection.** Making the next call in the same poll removes the earlier yield-before-call timing assumption. The integration test checks deadline and Stop completion, command reconciliation, refusal accounting, omission propagation and continuation to another host. The direct unit test independently proves refusal before enqueueing for both tool kinds. Neither directly isolates the three-check fallback with `driver_saw` held behind; that would be useful additional coverage. Continuation still means the next item reaches `BACKUP_FAILED`, not a successful second update. References: update-desk/crates/ud-exec/tests/run.rs:3127, update-desk/crates/ud-exec/tests/run.rs:3201, update-desk/crates/ud-exec/tests/run.rs:3330, update-desk/crates/ud-exec/src/run.rs:2461. Reported test runs remain author-reported evidence.
>
> - **Regressions, documentation and privacy:** no additional regression to the earlier Part B fixes or private operational material was identified in the additions. DESIGN/PLAN agree with the implementation, subject to the idle-check terminology above. Accepted decisions and Part A’s `commands/audit.rs` were not reopened.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5)

The review is accepted as written.

| Note | Response | Where |
|---|---|---|
| The three-poll grace counts idle checks, not task polls, and is not an unconditional wall-clock bound | DESIGN now says "idle-check intervals" and states the bound's assumptions. | `docs/DESIGN.md` |
| A test isolating the three-check fallback with the driver held behind would help | Deferred to the next change to these tests. | — |
| Race-freedom of the drain; continued calls; C2's coverage of every verb; the designer's calls; tests | No change. | — |

### Notes

- **Task 28 Part B's first slice is closed**, after rounds P205, P207, P209, P211 and P213. Part B2 (account-side copies, Homebrew, npm, containers and the compose check) and Part C (Pi's update mode and tools) remain.
- PLAN Task 28 gains a P213 note.
- This change touches documentation only, so the P211 verification stands: 2091 passed, 0 failed, 13 ignored; all 310 root-ns tests passed.
