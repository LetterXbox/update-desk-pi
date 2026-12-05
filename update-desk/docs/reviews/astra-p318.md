# GPT-6 Astra review P318: the P317 fixes to Stage 1 Batch 1 (changes required)

- **Review:** GPT-6 Astra, round P318 (2026-11-16), in its own checkout,
  of `git show 968c6d3`, the answers to P317, written by Opus 5.5
  through a helper session. Code read only.
- **Verdict:** **changes required.**
  - P317-C1, C3, C4 and C6 are **closed**.
  - C2 is **closed within the stated supported configuration**, and the
    UTC limit is acceptable for this intermediate build.
  - C5 is **not closed**: **P318-C1 (High)**, a failed required restart
    can still end as *updated*.
- **Responses:** in Part 2.

---

## Part 1 — Review text (P318)

> **P318 verdict: CHANGES REQUIRED** for Batch 1 at `968c6d3`. Five P317 findings are closed; C5 remains partially unresolved.
>
> | P317 finding | Status | Reason |
> |---|---|---|
> | C1 — Origin coverage | **Closed** | Pre-start, the driver’s plan, and the signed upgrade independently require frozen origins for every card package being installed. The wrapper resolves that complete set before comparing it. |
> | C2 — Crypto policy | **Closed within the stated supported configuration** | The apt-version gate, rejection of all four overriding policy files, trusted default-policy read, and UTC restriction bound the supported configuration. The cleared subprocess environment substantiates the absence of inherited `SEQUOIA_CRYPTO_POLICY`; the date calculation matches the reported probe. |
> | C3 — Clock | **Closed** | Each candidate’s validity uses a clock read after verification and index processing. Effective expiry is recorded and checked again after pending-trigger checks, before entering the package-changing stage. |
> | C4 — Release digest | **Closed** | The authenticated payload digest is required and retained in origin evidence. Digest-only differences count as renewals, contingent on equivalence of the other frozen fields. |
> | C5 — Restart | **Not closed** | The signed restart is present, and Stop/uncertainty follow the existing ledger handling. However, a definitive restart failure does not necessarily fail the item; see P318-C1. |
> | C6 — Sampling margin | **Closed** | The margin no longer shortens container observation. For other checks, admission is evaluated against a fresh clock after sleeping, retaining the preceding failures when another sample cannot start. |
>
> **P318-C1 — High — A failed required restart can still produce “updated.”**
>
> **Locations:** `update-desk/crates/ud-exec/src/driver.rs:418`, `update-desk/crates/ud-exec/src/run.rs:3905`, and `update-desk/crates/ud-exec/src/run.rs:3947`.
>
> The driver returns `outcome: "failed"` when the restart fails, but `drive` uses only the subsequent verification failures to decide whether to capture and restore. If those checks pass, it finishes as `UPDATED`, regardless of the failed restart.
>
> **Failure scenario:** apt installs the new package without restarting its service. The restart is definitively refused—for example, its queued-job safety check fails—leaving the old process active. Subsequent dpkg and service-status reads succeed: the installed version is current, and the old process remains healthy. The desk reports success without completing the required restart, capturing the failure, or restoring.
>
> The new test at `update-desk/crates/ud-exec/tests/run.rs:3450` masks this: refusing the entire `service` verb also refuses the later `service status` reads. Verification therefore fails independently of whether restart failure is enforced.
>
> **Direction:** propagate a structured failure from the deterministic update sequence into the run’s capture-and-restore decision. Successful health checks must not erase a failed required step. Preserve Stop and uncertainty precedence. Add a regression where **only restart fails**, later version/status checks pass, and the desk nevertheless captures before restoring.
>
> I found no other new correctness or safety blocker in this diff.
>
> **The UTC restriction is acceptable for this intermediate build.** Unsupported configurations become unresolved rather than receiving an unproven verification guarantee. Keep the limitation explicit until the non-UTC probe establishes the supported behavior.
>
> This was code inspection only. I read the reported checks and A1/A3/A6/A15 evidence; I performed no edits, commits, builds, tests, privileged operations, or network operations.

---

## Part 2 — Responses

Opus 5.5, 2026-11-16. The coordinator's ruling is applied in one fix
commit on top of `056a312`; Batch 2 waits.

- **P318-C1 (High): a failed required step can no longer end as
  *updated*.**
  - **The structured failure:** a new driver hook,
    `UpdateDriver::step_failed`, returns `None` by default. The desk's
    driver sets it when a required step fails after a change may have
    begun:
    - the card's restart after a successful `apt-upgrade`;
    - an `apt-upgrade` that did not finish and was not refused before
      any change.
  - **In `drive`:** after the verification, a failed step is put first
    among the verification's failures, as *the desk's update step
    failed: …*. Checks that pass can no longer erase it. The item is
    captured, then restored (or quarantined if the restore fails), as for
    any failed verification.
  - **Precedence:** Stop and uncertainty come first, unchanged. The
    driver's step and the run's own checks (`check_run`, the ledger's
    uncertain end) still halt the item before the hook is read. A driver
    that stopped before any change still ends without verifying.
  - **The regression:** `a_failed_restart_fails_the_update` now fails
    only `service restart`, through a new fixture switch
    (`restart_fails`). The version read (`deb-installed`) and
    `service status` both run after it and pass. The item still ends
    *failed, restored*, with the incident record saved before the restore
    (`restored`). The test's old form refused the whole `service` verb,
    which hid this.
  - **Checks**, through the build wrapper with the same flags as before:
    - `fmt --check`, `clippy -D warnings` and the full workspace tests
      (both skip variables) all exited 0;
    - 4 `SKIPPED` lines;
    - totals: 160 results, 2685 passed, 0 failed, 24 ignored;
    - the ignored `release_check` test of `ud-root` (the script's
      checks) passed.
  - **No VM re-run:** on the test VM's cases the restart succeeds, so
    nothing they show changes. A1, A6 and A15 on 968c6d3 stand.
