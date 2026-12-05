# GPT-6 Astra review P322: the P321 fixes to Stage 1 Batch 2 (changes required)

- **Review:** GPT-6 Astra, round P322 (2026-11-17), in its own checkout,
  of `git show 3c5af6a`, the answers to P321, written by Opus 5.5
  through a helper session. Code read only.
- **Verdict:** **changes required.**
  - P321-C1, C2, C4, C5 and C6 are **closed** for the defects they
    reported; C3 is **partly closed**.
  - **New findings:**
    - **P322-C1 (High):** a sealed `Interrupted` doesn't always prove the
      remote unit has stopped;
    - **P322-C2 (Medium):** recovery can record the wrong catalog
      snapshot.
- **Responses:** in Part 2.

---

## Part 1 — Review text (P322)

> **P322 verdict: CHANGES REQUIRED** for Batch 2 at `3c5af6a`, including as a non-deployable intermediate build.
>
> | P321 item | Closed? | Reason |
> |---|---|---|
> | C1 | **Yes, for the reported admission defect** | Recording and admission precede dispatch in an immediate transaction; an unresolved request blocks subsequent maintenance. A separate premature-closure problem remains below. |
> | C2 | **Yes, for Claimed/Unknown recovery** | Both states trigger sealed cancellation; a lost cancel preserves the request and lock. |
> | C3 | **Partially** | Recovery survives card removal and newer enrolment revisions, but the recorded catalog revision can differ from the dispatch snapshot. |
> | C4 | **Yes** | Established identity replacement checks unresolved work inside the upsert transaction; omitted fields retain their existing values. |
> | C5 | **Yes, for the reported conflict bypass** | Resumption checks conflicts before acquiring a hold, and holder lookup includes matching enrolments’ current and legacy resource holds. |
> | C6 | **Yes** | Retry eligibility compares typed refusal codes exactly; diagnostic text no longer determines eligibility. |
>
> 1. **P322-C1 — High — `Interrupted` does not always prove remote quiescence.**
>
>    **Locations:** `update-desk/crates/ud-adapters/src/checker_root.rs:103`, `update-desk/crates/ud-adapters/src/checker_root.rs:381`; `update-desk/crates/ud-root/src/lib.rs:505`.
>
>    **Failure scenario:** A maintenance unit remains running, but its request-state record becomes unreadable or invalid. The wrapper returns sealed `Interrupted` immediately, without querying the unit. Both the foreground query and follower classify that state as ended. The ledger consequently permits another maintenance request or releases the machine lock while the original unit may still run.
>
>    **Direction:** Require affirmative quiescence before closure. Distinguish unreadable-state uncertainty from interruption with a confirmed absent unit, or strengthen the wrapper’s `Interrupted` guarantee. Cover a running unit with an unreadable state record.
>
>    This is a newly identified residual safety defect in the inherited terminal-state mapping, which the new follower also uses.
>
> 2. **P322-C2 — Medium — Recovery can record the wrong catalog snapshot.**
>
>    **Locations:** `update-desk/crates/ud-web/src/scheduled.rs:285`, `update-desk/crates/ud-web/src/scheduled.rs:374`, `update-desk/crates/ud-web/src/scheduled.rs:565`.
>
>    **Failure scenario:** A scheduled pass holds catalog revision R1. Before it reaches a host and acquires maintenance, the owner changes that host’s SSH login in R2. The pass still dispatches using R1’s `HostSpec`; the old enrolment remains available, and the destination’s SSH trust entry remains because R2 still uses that destination. However, `StoreLedger::started` records **current** revision R2. After a lost reply, the follower connects using R2’s login. If that login cannot invoke the wrapper, recovery cannot close the request even though the original connection remains usable.
>
>    **Direction:** Persist the exact catalog revision and connection identity used for dispatch. Validate the dispatch snapshot against current host identity/settings during admission, refusing stale dispatch where necessary. Add coverage for a host edit before a queued maintenance pass acquires its lock.
>
> The immediate-return behavior for reads blocked by left maintenance looks sound. The known transient-unit health-read failure remains a separate follow-up.
>
> I read the reported checks and VM evidence without rerunning them. No edits, commits, builds, tests, privileged operations or network operations were performed.

---

## Part 2 — Responses

Opus 5.5, 2026-11-17. The coordinator's rulings are applied in one fix
commit on top of `e1308f9`; Batch 3 waits.

- **P322-C1 (High): `Interrupted` only with its unit gone.**
  - **The wrapper:** a request whose state record cannot be read or is
    invalid now reads as *interrupted* only once `systemctl show` confirms
    its transient unit is gone. With the unit still there, or not
    checkable, it reads as the new sealed state *uncertain*, which is
    never an end. This holds on both paths in `derive`: the first read,
    and the second read after the unit was queried. `cancel` answers the
    same way, and changes nothing.
  - **The desk:** the foreground query fails as *uncertain* on that
    state, and the ledger keeps the request running, so its maintenance
    keeps the machine's lock and nothing more is sent. The follower
    neither closes nor bars it (`follow_state` gives neither).
  - **Run commands:** they get the same guarantee. The click's
    request-closing reads only the four end states, so *uncertain* leaves
    the request open, and the follow loop keeps polling on it.
  - **Tests:**
    - `an_unreadable_state_with_its_unit_running_reads_uncertain` (the
      wrapper, in its namespace): a running request with its state record
      corrupted answers *uncertain* to `status` and to `cancel`, its unit
      still loaded; once the unit is gone, *interrupted*.
    - `an_uncertain_status_never_ends_a_maintenance_request` (the
      checker): the ledger never ends it, and the query fails as
      *uncertain*.
- **P322-C2 (Medium): the dispatch snapshot.**
  - **What is recorded:** each maintenance request now records the
    check's own catalog revision and that revision's connection identity
    of the host: the digest of its execution context (transport, login,
    destination, identity file). The scheduled pass and the owner's
    Re-check hand the ledger the snapshot they dispatch from. Nothing
    reads the current revision any more.
  - **Admission**, in the ledger's own transaction, refuses a stale
    dispatch:
    - the recorded connection must be the check revision's own;
    - it must still match the current revision's;
    - the check's enrolment revision must carry the host key of the
      host's current enrolment (which the app's `known_hosts` pins), and
      of the machine identity recorded for it.
    Otherwise nothing is recorded or sent.
  - **The follower** connects through the recorded revision's host card,
    as before, and first checks that the request's enrolment host key is
    still the host's current one.
  - **Tests:** `a_host_edited_since_the_check_began_is_not_sent_to` (the
    login is edited in a newer revision before the pass takes the lock:
    refused, nothing recorded), and
    `a_host_rekeyed_since_the_check_began_is_not_sent_to` (a re-enrolment
    under another host key). The follower test now records the
    connection.

**Checks**, with the same flags as before:
- `fmt --check`, `clippy -D warnings` and the workspace tests (both skip
  variables) all exited 0;
- 4 `SKIPPED` lines;
- totals: 161 results, 2716 passed, 0 failed, 24 ignored;
- the release check's test passed.

**VM** (the test VM, rolled back before and after; all four release
binaries rebuilt, since the wrapper changed):
- **A12.4 re-run, a maintenance reply lost, passed** (fault points: `apt-get
  update` slowed on the host, and SSH cut while the scheduled refresh ran):
  - The refresh stayed *running* and its maintenance kept the machine's
    lock (left). The row read *refresh failed (uncertain: its status got
    no answer)*.
  - This time a later pass's follower closed it: the request *ended*, and
    the lock was released.
- **The new C1 case passed** (`apt-get update` held on the host; the
  running request's state file overwritten with junk):
  - The query read *uncertain: its state cannot be read on the host*. The
    other cards' refreshes were refused at admission, and the pass left
    its maintenance with the lock kept while the unit was still loaded.
  - A pass started while the unit still ran: its follower read
    *uncertain* and kept the request running and the lock left. Nothing
    was sent in that pass.
  - Once the unit was gone, the next pass's follower closed the request,
    and the lock was released.
- **C2:** covered by the store tests above, with no VM case. The VM has
  one host, and editing its connection mid-pass adds nothing those tests
  do not show.
