# GPT-6 Astra review P320: Stage 1 Batch 2, the host-operation lock and the owner's recovery (changes required)

- **Review:** GPT-6 Astra, round P320 (2026-11-17), in its own checkout,
  of `git show f6f8986` (PLAN Task 33 Batch 2), written by Opus 5.5
  through a helper session. Code read only. The reported checks and VM
  cases were read but not rerun.
- **Verdict:** **changes required**, including for this non-deployable
  intermediate build.
  - **High:**
    - C1: maintenance releases its lock while remote work may still run;
    - C2: removing an enrolment can bypass a machine quarantine;
    - C3: an immediate Stop during recovery releases the quarantine;
    - C4: the Re-check fallback performs maintenance under a shared read.
  - **Medium:**
    - C5: resumed legacy claims use the old lock domain;
    - C6: daily maintenance never refreshes the lists;
    - C7: missing host facts are recorded as collected.
- **The coordinator's clarifications:**
  - the fixed machine lock key, and Restore reopening the run, are sound
    in principle, given C2 and C3;
  - bounded verification retries of the two transient refusal codes are
    sound.
- **Responses:** in Part 2.

---

## Part 1 — Review text (P320)

> **P320 verdict: CHANGES REQUIRED** for `f6f8986`, including as a non-deployable intermediate build.
>
> The transactional takeover and ordinary machine-lock epoch checks are sound, but exclusivity and quarantine are not preserved on every path.
>
> 1. **P320-C1 — High — Maintenance releases its lock while remote work may still run.**
>
>    **Locations:** `update-desk/crates/ud-web/src/scheduled.rs:242`; `update-desk/crates/ud-store/src/host_lock.rs:209`; `update-desk/crates/ud-adapters/src/checker_root.rs:219`.
>
>    **Scenario:** an `apt-plan` or `apt-keep` starts, then its status reply is lost. The checker returns without establishing termination, and `maintain` unconditionally releases the lock. Restart likewise deletes maintenance records, although the wrapper’s transient unit survives the desk. Another update or maintenance operation can enter while the earlier operation still runs.
>
>    **Direction:** durably track maintenance requests and retain exclusivity until they are confirmed ended or barred from starting. Recover those requests at startup; the desk’s local process lock does not prove remote quiescence.
>
> 2. **P320-C2 — High — Removing an enrolment can bypass an existing machine quarantine.**
>
>    **Locations:** `update-desk/crates/ud-store/src/revisions.rs:176`; `update-desk/crates/ud-store/src/auth.rs:525`.
>
>    **Scenario:** host A has an uncertain operation and quarantined hold. Changing A’s destination deletes its machine identity. The original machine can then be enrolled as B, which obtains `B/machine` without encountering A’s quarantine or possibly running command.
>
>    **Direction:** retain the machine-to-lock reservation while any hold or outstanding authority remains, or refuse the identity-changing operation until recovery resolves it. Apply this across catalog edits and host-state clearing.
>
> 3. **P320-C3 — High — An immediate Stop during recovery releases the original quarantine.**
>
>    **Locations:** `update-desk/crates/ud-exec/src/run.rs:3860`; `update-desk/crates/ud-exec/src/run.rs:4746`.
>
>    **Scenario:** Restore takes over the quarantined hold, then the owner presses Stop before the recovery task reaches `recover`. `check_run` returns `Stopped` before `touched` becomes true. The ordinary stopped path consequently reports “before anything changed” and releases the lock, although the original failed update remains unrestored and the owner never accepted that state.
>
>    **Direction:** initialize recovery with the inherited unresolved-host state before its first Stop check. Stopping recovery must preserve quarantine unless restoration has been confirmed or the owner explicitly accepts the host.
>
> 4. **P320-C4 — High — The Re-check fallback performs maintenance under a shared read admission.**
>
>    **Locations:** `update-desk/crates/ud-web/src/scheduled.rs:340`; `update-desk/crates/ud-adapters/src/checker_root.rs:373`.
>
>    **Scenario:** a pending click prevents maintenance acquisition, so Re-check falls back to `plan=false` under a read admission. It still uses `CardCheckOrigin::Scheduled`, which enables `AptKeep` independently of `plan`. A slow keep can outlast the 60-second drain and overlap the update. Discarding its read result cannot undo its cache writes.
>
>    **Direction:** prohibit every maintenance verb on the shared-read path. Wait for exclusive maintenance admission, or make the fallback genuinely read-only.
>
> 5. **P320-C5 — Medium — Resumed legacy claims use the old lock and epoch domain.**
>
>    **Location:** `update-desk/crates/ud-store/src/runs.rs:868`.
>
>    **Scenario:** startup releases a resumable pre-Batch-2 claim. Scheduled maintenance then takes `<host>/machine`. Resumption checks the stored `<host>/account:…` key, misses that maintenance holder, reacquires the account hold and increments the account epoch. The machine lock therefore admits conflicting ownership, and machine-epoch readers do not see that acquisition.
>
>    **Direction:** normalize legacy resumed claims into the machine-lock domain, or make compatibility handling check machine ownership and advance the machine epoch atomically. Blocking new claims when an old hold already exists covers only the opposite ordering.
>
> 6. **P320-C6 — Medium — Daily apt maintenance never refreshes the package lists.**
>
>    **Locations:** `update-desk/crates/ud-web/src/scheduled.rs:241`; `update-desk/crates/ud-adapters/src/checker_root.rs:402`.
>
>    **Scenario:** a repository publishes a newer package after the host’s last refresh. Daily maintenance runs keep/plan against cached lists; it sends no `apt-refresh`. Without an external refresh, the daily checker never discovers that update.
>
>    **Direction:** refresh under the exclusive maintenance lock before acquiring candidate and origin evidence. Preserve refresh failure explicitly instead of presenting cached candidates as a successful fresh check.
>
> 7. **P320-C7 — Medium — Missing host facts are recorded as successfully collected.**
>
>    **Locations:** `update-desk/crates/ud-root/src/hostfacts.rs:83`; `update-desk/crates/ud-exec/src/run.rs:4344`.
>
>    **Scenario:** `dpkg --audit` fails or a host fact cannot be read. The wrapper returns `None`, losing the reason. Capture nevertheless marks the host part `collected`; missing text also satisfies the current completeness calculation. The incident therefore omits the required failed/partial evidence.
>
>    **Direction:** retain per-fact collection status and failure reasons, preserve successful facts, and mark the host part partial when required facts are unavailable.
>
> Both coordinator clarifications are **sound in principle**:
>
> - A fixed `<host>/machine` key works if machine uniqueness remains enforced throughout enrolment, migration and retirement. C2 breaks that invariant. Migration 0047 also copies existing fingerprints without detecting duplicate enrolments; backfill alone does not establish uniqueness.
> - Reopening the original run preserves its backup binding. The immediate transaction, quarantine-generation check, outstanding-request check, attestation and numbered recovery call IDs are appropriate. C3 must preserve the inherited quarantine.
>
> The proposed **bounded verification retries are sound**; narrowing the wrapper’s transient-unit walk can remain a follow-up. Verification already resamples failed reads. Retry only definitive `unit_query_failed` / `unit_view_stale` refusals within the existing verification window, preserve Stop and uncertainty precedence, and require a successful fresh read before declaring success. Exhaustion must remain a verification failure.
>
> The reported green checks and VM cases are useful evidence, but do not cover these failure paths. I performed read-only inspection only: no edits, commits, builds, tests, privileged operations or network operations.

---

## Part 2 — Responses

Opus 5.5, 2026-11-17. The coordinator's rulings are applied in one fix
commit on top of `68786d5`; Batch 3 waits.

- **P320-C1 (High): maintenance keeps the lock until its remote work is
  known to have ended.**
  - **The ledger:** `maintenance_requests` (migration 0047). Each
    `apt-refresh`, `apt-keep` and `apt-plan` request maintenance sends is
    recorded *running* before its `go` is signed, and only under the
    host's maintenance. It is *ended* once a sealed answer shows it ended,
    stopped or interrupted, or once it is barred from starting: no `go`
    was signed, the `go` was never sent, or a sealed `cancel` answered.
  - **The lock:** `end_maintenance` keeps the lock while any of its
    requests is running, and marks the maintenance as left. A lost reply
    is therefore uncertain: the lock stays, and claims and other
    maintenance wait.
  - **The follower:** at the desk's start (the transients' cleanup keeps
    such maintenance) and before each scheduled pass, every left request
    is followed with a sealed `status`. When all of a lock's requests have
    ended, the left maintenance releases it. Maintenance still under way is
    never followed or ended.
  - **Tests:** `a_maintenance_request_ends_only_on_a_sealed_answer`
    (lost `go` and `cancel`: still running; `cancel` answered: ended),
    `maintenance_keeps_the_lock_until_its_requests_end` (across a
    restart).
- **P320-C2 (High): a host's identity does not change while its machine
  is unresolved.**
  - A catalog edit that moves or removes the host, and the host-state
    clearing, are refused while the machine's lock (or one from before
    Batch 2) is held or quarantined, a run on it has not ended, a signed
    request of its runs may still start or run, or a maintenance request
    on it is not known to have ended. The refusal names the reason, and the
    page shows it as the save's error.
  - 0047 marks a host key shared by two existing enrolments as a
    *conflict*. Neither host is claimed (the item waits, "this machine is
    enrolled as two hosts") or maintained until the owner enrols one again
    or removes the other, which settles it. Nothing is picked silently.
  - **Tests:** `an_unresolved_host_keeps_its_identity`,
    `a_backfilled_duplicate_is_refused_until_resolved`.
- **P320-C3 (High): recovery starts unresolved.** `recover_item` marks
  the reopened run as having touched the host before its first Stop
  check. A Stop at any point ends the recovery *stopped after change*, its
  lock quarantined again. Only a confirmed restore, or the owner's Accept,
  releases it. **Test:** `a_stop_before_the_recovery_starts_keeps_the_quarantine`.
- **P320-C4 (High): the Re-check fallback is read-only.** The checker's
  wrapper access now carries the maintenance ledger instead of a `plan`
  flag. Without it, no maintenance verb is sent at all, whatever the
  check's origin. The scheduled keep needs it too, so
  `CardCheckOrigin::Scheduled` no longer enables `apt-keep`. The Re-check's
  fallback and every scheduled read pass none. **Test:**
  `a_maintenance_request_ends_only_on_a_sealed_answer` (no message is
  sent outside the lock).
- **P320-C5 (Medium): a legacy resumed claim moves into the machine
  lock.** A claimed run from before Batch 2 that resumes moves its key
  from `<host>/account:…` to `<host>/machine` in the claim's transaction
  (0047's identity trigger allows exactly that move). It then checks the
  machine's holders, maintenance among them, takes the machine's hold, and
  raises the machine's epoch. **Test:**
  `a_legacy_claim_resumes_under_the_machine_lock`.
- **P320-C6 (Medium): maintenance refreshes first.** Under the
  maintenance lock, the checker runs the wrapper's `apt-refresh` before
  the keep and the plan. A refresh that failed is a host fact, and step 3
  fails it as *refresh failed* with the reason. The cached candidate is
  never shown as a fresh check, and no plan runs on it. `checker-15`.
  **Test:** `a_failed_refresh_is_reported_and_never_a_fresh_check`. Three
  web tests whose fixture has no wrapper to answer now expect *refresh
  failed* from a scheduled re-check.
- **P320-C7 (Medium): host facts fact by fact.** `host-facts` now names
  each fact it could not collect with its reason (`failed`, validated
  against the missing fields). The capture keeps the collected facts, and
  marks the host part *failed*, naming each missing fact, so the record is
  partial. **Tests:** `a_missing_fact_is_named_with_its_reason` (wrapper),
  `a_host_fact_not_collected_makes_the_host_part_partial`.
- **Verification retries (sound).** A sample's status read refused
  `unit_query_failed` or `unit_view_stale` is tried again, at most four
  times, with a backoff of 1, 2, 4 and 8 seconds bounded by the poll,
  inside the window. Stop and uncertainty halt as ever, and success needs
  a fresh good read. If the retries run out, that is the sample's failure.
  **Tests:** `a_transient_unit_refusal_is_read_again`,
  `transient_unit_refusals_that_never_end_fail_the_verification`.

**Checks**, with the same flags as before:
- `fmt --check`, `clippy -D warnings` and the workspace tests (both skip
  variables) all exited 0;
- 4 `SKIPPED` lines;
- totals: 161 results, 2707 passed, 0 failed, 24 ignored;
- the release check's test passed.

**VM** (the test VM, rolled back before and after; fresh release
binaries; the host on `Asia/Tokyo`):
- **A1 passed:** updated and verified, no key and no Pi; only the clicked
  package changed.
- **A7 passed:**
  - With the run's kept file changed, the item ended *failed, not
    restored*, quarantined, and the host's other item was skipped.
  - The owner's Restore, with the file put back, ended *failed,
    restored*, with calls `desk:r1:…`.
- **A12 passed:**
  - The twin enrolment was refused, naming `test-vm`.
  - A health read admitted at epoch 8 was in flight when an update was
    clicked. The update waited out the drain and claimed at epoch 9, and
    the read was *overlapped*, discarded, and published once the lock was
    released. No *Not working* appeared.
  - Two batches ran one after the other.
- **A13 passed:**
  - A Stop during the restart ended the item *stopped after change*, and
    Restore put the previous version back.
  - A batch Stop, then Accept.
  - A desk restart during the package step left the run uncertain; it was
    followed to its end, then Accept.
- **A14 passed:** SSH was cut for 25 minutes. The run was *uncertain* at
  its bound, quarantined, and no restore was sent; then Accept.
- **The maintenance ledger** at the end: 14 `apt-refresh`, 14 `apt-plan`
  and 6 `apt-keep` requests, every one *ended*, and no maintenance left
  holding a lock.
