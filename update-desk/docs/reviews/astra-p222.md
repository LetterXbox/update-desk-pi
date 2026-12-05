# GPT-6 Astra review P222: Task 28 Part B2, fixes for review P221

- **Review:** GPT-6 Astra, round P222 (2026-11-08), in its own worktree,
  of `git diff 4e43036..3991342`: the answers to P221, made by Opus 5.5
  through a helper session, judged within the helper's stated threat
  model (DESIGN 14.5). Status syncs parents under the lock; mutating
  requests are admitted by a `locked` handshake with a body deadline; the
  lock lives in the account's runtime directory; the staging top's mount
  is checked against its parent; an unreadable entry is followed by a
  mount-safety walk. Code read only; the reviewer did not compile or run
  the tests.
- **Verdict:** **accepted**, with no findings and non-blocking notes.
  P221-C1, C2, C3's in-scope case, C5 and C6 were found closed. This
  closes Part B2's first slice. No private operational material was
  found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`3991342`.

---

## Part 1 — Review text (P222)

> **ACCEPTED**
>
> Reviewed `4e43036..3991342`, P221 Part 2 in full, P219’s record, REQUIREMENTS, and the relevant DESIGN/PLAN sections. No blocking findings identified within the stated threat model.
>
> - **P221-C1 closed:** status syncs the existing parent under the lock before returning path evidence. Sync failure becomes `Unsettled`; reconciliation preserves the journal. The parent-only recovery sync is appropriate for the journalled rename because staging has already synced the copy. References: update-desk/crates/ud-xfer/src/host.rs:1751; update-desk/crates/ud-exec/src/account_copy.rs:839.
> - **P221-C2 closed:** the desk sends only `Hello` until `Locked`. A connection lost before admission leaves no mutating body; after admission, the helper holds the lock while consuming and executing it. Expiration cannot release the lock and subsequently execute a late body. References: update-desk/crates/ud-exec/src/account_copy.rs:332; update-desk/crates/ud-xfer/src/host.rs:1549.
> - **P221-C3’s in-scope case closed:** restoring `.local` cannot move the runtime lock. Production configuration selects `/run/user/<effective uid>`; descriptor-relative traversal checks ownership, and the runtime directory must be exactly mode 0700. Runtime-overlapping targets are refused. References: update-desk/crates/ud-xfer/src/host.rs:211; update-desk/crates/ud-xfer/src/host.rs:548; update-desk/crates/ud-xfer/src/host.rs:1527.
> - **P221-C5 closed:** the opened staging top is checked against the parent’s mount before adoption or child creation. Reference: update-desk/crates/ud-xfer/src/host.rs:1840.
> - **P221-C6 closed:** a failed content comparison now requires an independent mount-safety walk before `Unreadable`. The fallback bounds its input, extracts mountinfo’s fifth field, decodes octal escapes without byte overflow, preserves non-UTF-8 paths, and compares component boundaries. I found no parsing defect for kernel-generated mountinfo. References: update-desk/crates/ud-xfer/src/host.rs:922; update-desk/crates/ud-xfer/src/host.rs:1040; update-desk/crates/ud-xfer/src/host.rs:1774.
>
> Non-blocking notes:
>
> - **Threat-model wording:** the privilege boundary agrees with REQUIREMENTS and DESIGN’s existing same-account isolation non-goal. However, P221 Part 2 calls the root mount race “outside the model,” whereas DESIGN explicitly includes benign root-created mounts. Correct that explanation: trusted root excludes a malicious root adversary, not benign mount changes. The implemented C5 check addresses the reported case. References: update-desk/docs/DESIGN.md:65; update-desk/docs/DESIGN.md:11277; update-desk/docs/reviews/astra-p221.md:113.
> - **Deadline limitation:** polling bounds the wait for initial body readability. Once a partial first frame arrives, `next_msg` can block beyond 30 seconds; expiration is checked when that frame finishes. This retains the lock and causes status to wait or return `Busy`, so it does not recreate false completion. Document this distinction and consider a partial-frame test. Reference: update-desk/crates/ud-xfer/src/host.rs:1564.
> - **Test coverage:** the lost-answer fault combinations and positive release-marker checks improve coverage. The namespace mount test does not guarantee that an unprivileged helper actually exercises the successful mountinfo fallback: namespace root may read the closed directory, and the assertion also accepts `Io`. Add a case with effective permission denial and working procfs. Reference: update-desk/crates/ud-xfer/tests/mounts.rs:406.
> - **Streaming fake:** bidirectional delivery supports the handshake correctly. Its unbounded channels and ignored timeout do not reproduce production backpressure or timeout behavior; the run-level tests should not be treated as evidence for those properties. Reference: update-desk/crates/ud-adapters/src/transport/fake.rs:212.
> - DESIGN and PLAN otherwise agree with the changes. No additional in-scope regression or private operational material was identified. Reported test/build results were not independently verified.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5)

The review is accepted as written. Its notes are taken up in the
documentation; two become Part B2b tests.

| Note | Response | Where |
|---|---|---|
| Threat-model wording for P221-C5 | Agreed and corrected. Root being trusted rules out a malicious root, not benign mount changes, so the C5 case is in scope; P221's Part 2 was wrong to call it outside the model. The implemented check closes the reported case. | DESIGN 14.5 *The threat model* |
| The body deadline after a partial first frame | Documented: the 30 seconds bound the wait for the body to begin; a partial first frame can take longer, and the deadline is checked when it completes. The helper keeps its lock, so a status waits or answers `busy`, and nothing is concluded *done*. A partial-frame test is added to Part B2b. | DESIGN 14.5 *As built (Part B2)*, PLAN Part B2b |
| The namespace mount test may not take the mountinfo fallback | Agreed. Part B2b adds a mount test in which the account is denied a directory while `/proc` is mounted, so the fallback is the path taken. | PLAN Part B2b, DESIGN 14.5 |
| The streaming fake's unbounded channels and ignored timeout | Documented: the run-level tests that use it show the protocol's order, not backpressure or timeouts. | DESIGN 14.5 *The stream* |

### Notes

- **Part B2's first slice is closed**, after rounds P219, P221 and P222. Part B2b follows: the helper in the install bundle with a trusted release, `serve`'s wiring, Homebrew and macOS, the npm root kind, containers and the *compose* check, and the inventories.
- This change touches documentation only, so the P221 verification stands: 2210 passed, 0 failed, 17 ignored; all 310 root-ns tests passed.
