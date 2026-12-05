# GPT-6.2 Astra review P334: confirm-only, P333 findings 3, 4 and 5 (confirmed not critical)

- **Review:** GPT-6.2 Astra, round P334 (2026-11-21), in its own
  checkout, read-only. It ruled on the issue resolver's "not critical"
  for B (P331-5, P333 finding 3) and C (P331-6, P333 findings 4 and 5).
  No new code was reviewed.
- **Verdict:**
  - **B:** confirmed. It may stay open past A1–A21, and must close
    before the first release.
  - **C:** confirmed for Stage 1. It may stay open past A1–A21, and must
    close before Stage 2's incident logins are enabled. DESIGN's crash-
    cleanup wording must change.
  - **Batch 3:** once A's fix passes, only P333 finding 2 remains.
- **Records:** `resolver-p333.md` (the judges, and the owner's decision
  on A); PLAN's Batch 3 limits (the deferrals).

---

## Part 1 — Review text (P334)

> **B · P331-5 — Confirmed not critical.** B may remain open past A1–A21. A durable write can move submission from second 175 to second 185. The frontend lock remains held across the write and submission, and the post-write check still reserves 450 seconds for the action, settlement and margin. The lapse delays an authorized action. Record that DESIGN’s 180-second limit currently holds at judgment and can be exceeded at submission. Close before the first release with a case where the write crosses 180 seconds while the full reserve still fits. `crates/ud-root/src/service.rs:398,847,860,873,885` · `docs/DESIGN.md:18087`
>
> **C · P331-6 — Confirmed not critical for Stage 1.** C may remain open past A1–A21. Close it **before Stage 2 incident logins are enabled**. The orphan runs no command and has forwarding disabled. Each new run derives its socket tag from a fresh `known_hosts` path, refuses an unowned socket, and startup blocks SSH admission if a probed socket answers. Record both residuals. A missed opening master can outlive restart. A textual path match or PID reuse can kill an unrelated same-UID process. Desk fallback or `uncertain` quarantine can contain an interrupted desk run, but the victim of an unrelated local kill has no such guarantee. `crates/ud-adapters/src/transport/ssh.rs:130,203,454,468,475,522,586,681` · `crates/ud-web/src/pi_runs.rs:270,286`
>
> Replace DESIGN’s “at most until the next desk start” with: “Without service-manager containment, startup cleanup is best effort. A missed authenticated master has no idle bound and can survive restarts until its connection ends.” Qualify the adjacent ownership and exit claims as well. Closing C requires verified launch ownership and exit, including restart while authentication is still pending. `docs/DESIGN.md:335` · `docs/DESIGN.md:358`
>
> **Batch 3 — A is the only other blocker pending verification.** Its fix must show that a serialized legacy success with `changed: true` and no recorded units bars Restore mutation while the helper is live. Once that passes, **only P333 finding 2 remains**. P331-3, P331-4 and the Batch 6 rulings retain their existing dispositions. This confirmation accepts no new code. `crates/ud-exec/src/run.rs:5073,5083`
