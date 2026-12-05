# GPT-6 Astra review P198: Task 27 Part E, fix for review P196

- **Review:** GPT-6 Astra, round P198 (2026-11-07), in its own worktree,
  of `git diff c89cccb..e2c4fa6`: the answer to P196, made by Opus 5.5
  through a helper session. The application signer reads the host's
  latest stored record and the trusted release in a write-free
  `BEGIN IMMEDIATE` transaction and signs inside it, refusing a stale
  scope; acquisition stops at the first refusal. Code read only; the
  reviewer did not compile or run the tests.
- **Verdict:** **accepted**, with no findings and non-blocking notes.
  P196-C1 was found closed for every production signing path. This
  closes Task 27 Part E. No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`e2c4fa6`.

---

## Part 1 — Review text (P198)

> **ACCEPTED**
>
> P196-C1 is closed for the current application signing paths. No P198-C findings requiring changes were identified in `git diff c89cccb..e2c4fa6`.
>
> Non-blocking notes:
>
> - **Signing-path coverage is complete.** Production calls to `sign_act` and `sign_status` go through the gated `AppState::sign`. Owner checks, scheduled checks and Pi’s checker tool supply that implementation. `sign_cancel` has no production caller; run-scoped requests remain refused. The sole production exception is `sign_probe_status`; remaining direct signing calls are tests. References: update-desk/crates/ud-web/src/request_keys.rs:186; update-desk/crates/ud-web/src/routes/monitoring.rs:1488; update-desk/crates/ud-web/src/scheduled.rs:95; update-desk/crates/ud-web/src/lib.rs:277; update-desk/crates/ud-assistant/src/tools.rs:1754; update-desk/crates/ud-adapters/src/root.rs:1316.
>
> - **The ordering argument is sound.** The latest enrolment and trusted release are read after `BEGIN IMMEDIATE`, and signing happens before rollback releases its write lock. Capability writers use immediate transactions too. WAL permits concurrent readers, not concurrent writers; the custom VFS forwards SQLite’s locking operations. Thus no capability write can land between validation and signature creation. The ten-second SQLite busy timeout produces a refusal rather than bypassing validation. A write can commit after signing and before transmission—this is a signing-time guarantee, consistent with the requested fix. References: update-desk/crates/ud-store/src/enrolments.rs:150; update-desk/crates/ud-store/src/enrolments.rs:234; update-desk/crates/ud-store/src/enrolments.rs:337; update-desk/crates/ud-store/src/lib.rs:311; update-desk/crates/ud-store/src/lib.rs:561; update-desk/crates/ud-store/src/vfs.rs:714; update-desk/crates/ud-adapters/src/root.rs:796.
>
> - **The probe exception does not provide reusable action authority.** Its fresh random request ID, host, kind, run/item IDs and expiry are authenticated together with the protocol identifier. A captured frame can be replayed unchanged within its lifetime, but cannot become an action, target another request or authenticate to another normally configured host. For the fresh ID, trusted wrapper code returns `Unknown` without creating a request. This establishes the signed message’s limited authority; it does not establish that arbitrary replacement executable code behaves safely. Also, the explanation should remain specific to the fresh probe: ordinary status requests can reconcile existing backup outcomes. References: update-desk/crates/ud-adapters/src/capability.rs:467; update-desk/crates/ud-adapters/src/root.rs:1338; update-desk/crates/ud-root-proto/src/message.rs:253; update-desk/crates/ud-root/src/lib.rs:230; update-desk/crates/ud-root/src/lib.rs:388; update-desk/crates/ud-root/src/lib.rs:428.
>
> - **The behaviour changes preserve the accepted contracts.** `StaleHostScope` stops acquisition at either an action or a status signature, restoring the pre-acquisition values of every field wrapper acquisition modifies. Unprivileged facts and independent apt restore sources remain available; unavailable inventory does not become empty inventory. Already-dispatched work is neither retried nor falsely reported as cancelled. The signer’s changed refusal does not replace Task 25’s deterministic `no_wrapper` verdict class. Checking the latest clock offset covers updates that deliberately retain the same revision. Stored answers still match the enrolment revision, and this patch does not alter Task 27b’s click implementation. References: update-desk/crates/ud-adapters/src/checker_root.rs:38; update-desk/crates/ud-adapters/src/checker_root.rs:104; update-desk/crates/ud-adapters/src/checker_root.rs:134; update-desk/crates/ud-adapters/src/root.rs:779; update-desk/crates/ud-store/src/enrolments.rs:179; update-desk/crates/ud-store/src/card_checks.rs:778.
>
> - **No new lock cycle was found.** Key retrieval finishes before the gate. Inside it, validation, clock access, serialization and MAC computation do not re-enter the store or await transport. Scheduled writes and clicks therefore contend with a short synchronous transaction. SQLite and the connection mutex do not promise starvation freedom; sustained contention can delay operations or cause busy refusals, but I found no deadlock introduced here. References: update-desk/crates/ud-web/src/request_keys.rs:98; update-desk/crates/ud-web/src/request_keys.rs:199; update-desk/crates/ud-store/src/lib.rs:608.
>
> - **Tests and documentation support the change.** Added tests cover immediate and polled acquisition, scheduled keep interruption, application-signer rejection, cross-connection write exclusion and corrupt-record rollback. Optional strengthening: assert specifically `SQLITE_BUSY` in the lock test, and exercise an actual same-revision clock update through the application signer. DESIGN/PLAN agree with the implementation, including the limited sudoers rollback. No newly introduced private operational material was found. Reported test results were not independently verified. References: update-desk/crates/ud-adapters/src/checker_root.rs:608; update-desk/crates/ud-adapters/src/checker_root.rs:664; update-desk/crates/ud-store/tests/enrolments.rs:1201; update-desk/crates/ud-store/tests/enrolments.rs:1250; update-desk/crates/ud-web/tests/request_keys.rs:115; update-desk/docs/DESIGN.md:9784; update-desk/docs/PLAN.md:5684.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5)

The review is accepted as written.

| Note | Response | Where |
|---|---|---|
| The probe exception's explanation should stay specific to the fresh probe; it limits the signed message's authority, not what replacement code does | DESIGN's paragraph now says so: only the fresh probe is ungated, an ordinary `status` for an existing request stays gated, and the reasoning bounds what the message authorises. | `docs/DESIGN.md` |
| Optional: assert `SQLITE_BUSY` in the lock test; exercise a same-revision clock update through the application signer | Deferred; noted for the next change to those tests. | — |
| Signing-path coverage, ordering, behaviour changes, lock contention, tests and documentation | No change. | — |

### Notes

- **Task 27 Part E is closed**, after rounds P194, P196 and P198. PLAN's Part E box is ticked; the real install on the test VM is Task 32's wrapper stage.
- PLAN Task 27 gains a P198 note.
- This change touches documentation only, so the P196 verification stands: 1942 passed, 0 failed, 13 ignored; all 310 root-ns tests passed.
