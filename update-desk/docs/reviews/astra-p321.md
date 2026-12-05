# GPT-6 Astra review P321: the P320 fixes to Stage 1 Batch 2 (changes required)

- **Review:** GPT-6 Astra, round P321 (2026-11-17), in its own checkout,
  of `git show 7187e36`, the answers to P320, written by Opus 5.5
  through a helper session. Code read only.
- **Verdict:** **changes required.**
  - **Closed:** P320-C3, C4, C5 (for the lock-domain defect), C6 and C7.
  - **Not closed:** C1 and C2, continued here.
  - **Partly closed:** the retry rule.
  - **New findings:**
    - **High:** P321-C1, maintenance continues after an unresolved
      request;
    - **Medium:** P321-C2, an inert claim can hold the machine forever;
    - **Medium:** P321-C3, recovery depends on mutable catalog and
      enrolment state;
    - **High:** P321-C4, re-enrolment can discard an unresolved
      machine's reservation;
    - **High:** P321-C5, resumed claims bypass migrated duplicate
      conflicts;
    - **Low:** P321-C6, retry classification matches diagnostic text.
- **Responses:** in Part 2.

---

## Part 1 — Review text (P321)

> **P321 verdict: CHANGES REQUIRED** for Batch 2 at `7187e36`, including as a non-deployable intermediate build.
>
> The fixes improve the original paths, but maintenance recovery and machine-identity protection remain incomplete.
>
> | P320 item | Closed? | Reason |
> |---|---|---|
> | C1 — Maintenance requests | **No** | The durable ledger retains the lock, but unresolved requests do not prevent further maintenance within the same pass, and some requests cannot be recovered. |
> | C2 — Host identity | **No** | Catalog removal and clearing are guarded, but re-enrolment can replace an unresolved machine’s identity; resumed claims bypass the duplicate-conflict check. |
> | C3 — Recovery Stop | **Yes** | Recovery sets `touched` before its first Stop check, preserving quarantine. |
> | C4 — Maintenance verbs | **Yes** | The checker rejects maintenance verbs without a maintenance ledger, regardless of origin. Read-only fallbacks supply none. |
> | C5 — Legacy claims | **Yes, for the reported lock-domain defect** | Resumption changes the key, checks machine holders and raises the machine epoch in one transaction. The separate conflict-admission defect is below. |
> | C6 — Refresh first | **Yes** | Maintenance refreshes before keep/plan; failed refresh prevents planning and fails step 3 under `checker-15`. |
> | C7 — Host facts | **Yes** | Missing facts have validated names and reasons; capture preserves collected facts and marks the host part failed. |
> | Retry rule | **Partially** | Bounds, backoff, Stop/uncertainty propagation and fresh-success requirements are present. Eligibility matches error text rather than the exact refusal code. |
>
> 1. **P321-C1 — High — Maintenance continues after an unresolved request.**
>
>    **Locations:** `update-desk/crates/ud-adapters/src/checker_root.rs:526`, `update-desk/crates/ud-adapters/src/checker_root.rs:541`, `update-desk/crates/ud-store/src/host_lock.rs:314`.
>
>    **Failure scenario:** An `apt-keep` starts and its status reply is lost. `query` returns `None`, which the keep loop ignores; the checker can subsequently send another keep or `apt-plan`. Likewise, a refresh with an uncertain end does not prevent keep, and another card in the same pass can start further maintenance. The ledger admits these requests because it checks only that maintenance holds the lock—not whether an earlier request remains unresolved.
>
>    **Direction:** Distinguish definitive failure from uncertainty. Stop further maintenance dispatch on that machine until the outstanding request ends or is barred. Enforce this in transactional ledger admission as well as the caller.
>
> 2. **P321-C2 — Medium — A restart can leave an inert claim holding the machine forever.**
>
>    **Locations:** `update-desk/crates/ud-adapters/src/checker_root.rs:194`, `update-desk/crates/ud-adapters/src/checker_root.rs:373`.
>
>    **Failure scenario:** The desk crashes after recording the maintenance request but before sending `go`. After restart, the wrapper reports `Claimed`. The follower only sends `status`; it neither cancels the claim nor establishes that it cannot start. Every subsequent pass sees the same claim, retaining the lock indefinitely. A lost `go` followed by a lost cancel has the same outcome.
>
>    **Direction:** Resolve `Claimed` through a sealed cancel and record closure only after definitive proof. Apply the protocol’s cancellation rule to `Unknown` too, rather than treating absence alone as proof of closure.
>
> 3. **P321-C3 — Medium — Maintenance recovery depends on mutable catalog and enrolment state.**
>
>    **Locations:** `update-desk/crates/ud-web/src/scheduled.rs:301`, `update-desk/crates/ud-adapters/src/checker_root.rs:352`, `update-desk/crates/ud-web/src/request_keys.rs:203`.
>
>    **Failure scenario:** After a maintenance reply is lost, the owner removes its record card. The follower cannot find the current card and skips the request forever. Alternatively, a capability change creates a newer enrolment revision: the follower reconstructs the old revision, but the application signer rejects it as stale. Remote completion therefore cannot release the retained lock.
>
>    **Direction:** Persist the recovery context needed to follow the request independently of the current card. Provide narrowly scoped status/cancel authorization for outstanding maintenance requests, while preserving machine identity and key validation.
>
> 4. **P321-C4 — High — Re-enrolment can discard an unresolved machine’s reservation.**
>
>    **Locations:** `update-desk/crates/ud-store/src/host_lock.rs:270`, `update-desk/crates/ud-web/src/routes/monitoring.rs:873`.
>
>    **Failure scenario:** Host A holds a quarantine for machine M. Its unchanged configured destination subsequently reaches a replacement machine, and the owner re-enrols it. `record_host_machine` replaces A’s fingerprint and machine ID without checking `unresolved_in`. Machine M can then be enrolled as B and obtain a separate lock, bypassing A’s unresolved operation.
>
>    **Direction:** Guard identity replacement inside the same transaction as the upsert. Refuse changes to an unresolved machine’s established identity, or retain its reservation until explicit recovery resolves it.
>
> 5. **P321-C5 — High — Resumed claims bypass migrated duplicate conflicts.**
>
>    **Locations:** `update-desk/crates/ud-store/src/runs.rs:870`, `update-desk/crates/ud-store/src/runs.rs:928`.
>
>    **Failure scenario:** Migration marks two existing enrolments as conflicting. One has a resumable claim. The resume branch acquires its machine lock and returns before reaching `conflict_in`. Since holder lookup remains keyed by enrolment, it can miss the other enrolment’s quarantine or outstanding work on the same machine.
>
>    **Direction:** Apply conflict admission to both new and resumed claims before acquiring any hold. Cover migration with a resumable claim and a conflicting enrolment’s unresolved operation.
>
> 6. **P321-C6 — Low — Retry classification matches diagnostic text.**
>
>    **Location:** `update-desk/crates/ud-exec/src/run.rs:2659`.
>
>    **Failure scenario:** A different refusal includes a path containing `unit_query_failed` or `unit_view_stale`. `verb_ok` includes that detail in its error string, and `contains` incorrectly classifies it as retryable.
>
>    **Direction:** Preserve and compare the typed refusal code. Add a negative case whose non-transient refusal detail contains either string.
>
> I read the reported checks and VM evidence without rerunning them. This review performed no edits, commits, builds, tests, privileged operations or network operations.

---

## Part 2 — Responses

Opus 5.5, 2026-11-17. The coordinator's rulings are applied in one fix
commit on top of `a7bceb8`; Batch 3 waits.

- **P321-C1 (High): nothing more after an uncertain request.**
  - **Admission:** a maintenance request is now recorded, and admitted in
    the ledger's own transaction, before anything of it is sent. The
    admission refuses it while an earlier request on the machine is not
    known to have ended, from any card in the pass. So once a request is
    uncertain, no further maintenance reaches that machine until it ends
    or is barred.
  - **Definitive versus uncertain:** a request whose `act` never got an
    answer, or was not claimed, is closed at once, since no `go` ever
    exists for it. One whose `go` or `status` reply was lost reads as
    *uncertain* and stays running.
  - **The scheduler:** a lock left kept by such a request is not waited
    for again in the pass.
  - **Tests:** `no_maintenance_follows_an_uncertain_request` (no keep or
    plan after an uncertain refresh, which reads as failed),
    `maintenance_keeps_the_lock_until_its_requests_end` (the second
    request refused).
- **P321-C2 (Medium): inert claims are recovered.** The follower sends a
  sealed `status`; an ended state closes the request. A `Claimed` or
  `Unknown` answer gets a sealed `cancel`, and only that answer
  (*cancelled before start*, or ended) closes it. Absence alone is never
  proof. A lost `cancel` leaves the request running and the lock kept.
  **Test:** `left_maintenance_is_followed_from_what_it_recorded`, a request
  recorded with no `go` sent, as a desk crashed between the two, with and
  without the `cancel` lost.
- **P321-C3 (Medium): self-contained recovery.**
  - **What is recorded:** each request records the catalog revision whose
    host card it was sent to (revisions are kept), its check's ids and
    enrolment revision, the machine's host key, and the request key's
    slot.
  - **What the follower signs:** only `status` and `cancel`
    (`checker_root::sign_follow`), in a scope rebuilt from that record and
    that revision's capability. It needs neither the current card nor the
    current enrolment revision.
  - **What it checks first:** that the machine's recorded host key and the
    request key's slot are still the ones the request was sent with.
  - **Test:** the same test, with the card removed and a newer enrolment
    revision.
- **P321-C4 (High): an unresolved machine keeps its identity.**
  `record_host_machine` refuses, in its upsert's transaction, to replace
  the host key or machine id of a host whose machine is unresolved
  (`unresolved_in`). The refusal names the reason and asks the owner to
  Restore or Accept first; the page shows it. **Test:**
  `an_unresolved_machine_keeps_its_established_identity`.
- **P321-C5 (High): conflicts and machine holders on resume.**
  - A resumable claim of a machine in conflict waits before any hold, as a
    new claim does.
  - The holder lookup now also finds the holds of any other host recorded
    with the same machine identity (host key or machine id), legacy keys
    included.
  - **Test:** `conflicts_and_machine_holders_bar_a_resumed_claim`, with a
    legacy resumable claim, a migrated conflict, and then another host's
    hold on the same machine.
- **P321-C6 (Low): typed codes.** Verification retries only when the
  wrapper's typed refusal code is `unit_query_failed` or `unit_view_stale`,
  compared exactly. **Test:**
  `a_refusal_naming_a_transient_code_in_its_detail_is_not_retried`.

**Checks**, with the same flags as before:
- `fmt --check`, `clippy -D warnings` and the workspace tests (both skip
  variables) all exited 0;
- 4 `SKIPPED` lines;
- totals: 161 results, 2712 passed, 0 failed, 24 ignored;
- the release check's test passed.

**Also in this commit:** a read waiting for a lock now gives up at once
when the lock is kept by maintenance left unresolved, since only the
follower ends it. The VM showed an owner's Re-check otherwise waiting
there for the full 30 minutes. Test: the same store test
(`maintenance_left`).

**VM** (the test VM, rolled back before and after; fresh release
binaries):
- **A12 passed:**
  - The twin enrolment was refused.
  - A health read admitted at epoch 2 was overlapped by an update claiming
    at epoch 3, and discarded.
  - Two batches ran one after the other.
- **A13 passed:** Stop item then Restore, Stop batch then Accept, and a
  desk restart then Accept.
- **A12.4, a maintenance reply lost, passed** (fault points: `apt-get
  update` slowed on the host, and SSH cut while the scheduled refresh ran):
  - The refresh stayed *running* in the ledger, and its maintenance kept
    the machine's lock (left).
  - No further maintenance reached the machine in that pass. The other
    cards' refreshes were refused at admission and read as *refresh
    failed (uncertain)*, so no Update control was offered.
  - When the desk was started again, the follower found the request ended
    and released the lock. The ledger at the end: every request *ended*,
    no maintenance left.
  - The release by a later pass's follower was not shown on the VM. An
    owner's Re-check held the check gate while it waited on the left lock,
    which is the behaviour fixed above. The web test covers that path.
- **One observation:** the daily health reads were refused
  `unit_query_failed` and `unit_view_stale` on every try in this session,
  so no health result was published. This is the transient-unit walk
  (P320's follow-up); nothing showed *Not working*, as a failed read
  finds nothing.
