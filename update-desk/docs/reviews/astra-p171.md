# GPT-6 Astra review P171: Task 27 Part D1, fixes for review P170

- **Review:** GPT-6 Astra, round P171 (2026-11-02), in its own worktree,
  of `git diff 486646a..ceda3ad`: the fixes for review P170 of PLAN M8
  Task 27 Part D1. With them, an outcome that exists but can't be read
  fails `status` and `cancel` rather than reading as absent. `status`
  returns the outcome it read under the request lock, and the desk takes
  the `status` call's result. Part D2, Part E, Tasks 27b and 28 and the
  open owner question on systemd 257's own targets were out of scope.
  Code read only; the reviewer did not compile or run the tests.
- **Verdict:** **accepted**, with no findings and non-blocking notes.
  P170-C1 was found closed. This closes Task 27 Part D1. No private
  operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`ceda3ad`.

---

## Part 1 — Review text (P171)

> **ACCEPTED**
>
> P170-C1 is closed on code review of `486646a..ceda3ad`. No blocking findings.
>
> `read_outcome` now distinguishes absence from read, size and validation failures. `status` returns its single locked read, including an already-confirmed report; errors remain call-level failures rather than backup refusals. The desk consequently cannot take the reviewed unreadable-outcome path to “nothing renamed.” References: update-desk/crates/ud-root/src/state.rs:354, update-desk/crates/ud-root/src/lib.rs:402, update-desk/crates/ud-adapters/src/root.rs:230.
>
> Non-blocking notes:
>
> - **Other callers and recovery:** both `cancel` reads propagate failure. For a started request, the stop attempt precedes that read, so unreadability does not prevent cancellation. The apt hook still converts an unreadable outcome to `bad_state` and exits unsuccessfully; apt failure remains a failed package step with conservative changed-state reporting. Genuine absence still returns `None`, preserving `apt-upgrade`’s “possibly changed” interpretation. Persistent corruption prevents successful status retrieval until repaired; it does not itself strand the worker or hold its locks. The production run/retry integration remains Task 28 work. References: update-desk/crates/ud-root/src/lib.rs:489, update-desk/crates/ud-root/src/lib.rs:494, update-desk/crates/ud-root/src/verify.rs:474, update-desk/crates/ud-root/src/step.rs:540, update-desk/docs/DESIGN.md:7749.
>
> - **Ordering and locks:** reconciliation holds the request lock and attempts the backup lock without waiting, avoiding a lock-order deadlock. It returns the resolved answer only after `write_outcome` succeeds. The added abort points leave either the unconfirmed record for another reconciliation or the stored resolution. References: update-desk/crates/ud-root/src/lib.rs:407, update-desk/crates/ud-root/src/lib.rs:444, update-desk/crates/ud-root/src/backup.rs:385.
>
> - **Tests address the notes partially:** `manifest-intent` now participates in both failure loops, and reconciliation has before/after-store crash coverage. However, those aborts bracket the entire successful store; they do not exercise failures inside its write, file-sync, rename and directory-sync sequence. In particular, a directory-sync failure after rename can leave the resolved record visible although the call returns the previous unconfirmed report. Add those internal failure cases, plus unreadable-outcome cancellation and apt-hook cases. References: update-desk/crates/ud-root/tests/root_ns.rs:7914, update-desk/crates/ud-root/tests/root_ns.rs:7932, update-desk/crates/ud-root/tests/root_ns.rs:8333, update-desk/crates/ud-root/src/state.rs:377.
>
> - **Two documentation qualifications:** DESIGN says `cancel` reads the outcome under the request lock, but both reads occur after releasing it. Atomic replacement still provides a whole record. Also, “a request not yet ended” is not universally `Unresolved`: `said` checks state only when no outcome exists, so a running request carrying a confirmed report can bind coverage. Neither discrepancy demonstrated an unsafe unchanged conclusion, but align the wording or enforce the stated terminal-state gate and test outcome-bearing running replies. References: update-desk/docs/DESIGN.md:5685, update-desk/docs/DESIGN.md:7523, update-desk/crates/ud-root/src/lib.rs:486, update-desk/crates/ud-root/src/lib.rs:507, update-desk/crates/ud-adapters/src/root.rs:232.
>
> - **Hooks and VM evidence:** the new read-failure and abort hooks are feature-gated at module inclusion and invocation. Retain real-apt removal-only/global-purge checks and filesystem power cuts around intent, manifest rename, final outcome and reconciliation. The stub tests do not establish those results. I did not independently verify the author’s reported test counts or release-binary inspection. References: update-desk/crates/ud-root/src/lib.rs:52, update-desk/crates/ud-root/src/lib.rs:445, update-desk/crates/ud-root/src/state.rs:356, update-desk/docs/DESIGN.md:7767.
>
> I found no other blocking regression or private operational material in the diff.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5)

The acceptance is recorded. The systemd 257 rule is unchanged and still
awaits the owner.

| Note | Response | Where |
|---|---|---|
| Other callers and recovery | No change. Task 28 wires the run and its retries; until then, a persistently unreadable outcome blocks `status` until it is repaired, as the note says. | — |
| Ordering and locks | No change. | — |
| Failures inside the reconciliation's store; `cancel` and the apt hook with an unreadable outcome | Carried to Part D2's first change as tests. A directory-sync failure after the rename leaves the resolved record stored while that call reports the unconfirmed one, and the next `status` returns the resolved one. | `docs/PLAN.md` |
| DESIGN says `cancel` reads under the request lock | Corrected: `cancel` reads the outcome after releasing the lock, and the outcome's atomic replacement keeps that read whole. | `docs/DESIGN.md` 14.4 §2 |
| "A request not yet ended" is not always `Unresolved` | The wording now matches the code: a request not yet ended that carries **no outcome** is `Unresolved`. An outcome is read whatever the request's state. The step writes its final outcome last, so a request still running carries either the intent record, which is unconfirmed and keeps the set pending, or that final outcome. The same correction is made in the doc comment of `said`. | `docs/DESIGN.md` 14.5, `ud-adapters/src/root.rs` (comment only) |
| Hooks and VM evidence | No change. The VM-stage items stay as listed: the real-apt removal-only and global-purge cases, and real power cuts around the intent record, the manifest rename, the final outcome and reconciliation. | — |

### Notes

- Task 27 Part D1 is closed. Part D2 (path backup and restore, npm-global,
  compose, `service`, the acquisition verbs) comes next.
- This change touches documentation and one doc comment only, so the
  P170 verification (1664 passed, 0 failed, 13 ignored; 145 root-ns
  tests) stands. `cargo fmt --check` is clean.
