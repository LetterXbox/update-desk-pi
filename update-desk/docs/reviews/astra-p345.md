# GPT-6.2 Astra review P345: the monotonic-clock fix for issue A (confirmed; Batch 4 accepted)

- **Review:** GPT-6.2 Astra, round P345 (2026-11-23), a confirmation-only
  round in its own checkout of HEAD `3a88e05`, under the owner's decision in
  P344 Part 2: the monotonic-clock fix `f2be3e0`, with DESIGN 14.13 and
  15.2.6 in `0ea9f6c` and P344 Part 3. Written by Opus 5.5 through helper
  sessions. Code read only.
- **Verdict:** confirmed. Both P344 paths are closed on Update and Restore.
  The compose look's own 20-second bound, which has no dedicated test, is
  sound because it uses the same late check as the tested package re-reads.
- **Batch 4:** accepted for the intermediate build.
- **Gates kept:**
  - B, before the first real-server system-package update;
  - C, before the first real-server rollout;
  - both D paths, before Stage 2 incident logins;
  - the Compose 2.35.0 minimum and the forward-clock container case, before
    the first real-server container enrolment;
  - any further clock or timing edge case, before the first real-server
    system-package update, per the owner.

---

## Part 1 — Review text (P345)

> **Verdict: confirmed.** `f2be3e0` closes both P344 paths on Update and Restore. I traced the code and all four regression tests at `3a88e05`. The workspace and VM results are implementer-reported.
>
> | P344 path | Result | Reason and evidence |
> |---|---|---|
> | A forward wall-clock step shortens the 120-second window | **Closed** | Update and Restore each save a monotonic timestamp at window start. Before issuing each Compose look, the shared loop checks whether 120 seconds have elapsed from that timestamp. A healthy look started earlier requires another poll, even if UTC has crossed the boundary. `crates/ud-exec/src/run.rs:6163`, `:6208`, `:6517`, `:6553`, `:6625`, `:6642`. Regression tests at `crates/ud-exec/tests/run.rs:7856`, `:7874`. |
> | A backward wall-clock step admits a package reply taking over 20 seconds | **Closed** | Update times the entire chunked re-read through its final reply. Restore times the covered-package re-read. Both check `late` after the await and before using the result. The predicate rejects evidence if UTC is past the deadline **or** monotonic elapsed time exceeds 20 seconds. UTC deadlines still pass through to the command path for admission, settlement, and ledger recording. `crates/ud-exec/src/run.rs:1661`, `:6560`, `:6587`, `:6662`. Regression tests at `crates/ud-exec/tests/run.rs:7934`, `:7949`. |
>
> **Untested Compose bound: sound.** Each iteration captures a fresh monotonic start before awaiting `tracked_checks`, then calls the same `late` predicate the package tests exercise. A late look adds an unavailable result, which blocks confirmation even at the 120-second boundary. The backward-step case during Compose itself has no dedicated test. `crates/ud-exec/src/run.rs:6624`, `:6627`, `:6638`, `:6212`, `:6557`.
>
> **Batch 4 can be accepted for the intermediate build.** B remains gated before the first real-server system-package update, C before the first real-server rollout, and both D paths before Stage 2 incident logins. The Compose 2.35.0 minimum and forward-clock container case retain their first real-server container-enrolment gate.
